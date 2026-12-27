use crate::http::{NetClient, TransportStream};
use anyhow::{Result, anyhow};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinSet;

const MAX_BRIDGE_CLIENTS: usize = 128;
const BRIDGE_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Запущенный локальный мост (поддерживает HTTP CONNECT, SOCKS5 и раздачу `/proxy.pac` на одном порту).
/// Использует `NetClient::connect_transport_tcp` (DoH + CloudFront + SNI Desync) без MITM и сертификатов.
pub struct LocalBridgeHandle {
    pub port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl LocalBridgeHandle {
    pub fn proxy_http_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn proxy_socks5_url(&self) -> String {
        format!("socks5://127.0.0.1:{}", self.port)
    }

    pub fn pac_url(&self) -> String {
        format!("http://127.0.0.1:{}/proxy.pac", self.port)
    }

    pub fn stop(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for LocalBridgeHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Поднимает сверхлёгкий локальный мост на `127.0.0.1:<preferred_port>` (или на свободном порту, если занят).
pub async fn start_local_bridge(
    net: Arc<NetClient>,
    preferred_port: u16,
) -> Result<LocalBridgeHandle> {
    start_local_bridge_impl(BridgeNetRef::Strong(net), preferred_port, true).await
}

/// Internal bridge using `Weak<NetClient>` so `NetClient` can own a lazy mutation bridge
/// without forming an `Arc` reference cycle or altering the user-facing `telemetry.bridge_port`.
#[cfg(windows)]
pub(crate) async fn start_local_bridge_weak(
    net: Weak<NetClient>,
    preferred_port: u16,
) -> Result<LocalBridgeHandle> {
    start_local_bridge_impl(BridgeNetRef::Weak(net), preferred_port, false).await
}

#[derive(Clone)]
enum BridgeNetRef {
    Strong(Arc<NetClient>),
    #[cfg(windows)]
    Weak(Weak<NetClient>),
}

impl BridgeNetRef {
    fn upgrade(&self) -> Option<Arc<NetClient>> {
        match self {
            Self::Strong(arc) => Some(arc.clone()),
            #[cfg(windows)]
            Self::Weak(weak) => weak.upgrade(),
        }
    }
}

async fn start_local_bridge_impl(
    net: BridgeNetRef,
    preferred_port: u16,
    publish_telemetry_port: bool,
) -> Result<LocalBridgeHandle> {
    let listener = match TcpListener::bind(("127.0.0.1", preferred_port)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(("127.0.0.1", 0)).await?,
    };
    let actual_port = listener.local_addr()?.port();
    if publish_telemetry_port
        && let Some(strong) = net.upgrade()
    {
        strong
            .telemetry()
            .bridge_port
            .store(actual_port, Ordering::Relaxed);
    }

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let net_bg = net;

    tokio::spawn(async move {
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    break;
                }
                _ = clients.join_next(), if !clients.is_empty() => {}
                accepted = listener.accept(), if clients.len() < MAX_BRIDGE_CLIENTS => {
                    let Ok((stream, _peer)) = accepted else {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    let Some(net_conn) = net_bg.upgrade() else {
                        break;
                    };
                    clients.spawn(async move {
                        let _ = handle_client(stream, actual_port, net_conn).await;
                    });
                }
            }
        }
        clients.shutdown().await;
        if publish_telemetry_port
            && let Some(strong) = net_bg.upgrade()
        {
            let _ = strong.telemetry().bridge_port.compare_exchange(
                actual_port,
                0,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
    });

    Ok(LocalBridgeHandle {
        port: actual_port,
        shutdown_tx: Some(shutdown_tx),
    })
}

struct CountingIo<T> {
    inner: T,
    rx_bytes: Arc<AtomicU64>,
    tx_bytes: Arc<AtomicU64>,
}

impl<T: AsyncRead + Unpin> AsyncRead for CountingIo<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &poll {
            let delta = buf.filled().len().saturating_sub(before) as u64;
            if delta > 0 {
                self.rx_bytes.fetch_add(delta, Ordering::Relaxed);
            }
        }
        poll
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for CountingIo<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let poll = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &poll
            && *n > 0
        {
            self.tx_bytes.fetch_add(*n as u64, Ordering::Relaxed);
        }
        poll
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn finish_tunnel_invalidation(
    net: &NetClient,
    target_host: &str,
    target_port: u16,
    to_upstream: u64,
    to_client: u64,
) {
    if target_port == 443 && to_upstream > 0 && to_client == 0 {
        tracing::debug!(
            "Bridge observed 0-byte RST/drop for {target_host}:443 ({to_upstream}B sent); invalidating strategy"
        );
        net.invalidate_host_strategy(target_host);
    }
}

async fn handle_client(client: TcpStream, bridge_port: u16, net: Arc<NetClient>) -> Result<()> {
    let _ = client.set_nodelay(true);
    let mut client = BufReader::with_capacity(16384, client);
    let handshake = async {
        let first = client.read_u8().await?;
        if first == 5 {
            handle_socks5(&mut client, net.clone()).await
        } else {
            handle_http_connect(&mut client, first, bridge_port, net.clone()).await
        }
    };
    if let Some((target_host, target_port, upstream)) =
        tokio::time::timeout(BRIDGE_HANDSHAKE_TIMEOUT, handshake).await??
    {
        let rx_bytes = Arc::new(AtomicU64::new(0));
        let tx_bytes = Arc::new(AtomicU64::new(0));
        let mut counted = CountingIo {
            inner: upstream,
            rx_bytes: rx_bytes.clone(),
            tx_bytes: tx_bytes.clone(),
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(8 * 60 * 60),
            tokio::io::copy_bidirectional(&mut client, &mut counted),
        )
        .await;
        // Must run on BOTH Ok((n, 0)) (FIN) and Err(ConnectionReset/BrokenPipe) (DPI TCP RST).
        finish_tunnel_invalidation(
            &net,
            &target_host,
            target_port,
            tx_bytes.load(Ordering::Relaxed),
            rx_bytes.load(Ordering::Relaxed),
        );
    }
    Ok(())
}

async fn handle_socks5(
    client: &mut BufReader<TcpStream>,
    net: Arc<NetClient>,
) -> Result<Option<(String, u16, TransportStream)>> {
    let mut nmethods = [0u8; 1];
    client.read_exact(&mut nmethods).await?;
    let mut methods = vec![0u8; nmethods[0] as usize];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        client.write_all(&[0x05, 0xff]).await?;
        return Ok(None);
    }
    client.write_all(&[0x05, 0x00]).await?; // NO AUTH

    let mut head = [0u8; 4];
    client.read_exact(&mut head).await?;
    if head[0] != 0x05 || head[1] != 0x01 || head[2] != 0 {
        let _ = client
            .write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await;
        return Err(anyhow!("Поддерживается только SOCKS5 CONNECT"));
    }

    let host = match head[3] {
        0x01 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            IpAddr::V4(Ipv4Addr::from(ip)).to_string()
        }
        0x03 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut dom = vec![0u8; len[0] as usize];
            client.read_exact(&mut dom).await?;
            String::from_utf8_lossy(&dom).into_owned()
        }
        0x04 => {
            let mut ip = [0u8; 16];
            client.read_exact(&mut ip).await?;
            IpAddr::V6(Ipv6Addr::from(ip)).to_string()
        }
        _ => return Err(anyhow!("Неизвестный тип адреса SOCKS5")),
    };

    let mut port_bytes = [0u8; 2];
    client.read_exact(&mut port_bytes).await?;
    let port = u16::from_be_bytes(port_bytes);

    if port == 443 {
        net.ensure_strategy_for_host(&host, port).await;
    }

    match net.connect_transport_tcp(&host, port).await {
        Ok(upstream) => {
            let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
            let mut reply = vec![0x05, 0x00, 0x00, 0x01];
            if let IpAddr::V4(v4) = bind_addr.ip() {
                reply.extend_from_slice(&v4.octets());
            }
            reply.extend_from_slice(&bind_addr.port().to_be_bytes());
            client.write_all(&reply).await?;
            Ok(Some((host, port, upstream)))
        }
        Err(e) => {
            let _ = client
                .write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await;
            Err(e)
        }
    }
}

async fn handle_http_connect(
    client: &mut BufReader<TcpStream>,
    first_byte: u8,
    bridge_port: u16,
    net: Arc<NetClient>,
) -> Result<Option<(String, u16, TransportStream)>> {
    let mut header_buf = Vec::with_capacity(256);
    header_buf.push(first_byte);
    while header_buf.len() < 8192 {
        let n = client.read_until(b'\n', &mut header_buf).await?;
        if n == 0 {
            return Ok(None);
        }
        if header_buf.ends_with(b"\r\n\r\n") || header_buf.ends_with(b"\n\n") {
            break;
        }
    }
    if header_buf.len() > 8192
        || !(header_buf.ends_with(b"\r\n\r\n") || header_buf.ends_with(b"\n\n"))
    {
        client.write_all(b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await?;
        return Ok(None);
    }

    let req_text = String::from_utf8_lossy(&header_buf);
    let first_line = req_text.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    // Раздача PAC-скрипта для обычного браузера: проксируем ТОЛЬКО домены SoundCloud/CDN/DataDome!
    if method.eq_ignore_ascii_case("GET")
        && (target == "/proxy.pac" || target.ends_with("/proxy.pac"))
    {
        let extra_oauth = if net.config().auth_proxy_oauth_providers {
            " ||\n                   dnsDomainIs(host, \"accounts.google.com\") || shExpMatch(host, \"*.accounts.google.com\") ||\n                   dnsDomainIs(host, \"oauth2.googleapis.com\") ||\n                   dnsDomainIs(host, \"appleid.apple.com\")"
        } else {
            ""
        };
        let pac = format!(
            "function FindProxyForURL(url, host) {{\n\
               host = host.toLowerCase().replace(/\\.$/, \"\");\n\
               if (dnsDomainIs(host, \"soundcloud.com\") || shExpMatch(host, \"*.soundcloud.com\") ||\n\
                   dnsDomainIs(host, \"sndcdn.com\") || shExpMatch(host, \"*.sndcdn.com\") ||\n\
                   dnsDomainIs(host, \"sc-static.net\") || shExpMatch(host, \"*.sc-static.net\") ||\n\
                   dnsDomainIs(host, \"soundcloud.cloud\") || shExpMatch(host, \"*.soundcloud.cloud\") ||\n\
                   dnsDomainIs(host, \"captcha-delivery.com\") || shExpMatch(host, \"*.captcha-delivery.com\") ||\n\
                   dnsDomainIs(host, \"datadome.co\") || shExpMatch(host, \"*.datadome.co\"){extra_oauth}) {{\n\
                 return \"PROXY 127.0.0.1:{bridge_port}; DIRECT\";\n\
               }}\n\
               return \"DIRECT\";\n\
             }}\n"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
            pac.len(),
            pac
        );
        client.write_all(resp.as_bytes()).await?;
        return Ok(None);
    }

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_host_port(target, 443)?;
        if port == 443 {
            net.ensure_strategy_for_host(&host, port).await;
        }
        let mut last_err = None;
        for attempt in 0..2 {
            match net.connect_transport_tcp(&host, port).await {
                Ok(upstream) => {
                    client
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await?;
                    return Ok(Some((host, port, upstream)));
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt == 0 && port == 443 {
                        net.invalidate_host_strategy(&host);
                        net.ensure_strategy_for_host(&host, port).await;
                    }
                }
            }
        }
        let _ = client
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nX-Rustsound-Bridge-Error: connect-failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        Err(last_err.unwrap_or_else(|| anyhow!("Bridge CONNECT failed for {host}:{port}")))
    } else {
        // Обычный не-HTTPS HTTP-запрос через прокси
        let url = url::Url::parse(target)?;
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("HTTP proxy request missing host"))?
            .to_string();
        let port = url.port().unwrap_or(80);
        let mut upstream = net.connect_transport_tcp(&host, port).await?;
        upstream.write_all(&header_buf).await?;
        Ok(Some((host, port, upstream)))
    }
}

fn split_host_port(target: &str, default_port: u16) -> Result<(String, u16)> {
    if let Some((h, p)) = target.rsplit_once(':') {
        let port = p.parse::<u16>().unwrap_or(default_port);
        Ok((h.trim_matches(&['[', ']'][..]).to_string(), port))
    } else {
        Ok((target.to_string(), default_port))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NetConfig;

    #[tokio::test]
    async fn pac_routes_soundcloud_and_datadome_challenge_hosts() {
        let net = NetClient::new(NetConfig::default());
        let bridge = start_local_bridge(net, 0).await.unwrap();
        let mut sock = TcpStream::connect(("127.0.0.1", bridge.port))
            .await
            .unwrap();
        sock.write_all(b"GET /proxy.pac HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut buf = Vec::new();
        sock.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf);
        assert!(text.contains("soundcloud.com"), "missing soundcloud.com: {text}");
        assert!(
            text.contains("captcha-delivery.com"),
            "missing captcha-delivery.com: {text}"
        );
        assert!(text.contains("datadome.co"), "missing datadome.co: {text}");
        assert!(text.contains("sc-static.net"), "missing sc-static.net: {text}");
        assert!(!text.contains("cloudfront.net"), "must not proxy generic cloudfront.net: {text}");
        bridge.stop();
    }

    #[tokio::test]
    async fn bridge_invalidates_strategy_on_zero_byte_rst_and_fin() {
        use crate::{DesyncStrategy, HostGroup, PersistedStrategyEntry};
        let net = NetClient::new(NetConfig::default());
        net.import_strategy_cache(&[PersistedStrategyEntry {
            group: HostGroup::Other,
            strategy: DesyncStrategy::TlsKeyShareSplit,
            preferred_ip: None,
            latency_ms: 10,
        }]);
        assert!(
            net.export_strategy_cache()
                .iter()
                .any(|e| e.group == HostGroup::Other)
        );
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target_listener.local_addr().unwrap().port();
        // Server reads 1 byte of the 16-byte payload and drops immediately (triggers TCP RST with unread data).
        let server = tokio::spawn(async move {
            let (mut sock, _) = target_listener.accept().await.unwrap();
            let mut b = [0u8; 1];
            let _ = sock.read_exact(&mut b).await;
            drop(sock);
        });

        let client_sock = TcpStream::connect(("127.0.0.1", target_port))
            .await
            .unwrap();
        let rx_bytes = Arc::new(AtomicU64::new(0));
        let tx_bytes = Arc::new(AtomicU64::new(0));
        let mut counted_upstream = CountingIo {
            inner: client_sock,
            rx_bytes: rx_bytes.clone(),
            tx_bytes: tx_bytes.clone(),
        };
        let (mut browser_side, mut bridge_side) = tokio::io::duplex(256);
        let writer = tokio::spawn(async move {
            let _ = browser_side.write_all(b"fake-clienthello").await;
            let _ = browser_side.shutdown().await;
            let mut sink = Vec::new();
            let _ = browser_side.read_to_end(&mut sink).await;
        });
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::io::copy_bidirectional(&mut bridge_side, &mut counted_upstream),
        )
        .await
        .expect("copy_bidirectional must exit promptly on server RST/close");
        drop(bridge_side);
        let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), server).await;
        let sent = tx_bytes.load(Ordering::Relaxed);
        let recv = rx_bytes.load(Ordering::Relaxed);
        assert!(sent > 0);
        assert_eq!(recv, 0);
        finish_tunnel_invalidation(&net, "example-rst.invalid", 443, sent, recv);
        assert!(
            !net.export_strategy_cache()
                .iter()
                .any(|e| e.group == HostGroup::Other)
        );
    }
}
