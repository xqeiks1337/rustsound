use std::backtrace::Backtrace;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static LAST_PANIC_SUMMARY: Mutex<Option<String>> = Mutex::new(None);
static GPU_CONTEXT: OnceLock<Mutex<(String, String)>> = OnceLock::new();

/// Records the active graphics stage and adapter name so crash reports stay actionable.
pub fn set_crash_graphics_context(stage: &str, adapter: &str) {
    let slot = GPU_CONTEXT.get_or_init(|| Mutex::new(("unknown".into(), "unknown".into())));
    if let Ok(mut guard) = slot.lock() {
        guard.0 = stage.to_string();
        guard.1 = adapter.to_string();
    }
}

/// Returns the most recent sanitized panic summary (if a panic occurred in this process).
pub fn last_panic_summary() -> Option<String> {
    LAST_PANIC_SUMMARY.lock().ok().and_then(|mut g| g.take())
}

/// Structured, token-free crash report ready for clipboard copy or future opt-in telemetry.
#[derive(Debug, Clone)]
pub struct SanitizedCrashReport {
    pub version: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub gpu_stage: String,
    pub gpu_adapter: String,
    pub location: String,
    pub summary: String,
    pub backtrace: String,
}

impl SanitizedCrashReport {
    pub fn to_plain_text(&self) -> String {
        format!(
            "Rustsound Crash Report\nVersion: {}\nOS: {} ({})\nGPU Stage: {}\nGPU Adapter: {}\nLocation: {}\nMessage: {}\n\nBacktrace:\n{}\n",
            self.version,
            self.os,
            self.arch,
            self.gpu_stage,
            self.gpu_adapter,
            self.location,
            self.summary,
            self.backtrace
        )
    }
}

/// Strips URL queries, auth headers, tokens, cookies, and home directories from diagnostic strings.
pub fn sanitize_diagnostic_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(512));
    // Redact home directory paths before tokenizing.
    let home = dirs::home_dir()
        .map(|p| p.to_string_lossy().to_string())
        .filter(|s| s.len() >= 3);
    let cleaned = if let Some(ref h) = home {
        let mut s = raw.replace(h, "<HOME>");
        let h_fwd = h.replace('\\', "/");
        if h_fwd != *h {
            s = s.replace(&h_fwd, "<HOME>");
        }
        s
    } else {
        raw.to_string()
    };

    let lower_keys = [
        "oauth_token=",
        "access_token=",
        "refresh_token=",
        "client_secret=",
        "authorization:",
        "cookie:",
        "set-cookie:",
        "bearer ",
    ];

    let mut redact_next_token = false;
    for (idx, word) in cleaned.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let wl = word.to_ascii_lowercase();
        if redact_next_token {
            out.push_str("<REDACTED>");
            redact_next_token = false;
            continue;
        }
        if wl == "bearer" || wl == "authorization:" || wl == "cookie:" || wl == "set-cookie:" {
            out.push_str(word);
            out.push(' ');
            out.push_str("<REDACTED>");
            redact_next_token = true;
            continue;
        }
        if let Some(key) = lower_keys.iter().find(|k| wl.contains(*k))
            && let Some(pos) = wl.find(key)
        {
            out.push_str(&word[..pos + key.len()]);
            out.push_str("<REDACTED>");
            continue;
        }
        if (wl.starts_with("http://") || wl.starts_with("https://"))
            && let Some(qpos) = word.find('?')
        {
            out.push_str(&word[..qpos]);
            out.push_str("?<REDACTED>");
            continue;
        }
        // Long opaque hex/base64/token blobs (>= 28 chars, mostly alphanumeric/_/-).
        let is_opaque_secret = word.len() >= 28
            && !word.contains("::")
            && !word.contains('/')
            && !word.contains('\\')
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'='));
        if is_opaque_secret {
            out.push_str("<REDACTED>");
        } else {
            out.push_str(word);
        }
    }
    if out.len() > 800 {
        out.truncate(out.floor_char_boundary(800));
        out.push('…');
    }
    out
}

fn sanitize_multiline(raw: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    for line in raw.lines() {
        let clean = sanitize_diagnostic_text(line);
        if out.len() + clean.len() + 1 > max_bytes {
            out.push_str("…(truncated)\n");
            break;
        }
        out.push_str(&clean);
        out.push('\n');
    }
    out
}

fn extract_panic_payload(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        sanitize_diagnostic_text(s)
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        sanitize_diagnostic_text(s)
    } else {
        "Panic payload unavailable".to_string()
    }
}

/// Installs a local panic hook that writes a clean, privacy-safe crash log
/// (`crash_YYYYMMDD_HHMMSS.log`, zero tokens/cookies/URL queries) into `<data_root>/crashes/`.
pub fn install_crash_hook() {
    let crash_dir = detect_crash_dir();
    let _ = std::fs::create_dir_all(&crash_dir);

    std::panic::set_hook(Box::new(move |info| {
        let ts = chrono_timestamp();
        let path = crash_dir.join(format!("crash_{ts}.log"));
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let summary = extract_panic_payload(info);
        if let Ok(mut guard) = LAST_PANIC_SUMMARY.lock() {
            *guard = Some(format!("{loc}: {summary}"));
        }
        let (gpu_stage, gpu_adapter) = GPU_CONTEXT
            .get()
            .and_then(|m| m.lock().ok().map(|g| g.clone()))
            .unwrap_or_else(|| ("unknown".into(), "unknown".into()));
        let bt = sanitize_multiline(&Backtrace::force_capture().to_string(), 16 * 1024);
        let report = SanitizedCrashReport {
            version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            gpu_stage,
            gpu_adapter,
            location: loc.clone(),
            summary: summary.clone(),
            backtrace: bt,
        };
        let _ = std::fs::write(&path, report.to_plain_text());
        eprintln!("Rustsound panic at {loc}: {summary}; see local crash report.");
    }));
}

fn detect_crash_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    if exe_dir.join("portable.flag").exists() {
        exe_dir.join("data").join("crashes")
    } else {
        dirs::config_dir()
            .unwrap_or(exe_dir)
            .join("Rustsound")
            .join("crashes")
    }
}

fn chrono_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_tokens_cookies_and_url_queries() {
        let raw = "failed https://cf-media.sndcdn.com/track.mp3?Policy=secret123&Signature=abc oauth_token=2-999999-123456-ABCDEF Bearer mysecretvalue123456789012345678";
        let clean = sanitize_diagnostic_text(raw);
        assert!(!clean.contains("secret123"));
        assert!(!clean.contains("2-999999-123456-ABCDEF"));
        assert!(!clean.contains("mysecretvalue"));
        assert!(clean.contains("<REDACTED>"));
        assert!(clean.contains("https://cf-media.sndcdn.com/track.mp3?<REDACTED>"));
    }
}
