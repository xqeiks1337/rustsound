//! Native Windows `winhttp.dll` mutation transport (Schannel TLS 1.3 + HTTP/2, ~1-2 MB RAM).
//!
//! Routes SoundCloud HTTPS mutations (`PUT`/`POST`/`DELETE`) through our local anti-block
//! bridge (`127.0.0.1:<port>`) so DPI desync, CloudFront Edge, DoH, and configured upstream/WS
//! proxies work seamlessly while presenting a native Windows Schannel TLS 1.3 + HTTP/2 stack
//! instead of rustls HTTP/1.1.

#![cfg(windows)]

use crate::http::{HttpResponse, MAX_RESPONSE_BYTES, decode_content_encoding};
use anyhow::{Result, anyhow};
use bytes::BytesMut;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::Arc;
use url::Url;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD,
    WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_DISABLE_COOKIES, WINHTTP_DISABLE_REDIRECTS,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
    WINHTTP_PROTOCOL_FLAG_HTTP2, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RAW_HEADERS_CRLF,
    WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};

const ERROR_WINHTTP_NAME_NOT_RESOLVED: u32 = 12007;
const ERROR_WINHTTP_CANNOT_CONNECT: u32 = 12029;
const ERROR_WINHTTP_SECURE_FAILURE: u32 = 12175;

/// Distinguishes pre-send failures (safe to fall back to `hyper` H2) from post-send/receive
/// errors (must NEVER replay a mutation blindly).
pub(crate) enum WinHttpError {
    InitBeforeSend(anyhow::Error),
    AfterSend(anyhow::Error),
}

struct WinHttpHandle(*mut c_void);

// WinHTTP session handles are explicitly documented by Microsoft as safe to share across
// threads when creating request handles; child handles are always closed before their parent.
unsafe impl Send for WinHttpHandle {}
unsafe impl Sync for WinHttpHandle {}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct CachedSession {
    user_agent: String,
    proxy: Option<String>,
    handle: Arc<WinHttpHandle>,
}

/// Reusable WinHTTP session cache (~1-2 MB RAM, preserves HTTP/2 + Schannel TLS session state).
#[derive(Default)]
pub(crate) struct WinHttpClient {
    cached: Mutex<Option<CachedSession>>,
}

impl WinHttpClient {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn get_or_open_session(
        &self,
        user_agent: &str,
        proxy: Option<&str>,
    ) -> std::result::Result<Arc<WinHttpHandle>, WinHttpError> {
        let mut guard = self.cached.lock();
        if let Some(ref existing) = *guard
            && existing.user_agent == user_agent
            && existing.proxy.as_deref() == proxy
        {
            return Ok(Arc::clone(&existing.handle));
        }

        let ua_w = to_wide_z(user_agent);
        let proxy_w = proxy.map(to_wide_z);
        let (access_type, proxy_ptr) = match proxy_w.as_ref() {
            Some(p) => (WINHTTP_ACCESS_TYPE_NAMED_PROXY, p.as_ptr()),
            None => (WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null()),
        };

        let raw = unsafe {
            WinHttpOpen(
                ua_w.as_ptr(),
                access_type,
                proxy_ptr,
                std::ptr::null(),
                0,
            )
        };
        if raw.is_null() {
            let err = unsafe { GetLastError() };
            return Err(WinHttpError::InitBeforeSend(anyhow!(
                "WinHttpOpen failed (code {err})"
            )));
        }

        // Enable HTTP/2 (best-effort; older Windows builds gracefully stay on HTTP/1.1).
        let proto: u32 = WINHTTP_PROTOCOL_FLAG_HTTP2;
        unsafe {
            let _ = WinHttpSetOption(
                raw,
                WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
                (&raw const proto).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }

        let handle = Arc::new(WinHttpHandle(raw));
        *guard = Some(CachedSession {
            user_agent: user_agent.to_string(),
            proxy: proxy.map(str::to_owned),
            handle: Arc::clone(&handle),
        });
        Ok(handle)
    }

    pub(crate) fn invalidate_session(&self) {
        *self.cached.lock() = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_no_redirect_blocking(
        &self,
        method: &Method,
        url: &Url,
        user_agent: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
        proxy: Option<&str>,
        timeout_ms: i32,
    ) -> std::result::Result<HttpResponse, WinHttpError> {
        let host = url
            .host_str()
            .ok_or_else(|| WinHttpError::InitBeforeSend(anyhow!("URL missing host")))?;
        let port = url
            .port_or_known_default()
            .ok_or_else(|| WinHttpError::InitBeforeSend(anyhow!("Unknown URL port")))?;
        let path_and_query = match url.query() {
            Some(q) => format!("{}?{}", url.path(), q),
            None => url.path().to_string(),
        };

        let session = self.get_or_open_session(user_agent, proxy)?;

        let host_w = to_wide_z(host);
        let conn_raw = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
        if conn_raw.is_null() {
            let err = unsafe { GetLastError() };
            return Err(WinHttpError::InitBeforeSend(anyhow!(
                "WinHttpConnect failed (code {err})"
            )));
        }
        let conn = WinHttpHandle(conn_raw);

        let verb_w = to_wide_z(method.as_str());
        let path_w = to_wide_z(&path_and_query);
        let req_flags = if url.scheme() == "https" {
            WINHTTP_FLAG_SECURE
        } else {
            0
        };
        let req_raw = unsafe {
            WinHttpOpenRequest(
                conn.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                req_flags,
            )
        };
        if req_raw.is_null() {
            let err = unsafe { GetLastError() };
            return Err(WinHttpError::InitBeforeSend(anyhow!(
                "WinHttpOpenRequest failed (code {err})"
            )));
        }
        let req = WinHttpHandle(req_raw);

        let timeout_ms = timeout_ms.clamp(3_000, 60_000);
        unsafe {
            let _ = WinHttpSetTimeouts(req.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
        }

        // Strict mutation isolation: never follow 3xx redirects and never leak Windows' system cookie jar.
        let disable_flags: u32 = WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES;
        if unsafe {
            WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const disable_flags).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            )
        } == 0
        {
            let err = unsafe { GetLastError() };
            return Err(WinHttpError::InitBeforeSend(anyhow!(
                "WinHttpSetOption(DISABLE_FEATURE) failed (code {err})"
            )));
        }

        let proto: u32 = WINHTTP_PROTOCOL_FLAG_HTTP2;
        unsafe {
            let _ = WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
                (&raw const proto).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }

        for (name, value) in headers {
            if name.eq_ignore_ascii_case("host")
                || name.eq_ignore_ascii_case("connection")
                || name.eq_ignore_ascii_case("content-length")
                || name.eq_ignore_ascii_case("user-agent")
            {
                continue;
            }
            if name.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
                || value.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
            {
                continue;
            }
            let line = format!("{name}: {value}\r\n");
            let line_w = to_wide_z(&line);
            let len_chars = (line_w.len() - 1) as u32;
            let ok = unsafe {
                WinHttpAddRequestHeaders(
                    req.0,
                    line_w.as_ptr(),
                    len_chars,
                    WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(WinHttpError::InitBeforeSend(anyhow!(
                    "WinHttpAddRequestHeaders failed for {name} (code {err})"
                )));
            }
        }

        let body_bytes = body.unwrap_or(&[]);
        let body_len = u32::try_from(body_bytes.len())
            .map_err(|_| WinHttpError::InitBeforeSend(anyhow!("Request body exceeds u32")))?;
        let body_ptr = if body_bytes.is_empty() {
            std::ptr::null()
        } else {
            body_bytes.as_ptr().cast::<c_void>()
        };

        if unsafe {
            WinHttpSendRequest(
                req.0,
                std::ptr::null(),
                0,
                body_ptr,
                body_len,
                body_len,
                0,
            )
        } == 0
        {
            let err = unsafe { GetLastError() };
            let msg = anyhow!("WinHttpSendRequest failed (code {err})");
            return Err(
                if err == ERROR_WINHTTP_CANNOT_CONNECT
                    || err == ERROR_WINHTTP_NAME_NOT_RESOLVED
                    || err == ERROR_WINHTTP_SECURE_FAILURE
                {
                    WinHttpError::InitBeforeSend(msg)
                } else {
                    WinHttpError::AfterSend(msg)
                },
            );
        }

        if unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(WinHttpError::AfterSend(anyhow!(
                "WinHttpReceiveResponse failed (code {err})"
            )));
        }

        let mut status_code: u32 = 0;
        let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
        if unsafe {
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&raw mut status_code).cast::<c_void>(),
                &mut status_len,
                std::ptr::null_mut(),
            )
        } == 0
        {
            let err = unsafe { GetLastError() };
            return Err(WinHttpError::AfterSend(anyhow!(
                "WinHttpQueryHeaders(STATUS_CODE) failed (code {err})"
            )));
        }
        let status = StatusCode::from_u16(status_code as u16).map_err(|_| {
            WinHttpError::AfterSend(anyhow!("Invalid HTTP status code from WinHTTP: {status_code}"))
        })?;

        let response_headers = read_all_response_headers(req.0).map_err(WinHttpError::AfterSend)?;

        // When our local anti-block bridge rejects `CONNECT` before any TLS handshake or HTTP
        // request reaches SoundCloud, WinHTTP surfaces the proxy's `502` response as a normal
        // status code. Detect our explicit bridge marker so the caller can safely fall back to
        // `hyper` HTTP/2 without ever replaying a genuine upstream `502` from SoundCloud.
        if status == StatusCode::BAD_GATEWAY
            && response_headers.contains_key("x-rustsound-bridge-error")
        {
            return Err(WinHttpError::InitBeforeSend(anyhow!(
                "LocalBridge CONNECT failed before TLS handshake"
            )));
        }

        if let Some(cl) = response_headers
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<usize>().ok())
            && cl > MAX_RESPONSE_BYTES
        {
            return Err(WinHttpError::AfterSend(anyhow!(
                "HTTP body exceeds safety cap ({cl} bytes)"
            )));
        }

        let mut raw_body = BytesMut::new();
        loop {
            let mut avail: u32 = 0;
            if unsafe { WinHttpQueryDataAvailable(req.0, &mut avail) } == 0 {
                let err = unsafe { GetLastError() };
                return Err(WinHttpError::AfterSend(anyhow!(
                    "WinHttpQueryDataAvailable failed (code {err})"
                )));
            }
            if avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(64 * 1024);
            if to_read > MAX_RESPONSE_BYTES.saturating_sub(raw_body.len()) {
                return Err(WinHttpError::AfterSend(anyhow!(
                    "HTTP body exceeded safety cap"
                )));
            }
            let start = raw_body.len();
            raw_body.resize(start + to_read, 0);
            let mut read: u32 = 0;
            if unsafe {
                WinHttpReadData(
                    req.0,
                    raw_body[start..].as_mut_ptr().cast::<c_void>(),
                    to_read as u32,
                    &mut read,
                )
            } == 0
            {
                let err = unsafe { GetLastError() };
                return Err(WinHttpError::AfterSend(anyhow!(
                    "WinHttpReadData failed (code {err})"
                )));
            }
            raw_body.truncate(start + read as usize);
            if read == 0 {
                break;
            }
        }

        // Explicitly close request & connection handles before session Arc drops.
        drop(req);
        drop(conn);
        drop(session);

        let decoded = decode_content_encoding(&response_headers, raw_body.freeze())
            .map_err(WinHttpError::AfterSend)?;

        Ok(HttpResponse {
            status,
            headers: response_headers,
            body: decoded,
        })
    }
}

fn read_all_response_headers(req: *mut c_void) -> Result<HeaderMap> {
    let mut byte_len: u32 = 0;
    let first = unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut byte_len,
            std::ptr::null_mut(),
        )
    };
    if first == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER || byte_len == 0 {
            return Err(anyhow!("WinHttpQueryHeaders(RAW_HEADERS) failed (code {err})"));
        }
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    if unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            std::ptr::null(),
            buf.as_mut_ptr().cast::<c_void>(),
            &mut byte_len,
            std::ptr::null_mut(),
        )
    } == 0
    {
        let err = unsafe { GetLastError() };
        return Err(anyhow!("WinHttpQueryHeaders(RAW_HEADERS) read failed (code {err})"));
    }
    let u16_len = (byte_len as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..u16_len]);
    let mut map = HeaderMap::new();
    for line in text.split("\r\n").skip(1) {
        let line = line.trim_matches('\0').trim();
        if line.is_empty() {
            continue;
        }
        if let Some((raw_name, raw_val)) = line.split_once(':')
            && let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(raw_name.trim().as_bytes()),
                HeaderValue::from_str(raw_val.trim()),
            )
        {
            map.append(hn, hv);
        }
    }
    Ok(map)
}

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn winhttp_no_redirect_and_headers() {
        use bytes::Bytes;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).into_owned();
            let reply = concat!(
                "HTTP/1.1 302 Found\r\n",
                "Location: https://soundcloud.com/redirected\r\n",
                "X-Datadome: protected\r\n",
                "Set-Cookie: a=1; Path=/\r\n",
                "Set-Cookie: b=2; Path=/\r\n",
                "Content-Length: 4\r\n",
                "Connection: close\r\n\r\n",
                "body"
            );
            sock.write_all(reply.as_bytes()).await.unwrap();
            req_text
        });

        let client = WinHttpClient::new();
        let url = Url::parse(&format!("http://127.0.0.1:{port}/users/42/track_likes/99")).unwrap();
        let headers = vec![
            ("Accept".to_string(), "application/json, text/javascript, */*; q=0.01".to_string()),
            ("X-Datadome-ClientId".to_string(), "cid_test_123".to_string()),
            ("Cookie".to_string(), "datadome=cid_test_123".to_string()),
        ];
        let resp = tokio::task::spawn_blocking(move || {
            client.send_no_redirect_blocking(
                &Method::PUT,
                &url,
                crate::http::DEFAULT_USER_AGENT,
                &headers,
                Some(b"{}"),
                None,
                10_000,
            )
        })
        .await
        .unwrap()
        .map_err(|e| match e {
            WinHttpError::InitBeforeSend(e) | WinHttpError::AfterSend(e) => e,
        })
        .unwrap();

        assert_eq!(resp.status, StatusCode::FOUND, "must NOT follow 302 redirect");
        assert_eq!(resp.headers.get("x-datadome").unwrap(), "protected");
        let cookies: Vec<_> = resp
            .headers
            .get_all("set-cookie")
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(cookies.len(), 2, "must preserve multiple Set-Cookie headers: {cookies:?}");
        assert_eq!(resp.body, Bytes::from_static(b"body"));

        let raw_req = server.await.unwrap();
        let accept_count = raw_req
            .lines()
            .filter(|l| l.to_ascii_lowercase().starts_with("accept:"))
            .count();
        assert_eq!(accept_count, 1, "must send exactly one Accept header: {raw_req}");
        assert!(raw_req.contains("X-Datadome-ClientId: cid_test_123"), "{raw_req}");
        assert!(raw_req.contains("Cookie: datadome=cid_test_123"), "{raw_req}");
    }

    #[tokio::test]
    async fn winhttp_routes_through_local_bridge_proxy() {
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = target.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            sock.write_all(
                b"HTTP/1.1 200 OK\r\nX-Via: bridge\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            )
            .await
            .unwrap();
            req
        });

        let net = crate::NetClient::new(crate::NetConfig {
            mode: crate::NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        let bridge = crate::start_local_bridge(net, 0).await.unwrap();
        let proxy_addr = format!("127.0.0.1:{}", bridge.port);

        let client = WinHttpClient::new();
        let url = Url::parse(&format!("http://127.0.0.1:{target_port}/users/1/track_likes/2")).unwrap();
        let resp = tokio::task::spawn_blocking(move || {
            client.send_no_redirect_blocking(
                &Method::PUT,
                &url,
                crate::http::DEFAULT_USER_AGENT,
                &[("Accept".to_string(), "application/json".to_string())],
                None,
                Some(&proxy_addr),
                10_000,
            )
        })
        .await
        .unwrap()
        .map_err(|e| match e {
            WinHttpError::InitBeforeSend(e) | WinHttpError::AfterSend(e) => e,
        })
        .unwrap();

        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(resp.headers.get("x-via").unwrap(), "bridge");
        assert_eq!(resp.body.as_ref(), b"ok");
        let seen = server.await.unwrap();
        assert!(seen.starts_with("PUT "), "{seen}");
        bridge.stop();
    }

    #[tokio::test]
    async fn winhttp_https_connect_bridge_502_and_tls_drop_fallback_safely() {
        // 1. LocalBridge CONNECT failure (502 + X-Rustsound-Bridge-Error) -> InitBeforeSend (safe fallback)
        let proxy_502 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_502 = proxy_502.local_addr().unwrap().port();
        let srv_502 = tokio::spawn(async move {
            let (mut sock, _) = proxy_502.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = sock
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nX-Rustsound-Bridge-Error: connect-failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            req
        });
        let client = WinHttpClient::new();
        let url = Url::parse("https://api-v2.soundcloud.com/users/1/track_likes/2").unwrap();
        let p502 = format!("127.0.0.1:{port_502}");
        let res_502 = tokio::task::spawn_blocking(move || {
            client.send_no_redirect_blocking(
                &Method::PUT,
                &url,
                crate::http::DEFAULT_USER_AGENT,
                &[("Accept".to_string(), "application/json".to_string())],
                None,
                Some(&p502),
                5_000,
            )
        })
        .await
        .unwrap();
        let req_502 = srv_502.await.unwrap();
        assert!(req_502.starts_with("CONNECT api-v2.soundcloud.com:443"), "{req_502}");
        assert!(
            matches!(res_502, Err(WinHttpError::InitBeforeSend(_))),
            "LocalBridge CONNECT 502 must be classified as InitBeforeSend for safe fallback"
        );

        // 2. Real upstream 502 (without bridge marker) must NOT be misclassified as InitBeforeSend
        let upstream_502 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = upstream_502.local_addr().unwrap().port();
        let srv_up = tokio::spawn(async move {
            let (mut sock, _) = upstream_502.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await.unwrap();
            let _ = sock
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        });
        let client_up = WinHttpClient::new();
        let url_up = Url::parse(&format!("http://127.0.0.1:{up_port}/users/1/track_likes/2")).unwrap();
        let res_up = tokio::task::spawn_blocking(move || {
            client_up.send_no_redirect_blocking(
                &Method::PUT,
                &url_up,
                crate::http::DEFAULT_USER_AGENT,
                &[],
                None,
                None,
                5_000,
            )
        })
        .await
        .unwrap();
        srv_up.await.unwrap();
        assert_eq!(res_up.ok().map(|r| r.status), Some(StatusCode::BAD_GATEWAY));

        // 3. Proxy sends 200 Connection Established, receives Schannel ClientHello, then drops TCP (DPI RST)
        let proxy_drop = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_drop = proxy_drop.local_addr().unwrap().port();
        let srv_drop = tokio::spawn(async move {
            let (mut sock, _) = proxy_drop.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await.unwrap();
            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            let n_tls = sock.read(&mut buf).await.unwrap_or(0);
            let is_client_hello = n_tls >= 6 && buf[0] == 0x16 && buf[1] == 0x03 && buf[5] == 0x01;
            drop(sock);
            (n_tls, is_client_hello)
        });
        let client2 = WinHttpClient::new();
        let url2 = Url::parse("https://api-v2.soundcloud.com/users/1/track_likes/2").unwrap();
        let pdrop = format!("127.0.0.1:{port_drop}");
        let res_drop = tokio::task::spawn_blocking(move || {
            client2.send_no_redirect_blocking(
                &Method::PUT,
                &url2,
                crate::http::DEFAULT_USER_AGENT,
                &[("Accept".to_string(), "application/json".to_string())],
                None,
                Some(&pdrop),
                5_000,
            )
        })
        .await
        .unwrap();
        let (n_tls, is_ch) = srv_drop.await.unwrap();
        assert!(n_tls >= 44 && is_ch, "expected Schannel TLS ClientHello, got {n_tls} bytes");
        assert!(
            matches!(res_drop, Err(WinHttpError::InitBeforeSend(_))),
            "TLS handshake drop before HTTP send must be InitBeforeSend"
        );

        // 4. Empty-body PUT sends Content-Length: 0 and handles 204 with Content-Encoding: gzip cleanly
        let put_srv = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let put_port = put_srv.local_addr().unwrap().port();
        let srv_put = tokio::spawn(async move {
            let (mut sock, _) = put_srv.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = sock
                .write_all(b"HTTP/1.1 204 No Content\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            req
        });
        let client3 = WinHttpClient::new();
        let url3 = Url::parse(&format!("http://127.0.0.1:{put_port}/users/1/track_likes/2")).unwrap();
        let res_put = tokio::task::spawn_blocking(move || {
            client3.send_no_redirect_blocking(
                &Method::PUT,
                &url3,
                crate::http::DEFAULT_USER_AGENT,
                &[("Accept".to_string(), "application/json".to_string())],
                None,
                None,
                5_000,
            )
        })
        .await
        .unwrap();
        let raw_put = srv_put.await.unwrap();
        assert!(
            raw_put.to_ascii_lowercase().contains("content-length: 0"),
            "empty PUT must send Content-Length: 0: {raw_put}"
        );
        let put_resp = res_put
            .map_err(|e| match e {
                WinHttpError::InitBeforeSend(e) | WinHttpError::AfterSend(e) => e,
            })
            .expect("empty 204 response with Content-Encoding: gzip must succeed");
        assert_eq!(put_resp.status, StatusCode::NO_CONTENT);
        assert!(put_resp.body.is_empty());
    }
}
