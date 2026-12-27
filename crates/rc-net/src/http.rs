use crate::cf_edge::{CloudFrontEdgePool, EdgeProbeResult, is_cloudfront_soundcloud_host};
use crate::config::{DesyncStrategy, NetConfig, NetMode, NetTelemetry, NetTelemetrySnapshot};
use crate::desync::DesyncTcpStream;
use crate::doh::DohResolver;
use crate::strategy::{
    DiagnosticReport, DiagnosticStep, HostGroup, PersistedStrategyEntry, StrategyCache,
};
use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use bytes::Bytes;
use flate2::read::{GzDecoder, ZlibDecoder};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::Request;
use hyper::client::conn::{http1, http2};
use hyper_util::rt::{TokioExecutor, TokioIo};
use parking_lot::{Mutex, RwLock};
use rustls::pki_types::ServerName;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, watch};
#[cfg(windows)]
use tokio::sync::OnceCell;
use tokio::task::JoinSet;
use tokio_rustls::TlsConnector;
use url::Url;

pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36";


pub(crate) const MAX_RESPONSE_BYTES: usize = 128 * 1024 * 1024;

/// Underlying transport socket before application-layer TLS (direct/desync TCP, TLS proxy tunnel, or WS/WSS tunnel).
#[allow(clippy::large_enum_variant)]
pub enum TransportStream {
    Direct(DesyncTcpStream),
    TlsProxy(Box<tokio_rustls::client::TlsStream<TcpStream>>),
    WsTunnel(crate::proxy_tunnel::WsTunnel),
    WsTunnelDesync(
        Box<crate::proxy_tunnel::WsTunnel<tokio_tungstenite::MaybeTlsStream<DesyncTcpStream>>>,
    ),
}

impl std::fmt::Debug for TransportStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Direct(_) => f.write_str("TransportStream::Direct"),
            Self::TlsProxy(_) => f.write_str("TransportStream::TlsProxy"),
            Self::WsTunnel(_) => f.write_str("TransportStream::WsTunnel"),
            Self::WsTunnelDesync(_) => f.write_str("TransportStream::WsTunnelDesync"),
        }
    }
}

impl AsyncRead for TransportStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Direct(s) => Pin::new(s).poll_read(cx, buf),
            Self::TlsProxy(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
            Self::WsTunnel(s) => Pin::new(s).poll_read(cx, buf),
            Self::WsTunnelDesync(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for TransportStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Direct(s) => Pin::new(s).poll_write(cx, buf),
            Self::TlsProxy(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
            Self::WsTunnel(s) => Pin::new(s).poll_write(cx, buf),
            Self::WsTunnelDesync(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Direct(s) => Pin::new(s).poll_flush(cx),
            Self::TlsProxy(s) => Pin::new(s.as_mut()).poll_flush(cx),
            Self::WsTunnel(s) => Pin::new(s).poll_flush(cx),
            Self::WsTunnelDesync(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Direct(s) => Pin::new(s).poll_shutdown(cx),
            Self::TlsProxy(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
            Self::WsTunnel(s) => Pin::new(s).poll_shutdown(cx),
            Self::WsTunnelDesync(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Validates and normalizes a user-provided proxy URL (`socks5://`, `socks5h://`, `http://`, `https://`, or bare `host:port`).
pub fn validate_proxy_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Адрес прокси пуст"));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(anyhow!(
            "Адрес прокси содержит пробелы или управляющие символы"
        ));
    }
    let normalized = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("socks5://{trimmed}")
    };
    let parsed = Url::parse(&normalized).map_err(|_| {
        anyhow!("Неверный формат URL прокси (пример: socks5://127.0.0.1:1080 или http://host:8080)")
    })?;
    match parsed.scheme() {
        "socks5" | "socks5h" | "http" | "https" => {}
        other => {
            return Err(anyhow!(
                "Неподдерживаемая схема прокси «{other}://». Используй socks5://, http:// или https://"
            ));
        }
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow!("В адресе прокси не указан хост"))?;
    if parsed.port() == Some(0) {
        return Err(anyhow!("Недопустимый порт прокси: 0"));
    }
    if parsed.query().is_some()
        || parsed.fragment().is_some()
        || (!parsed.path().is_empty() && parsed.path() != "/")
    {
        return Err(anyhow!(
            "Адрес прокси не должен содержать путь или параметры запроса"
        ));
    }
    // Check explicit port wasn't silently dropped (Url::parse handles non-numeric ports as error,
    // and port 0 is checked above). Ensure host isn't malformed.
    if host.starts_with('.') || host.ends_with('.') {
        return Err(anyhow!("Некорректное имя хоста прокси: {host}"));
    }
    Ok(normalized)
}

/// Validates a user-provided public API relay base URL (`https://...`, no credentials/query/fragment).
pub fn validate_api_relay_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Адрес API-релея пуст"));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(anyhow!(
            "Адрес API-релея содержит пробелы или управляющие символы"
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|_| {
        anyhow!("Неверный формат URL API-релея (пример: https://worker.workers.dev)")
    })?;
    if parsed.scheme() != "https" {
        return Err(anyhow!("API-релей должен использовать HTTPS (https://...)"));
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err(anyhow!("В адресе API-релея не указан хост"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(anyhow!(
            "Адрес API-релея не должен содержать логин или пароль"
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(anyhow!(
            "Адрес API-релея не должен содержать query-параметры или фрагмент"
        ));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

const AUTO_PROBE_RACE_CAP: usize = 20;

fn build_probe_pairs(
    ips: &[IpAddr],
    strategies: &[DesyncStrategy],
    cap: usize,
) -> Vec<(IpAddr, DesyncStrategy)> {
    if ips.is_empty() || strategies.is_empty() || cap == 0 {
        return Vec::new();
    }
    let mut pairs = Vec::with_capacity((strategies.len() * 2).min(cap));
    // Always enqueue every strategy's primary IP first so none (e.g. `Disabled`) can be truncated.
    for (s_idx, &strat) in strategies.iter().enumerate() {
        if pairs.len() >= cap {
            return pairs;
        }
        pairs.push((ips[s_idx % ips.len()], strat));
    }
    if ips.len() > 1 {
        for (s_idx, &strat) in strategies.iter().enumerate() {
            if pairs.len() >= cap {
                break;
            }
            let primary_ip = ips[s_idx % ips.len()];
            let alt_ip = ips[(s_idx + 1) % ips.len()];
            if alt_ip != primary_ip {
                pairs.push((alt_ip, strat));
            }
        }
    }
    pairs
}

async fn connect_tcp_happy_eyeballs(
    ips: &[IpAddr],
    port: u16,
    stagger_step: Duration,
    per_socket_timeout: Duration,
    total_budget: Duration,
) -> Result<TcpStream> {
    let mut tcp_set = JoinSet::new();
    for (idx, &ip) in ips.iter().enumerate() {
        let stagger = stagger_step.saturating_mul(idx as u32);
        tcp_set.spawn(async move {
            if !stagger.is_zero() {
                tokio::time::sleep(stagger).await;
            }
            match tokio::time::timeout(
                per_socket_timeout,
                TcpStream::connect(SocketAddr::new(ip, port)),
            )
            .await
            {
                Ok(Ok(tcp)) => Ok(tcp),
                Ok(Err(e)) => Err(anyhow!("TCP {ip}:{port} -> {e}")),
                Err(_) => Err(anyhow!("TCP timeout {ip}:{port}")),
            }
        });
    }
    let deadline = tokio::time::Instant::now() + total_budget;
    let mut last_err = None;
    loop {
        match tokio::time::timeout_at(deadline, tcp_set.join_next()).await {
            Ok(Some(Ok(Ok(tcp)))) => {
                tcp_set.abort_all();
                return Ok(tcp);
            }
            Ok(Some(Ok(Err(e)))) => last_err = Some(e),
            Ok(Some(Err(e))) => last_err = Some(anyhow!("TCP task: {e}")),
            Ok(None) => break,
            Err(_) => {
                tcp_set.abort_all();
                last_err.get_or_insert_with(|| anyhow!("TCP Happy-Eyeballs timeout"));
                break;
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("No candidate IPs to connect")))
}

/// Validates a user-provided custom HTTPS DoH endpoint URL (no credentials, query, or fragment).
pub fn validate_doh_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Адрес DoH-сервера пуст"));
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(anyhow!(
            "Адрес DoH-сервера содержит пробелы или управляющие символы"
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|_| {
        anyhow!("Неверный формат DoH URL (пример: https://dns.adguard-dns.com/resolve)")
    })?;
    if parsed.scheme() != "https" {
        return Err(anyhow!("Кастомный DoH должен использовать HTTPS (https://...)"));
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err(anyhow!("В адресе DoH не указан хост"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(anyhow!(
            "Адрес DoH не должен содержать логин или пароль"
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(anyhow!(
            "Адрес DoH не должен содержать query-параметры или фрагмент"
        ));
    }
    Ok(trimmed.to_string())
}

/// Classifies a network/TLS/DNS/proxy error message into a concise diagnostic category.
pub fn classify_network_error(err: &str) -> &'static str {
    let lower = err.to_ascii_lowercase();
    if lower.contains("certificate")
        || lower.contains("invalidcert")
        || lower.contains("unknownissuer")
    {
        "TLS certificate"
    } else if lower.contains("10054")
        || lower.contains("connection reset")
        || lower.contains("forcibly closed")
    {
        "TLS/TCP reset (10054)"
    } else if lower.contains("unexpected eof")
        || lower.contains("close_notify")
        || lower.contains("eof")
    {
        "TLS EOF"
    } else if lower.contains("tls timeout") || lower.contains("handshake timeout") {
        "TLS timeout"
    } else if lower.contains("tls") || lower.contains("handshake") || lower.contains("alert") {
        "TLS handshake"
    } else if lower.contains("socks5")
        || lower.contains("proxy")
        || lower.contains("connect rejected")
    {
        "Proxy error"
    } else if lower.contains("tcp timeout")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("deadline")
    {
        "Timeout"
    } else if lower.contains("10061") || lower.contains("connection refused") {
        "TCP refused"
    } else if lower.contains("could not resolve")
        || lower.contains("dns")
        || lower.contains("lookup")
    {
        "DNS error"
    } else if lower.contains("tcp") {
        "TCP error"
    } else {
        "Network error"
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn redirect_secret_names_are_case_insensitive_and_decoded() {
        let secret = Url::parse("https://example.com/?%41CCESS_TOKEN=fixture").unwrap();
        let signed = Url::parse("https://example.com/?signature=cdn&expires=123").unwrap();
        assert!(redirect_has_api_secret(&secret));
        assert!(!redirect_has_api_secret(&signed));
    }

    #[test]
    fn json_type_error_does_not_echo_response_value() {
        let response = HttpResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: Bytes::from_static(b"\"fixture-secret\""),
        };
        let error = response.json::<u64>().unwrap_err();
        assert!(!format!("{error:#}").contains("fixture-secret"));
    }

    #[tokio::test]
    async fn http_error_does_not_expose_signed_url_or_response_body() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = client.read(&mut request).await.unwrap();
            client.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 14\r\nConnection: close\r\n\r\nfixture-secret").await.unwrap();
        });
        let config = NetConfig {
            mode: NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        };
        let client = NetClient::new(config);
        let error = client
            .get_json::<serde_json::Value>(
                &format!("http://127.0.0.1:{port}/?signature=fixture-secret"),
                &[],
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("403"));
        assert!(!format!("{error:#}").contains("fixture-secret"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn connection_pool_evicts_least_recently_used_entry() {
        async fn make_ready_sender()
        -> (http1::SendRequest<Full<Bytes>>, tokio::task::JoinHandle<()>) {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let srv = tokio::spawn(async move {
                let (_sock, _) = listener.accept().await.unwrap();
                tokio::time::sleep(Duration::from_secs(5)).await;
            });
            let stream = TcpStream::connect(addr).await.unwrap();
            let (sender, conn) = http1::handshake(TokioIo::new(stream)).await.unwrap();
            tokio::spawn(async move {
                let _ = conn.await;
            });
            (sender, srv)
        }

        let pool = ConnectionPool::new();
        let now = Instant::now();
        let k_old = PoolKey {
            scheme: "https".into(),
            host: "old.example".into(),
            port: 443,
        };
        let k_mid = PoolKey {
            scheme: "https".into(),
            host: "mid.example".into(),
            port: 443,
        };
        let k_new = PoolKey {
            scheme: "https".into(),
            host: "new.example".into(),
            port: 443,
        };

        let (s1, h1) = make_ready_sender().await;
        let (s2, h2) = make_ready_sender().await;
        let (s3, h3) = make_ready_sender().await;

        pool.put_at(k_old.clone(), s1, now - Duration::from_secs(20), 2);
        pool.put_at(k_mid.clone(), s2, now - Duration::from_secs(5), 2);
        // Inserting a 3rd connection into a pool of max_total=2 must evict `k_old`, keeping `k_mid` and `k_new`.
        pool.put_at(k_new.clone(), s3, now, 2);

        assert!(
            pool.take(&k_old).is_none(),
            "oldest connection must be evicted"
        );
        assert!(pool.take(&k_mid).is_some(), "newer connection must remain");
        assert!(pool.take(&k_new).is_some(), "newest connection must remain");

        let (s_stale, h4) = make_ready_sender().await;
        let old_gen = pool.generation();
        pool.clear();
        pool.put(old_gen, k_new.clone(), s_stale);
        assert!(
            pool.take(&k_new).is_none(),
            "stale connection from previous route generation must not re-enter pool"
        );

        h1.abort();
        h2.abort();
        h3.abort();
        h4.abort();
    }

    #[test]
    fn proxy_and_relay_url_validation_rejects_bad_inputs() {
        assert!(validate_proxy_url("socks5://127.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_proxy_url("https://proxy.example.com:8443").is_ok());
        assert!(validate_proxy_url("127.0.0.1:1080").is_ok());

        assert!(validate_proxy_url("").is_err());
        assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());
        assert!(validate_proxy_url("socks5://127.0.0.1:0").is_err());
        assert!(validate_proxy_url("http://127.0.0.1:notaport").is_err());
        assert!(validate_proxy_url("http://127.0.0.1:8080/path").is_err());
        assert!(validate_proxy_url("socks5://bad host:1080").is_err());

        assert!(validate_api_relay_url("https://relay.example.com").is_ok());
        assert!(validate_api_relay_url("http://relay.example.com").is_err());
        assert!(validate_api_relay_url("https://user:pass@relay.example.com").is_err());
        assert!(validate_api_relay_url("https://relay.example.com/?a=1").is_err());
    }

    #[tokio::test]
    async fn upstream_proxy_mode_uses_socks5_and_http_connect_and_never_falls_back() {
        // Target HTTP echo server
        let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target.local_addr().unwrap().port();
        let target_task = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut s, _) = target.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await;
            }
        });

        // 1. Local HTTP CONNECT proxy
        let http_proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http_proxy_port = http_proxy.local_addr().unwrap().port();
        let http_proxy_task = tokio::spawn(async move {
            let (mut c, _) = http_proxy.accept().await.unwrap();
            let mut req = Vec::new();
            let mut b = [0u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                if c.read(&mut b).await.unwrap() == 0 {
                    return;
                }
                req.push(b[0]);
            }
            let first = String::from_utf8_lossy(&req);
            let target_addr = first
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap();
            let mut up = TcpStream::connect(target_addr).await.unwrap();
            c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
        });

        let client_http = NetClient::new(NetConfig {
            mode: NetMode::UpstreamProxy,
            upstream_proxy: Some(format!("http://127.0.0.1:{http_proxy_port}")),
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        let resp = client_http
            .get_bytes(&format!("http://127.0.0.1:{target_port}/ping"), &[])
            .await
            .unwrap();
        assert_eq!(resp.body.as_ref(), b"ok");
        http_proxy_task.await.unwrap();

        // 2. Local SOCKS5 proxy
        let socks_proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_port = socks_proxy.local_addr().unwrap().port();
        let socks_task = tokio::spawn(async move {
            let (mut c, _) = socks_proxy.accept().await.unwrap();
            let mut hdr = [0u8; 2];
            c.read_exact(&mut hdr).await.unwrap();
            let mut methods = vec![0u8; hdr[1] as usize];
            c.read_exact(&mut methods).await.unwrap();
            c.write_all(&[0x05, 0x00]).await.unwrap();

            let mut head = [0u8; 4];
            c.read_exact(&mut head).await.unwrap();
            assert_eq!(head[3], 0x01); // IPv4 127.0.0.1
            let mut ip = [0u8; 4];
            c.read_exact(&mut ip).await.unwrap();
            let mut port_b = [0u8; 2];
            c.read_exact(&mut port_b).await.unwrap();
            let dst = SocketAddr::new(
                IpAddr::V4(std::net::Ipv4Addr::from(ip)),
                u16::from_be_bytes(port_b),
            );
            let mut up = TcpStream::connect(dst).await.unwrap();
            c.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
        });

        let client_socks = NetClient::new(NetConfig {
            mode: NetMode::UpstreamProxy,
            upstream_proxy: Some(format!("socks5://127.0.0.1:{socks_port}")),
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        let resp2 = client_socks
            .get_bytes(&format!("http://127.0.0.1:{target_port}/ping"), &[])
            .await
            .unwrap();
        assert_eq!(resp2.body.as_ref(), b"ok");
        socks_task.await.unwrap();

        // 3. UpstreamProxy with dead proxy must NEVER silently fall back to direct!
        let dead_port = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let client_dead = NetClient::new(NetConfig {
            mode: NetMode::UpstreamProxy,
            upstream_proxy: Some(format!("http://127.0.0.1:{dead_port}")),
            use_doh: false,
            use_cf_edge_pool: false,
            timeout_secs: 5,
            ..Default::default()
        });
        let err = client_dead
            .get_bytes(&format!("http://127.0.0.1:{target_port}/ping"), &[])
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("proxy") || format!("{err:#}").contains("Proxy"),
            "expected proxy error, got: {err:#}"
        );

        target_task.await.unwrap();
    }

    #[tokio::test]
    async fn auto_mode_falls_back_to_backup_proxy_when_direct_fails() {
        // Direct target port is closed (refused), while local proxy redirects to working target.
        let closed_port = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let working = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let working_port = working.local_addr().unwrap().port();
        let working_task = tokio::spawn(async move {
            let (mut s, _) = working.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nfallback",
                )
                .await;
        });

        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = proxy.local_addr().unwrap().port();
        let proxy_task = tokio::spawn(async move {
            let (mut c, _) = proxy.accept().await.unwrap();
            let mut req = Vec::new();
            let mut b = [0u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                if c.read(&mut b).await.unwrap() == 0 {
                    return;
                }
                req.push(b[0]);
            }
            let mut up = TcpStream::connect(("127.0.0.1", working_port))
                .await
                .unwrap();
            c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
        });

        let client = NetClient::new(NetConfig {
            mode: NetMode::AutoAntiBlock,
            upstream_proxy: Some(format!("http://127.0.0.1:{proxy_port}")),
            use_doh: false,
            use_cf_edge_pool: false,
            timeout_secs: 6,
            ..Default::default()
        });
        let resp = client
            .get_bytes(&format!("http://127.0.0.1:{closed_port}/test"), &[])
            .await
            .unwrap();
        assert_eq!(resp.body.as_ref(), b"fallback");
        assert_eq!(
            client.telemetry_snapshot().active_strategy,
            "Fallback Proxy"
        );
        proxy_task.await.unwrap();
        working_task.await.unwrap();
    }

    #[tokio::test]
    async fn auto_tls_failure_summarizes_all_attempts_not_only_last() {
        // Local listener that immediately closes (triggers TLS EOF / reset on every strategy).
        let dropper = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = dropper.local_addr().unwrap().port();
        let dropper_task = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = dropper.accept().await else {
                    break;
                };
                drop(s);
            }
        });

        let client = NetClient::new(NetConfig {
            mode: NetMode::AutoAntiBlock,
            use_doh: false,
            use_cf_edge_pool: false,
            timeout_secs: 6,
            ..Default::default()
        });
        let err = client.connect_and_tls("127.0.0.1", port).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("категории:"),
            "must summarize error categories: {msg}"
        );
        assert!(
            msg.contains("первая:") && msg.contains("последняя:"),
            "must include first & last attempt: {msg}"
        );
        dropper_task.abort();
    }

    #[test]
    fn mutation_requests_honor_preferred_fallback_proxy_without_retrying() {
        let client = NetClient::new(NetConfig {
            mode: NetMode::AutoAntiBlock,
            upstream_proxy: Some("http://127.0.0.1:8080".to_string()),
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        // Before any host prefers proxy: PUT does 1 direct attempt
        let (attempts, proxy, proxy_first) =
            client.request_route_plan("https", "api-v2.soundcloud.com", &Method::PUT);
        assert_eq!(attempts, 1);
        assert_eq!(proxy.as_deref(), Some("http://127.0.0.1:8080"));
        assert!(!proxy_first);

        // After GET proved fallback proxy works for api-v2.soundcloud.com:
        client.remember_proxy("api-v2.soundcloud.com", "http://127.0.0.1:8080");
        for method in [Method::PUT, Method::POST, Method::DELETE] {
            let (attempts, proxy, proxy_first) =
                client.request_route_plan("https", "api-v2.soundcloud.com", &method);
            assert_eq!(attempts, 1, "mutations must never blindly retry");
            assert_eq!(proxy.as_deref(), Some("http://127.0.0.1:8080"));
            assert!(
                proxy_first,
                "{method} must route through the proven fallback proxy"
            );
        }
    }

    #[test]
    fn browser_user_agent_sanitization_rejects_header_injection() {
        let client = NetClient::new(NetConfig::default());
        client.set_browser_user_agent(Some(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/142.0.0.0".to_string(),
        ));
        assert_eq!(
            client.browser_user_agent().as_deref(),
            Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/142.0.0.0")
        );
        client.set_browser_user_agent(Some("Mozilla/5.0\r\nX-Injected: evil".to_string()));
        assert!(client.browser_user_agent().is_none());
    }

    #[tokio::test]
    async fn no_duplicate_accept_header() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            )
            .await
            .unwrap();
            req
        });
        let client = NetClient::new(NetConfig {
            mode: NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        let resp = client
            .get_bytes(
                &format!("http://127.0.0.1:{port}/test"),
                &[("Accept", "application/json, text/javascript, */*; q=0.01")],
            )
            .await
            .unwrap();
        assert_eq!(resp.body.as_ref(), b"ok");
        let raw_req = server.await.unwrap();
        let accept_lines: Vec<_> = raw_req
            .lines()
            .filter(|l| l.to_ascii_lowercase().starts_with("accept:"))
            .collect();
        assert_eq!(
            accept_lines.len(),
            1,
            "must NOT send duplicate Accept headers: {raw_req}"
        );
        assert!(
            accept_lines[0].contains("application/json"),
            "must preserve caller Accept header: {accept_lines:?}"
        );
        assert!(
            raw_req
                .to_ascii_lowercase()
                .contains("accept-encoding: gzip, deflate, br"),
            "must advertise brotli support: {raw_req}"
        );
    }

    #[tokio::test]
    async fn http2_alpn_and_h2_roundtrip() {
        // 1. Verify TLS config advertises h2 before http/1.1 while h1 config stays http/1.1-only.
        let client = NetClient::new(NetConfig {
            mode: NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        assert_eq!(
            client.tls_config.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
        assert_eq!(
            client.tls_config_h1.alpn_protocols,
            vec![b"http/1.1".to_vec()]
        );

        // 2. Verify Brotli decompression in decode_content_encoding.
        // RFC 7932 valid Brotli stream for "hello brotli":
        // WBITS=16 (1b: 0), ISLAST=0 (1b: 0), MNIBBLES=4 (2b: 00), MLEN-1=11 (16b: 0x000B),
        // ISUNCOMPRESSED=1 (1b: 1), 3 zero pad bits -> [0xB0, 0x00, 0x10], raw payload,
        // then empty final meta-block ISLAST=1, ISEMPTY=1 -> [0x03].
        let mut br_stream = Vec::new();
        let plain = b"hello brotli";
        br_stream.extend_from_slice(&[0xB0, 0x00, 0x10]);
        br_stream.extend_from_slice(plain);
        br_stream.push(0x03);
        let mut br_headers = HeaderMap::new();
        br_headers.insert("content-encoding", HeaderValue::from_static("br"));
        let decoded = decode_content_encoding(&br_headers, Bytes::from(br_stream)).unwrap();
        assert_eq!(decoded.as_ref(), plain);

        // Empty bodies (e.g. 204 No Content on track like) with compressed Content-Encoding must not fail.
        for enc_val in ["gzip", "deflate", "br"] {
            let mut h = HeaderMap::new();
            h.insert("content-encoding", HeaderValue::from_static(enc_val));
            let empty = decode_content_encoding(&h, Bytes::new())
                .expect("empty body must not fail decompression");
            assert!(empty.is_empty());
        }
        // Unknown token containing substring "br" must not falsely trigger Brotli decoder.
        let mut brand_hdr = HeaderMap::new();
        brand_hdr.insert("content-encoding", HeaderValue::from_static("x-brand"));
        assert_eq!(
            decode_content_encoding(&brand_hdr, Bytes::from_static(b"raw")).unwrap().as_ref(),
            b"raw"
        );

        // 3. Verify real HTTP/2 framing, multiplexing, and pool reuse via hyper::client::conn::http2.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let h2_conn = hyper::server::conn::http2::Builder::new(TokioExecutor::new());
            let service = hyper::service::service_fn(|req: Request<hyper::body::Incoming>| async move {
                assert_eq!(req.version(), http::Version::HTTP_2);
                assert!(
                    !req.headers().contains_key("connection"),
                    "HTTP/2 requests must not send Connection header"
                );
                let body = format!("h2:{}", req.uri().path());
                Ok::<_, std::convert::Infallible>(hyper::Response::new(Full::new(Bytes::from(body))))
            });
            let _ = h2_conn.serve_connection(TokioIo::new(tcp), service).await;
        });

        let tcp = TcpStream::connect(addr).await.unwrap();
        let (sender, conn) = http2::Builder::new(TokioExecutor::new())
            .handshake(TokioIo::new(tcp))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let key = PoolKey {
            scheme: "https".into(),
            host: "h2.local.test".into(),
            port: addr.port(),
        };
        let pool_gen = client.pool.generation();
        client.pool.put(pool_gen, key.clone(), PooledSender::Http2(sender));

        for path in ["/one", "/two"] {
            let (pg, pooled, already_in_pool) = client.pool.take(&key).expect("H2 connection in pool");
            assert!(pooled.is_h2());
            assert!(already_in_pool);
            let req = Request::builder()
                .method(Method::GET)
                .uri(format!("https://h2.local.test:{}{path}", addr.port()))
                .body(Full::new(Bytes::new()))
                .unwrap();
            let resp = client
                .send_on_connection(pooled, req, Some((&key, pg)), already_in_pool)
                .await
                .unwrap();
            assert_eq!(resp.status, StatusCode::OK);
            assert_eq!(resp.body.as_ref(), format!("h2:{path}").as_bytes());
        }
        server.abort();
    }
}
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
static DOWNLOAD_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const POOL_IDLE_TTL: Duration = Duration::from_secs(45);
const POOL_MAX_PER_HOST: usize = 6;
const POOL_MAX_TOTAL: usize = 48;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PoolKey {
    scheme: String,
    host: String,
    port: u16,
}

enum PooledSender {
    Http1(http1::SendRequest<Full<Bytes>>),
    Http2(http2::SendRequest<Full<Bytes>>),
}

impl From<http1::SendRequest<Full<Bytes>>> for PooledSender {
    fn from(s: http1::SendRequest<Full<Bytes>>) -> Self {
        Self::Http1(s)
    }
}

impl PooledSender {
    fn is_ready(&self) -> bool {
        match self {
            Self::Http1(s) => s.is_ready(),
            Self::Http2(s) => s.is_ready() && !s.is_closed(),
        }
    }

    fn is_h2(&self) -> bool {
        matches!(self, Self::Http2(_))
    }

    async fn send_request(
        &mut self,
        req: Request<Full<Bytes>>,
    ) -> std::result::Result<hyper::Response<hyper::body::Incoming>, hyper::Error> {
        match self {
            Self::Http1(s) => s.send_request(req).await,
            Self::Http2(s) => {
                s.ready().await?;
                s.send_request(req).await
            }
        }
    }
}

struct PooledConn {
    sender: PooledSender,
    last_used: Instant,
}

struct ConnectionPool {
    idle: Mutex<HashMap<PoolKey, Vec<PooledConn>>>,
    generation: AtomicU64,
}

impl ConnectionPool {
    fn new() -> Self {
        Self {
            idle: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(1),
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn take(&self, key: &PoolKey) -> Option<(u64, PooledSender, bool)> {
        let pool_gen = self.generation();
        let mut map = self.idle.lock();
        let list = map.get_mut(key)?;
        let now = Instant::now();
        // Prefer an active multiplexed HTTP/2 connection without removing it from the pool.
        for conn in list.iter_mut().rev() {
            if conn.last_used.elapsed() <= POOL_IDLE_TTL
                && let PooledSender::Http2(ref h2) = conn.sender
                && h2.is_ready()
                && !h2.is_closed()
            {
                conn.last_used = now;
                return Some((pool_gen, PooledSender::Http2(h2.clone()), true));
            }
        }
        while let Some(conn) = list.pop() {
            if conn.last_used.elapsed() <= POOL_IDLE_TTL && conn.sender.is_ready() {
                return Some((pool_gen, conn.sender, false));
            }
        }
        None
    }

    fn prune_closed(&self, key: &PoolKey) {
        let mut map = self.idle.lock();
        if let Some(list) = map.get_mut(key) {
            list.retain(|c| c.last_used.elapsed() <= POOL_IDLE_TTL && c.sender.is_ready());
            if list.is_empty() {
                map.remove(key);
            }
        }
    }

    fn put(&self, conn_gen: u64, key: PoolKey, sender: impl Into<PooledSender>) {
        if conn_gen != self.generation.load(Ordering::Acquire) {
            return;
        }
        self.put_at(key, sender.into(), Instant::now(), POOL_MAX_TOTAL);
    }

    fn put_at(
        &self,
        key: PoolKey,
        sender: impl Into<PooledSender>,
        now: Instant,
        max_total: usize,
    ) {
        let sender = sender.into();
        if !sender.is_ready() {
            return;
        }
        let mut map = self.idle.lock();
        let mut total = 0usize;
        for list in map.values_mut() {
            list.retain(|c| c.last_used.elapsed() <= POOL_IDLE_TTL && c.sender.is_ready());
            total += list.len();
        }
        map.retain(|_, v| !v.is_empty());

        while total >= max_total {
            // True LRU eviction: find the single oldest pooled connection across all hosts by `last_used`.
            let oldest_loc = map
                .iter()
                .flat_map(|(k, list)| {
                    list.iter()
                        .enumerate()
                        .map(move |(idx, conn)| (k.clone(), idx, conn.last_used))
                })
                .min_by_key(|(_, _, ts)| *ts)
                .map(|(k, idx, _)| (k, idx));
            if let Some((old_key, old_idx)) = oldest_loc {
                if let Some(list) = map.get_mut(&old_key) {
                    list.remove(old_idx);
                    total = total.saturating_sub(1);
                    if list.is_empty() {
                        map.remove(&old_key);
                    }
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        let entry = map.entry(key).or_default();
        if entry.len() >= POOL_MAX_PER_HOST
            && let Some((old_idx, _)) = entry.iter().enumerate().min_by_key(|(_, c)| c.last_used)
        {
            entry.remove(old_idx);
        }
        entry.push(PooledConn {
            sender,
            last_used: now,
        });
    }

    fn clear(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.idle.lock().clear();
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl HttpResponse {
    pub fn text(&self) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.body).into_owned())
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|error| {
            anyhow!(
                "JSON parse error (HTTP {}, line {}, column {})",
                self.status,
                error.line(),
                error.column()
            )
        })
    }
}

fn secret_query_parameter(name: &str) -> bool {
    [
        "oauth_token",
        "access_token",
        "track_authorization",
        "session_key",
        "api_secret",
    ]
    .iter()
    .any(|secret| name.eq_ignore_ascii_case(secret))
}

fn redirect_has_api_secret(next: &Url) -> bool {
    next.query_pairs()
        .any(|(key, _)| secret_query_parameter(&key))
}

fn credential_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("cookie")
        || name.eq_ignore_ascii_case("proxy-authorization")
}

struct PartialDownload(std::path::PathBuf);

impl Drop for PartialDownload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn replace_download(source: &std::path::Path, dest: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
        let dest: Vec<u16> = dest.as_os_str().encode_wide().chain([0]).collect();
        if unsafe {
            MoveFileExW(
                source.as_ptr(),
                dest.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    std::fs::rename(source, dest)
}

/// Core anti-block networking client (DoH + CloudFront Edge Pool + HTTP/2 Keep-Alive Pool + Auto-Probing TLS Desync).
pub struct NetClient {
    config: RwLock<NetConfig>,
    tls_config: Arc<rustls::ClientConfig>,
    tls: TlsConnector,
    tls_config_h1: Arc<rustls::ClientConfig>,
    tls_h1: TlsConnector,
    doh: DohResolver,
    cf_pool: CloudFrontEdgePool,
    strategies: StrategyCache,
    strategy_in_flight: Mutex<HashMap<HostGroup, Arc<watch::Sender<bool>>>>,
    strategy_delay_scale: Mutex<HashMap<(HostGroup, DesyncStrategy), u32>>,
    ws_health: RwLock<HashMap<String, (u64, Instant, bool)>>,
    working_proxies: RwLock<HashMap<String, Instant>>,
    pool: ConnectionPool,
    outbound_sem: Arc<Semaphore>,
    telemetry: Arc<NetTelemetry>,
    sc_cookies: RwLock<crate::sc_cookies::SoundCloudCookies>,
    browser_user_agent: RwLock<Option<String>>,
    #[cfg(windows)]
    self_weak: Weak<Self>,
    #[cfg(windows)]
    mutation_bridge: OnceCell<crate::LocalBridgeHandle>,
    #[cfg(windows)]
    winhttp: Arc<crate::winhttp_mut::WinHttpClient>,
}

impl NetClient {
    pub fn new(config: NetConfig) -> Arc<Self> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

        #[allow(deprecated)]
        let crypto_provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls_cfg_h1 = rustls::ClientConfig::builder_with_provider(crypto_provider.clone())
            .with_safe_default_protocol_versions()
            .expect("rustls default protocol versions")
            .with_root_certificates(roots.clone())
            .with_no_client_auth();
        tls_cfg_h1.alpn_protocols = vec![b"http/1.1".to_vec()];
        let tls_config_h1 = Arc::new(tls_cfg_h1);

        let mut tls_cfg = rustls::ClientConfig::builder_with_provider(crypto_provider)
            .with_safe_default_protocol_versions()
            .expect("rustls default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let tls_config = Arc::new(tls_cfg);

        let telemetry = Arc::new(NetTelemetry::new());
        telemetry.desync_active.store(
            config.mode == NetMode::AutoAntiBlock && config.desync != DesyncStrategy::Disabled,
            Ordering::Relaxed,
        );
        *telemetry.active_strategy.write() = config.desync.title().to_string();

        Arc::new_cyclic(|weak| {
            #[cfg(not(windows))]
            let _ = &weak;
            let strategies = StrategyCache::default();
        if let Some(ref profile) = config.network_profile_key {
            strategies.set_network_profile(profile.clone());
        }
        Self {
            config: RwLock::new(config),
            tls: TlsConnector::from(tls_config.clone()),
            tls_h1: TlsConnector::from(tls_config_h1.clone()),
            doh: DohResolver::new(tls_config_h1.clone()),
            cf_pool: CloudFrontEdgePool::new(tls_config_h1.clone()),
            strategies,
            strategy_in_flight: Mutex::new(HashMap::new()),
            strategy_delay_scale: Mutex::new(HashMap::new()),
            ws_health: RwLock::new(HashMap::new()),
            working_proxies: RwLock::new(HashMap::new()),
            pool: ConnectionPool::new(),
            outbound_sem: Arc::new(Semaphore::new(48)),
            tls_config,
            tls_config_h1,
            telemetry,
            sc_cookies: RwLock::new(Default::default()),
            browser_user_agent: RwLock::new(None),
            #[cfg(windows)]
            self_weak: weak.clone(),
            #[cfg(windows)]
            mutation_bridge: OnceCell::new(),
            #[cfg(windows)]
            winhttp: Arc::new(crate::winhttp_mut::WinHttpClient::new()),
            }
        })
    }

    pub fn replace_sc_cookies(&self, cookies: Vec<crate::SoundCloudCookie>) {
        self.sc_cookies.write().replace(cookies);
    }

    pub fn update_sc_cookies(&self, cookies: Vec<crate::SoundCloudCookie>) {
        self.sc_cookies.write().update(cookies);
    }

    pub fn clear_sc_cookies(&self) {
        self.replace_sc_cookies(Vec::new());
        *self.browser_user_agent.write() = None;
    }

    pub fn sc_cookie_value(&self, url: &str, name: &str) -> Option<String> {
        let parsed = Url::parse(url).ok()?;
        self.sc_cookies.read().cookie_value(&parsed, name)
    }

    pub fn export_sc_cookies(&self) -> Vec<crate::SoundCloudCookie> {
        self.sc_cookies.read().export_cookies()
    }

    pub fn sc_cookies_revision(&self) -> u64 {
        self.sc_cookies.read().revision()
    }

    pub fn set_browser_user_agent(&self, ua: Option<String>) {
        let sanitized = ua.and_then(|raw| {
            let trimmed = raw.trim();
            (trimmed.len() >= 16
                && trimmed.len() <= 512
                && trimmed.bytes().all(|b| (0x20..=0x7E).contains(&b)))
            .then(|| trimmed.to_string())
        });
        *self.browser_user_agent.write() = sanitized;
    }

    pub fn browser_user_agent(&self) -> Option<String> {
        self.browser_user_agent.read().clone()
    }

    pub fn config(&self) -> NetConfig {
        self.config.read().clone()
    }

    pub fn update_config(&self, new_cfg: NetConfig) {
        self.telemetry.desync_active.store(
            new_cfg.mode == NetMode::AutoAntiBlock && new_cfg.desync != DesyncStrategy::Disabled,
            Ordering::Relaxed,
        );
        *self.telemetry.active_strategy.write() = new_cfg.desync.title().to_string();
        if let Some(ref profile) = new_cfg.network_profile_key {
            self.strategies.set_network_profile(profile.clone());
        } else {
            self.strategies.set_network_profile("default");
        }
        *self.config.write() = new_cfg;
        self.doh.clear_cache();
        self.cf_pool.clear();
        self.strategies.clear();
        self.strategy_delay_scale.lock().clear();
        self.ws_health.write().clear();
        self.pool.clear();
        self.working_proxies.write().clear();
        #[cfg(windows)]
        self.winhttp.invalidate_session();
    }

    pub fn export_strategy_cache(&self) -> Vec<PersistedStrategyEntry> {
        self.strategies.export_persisted()
    }

    pub fn import_strategy_cache(&self, entries: &[PersistedStrategyEntry]) {
        self.strategies.import_persisted(entries);
        if let Some(first) = entries.first() {
            *self.telemetry.active_strategy.write() = first.strategy.title().to_string();
        }
    }

    pub fn telemetry(&self) -> Arc<NetTelemetry> {
        self.telemetry.clone()
    }

    pub fn telemetry_snapshot(&self) -> NetTelemetrySnapshot {
        self.telemetry.snapshot()
    }

    pub fn tls_config(&self) -> Arc<rustls::ClientConfig> {
        self.tls_config.clone()
    }

    /// Прогревает и кэширует рабочую стратегию обхода и чистый IP для хоста (используется локальным мостом для браузера).
    pub fn invalidate_host_strategy(&self, host: &str) {
        self.strategies.invalidate(HostGroup::from_host(host));
        if is_cloudfront_soundcloud_host(host)
            && let Some(edge) = self.cf_pool.cached_edge()
        {
            self.cf_pool.mark_bad(edge.ip);
        }
    }

    pub async fn ensure_strategy_for_host(&self, host: &str, port: u16) {
        let cfg = self.config();
        if cfg.mode != NetMode::AutoAntiBlock || port != 443 {
            return;
        }
        let group = HostGroup::from_host(host);
        if self.strategies.get(group).is_some() {
            return;
        }
        // Single-flight deduplication per HostGroup so simultaneous browser CONNECTs share one probe race.
        let leader = {
            let mut map = self.strategy_in_flight.lock();
            if let Some(existing) = map.get(&group) {
                Err(existing.subscribe())
            } else {
                let (tx, _rx) = watch::channel(false);
                let tx = Arc::new(tx);
                map.insert(group, tx.clone());
                Ok(tx)
            }
        };
        match leader {
            Ok(tx) => {
                struct Guard<'a> {
                    map: &'a Mutex<HashMap<HostGroup, Arc<watch::Sender<bool>>>>,
                    group: HostGroup,
                    tx: Arc<watch::Sender<bool>>,
                }
                impl Drop for Guard<'_> {
                    fn drop(&mut self) {
                        self.map.lock().remove(&self.group);
                        let _ = self.tx.send(true);
                    }
                }
                let _guard = Guard {
                    map: &self.strategy_in_flight,
                    group,
                    tx,
                };
                if self.strategies.get(group).is_none() {
                    let _ = self.connect_and_tls(host, port).await;
                }
            }
            Err(mut rx) => {
                let _ = tokio::time::timeout(
                    Duration::from_secs(12),
                    rx.wait_for(|done| *done),
                )
                .await;
            }
        }
    }

    /// Refreshes DNS + CDN edge/strategy caches and drops idle pooled sockets (used by 10-min background auto-refresh).
    pub async fn refresh_routes(&self) -> Result<u64> {
        self.doh.clear_cache();
        self.cf_pool.clear();
        self.strategies.clear();
        self.strategy_delay_scale.lock().clear();
        self.ws_health.write().clear();
        self.pool.clear();
        self.working_proxies.write().clear();
        #[cfg(windows)]
        self.winhttp.invalidate_session();
        self.probe_connectivity().await
    }

    /// Quick connectivity check: DoH + multi-strategy TLS handshake against `api-v2.soundcloud.com`.
    pub async fn probe_connectivity(&self) -> Result<u64> {
        let cfg = self.config();
        *self.telemetry.status_label.write() = "Probing SoundCloud route...".to_string();
        *self.telemetry.last_error.write() = None;

        let start = Instant::now();
        let res = match cfg.mode {
            NetMode::AutoAntiBlock => {
                let doh_ips = self
                    .doh
                    .resolve_with_custom(
                        "api-v2.soundcloud.com",
                        cfg.use_doh,
                        cfg.desync,
                        cfg.custom_doh_url.as_deref(),
                    )
                    .await
                    .unwrap_or_default();
                *self.telemetry.doh_provider.write() = self.doh.last_provider();

                if cfg.use_cf_edge_pool
                    && let Some(edge) = self
                        .cf_pool
                        .probe_best_edge(&doh_ips, "api-v2.soundcloud.com", cfg.desync)
                        .await
                {
                    self.strategies.record(
                        HostGroup::Api,
                        edge.strategy,
                        Some(edge.ip),
                        edge.latency_ms,
                    );
                    *self.telemetry.active_edge_ip.write() = Some(edge.ip.to_string());
                    *self.telemetry.active_strategy.write() = edge.strategy.title().to_string();
                    self.telemetry
                        .edge_latency_ms
                        .store(edge.latency_ms, Ordering::Relaxed);
                    self.telemetry.connected_ok.store(true, Ordering::Relaxed);
                    *self.telemetry.status_label.write() = format!(
                        "Active · {} ({} ms) · {}",
                        edge.ip,
                        edge.latency_ms,
                        edge.strategy.title()
                    );
                    return Ok(edge.latency_ms);
                }

                self.connect_and_tls("api-v2.soundcloud.com", 443)
                    .await
                    .map(|_| start.elapsed().as_millis().max(1) as u64)
            }
            NetMode::Direct | NetMode::UpstreamProxy | NetMode::WsProxy | NetMode::MtprotoProxy => {
                self.connect_and_tls("api-v2.soundcloud.com", 443)
                    .await
                    .map(|_| start.elapsed().as_millis().max(1) as u64)
            }
        };

        match res {
            Ok(ms) => {
                self.telemetry.edge_latency_ms.store(ms, Ordering::Relaxed);
                self.telemetry.connected_ok.store(true, Ordering::Relaxed);
                let strat = self.telemetry.active_strategy.read().clone();
                *self.telemetry.status_label.write() = match cfg.mode {
                    NetMode::AutoAntiBlock => format!("Active · {strat} ({ms} ms)"),
                    NetMode::Direct => format!("Direct ({ms} ms)"),
                    NetMode::UpstreamProxy => format!("Upstream Proxy ({ms} ms)"),
                    NetMode::WsProxy => format!("WebSocket Proxy ({ms} ms)"),
                    NetMode::MtprotoProxy => "MTProto unsupported for SoundCloud".into(),
                };
                Ok(ms)
            }
            Err(e) => {
                self.telemetry.connected_ok.store(false, Ordering::Relaxed);
                *self.telemetry.last_error.write() = Some(e.to_string());
                *self.telemetry.status_label.write() =
                    "No route to SoundCloud (check diagnostics)".to_string();
                Err(e)
            }
        }
    }

    /// Detailed step-by-step connection diagnostics per stage and host:
    /// DNS -> TCP -> TLS for Website, Web Assets (bootstrap client_id), API, Media CDN, and Website HTTP fetch.
    pub async fn run_connection_diagnostics(&self) -> DiagnosticReport {
        let cfg = self.config();
        let mut steps = Vec::new();
        let mode_label = match cfg.mode {
            NetMode::AutoAntiBlock => {
                if cfg
                    .upstream_proxy
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    "Auto + Fallback Proxy"
                } else {
                    "AutoAntiBlock"
                }
            }
            NetMode::Direct => "Direct",
            NetMode::UpstreamProxy => "UpstreamProxy",
            NetMode::WsProxy => "WebSocketProxy",
            NetMode::MtprotoProxy => "MTProto (unsupported)",
        };

        let hosts = [
            ("Website", "soundcloud.com"),
            ("WebAssets", "a-v2.sndcdn.com"),
            ("API", "api-v2.soundcloud.com"),
            ("MediaCDN", "cf-hls-media.sndcdn.com"),
        ];

        // Stage 1: DNS Resolution per host
        let t_dns_all = Instant::now();
        let mut resolved_map: HashMap<&'static str, Vec<IpAddr>> = HashMap::new();
        let mut dns_ok_all = true;
        for (label, host) in hosts {
            let t0 = Instant::now();
            if matches!(
                cfg.mode,
                NetMode::UpstreamProxy | NetMode::WsProxy | NetMode::MtprotoProxy
            ) {
                let proxy_res = cfg
                    .upstream_proxy
                    .as_deref()
                    .map(validate_proxy_url)
                    .unwrap_or_else(|| Err(anyhow!("Прокси не указан")));
                let ok = proxy_res.is_ok();
                if !ok {
                    dns_ok_all = false;
                }
                steps.push(DiagnosticStep {
                    name: format!("DNS · {label} ({host})"),
                    ok,
                    latency_ms: t0.elapsed().as_millis().max(1) as u64,
                    detail: match proxy_res {
                        Ok(_) => "Резолвинг делегирован прокси".to_string(),
                        Err(e) => format!("{e:#}"),
                    },
                    stage: "DNS".to_string(),
                    host: host.to_string(),
                    route: mode_label.to_string(),
                    attempts: 1,
                    error_category: (!ok).then(|| "Proxy config".to_string()),
                });
                continue;
            }
            let res = self.resolve_candidate_ips(host, &cfg).await;
            let ms = t0.elapsed().as_millis().max(1) as u64;
            match res {
                Ok(ips) => {
                    let detail = format!("{} -> {} IP(s)", self.doh.last_provider(), ips.len());
                    resolved_map.insert(host, ips);
                    steps.push(DiagnosticStep {
                        name: format!("DNS · {label} ({host})"),
                        ok: true,
                        latency_ms: ms,
                        detail,
                        stage: "DNS".to_string(),
                        host: host.to_string(),
                        route: self.doh.last_provider(),
                        attempts: 1,
                        error_category: None,
                    });
                }
                Err(e) => {
                    dns_ok_all = false;
                    let msg = format!("{e:#}");
                    steps.push(DiagnosticStep {
                        name: format!("DNS · {label} ({host})"),
                        ok: false,
                        latency_ms: ms,
                        detail: msg.clone(),
                        stage: "DNS".to_string(),
                        host: host.to_string(),
                        route: self.doh.last_provider(),
                        attempts: 1,
                        error_category: Some(classify_network_error(&msg).to_string()),
                    });
                }
            }
        }
        let ms_doh = t_dns_all.elapsed().as_millis().max(1) as u64;
        let doh_provider = self.doh.last_provider();
        *self.telemetry.doh_provider.write() = doh_provider.clone();

        // Stage 2: TCP Reachability (:443) per host
        let mut api_tcp_ok = false;
        let mut cdn_tcp_ok = false;
        for (label, host) in hosts {
            let t0 = Instant::now();
            if matches!(
                cfg.mode,
                NetMode::UpstreamProxy | NetMode::WsProxy | NetMode::MtprotoProxy
            ) {
                let res = self.connect_transport_tcp(host, 443).await;
                let ms = t0.elapsed().as_millis().max(1) as u64;
                let ok = res.is_ok();
                if host == "api-v2.soundcloud.com" {
                    api_tcp_ok = ok;
                } else if host == "cf-hls-media.sndcdn.com" {
                    cdn_tcp_ok = ok;
                }
                let err_msg = res.err().map(|e| format!("{e:#}"));
                steps.push(DiagnosticStep {
                    name: format!("TCP · {label} ({host}:443)"),
                    ok,
                    latency_ms: ms,
                    detail: err_msg
                        .clone()
                        .unwrap_or_else(|| "Proxy tunnel OK".to_string()),
                    stage: "TCP".to_string(),
                    host: host.to_string(),
                    route: "UpstreamProxy".to_string(),
                    attempts: 1,
                    error_category: err_msg
                        .as_deref()
                        .map(|m| classify_network_error(m).to_string()),
                });
                continue;
            }
            let candidates = resolved_map.get(host).cloned().unwrap_or_default();
            let mut ok = false;
            let mut attempts = 0u32;
            let mut last_err = None;
            let mut winner_ip = None;
            for ip in candidates.into_iter().take(2) {
                attempts += 1;
                match tokio::time::timeout(
                    Duration::from_secs(3),
                    TcpStream::connect(SocketAddr::new(ip, 443)),
                )
                .await
                {
                    Ok(Ok(_)) => {
                        ok = true;
                        winner_ip = Some(ip);
                        break;
                    }
                    Ok(Err(e)) => last_err = Some(format!("TCP {ip}:443 -> {e}")),
                    Err(_) => last_err = Some(format!("TCP timeout {ip}:443")),
                }
            }
            if host == "api-v2.soundcloud.com" {
                api_tcp_ok = ok;
            } else if host == "cf-hls-media.sndcdn.com" {
                cdn_tcp_ok = ok;
            }
            let ms = t0.elapsed().as_millis().max(1) as u64;
            steps.push(DiagnosticStep {
                name: format!("TCP · {label} ({host}:443)"),
                ok,
                latency_ms: ms,
                detail: if let Some(ip) = winner_ip {
                    format!("Connected to {ip}:443 ({attempts} attempt(s))")
                } else {
                    last_err
                        .clone()
                        .unwrap_or_else(|| "No candidate IPs".to_string())
                },
                stage: "TCP".to_string(),
                host: host.to_string(),
                route: mode_label.to_string(),
                attempts: attempts.max(1),
                error_category: (!ok).then(|| {
                    classify_network_error(last_err.as_deref().unwrap_or("DNS error")).to_string()
                }),
            });
        }

        // Stage 3: TLS Handshake per host
        let mut api_ok = false;
        let mut audio_cdn_ok = false;
        let mut assets_ok = false;
        let mut api_latency_ms = 0u64;
        let mut cdn_latency_ms = 0u64;
        let mut assets_latency_ms = 0u64;

        for (label, host, group) in [
            ("Website", "soundcloud.com", HostGroup::Website),
            (
                "WebAssets (client_id)",
                "a-v2.sndcdn.com",
                HostGroup::WebAssets,
            ),
            ("API", "api-v2.soundcloud.com", HostGroup::Api),
            (
                "MediaCDN",
                "cf-hls-media.sndcdn.com",
                HostGroup::CloudFrontCdn,
            ),
        ] {
            let t0 = Instant::now();
            self.strategies.invalidate(group);
            let res = self.connect_and_tls_detailed(host, 443).await;
            let ms = t0.elapsed().as_millis().max(1) as u64;
            match res {
                Ok((_, route_used, attempts)) => {
                    match group {
                        HostGroup::Api => {
                            api_ok = true;
                            api_latency_ms = ms;
                        }
                        HostGroup::CloudFrontCdn => {
                            audio_cdn_ok = true;
                            cdn_latency_ms = ms;
                        }
                        HostGroup::WebAssets => {
                            assets_ok = true;
                            assets_latency_ms = ms;
                        }
                        _ => {}
                    }
                    steps.push(DiagnosticStep {
                        name: format!("TLS · {label} ({host})"),
                        ok: true,
                        latency_ms: ms,
                        detail: format!("Route: {route_used} · {attempts} attempt(s)"),
                        stage: "TLS".to_string(),
                        host: host.to_string(),
                        route: route_used,
                        attempts,
                        error_category: None,
                    });
                }
                Err((err, route_summary, attempts, cat)) => {
                    match group {
                        HostGroup::Api => api_latency_ms = ms,
                        HostGroup::CloudFrontCdn => cdn_latency_ms = ms,
                        HostGroup::WebAssets => assets_latency_ms = ms,
                        _ => {}
                    }
                    steps.push(DiagnosticStep {
                        name: format!("TLS · {label} ({host})"),
                        ok: false,
                        latency_ms: ms,
                        detail: format!("{err:#}"),
                        stage: "TLS".to_string(),
                        host: host.to_string(),
                        route: route_summary,
                        attempts,
                        error_category: Some(cat),
                    });
                }
            }
        }

        // Stage 4: Website HTTP Fetch (bootstrap check)
        let t4 = Instant::now();
        let http_res = self
            .get_bytes("https://soundcloud.com/robots.txt", &[])
            .await;
        let website_latency_ms = t4.elapsed().as_millis().max(1) as u64;
        let website_ok = match http_res {
            Ok(r) => {
                let ok = r.status.is_success() || r.status.is_redirection();
                steps.push(DiagnosticStep {
                    name: "HTTP · Website (soundcloud.com)".to_string(),
                    ok,
                    latency_ms: website_latency_ms,
                    detail: format!("HTTP {} ({} bytes)", r.status.as_u16(), r.body.len()),
                    stage: "HTTP".to_string(),
                    host: "soundcloud.com".to_string(),
                    route: self.telemetry.active_strategy.read().clone(),
                    attempts: 1,
                    error_category: (!ok).then(|| format!("HTTP {}", r.status.as_u16())),
                });
                ok
            }
            Err(e) => {
                let msg = format!("{e:#}");
                steps.push(DiagnosticStep {
                    name: "HTTP · Website (soundcloud.com)".to_string(),
                    ok: false,
                    latency_ms: website_latency_ms,
                    detail: msg.clone(),
                    stage: "HTTP".to_string(),
                    host: "soundcloud.com".to_string(),
                    route: mode_label.to_string(),
                    attempts: 1,
                    error_category: Some(classify_network_error(&msg).to_string()),
                });
                false
            }
        };

        let ip_block_suspected = !api_tcp_ok || !cdn_tcp_ok;
        let overall_ok = api_ok && audio_cdn_ok && website_ok && assets_ok;
        let active_strategy = self.telemetry.active_strategy.read().clone();
        let cached_cf = self.cf_pool.cached_edge();
        let cf_edge_ip = cached_cf
            .as_ref()
            .map(|e| e.ip.to_string())
            .or_else(|| self.telemetry.active_edge_ip.read().clone());
        let cf_edge_ping_ms = cached_cf.map(|e| e.latency_ms).or_else(|| {
            let ms = self.telemetry.edge_latency_ms.load(Ordering::Relaxed);
            (ms > 0).then_some(ms)
        });

        let recommendation = if overall_ok {
            format!(
                "Все этапы (DNS/TCP/TLS/HTTP для сайта, статики, API и CDN) пройдены через {active_strategy}."
            )
        } else if api_ok && audio_cdn_ok && (!website_ok || !assets_ok) {
            "API и аудио CDN доступны, но сайт или статика bootstrap (soundcloud.com / a-v2.sndcdn.com) недоступны. Укажи резервный прокси или публичный API-релей.".to_string()
        } else if ip_block_suspected {
            "Похоже на блокировку на уровне TCP/IP. Настрой резервный SOCKS5/HTTP(S) прокси в Настройках сети.".to_string()
        } else {
            "TCP устанавливается, но TLS сбрасывается (DPI RST/timeout) по всем стратегиям. Укажи резервный SOCKS5/HTTP(S) прокси.".to_string()
        };

        self.telemetry
            .connected_ok
            .store(overall_ok, Ordering::Relaxed);
        if overall_ok {
            *self.telemetry.last_error.write() = None;
        } else {
            *self.telemetry.last_error.write() = Some(recommendation.clone());
        }

        DiagnosticReport {
            overall_ok,
            doh_ok: dns_ok_all,
            api_ok,
            audio_cdn_ok,
            website_ok,
            assets_ok,
            ip_block_suspected,
            doh_provider,
            active_strategy,
            cf_edge_ip,
            cf_edge_ping_ms,
            doh_latency_ms: ms_doh,
            api_latency_ms,
            cdn_latency_ms,
            website_latency_ms,
            assets_latency_ms,
            steps,
            recommendation,
        }
    }

    async fn resolve_candidate_ips(&self, host: &str, cfg: &NetConfig) -> Result<Vec<IpAddr>> {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(vec![ip]);
        }

        let host_lc = host.to_ascii_lowercase();
        let mut pinned = Vec::new();
        for (pattern, raw_ip) in &cfg.pinned_ips {
            let pat = pattern.trim().to_ascii_lowercase();
            let matched = if let Some(suffix) = pat.strip_prefix("*.") {
                host_lc == suffix || host_lc.ends_with(&format!(".{suffix}"))
            } else {
                host_lc == pat
            };
            if matched
                && let Ok(ip) = raw_ip.trim().parse::<IpAddr>()
                && !pinned.contains(&ip)
            {
                pinned.push(ip);
            }
        }

        let doh_ips = if cfg.mode == NetMode::AutoAntiBlock {
            self.doh
                .resolve_with_custom(
                    host,
                    cfg.use_doh,
                    cfg.desync,
                    cfg.custom_doh_url.as_deref(),
                )
                .await
                .unwrap_or_default()
        } else {
            tokio::net::lookup_host((host, 443))
                .await
                .map(|it| it.map(|s| s.ip()).collect())
                .unwrap_or_default()
        };

        let mut ips = pinned;
        if cfg.mode == NetMode::AutoAntiBlock
            && cfg.use_cf_edge_pool
            && is_cloudfront_soundcloud_host(host)
        {
            if let Some(edge) = self.cf_pool.cached_edge()
                && !ips.contains(&edge.ip)
            {
                ips.push(edge.ip);
            }
            for ip in self.cf_pool.candidate_ips(&doh_ips) {
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
        } else {
            for ip in doh_ips {
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
        }

        if ips.is_empty() {
            let sys: Vec<IpAddr> = tokio::net::lookup_host((host, 443))
                .await
                .map(|it| it.map(|s| s.ip()).collect())
                .unwrap_or_default();
            ips = sys;
        }

        if ips.is_empty() {
            return Err(anyhow!("Could not resolve IP addresses for {host}"));
        }
        Ok(ips)
    }

    /// Opens a raw transport connection with DoH + CloudFront Edge + DesyncTcpStream (or upstream/fallback proxy).
    pub async fn connect_transport_tcp(&self, host: &str, port: u16) -> Result<TransportStream> {
        let cfg = self.config();
        let timeout = Duration::from_secs(cfg.timeout_secs.max(5));

        if cfg.mode == NetMode::UpstreamProxy {
            let proxy_url = cfg
                .upstream_proxy
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    anyhow!("Режим «Через прокси» включён, но адрес прокси не указан")
                })?;
            return tokio::time::timeout(
                timeout,
                connect_via_upstream_proxy(proxy_url, host, port, &self.tls_h1),
            )
            .await
            .context("Proxy connect timeout")?;
        }

        if cfg.mode == NetMode::MtprotoProxy {
            return Err(anyhow!(
                "MTProto обслуживает только Telegram и не может туннелировать HTTPS к SoundCloud. Выбери HTTP CONNECT, SOCKS5 или совместимый WebSocket-прокси."
            ));
        }

        if cfg.mode == NetMode::WsProxy {
            let ws_pool = cfg
                .ws_proxy
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("Режим «WS прокси» включён, но адрес прокси не указан"))?;
            let ws_res = tokio::time::timeout(
                timeout,
                self.connect_via_ws_pool(ws_pool, host, port, &cfg),
            )
            .await
            .context("WS proxy connect timeout")
            .and_then(|r| r.context("WS proxy connect failed"));
            match ws_res {
                Ok(stream) => return Ok(stream),
                Err(ws_err) if cfg.ws_fallback_direct => {
                    tracing::warn!(
                        "WS proxy pool failed for {host}:{port}, falling back to direct TCP: {ws_err:#}"
                    );
                    let ips = self.resolve_candidate_ips(host, &cfg).await?;
                    let strategy = if cfg.desync == DesyncStrategy::Auto {
                        DesyncStrategy::TlsHeaderSplitSni
                    } else {
                        cfg.desync
                    };
                    for ip in ips.into_iter().take(4) {
                        if let Ok(Ok(tcp)) = tokio::time::timeout(
                            Duration::from_secs(4),
                            TcpStream::connect(SocketAddr::new(ip, port)),
                        )
                        .await
                        {
                            *self.telemetry.active_strategy.write() =
                                "WS Fallback -> Direct Desync".to_string();
                            return Ok(TransportStream::Direct(DesyncTcpStream::new(tcp, strategy)));
                        }
                    }
                    return Err(ws_err);
                }
                Err(ws_err) => return Err(ws_err),
            }
        }

        let is_datadome_host = {
            let h = host.to_ascii_lowercase();
            h == "captcha-delivery.com"
                || h.ends_with(".captcha-delivery.com")
                || h == "datadome.co"
                || h.ends_with(".datadome.co")
        };
        if cfg.mode == NetMode::AutoAntiBlock
            && let Some(proxy_url) = self.fallback_proxy("https")
            && (self.prefers_proxy(host)
                || (is_datadome_host && self.prefers_proxy("api-v2.soundcloud.com")))
            && let Ok(Ok(stream)) = tokio::time::timeout(
                timeout,
                connect_via_upstream_proxy(&proxy_url, host, port, &self.tls_h1),
            )
            .await
        {
            *self.telemetry.active_strategy.write() = "Fallback Proxy".to_string();
            return Ok(stream);
        }

        let group = HostGroup::from_host(host);
        let strategy = if cfg.mode == NetMode::AutoAntiBlock {
            if cfg.desync == DesyncStrategy::Auto {
                self.strategies
                    .get(group)
                    .map(|r| r.strategy)
                    .unwrap_or(DesyncStrategy::TlsRecordSplit)
            } else {
                cfg.desync
            }
        } else {
            DesyncStrategy::Disabled
        };

        let preferred_ip = if cfg.mode == NetMode::AutoAntiBlock {
            self.strategies.get(group).and_then(|r| r.preferred_ip)
        } else {
            None
        };

        let direct_err;
        match self.resolve_candidate_ips(host, &cfg).await {
            Ok(mut ips) => {
                if let Some(pip) = preferred_ip
                    && ips.contains(&pip)
                    && !self.cf_pool.is_marked_bad(pip)
                {
                    ips.retain(|&x| x != pip);
                    ips.insert(0, pip);
                }

                let delay_scale = self
                    .strategy_delay_scale
                    .lock()
                    .get(&(group, strategy))
                    .copied()
                    .unwrap_or(1);
                // Parallel staggered Happy-Eyeballs TCP race across up to 6 candidates (300ms stagger, ~6s budget).
                match connect_tcp_happy_eyeballs(
                    &ips[..ips.len().min(6)],
                    port,
                    Duration::from_millis(300),
                    Duration::from_millis(3200),
                    Duration::from_secs(6),
                )
                .await
                {
                    Ok(tcp) => {
                        return Ok(TransportStream::Direct(
                            DesyncTcpStream::new_with_delay_scale(
                                tcp,
                                strategy,
                                delay_scale,
                            ),
                        ));
                    }
                    Err(e) => direct_err = Some(e),
                }
            }
            Err(e) => direct_err = Some(e),
        }

        // In AutoAntiBlock mode, fall back to configured WS proxy pool or backup HTTP/SOCKS5 proxy if direct TCP failed.
        if cfg.mode == NetMode::AutoAntiBlock
            && let Some(ws_pool) = cfg
                .ws_proxy
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            && let Ok(Ok(stream)) = tokio::time::timeout(
                timeout,
                self.connect_via_ws_pool(ws_pool, host, port, &cfg),
            )
            .await
        {
            *self.telemetry.active_strategy.write() = "Fallback WS Proxy".to_string();
            return Ok(stream);
        }

        if cfg.mode == NetMode::AutoAntiBlock
            && let Some(proxy_url) = cfg
                .upstream_proxy
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            match tokio::time::timeout(
                timeout,
                connect_via_upstream_proxy(proxy_url, host, port, &self.tls_h1),
            )
            .await
            {
                Ok(Ok(stream)) => {
                    *self.telemetry.active_strategy.write() = "Fallback Proxy".to_string();
                    return Ok(stream);
                }
                Ok(Err(pe)) => {
                    let base = direct_err
                        .map(|e| format!("{e:#}"))
                        .unwrap_or_else(|| format!("Direct TCP failed for {host}:{port}"));
                    return Err(anyhow!("{base}; fallback proxy failed: {pe:#}"));
                }
                Err(_) => {
                    let base = direct_err
                        .map(|e| format!("{e:#}"))
                        .unwrap_or_else(|| format!("Direct TCP failed for {host}:{port}"));
                    return Err(anyhow!("{base}; fallback proxy timeout"));
                }
            }
        }

        Err(direct_err.unwrap_or_else(|| anyhow!("Failed to connect to {host}:{port}")))
    }

    async fn connect_via_ws_pool(
        &self,
        raw_pool: &str,
        host: &str,
        port: u16,
        cfg: &NetConfig,
    ) -> Result<TransportStream> {
        let mut endpoints = crate::proxy_tunnel::parse_ws_proxy_pool(raw_pool);
        if endpoints.is_empty() {
            return Err(anyhow!("WS proxy pool is empty"));
        }
        // Rank previously working WS endpoints by lowest latency, pushing recently failed ones to the back.
        {
            let health = self.ws_health.read();
            endpoints.sort_by_key(|ep| match health.get(ep) {
                Some(&(ms, ts, true)) if ts.elapsed() < Duration::from_secs(600) => (0u8, ms),
                None => (1u8, 0),
                Some(&(_, ts, false)) if ts.elapsed() < Duration::from_secs(120) => (2u8, u64::MAX),
                Some(_) => (1u8, 0),
            });
        }
        let mut last_err = None;
        for ws_url in &endpoints {
            let start = Instant::now();
            // Try direct WS connect first, then (if wss:// failed and desync/DoH enabled) connect
            // the outer TCP stream through DesyncTcpStream + DoH to evade relay SNI blocking.
            match crate::proxy_tunnel::connect_via_ws_proxy(ws_url, host, port).await {
                Ok(tunnel) => {
                    let ms = start.elapsed().as_millis().max(1) as u64;
                    self.ws_health
                        .write()
                        .insert(ws_url.clone(), (ms, Instant::now(), true));
                    return Ok(TransportStream::WsTunnel(tunnel));
                }
                Err(err) => {
                    tracing::debug!("WS direct connect failed ({ws_url}): {err:#}");
                    if let Ok(parsed) = Url::parse(ws_url)
                        && parsed.scheme() == "wss"
                        && let Some(proxy_host) = parsed.host_str()
                    {
                        let proxy_port = parsed.port_or_known_default().unwrap_or(443);
                        let strategy = if cfg.desync == DesyncStrategy::Auto {
                            DesyncStrategy::TlsKeyShareSplit
                        } else {
                            cfg.desync
                        };
                        if strategy != DesyncStrategy::Disabled
                            && let Ok(ips) = self
                                .doh
                                .resolve_with_custom(
                                    proxy_host,
                                    cfg.use_doh,
                                    strategy,
                                    cfg.custom_doh_url.as_deref(),
                                )
                                .await
                        {
                            for ip in ips.into_iter().take(3) {
                                if let Ok(Ok(tcp)) = tokio::time::timeout(
                                    Duration::from_secs(4),
                                    TcpStream::connect(SocketAddr::new(ip, proxy_port)),
                                )
                                .await
                                {
                                    let wrapped = DesyncTcpStream::new(tcp, strategy);
                                    if let Ok(tunnel) =
                                        crate::proxy_tunnel::connect_via_ws_proxy_on_stream(
                                            ws_url,
                                            host,
                                            port,
                                            wrapped,
                                            self.tls_config_h1.clone(),
                                        )
                                        .await
                                    {
                                        let ms = start.elapsed().as_millis().max(1) as u64;
                                        self.ws_health
                                            .write()
                                            .insert(ws_url.clone(), (ms, Instant::now(), true));
                                        *self.telemetry.active_strategy.write() =
                                            "WS Proxy + DoH/SNI Desync".to_string();
                                        return Ok(TransportStream::WsTunnelDesync(Box::new(tunnel)));
                                    }
                                }
                            }
                        }
                    }
                    self.ws_health
                        .write()
                        .insert(ws_url.clone(), (u64::MAX, Instant::now(), false));
                    last_err = Some(err);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("All WS proxy endpoints failed")))
    }

    async fn try_single_tls(
        tls: TlsConnector,
        ip: IpAddr,
        port: u16,
        host: String,
        strategy: DesyncStrategy,
        timeout_ms: u64,
        delay_scale: u32,
    ) -> Result<(tokio_rustls::client::TlsStream<TransportStream>, u64)> {
        let start = Instant::now();
        let tcp = tokio::time::timeout(
            Duration::from_millis(timeout_ms.min(2800)),
            TcpStream::connect(SocketAddr::new(ip, port)),
        )
        .await
        .map_err(|_| anyhow!("TCP timeout {ip}:{port}"))?
        .map_err(|e| anyhow!("TCP error {ip}:{port}: {e}"))?;

        let wrapped = TransportStream::Direct(DesyncTcpStream::new_with_delay_scale(
            tcp,
            strategy,
            delay_scale,
        ));
        let sni = ServerName::try_from(host.clone())
            .map_err(|_| anyhow!("Invalid SNI hostname: {host}"))?;
        let stream =
            tokio::time::timeout(Duration::from_millis(timeout_ms), tls.connect(sni, wrapped))
                .await
                .map_err(|_| anyhow!("TLS timeout ({} on {ip})", strategy.title()))?
                .map_err(|e| anyhow!("TLS handshake error ({} on {ip}): {e}", strategy.title()))?;

        Ok((stream, start.elapsed().as_millis().max(1) as u64))
    }

    fn fallback_proxy(&self, scheme: &str) -> Option<String> {
        let config = self.config.read();
        if scheme != "https" || config.mode != NetMode::AutoAntiBlock {
            return None;
        }
        config
            .upstream_proxy
            .as_deref()
            .map(str::trim)
            .filter(|proxy| !proxy.is_empty())
            .map(str::to_owned)
    }

    fn prefers_proxy(&self, host: &str) -> bool {
        let key = host.to_ascii_lowercase();
        self.working_proxies
            .read()
            .get(&key)
            .is_some_and(|used| used.elapsed() < Duration::from_secs(600))
    }

    fn request_route_plan(
        &self,
        scheme: &str,
        host: &str,
        method: &Method,
    ) -> (usize, Option<String>, bool) {
        let max_attempts = if matches!(method, &Method::GET | &Method::HEAD) {
            2
        } else {
            1
        };
        let proxy = self.fallback_proxy(scheme);
        let proxy_first = proxy.is_some() && self.prefers_proxy(host);
        (max_attempts, proxy, proxy_first)
    }

    fn remember_proxy(&self, host: &str, proxy: &str) {
        if self.fallback_proxy("https").as_deref() != Some(proxy) {
            return;
        }
        let key = host.to_ascii_lowercase();
        let mut routes = self.working_proxies.write();
        routes.retain(|_, used| used.elapsed() < Duration::from_secs(600));
        if routes.len() < 128 {
            routes.insert(key, Instant::now());
        }
    }

    async fn connect_via_proxy_tls(
        &self,
        proxy_url: &str,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<(tokio_rustls::client::TlsStream<TransportStream>, u64)> {
        let start = Instant::now();
        let transport = tokio::time::timeout(
            timeout,
            connect_via_upstream_proxy(proxy_url, host, port, &self.tls_h1),
        )
        .await
        .context("Proxy connect timeout")??;
        let sni =
            ServerName::try_from(host.to_string()).map_err(|_| anyhow!("Invalid SNI: {host}"))?;
        let tls = tokio::time::timeout(timeout, self.tls.connect(sni, transport))
            .await
            .context("TLS handshake timeout via proxy")?
            .context("TLS handshake failed via proxy")?;
        Ok((tls, start.elapsed().as_millis().max(1) as u64))
    }

    async fn connect_and_tls(
        &self,
        host: &str,
        port: u16,
    ) -> Result<tokio_rustls::client::TlsStream<TransportStream>> {
        self.connect_and_tls_detailed(host, port)
            .await
            .map(|(stream, _, _)| stream)
            .map_err(|(err, _, _, _)| err)
    }

    async fn connect_and_tls_detailed(
        &self,
        host: &str,
        port: u16,
    ) -> std::result::Result<
        (
            tokio_rustls::client::TlsStream<TransportStream>,
            String,
            u32,
        ),
        (anyhow::Error, String, u32, String),
    > {
        let cfg = self.config();
        let total_start = Instant::now();

        if cfg.mode != NetMode::AutoAntiBlock {
            let route_name = match cfg.mode {
                NetMode::Direct => "Direct".to_string(),
                NetMode::UpstreamProxy => "UpstreamProxy".to_string(),
                NetMode::WsProxy => "WebSocketProxy".to_string(),
                NetMode::MtprotoProxy => "MTProto (unsupported)".to_string(),
                NetMode::AutoAntiBlock => unreachable!(),
            };
            let tcp = match self.connect_transport_tcp(host, port).await {
                Ok(t) => t,
                Err(e) => {
                    let cat = classify_network_error(&format!("{e:#}")).to_string();
                    return Err((e, route_name, 1, cat));
                }
            };
            let sni = match ServerName::try_from(host.to_string()) {
                Ok(s) => s,
                Err(_) => {
                    return Err((
                        anyhow!("Invalid SNI: {host}"),
                        route_name,
                        1,
                        "Invalid SNI".to_string(),
                    ));
                }
            };
            let timeout = Duration::from_secs(cfg.timeout_secs.max(6));
            let tls = match tokio::time::timeout(timeout, self.tls.connect(sni, tcp)).await {
                Ok(Ok(stream)) => stream,
                Ok(Err(e)) => {
                    let err = anyhow!("TLS handshake failed ({route_name}, {host}:{port}): {e}");
                    let cat = classify_network_error(&format!("{err:#}")).to_string();
                    return Err((err, route_name, 1, cat));
                }
                Err(_) => {
                    return Err((
                        anyhow!("TLS handshake timeout ({route_name}, {host}:{port})"),
                        route_name,
                        1,
                        "TLS timeout".to_string(),
                    ));
                }
            };
            return Ok((tls, route_name, 1));
        }

        let group = HostGroup::from_host(host);
        let is_cf = cfg.use_cf_edge_pool && port == 443 && is_cloudfront_soundcloud_host(host);
        let fallback_proxy = cfg
            .upstream_proxy
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ips = match self.resolve_candidate_ips(host, &cfg).await {
            Ok(ips) => ips,
            Err(dns_err) => {
                if let Some(ref proxy_url) = fallback_proxy {
                    let timeout = Duration::from_secs(cfg.timeout_secs.clamp(6, 15));
                    match self
                        .connect_via_proxy_tls(proxy_url, host, port, timeout)
                        .await
                    {
                        Ok((stream, ms)) => {
                            self.remember_proxy(host, proxy_url);
                            *self.telemetry.active_strategy.write() = "Fallback Proxy".to_string();
                            self.telemetry.edge_latency_ms.store(ms, Ordering::Relaxed);
                            self.telemetry.connected_ok.store(true, Ordering::Relaxed);
                            return Ok((stream, "Fallback Proxy (after DNS fail)".to_string(), 2));
                        }
                        Err(pe) => {
                            let err = anyhow!(
                                "DNS failed for {host} ({dns_err:#}); fallback proxy also failed ({pe:#})"
                            );
                            return Err((
                                err,
                                "DNS + Fallback Proxy".to_string(),
                                2,
                                "DNS + Proxy error".to_string(),
                            ));
                        }
                    }
                }
                return Err((dns_err, "DNS".to_string(), 1, "DNS error".to_string()));
            }
        };

        let is_bootstrap = matches!(group, HostGroup::Website | HostGroup::WebAssets);
        let tls_timeout_ms = if is_bootstrap {
            cfg.timeout_secs.clamp(5, 8) * 1000
        } else {
            3200
        };
        let race_budget = Duration::from_secs(cfg.timeout_secs.clamp(6, 16));
        let mut attempts_count = 0u32;
        let mut errors: Vec<(String, String)> = Vec::new();
        let mut category_counts: BTreeMap<&'static str, usize> = BTreeMap::new();

        // 1. Fast path: try the cached winning strategy + IP first
        if let Some(cached) = self.strategies.get(group) {
            let eff_strat = if cfg.desync == DesyncStrategy::Auto {
                cached.strategy
            } else {
                cfg.desync
            };
            let fast_ip = cached
                .preferred_ip
                .filter(|ip| ips.contains(ip) && (!is_cf || !self.cf_pool.is_marked_bad(*ip)))
                .unwrap_or(ips[0]);
            attempts_count += 1;

            let fast_timeout_ms = if is_bootstrap {
                tls_timeout_ms.max(4200)
            } else {
                2600
            };
            let fast_delay_scale = self
                .strategy_delay_scale
                .lock()
                .get(&(group, eff_strat))
                .copied()
                .unwrap_or(1);

            match Self::try_single_tls(
                self.tls.clone(),
                fast_ip,
                port,
                host.to_string(),
                eff_strat,
                fast_timeout_ms,
                fast_delay_scale,
            )
            .await
            {
                Ok((stream, ms)) => {
                    self.strategy_delay_scale
                        .lock()
                        .remove(&(group, eff_strat));
                    self.telemetry.edge_latency_ms.store(ms, Ordering::Relaxed);
                    return Ok((
                        stream,
                        format!("{} ({fast_ip})", eff_strat.title()),
                        attempts_count,
                    ));
                }
                Err(e) => {
                    let msg = e.to_string();
                    *category_counts
                        .entry(classify_network_error(&msg))
                        .or_insert(0) += 1;
                    errors.push((eff_strat.title().to_string(), msg));
                    self.strategy_delay_scale
                        .lock()
                        .insert((group, eff_strat), 2);
                }
            }
            self.strategies.invalidate(group);
            if is_cf {
                self.cf_pool.mark_bad(fast_ip);
            }
        }

        // 2. Smart Auto-Probe Race across diverse IPs & strategies with overall budget
        let strategies: Vec<DesyncStrategy> = if cfg.desync == DesyncStrategy::Auto {
            DesyncStrategy::all_probe_candidates().to_vec()
        } else {
            let mut v = vec![cfg.desync];
            for fb in [
                DesyncStrategy::TlsRecordSplit,
                DesyncStrategy::TlsRecordMicro,
                DesyncStrategy::Disabled,
            ] {
                if !v.contains(&fb) {
                    v.push(fb);
                }
            }
            v
        };

        let ip_slice = &ips[..ips.len().min(if is_bootstrap { 2 } else { 6 })];
        let pairs = build_probe_pairs(ip_slice, &strategies, AUTO_PROBE_RACE_CAP);

        let mut set = JoinSet::new();
        for (ip, strat) in pairs {
            let tls = self.tls.clone();
            let h = host.to_string();
            let scale = self
                .strategy_delay_scale
                .lock()
                .get(&(group, strat))
                .copied()
                .unwrap_or(1);
            set.spawn(async move {
                Self::try_single_tls(tls, ip, port, h, strat, tls_timeout_ms, scale)
                    .await
                    .map(|(stream, ms)| (stream, ip, strat, ms))
                    .map_err(|e| (strat, e))
            });
        }

        let race_deadline = tokio::time::Instant::now() + race_budget;
        loop {
            match tokio::time::timeout_at(race_deadline, set.join_next()).await {
                Ok(Some(Ok(Ok((stream, ip, strat, ms))))) => {
                    attempts_count += 1;
                    set.abort_all();
                    self.strategy_delay_scale.lock().remove(&(group, strat));
                    self.strategies.record(group, strat, Some(ip), ms);
                    if is_cf {
                        self.cf_pool.record_winner(EdgeProbeResult {
                            ip,
                            strategy: strat,
                            latency_ms: ms,
                        });
                        *self.telemetry.active_edge_ip.write() = Some(ip.to_string());
                    }
                    *self.telemetry.active_strategy.write() = strat.title().to_string();
                    self.telemetry.edge_latency_ms.store(ms, Ordering::Relaxed);
                    self.telemetry.connected_ok.store(true, Ordering::Relaxed);
                    tracing::info!(
                        "Auto-probe winner for {} ({}): {} via {} ({} ms)",
                        host,
                        group.label(),
                        strat.title(),
                        ip,
                        ms
                    );
                    return Ok((stream, format!("{} ({ip})", strat.title()), attempts_count));
                }
                Ok(Some(Ok(Err((strat, e))))) => {
                    attempts_count += 1;
                    let msg = e.to_string();
                    *category_counts
                        .entry(classify_network_error(&msg))
                        .or_insert(0) += 1;
                    errors.push((strat.title().to_string(), msg));
                }
                Ok(Some(Err(e))) => {
                    attempts_count += 1;
                    let msg = format!("TLS task: {e}");
                    *category_counts.entry("TLS task").or_insert(0) += 1;
                    errors.push(("Task".to_string(), msg));
                }
                Ok(None) => break,
                Err(_) => {
                    set.abort_all();
                    *category_counts.entry("Route budget timeout").or_insert(0) += 1;
                    errors.push((
                        "Budget".to_string(),
                        format!("Route probe exceeded {}s budget", race_budget.as_secs()),
                    ));
                    break;
                }
            }
        }

        // 3. Fallback to user-configured backup proxy if AutoAntiBlock direct/desync routes all failed.
        let mut fallback_note = "резервный прокси не задан".to_string();
        if let Some(ref proxy_url) = fallback_proxy {
            attempts_count += 1;
            let timeout = Duration::from_secs(cfg.timeout_secs.clamp(6, 15));
            match self
                .connect_via_proxy_tls(proxy_url, host, port, timeout)
                .await
            {
                Ok((stream, ms)) => {
                    self.remember_proxy(host, proxy_url);
                    *self.telemetry.active_strategy.write() = "Fallback Proxy".to_string();
                    self.telemetry.edge_latency_ms.store(ms, Ordering::Relaxed);
                    self.telemetry.connected_ok.store(true, Ordering::Relaxed);
                    tracing::info!(
                        "Auto-probe fell back to backup proxy for {host}:{port} ({ms} ms)"
                    );
                    return Ok((stream, "Fallback Proxy".to_string(), attempts_count));
                }
                Err(pe) => {
                    let msg = format!("{pe:#}");
                    *category_counts
                        .entry(classify_network_error(&msg))
                        .or_insert(0) += 1;
                    fallback_note = format!("резервный прокси не сработал: {msg}");
                }
            }
        }

        let elapsed_ms = total_start.elapsed().as_millis().max(1) as u64;
        let cats_summary = category_counts
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(", ");
        let primary_cat = category_counts
            .iter()
            .max_by_key(|(_, v)| *v)
            .map(|(k, _)| (*k).to_string())
            .unwrap_or_else(|| "TLS error".to_string());
        let first_err = errors
            .first()
            .map(|(r, m)| format!("{r}: {m}"))
            .unwrap_or_else(|| "none".to_string());
        let last_err = errors
            .last()
            .map(|(r, m)| format!("{r}: {m}"))
            .unwrap_or_else(|| "none".to_string());

        tracing::warn!(
            host,
            port,
            attempts = attempts_count,
            elapsed_ms,
            categories = %cats_summary,
            fallback = %fallback_note,
            "All TLS connection attempts failed"
        );

        let err = anyhow!(
            "TLS для {host}:{port} не удался ({attempts_count} попыток за {elapsed_ms} мс; категории: {cats_summary}; {fallback_note}; первая: {first_err}; последняя: {last_err})"
        );
        Err((
            err,
            format!("AutoAntiBlock ({cats_summary})"),
            attempts_count,
            primary_cat,
        ))
    }

    pub async fn get_bytes(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        self.request(Method::GET, url, extra_headers, None).await
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<T> {
        let resp = self.request(Method::GET, url, extra_headers, None).await?;
        if !resp.status.is_success() {
            return Err(anyhow!("HTTP {}", resp.status));
        }
        resp.json()
    }

    pub async fn request(
        &self,
        method: Method,
        url_str: &str,
        extra_headers: &[(&str, &str)],
        body: Option<Bytes>,
    ) -> Result<HttpResponse> {
        self.request_inner(method, url_str, extra_headers, body, true)
            .await
    }

    /// Sends a single HTTP request without following any `3xx` redirects (essential for
    /// `POST`/`PUT`/`DELETE` mutations so credentials and bodies are never replayed or leaked).
    pub async fn request_no_redirect(
        &self,
        method: Method,
        url_str: &str,
        extra_headers: &[(&str, &str)],
        body: Option<Bytes>,
    ) -> Result<HttpResponse> {
        self.request_inner(method, url_str, extra_headers, body, false)
            .await
    }

    async fn request_inner(
        &self,
        method: Method,
        url_str: &str,
        extra_headers: &[(&str, &str)],
        body: Option<Bytes>,
        allow_redirects: bool,
    ) -> Result<HttpResponse> {
        let mut parsed = Url::parse(url_str).context("Invalid request URL")?;
        let cookie_generation = self.sc_cookies.read().generation();
        let mut allow_sc_cookies = true;
        let mut include_credentials = extra_headers
            .iter()
            .any(|(name, _)| credential_header(name));
        if include_credentials && parsed.scheme() != "https" {
            return Err(anyhow!("Credentials require HTTPS"));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);

        for _redirect in 0..8 {
            let scheme = parsed.scheme();
            if scheme != "https" && scheme != "http" {
                return Err(anyhow!("Unsupported URL scheme: {scheme}"));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(anyhow!("Request URL must not contain credentials"));
            }
            let host = parsed
                .host_str()
                .ok_or_else(|| anyhow!("URL missing host"))?
                .to_string();
            let port = parsed
                .port_or_known_default()
                .ok_or_else(|| anyhow!("Unknown port for request URL"))?;

            let path_and_query = match parsed.query() {
                Some(q) => format!("{}?{}", parsed.path(), q),
                None => parsed.path().to_string(),
            };
            let is_api_host = host.eq_ignore_ascii_case("api-v2.soundcloud.com")
                || host.eq_ignore_ascii_case("api.soundcloud.com");

            let caller_ua = extra_headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
                .map(|(_, v)| (*v).to_string());
            let effective_ua = caller_ua.unwrap_or_else(|| {
                if scheme == "https" && crate::sc_cookies::is_soundcloud_domain(&host) {
                    self.browser_user_agent
                        .read()
                        .clone()
                        .unwrap_or_else(|| DEFAULT_USER_AGENT.to_string())
                } else {
                    DEFAULT_USER_AGENT.to_string()
                }
            });
            let caller_has_accept = extra_headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("accept"));
            let caller_has_accept_enc = extra_headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("accept-encoding"));
            let caller_has_conn = extra_headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("connection"));
            let caller_has_cookie = extra_headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("cookie"));

            let sc_cookie_header = if allow_sc_cookies && !caller_has_cookie {
                let jar = self.sc_cookies.read();
                if jar.generation() == cookie_generation {
                    if is_api_host {
                        jar.api_header(&parsed)
                    } else {
                        jar.header(&parsed)
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let parsed_full_uri = parsed.as_str().to_string();
            let build_req = |is_h2: bool| -> Result<Request<Full<Bytes>>> {
                let mut req_builder = Request::builder().method(method.clone());
                if is_h2 {
                    req_builder = req_builder.uri(&parsed_full_uri);
                } else {
                    req_builder = req_builder.uri(&path_and_query).header(
                        "Host",
                        if (scheme == "https" && port == 443) || (scheme == "http" && port == 80) {
                            host.clone()
                        } else {
                            format!("{host}:{port}")
                        },
                    );
                }

                req_builder = req_builder.header("User-Agent", &effective_ua);
                if !caller_has_accept {
                    req_builder = req_builder.header("Accept", "*/*");
                }
                if !caller_has_accept_enc {
                    req_builder = req_builder.header("Accept-Encoding", "gzip, deflate, br");
                }
                if !is_h2 && !caller_has_conn {
                    req_builder = req_builder.header("Connection", "keep-alive");
                }
                if let Some(ref cookie_header) = sc_cookie_header {
                    req_builder = req_builder.header("Cookie", cookie_header);
                }

                for (k, v) in extra_headers {
                    if k.eq_ignore_ascii_case("proxy-authorization")
                        || k.eq_ignore_ascii_case("user-agent")
                        || k.eq_ignore_ascii_case("content-length")
                        || (credential_header(k) && !include_credentials)
                        || (is_h2
                            && (k.eq_ignore_ascii_case("connection")
                                || k.eq_ignore_ascii_case("host")))
                    {
                        continue;
                    }
                    if let (Ok(hn), Ok(hv)) = (
                        HeaderName::from_bytes(k.as_bytes()),
                        HeaderValue::from_str(v),
                    ) {
                        req_builder = req_builder.header(hn, hv);
                    }
                }
                let raw_bytes = body.clone().unwrap_or_default();
                if body.is_some() || matches!(method, Method::PUT | Method::POST | Method::PATCH) {
                    req_builder = req_builder.header("Content-Length", raw_bytes.len().to_string());
                }
                let req_body = Full::new(raw_bytes);
                Ok(req_builder.body(req_body)?)
            };

            let _permit = tokio::time::timeout_at(deadline, self.outbound_sem.acquire())
                .await
                .context("Network request deadline exceeded in queue")?
                .map_err(|_| anyhow!("Network semaphore closed"))?;

            let mut resp_opt = None;
            let mut last_err = None;

            // On Windows, route SoundCloud API mutations through native WinHTTP (Schannel TLS 1.3 + HTTP/2)
            // over our lazy LocalBridge (~1-2 MB RAM) with seamless fallback to hyper HTTP/2 if pre-send init fails.
            #[cfg(windows)]
            if !allow_redirects && scheme == "https" && is_api_host {
                let mut wh_headers: Vec<(String, String)> = Vec::with_capacity(extra_headers.len() + 3);
                if !caller_has_accept {
                    wh_headers.push(("Accept".to_string(), "*/*".to_string()));
                }
                if !caller_has_accept_enc {
                    wh_headers.push(("Accept-Encoding".to_string(), "gzip, deflate, br".to_string()));
                }
                if let Some(ref cookie_header) = sc_cookie_header {
                    wh_headers.push(("Cookie".to_string(), cookie_header.clone()));
                }
                for (k, v) in extra_headers {
                    if k.eq_ignore_ascii_case("proxy-authorization")
                        || k.eq_ignore_ascii_case("user-agent")
                        || (credential_header(k) && !include_credentials)
                    {
                        continue;
                    }
                    wh_headers.push(((*k).to_string(), (*v).to_string()));
                }
                match self
                    .try_winhttp_mutation(
                        &method,
                        &parsed,
                        &host,
                        port,
                        &effective_ua,
                        wh_headers,
                        body.clone(),
                        deadline,
                    )
                    .await
                {
                    Ok(resp) => {
                        resp_opt = Some(resp);
                    }
                    Err(crate::winhttp_mut::WinHttpError::AfterSend(err)) => {
                        self.telemetry.requests_err.fetch_add(1, Ordering::Relaxed);
                        self.winhttp.invalidate_session();
                        if let Some(edge) = self.cf_pool.cached_edge()
                            && is_cloudfront_soundcloud_host(&host)
                        {
                            self.cf_pool.mark_bad(edge.ip);
                        }
                        self.strategies.invalidate(HostGroup::from_host(&host));
                        return Err(err);
                    }
                    Err(crate::winhttp_mut::WinHttpError::InitBeforeSend(err)) => {
                        self.winhttp.invalidate_session();
                        tracing::debug!(
                            "WinHTTP mutation init unavailable for {host}; falling back to hyper H2: {err:#}"
                        );
                    }
                }
            }

            if resp_opt.is_none() {
                let (max_attempts, proxy, proxy_first) =
                    self.request_route_plan(scheme, &host, &method);
                for attempt in 0..max_attempts {
                    let use_proxy = if proxy_first {
                        attempt == 0
                    } else {
                        attempt > 0
                    };
                    let proxy_route = if use_proxy { proxy.as_deref() } else { None };
                    let retry_available = attempt + 1 < max_attempts;
                    let now = tokio::time::Instant::now();
                    let remaining = deadline.saturating_duration_since(now);
                    let attempt_deadline = if retry_available && remaining > Duration::from_secs(8) {
                        // A route that stalls should leave time for a fresh connection.
                        now + remaining.mul_f32(0.65)
                    } else {
                        deadline
                    };
                    match tokio::time::timeout_at(
                        attempt_deadline,
                        self.execute_pooled(
                            scheme,
                            &host,
                            port,
                            &build_req,
                            matches!(method, Method::GET | Method::HEAD),
                            proxy_route,
                        ),
                    )
                    .await
                    .unwrap_or_else(|_| Err(anyhow!("Network request deadline exceeded")))
                    {
                        Ok(r) => {
                            if retry_available
                                && matches!(
                                    r.status,
                                    StatusCode::BAD_GATEWAY
                                        | StatusCode::SERVICE_UNAVAILABLE
                                        | StatusCode::GATEWAY_TIMEOUT
                                )
                            {
                                self.pool.idle.lock().remove(&PoolKey {
                                    scheme: scheme.to_string(),
                                    host: host.to_ascii_lowercase(),
                                    port,
                                });
                                last_err = Some(anyhow!("Upstream gateway error: {}", r.status));
                                continue;
                            }
                            if let Some(proxy) = proxy_route
                                && (r.status.is_success() || r.status.is_redirection())
                            {
                                self.remember_proxy(&host, proxy);
                            }
                            resp_opt = Some(r);
                            break;
                        }
                        Err(e) => {
                            self.telemetry.requests_err.fetch_add(1, Ordering::Relaxed);
                            if let Some(edge) = self.cf_pool.cached_edge()
                                && is_cloudfront_soundcloud_host(&host)
                            {
                                self.cf_pool.mark_bad(edge.ip);
                            }
                            self.strategies.invalidate(HostGroup::from_host(&host));
                            if proxy_route.is_some() {
                                self.working_proxies
                                    .write()
                                    .remove(&host.to_ascii_lowercase());
                            }
                            last_err = Some(e);
                            if retry_available {
                                // Stagger retries from concurrent callers without retrying mutations.
                                let jitter = DOWNLOAD_SEQUENCE.fetch_add(1, Ordering::Relaxed) % 151;
                                tokio::time::timeout_at(
                                    deadline,
                                    tokio::time::sleep(Duration::from_millis(150 + jitter)),
                                )
                                .await
                                .context("Network request deadline exceeded during retry")?;
                            }
                        }
                    }
                }
            }
            let resp = match resp_opt {
                Some(r) => r,
                None => return Err(last_err.unwrap()),
            };

            // Set-Cookie and X-Set-Cookie also apply to redirect responses, before following Location.
            // Never let a DataDome error response overwrite a working `datadome` cookie with an unsolved challenge token.
            if allow_sc_cookies {
                let is_datadome_reject = !resp.status.is_success()
                    && (resp.headers.contains_key("x-datadome")
                        || resp.headers.contains_key("x-dd-b"));
                let mut jar = self.sc_cookies.write();
                if jar.generation() == cookie_generation {
                    for header_name in ["set-cookie", "x-set-cookie"] {
                        for value in resp.headers.get_all(header_name) {
                            if let Ok(raw) = value.to_str() {
                                jar.store_response_filtered(&parsed, raw, is_datadome_reject);
                            }
                        }
                    }
                }
            }

            if allow_redirects
                && body.is_none()
                && matches!(method, Method::GET | Method::HEAD)
                && matches!(
                    resp.status,
                    StatusCode::MOVED_PERMANENTLY
                        | StatusCode::FOUND
                        | StatusCode::SEE_OTHER
                        | StatusCode::TEMPORARY_REDIRECT
                        | StatusCode::PERMANENT_REDIRECT
                )
                && let Some(loc) = resp.headers.get("location").and_then(|v| v.to_str().ok())
                && let Ok(next) = parsed.join(loc)
            {
                if scheme == "https" && next.scheme() != "https" {
                    return Err(anyhow!("Insecure HTTP redirect"));
                }
                if next.origin() != parsed.origin() {
                    include_credentials = false;
                    allow_sc_cookies = false;
                    if redirect_has_api_secret(&next) {
                        return Err(anyhow!("Refusing to forward an API secret across origins"));
                    }
                }
                parsed = next;
                continue;
            }

            self.telemetry.requests_ok.fetch_add(1, Ordering::Relaxed);
            self.telemetry
                .bytes_rx
                .fetch_add(resp.body.len() as u64, Ordering::Relaxed);
            self.telemetry.connected_ok.store(true, Ordering::Relaxed);
            return Ok(resp);
        }

        Err(anyhow!("Too many request redirects"))
    }

    /// Streams a large remote file (e.g. Whisper AI weights) directly to disk with live progress
    /// and automatic redirect following, bypassing the in-memory `MAX_RESPONSE_BYTES` cap.
    pub async fn download_to_file(
        &self,
        url_str: &str,
        dest: &std::path::Path,
        mut on_progress: impl FnMut(u64, u64) + Send,
    ) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20 * 60);
        let _permit = tokio::time::timeout_at(deadline, self.outbound_sem.acquire())
            .await
            .context("Download deadline exceeded in queue")?
            .context("Network semaphore closed")?;
        let mut current_url = url_str.to_string();
        for _redirect in 0..8 {
            let parsed = Url::parse(&current_url).context("Invalid download URL")?;
            let scheme = parsed.scheme();
            if scheme != "https" && scheme != "http" {
                return Err(anyhow!("Unsupported scheme: {scheme}"));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(anyhow!("Download URL must not contain credentials"));
            }
            let host = parsed
                .host_str()
                .ok_or_else(|| anyhow!("Download URL missing host"))?
                .to_string();
            let port = parsed
                .port_or_known_default()
                .ok_or_else(|| anyhow!("Unknown port for download URL"))?;
            let path_and_query = match parsed.query() {
                Some(q) => format!("{}?{}", parsed.path(), q),
                None => parsed.path().to_string(),
            };

            let req = Request::builder()
                .method(Method::GET)
                .uri(&path_and_query)
                .header(
                    "Host",
                    if (scheme == "https" && port == 443) || (scheme == "http" && port == 80) {
                        host.clone()
                    } else {
                        format!("{host}:{port}")
                    },
                )
                .header("User-Agent", DEFAULT_USER_AGENT)
                .header("Accept", "*/*")
                .header("Connection", "close")
                .body(Full::new(Bytes::new()))?;

            let header_deadline =
                deadline.min(tokio::time::Instant::now() + Duration::from_secs(45));
            let proxy = self.fallback_proxy(scheme);
            let proxy_first = proxy.is_some() && self.prefers_proxy(&host);
            let first_proxy = if proxy_first { proxy.as_deref() } else { None };
            let second_proxy = if proxy_first { None } else { proxy.as_deref() };
            let first_deadline = if proxy.is_some() {
                header_deadline.min(tokio::time::Instant::now() + Duration::from_secs(12))
            } else {
                header_deadline
            };
            let send = |proxy: Option<String>, deadline| {
                let request = req.clone();
                let host = host.clone();
                async move {
                    tokio::time::timeout_at(deadline, async {
                        let mut sender = match proxy {
                            Some(ref proxy) => {
                                self.open_backup_http1_connection(&host, port, proxy).await?
                            }
                            None => self.open_http1_only_connection(scheme, &host, port).await?,
                        };
                        Ok::<_, anyhow::Error>(sender.send_request(request).await?)
                    })
                    .await
                    .context("Download response timeout")?
                }
            };
            let first = send(first_proxy.map(str::to_owned), first_deadline).await;
            let retry = proxy.is_some()
                && match &first {
                    Err(_) => true,
                    Ok(response) => matches!(
                        response.status(),
                        StatusCode::BAD_GATEWAY
                            | StatusCode::SERVICE_UNAVAILABLE
                            | StatusCode::GATEWAY_TIMEOUT
                    ),
                };
            let (response, used_proxy) = if retry {
                if proxy_first {
                    self.working_proxies.write().remove(&host);
                }
                (
                    send(second_proxy.map(str::to_owned), header_deadline).await?,
                    second_proxy,
                )
            } else {
                (first?, first_proxy)
            };
            let resp = response;
            if let Some(proxy) = used_proxy
                && (resp.status().is_success() || resp.status().is_redirection())
            {
                self.remember_proxy(&host, proxy);
            }

            let status = resp.status();
            if matches!(
                status,
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            ) && let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok())
                && let Ok(next) = parsed.join(loc)
            {
                if scheme == "https" && next.scheme() != "https" {
                    return Err(anyhow!("Insecure download redirect"));
                }
                if next.origin() != parsed.origin() && redirect_has_api_secret(&next) {
                    return Err(anyhow!("Refusing to forward an API secret across origins"));
                }
                current_url = next.to_string();
                continue;
            }

            if !status.is_success() {
                return Err(anyhow!("Download HTTP {}", status));
            }

            let total_bytes = resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            anyhow::ensure!(
                total_bytes <= MAX_DOWNLOAD_BYTES,
                "Download exceeds size limit"
            );

            if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
                tokio::fs::create_dir_all(parent).await?;
            }
            let seq = DOWNLOAD_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos();
            let part_path = dest.with_file_name(format!(
                ".rustsound-{}-{stamp}-{seq}.part",
                std::process::id()
            ));
            let opened = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&part_path)?;
            let part = PartialDownload(part_path);
            let mut file = tokio::fs::File::from_std(opened);
            let mut downloaded = 0u64;
            let mut body = resp.into_body();
            while let Some(frame_res) = tokio::time::timeout_at(
                deadline.min(tokio::time::Instant::now() + Duration::from_secs(45)),
                body.frame(),
            )
            .await
            .context("Download chunk timeout")?
            {
                let frame = frame_res?;
                if let Some(chunk) = frame.data_ref()
                    && !chunk.is_empty()
                {
                    anyhow::ensure!(
                        downloaded + chunk.len() as u64 <= MAX_DOWNLOAD_BYTES,
                        "Download exceeds size limit"
                    );
                    file.write_all(chunk).await?;
                    downloaded += chunk.len() as u64;
                    self.telemetry
                        .bytes_rx
                        .fetch_add(chunk.len() as u64, Ordering::Relaxed);
                    on_progress(downloaded, total_bytes);
                }
            }
            file.sync_all().await?;
            drop(file);
            if total_bytes > 0 && downloaded != total_bytes {
                return Err(anyhow!(
                    "Incomplete download ({downloaded}/{total_bytes} bytes)"
                ));
            }
            replace_download(&part.0, dest)?;
            return Ok(());
        }
        Err(anyhow!("Too many download redirects"))
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    async fn try_winhttp_mutation(
        &self,
        method: &Method,
        url: &Url,
        host: &str,
        port: u16,
        user_agent: &str,
        headers: Vec<(String, String)>,
        body: Option<Bytes>,
        deadline: tokio::time::Instant,
    ) -> std::result::Result<HttpResponse, crate::winhttp_mut::WinHttpError> {
        let bridge = self
            .mutation_bridge
            .get_or_try_init(|| async {
                crate::bridge::start_local_bridge_weak(self.self_weak.clone(), 0).await
            })
            .await
            .map_err(crate::winhttp_mut::WinHttpError::InitBeforeSend)?;

        if port == 443 {
            let _ = tokio::time::timeout(
                Duration::from_secs(4),
                self.ensure_strategy_for_host(host, port),
            )
            .await;
        }

        let proxy_addr = format!("127.0.0.1:{}", bridge.port);
        let timeout_ms = (self.config().timeout_secs.clamp(5, 30) * 1000) as i32;
        let winhttp = self.winhttp.clone();
        let method = method.clone();
        let url = url.clone();
        let ua = user_agent.to_string();

        let join = tokio::task::spawn_blocking(move || {
            winhttp.send_no_redirect_blocking(
                &method,
                &url,
                &ua,
                &headers,
                body.as_deref(),
                Some(&proxy_addr),
                timeout_ms,
            )
        });

        match tokio::time::timeout_at(deadline, join).await {
            Ok(Ok(res)) => res,
            Ok(Err(join_err)) => Err(crate::winhttp_mut::WinHttpError::AfterSend(anyhow!(
                "WinHTTP worker join error: {join_err}"
            ))),
            Err(_) => Err(crate::winhttp_mut::WinHttpError::AfterSend(anyhow!(
                "WinHTTP mutation deadline exceeded"
            ))),
        }
    }

    async fn execute_pooled(
        &self,
        scheme: &str,
        host: &str,
        port: u16,
        build_req: &(dyn Fn(bool) -> Result<Request<Full<Bytes>>> + Send + Sync),
        may_retry: bool,
        proxy: Option<&str>,
    ) -> Result<HttpResponse> {
        if let Some(proxy) = proxy {
            let sender = self.open_backup_connection(host, port, proxy).await?;
            let req = build_req(sender.is_h2())?;
            // Keep configured proxy traffic out of the direct connection pool.
            return self.send_on_connection(sender, req, None, false).await;
        }
        let key = PoolKey {
            scheme: scheme.to_string(),
            host: host.to_ascii_lowercase(),
            port,
        };

        if let Some((pool_gen, sender, already_in_pool)) = self.pool.take(&key) {
            let req = build_req(sender.is_h2())?;
            match self
                .send_on_connection(sender, req, Some((&key, pool_gen)), already_in_pool)
                .await
            {
                Ok(resp) => {
                    self.telemetry.pool_hits.fetch_add(1, Ordering::Relaxed);
                    return Ok(resp);
                }
                Err(error) => {
                    if already_in_pool {
                        self.pool.prune_closed(&key);
                    }
                    if !may_retry {
                        return Err(error);
                    }
                }
            }
        }

        let pool_gen = self.pool.generation();
        let sender = self.open_http_connection(scheme, host, port).await?;
        let req = build_req(sender.is_h2())?;
        self.send_on_connection(sender, req, Some((&key, pool_gen)), false)
            .await
    }

    async fn handshake_tls_sender(
        tls_stream: tokio_rustls::client::TlsStream<TransportStream>,
    ) -> Result<PooledSender> {
        let negotiated_h2 = tls_stream.get_ref().1.alpn_protocol() == Some(b"h2");
        if negotiated_h2 {
            let (sender, conn) = http2::Builder::new(TokioExecutor::new())
                .adaptive_window(true)
                .handshake(TokioIo::new(tls_stream))
                .await?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(PooledSender::Http2(sender))
        } else {
            let (sender, conn) = http1::handshake(TokioIo::new(tls_stream)).await?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(PooledSender::Http1(sender))
        }
    }

    async fn open_backup_connection(
        &self,
        host: &str,
        port: u16,
        proxy: &str,
    ) -> Result<PooledSender> {
        let timeout = Duration::from_secs(self.config.read().timeout_secs.clamp(6, 15));
        let (tls, _) = self
            .connect_via_proxy_tls(proxy, host, port, timeout)
            .await?;
        Self::handshake_tls_sender(tls).await
    }

    async fn open_backup_http1_connection(
        &self,
        host: &str,
        port: u16,
        proxy: &str,
    ) -> Result<http1::SendRequest<Full<Bytes>>> {
        let timeout = Duration::from_secs(self.config.read().timeout_secs.clamp(6, 15));
        let transport = tokio::time::timeout(
            timeout,
            connect_via_upstream_proxy(proxy, host, port, &self.tls_h1),
        )
        .await
        .context("Proxy connect timeout")??;
        let sni =
            ServerName::try_from(host.to_string()).map_err(|_| anyhow!("Invalid SNI: {host}"))?;
        let tls = tokio::time::timeout(timeout, self.tls_h1.connect(sni, transport))
            .await
            .context("TLS handshake timeout via proxy")?
            .context("TLS handshake failed via proxy")?;
        let (sender, connection) = http1::handshake(TokioIo::new(tls)).await?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(sender)
    }

    async fn open_http_connection(
        &self,
        scheme: &str,
        host: &str,
        port: u16,
    ) -> Result<PooledSender> {
        if scheme == "https" {
            let prefer_h1 = self.config.read().prefer_http1_fallback;
            match self.connect_and_tls(host, port).await {
                Ok(tls_stream) => match Self::handshake_tls_sender(tls_stream).await {
                    Ok(sender) => Ok(sender),
                    Err(h2_err) if prefer_h1 => {
                        tracing::debug!(
                            "HTTP/2 handshake failed for {host}:{port} ({h2_err:#}); falling back to HTTP/1.1"
                        );
                        self.open_http1_only_connection(scheme, host, port)
                            .await
                            .map(PooledSender::Http1)
                            .map_err(|_| h2_err)
                    }
                    Err(err) => Err(err),
                },
                Err(tls_err) if prefer_h1 => {
                    tracing::debug!(
                        "ALPN TLS failed for {host}:{port} ({tls_err:#}); falling back to HTTP/1.1"
                    );
                    self.open_http1_only_connection(scheme, host, port)
                        .await
                        .map(PooledSender::Http1)
                        .map_err(|_| tls_err)
                }
                Err(err) => Err(err),
            }
        } else {
            let tcp = self.connect_transport_tcp(host, port).await?;
            let (sender, conn) = http1::handshake(TokioIo::new(tcp)).await?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(PooledSender::Http1(sender))
        }
    }

    async fn open_http1_only_connection(
        &self,
        scheme: &str,
        host: &str,
        port: u16,
    ) -> Result<http1::SendRequest<Full<Bytes>>> {
        if scheme == "https" {
            let tcp = self.connect_transport_tcp(host, port).await?;
            let sni =
                ServerName::try_from(host.to_string()).map_err(|_| anyhow!("Invalid SNI: {host}"))?;
            let timeout = Duration::from_secs(self.config().timeout_secs.max(8));
            let tls_stream = tokio::time::timeout(timeout, self.tls_h1.connect(sni, tcp))
                .await
                .context("Download TLS handshake timeout")??;
            let (sender, conn) = http1::handshake(TokioIo::new(tls_stream)).await?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(sender)
        } else {
            let tcp = self.connect_transport_tcp(host, port).await?;
            let (sender, conn) = http1::handshake(TokioIo::new(tcp)).await?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(sender)
        }
    }

    async fn send_on_connection(
        &self,
        mut sender: PooledSender,
        req: Request<Full<Bytes>>,
        key: Option<(&PoolKey, u64)>,
        already_in_pool: bool,
    ) -> Result<HttpResponse> {
        let timeout = Duration::from_secs(self.config().timeout_secs.max(10));
        let resp = tokio::time::timeout(timeout, sender.send_request(req))
            .await
            .context("HTTP response timeout")??;
        let status = resp.status();
        let headers = resp.headers().clone();

        if let Some(cl) = headers
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<usize>().ok())
            && cl > MAX_RESPONSE_BYTES
        {
            return Err(anyhow!("HTTP body exceeds safety cap ({cl} bytes)"));
        }

        let raw_bytes = tokio::time::timeout(timeout, async {
            let mut body = resp.into_body();
            let mut raw = bytes::BytesMut::new();
            while let Some(frame) = body.frame().await {
                let frame = frame?;
                if let Some(data) = frame.data_ref() {
                    anyhow::ensure!(
                        data.len() <= MAX_RESPONSE_BYTES.saturating_sub(raw.len()),
                        "HTTP body exceeded safety cap"
                    );
                    raw.extend_from_slice(data);
                }
            }
            Ok::<_, anyhow::Error>(raw.freeze())
        })
        .await
        .context("HTTP body read timeout")??;

        let server_wants_close = !sender.is_h2()
            && headers
                .get("connection")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.to_ascii_lowercase().contains("close"))
                .unwrap_or(false);

        if !already_in_pool
            && !server_wants_close
            && sender.is_ready()
            && let Some((key, pool_gen)) = key
        {
            self.pool.put(pool_gen, key.clone(), sender);
        }

        let decoded = decode_content_encoding(&headers, raw_bytes)?;
        Ok(HttpResponse {
            status,
            headers,
            body: decoded,
        })
    }
}

pub(crate) fn decode_content_encoding(headers: &HeaderMap, raw: Bytes) -> Result<Bytes> {
    if raw.is_empty() {
        return Ok(raw);
    }
    let enc = headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let has_encoding = |token: &str| enc.split(',').any(|part| part.trim() == token);

    if has_encoding("br") {
        let decoder = brotli_decompressor::Decompressor::new(&raw[..], 4096);
        let mut out = Vec::with_capacity(raw.len().saturating_mul(2).min(1024 * 1024));
        let limit = (MAX_RESPONSE_BYTES + 1) as u64;
        decoder.take(limit).read_to_end(&mut out)?;
        anyhow::ensure!(
            out.len() <= MAX_RESPONSE_BYTES,
            "Brotli body exceeded decompressed safety cap"
        );
        Ok(Bytes::from(out))
    } else if has_encoding("gzip") || has_encoding("x-gzip") {
        let decoder = GzDecoder::new(&raw[..]);
        let mut out = Vec::with_capacity(raw.len().saturating_mul(2).min(1024 * 1024));
        let limit = (MAX_RESPONSE_BYTES + 1) as u64;
        decoder.take(limit).read_to_end(&mut out)?;
        if out.len() > MAX_RESPONSE_BYTES {
            return Err(anyhow!("Gzip body exceeded decompressed safety cap"));
        }
        Ok(Bytes::from(out))
    } else if has_encoding("deflate") {
        let decoder = ZlibDecoder::new(&raw[..]);
        let mut out = Vec::with_capacity(raw.len().saturating_mul(2).min(1024 * 1024));
        let limit = (MAX_RESPONSE_BYTES + 1) as u64;
        decoder.take(limit).read_to_end(&mut out)?;
        anyhow::ensure!(
            out.len() <= MAX_RESPONSE_BYTES,
            "Deflate body exceeded decompressed safety cap"
        );
        Ok(Bytes::from(out))
    } else {
        Ok(raw)
    }
}

async fn http_connect_handshake<S>(
    stream: &mut S,
    parsed: &Url,
    target_host: &str,
    target_port: u16,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let auth_header = if !parsed.username().is_empty() {
        let creds = format!("{}:{}", parsed.username(), parsed.password().unwrap_or(""));
        let enc = base64::engine::general_purpose::STANDARD.encode(creds.as_bytes());
        format!("Proxy-Authorization: Basic {enc}\r\n")
    } else {
        String::new()
    };
    let connect_req = format!(
        "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n{auth_header}Proxy-Connection: Keep-Alive\r\n\r\n"
    );
    stream.write_all(connect_req.as_bytes()).await?;
    stream.flush().await?;
    let mut resp_buf = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while resp_buf.len() < 4096 {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err(anyhow!("HTTP proxy closed connection during CONNECT"));
        }
        resp_buf.push(byte[0]);
        if resp_buf.ends_with(b"\r\n\r\n") || resp_buf.ends_with(b"\n\n") {
            break;
        }
    }
    if !(resp_buf.ends_with(b"\r\n\r\n") || resp_buf.ends_with(b"\n\n")) {
        return Err(anyhow!("HTTP proxy CONNECT response header too large"));
    }
    let status_line = String::from_utf8_lossy(&resp_buf);
    let first = status_line.lines().next().unwrap_or("");
    if !first.contains(" 200") {
        return Err(anyhow!("HTTP proxy rejected CONNECT: {first}"));
    }
    Ok(())
}

/// Connects to target host via user-supplied SOCKS5, HTTP CONNECT, or TLS-verified HTTPS CONNECT proxy.
async fn connect_via_upstream_proxy(
    proxy_url_str: &str,
    target_host: &str,
    target_port: u16,
    tls: &TlsConnector,
) -> Result<TransportStream> {
    let normalized = validate_proxy_url(proxy_url_str)?;
    let parsed = Url::parse(&normalized).context("Invalid proxy URL")?;
    let proxy_host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("Missing proxy host"))?;
    let proxy_port = parsed.port().unwrap_or(match parsed.scheme() {
        "https" => 443,
        "http" => 8080,
        _ => 1080,
    });

    let mut tcp = TcpStream::connect((proxy_host, proxy_port))
        .await
        .with_context(|| format!("Failed to connect to proxy {proxy_host}:{proxy_port}"))?;
    let _ = tcp.set_nodelay(true);

    match parsed.scheme() {
        "socks5" | "socks5h" => {
            let has_auth = !parsed.username().is_empty();
            if has_auth {
                tcp.write_all(&[0x05, 0x02, 0x00, 0x02]).await?;
            } else {
                tcp.write_all(&[0x05, 0x01, 0x00]).await?;
            }
            let mut greeting = [0u8; 2];
            tcp.read_exact(&mut greeting).await?;
            if greeting[0] != 0x05 {
                return Err(anyhow!("Server is not a SOCKS5 proxy"));
            }
            if greeting[1] == 0x02 {
                let user = parsed.username().as_bytes();
                let pass = parsed.password().unwrap_or("").as_bytes();
                if user.len() > 255 || pass.len() > 255 {
                    return Err(anyhow!("SOCKS5 credentials exceed 255 bytes"));
                }
                let mut auth_buf = Vec::with_capacity(3 + user.len() + pass.len());
                auth_buf.push(0x01);
                auth_buf.push(user.len() as u8);
                auth_buf.extend_from_slice(user);
                auth_buf.push(pass.len() as u8);
                auth_buf.extend_from_slice(pass);
                tcp.write_all(&auth_buf).await?;
                let mut auth_resp = [0u8; 2];
                tcp.read_exact(&mut auth_resp).await?;
                if auth_resp[1] != 0x00 {
                    return Err(anyhow!("SOCKS5 auth rejected"));
                }
            } else if greeting[1] != 0x00 {
                return Err(anyhow!("Unsupported SOCKS5 auth method"));
            }

            let mut req = Vec::with_capacity(7 + target_host.len());
            req.extend_from_slice(&[0x05, 0x01, 0x00]);
            if let Ok(ip) = target_host.parse::<IpAddr>() {
                match ip {
                    IpAddr::V4(v4) => {
                        req.push(0x01);
                        req.extend_from_slice(&v4.octets());
                    }
                    IpAddr::V6(v6) => {
                        req.push(0x04);
                        req.extend_from_slice(&v6.octets());
                    }
                }
            } else {
                if target_host.len() > 255 {
                    return Err(anyhow!("SOCKS5 hostname exceeds 255 bytes"));
                }
                req.push(0x03);
                req.push(target_host.len() as u8);
                req.extend_from_slice(target_host.as_bytes());
            }
            req.extend_from_slice(&target_port.to_be_bytes());
            tcp.write_all(&req).await?;

            let mut head = [0u8; 4];
            tcp.read_exact(&mut head).await?;
            if head[1] != 0x00 {
                return Err(anyhow!("SOCKS5 CONNECT rejected (code {})", head[1]));
            }
            match head[3] {
                0x01 => {
                    let mut skip = [0u8; 6];
                    tcp.read_exact(&mut skip).await?;
                }
                0x03 => {
                    let mut len = [0u8; 1];
                    tcp.read_exact(&mut len).await?;
                    let mut skip = vec![0u8; len[0] as usize + 2];
                    tcp.read_exact(&mut skip).await?;
                }
                0x04 => {
                    let mut skip = [0u8; 18];
                    tcp.read_exact(&mut skip).await?;
                }
                _ => {}
            }
            Ok(TransportStream::Direct(DesyncTcpStream::new(
                tcp,
                DesyncStrategy::Disabled,
            )))
        }
        "https" => {
            let proxy_sni = ServerName::try_from(proxy_host.to_string())
                .map_err(|_| anyhow!("Invalid HTTPS proxy hostname: {proxy_host}"))?;
            let mut tls_stream = tls.connect(proxy_sni, tcp).await.with_context(|| {
                format!("TLS handshake to HTTPS proxy {proxy_host}:{proxy_port} failed")
            })?;
            http_connect_handshake(&mut tls_stream, &parsed, target_host, target_port).await?;
            Ok(TransportStream::TlsProxy(Box::new(tls_stream)))
        }
        "http" => {
            http_connect_handshake(&mut tcp, &parsed, target_host, target_port).await?;
            Ok(TransportStream::Direct(DesyncTcpStream::new(
                tcp,
                DesyncStrategy::Disabled,
            )))
        }
        other => Err(anyhow!("Unsupported proxy scheme: {other}")),
    }
}

#[cfg(test)]
mod bypass_upgrade_tests {
    use super::*;

    #[test]
    fn validate_doh_url_accepts_clean_https_and_rejects_bad_urls() {
        assert_eq!(
            validate_doh_url("https://dns.adguard-dns.com/resolve").unwrap(),
            "https://dns.adguard-dns.com/resolve"
        );
        assert_eq!(
            validate_doh_url("  https://1.1.1.1/dns-query  ").unwrap(),
            "https://1.1.1.1/dns-query"
        );
        assert!(validate_doh_url("").is_err());
        assert!(validate_doh_url("http://1.1.1.1/dns-query").is_err());
        assert!(validate_doh_url("https://user:pass@dns.example/dns-query").is_err());
        assert!(validate_doh_url("https://dns.example/dns-query?name=a").is_err());
        assert!(validate_doh_url("https://dns.example/dns-query#frag").is_err());
    }

    #[tokio::test]
    async fn ensure_strategy_for_host_returns_immediately_when_cached_or_direct() {
        let cfg = NetConfig {
            mode: NetMode::Direct,
            ..Default::default()
        };
        let net = NetClient::new(cfg);
        net.ensure_strategy_for_host("soundcloud.com", 443).await;
        assert!(net.strategies.get(HostGroup::Website).is_none());

        let net_auto = NetClient::new(NetConfig::default());
        net_auto.strategies.record(
            HostGroup::Website,
            DesyncStrategy::TlsKeyShareSplit,
            Some("13.35.166.94".parse().unwrap()),
            20,
        );
        net_auto.ensure_strategy_for_host("soundcloud.com", 443).await;
        assert_eq!(
            net_auto.strategies.get(HostGroup::Website).unwrap().strategy,
            DesyncStrategy::TlsKeyShareSplit
        );
    }

    #[tokio::test]
    async fn ensure_strategy_for_host_single_flight_deduplicates_waiters() {
        let net = NetClient::new(NetConfig::default());
        let (tx, _rx) = watch::channel(false);
        let tx = Arc::new(tx);
        net.strategy_in_flight
            .lock()
            .insert(HostGroup::Website, tx.clone());
        let net_waiter = net.clone();
        let waiter = tokio::spawn(async move {
            net_waiter.ensure_strategy_for_host("secure.soundcloud.com", 443).await;
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiter.is_finished(), "waiter must block on in-flight HostGroup leader");
        net.strategies.record(
            HostGroup::Website,
            DesyncStrategy::TlsSni1ByteRecord,
            None,
            15,
        );
        net.strategy_in_flight.lock().remove(&HostGroup::Website);
        let _ = tx.send(true);
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("waiter must resume once leader completes")
            .unwrap();
    }

    #[test]
    fn all_probe_candidates_primary_pairs_fit_within_race_cap() {
        let ips: Vec<IpAddr> = vec![
            "13.35.166.94".parse().unwrap(),
            "18.65.229.80".parse().unwrap(),
            "99.86.4.88".parse().unwrap(),
        ];
        let strats = DesyncStrategy::all_probe_candidates();
        let pairs = build_probe_pairs(&ips, strats, AUTO_PROBE_RACE_CAP);
        assert_eq!(pairs.len(), (strats.len() * 2).min(AUTO_PROBE_RACE_CAP));
        for &strat in strats {
            assert!(
                pairs.iter().any(|&(_, s)| s == strat),
                "strategy {strat:?} must not be truncated out of Auto-Probe race"
            );
        }
        // Even with a tighter cap, primary pass ensures Disabled is still probed before duplicates.
        let tight = build_probe_pairs(&ips, strats, strats.len());
        assert!(tight.iter().any(|&(_, s)| s == DesyncStrategy::Disabled));
    }

    #[tokio::test]
    async fn happy_eyeballs_connects_to_second_ip_without_waiting_full_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept_task = tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(3), listener.accept()).await;
        });
        // RFC 5737 TEST-NET-2 is non-routable and hangs/fails; healthy loopback follows immediately.
        let ips: Vec<IpAddr> = vec![
            "198.51.100.1".parse().unwrap(),
            "127.0.0.1".parse().unwrap(),
        ];
        let start = Instant::now();
        let stream = connect_tcp_happy_eyeballs(
            &ips,
            port,
            Duration::from_millis(80),
            Duration::from_secs(3),
            Duration::from_secs(4),
        )
        .await
        .expect("second IP should win Happy-Eyeballs race");
        assert!(start.elapsed() < Duration::from_millis(1200));
        drop(stream);
        let _ = accept_task.await;
    }
}
