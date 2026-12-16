use crate::models::UserProfile;
use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use futures_util::StreamExt;
use rc_net::NetClient;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const SOUNDCLOUD_SIGNIN_URL: &str = "https://soundcloud.com/signin";

/// Отдельные этапы браузерного входа для понятного статуса в UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserLoginStage {
    ScanningBrowsers,
    ImportingFromBrowser(String),
    LaunchingBrowser,
    WaitingForSignIn,
    VerifyingSession,
    SavingSession,
    VerificationRetrying {
        reason: String,
        retry_in_secs: u64,
    },
}

/// Найденный в локальном браузере кандидат cookie `oauth_token` для SoundCloud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCookieCandidate {
    pub browser: String,
    pub token: String,
}

/// Результат сканирования локальных профилей браузеров на наличие активной сессии SoundCloud.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserPickupScan {
    pub candidates: Vec<BrowserCookieCandidate>,
    pub app_bound_browsers: Vec<String>,
    pub locked_browsers: Vec<String>,
}

/// Умный парсер токена (поддерживает чистый токен, `OAuth ...`, URL-encoded `%2D` и cookie-строку).
pub fn parse_oauth_token_input(raw: &str) -> Option<String> {
    fn clean(raw: &str) -> Option<String> {
        let raw = raw.trim().trim_matches(['"', '\'']).trim();
        let decoded = if raw.contains('%') {
            // Percent decoding must not turn a literal '+' into a space.
            let escaped = raw.replace('+', "%2B");
            url::form_urlencoded::parse(format!("v={escaped}").as_bytes())
                .next()?
                .1
                .into_owned()
        } else {
            raw.to_owned()
        };
        let token = decoded.trim();
        if (12..=4096).contains(&token.len())
            && token.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=')
            })
        {
            Some(token.to_owned())
        } else {
            None
        }
    }
    let raw = raw.trim().trim_matches(['"', '\'']).trim();
    if raw.contains("oauth_token=") || raw.contains(';') {
        return raw
            .split(';')
            .find_map(|part| part.trim().strip_prefix("oauth_token=").and_then(clean));
    }
    let raw = raw.strip_prefix("Authorization:").unwrap_or(raw).trim();
    let raw = raw
        .strip_prefix("OAuth ")
        .or_else(|| raw.strip_prefix("oauth "))
        .or_else(|| raw.strip_prefix("Bearer "))
        .unwrap_or(raw);
    clean(raw)
}

/// Автоматически извлекает актуальный публичный `client_id` из JS-бандлов `soundcloud.com`.
pub async fn fetch_fresh_client_id(net: &NetClient) -> Result<String> {
    // NetClient already retries GET requests. Do not start a second outer retry loop.
    let html_resp = tokio::time::timeout(
        Duration::from_secs(40),
        net.get_bytes("https://soundcloud.com/", &[]),
    )
    .await
    .context("Таймаут загрузки soundcloud.com (40 с), этап получения client_id")?
    .context("Не удалось загрузить soundcloud.com для получения client_id")?;
    if !html_resp.status.is_success() {
        anyhow::bail!(
            "SoundCloud вернул HTTP {} при получении client_id",
            html_resp.status
        );
    }
    let html = html_resp.text()?;

    let mut script_urls = Vec::new();
    let mut rest = html.as_str();
    let marker = "https://a-v2.sndcdn.com/assets/";
    while let Some(idx) = rest.find(marker) {
        let after = &rest[idx..];
        if let Some(end) = after.find(['"', '\'']) {
            let candidate = &after[..end];
            if candidate.ends_with(".js") && !script_urls.contains(&candidate.to_string()) {
                script_urls.push(candidate.to_string());
            }
            rest = &after[end..];
        } else {
            break;
        }
    }

    let candidates: Vec<String> = script_urls.into_iter().rev().take(10).collect();
    let mut fetches = futures_util::stream::iter(candidates)
        .map(|url| async move {
            let resp = tokio::time::timeout(Duration::from_secs(15), net.get_bytes(&url, &[]))
                .await
                .ok()?
                .ok()?;
            if !resp.status.is_success() {
                return None;
            }
            let js = resp.text().ok()?;
            extract_client_id_from_js(&js)
        })
        .buffer_unordered(4);

    while let Some(found) = fetches.next().await {
        if let Some(cid) = found {
            return Ok(cid);
        }
    }

    Err(anyhow!(
        "Не удалось автоматически получить client_id со страницы SoundCloud"
    ))
}

pub fn extract_client_id_from_js(js: &str) -> Option<String> {
    for needle in [
        "client_id:\"",
        "client_id:'",
        "client_id=\"",
        "\"client_id\":\"",
        "client_id=",
    ] {
        let mut search = js;
        while let Some(pos) = search.find(needle) {
            let start = pos + needle.len();
            let tail = &search[start..];
            let candidate: String = tail
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if candidate.len() >= 24 && candidate.len() <= 40 {
                return Some(candidate);
            }
            search = &search[start..];
        }
    }
    None
}

/// Открывает только официальный HTTPS URL входа SoundCloud через Windows ShellExecuteW.
pub fn open_in_default_browser(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https"
        || parsed.port_or_known_default() != Some(443)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(
            parsed.host_str(),
            Some("soundcloud.com" | "secure.soundcloud.com")
        )
    {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut c_void,
                lpoperation: *const u16,
                lpfile: *const u16,
                lpparameters: *const u16,
                lpdirectory: *const u16,
                nshowcmd: i32,
            ) -> isize;
        }

        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                5, // SW_SHOW
            )
        };
        rc > 32
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
        false
    }
}

/// Проверяет `oauth_token` запросом `GET /me` (с авто-обновлением устаревшего `client_id`),
/// шифрует через Windows DPAPI и сохраняет профиль.
pub(crate) async fn verify_token(
    net: &NetClient,
    raw_input: &str,
    client_id: &str,
    refresh_client_id: impl Future<Output = Result<String>>,
) -> Result<(String, UserProfile)> {
    let token = parse_oauth_token_input(raw_input)
        .ok_or_else(|| anyhow!("Введённая строка не похожа на токен SoundCloud"))?;

    let base = crate::api::OFFICIAL_API_BASE;
    let auth_header = format!("OAuth {token}");
    let headers = [
        ("Authorization", auth_header.as_str()),
        ("Accept", "application/json, text/javascript, */*; q=0.01"),
        ("Origin", "https://soundcloud.com"),
        ("Referer", "https://soundcloud.com/"),
    ];

    let url = format!("{base}/me?client_id={client_id}");
    let mut resp = net
        .get_bytes(&url, &headers)
        .await
        .context("Ошибка сети при проверке токена SoundCloud")?;

    if (resp.status.as_u16() == 401 || resp.status.as_u16() == 403)
        && let Ok(fresh_cid) = refresh_client_id.await
    {
        let retry_url = format!("{base}/me?client_id={fresh_cid}");
        if let Ok(r2) = net.get_bytes(&retry_url, &headers).await {
            resp = r2;
        }
    }

    match resp.status.as_u16() {
        401 => anyhow::bail!(
            "SoundCloud отклонил сессию. Войди на официальном сайте и подключи действующую сессию."
        ),
        403 => anyhow::bail!(
            "SoundCloud отклонил запрос (HTTP 403). Проверь подключение и официальный сайт; если есть проверка безопасности, пройди её там."
        ),
        429 => anyhow::bail!("SoundCloud ограничил число запросов. Подожди и повтори вход."),
        code if !resp.status.is_success() => {
            anyhow::bail!("SoundCloud не подтвердил сессию (HTTP {code}).")
        }
        _ => {}
    }

    let profile: UserProfile = resp
        .json()
        .context("Некорректный ответ профиля SoundCloud")?;
    if profile.id == 0 {
        return Err(anyhow!("SoundCloud вернул пустой профиль"));
    }

    Ok((token, profile))
}

fn is_strict_soundcloud_cookie_domain(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d == "soundcloud.com" || d == "secure.soundcloud.com"
}

fn extract_oauth_cookie_from_cdp_json(raw: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let cookies = val.get("result")?.get("cookies")?.as_array()?;
    for c in cookies {
        let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let domain = c.get("domain").and_then(|v| v.as_str()).unwrap_or("");
        let value = c.get("value").and_then(|v| v.as_str()).unwrap_or("");
        if name == "oauth_token"
            && is_strict_soundcloud_cookie_domain(domain)
            && let Some(token) = parse_oauth_token_input(value)
        {
            return Some(token);
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn read_registry_string(root: isize, subkey: &str, value_name: &str) -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lpsubkey: *const u16,
            lpvalue: *const u16,
            dwflags: u32,
            pdwtype: *mut u32,
            pvdata: *mut std::ffi::c_void,
            pcbdata: *mut u32,
        ) -> i32;
    }
    const RRF_RT_REG_SZ: u32 = 0x0000_0002 | 0x0000_0004;

    let sk: Vec<u16> = subkey.encode_utf16().chain([0]).collect();
    let vn: Vec<u16> = value_name.encode_utf16().chain([0]).collect();
    let mut bytes_len: u32 = 0;
    let rc = unsafe {
        RegGetValueW(
            root,
            sk.as_ptr(),
            vn.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut bytes_len,
        )
    };
    if rc != 0 || !(2..=8192).contains(&bytes_len) {
        return None;
    }
    let mut buf = vec![0u16; (bytes_len as usize).div_ceil(2)];
    let rc = unsafe {
        RegGetValueW(
            root,
            sk.as_ptr(),
            vn.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes_len,
        )
    };
    if rc != 0 {
        return None;
    }
    let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = OsString::from_wide(&buf[..nul])
        .to_string_lossy()
        .into_owned();
    (!s.trim().is_empty()).then_some(s)
}

#[cfg(target_os = "windows")]
struct BrowserLoginGuard {
    child: std::process::Child,
    job: windows_sys::Win32::Foundation::HANDLE,
    profile_dir: PathBuf,
    _bridge: rc_net::LocalBridgeHandle,
}

#[cfg(target_os = "windows")]
unsafe impl Send for BrowserLoginGuard {}

#[cfg(target_os = "windows")]
impl BrowserLoginGuard {
    fn assign_job(child: &std::process::Child) -> windows_sys::Win32::Foundation::HANDLE {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return std::ptr::null_mut();
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
                || AssignProcessToJobObject(job, child.as_raw_handle()) == 0
            {
                let _ = CloseHandle(job);
                return std::ptr::null_mut();
            }
            job
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for BrowserLoginGuard {
    fn drop(&mut self) {
        if !self.job.is_null() {
            unsafe {
                let _ = windows_sys::Win32::Foundation::CloseHandle(self.job);
            }
            self.job = std::ptr::null_mut();
        }
        let _ = self.child.kill();
        let dir = self.profile_dir.clone();
        // Browser subprocesses may take a fraction of a second to release lock files.
        std::thread::spawn(move || {
            for _ in 0..8 {
                if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
    }
}

async fn cdp_http_get(port: u16, path: &str) -> Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut sock = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await??;
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    sock.write_all(req.as_bytes()).await?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(2), sock.read(&mut buf)).await??;
        if n == 0 || raw.len() > 256 * 1024 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let text = String::from_utf8_lossy(&raw);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or_default();
    Ok(body.to_string())
}

async fn connect_browser_socket(ws_url: &str) -> Result<tokio::net::TcpStream> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let parsed = url::Url::parse(ws_url)?;
    anyhow::ensure!(
        parsed.scheme() == "ws" && parsed.host_str() == Some("127.0.0.1"),
        "Refusing non-loopback browser WebSocket"
    );
    let port = parsed
        .port()
        .ok_or_else(|| anyhow!("Missing browser port"))?;
    let path = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_string(),
    };

    let mut sock = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(("127.0.0.1", port)),
    )
    .await??;

    let ws_key = base64::engine::general_purpose::STANDARD.encode(b"rustsound-cdp-01");
    let handshake = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {ws_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    sock.write_all(handshake.as_bytes()).await?;

    let mut hdr = Vec::with_capacity(512);
    let mut b = [0u8; 1];
    while hdr.len() < 4096 {
        let n = tokio::time::timeout(Duration::from_secs(2), sock.read(&mut b)).await??;
        if n == 0 {
            anyhow::bail!("Browser closed the WebSocket handshake");
        }
        hdr.push(b[0]);
        if hdr.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let hdr_str = String::from_utf8_lossy(&hdr);
    if !hdr_str.lines().next().unwrap_or("").contains(" 101 ") {
        anyhow::bail!("Browser refused the WebSocket handshake");
    }

    Ok(sock)
}

async fn browser_socket_request(
    sock: &mut tokio::net::TcpStream,
    id: u64,
    payload: &[u8],
) -> Result<Option<String>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut mask = [0; 4];
    use ring::rand::{SecureRandom, SystemRandom};
    SystemRandom::new()
        .fill(&mut mask)
        .map_err(|_| anyhow!("WebSocket RNG failed"))?;
    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.push(0x81); // FIN + text
    if payload.len() < 126 {
        frame.push(0x80 | (payload.len() as u8));
    } else {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, &byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask[i % 4]);
    }
    sock.write_all(&frame).await?;

    // A cold Firefox startup can take several seconds to answer session.new.
    // Once connected, routine cookie polling can use a short timeout.
    let response_timeout = Duration::from_secs(if id == 1 { 15 } else { 2 });
    for _ in 0..8 {
        let mut h2 = [0u8; 2];
        tokio::time::timeout(response_timeout, sock.read_exact(&mut h2)).await??;
        let opcode = h2[0] & 0x0F;
        let masked = (h2[1] & 0x80) != 0;
        let mut len = (h2[1] & 0x7F) as usize;
        if len == 126 {
            let mut ext = [0u8; 2];
            sock.read_exact(&mut ext).await?;
            len = u16::from_be_bytes(ext) as usize;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            sock.read_exact(&mut ext).await?;
            len = u64::from_be_bytes(ext) as usize;
        }
        if len > 2 * 1024 * 1024 {
            return Ok(None);
        }
        let mut mask_key = [0u8; 4];
        if masked {
            sock.read_exact(&mut mask_key).await?;
        }
        let mut data = vec![0u8; len];
        tokio::time::timeout(Duration::from_secs(2), sock.read_exact(&mut data)).await??;
        if masked {
            for (i, byte) in data.iter_mut().enumerate() {
                *byte ^= mask_key[i % 4];
            }
        }
        if opcode == 0x08 {
            return Ok(None); // Close frame
        }
        if opcode == 0x01 {
            let text = String::from_utf8_lossy(&data);
            if serde_json::from_str::<serde_json::Value>(&text)
                .is_ok_and(|msg| msg["id"].as_u64() == Some(id))
            {
                return Ok(Some(text.into_owned()));
            }
        }
    }
    Ok(None)
}

async fn cdp_query_soundcloud_cookies(ws_url: &str, method: &str) -> Result<Option<String>> {
    let mut sock = connect_browser_socket(ws_url).await?;
    let payload = if method == "Storage.getCookies" {
        r#"{"id":1,"method":"Storage.getCookies","params":{}}"#.as_bytes()
    } else {
        r#"{"id":1,"method":"Network.getCookies","params":{"urls":["https://soundcloud.com","https://secure.soundcloud.com"]}}"#.as_bytes()
    };
    let reply = browser_socket_request(&mut sock, 1, payload).await?;
    Ok(reply
        .as_deref()
        .and_then(extract_oauth_cookie_from_cdp_json))
}

fn browser_executable_from_command(command: &str) -> Option<PathBuf> {
    let command = command.trim_start();
    let executable = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split_once('"')?.0
    } else {
        let end = command.to_ascii_lowercase().find(".exe")? + 4;
        &command[..end]
    };
    (!executable.is_empty()).then(|| PathBuf::from(executable))
}

#[cfg(target_os = "windows")]
fn detect_supported_login_browser() -> Option<(PathBuf, bool)> {
    const HKCU: isize = -2147483647_i32 as isize;
    const HKCR: isize = -2147483648_i32 as isize;
    if let Some(prog_id) = read_registry_string(
        HKCU,
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
        "ProgId",
    ) && let Some(command) =
        read_registry_string(HKCR, &format!(r"{}\shell\open\command", prog_id), "")
        && let Some(path) = browser_executable_from_command(&command)
        && path.is_absolute()
        && path.is_file()
        && let Some(file_name) = path.file_name()
    {
        let exe = file_name.to_string_lossy().to_ascii_lowercase();
        let id = prog_id.to_ascii_lowercase();
        let firefox = ["firefox", "librewolf", "waterfox", "floorp", "zen"]
            .iter()
            .any(|name| exe.contains(name) || id.contains(name));
        let chromium = [
            "chrome", "chromium", "msedge", "brave", "opera", "vivaldi", "yandex", "browser",
        ]
        .iter()
        .any(|name| exe.contains(name) || id.contains(name));
        if firefox || chromium {
            return Some((path, firefox));
        }
    }

    // Fallback to well-known installed browsers on Windows (Edge is built into Win10/11).
    let mut candidates: Vec<(PathBuf, bool)> = Vec::new();
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let pf86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    for root in [pf.as_ref(), pf86.as_ref(), local.as_ref()]
        .into_iter()
        .flatten()
    {
        candidates.push((root.join(r"Google\Chrome\Application\chrome.exe"), false));
        candidates.push((root.join(r"Microsoft\Edge\Application\msedge.exe"), false));
        candidates.push((root.join(r"Mozilla Firefox\firefox.exe"), true));
        candidates.push((
            root.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"),
            false,
        ));
        candidates.push((
            root.join(r"Yandex\YandexBrowser\Application\browser.exe"),
            false,
        ));
        candidates.push((root.join(r"Vivaldi\Application\vivaldi.exe"), false));
        candidates.push((root.join(r"Programs\Opera\opera.exe"), false));
        candidates.push((root.join(r"Programs\Opera GX\opera.exe"), false));
    }

    candidates
        .into_iter()
        .find(|(path, _)| path.is_absolute() && path.is_file())
}

#[cfg(target_os = "windows")]
fn supported_login_browser() -> Option<(PathBuf, bool)> {
    static CACHED: std::sync::OnceLock<Option<(PathBuf, bool)>> = std::sync::OnceLock::new();
    CACHED.get_or_init(detect_supported_login_browser).clone()
}

#[cfg(target_os = "windows")]
async fn firefox_session_token(
    socket: &mut Option<tokio::net::TcpStream>,
    port: u16,
) -> Result<Option<String>> {
    if socket.is_none() {
        let mut connection =
            connect_browser_socket(&format!("ws://127.0.0.1:{port}/session")).await?;
        let command = br#"{"id":1,"method":"session.new","params":{"capabilities":{}}}"#;
        let reply = browser_socket_request(&mut connection, 1, command)
            .await?
            .ok_or_else(|| anyhow!("Firefox did not establish a session"))?;
        let response: serde_json::Value = serde_json::from_str(&reply)?;
        anyhow::ensure!(
            response["result"]["sessionId"].is_string(),
            "Firefox did not establish a session"
        );
        *socket = Some(connection);
    }
    let connection = socket.as_mut().expect("connected above");
    for domain in [
        "soundcloud.com",
        ".soundcloud.com",
        "secure.soundcloud.com",
        ".secure.soundcloud.com",
    ] {
        let command = serde_json::json!({
            "id": 2, "method": "storage.getCookies",
            "params": {"filter": {"name": "oauth_token", "domain": domain}}
        })
        .to_string();
        let reply = browser_socket_request(connection, 2, command.as_bytes())
            .await?
            .ok_or_else(|| anyhow!("Firefox closed the session"))?;
        let response: serde_json::Value = serde_json::from_str(&reply)?;
        if let Some(cookies) = response["result"]["cookies"].as_array() {
            for cookie in cookies {
                if cookie["name"].as_str() == Some("oauth_token")
                    && cookie["domain"]
                        .as_str()
                        .is_some_and(is_strict_soundcloud_cookie_domain)
                    && cookie["value"]["type"].as_str() == Some("string")
                    && let Some(token) = cookie["value"]["value"]
                        .as_str()
                        .and_then(parse_oauth_token_input)
                {
                    return Ok(Some(token));
                }
            }
        }
    }
    Ok(None)
}

#[cfg(target_os = "windows")]
async fn chromium_session_token(port: u16) -> Result<Option<String>> {
    // 1. Prefer browser-level Storage.getCookies so OAuth popups (Google/Facebook/Apple) are included.
    if let Ok(ver) = cdp_http_get(port, "/json/version").await
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&ver)
        && let Some(ws) = val["webSocketDebuggerUrl"].as_str()
        && let Ok(Some(token)) = cdp_query_soundcloud_cookies(ws, "Storage.getCookies").await
    {
        return Ok(Some(token));
    }
    let list = cdp_http_get(port, "/json/list").await?;
    for target in serde_json::from_str::<Vec<serde_json::Value>>(&list)? {
        if target["type"].as_str() == Some("page")
            && let Some(url) = target["webSocketDebuggerUrl"].as_str()
            && let Ok(Some(token)) = cdp_query_soundcloud_cookies(url, "Network.getCookies").await
        {
            return Ok(Some(token));
        }
    }
    Ok(None)
}

/// Запускает изолированное окно браузера с встроенным локальным обходом блокировок SoundCloud
/// (PAC-мост на 127.0.0.1 без VPN и без изменения системных настроек) и автоматически
/// подхватывает cookie `oauth_token` после входа через Google / Facebook / Apple / Email.
pub(crate) async fn browser_auto_login_with_bridge<T, F, Fut, S>(
    net: Arc<NetClient>,
    mut on_stage: S,
    mut confirm: F,
) -> Result<T>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
    S: FnMut(BrowserLoginStage),
{
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (net, &mut on_stage, confirm);
        anyhow::bail!("Автоматический вход через браузер поддерживается только на Windows");
    }

    #[cfg(target_os = "windows")]
    {
        on_stage(BrowserLoginStage::LaunchingBrowser);
        let (browser_exe, firefox) = supported_login_browser().ok_or_else(|| {
            anyhow!("Не найден поддерживаемый браузер. Используй Firefox, Chrome, Edge или вход по ключу.")
        })?;

        // 1. Start local DPI-bypass bridge so SoundCloud opens inside the browser WITHOUT VPN!
        let bridge = rc_net::start_local_bridge(net.clone(), 0)
            .await
            .context("Не удалось запустить встроенный локальный обход для браузера")?;
        let pac_url = bridge.pac_url();

        // Warm up bypass strategies for SoundCloud login hosts (bounded to 4s so browser opens fast)
        let net_warm = net.clone();
        let _ = tokio::time::timeout(Duration::from_secs(4), async move {
            tokio::join!(
                net_warm.ensure_strategy_for_host("soundcloud.com", 443),
                net_warm.ensure_strategy_for_host("secure.soundcloud.com", 443),
            );
        })
        .await;

        // 2. Reserve free loopback CDP port and unique isolated temporary profile directory
        let cdp_port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0")
                .context("Не удалось выделить локальный порт входа")?;
            l.local_addr()?.port()
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let profile_dir =
            std::env::temp_dir().join(format!("rustsound-signin-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&profile_dir)
            .context("Не удалось создать временный профиль входа")?;

        let mut command = std::process::Command::new(&browser_exe);
        if firefox {
            let pac_url = serde_json::to_string(&pac_url)?;
            std::fs::write(
                profile_dir.join("user.js"),
                format!(
                    "user_pref(\"network.proxy.type\", 2);\nuser_pref(\"network.proxy.autoconfig_url\", {pac_url});\nuser_pref(\"browser.shell.checkDefaultBrowser\", false);\n"
                ),
            )?;
            command
                .arg("-no-remote")
                .arg("-profile")
                .arg(&profile_dir)
                .arg("--remote-debugging-port")
                .arg(cdp_port.to_string())
                .arg("-new-window");
        } else {
            command
                .arg(format!("--user-data-dir={}", profile_dir.display()))
                .arg(format!("--proxy-pac-url={pac_url}"))
                .arg(format!("--remote-debugging-port={cdp_port}"))
                .arg("--remote-debugging-address=127.0.0.1")
                .arg("--remote-allow-origins=*")
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .arg("--disable-features=Translate");
        }
        let child = command
            .arg(SOUNDCLOUD_SIGNIN_URL)
            .spawn()
            .with_context(|| format!("Не удалось запустить браузер {}", browser_exe.display()))?;

        let job = BrowserLoginGuard::assign_job(&child);
        let mut guard = BrowserLoginGuard {
            child,
            job,
            profile_dir,
            _bridge: bridge,
        };
        on_stage(BrowserLoginStage::WaitingForSignIn);

        // 3. Poll isolated browser tab until user completes login (Google / Facebook / Apple / Email / CAPTCHA / 2FA)
        let started_at = tokio::time::Instant::now();
        let deadline = started_at + Duration::from_secs(300);
        let mut firefox_socket = None;
        let mut last_attempt = None;
        let mut last_error = None;
        let mut browser_error = None;
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(_)) = guard.child.try_wait() {
                return Err(last_error
                    .unwrap_or_else(|| anyhow!("Окно браузера закрыто до подтверждения входа")));
            }
            let token = if firefox {
                match firefox_session_token(&mut firefox_socket, cdp_port).await {
                    Ok(token) => {
                        browser_error = None;
                        token
                    }
                    Err(error) => {
                        firefox_socket = None;
                        if started_at.elapsed() >= Duration::from_secs(10) {
                            browser_error = Some(anyhow!("Не удалось получить сессию из Firefox: {error:#}"));
                        }
                        None
                    }
                }
            } else {
                match chromium_session_token(cdp_port).await {
                    Ok(token) => {
                        browser_error = None;
                        token
                    }
                    Err(error) => {
                        if started_at.elapsed() >= Duration::from_secs(10) {
                            browser_error = Some(anyhow!("Не удалось получить сессию из браузера: {error:#}"));
                        }
                        None
                    }
                }
            };
            if let Some(token) = token {
                let now = tokio::time::Instant::now();
                if last_attempt
                    .as_ref()
                    .is_some_and(|(previous, retry_at)| previous == &token && now < *retry_at)
                {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    continue;
                }
                on_stage(BrowserLoginStage::VerifyingSession);
                let result = tokio::time::timeout_at(
                    deadline.min(now + Duration::from_secs(60)),
                    confirm(token.clone()),
                )
                .await;
                last_attempt = Some((token, tokio::time::Instant::now() + Duration::from_secs(15)));
                match result {
                    Ok(Ok(profile)) => return Ok(profile),
                    Ok(Err(error)) => {
                        let safe_reason = format!("{error:#}");
                        last_error = Some(error);
                        on_stage(BrowserLoginStage::VerificationRetrying {
                            reason: safe_reason,
                            retry_in_secs: 15,
                        });
                    }
                    Err(_) => {
                        let msg = "SoundCloud не подтвердил сессию вовремя".to_string();
                        last_error = Some(anyhow!("{msg}"));
                        on_stage(BrowserLoginStage::VerificationRetrying {
                            reason: msg,
                            retry_in_secs: 15,
                        });
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(450)).await;
        }

        Err(last_error.or(browser_error)
            .unwrap_or_else(|| anyhow!("Время ожидания входа в браузере истекло (5 минут)")))
    }
}

/// Вспомогательная проверка наличия браузера для авто-входа с обходом.
pub fn has_supported_login_browser() -> bool {
    #[cfg(target_os = "windows")]
    {
        supported_login_browser().is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

struct TempSqliteBundle {
    dir: PathBuf,
    db_path: PathBuf,
}

impl Drop for TempSqliteBundle {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn copy_file_shared(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let mut reader = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x0000_0007) // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
            .open(src)?
    };
    #[cfg(not(target_os = "windows"))]
    let mut reader = std::fs::File::open(src)?;

    let mut writer = std::fs::File::create(dst)?;
    std::io::copy(&mut reader, &mut writer)?;
    Ok(())
}

fn copy_sqlite_bundle_to_temp(src_db: &Path) -> std::io::Result<TempSqliteBundle> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "rustsound-ck-{}-{stamp}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    let file_name = src_db
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cookies.sqlite");
    let db_path = dir.join(file_name);
    if let Err(err) = copy_file_shared(src_db, &db_path) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(err);
    }
    for suffix in ["-wal", "-shm"] {
        let mut side = src_db.as_os_str().to_os_string();
        side.push(suffix);
        let side_src = PathBuf::from(side);
        if side_src.is_file() {
            let side_dst = dir.join(format!("{file_name}{suffix}"));
            let _ = copy_file_shared(&side_src, &side_dst);
        }
    }
    Ok(TempSqliteBundle { dir, db_path })
}

fn open_sqlite_readonly(path: &Path) -> Result<rusqlite::Connection> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
        | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = rusqlite::Connection::open_with_flags(path, flags)?;
    let _ = conn.busy_timeout(Duration::from_millis(500));
    Ok(conn)
}

fn read_gecko_soundcloud_tokens_from_db(db_path: &Path) -> Vec<String> {
    let Ok(bundle) = copy_sqlite_bundle_to_temp(db_path) else {
        return Vec::new();
    };
    let Ok(conn) = open_sqlite_readonly(&bundle.db_path) else {
        return Vec::new();
    };
    let sql_primary = "SELECT host, value FROM moz_cookies \
        WHERE name = 'oauth_token' \
          AND host IN ('soundcloud.com', '.soundcloud.com', 'secure.soundcloud.com', '.secure.soundcloud.com') \
        ORDER BY lastAccessed DESC, expiry DESC";
    let sql_fallback = "SELECT host, value FROM moz_cookies \
        WHERE name = 'oauth_token' \
          AND host IN ('soundcloud.com', '.soundcloud.com', 'secure.soundcloud.com', '.secure.soundcloud.com')";
    let mut stmt = match conn.prepare(sql_primary).or_else(|_| conn.prepare(sql_fallback)) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let rows = match stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for (host, value) in rows.flatten() {
        if is_strict_soundcloud_cookie_domain(&host)
            && let Some(token) = parse_oauth_token_input(&value)
            && !out.contains(&token)
        {
            out.push(token);
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn dpapi_unprotect_no_entropy(cipher: &[u8]) -> Option<Vec<u8>> {
    use std::ptr;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    if cipher.is_empty() {
        return None;
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            ptr::null_mut(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return None;
    }
    let plain = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let vec = slice.to_vec();
        LocalFree(out_blob.pbData as _);
        vec
    };
    Some(plain)
}

#[cfg(not(target_os = "windows"))]
fn dpapi_unprotect_no_entropy(_cipher: &[u8]) -> Option<Vec<u8>> {
    None
}

fn decrypt_chromium_v10_cookie(
    encrypted: &[u8],
    master_key: &[u8],
    host_key: &str,
    meta_version: i64,
) -> Option<String> {
    if encrypted.len() <= 3 + 12 + 16 || master_key.len() != 32 {
        return None;
    }
    if !(&encrypted[..3] == b"v10" || &encrypted[..3] == b"v11") {
        return None;
    }
    let nonce_bytes: [u8; 12] = encrypted[3..15].try_into().ok()?;
    let unbound = ring::aead::UnboundKey::new(&ring::aead::AES_256_GCM, master_key).ok()?;
    let key = ring::aead::LessSafeKey::new(unbound);
    let mut buf = encrypted[15..].to_vec();
    let plain = key
        .open_in_place(
            ring::aead::Nonce::assume_unique_for_key(nonce_bytes),
            ring::aead::Aad::empty(),
            &mut buf,
        )
        .ok()?;

    // Chromium >= 130 (cookie DB meta version >= 24) prepends SHA256(host_key) (32 bytes).
    let expected_hash = ring::digest::digest(&ring::digest::SHA256, host_key.as_bytes());
    let payload = if plain.len() >= 32 && &plain[..32] == expected_hash.as_ref() {
        &plain[32..]
    } else if meta_version >= 24 && plain.len() > 32 {
        if let Ok(s) = std::str::from_utf8(&plain[32..])
            && parse_oauth_token_input(s).is_some()
        {
            &plain[32..]
        } else {
            plain
        }
    } else {
        plain
    };
    let text = std::str::from_utf8(payload).ok()?;
    parse_oauth_token_input(text)
}

#[cfg(target_os = "windows")]
fn load_chromium_master_key(local_state_path: &Path) -> Option<Vec<u8>> {
    let raw = std::fs::read_to_string(local_state_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let b64 = val.get("os_crypt")?.get("encrypted_key")?.as_str()?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let dpapi_blob = decoded.strip_prefix(b"DPAPI")?;
    let key = dpapi_unprotect_no_entropy(dpapi_blob)?;
    (key.len() == 32).then_some(key)
}

enum ChromiumDbRead {
    Ok {
        tokens: Vec<String>,
        saw_v20: bool,
    },
    Locked,
    Unavailable,
}

fn read_chromium_soundcloud_tokens_from_db(
    db_path: &Path,
    master_key: Option<&[u8]>,
) -> ChromiumDbRead {
    let bundle = match copy_sqlite_bundle_to_temp(db_path) {
        Ok(b) => b,
        Err(err) => {
            if err.raw_os_error() == Some(32) || err.kind() == std::io::ErrorKind::PermissionDenied {
                return ChromiumDbRead::Locked;
            }
            return ChromiumDbRead::Unavailable;
        }
    };
    let Ok(conn) = open_sqlite_readonly(&bundle.db_path) else {
        return ChromiumDbRead::Unavailable;
    };
    let meta_version: i64 = conn
        .query_row("SELECT value FROM meta WHERE key = 'version'", [], |r| {
            r.get::<_, String>(0)
        })
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);

    let sql_primary = "SELECT host_key, value, encrypted_value FROM cookies \
        WHERE name = 'oauth_token' \
          AND host_key IN ('soundcloud.com', '.soundcloud.com', 'secure.soundcloud.com', '.secure.soundcloud.com') \
        ORDER BY last_access_utc DESC, creation_utc DESC";
    let sql_fallback = "SELECT host_key, value, encrypted_value FROM cookies \
        WHERE name = 'oauth_token' \
          AND host_key IN ('soundcloud.com', '.soundcloud.com', 'secure.soundcloud.com', '.secure.soundcloud.com')";
    let mut stmt = match conn.prepare(sql_primary).or_else(|_| conn.prepare(sql_fallback)) {
        Ok(s) => s,
        Err(_) => return ChromiumDbRead::Unavailable,
    };
    let rows = match stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1).unwrap_or_default(),
            row.get::<_, Vec<u8>>(2).unwrap_or_default(),
        ))
    }) {
        Ok(r) => r,
        Err(_) => return ChromiumDbRead::Unavailable,
    };

    let mut tokens = Vec::new();
    let mut saw_v20 = false;
    for (host_key, plain_value, enc_value) in rows.flatten() {
        if !is_strict_soundcloud_cookie_domain(&host_key) {
            continue;
        }
        let maybe_token = if !plain_value.is_empty() {
            parse_oauth_token_input(&plain_value)
        } else if enc_value.starts_with(b"v20") {
            saw_v20 = true;
            None
        } else if enc_value.starts_with(b"v10") || enc_value.starts_with(b"v11") {
            master_key
                .and_then(|k| decrypt_chromium_v10_cookie(&enc_value, k, &host_key, meta_version))
        } else if !enc_value.is_empty() {
            dpapi_unprotect_no_entropy(&enc_value)
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|s| parse_oauth_token_input(&s))
        } else {
            None
        };
        if let Some(token) = maybe_token
            && !tokens.contains(&token)
        {
            tokens.push(token);
        }
    }
    ChromiumDbRead::Ok { tokens, saw_v20 }
}

/// Сканирует установленные браузеры на Windows (Firefox/Zen/LibreWolf/Waterfox/Floorp и
/// Chrome/Edge/Yandex/Opera/Brave/Vivaldi) строго на предмет cookie `oauth_token`
/// для `soundcloud.com` / `secure.soundcloud.com`.
pub fn scan_browser_soundcloud_cookies() -> BrowserPickupScan {
    #[cfg(not(target_os = "windows"))]
    {
        BrowserPickupScan::default()
    }

    #[cfg(target_os = "windows")]
    {
        let mut scan = BrowserPickupScan::default();
        let mut seen_tokens = std::collections::HashSet::<String>::new();

        let file_mtime = |p: &Path| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        };

        let push_unique = |list: &mut Vec<String>, name: &str| {
            if !list.iter().any(|x| x == name) {
                list.push(name.to_string());
            }
        };

        // 1. Gecko / Firefox family (cookies.sqlite, unencrypted)
        if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
            let gecko_roots = [
                ("Firefox", r"Mozilla\Firefox\Profiles"),
                ("Zen", r"zen\Profiles"),
                ("LibreWolf", r"librewolf\Profiles"),
                ("Waterfox", r"Waterfox\Profiles"),
                ("Floorp", r"Floorp\Profiles"),
            ];
            let mut gecko_dbs: Vec<(std::time::SystemTime, &str, PathBuf)> = Vec::new();
            for (browser, rel) in gecko_roots {
                let profiles_dir = roaming.join(rel);
                if let Ok(entries) = std::fs::read_dir(&profiles_dir) {
                    for entry in entries.flatten() {
                        let db = entry.path().join("cookies.sqlite");
                        if db.is_file() {
                            gecko_dbs.push((file_mtime(&db), browser, db));
                        }
                    }
                }
            }
            gecko_dbs.sort_by_key(|a| std::cmp::Reverse(a.0));
            for (_, browser, db) in gecko_dbs {
                for token in read_gecko_soundcloud_tokens_from_db(&db) {
                    if seen_tokens.insert(token.clone()) {
                        scan.candidates.push(BrowserCookieCandidate {
                            browser: browser.to_string(),
                            token,
                        });
                    }
                }
            }
        }

        // 2. Chromium family (Local State + Network\Cookies or legacy Cookies)
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
        let mut chromium_roots: Vec<(&str, PathBuf, bool)> = Vec::new();
        if let Some(ref base) = local {
            chromium_roots.push(("Chrome", base.join(r"Google\Chrome\User Data"), false));
            chromium_roots.push(("Edge", base.join(r"Microsoft\Edge\User Data"), false));
            chromium_roots.push(("Yandex", base.join(r"Yandex\YandexBrowser\User Data"), false));
            chromium_roots.push((
                "Brave",
                base.join(r"BraveSoftware\Brave-Browser\User Data"),
                false,
            ));
            chromium_roots.push(("Vivaldi", base.join(r"Vivaldi\User Data"), false));
            chromium_roots.push(("Chromium", base.join(r"Chromium\User Data"), false));
        }
        if let Some(ref base) = roaming {
            chromium_roots.push(("Opera", base.join(r"Opera Software\Opera Stable"), true));
            chromium_roots.push((
                "Opera GX",
                base.join(r"Opera Software\Opera GX Stable"),
                true,
            ));
        }

        // Collect all Chromium DB files sorted by recency across browsers.
        let mut chromium_jobs: Vec<(std::time::SystemTime, &str, PathBuf, PathBuf)> = Vec::new();
        for (browser, root, single_profile) in &chromium_roots {
            if !root.is_dir() {
                continue;
            }
            let local_state = root.join("Local State");
            let mut profile_dirs: Vec<PathBuf> = Vec::new();
            if *single_profile {
                profile_dirs.push(root.clone());
            } else {
                let default_dir = root.join("Default");
                if default_dir.is_dir() {
                    profile_dirs.push(default_dir);
                }
                if let Ok(entries) = std::fs::read_dir(root) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.is_dir()
                            && let Some(name) = path.file_name().and_then(|n| n.to_str())
                            && name.starts_with("Profile ")
                        {
                            profile_dirs.push(path);
                        }
                    }
                }
            }
            for prof in profile_dirs {
                for rel in [r"Network\Cookies", "Cookies"] {
                    let db = prof.join(rel);
                    if db.is_file() {
                        chromium_jobs.push((file_mtime(&db), browser, local_state.clone(), db));
                        break;
                    }
                }
            }
        }
        chromium_jobs.sort_by_key(|a| std::cmp::Reverse(a.0));

        let mut key_cache: std::collections::HashMap<PathBuf, Option<Vec<u8>>> =
            std::collections::HashMap::new();
        for (_, browser, local_state, db) in chromium_jobs {
            let key_opt = key_cache
                .entry(local_state.clone())
                .or_insert_with(|| load_chromium_master_key(&local_state));
            match read_chromium_soundcloud_tokens_from_db(&db, key_opt.as_deref()) {
                ChromiumDbRead::Ok { tokens, saw_v20 } => {
                    for token in tokens {
                        if seen_tokens.insert(token.clone()) {
                            scan.candidates.push(BrowserCookieCandidate {
                                browser: browser.to_string(),
                                token,
                            });
                        }
                    }
                    if saw_v20 {
                        push_unique(&mut scan.app_bound_browsers, browser);
                    }
                }
                ChromiumDbRead::Locked => {
                    push_unique(&mut scan.locked_browsers, browser);
                }
                ChromiumDbRead::Unavailable => {}
            }
        }
        for key in key_cache.values_mut().flatten() {
            for b in key.iter_mut() {
                *b = 0;
            }
        }

        scan
    }
}

#[allow(dead_code)]
fn _keep_path_import(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_browser_command_extracts_the_registered_executable() {
        let quoted = r#""C:\Apps\Custom Browser\browser.exe" --single-argument "%1""#;
        let plain = r"C:\Apps\Browser\browser.exe --url %1";
        assert_eq!(browser_executable_from_command(quoted), Some(PathBuf::from(r"C:\Apps\Custom Browser\browser.exe")));
        assert_eq!(browser_executable_from_command(plain), Some(PathBuf::from(r"C:\Apps\Browser\browser.exe")));
        assert!(browser_executable_from_command(r#""unterminated"#).is_none());
    }

    #[test]
    fn parses_various_oauth_token_formats() {
        assert_eq!(
            parse_oauth_token_input("2-298471-123456-AbCdEf123456").as_deref(),
            Some("2-298471-123456-AbCdEf123456")
        );
        assert_eq!(
            parse_oauth_token_input("Authorization: OAuth 2-298471-123456-AbCdEf123456").as_deref(),
            Some("2-298471-123456-AbCdEf123456")
        );
        assert_eq!(
            parse_oauth_token_input("2%2D298471%2D123456%2DAbCdEf123456").as_deref(),
            Some("2-298471-123456-AbCdEf123456")
        );
        assert_eq!(
            parse_oauth_token_input(
                "sc_anonymous_id=abc; oauth_token=2-298471-999-XyZ123456; foo=bar"
            )
            .as_deref(),
            Some("2-298471-999-XyZ123456")
        );
    }

    #[test]
    fn rejects_invalid_cookie_and_accepts_literal_plus() {
        assert_eq!(
            parse_oauth_token_input("foo=1234567890; bar=1234567890"),
            None
        );
        assert_eq!(
            parse_oauth_token_input("oauth_token=invalid; foo=1234567890"),
            None
        );
        assert_eq!(
            parse_oauth_token_input("token%2Babc+def123").as_deref(),
            Some("token+abc+def123")
        );
        assert_eq!(
            parse_oauth_token_input("token-1234567\nInjected: yes"),
            None
        );
    }

    #[test]
    fn extracts_client_id_from_bundle_js() {
        let js = r#"var x={foo:1,client_id:"aBcDeFgHiJkLmNoPqRsTuVwXyZ123456",bar:2};"#;
        assert_eq!(
            extract_client_id_from_js(js).as_deref(),
            Some("aBcDeFgHiJkLmNoPqRsTuVwXyZ123456")
        );
    }

    #[test]
    fn cdp_cookie_parser_enforces_strict_soundcloud_domain() {
        let good = r#"{"id":1,"result":{"cookies":[
            {"name":"oauth_token","domain":".evil-soundcloud.com","value":"2-111-222-fakeevil12345"},
            {"name":"oauth_token","domain":".soundcloud.com","value":"2-298471-123456-RealToken999"}
        ]}}"#;
        assert_eq!(
            extract_oauth_cookie_from_cdp_json(good).as_deref(),
            Some("2-298471-123456-RealToken999")
        );

        let evil_only = r#"{"id":1,"result":{"cookies":[
            {"name":"oauth_token","domain":"not-soundcloud.com","value":"2-298471-123456-RealToken999"}
        ]}}"#;
        assert_eq!(extract_oauth_cookie_from_cdp_json(evil_only), None);
    }

    #[test]
    fn gecko_cookie_reader_filters_strictly_to_soundcloud_oauth_token() {
        let dir = std::env::temp_dir().join(format!(
            "rustsound-test-gecko-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("cookies.sqlite");
        let _ = std::fs::remove_file(&db);
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE moz_cookies (host TEXT, name TEXT, value TEXT, lastAccessed INTEGER, expiry INTEGER);
                 INSERT INTO moz_cookies VALUES ('.evil-soundcloud.com', 'oauth_token', '2-111-222-EvilToken999', 999, 999);
                 INSERT INTO moz_cookies VALUES ('.soundcloud.com', 'other_cookie', '2-111-222-OtherToken99', 999, 999);
                 INSERT INTO moz_cookies VALUES ('.soundcloud.com', 'oauth_token', '2-298471-555-GoodGeckoToken', 200, 999);",
            )
            .unwrap();
        }
        let tokens = read_gecko_soundcloud_tokens_from_db(&db);
        assert_eq!(tokens, vec!["2-298471-555-GoodGeckoToken".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chromium_v10_decrypt_supports_pre_v24_and_v24_domain_hash() {
        use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
        let key_bytes = [0x42u8; 32];
        let nonce_bytes = [0x11u8; 12];
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key_bytes).unwrap());

        // Pre-v24: raw token bytes
        let mut ct1 = b"2-298471-111-PreV24Token".to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut ct1,
        )
        .unwrap();
        let mut blob1 = b"v10".to_vec();
        blob1.extend_from_slice(&nonce_bytes);
        blob1.extend_from_slice(&ct1);
        assert_eq!(
            decrypt_chromium_v10_cookie(&blob1, &key_bytes, ".soundcloud.com", 21).as_deref(),
            Some("2-298471-111-PreV24Token")
        );

        // v24+: SHA256(host_key) || token bytes
        let host = ".soundcloud.com";
        let mut ct2 = ring::digest::digest(&ring::digest::SHA256, host.as_bytes())
            .as_ref()
            .to_vec();
        ct2.extend_from_slice(b"2-298471-222-V24HashedToken");
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::empty(),
            &mut ct2,
        )
        .unwrap();
        let mut blob2 = b"v10".to_vec();
        blob2.extend_from_slice(&nonce_bytes);
        blob2.extend_from_slice(&ct2);
        assert_eq!(
            decrypt_chromium_v10_cookie(&blob2, &key_bytes, host, 24).as_deref(),
            Some("2-298471-222-V24HashedToken")
        );
    }

    #[test]
    fn chromium_db_reader_detects_v20_without_panicking() {
        let dir = std::env::temp_dir().join(format!(
            "rustsound-test-chrom-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = dir.join("Cookies");
        let _ = std::fs::remove_file(&db);
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE meta (key TEXT, value TEXT);
                 INSERT INTO meta VALUES ('version', '24');
                 CREATE TABLE cookies (host_key TEXT, name TEXT, value TEXT, encrypted_value BLOB, last_access_utc INTEGER, creation_utc INTEGER);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cookies VALUES (?1, ?2, ?3, ?4, 100, 100)",
                rusqlite::params![".soundcloud.com", "oauth_token", "", b"v20fakeencryptedpayload1234567890".as_slice()],
            )
            .unwrap();
        }
        match read_chromium_soundcloud_tokens_from_db(&db, None) {
            ChromiumDbRead::Ok { tokens, saw_v20 } => {
                assert!(tokens.is_empty());
                assert!(saw_v20);
            }
            _ => panic!("expected Ok with saw_v20=true"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
