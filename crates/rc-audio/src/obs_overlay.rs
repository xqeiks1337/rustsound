use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Handle;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamerOverlayConfig {
    /// Streamer mode / Local HTTP server is OFF by default and must be explicitly enabled in Settings.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_obs_port")]
    pub port: u16,
    /// Enable local JSON player control endpoints (`/api/status`, `/api/toggle`, `/api/next`, `/api/prev`, `/api/volume`, `/api/seek`, `/api/eq`).
    #[serde(default = "default_true")]
    pub enable_control_api: bool,
    /// Optional secret token required on `/api/*` control endpoints (`Authorization: Bearer <token>`, `X-API-Token`, or `?token=`).
    #[serde(default)]
    pub api_token: Option<String>,
}

fn default_obs_port() -> u16 {
    17895
}

impl Default for StreamerOverlayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: default_obs_port(),
            enable_control_api: true,
            api_token: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ObsControlCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    SetVolume(f32),
    Seek(f64),
    SetEqPreset(Option<String>),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ObsNowPlaying {
    pub track_id: u64,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub artwork_url: String,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub progress: f32,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: String,
    pub eq_preset: String,
    pub loudness_lufs: Option<f32>,
}

/// Lightweight local HTTP server (`127.0.0.1:<port>`) for OBS Studio Browser Source (`/overlay`, `/now.json`)
/// and optional JSON player control API (`/api/*`, strictly bound to localhost with optional token auth).
pub struct ObsOverlayServer {
    state: Arc<RwLock<ObsNowPlaying>>,
    cmd_tx: mpsc::Sender<ObsControlCommand>,
    cmd_rx: mpsc::Receiver<ObsControlCommand>,
    stop_flag: Option<Arc<AtomicBool>>,
    active_port: u16,
    active_control_api: bool,
    active_token: Option<String>,
}

impl ObsOverlayServer {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        Self {
            state: Arc::new(RwLock::new(ObsNowPlaying::default())),
            cmd_tx,
            cmd_rx,
            stop_flag: None,
            active_port: 0,
            active_control_api: true,
            active_token: None,
        }
    }

    pub fn update_state(&self, now: ObsNowPlaying) {
        *self.state.write() = now;
    }

    pub fn drain_commands(&self) -> Vec<ObsControlCommand> {
        self.cmd_rx.try_iter().collect()
    }

    pub fn sync_config(&mut self, rt: &Handle, cfg: &StreamerOverlayConfig) {
        if !cfg.enabled {
            self.stop();
            return;
        }
        let port = cfg.port.max(1024);
        let clean_token = cfg
            .api_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        if self.stop_flag.is_some()
            && self.active_port == port
            && self.active_control_api == cfg.enable_control_api
            && self.active_token == clean_token
        {
            return;
        }
        self.stop();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_cl = stop.clone();
        let state_cl = self.state.clone();
        let cmd_tx = self.cmd_tx.clone();
        let control_enabled = cfg.enable_control_api;
        let token_cl = clean_token.clone();

        self.stop_flag = Some(stop);
        self.active_port = port;
        self.active_control_api = control_enabled;
        self.active_token = clean_token;

        rt.spawn(async move {
            let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await else {
                tracing::warn!("OBS overlay failed to bind 127.0.0.1:{port}");
                return;
            };
            let conn_limit = Arc::new(tokio::sync::Semaphore::new(32));
            let io_timeout = std::time::Duration::from_secs(3);
            while !stop_cl.load(Ordering::Relaxed) {
                tokio::select! {
                    acc = listener.accept() => {
                        let Ok((mut sock, _)) = acc else { continue; };
                        let Ok(permit) = conn_limit.clone().try_acquire_owned() else {
                            drop(sock);
                            continue;
                        };
                        let st = state_cl.clone();
                        let tx = cmd_tx.clone();
                        let expected_token = token_cl.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let mut buf = [0u8; 4096];
                            let n = match tokio::time::timeout(io_timeout, sock.read(&mut buf)).await {
                                Ok(Ok(n)) if n > 0 => n,
                                _ => return,
                            };
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let resp = handle_local_http_request(
                                &req,
                                &st,
                                &tx,
                                control_enabled,
                                expected_token.as_deref(),
                            );
                            let _ = tokio::time::timeout(io_timeout, sock.write_all(resp.as_bytes())).await;
                        });
                    }
                    _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
                }
            }
        });
    }

    pub fn stop(&mut self) {
        if let Some(f) = self.stop_flag.take() {
            f.store(true, Ordering::Relaxed);
        }
        self.active_port = 0;
    }
}

fn parse_query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(v);
        }
    }
    None
}

fn is_authorized(req_headers: &str, query: &str, expected: Option<&str>) -> bool {
    let Some(secret) = expected else {
        return true;
    };
    if parse_query_param(query, "token") == Some(secret) {
        return true;
    }
    for line in req_headers.lines().skip(1) {
        if let Some((name, val)) = line.split_once(':') {
            let val = val.trim();
            if name.eq_ignore_ascii_case("x-api-token") && val == secret {
                return true;
            }
            if name.eq_ignore_ascii_case("authorization")
                && let Some(bearer) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer "))
                && bearer.trim() == secret
            {
                return true;
            }
        }
    }
    false
}

fn format_http_response(status: &str, content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Authorization, Content-Type, X-API-Token\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn handle_local_http_request(
    raw_req: &str,
    state: &RwLock<ObsNowPlaying>,
    tx: &mpsc::Sender<ObsControlCommand>,
    control_enabled: bool,
    expected_token: Option<&str>,
) -> String {
    let (headers_part, body_part) = raw_req.split_once("\r\n\r\n").unwrap_or((raw_req, ""));
    let first_line = headers_part.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));

    if method.eq_ignore_ascii_case("OPTIONS") {
        return format_http_response("204 No Content", "text/plain", "");
    }

    // OBS Overlay HTML & read-only now-playing JSON
    if path == "/" || path == "/overlay" {
        return format_http_response("200 OK", "text/html; charset=utf-8", OBS_OVERLAY_HTML);
    }
    if path == "/now.json" {
        let json = serde_json::to_string(&*state.read()).unwrap_or_else(|_| "{}".to_string());
        return format_http_response("200 OK", "application/json; charset=utf-8", &json);
    }

    // Extended Local Control API (`/api/*`)
    if path.starts_with("/api/") {
        if !control_enabled {
            return format_http_response(
                "403 Forbidden",
                "application/json; charset=utf-8",
                r#"{"ok":false,"error":"control_api_disabled"}"#,
            );
        }
        if !is_authorized(headers_part, query, expected_token) {
            return format_http_response(
                "401 Unauthorized",
                "application/json; charset=utf-8",
                r#"{"ok":false,"error":"unauthorized"}"#,
            );
        }
        if path == "/api/status" {
            let json = serde_json::to_string(&*state.read()).unwrap_or_else(|_| "{}".to_string());
            return format_http_response("200 OK", "application/json; charset=utf-8", &json);
        }

        let json_body: Option<serde_json::Value> =
            serde_json::from_str(body_part.trim()).ok();

        let cmd = match path {
            "/api/play" => Some(ObsControlCommand::Play),
            "/api/pause" => Some(ObsControlCommand::Pause),
            "/api/toggle" => Some(ObsControlCommand::Toggle),
            "/api/next" => Some(ObsControlCommand::Next),
            "/api/prev" => Some(ObsControlCommand::Prev),
            "/api/volume" => {
                let v = parse_query_param(query, "value")
                    .and_then(|s| s.parse::<f32>().ok())
                    .or_else(|| {
                        json_body
                            .as_ref()
                            .and_then(|j| j.get("volume").and_then(|v| v.as_f64()))
                            .map(|v| v as f32)
                    });
                v.map(|val| ObsControlCommand::SetVolume(val.clamp(0.0, 1.0)))
            }
            "/api/seek" => {
                let s = parse_query_param(query, "seconds")
                    .and_then(|s| s.parse::<f64>().ok())
                    .or_else(|| {
                        json_body
                            .as_ref()
                            .and_then(|j| j.get("seconds").and_then(|v| v.as_f64()))
                    });
                s.map(|sec| ObsControlCommand::Seek(sec.max(0.0)))
            }
            "/api/eq" => {
                let preset = parse_query_param(query, "preset")
                    .map(ToString::to_string)
                    .or_else(|| {
                        json_body
                            .as_ref()
                            .and_then(|j| j.get("preset").and_then(|v| v.as_str()))
                            .map(ToString::to_string)
                    });
                Some(ObsControlCommand::SetEqPreset(preset))
            }
            _ => None,
        };

        return match cmd {
            Some(c) => {
                let _ = tx.send(c);
                format_http_response(
                    "200 OK",
                    "application/json; charset=utf-8",
                    r#"{"ok":true}"#,
                )
            }
            None => format_http_response(
                "400 Bad Request",
                "application/json; charset=utf-8",
                r#"{"ok":false,"error":"invalid_endpoint_or_params"}"#,
            ),
        };
    }

    format_http_response(
        "404 Not Found",
        "application/json; charset=utf-8",
        r#"{"ok":false,"error":"not_found"}"#,
    )
}

impl Default for ObsOverlayServer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ObsOverlayServer {
    fn drop(&mut self) {
        self.stop();
    }
}

pub const OBS_OVERLAY_HTML: &str = r#"<!doctype html>
<html lang="ru"><head><meta charset="utf-8"><title>Rustsound OBS Overlay</title>
<style>
*{box-sizing:border-box;margin:0;padding:0;font-family:Inter,Segoe UI,sans-serif}
body{background:transparent;overflow:hidden;padding:12px}
#card{display:flex;align-items:center;gap:14px;width:420px;padding:12px 16px;border-radius:18px;
background:rgba(14,15,20,.86);border:1px solid rgba(255,255,255,.16);backdrop-filter:blur(14px);
box-shadow:0 12px 32px rgba(0,0,0,.45);color:#fff;transition:opacity .35s,transform .35s}
#card.hidden{opacity:0;transform:translateY(10px)}
#art{width:58px;height:58px;border-radius:12px;object-fit:cover;background:#222;flex-shrink:0}
#meta{flex:1;min-width:0}
#title{font-size:15px;font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#artist{font-size:12.5px;color:#aeb4c4;margin-top:2px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#bar{height:4px;border-radius:3px;background:rgba(255,255,255,.18);margin-top:9px;overflow:hidden}
#fill{height:100%;width:0;background:#ff5500;transition:width .4s linear}
</style></head><body>
<div id="card" class="hidden"><img id="art" src="" alt=""><div id="meta"><div id="title">Rustsound</div><div id="artist"></div><div id="bar"><div id="fill"></div></div></div></div>
<script>
async function tick(){
  try{
    const r=await fetch('/now.json',{cache:'no-store'}); const d=await r.json();
    const card=document.getElementById('card');
    if(!d.title || !d.playing){ card.classList.add('hidden'); return; }
    card.classList.remove('hidden');
    document.getElementById('title').textContent=d.title;
    document.getElementById('artist').textContent=d.artist;
    if(d.artwork_url) document.getElementById('art').src=d.artwork_url;
    document.getElementById('fill').style.width=(Math.max(0,Math.min(1,d.progress||0))*100).toFixed(1)+'%';
  }catch(_){}
}
setInterval(tick,800); tick();
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamer_mode_is_off_by_default() {
        let cfg = StreamerOverlayConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.port, 17895);
        assert!(cfg.enable_control_api);
        assert!(cfg.api_token.is_none());
        assert!(OBS_OVERLAY_HTML.contains("/now.json"));
    }

    #[test]
    fn local_api_handles_status_commands_and_token_auth() {
        let state = RwLock::new(ObsNowPlaying {
            track_id: 77,
            playing: true,
            title: "Night Drive".into(),
            artist: "Demo".into(),
            volume: 0.75,
            eq_preset: "Flat".into(),
            ..Default::default()
        });
        let (tx, rx) = mpsc::channel();

        // Unauthorized when token is configured
        let r_unauth = handle_local_http_request(
            "POST /api/toggle HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            &state,
            &tx,
            true,
            Some("secret-123"),
        );
        assert!(r_unauth.starts_with("HTTP/1.1 401 Unauthorized"));
        assert!(rx.try_recv().is_err());

        // Authorized via Bearer header
        let r_ok = handle_local_http_request(
            "POST /api/toggle HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-123\r\n\r\n",
            &state,
            &tx,
            true,
            Some("secret-123"),
        );
        assert!(r_ok.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(rx.try_recv().unwrap(), ObsControlCommand::Toggle);

        // Volume via query parameter & X-API-Token
        let r_vol = handle_local_http_request(
            "POST /api/volume?value=0.45 HTTP/1.1\r\nHost: 127.0.0.1\r\nX-API-Token: secret-123\r\n\r\n",
            &state,
            &tx,
            true,
            Some("secret-123"),
        );
        assert!(r_vol.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(rx.try_recv().unwrap(), ObsControlCommand::SetVolume(0.45));

        // Status JSON returns track_id & title
        let r_status = handle_local_http_request(
            "GET /api/status?token=secret-123 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            &state,
            &tx,
            true,
            Some("secret-123"),
        );
        assert!(r_status.starts_with("HTTP/1.1 200 OK"));
        assert!(r_status.contains("\"track_id\":77"));
        assert!(r_status.contains("\"Night Drive\""));
    }
}
