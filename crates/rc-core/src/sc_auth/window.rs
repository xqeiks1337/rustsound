//! App-owned real browser window (Chromium CDP or Gecko profile) routed through `rc-net`'s
//! local PAC bridge so SoundCloud opens without VPN and Google/Apple/Email sign-in work natively.

use super::LoginStage;
use super::token::{
    SOUNDCLOUD_SIGNIN_URL, is_strict_soundcloud_cookie_domain, parse_oauth_token_input,
};
use anyhow::{Context, Result, anyhow};
use rc_net::{NetClient, SoundCloudCookie};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[cfg(any(target_os = "windows", target_os = "linux"))]
use super::browsers::{Browser, BrowserProcess, BrowserState, Engine, installed_browsers};
#[cfg(any(target_os = "windows", target_os = "linux"))]
use super::pickup::read_soundcloud_cookies_from_gecko_db;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use futures_util::StreamExt;

/// SoundCloud session state harvested from a real browser window.
#[derive(Debug, Clone, Default)]
pub struct BrowserSession {
    pub oauth_token: Option<String>,
    pub cookies: Vec<SoundCloudCookie>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengeOutcome {
    /// The requested state is now reflected in the user's SoundCloud account.
    Applied,
    /// The browser window closed before the requested state was observed.
    Closed,
}

static SIGNIN_PROFILE_RESET: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn signin_profile_root(data_root: &Path) -> PathBuf {
    data_root.join("browser-signin")
}

fn signin_profile_reset_marker(data_root: &Path) -> PathBuf {
    data_root.join("browser-signin.reset")
}

const CLEAR_SC_OAUTH_MARKER_NAME: &str = ".rustsound-clear-sc-oauth";

/// Marks existing sign-in browser profiles to clear ONLY SoundCloud's `oauth_token` cookie on
/// next open, keeping Google / Apple / Facebook sessions and browser cache intact for fast re-login.
pub fn mark_sc_logout_for_signin_profile(data_root: &Path) {
    let root = signin_profile_root(data_root);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir()
            && let Err(err) = std::fs::write(path.join(CLEAR_SC_OAUTH_MARKER_NAME), b"")
        {
            tracing::warn!(
                "Failed to write clear-sc-oauth marker in {}: {err}",
                path.display()
            );
        }
    }
}

fn sanitize_prefill_email(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.len() > 254
        || trimmed.chars().any(char::is_control)
        || trimmed.to_ascii_lowercase().contains("oauth_token")
    {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn build_prefill_email_js(email: &str) -> Option<String> {
    let json_val = serde_json::to_string(email).ok()?;
    Some(format!(
        "(() => {{\
            const val = {json_val};\
            const sel = 'input[type=\"email\"], input[name*=\"email\" i], input[autocomplete=\"username\"], input[placeholder*=\"email\" i], input[placeholder*=\"profile\" i]';\
            const el = Array.from(document.querySelectorAll(sel)).find((node) => !node.disabled && !node.readOnly && node.getClientRects().length > 0);\
            if (!el) return 'missing';\
            if (el.value === val) return 'filled';\
            const proto = Object.getPrototypeOf(el);\
            const desc = Object.getOwnPropertyDescriptor(proto, 'value') || Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');\
            if (desc && desc.set) desc.set.call(el, val); else el.value = val;\
            el.dispatchEvent(new Event('input', {{ bubbles: true }}));\
            el.dispatchEvent(new Event('change', {{ bubbles: true }}));\
            el.focus();\
            return 'filled';\
        }})()"
    ))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn consume_gecko_sc_oauth_clear(profile_dir: &Path) {
    let marker = profile_dir.join(CLEAR_SC_OAUTH_MARKER_NAME);
    if !marker.exists() {
        return;
    }
    let db_path = profile_dir.join("cookies.sqlite");
    if db_path.is_file() {
        match rusqlite::Connection::open(&db_path) {
            Ok(conn) => {
                let _ = conn.busy_timeout(Duration::from_secs(2));
                if let Err(err) = conn.execute(
                    "DELETE FROM moz_cookies WHERE name = 'oauth_token' AND (host = 'soundcloud.com' OR host LIKE '%.soundcloud.com')",
                    [],
                ) {
                    tracing::warn!("Failed to clear Gecko oauth_token cookie: {err}");
                    return;
                }
            }
            Err(err) => {
                tracing::warn!("Failed to open Gecko cookies.sqlite for oauth_token clear: {err}");
                return;
            }
        }
    }
    let _ = std::fs::remove_file(&marker);
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn consume_chromium_sc_oauth_clear(port: u16, page_ws_url: &str, profile_dir: &Path) -> bool {
    let marker = profile_dir.join(CLEAR_SC_OAUTH_MARKER_NAME);
    if !marker.exists() {
        return false;
    }
    let targets = [
        serde_json::json!({"name": "oauth_token", "url": "https://soundcloud.com"}),
        serde_json::json!({"name": "oauth_token", "url": "https://secure.soundcloud.com"}),
        serde_json::json!({"name": "oauth_token", "url": "https://api-v2.soundcloud.com"}),
        serde_json::json!({"name": "oauth_token", "domain": ".soundcloud.com"}),
        serde_json::json!({"name": "oauth_token", "domain": "soundcloud.com"}),
    ];
    // `Network.deleteCookies` MUST be sent to a page/target WebSocket, NOT the browser-level socket.
    let mut sock = match connect_browser_socket(page_ws_url).await {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!("Failed to open page DevTools socket on port {port} for oauth_token clear: {err:#}");
            return false;
        }
    };
    let mut cleared_any = false;
    let mut all_ok = true;
    for (idx, params) in targets.into_iter().enumerate() {
        let id = (idx + 1) as u64;
        let payload = serde_json::json!({
            "id": id,
            "method": "Network.deleteCookies",
            "params": params,
        })
        .to_string();
        match browser_socket_request(&mut sock, id, payload.as_bytes()).await {
            Ok(Some(raw)) => match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(val) if val["error"].is_null() => cleared_any = true,
                Ok(val) => {
                    tracing::warn!(
                        "Page rejected Network.deleteCookies: {}",
                        val["error"]["message"].as_str().unwrap_or("unknown")
                    );
                    all_ok = false;
                }
                Err(err) => {
                    tracing::warn!("Invalid CDP reply for Network.deleteCookies: {err}");
                    all_ok = false;
                }
            },
            Ok(None) => {
                tracing::warn!("Page DevTools socket closed during Network.deleteCookies");
                all_ok = false;
                break;
            }
            Err(err) => {
                tracing::warn!("Failed to delete Chromium oauth_token cookie: {err:#}");
                all_ok = false;
            }
        }
    }
    if all_ok {
        let _ = std::fs::remove_file(&marker);
    }
    cleared_any
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn try_prefill_chromium_email(port: u16, url: &str, email: String) {
    let Some(expr) = build_prefill_email_js(&email) else {
        return;
    };
    let payload = serde_json::json!({
        "id": 1,
        "method": "Runtime.evaluate",
        "params": {
            "expression": expr,
            "returnByValue": true
        }
    })
    .to_string();
    for _ in 0..16 {
        if let Ok(raw) = cdp_http_get(port, "/json/list").await
            && let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
        {
            for target in list.into_iter().filter(|t| is_page_of(t, url)) {
                if let Some(ws) = target["webSocketDebuggerUrl"].as_str()
                    && let Ok(mut sock) = connect_browser_socket(ws).await
                    && let Ok(Some(reply)) =
                        browser_socket_request(&mut sock, 1, payload.as_bytes()).await
                    && serde_json::from_str::<serde_json::Value>(&reply).is_ok_and(|v| {
                        v["result"]["result"]["value"].as_str() == Some("filled")
                    })
                {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(450)).await;
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn finish_signin_profile_reset(data_root: &Path) -> bool {
    let _lock = SIGNIN_PROFILE_RESET
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let marker = signin_profile_reset_marker(data_root);
    let dir = signin_profile_root(data_root);
    for attempt in 0..15 {
        if !marker.exists() {
            return true;
        }
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
        if (std::fs::remove_dir_all(&dir).is_ok() || !dir.exists())
            && std::fs::remove_file(&marker).is_ok()
        {
            return true;
        }
    }
    false
}

/// Deletes the isolated sign-in browser profile (called on logout).
pub fn reset_signin_profile(data_root: &Path) {
    if !signin_profile_root(data_root).exists() {
        return;
    }
    if let Err(err) = std::fs::write(signin_profile_reset_marker(data_root), b"") {
        tracing::warn!("Failed to schedule sign-in profile removal: {err}");
        return;
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let root = data_root.to_path_buf();
        std::thread::spawn(move || {
            if !finish_signin_profile_reset(&root) {
                tracing::warn!("Sign-in profile is still locked; will wipe before next login");
            }
        });
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn signin_profile_dir(data_root: &Path, browser_exe: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    browser_exe
        .to_string_lossy()
        .to_ascii_lowercase()
        .hash(&mut hasher);
    signin_profile_root(data_root).join(format!("{:016x}", hasher.finish()))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn extract_oauth_cookie_from_cdp_json(raw: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    for c in val.get("result")?.get("cookies")?.as_array()? {
        let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let domain = c.get("domain").and_then(|v| v.as_str()).unwrap_or("");
        let value = c.get("value").and_then(|v| v.as_str()).unwrap_or("");
        if name == "oauth_token"
            && is_strict_soundcloud_cookie_domain(domain)
            && let Some(tok) = parse_oauth_token_input(value)
        {
            return Some(tok);
        }
    }
    None
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn extract_soundcloud_cookies_from_cdp_json(raw: &str) -> Vec<SoundCloudCookie> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    val["result"]["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let domain = c["domain"].as_str()?;
            if !rc_net::sc_cookies::is_soundcloud_domain(domain)
                || c.get("partitionKey").is_some_and(|v| !v.is_null())
            {
                return None;
            }
            let expires = c["expires"].as_f64().or_else(|| c["expiry"].as_f64());
            let value = c["value"].as_str().or_else(|| {
                (c["value"]["type"].as_str() == Some("string"))
                    .then(|| c["value"]["value"].as_str())
                    .flatten()
            })?;
            Some(SoundCloudCookie {
                name: c["name"].as_str()?.into(),
                value: value.into(),
                domain: domain.into(),
                path: c["path"].as_str().unwrap_or("/").into(),
                secure: c["secure"].as_bool().unwrap_or(false),
                http_only: c["httpOnly"].as_bool().unwrap_or(false),
                expires: expires
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| v as i64),
            })
        })
        .collect()
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn cdp_http_get(port: u16, path: &str) -> Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        sock.write_all(req.as_bytes()).await?;
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = sock.read(&mut buf).await?;
            raw.extend_from_slice(&buf[..n]);
            if let Some(body) = complete_http_body(&raw, n == 0)? {
                return Ok(body);
            }
            anyhow::ensure!(raw.len() <= 2 * 1024 * 1024, "Browser HTTP response too large");
        }
    })
    .await
    .context("Browser HTTP response timeout")?
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn complete_http_body(raw: &[u8], eof: bool) -> Result<Option<String>> {
    let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        anyhow::ensure!(!eof, "Browser HTTP response ended before headers");
        return Ok(None);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]);
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .context("Malformed browser HTTP status line")?;
    anyhow::ensure!(status == 200, "Browser HTTP status {status}");
    let content_length = lines
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>())
        })
        .transpose()
        .context("Malformed browser Content-Length")?;
    let body = &raw[head_end + 4..];
    let body = match content_length {
        Some(len) if body.len() >= len => &body[..len],
        Some(_) if eof => anyhow::bail!("Browser HTTP response truncated"),
        None if eof => body,
        _ => return Ok(None),
    };
    Ok(Some(String::from_utf8_lossy(body).into_owned()))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
type BrowserSocket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn connect_browser_socket(ws_url: &str) -> Result<BrowserSocket> {
    let parsed = url::Url::parse(ws_url)?;
    anyhow::ensure!(
        parsed.scheme() == "ws"
            && parsed.host_str() == Some("127.0.0.1")
            && parsed.username().is_empty()
            && parsed.password().is_none(),
        "Refusing non-loopback browser WebSocket"
    );
    let port = parsed.port().context("Missing browser port")?;
    tokio::time::timeout(Duration::from_secs(3), async {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(2 * 1024 * 1024))
            .max_frame_size(Some(2 * 1024 * 1024));
        let (socket, _) =
            tokio_tungstenite::client_async_with_config(ws_url, tcp, Some(config)).await?;
        Ok::<_, anyhow::Error>(socket)
    })
    .await
    .context("Browser WebSocket handshake timeout")?
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn browser_socket_request(
    sock: &mut BrowserSocket,
    id: u64,
    payload: &[u8],
) -> Result<Option<String>> {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let deadline = Duration::from_secs(if id == 1 { 15 } else { 3 });
    tokio::time::timeout(deadline, async {
        sock.send(Message::Text(std::str::from_utf8(payload)?.to_owned().into()))
            .await?;
        while let Some(msg) = sock.next().await {
            match msg? {
                Message::Text(text) => {
                    if serde_json::from_str::<serde_json::Value>(&text)
                        .is_ok_and(|v| v["id"].as_u64() == Some(id))
                    {
                        return Ok(Some(text.to_string()));
                    }
                }
                Message::Ping(_) => sock.flush().await?,
                Message::Close(_) => return Ok(None),
                _ => {}
            }
        }
        Ok(None)
    })
    .await
    .context("Browser response timeout")?
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn chromium_version(port: u16) -> Result<serde_json::Value> {
    Ok(serde_json::from_str(&cdp_http_get(port, "/json/version").await?)?)
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn chromium_ws_url(port: u16) -> Result<String> {
    let ver = chromium_version(port).await?;
    Ok(ver["webSocketDebuggerUrl"]
        .as_str()
        .context("Browser did not expose webSocketDebuggerUrl")?
        .to_owned())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn chromium_user_agent(port: u16) -> Option<String> {
    let ver = chromium_version(port).await.ok()?;
    let ua = ver["User-Agent"].as_str()?.trim();
    (!ua.is_empty()).then(|| ua.to_string())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn chromium_command_reply(
    port: u16,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let mut sock = connect_browser_socket(&chromium_ws_url(port).await?).await?;
    let payload = serde_json::json!({"id": 1, "method": method, "params": params}).to_string();
    let reply = browser_socket_request(&mut sock, 1, payload.as_bytes())
        .await?
        .context("Browser closed DevTools socket")?;
    let reply: serde_json::Value = serde_json::from_str(&reply)?;
    anyhow::ensure!(
        reply["error"].is_null(),
        "Browser rejected {method}: {}",
        reply["error"]["message"].as_str().unwrap_or("unknown")
    );
    Ok(reply)
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn chromium_command(port: u16, method: &str, params: serde_json::Value) -> Result<()> {
    let _ = chromium_command_reply(port, method, params).await?;
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn is_reusable_blank_url(raw: &str) -> bool {
    let url = raw.trim().to_ascii_lowercase();
    url.is_empty()
        || url == "about:blank"
        || url.starts_with("chrome://newtab")
        || url.starts_with("edge://newtab")
        || url.starts_with("brave://newtab")
        || url.starts_with("vivaldi://newtab")
        || url.starts_with("opera://startpage")
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn find_page_ws_url(list: &[serde_json::Value], target_id: Option<&str>) -> Option<String> {
    if let Some(id) = target_id {
        return list.iter().find_map(|t| {
            (t["id"].as_str() == Some(id)
                && matches!(t["type"].as_str(), Some("page" | "webview")))
            .then(|| t["webSocketDebuggerUrl"].as_str().map(str::to_owned))
            .flatten()
        });
    }
    list.iter().find_map(|t| {
        matches!(t["type"].as_str(), Some("page" | "webview"))
            .then(|| t["webSocketDebuggerUrl"].as_str().map(str::to_owned))
            .flatten()
    })
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn find_reusable_blank_page_ws_url(list: &[serde_json::Value]) -> Option<String> {
    list.iter().find_map(|t| {
        (matches!(t["type"].as_str(), Some("page" | "webview"))
            && is_reusable_blank_url(t["url"].as_str().unwrap_or_default()))
        .then(|| t["webSocketDebuggerUrl"].as_str().map(str::to_owned))
        .flatten()
    })
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn chromium_page_refresh_payload(url: &str, cleared_oauth: bool) -> serde_json::Value {
    if cleared_oauth {
        serde_json::json!({
            "id": 1,
            "method": "Page.navigate",
            "params": { "url": url },
        })
    } else {
        serde_json::json!({
            "id": 1,
            "method": "Page.reload",
        })
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn cdp_page_navigate(ws: &str, url: &str) -> Result<()> {
    let mut sock = connect_browser_socket(ws).await?;
    let payload = chromium_page_refresh_payload(url, true).to_string();
    let reply = browser_socket_request(&mut sock, 1, payload.as_bytes())
        .await?
        .context("Browser closed DevTools socket")?;
    let reply: serde_json::Value = serde_json::from_str(&reply)?;
    anyhow::ensure!(
        reply["error"].is_null(),
        "Browser rejected Page.navigate: {}",
        reply["error"]["message"].as_str().unwrap_or("unknown")
    );
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn cdp_query_cookies(ws_url: &str, method: &str) -> Result<BrowserSession> {
    let mut sock = connect_browser_socket(ws_url).await?;
    let payload = if method == "Storage.getCookies" {
        br#"{"id":1,"method":"Storage.getCookies","params":{}}"#.as_slice()
    } else {
        br#"{"id":1,"method":"Network.getCookies","params":{"urls":["https://soundcloud.com","https://api-v2.soundcloud.com","https://secure.soundcloud.com"]}}"#.as_slice()
    };
    let raw = browser_socket_request(&mut sock, 1, payload)
        .await?
        .context("Browser closed DevTools socket")?;
    let val: serde_json::Value = serde_json::from_str(&raw)?;
    anyhow::ensure!(
        val["result"]["cookies"].is_array(),
        "Browser rejected {method}: {}",
        val["error"]["message"].as_str().unwrap_or("no cookies")
    );
    Ok(BrowserSession {
        oauth_token: extract_oauth_cookie_from_cdp_json(&raw),
        cookies: extract_soundcloud_cookies_from_cdp_json(&raw),
        user_agent: None,
    })
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn chromium_session(port: u16) -> Result<BrowserSession> {
    let ua = chromium_user_agent(port).await;
    let mut any_ok = false;
    let mut failure = None;
    let mut fallback_cookies = Vec::new();
    match chromium_ws_url(port).await {
        Ok(ws) => match cdp_query_cookies(&ws, "Storage.getCookies").await {
            Ok(mut session) if session.oauth_token.is_some() => {
                session.user_agent = ua;
                return Ok(session);
            }
            Ok(session) => {
                any_ok = true;
                fallback_cookies = session.cookies;
            }
            Err(err) => failure = Some(err),
        },
        Err(err) => failure = Some(err),
    }

    if let Ok(raw_list) = cdp_http_get(port, "/json/list").await
        && let Ok(targets) = serde_json::from_str::<Vec<serde_json::Value>>(&raw_list)
    {
        for target in targets {
            if matches!(target["type"].as_str(), Some("page" | "webview"))
                && let Some(ws) = target["webSocketDebuggerUrl"].as_str()
            {
                match cdp_query_cookies(ws, "Network.getCookies").await {
                    Ok(mut session) if session.oauth_token.is_some() => {
                        session.user_agent = ua;
                        return Ok(session);
                    }
                    Ok(session) => {
                        any_ok = true;
                        if fallback_cookies.is_empty() && !session.cookies.is_empty() {
                            fallback_cookies = session.cookies;
                        }
                    }
                    Err(err) => failure = failure.or(Some(err)),
                }
            }
        }
    }

    match failure {
        Some(err) if !any_ok => Err(err),
        _ => Ok(BrowserSession {
            oauth_token: None,
            cookies: fallback_cookies,
            user_agent: ua,
        }),
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn is_page_of(target: &serde_json::Value, url: &str) -> bool {
    let host = |u: &str| {
        url::Url::parse(u)
            .ok()
            .and_then(|p| p.host_str().map(|h| h.to_ascii_lowercase()))
    };
    matches!(target["type"].as_str(), Some("page" | "webview"))
        && match (host(target["url"].as_str().unwrap_or_default()), host(url)) {
            (Some(page), Some(wanted)) => {
                page == wanted
                    || page.ends_with(&format!(".{wanted}"))
                    || (rc_net::sc_cookies::is_soundcloud_domain(&wanted)
                        && rc_net::sc_cookies::is_soundcloud_domain(&page))
            }
            _ => false,
        }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn show_chromium_page(
    port: u16,
    url: &str,
    profile_dir: &Path,
    account_token: Option<&str>,
    seed_cookies: &[SoundCloudCookie],
    prefill_email: Option<&str>,
) -> Result<()> {
    let mut changed = false;
    let mut cleared_oauth = false;
    let mut reusable_blank_target: Option<(Option<String>, String)> = None;
    let mut pages = Vec::new();
    let mut any_page_ws: Option<String> = None;
    let mut any_blank_ws: Option<String> = None;
    for _ in 0..16 {
        if let Ok(raw) = cdp_http_get(port, "/json/list").await
            && let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
        {
            if any_page_ws.is_none() {
                any_page_ws = find_page_ws_url(&list, None);
            }
            if any_blank_ws.is_none() {
                any_blank_ws = find_reusable_blank_page_ws_url(&list);
            }
            pages = list.into_iter().filter(|t| is_page_of(t, url)).collect();
            if !pages.is_empty() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Clear ONLY SoundCloud's oauth_token via a page-level CDP WebSocket so logout never
    // re-captures an old token while preserving Google/Apple/Facebook sessions inside the profile.
    if account_token.is_none() && profile_dir.join(CLEAR_SC_OAUTH_MARKER_NAME).exists() {
        let mut clear_ws = pages
            .iter()
            .find_map(|p| p["webSocketDebuggerUrl"].as_str().map(str::to_owned))
            .or_else(|| {
                if let Some(ws) = any_blank_ws.clone() {
                    reusable_blank_target = Some((None, ws.clone()));
                    Some(ws)
                } else {
                    any_page_ws.clone()
                }
            });
        if clear_ws.is_none() {
            match chromium_command_reply(
                port,
                "Target.createTarget",
                serde_json::json!({"url": "about:blank"}),
            )
            .await
            {
                Ok(reply) => {
                    let created_id = reply["result"]["targetId"].as_str().map(str::to_owned);
                    for attempt in 0..6 {
                        if attempt > 0 {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                        if let Ok(raw) = cdp_http_get(port, "/json/list").await
                            && let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
                            && let Some(ws) = find_page_ws_url(&list, created_id.as_deref())
                        {
                            clear_ws = Some(ws.clone());
                            reusable_blank_target = Some((created_id.clone(), ws));
                            break;
                        }
                    }
                    if clear_ws.is_none()
                        && let Some(id) = created_id
                    {
                        let _ = chromium_command(
                            port,
                            "Target.closeTarget",
                            serde_json::json!({"targetId": id}),
                        )
                        .await;
                    }
                }
                Err(err) => {
                    tracing::warn!("Failed to create blank tab for oauth_token clear: {err:#}");
                }
            }
        }
        if let Some(ws) = clear_ws
            && consume_chromium_sc_oauth_clear(port, &ws, profile_dir).await
        {
            changed = true;
            cleared_oauth = true;
        }
    }

    let mut to_set: Vec<serde_json::Value> = Vec::new();
    if let Some(tok) = account_token {
        to_set.push(serde_json::json!({
            "name": "oauth_token",
            "value": tok,
            "domain": ".soundcloud.com",
            "path": "/",
            "secure": true,
        }));
    }
    for c in seed_cookies {
        if c.name.eq_ignore_ascii_case("oauth_token") {
            continue;
        }
        if rc_net::sc_cookies::is_soundcloud_domain(&c.domain) {
            to_set.push(serde_json::json!({
                "name": c.name,
                "value": c.value,
                "domain": c.domain,
                "path": c.path,
                "secure": c.secure,
                "httpOnly": c.http_only,
            }));
        }
    }
    if !to_set.is_empty() {
        let current = chromium_session(port).await.ok();
        let needs_token = account_token
            .is_some_and(|t| current.as_ref().and_then(|s| s.oauth_token.as_deref()) != Some(t));
        if needs_token || current.is_none() {
            let _ = chromium_command(port, "Storage.setCookies", serde_json::json!({"cookies": to_set})).await;
            changed = true;
        }
    }

    if pages.is_empty() {
        if let Some((created_id, ws)) = reusable_blank_target {
            if let Err(err) = cdp_page_navigate(&ws, url).await {
                tracing::warn!("Failed to reuse blank tab via Page.navigate: {err:#}");
                if let Some(id) = created_id {
                    let _ = chromium_command(
                        port,
                        "Target.closeTarget",
                        serde_json::json!({"targetId": id}),
                    )
                    .await;
                }
                chromium_command(port, "Target.createTarget", serde_json::json!({"url": url})).await?;
            }
        } else {
            chromium_command(port, "Target.createTarget", serde_json::json!({"url": url})).await?;
        }
    } else if changed {
        let payload = chromium_page_refresh_payload(url, cleared_oauth).to_string();
        for page in pages {
            if let Some(ws) = page["webSocketDebuggerUrl"].as_str()
                && let Ok(mut sock) = connect_browser_socket(ws).await
            {
                let _ = browser_socket_request(&mut sock, 1, payload.as_bytes()).await;
            }
        }
    }
    if let Some(email) = sanitize_prefill_email(prefill_email) {
        let target_url = url.to_string();
        tokio::spawn(async move {
            try_prefill_chromium_email(port, &target_url, email).await;
        });
    }
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn prioritize_browsers(browsers: &mut [Browser], preferred_browser_id: Option<&str>) {
    let Some(pref_lc) = preferred_browser_id
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    browsers.sort_by_key(|b| b.exe.to_string_lossy().to_ascii_lowercase() != pref_lc);
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn gecko_settings(pac_url: &str) -> String {
    let settings: [(&str, serde_json::Value); 12] = [
        ("network.proxy.type", 2.into()),
        ("network.proxy.autoconfig_url", pac_url.into()),
        ("browser.shell.checkDefaultBrowser", false.into()),
        ("browser.aboutwelcome.enabled", false.into()),
        ("zen.welcome-screen.seen", true.into()),
        ("browser.tabs.warnOnClose", false.into()),
        ("browser.sessionstore.resume_from_crash", false.into()),
        ("browser.privatebrowsing.autostart", false.into()),
        ("privacy.sanitize.sanitizeOnShutdown", false.into()),
        ("privacy.clearOnShutdown.cookies", false.into()),
        ("privacy.clearOnShutdown_v2.cookiesAndStorage", false.into()),
        ("storage.sqlite.exclusiveLock.enabled", false.into()),
    ];
    settings
        .iter()
        .map(|(k, v)| format!("user_pref(\"{k}\", {v});\n"))
        .collect()
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn start_browser(
    browser: &Browser,
    profile_dir: &Path,
    pac_url: &str,
    url: &str,
) -> Result<(BrowserProcess, u16)> {
    std::fs::create_dir_all(profile_dir).context("РќРµ СѓРґР°Р»РѕСЃСЊ СЃРѕР·РґР°С‚СЊ РїСЂРѕС„РёР»СЊ РІС…РѕРґР°")?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .context("РќРµ СѓРґР°Р»РѕСЃСЊ РІС‹РґРµР»РёС‚СЊ Р»РѕРєР°Р»СЊРЅС‹Р№ РїРѕСЂС‚")?
        .local_addr()?
        .port();
    let mut cmd = std::process::Command::new(&browser.exe);
    match browser.engine {
        Engine::Gecko => {
            std::fs::write(profile_dir.join("user.js"), gecko_settings(pac_url))?;
            cmd.arg("-no-remote");
            #[cfg(target_os = "windows")]
            cmd.arg("-no-deelevate");
            cmd.arg("-profile")
                .arg(profile_dir)
                .args(["-new-window", url]);
        }
        Engine::Chromium => {
            cmd.arg(format!("--user-data-dir={}", profile_dir.display()))
                .arg(format!("--proxy-pac-url={pac_url}"))
                .arg(format!("--remote-debugging-port={port}"))
                .args([
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--hide-crash-restore-bubble",
                    "--disable-features=Translate",
                ]);
            #[cfg(target_os = "windows")]
            cmd.arg("--do-not-de-elevate");
            cmd.arg(url);
        }
    }
    let mut process = BrowserProcess::start(&mut cmd)?;
    let started = std::time::Instant::now();
    let mut window_since: Option<std::time::Instant> = None;
    loop {
        let state = process.state();
        let ready = match browser.engine {
            Engine::Gecko => state == BrowserState::Open,
            Engine::Chromium => cdp_http_get(port, "/json/version").await.is_ok(),
        };
        if ready {
            return Ok((process, port));
        }
        anyhow::ensure!(state != BrowserState::Closed, "Р±СЂР°СѓР·РµСЂ СЃСЂР°Р·Сѓ Р·Р°РєСЂС‹Р»СЃСЏ");
        if state == BrowserState::Open {
            window_since.get_or_insert_with(std::time::Instant::now);
        }
        anyhow::ensure!(
            window_since.is_none_or(|since| since.elapsed() < Duration::from_secs(12)),
            "Р±СЂР°СѓР·РµСЂ РЅРµ РґР°С‘С‚ РїСЂРѕРіСЂР°РјРјРµ СѓРІРёРґРµС‚СЊ РІС…РѕРґ (DevTools Р·Р°Р±Р»РѕРєРёСЂРѕРІР°РЅ)"
        );
        anyhow::ensure!(
            started.elapsed() < Duration::from_secs(45),
            "Р±СЂР°СѓР·РµСЂ РЅРµ РѕС‚РєСЂС‹Р» РѕРєРЅРѕ Р·Р° 45 СЃРµРєСѓРЅРґ"
        );
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
}

/// Handle to the app-owned real browser window. Dropping closes every child process cleanly.
pub struct SoundCloudWindow {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    process: BrowserProcess,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    engine: Engine,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    browser_name: String,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    browser_exe: PathBuf,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    port: u16,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    profile_dir: PathBuf,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    _bridge: rc_net::LocalBridgeHandle,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    _permit: tokio::sync::MutexGuard<'static, ()>,
}

impl SoundCloudWindow {
    pub fn browser_name(&self) -> &str {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            &self.browser_name
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            "Browser"
        }
    }

    pub async fn open(
        net: &Arc<NetClient>,
        data_root: &Path,
        url: &str,
        preferred_browser_id: Option<&str>,
        account_token: Option<&str>,
        seed_cookies: &[SoundCloudCookie],
        prefill_email: Option<&str>,
    ) -> Result<Self> {
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            let _ = (
                net,
                data_root,
                url,
                preferred_browser_id,
                account_token,
                seed_cookies,
                prefill_email,
            );
            Err(super::AuthError::WindowsOnly.into())
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            let mut browsers = tokio::task::spawn_blocking(installed_browsers).await?;
            if browsers.is_empty() {
                return Err(super::AuthError::NoBrowserFound.into());
            }
            Self::open_with(
                &mut browsers,
                net,
                data_root,
                url,
                preferred_browser_id,
                account_token,
                seed_cookies,
                prefill_email,
            )
            .await
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[allow(clippy::too_many_arguments)]
    async fn open_with(
        browsers: &mut [Browser],
        net: &Arc<NetClient>,
        data_root: &Path,
        url: &str,
        preferred_browser_id: Option<&str>,
        account_token: Option<&str>,
        seed_cookies: &[SoundCloudCookie],
        prefill_email: Option<&str>,
    ) -> Result<Self> {
        static WINDOW: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let permit = tokio::time::timeout(Duration::from_secs(8), WINDOW.lock())
            .await
            .map_err(|_| super::AuthError::ProfileLocked)?;

        let bridge = rc_net::start_local_bridge(net.clone(), 0)
            .await
            .context("РќРµ СѓРґР°Р»РѕСЃСЊ Р·Р°РїСѓСЃС‚РёС‚СЊ Р»РѕРєР°Р»СЊРЅС‹Р№ РјРѕСЃС‚ РѕР±С…РѕРґР° РґР»СЏ Р±СЂР°СѓР·РµСЂР°")?;

        // Warm bypass routes concurrently in the background so the browser window opens immediately.
        let net_warm = net.clone();
        tokio::spawn(async move {
            tokio::join!(
                net_warm.ensure_strategy_for_host("soundcloud.com", 443),
                net_warm.ensure_strategy_for_host("secure.soundcloud.com", 443),
                net_warm.ensure_strategy_for_host("api-v2.soundcloud.com", 443),
                net_warm.ensure_strategy_for_host("a-v2.sndcdn.com", 443),
                net_warm.ensure_strategy_for_host("geo.captcha-delivery.com", 443),
            );
        });

        let reset_root = data_root.to_path_buf();
        let reset_ok = tokio::task::spawn_blocking(move || finish_signin_profile_reset(&reset_root))
            .await?;
        if !reset_ok {
            return Err(super::AuthError::ProfileLocked.into());
        }

        prioritize_browsers(browsers, preferred_browser_id);

        let mut last_err: anyhow::Error = super::AuthError::NoBrowserFound.into();
        for browser in browsers.iter() {
            let profile_dir = signin_profile_dir(data_root, &browser.exe);
            let is_new = !profile_dir.exists();
            let name = browser.name();
            if browser.engine == Engine::Gecko && account_token.is_none() {
                let pdir = profile_dir.clone();
                let _ = tokio::task::spawn_blocking(move || consume_gecko_sc_oauth_clear(&pdir))
                    .await;
            }
            match start_browser(browser, &profile_dir, &bridge.pac_url(), url).await {
                Ok((process, port)) => {
                    if browser.engine == Engine::Chromium
                        && let Err(err) = show_chromium_page(
                            port,
                            url,
                            &profile_dir,
                            account_token,
                            seed_cookies,
                            prefill_email,
                        )
                        .await
                    {
                        tracing::warn!("{name} failed to navigate cleanly: {err:#}");
                    }
                    return Ok(Self {
                        process,
                        engine: browser.engine,
                        browser_name: name,
                        browser_exe: browser.exe.clone(),
                        port,
                        profile_dir,
                        _bridge: bridge,
                        _permit: permit,
                    });
                }
                Err(err) => {
                    tracing::warn!("{name} failed to launch login window: {err:#}");
                    if is_new {
                        let _ = std::fs::remove_dir_all(&profile_dir);
                    }
                    last_err = anyhow::Error::new(super::AuthError::BrowserLaunchFailed {
                        browser: name,
                        detail: format!("{err:#}"),
                    });
                }
            }
        }
        Err(last_err)
    }

    pub fn poll_interval(&self) -> Duration {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            match self.engine {
                Engine::Chromium => Duration::from_millis(450),
                Engine::Gecko => Duration::from_millis(1400),
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Duration::from_millis(1000)
        }
    }

    pub fn closed(&mut self) -> bool {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            self.process.state() == BrowserState::Closed
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            true
        }
    }

    pub async fn session(&self) -> Result<BrowserSession> {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            if self.engine == Engine::Chromium {
                return chromium_session(self.port).await;
            }
            let db = self.profile_dir.join("cookies.sqlite");
            let exe = self.browser_exe.clone();
            let cookies =
                tokio::task::spawn_blocking(move || read_soundcloud_cookies_from_gecko_db(&db))
                    .await?;
            let oauth_token = cookies.iter().find_map(|c| {
                (c.name == "oauth_token" && is_strict_soundcloud_cookie_domain(&c.domain))
                    .then(|| parse_oauth_token_input(&c.value))
                    .flatten()
            });
            let user_agent = super::browsers::detect_gecko_user_agent(&exe);
            Ok(BrowserSession {
                oauth_token,
                cookies,
                user_agent,
            })
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err(super::AuthError::WindowsOnly.into())
        }
    }

    pub async fn close(mut self) {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            if self.engine == Engine::Chromium && !self.process.exited() {
                let req = chromium_command(self.port, "Browser.close", serde_json::json!({}));
                let _ = tokio::time::timeout(Duration::from_secs(4), req).await;
            } else {
                self.process.ask_to_close();
            }
            for _ in 0..40 {
                if self.process.exited() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Launches the real chosen (or default) browser window with the local PAC bypass bridge and
/// automatically captures `oauth_token`, cookies, and `User-Agent` once the user signs in.
pub async fn sign_in_via_browser<T, F, Fut, S>(
    net: Arc<NetClient>,
    data_root: &Path,
    preferred_browser_id: Option<&str>,
    prefill_email: Option<&str>,
    mut on_stage: S,
    mut confirm: F,
) -> Result<T>
where
    F: FnMut(BrowserSession) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
    S: FnMut(LoginStage),
{
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (
            net,
            data_root,
            preferred_browser_id,
            prefill_email,
            &mut on_stage,
            confirm,
        );
        Err(super::AuthError::WindowsOnly.into())
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        on_stage(LoginStage::LaunchingBrowser(
            "Р±СЂР°СѓР·РµСЂ РїРѕ СѓРјРѕР»С‡Р°РЅРёСЋ".to_string(),
        ));
        let mut window = SoundCloudWindow::open(
            &net,
            data_root,
            SOUNDCLOUD_SIGNIN_URL,
            preferred_browser_id,
            None,
            &[],
            prefill_email,
        )
        .await?;
        let browser_name = window.browser_name().to_string();
        on_stage(LoginStage::WaitingForSignIn(browser_name));

        let pause = window.poll_interval();
        let started_at = tokio::time::Instant::now();
        let deadline = started_at + Duration::from_secs(600);
        let mut last_attempt: Option<(String, tokio::time::Instant)> = None;
        let mut last_error: Option<anyhow::Error> = None;
        let mut browser_error: Option<anyhow::Error> = None;

        while tokio::time::Instant::now() < deadline {
            let closed = window.closed();
            let harvested = match window.session().await {
                Ok(session) => {
                    browser_error = None;
                    session
                }
                Err(err) => {
                    if started_at.elapsed() >= Duration::from_secs(10) {
                        browser_error = Some(err.context("РќРµ СѓРґР°Р»РѕСЃСЊ РїСЂРѕС‡РёС‚Р°С‚СЊ СЃРµСЃСЃРёСЋ РёР· Р±СЂР°СѓР·РµСЂР°"));
                    }
                    BrowserSession::default()
                }
            };
            let now = tokio::time::Instant::now();
            let should_verify = harvested.oauth_token.as_deref().is_some_and(|tok| {
                last_attempt
                    .as_ref()
                    .is_none_or(|(prev, retry_at)| prev != tok || now >= *retry_at)
            });
            if should_verify && let Some(token) = harvested.oauth_token.clone() {
                on_stage(LoginStage::VerifyingSession);
                let result = tokio::time::timeout_at(
                    deadline.min(now + Duration::from_secs(60)),
                    confirm(harvested),
                )
                .await;
                last_attempt = Some((token, tokio::time::Instant::now() + Duration::from_secs(15)));
                let err = match result {
                    Ok(Ok(profile)) => {
                        tokio::spawn(window.close());
                        return Ok(profile);
                    }
                    Ok(Err(e)) => e,
                    Err(_) => anyhow!("SoundCloud РЅРµ РїРѕРґС‚РІРµСЂРґРёР» СЃРµСЃСЃРёСЋ РІРѕРІСЂРµРјСЏ"),
                };
                on_stage(LoginStage::VerificationRetrying {
                    reason: format!("{err:#}"),
                    retry_in_secs: 15,
                });
                last_error = Some(err);
            }
            if closed {
                return Err(last_error
                    .unwrap_or_else(|| super::AuthError::WindowClosedBeforeSignIn.into()));
            }
            tokio::time::sleep(pause).await;
        }

        Err(last_error
            .or(browser_error)
            .unwrap_or_else(|| super::AuthError::TimedOut.into()))
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn cdp_cookie_parser_filters_strict_domains_and_partitions() {
        let raw = serde_json::json!({
            "result": {
                "cookies": [
                    { "name": "oauth_token", "value": "2-123-456-tokentokentoken", "domain": ".soundcloud.com", "path": "/", "secure": true, "httpOnly": true, "expires": 9999999999.0 },
                    { "name": "oauth_token", "value": "2-evil-tokentokentoken", "domain": "evil-soundcloud.com", "path": "/", "secure": true },
                    { "name": "datadome", "value": "dd123", "domain": ".soundcloud.com", "path": "/", "secure": true, "partitionKey": {"topLevelSite": "https://other.test"} },
                    { "name": "datadome", "value": "dd_real", "domain": ".soundcloud.com", "path": "/", "secure": true }
                ]
            }
        })
        .to_string();
        assert_eq!(
            extract_oauth_cookie_from_cdp_json(&raw).as_deref(),
            Some("2-123-456-tokentokentoken")
        );
        let cookies = extract_soundcloud_cookies_from_cdp_json(&raw);
        assert_eq!(cookies.len(), 2);
        assert!(cookies.iter().any(|c| c.name == "datadome" && c.value == "dd_real"));
    }

    #[test]
    fn logout_marker_preserves_profile_dir_and_prefill_email_escapes_safely() {
        let dir = std::env::temp_dir().join(format!(
            "rustsound_sc_profile_marker_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let prof = dir.join("browser-signin").join("abcdef");
        std::fs::create_dir_all(&prof).unwrap();
        let sentinel = prof.join("google_cookies.keep");
        std::fs::write(&sentinel, b"keep").unwrap();

        mark_sc_logout_for_signin_profile(&dir);
        assert!(sentinel.exists(), "logout must keep browser profile files intact");
        assert!(prof.join(CLEAR_SC_OAUTH_MARKER_NAME).exists());
        assert!(!signin_profile_reset_marker(&dir).exists());

        assert!(sanitize_prefill_email(Some("")).is_none());
        assert!(sanitize_prefill_email(Some("oauth_token=2-123")).is_none());
        assert!(sanitize_prefill_email(Some("bad\nemail")).is_none());
        let evil = "user\"';alert(1)//@example.com";
        let js = build_prefill_email_js(evil).unwrap();
        assert!(
            js.contains("\"user\\\"';alert(1)//@example.com\""),
            "prefill email must be JSON-escaped: {js}"
        );
        assert!(js.contains("querySelectorAll(sel)"));
        assert!(js.contains("getClientRects().length > 0"));
        assert!(js.contains("!node.disabled && !node.readOnly"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_page_of_matches_soundcloud_redirects_and_rejects_lookalikes() {
        let sc_signin = serde_json::json!({"type": "page", "url": "https://soundcloud.com/signin"});
        let sc_secure = serde_json::json!({"type": "page", "url": "https://secure.soundcloud.com/authorize"});
        let evil = serde_json::json!({"type": "page", "url": "https://evil-soundcloud.com/signin"});
        assert!(is_page_of(&sc_signin, "https://secure.soundcloud.com/authorize"));
        assert!(is_page_of(&sc_secure, "https://soundcloud.com/signin"));
        assert!(!is_page_of(&evil, "https://soundcloud.com/signin"));
        assert!(!is_page_of(&evil, "https://secure.soundcloud.com/authorize"));
    }

    #[test]
    fn prioritize_browsers_preserves_default_order_unless_explicitly_preferred() {
        let make = |exe: &str, engine: Engine| Browser {
            exe: PathBuf::from(exe),
            engine,
        };
        let original = || {
            vec![
                make(r"C:\Program Files\Google\Chrome\Application\chrome.exe", Engine::Chromium),
                make(r"C:\Program Files\Mozilla Firefox\firefox.exe", Engine::Gecko),
                make(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", Engine::Chromium),
            ]
        };

        // None, blank, or unknown preferred ID must strictly preserve installed_browsers() order.
        for pref in [None, Some(""), Some("   "), Some(r"C:\Missing\browser.exe")] {
            let mut browsers = original();
            prioritize_browsers(&mut browsers, pref);
            let exes: Vec<_> = browsers.iter().map(|b| b.exe.to_string_lossy().into_owned()).collect();
            assert_eq!(
                exes,
                vec![
                    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                    r"C:\Program Files\Mozilla Firefox\firefox.exe",
                    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                ],
                "failed for pref={pref:?}"
            );
        }

        // Explicit preferred browser (case-insensitive, trimmed) moves first; remaining keep original order.
        let mut browsers = original();
        prioritize_browsers(
            &mut browsers,
            Some(r"  c:\program files (x86)\microsoft\edge\application\msedge.exe  "),
        );
        let exes: Vec<_> = browsers.iter().map(|b| b.exe.to_string_lossy().into_owned()).collect();
        assert_eq!(
            exes,
            vec![
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                r"C:\Program Files\Mozilla Firefox\firefox.exe",
            ]
        );
    }

    #[test]
    fn chromium_page_refresh_uses_navigate_after_oauth_clear() {
        let signin = "https://soundcloud.com/signin";
        let after_clear = chromium_page_refresh_payload(signin, true);
        assert_eq!(after_clear["method"], "Page.navigate");
        assert_eq!(after_clear["params"]["url"], signin);

        let after_seed = chromium_page_refresh_payload(signin, false);
        assert_eq!(after_seed["method"], "Page.reload");
        assert!(after_seed.get("params").is_none());
    }

    #[test]
    fn find_page_ws_url_prefers_matching_target_id_and_skips_non_pages() {
        let list = vec![
            serde_json::json!({
                "id": "sw-1",
                "type": "service_worker",
                "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/page/sw-1"
            }),
            serde_json::json!({
                "id": "tab-1",
                "type": "page",
                "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/page/tab-1"
            }),
            serde_json::json!({
                "id": "tab-2",
                "type": "page",
                "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/page/tab-2"
            }),
        ];
        assert_eq!(
            find_page_ws_url(&list, Some("tab-2")).as_deref(),
            Some("ws://127.0.0.1:9222/devtools/page/tab-2")
        );
        assert!(find_page_ws_url(&list, Some("missing")).is_none());
        assert_eq!(
            find_page_ws_url(&list, None).as_deref(),
            Some("ws://127.0.0.1:9222/devtools/page/tab-1")
        );
        assert!(find_page_ws_url(&list[..1], None).is_none());
        assert!(is_reusable_blank_url(""));
        assert!(is_reusable_blank_url("about:blank"));
        assert!(is_reusable_blank_url("chrome://newtab/"));
        assert!(is_reusable_blank_url("edge://newtab/"));
        assert!(!is_reusable_blank_url("https://accounts.google.com/signin"));
    }

    async fn read_http_head(sock: &mut tokio::net::TcpStream) -> std::io::Result<String> {
        use tokio::io::AsyncReadExt;
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let n = sock.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    async fn ws_read_text_frame(
        sock: &mut tokio::net::TcpStream,
    ) -> std::io::Result<Option<String>> {
        use tokio::io::AsyncReadExt;
        let mut hdr = [0u8; 2];
        if sock.read_exact(&mut hdr).await.is_err() {
            return Ok(None);
        }
        let opcode = hdr[0] & 0x0f;
        if opcode == 0x8 {
            return Ok(None);
        }
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7f) as usize;
        if len == 126 {
            let mut ext = [0u8; 2];
            sock.read_exact(&mut ext).await?;
            len = u16::from_be_bytes(ext) as usize;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            sock.read_exact(&mut ext).await?;
            len = u64::from_be_bytes(ext) as usize;
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            sock.read_exact(&mut m).await?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len];
        sock.read_exact(&mut payload).await?;
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        Ok(Some(String::from_utf8_lossy(&payload).into_owned()))
    }

    async fn ws_write_text_frame(
        sock: &mut tokio::net::TcpStream,
        text: &str,
    ) -> std::io::Result<()> {
        use tokio::io::AsyncWriteExt;
        let bytes = text.as_bytes();
        let mut frame = Vec::with_capacity(bytes.len() + 4);
        frame.push(0x81);
        if bytes.len() < 126 {
            frame.push(bytes.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(bytes);
        sock.write_all(&frame).await?;
        sock.flush().await
    }

    #[derive(Clone)]
    struct MockCdpState {
        targets: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
        events: Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>,
        delay_created_target_polls: Arc<std::sync::atomic::AtomicUsize>,
        created_pending: Arc<std::sync::Mutex<Option<serde_json::Value>>>,
        fail_page_navigate: bool,
    }

    async fn spawn_mock_cdp(state: MockCdpState) -> (u16, tokio::task::JoinHandle<()>) {
        use base64::Engine;
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let st = state.clone();
                tokio::spawn(async move {
                    let Ok(head) = read_http_head(&mut sock).await else {
                        return;
                    };
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_string();
                    if let Some(key) = head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.trim()
                            .eq_ignore_ascii_case("sec-websocket-key")
                            .then(|| v.trim().to_string())
                    }) {
                        let mut sha_in = key;
                        sha_in.push_str("258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
                        let digest =
                            ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, sha_in.as_bytes());
                        let accept = base64::engine::general_purpose::STANDARD.encode(digest.as_ref());
                        let resp = format!(
                            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                        );
                        if sock.write_all(resp.as_bytes()).await.is_err() {
                            return;
                        }
                        while let Ok(Some(text)) = ws_read_text_frame(&mut sock).await {
                            let Ok(msg) = serde_json::from_str::<serde_json::Value>(&text) else {
                                continue;
                            };
                            let id = msg["id"].as_u64().unwrap_or(1);
                            let method = msg["method"].as_str().unwrap_or("").to_string();
                            st.events.lock().unwrap().push((path.clone(), msg.clone()));
                            let reply = match method.as_str() {
                                "Target.createTarget" => {
                                    let url = msg["params"]["url"].as_str().unwrap_or("about:blank");
                                    let tid = format!("created-{}", st.events.lock().unwrap().len());
                                    let entry = serde_json::json!({
                                        "id": tid,
                                        "type": "page",
                                        "url": url,
                                        "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/page/{tid}")
                                    });
                                    if url == "about:blank"
                                        && st.delay_created_target_polls.load(std::sync::atomic::Ordering::SeqCst) > 0
                                    {
                                        *st.created_pending.lock().unwrap() = Some(entry);
                                    } else {
                                        st.targets.lock().unwrap().push(entry);
                                    }
                                    serde_json::json!({"id": id, "result": {"targetId": tid}})
                                }
                                "Target.closeTarget" => {
                                    let tid = msg["params"]["targetId"].as_str().unwrap_or("");
                                    st.targets.lock().unwrap().retain(|t| t["id"].as_str() != Some(tid));
                                    serde_json::json!({"id": id, "result": {"success": true}})
                                }
                                "Page.navigate" if st.fail_page_navigate => {
                                    serde_json::json!({"id": id, "error": {"code": -32000, "message": "nav failed"}})
                                }
                                "Storage.getCookies" | "Network.getCookies" => {
                                    serde_json::json!({"id": id, "result": {"cookies": []}})
                                }
                                _ => serde_json::json!({"id": id, "result": {}}),
                            };
                            if ws_write_text_frame(&mut sock, &reply.to_string()).await.is_err() {
                                break;
                            }
                        }
                    } else {
                        let body = match path.as_str() {
                            "/json/version" => serde_json::json!({
                                "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/browser/1"),
                                "User-Agent": "MockChrome/135"
                            })
                            .to_string(),
                            "/json/list" => {
                                let mut pending_guard = st.created_pending.lock().unwrap();
                                if let Some(entry) = pending_guard.clone() {
                                    let rem = st
                                        .delay_created_target_polls
                                        .load(std::sync::atomic::Ordering::SeqCst);
                                    if rem <= 1 {
                                        st.delay_created_target_polls
                                            .store(0, std::sync::atomic::Ordering::SeqCst);
                                        st.targets.lock().unwrap().push(entry);
                                        *pending_guard = None;
                                    } else {
                                        st.delay_created_target_polls
                                            .store(rem - 1, std::sync::atomic::Ordering::SeqCst);
                                    }
                                }
                                drop(pending_guard);
                                serde_json::to_string(&*st.targets.lock().unwrap()).unwrap()
                            }
                            _ => "{}".to_string(),
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });
        (port, handle)
    }

    fn temp_profile(name: &str, with_marker: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rustsound_cdp_{name}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        if with_marker {
            std::fs::write(dir.join(CLEAR_SC_OAUTH_MARKER_NAME), b"").unwrap();
        }
        dir
    }

    #[tokio::test]
    async fn show_chromium_page_reuses_created_blank_tab_after_delayed_list() {
        let profile = temp_profile("reuse_blank", true);
        let state = MockCdpState {
            targets: Arc::new(std::sync::Mutex::new(Vec::new())),
            events: Arc::new(std::sync::Mutex::new(Vec::new())),
            delay_created_target_polls: Arc::new(std::sync::atomic::AtomicUsize::new(2)),
            created_pending: Arc::new(std::sync::Mutex::new(None)),
            fail_page_navigate: false,
        };
        let (port, srv) = spawn_mock_cdp(state.clone()).await;
        let signin = "https://soundcloud.com/signin";
        show_chromium_page(port, signin, &profile, None, &[], None)
            .await
            .unwrap();
        srv.abort();

        let events = state.events.lock().unwrap().clone();
        let create_targets: Vec<_> = events
            .iter()
            .filter(|(_, m)| m["method"] == "Target.createTarget")
            .collect();
        assert_eq!(create_targets.len(), 1, "must not leave stray about:blank tab: {events:?}");
        assert_eq!(create_targets[0].1["params"]["url"], "about:blank");
        assert_eq!(
            events
                .iter()
                .filter(|(_, m)| m["method"] == "Network.deleteCookies")
                .count(),
            5
        );
        assert!(!profile.join(CLEAR_SC_OAUTH_MARKER_NAME).exists());
        let nav = events
            .iter()
            .find(|(_, m)| m["method"] == "Page.navigate")
            .expect("must reuse created blank tab with Page.navigate");
        assert_eq!(nav.1["params"]["url"], signin);
        assert!(nav.0.starts_with("/devtools/page/created-"));
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[tokio::test]
    async fn show_chromium_page_reuses_existing_about_blank_tab() {
        let profile = temp_profile("existing_blank", true);
        let state = MockCdpState {
            targets: Arc::new(std::sync::Mutex::new(Vec::new())),
            events: Arc::new(std::sync::Mutex::new(Vec::new())),
            delay_created_target_polls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            created_pending: Arc::new(std::sync::Mutex::new(None)),
            fail_page_navigate: false,
        };
        let (port, srv) = spawn_mock_cdp(state.clone()).await;
        state.targets.lock().unwrap().push(serde_json::json!({
            "id": "init-blank",
            "type": "page",
            "url": "about:blank",
            "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/page/init-blank")
        }));
        let signin = "https://soundcloud.com/signin";
        show_chromium_page(port, signin, &profile, None, &[], None)
            .await
            .unwrap();
        srv.abort();

        let events = state.events.lock().unwrap().clone();
        assert!(
            events.iter().all(|(_, m)| m["method"] != "Target.createTarget"),
            "must reuse existing about:blank tab: {events:?}"
        );
        let nav = events
            .iter()
            .find(|(_, m)| m["method"] == "Page.navigate")
            .expect("expected Page.navigate on existing blank tab");
        assert_eq!(nav.0, "/devtools/page/init-blank");
        assert_eq!(nav.1["params"]["url"], signin);
        assert!(!profile.join(CLEAR_SC_OAUTH_MARKER_NAME).exists());
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[tokio::test]
    async fn show_chromium_page_navigates_redirected_tab_after_oauth_clear_and_reloads_on_seed() {
        let profile = temp_profile("redirect_nav", true);
        let state = MockCdpState {
            targets: Arc::new(std::sync::Mutex::new(Vec::new())),
            events: Arc::new(std::sync::Mutex::new(Vec::new())),
            delay_created_target_polls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            created_pending: Arc::new(std::sync::Mutex::new(None)),
            fail_page_navigate: false,
        };
        let (port, srv) = spawn_mock_cdp(state.clone()).await;
        state.targets.lock().unwrap().push(serde_json::json!({
            "id": "sc-tab",
            "type": "page",
            "url": "https://soundcloud.com/discover",
            "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/page/sc-tab")
        }));
        let signin = "https://soundcloud.com/signin";
        show_chromium_page(port, signin, &profile, None, &[], None)
            .await
            .unwrap();
        {
            let events = state.events.lock().unwrap();
            assert!(events.iter().any(|(_, m)| m["method"] == "Page.navigate" && m["params"]["url"] == signin));
            assert!(events.iter().all(|(_, m)| m["method"] != "Page.reload"));
            assert!(!profile.join(CLEAR_SC_OAUTH_MARKER_NAME).exists());
        }

        // Without logout marker, setting account_token refreshes via Page.reload.
        state.events.lock().unwrap().clear();
        show_chromium_page(port, signin, &profile, Some("2-123-456-token"), &[], None)
            .await
            .unwrap();
        srv.abort();
        let events = state.events.lock().unwrap().clone();
        assert!(events.iter().any(|(_, m)| m["method"] == "Storage.setCookies"));
        assert!(events.iter().any(|(_, m)| m["method"] == "Page.reload"));
        assert!(events.iter().all(|(_, m)| m["method"] != "Page.navigate"));
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[tokio::test]
    async fn show_chromium_page_closes_created_blank_tab_when_navigate_fails() {
        let profile = temp_profile("close_on_fail", true);
        let state = MockCdpState {
            targets: Arc::new(std::sync::Mutex::new(Vec::new())),
            events: Arc::new(std::sync::Mutex::new(Vec::new())),
            delay_created_target_polls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            created_pending: Arc::new(std::sync::Mutex::new(None)),
            fail_page_navigate: true,
        };
        let (port, srv) = spawn_mock_cdp(state.clone()).await;
        let signin = "https://soundcloud.com/signin";
        show_chromium_page(port, signin, &profile, None, &[], None)
            .await
            .unwrap();
        srv.abort();

        let events = state.events.lock().unwrap().clone();
        assert!(events.iter().any(|(_, m)| m["method"] == "Target.closeTarget"));
        assert!(
            events
                .iter()
                .any(|(_, m)| m["method"] == "Target.createTarget" && m["params"]["url"] == signin)
        );
        let _ = std::fs::remove_dir_all(&profile);
    }
}
