use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use futures_util::{Sink, Stream};
use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll, ready},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

/// A byte stream over binary WebSocket messages. Tungstenite owns framing state,
/// cryptographic client masking, fragmentation and protocol validation.
pub struct WsTunnel<S = MaybeTlsStream<TcpStream>> {
    inner: WebSocketStream<S>,
    pending: Bytes,
    closed: bool,
}

impl<S> WsTunnel<S> {
    fn new(inner: WebSocketStream<S>) -> Self {
        Self {
            inner,
            pending: Bytes::new(),
            closed: false,
        }
    }
}

fn ws_error(error: tokio_tungstenite::tungstenite::Error) -> io::Error {
    io::Error::other(error)
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for WsTunnel<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            if !this.pending.is_empty() {
                let n = buf.remaining().min(this.pending.len());
                buf.put_slice(&this.pending.split_to(n));
                return Poll::Ready(Ok(()));
            }
            if this.closed {
                match ready!(Pin::new(&mut this.inner).poll_flush(cx)) {
                    Ok(()) | Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed) => {
                        return Poll::Ready(Ok(()));
                    }
                    Err(error) => return Poll::Ready(Err(ws_error(error))),
                }
            }
            // Flush queued writes and automatic Pong replies, even for read-only callers.
            ready!(Pin::new(&mut this.inner).poll_flush(cx)).map_err(ws_error)?;
            match ready!(Pin::new(&mut this.inner).poll_next(cx)) {
                Some(Ok(Message::Binary(data))) => this.pending = data,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) => {
                    // Tungstenite queued the close reply. Poll it before reporting EOF.
                    this.closed = true;
                    continue;
                }
                None => {
                    this.closed = true;
                    return Poll::Ready(Ok(()));
                }
                Some(Ok(_)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "WS tunnel requires binary messages",
                    )));
                }
                Some(Err(e)) => return Poll::Ready(Err(ws_error(e))),
            }
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for WsTunnel<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.closed {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        // Complete a previous frame before accepting more bytes. Pending and partial
        // socket writes stay inside the Sink rather than being rebuilt or dropped.
        ready!(Pin::new(&mut this.inner).poll_flush(cx)).map_err(ws_error)?;
        ready!(Pin::new(&mut this.inner).poll_ready(cx)).map_err(ws_error)?;
        let n = buf.len().min(16 * 1024);
        Pin::new(&mut this.inner)
            .start_send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
            .map_err(ws_error)?;
        Poll::Ready(Ok(n))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner)
            .poll_flush(cx)
            .map_err(ws_error)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner)
            .poll_close(cx)
            .map_err(ws_error)
    }
}

/// Parses one or more comma/semicolon/whitespace-separated `ws://` or `wss://` relay endpoints
/// (mirroring tg-ws-proxy's multi-domain failover pool).
pub fn parse_ws_proxy_pool(raw: &str) -> Vec<String> {
    raw.split([',', ';', '\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Validates and connects through a pool of `ws://`/`wss://` endpoints implementing `X-Connect`.
/// If an endpoint fails, times out, or returns a redirect (e.g. 301/302), automatically fails over
/// to the next endpoint in the pool (inspired by tg-ws-proxy).
pub async fn connect_via_ws_proxy_pool(
    raw_pool: &str,
    target_host: &str,
    target_port: u16,
) -> Result<WsTunnel> {
    let endpoints = parse_ws_proxy_pool(raw_pool);
    if endpoints.is_empty() {
        return Err(anyhow!("WS proxy pool is empty"));
    }
    let mut last_err = None;
    for ws_url in &endpoints {
        match connect_via_ws_proxy(ws_url, target_host, target_port).await {
            Ok(tunnel) => return Ok(tunnel),
            Err(err) => {
                tracing::debug!("WS proxy endpoint failed ({ws_url}): {err:#}");
                last_err = Some(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("All WS proxy endpoints failed")))
}

/// Connects through a WS proxy over an already-established transport stream (for example,
/// `DesyncTcpStream` + DoH when the ISP inspects SNI of the `wss://` proxy domain itself).
pub async fn connect_via_ws_proxy_on_stream<S>(
    ws_url: &str,
    target_host: &str,
    target_port: u16,
    stream: S,
    tls: Arc<rustls::ClientConfig>,
) -> Result<WsTunnel<MaybeTlsStream<S>>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let url = url::Url::parse(ws_url).context("Invalid WebSocket proxy URL")?;
    if !matches!(url.scheme(), "ws" | "wss")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(anyhow!(
            "WS proxy must be a ws:// or wss:// URL without userinfo or fragment"
        ));
    }
    let mut request = ws_url
        .into_client_request()
        .context("Invalid WebSocket upgrade request")?;
    let authority = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };
    request.headers_mut().insert(
        "X-Connect",
        authority.parse().context("Invalid tunnel destination")?,
    );
    let config = WebSocketConfig::default()
        .write_buffer_size(0)
        .max_write_buffer_size(128 * 1024)
        .max_message_size(Some(16 * 1024 * 1024))
        .max_frame_size(Some(16 * 1024 * 1024));
    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::client_async_tls_with_config(
            request,
            stream,
            Some(config),
            Some(tokio_tungstenite::Connector::Rustls(tls)),
        ),
    )
    .await
    .context("WS proxy connect timeout")?
    .context("WS proxy handshake failed")?;
    Ok(WsTunnel::new(ws))
}

/// The server must implement the X-Connect host:port TCP relay convention.
/// An arbitrary WebSocket endpoint (including Telegram's) is not a TCP proxy.
pub async fn connect_via_ws_proxy(
    ws_url: &str,
    target_host: &str,
    target_port: u16,
) -> Result<WsTunnel> {
    let url = url::Url::parse(ws_url).context("Invalid WebSocket proxy URL")?;
    if !matches!(url.scheme(), "ws" | "wss")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(anyhow!(
            "WS proxy must be a ws:// or wss:// URL without userinfo or fragment"
        ));
    }
    let mut request = ws_url
        .into_client_request()
        .context("Invalid WebSocket upgrade request")?;
    let authority = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };
    request.headers_mut().insert(
        "X-Connect",
        authority.parse().context("Invalid tunnel destination")?,
    );
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)] // Keep the existing workspace TLS provider for interoperability.
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let config = WebSocketConfig::default()
        .write_buffer_size(0)
        .max_write_buffer_size(128 * 1024)
        .max_message_size(Some(16 * 1024 * 1024))
        .max_frame_size(Some(16 * 1024 * 1024));
    let (stream, _) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async_tls_with_config(
            request,
            Some(config),
            true,
            Some(tokio_tungstenite::Connector::Rustls(Arc::new(tls))),
        ),
    )
    .await
    .context("WS proxy connect timeout")?
    .context("WS proxy handshake failed")?;
    Ok(WsTunnel::new(stream))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::protocol::Role;

    #[tokio::test]
    async fn binary_tunnel_survives_backpressure_ping_and_empty_messages() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let (a, b) = tokio::io::duplex(37);
            let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
            let mut server = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
            let data: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
            let expected = data.clone();
            let task = tokio::spawn(async move {
                let mut received = Vec::new();
                while received.len() < expected.len() {
                    match server.next().await.unwrap().unwrap() {
                        Message::Binary(bytes) => received.extend_from_slice(&bytes),
                        other => panic!("unexpected message: {other:?}"),
                    }
                }
                assert_eq!(received, expected);
                server
                    .send(Message::Ping(Bytes::from_static(b"ping")))
                    .await
                    .unwrap();
                server.send(Message::Binary(Bytes::new())).await.unwrap();
                server
                    .send(Message::Binary(Bytes::from_static(b"reply")))
                    .await
                    .unwrap();
                assert!(matches!(
                    server.next().await.unwrap().unwrap(),
                    Message::Pong(_)
                ));
            });
            let mut tunnel = WsTunnel::new(client);
            tunnel.write_all(&data).await.unwrap();
            tunnel.flush().await.unwrap();
            let mut reply = [0; 5];
            tunnel.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, b"reply");
            task.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn validates_upgrade_and_destination_header() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                tcp,
                |req: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                    assert_eq!(req.headers()["X-Connect"], "api-v2.soundcloud.com:443");
                    Ok(response)
                },
            )
            .await
            .unwrap();
            ws.send(Message::Binary(Bytes::from_static(b"ok")))
                .await
                .unwrap();
        });
        let mut tunnel = connect_via_ws_proxy(
            &format!("ws://{addr}/tunnel?key=test"),
            "api-v2.soundcloud.com",
            443,
        )
        .await
        .unwrap();
        let mut data = [0; 2];
        tunnel.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"ok");
        server.await.unwrap();
    }
}
