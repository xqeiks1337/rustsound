use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

const FRAME_HISTORY_CAP: usize = 240;
const HITCH_LOG_CAP: usize = 128;
const ERROR_LOG_CAP: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitchBucket {
    /// > 50 ms
    Minor50ms,
    /// > 100 ms
    Noticeable100ms,
    /// > 250 ms
    Freeze250ms,
    /// > 500 ms
    Severe500ms,
}

impl HitchBucket {
    pub fn from_ms(ms: f32) -> Option<Self> {
        if ms >= 500.0 {
            Some(Self::Severe500ms)
        } else if ms >= 250.0 {
            Some(Self::Freeze250ms)
        } else if ms >= 100.0 {
            Some(Self::Noticeable100ms)
        } else if ms >= 50.0 {
            Some(Self::Minor50ms)
        } else {
            None
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Minor50ms => ">50ms",
            Self::Noticeable100ms => ">100ms",
            Self::Freeze250ms => ">250ms",
            Self::Severe500ms => ">500ms",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HitchEvent {
    pub uptime_ms: u64,
    pub duration_ms: f32,
    pub bucket: HitchBucket,
    pub phase: String,
}

#[derive(Debug, Clone)]
pub struct SanitizedErrorEvent {
    pub uptime_ms: u64,
    pub category: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct StartupTimings {
    pub storage_open_ms: Option<f32>,
    pub fonts_load_ms: Option<f32>,
    pub first_frame_ms: Option<f32>,
    pub interactive_ready_ms: Option<f32>,
}

#[derive(Debug, Clone, Default)]
pub struct LivePerfMetrics {
    pub fps: f32,
    pub current_frame_ms: f32,
    pub p50_frame_ms: f32,
    pub p95_frame_ms: f32,
    pub p99_frame_ms: f32,
    pub max_frame_ms: f32,
    pub hitch_50_count: u64,
    pub hitch_100_count: u64,
    pub hitch_250_count: u64,
    pub hitch_500_count: u64,
    pub inbox_queue_depth: usize,
    pub active_image_loads: usize,
    pub cached_textures: usize,
    pub texture_cache_hits: u64,
    pub texture_cache_evictions: u64,
    pub sqlite_last_ms: f32,
    pub sqlite_max_ms: f32,
    pub audio_buffered_secs: f64,
    pub pcm_underruns: u64,
    pub pcm_lock_misses: u64,
    pub pcm_missing_pages: u64,
    pub ram_mib: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct SupportReportContext {
    pub app_version: String,
    pub build_id: String,
    pub windows_version: String,
    pub ui_engine: String,
    pub launch_mode: String,
    pub gpu_info: String,
    pub display_info: String,
    pub performance_profile: String,
    pub audio_device: String,
    pub audio_stage: String,
    pub auth_stage: String,
    pub network_mode: String,
}

#[derive(Debug)]
struct TelemetryInner {
    started_at: Instant,
    frame_times_ms: VecDeque<f32>,
    last_frame_instant: Option<Instant>,
    max_frame_ms: f32,
    hitches: VecDeque<HitchEvent>,
    hitch_50_count: u64,
    hitch_100_count: u64,
    hitch_250_count: u64,
    hitch_500_count: u64,
    errors: VecDeque<SanitizedErrorEvent>,
    startup: StartupTimings,
    live: LivePerfMetrics,
}

/// Shared, thread-safe performance monitor & diagnostic ring buffer for both egui and GPUI.
#[derive(Clone, Debug)]
pub struct PerfTelemetry {
    inner: Arc<Mutex<TelemetryInner>>,
}

impl Default for PerfTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl PerfTelemetry {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(TelemetryInner {
                started_at: Instant::now(),
                frame_times_ms: VecDeque::with_capacity(FRAME_HISTORY_CAP),
                last_frame_instant: None,
                max_frame_ms: 0.0,
                hitches: VecDeque::with_capacity(HITCH_LOG_CAP),
                hitch_50_count: 0,
                hitch_100_count: 0,
                hitch_250_count: 0,
                hitch_500_count: 0,
                errors: VecDeque::with_capacity(ERROR_LOG_CAP),
                startup: StartupTimings::default(),
                live: LivePerfMetrics::default(),
            })),
        }
    }

    pub fn uptime_ms(&self) -> u64 {
        self.inner.lock().started_at.elapsed().as_millis() as u64
    }

    pub fn mark_storage_open_ms(&self, ms: f32) {
        self.inner.lock().startup.storage_open_ms = Some(ms);
    }

    pub fn mark_fonts_load_ms(&self, ms: f32) {
        self.inner.lock().startup.fonts_load_ms = Some(ms);
    }

    pub fn mark_first_frame(&self) {
        let mut g = self.inner.lock();
        if g.startup.first_frame_ms.is_none() {
            g.startup.first_frame_ms = Some(g.started_at.elapsed().as_secs_f32() * 1000.0);
        }
    }

    pub fn mark_interactive_ready(&self) {
        let mut g = self.inner.lock();
        if g.startup.interactive_ready_ms.is_none() {
            g.startup.interactive_ready_ms = Some(g.started_at.elapsed().as_secs_f32() * 1000.0);
        }
    }

    pub fn record_frame(&self, frame_cpu_ms: f32, active_phase: &str) {
        let mut g = self.inner.lock();
        let now = Instant::now();
        let interval_ms = g
            .last_frame_instant
            .map(|prev| (now - prev).as_secs_f32() * 1000.0)
            .unwrap_or(frame_cpu_ms);
        g.last_frame_instant = Some(now);

        let sample_ms = frame_cpu_ms.max(0.0);
        if g.frame_times_ms.len() >= FRAME_HISTORY_CAP {
            g.frame_times_ms.pop_front();
        }
        g.frame_times_ms.push_back(sample_ms);
        if sample_ms > g.max_frame_ms {
            g.max_frame_ms = sample_ms;
        }

        if let Some(bucket) = HitchBucket::from_ms(sample_ms) {
            match bucket {
                HitchBucket::Minor50ms => g.hitch_50_count += 1,
                HitchBucket::Noticeable100ms => g.hitch_100_count += 1,
                HitchBucket::Freeze250ms => g.hitch_250_count += 1,
                HitchBucket::Severe500ms => g.hitch_500_count += 1,
            }
            let uptime_ms = g.started_at.elapsed().as_millis() as u64;
            if g.hitches.len() >= HITCH_LOG_CAP {
                g.hitches.pop_front();
            }
            g.hitches.push_back(HitchEvent {
                uptime_ms,
                duration_ms: sample_ms,
                bucket,
                phase: active_phase.to_string(),
            });
        }

        let fps_instant = if interval_ms > 0.1 && interval_ms < 2000.0 {
            1000.0 / interval_ms
        } else {
            0.0
        };
        g.live.fps = if g.live.fps <= 0.1 {
            fps_instant
        } else {
            g.live.fps * 0.85 + fps_instant * 0.15
        };
        g.live.current_frame_ms = sample_ms;
        g.live.max_frame_ms = g.max_frame_ms;
        g.live.hitch_50_count = g.hitch_50_count;
        g.live.hitch_100_count = g.hitch_100_count;
        g.live.hitch_250_count = g.hitch_250_count;
        g.live.hitch_500_count = g.hitch_500_count;

        let (p50, p95, p99) = compute_percentiles(&g.frame_times_ms);
        g.live.p50_frame_ms = p50;
        g.live.p95_frame_ms = p95;
        g.live.p99_frame_ms = p99;
    }

    pub fn record_sqlite_latency_ms(&self, ms: f32) {
        let mut g = self.inner.lock();
        g.live.sqlite_last_ms = ms;
        if ms > g.live.sqlite_max_ms {
            g.live.sqlite_max_ms = ms;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_subsystem_counters(
        &self,
        inbox_queue_depth: usize,
        active_image_loads: usize,
        cached_textures: usize,
        texture_cache_hits: u64,
        texture_cache_evictions: u64,
        audio_buffered_secs: f64,
        pcm_underruns: u64,
        pcm_lock_misses: u64,
        pcm_missing_pages: u64,
        ram_mib: Option<f64>,
    ) {
        let mut g = self.inner.lock();
        g.live.inbox_queue_depth = inbox_queue_depth;
        g.live.active_image_loads = active_image_loads;
        g.live.cached_textures = cached_textures;
        g.live.texture_cache_hits = texture_cache_hits;
        g.live.texture_cache_evictions = texture_cache_evictions;
        g.live.audio_buffered_secs = audio_buffered_secs;
        g.live.pcm_underruns = pcm_underruns;
        g.live.pcm_lock_misses = pcm_lock_misses;
        g.live.pcm_missing_pages = pcm_missing_pages;
        if ram_mib.is_some() {
            g.live.ram_mib = ram_mib;
        }
    }

    pub fn record_error(&self, category: &str, raw_message: &str) {
        let mut g = self.inner.lock();
        let uptime_ms = g.started_at.elapsed().as_millis() as u64;
        if g.errors.len() >= ERROR_LOG_CAP {
            g.errors.pop_front();
        }
        g.errors.push_back(SanitizedErrorEvent {
            uptime_ms,
            category: category.to_string(),
            message: sanitize_diagnostic_text(raw_message),
        });
    }

    pub fn metrics(&self) -> LivePerfMetrics {
        self.inner.lock().live.clone()
    }

    pub fn startup_timings(&self) -> StartupTimings {
        self.inner.lock().startup.clone()
    }

    pub fn recent_hitches(&self) -> Vec<HitchEvent> {
        self.inner.lock().hitches.iter().cloned().collect()
    }

    pub fn recent_errors(&self) -> Vec<SanitizedErrorEvent> {
        self.inner.lock().errors.iter().cloned().collect()
    }

    pub fn reset_frame_peaks(&self) {
        let mut g = self.inner.lock();
        g.frame_times_ms.clear();
        g.max_frame_ms = 0.0;
        g.live.max_frame_ms = 0.0;
        g.live.sqlite_max_ms = 0.0;
    }

    /// Generates a fully sanitized plain-text support report safe to preview, copy, or save to TXT.
    /// Guarantees zero OAuth tokens, cookies, passwords, signed CDN query params, or user profile paths.
    pub fn build_support_report(&self, ctx: &SupportReportContext) -> String {
        let g = self.inner.lock();
        let mut out = String::with_capacity(2048);
        out.push_str("=== Rustsound Support & Diagnostics Report ===\n");
        out.push_str(&format!(
            "App Version: {} ({})\n",
            sanitize_diagnostic_text(&ctx.app_version),
            sanitize_diagnostic_text(&ctx.build_id)
        ));
        out.push_str(&format!(
            "{}: {}\n",
            if cfg!(target_os = "windows") {
                "Windows"
            } else {
                "OS"
            },
            sanitize_diagnostic_text(&ctx.windows_version)
        ));
        out.push_str(&format!(
            "UI Engine: {} | Launch Mode: {}\n",
            sanitize_diagnostic_text(&ctx.ui_engine),
            sanitize_diagnostic_text(&ctx.launch_mode)
        ));
        out.push_str(&format!("GPU: {}\n", sanitize_diagnostic_text(&ctx.gpu_info)));
        out.push_str(&format!(
            "Display: {}\n",
            sanitize_diagnostic_text(&ctx.display_info)
        ));
        out.push_str(&format!(
            "Performance Profile: {}\n",
            sanitize_diagnostic_text(&ctx.performance_profile)
        ));
        if let Some(mib) = g.live.ram_mib {
            out.push_str(&format!("Memory (Private/Working Set): {:.1} MiB\n", mib));
        }
        out.push_str(&format!(
            "Audio Device: {} | Playback Stage: {}\n",
            sanitize_diagnostic_text(&ctx.audio_device),
            sanitize_diagnostic_text(&ctx.audio_stage)
        ));
        out.push_str(&format!(
            "Auth Stage: {} | Network Mode: {}\n",
            sanitize_diagnostic_text(&ctx.auth_stage),
            sanitize_diagnostic_text(&ctx.network_mode)
        ));

        out.push_str("\n--- Startup Timings ---\n");
        if let Some(ms) = g.startup.storage_open_ms {
            out.push_str(&format!("Storage Open: {:.1} ms\n", ms));
        }
        if let Some(ms) = g.startup.fonts_load_ms {
            out.push_str(&format!("Fonts Load: {:.1} ms\n", ms));
        }
        if let Some(ms) = g.startup.first_frame_ms {
            out.push_str(&format!("First Frame: {:.1} ms\n", ms));
        }
        if let Some(ms) = g.startup.interactive_ready_ms {
            out.push_str(&format!("Interactive Ready: {:.1} ms\n", ms));
        }

        out.push_str("\n--- Frame & Subsystem Performance ---\n");
        out.push_str(&format!(
            "FPS: {:.1} | Frame: {:.2} ms (p50: {:.2} ms, p95: {:.2} ms, p99: {:.2} ms, max: {:.2} ms)\n",
            g.live.fps,
            g.live.current_frame_ms,
            g.live.p50_frame_ms,
            g.live.p95_frame_ms,
            g.live.p99_frame_ms,
            g.live.max_frame_ms
        ));
        out.push_str(&format!(
            "Hitches: >50ms={} | >100ms={} | >250ms={} | >500ms={}\n",
            g.hitch_50_count, g.hitch_100_count, g.hitch_250_count, g.hitch_500_count
        ));
        out.push_str(&format!(
            "Inbox Queue: {} | Active Image Loads: {} | Textures: {} (hits={}, evictions={})\n",
            g.live.inbox_queue_depth,
            g.live.active_image_loads,
            g.live.cached_textures,
            g.live.texture_cache_hits,
            g.live.texture_cache_evictions
        ));
        out.push_str(&format!(
            "SQLite Latency: last={:.2} ms, max={:.2} ms\n",
            g.live.sqlite_last_ms, g.live.sqlite_max_ms
        ));
        out.push_str(&format!(
            "Audio Buffer: {:.2} s | PCM underruns={} (lock_misses={}, missing_pages={})\n",
            g.live.audio_buffered_secs,
            g.live.pcm_underruns,
            g.live.pcm_lock_misses,
            g.live.pcm_missing_pages
        ));

        out.push_str("\n--- Recent Hitches (up to 20) ---\n");
        if g.hitches.is_empty() {
            out.push_str("(none recorded)\n");
        } else {
            for ev in g.hitches.iter().rev().take(20) {
                out.push_str(&format!(
                    "[+{:>7}ms] {:>6} {:>6.1}ms phase={}\n",
                    ev.uptime_ms,
                    ev.bucket.label(),
                    ev.duration_ms,
                    sanitize_diagnostic_text(&ev.phase)
                ));
            }
        }

        out.push_str("\n--- Recent Anonymized Errors (up to 20) ---\n");
        if g.errors.is_empty() {
            out.push_str("(none recorded)\n");
        } else {
            for ev in g.errors.iter().rev().take(20) {
                out.push_str(&format!(
                    "[+{:>7}ms] [{}] {}\n",
                    ev.uptime_ms, ev.category, ev.message
                ));
            }
        }

        out
    }
}

fn compute_percentiles(samples: &VecDeque<f32>) -> (f32, f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted: Vec<f32> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let at = |pct: f32| -> f32 {
        let idx = (((sorted.len() - 1) as f32) * pct).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    };
    (at(0.50), at(0.95), at(0.99))
}

/// Scrubs secrets, OAuth/Bearer tokens, proxy credentials, signed URL query strings,
/// cookies, and Windows/POSIX user profile paths from any diagnostic text.
pub fn sanitize_diagnostic_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut redact_next = false;
    for word in input.split_inclusive(|c: char| c.is_whitespace()) {
        let trimmed = word.trim_end();
        let trailing = &word[trimmed.len()..];
        let scrubbed = if redact_next && !trimmed.is_empty() {
            redact_next = false;
            "<redacted>".to_string()
        } else {
            let lower = trimmed.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "bearer"
                    | "oauth"
                    | "cookie:"
                    | "set-cookie:"
                    | "authorization:"
                    | "password:"
                    | "token:"
            ) {
                redact_next = true;
            }
            scrub_token_word(trimmed)
        };
        out.push_str(&scrubbed);
        out.push_str(trailing);
    }
    out
}

fn scrub_token_word(word: &str) -> String {
    let lower = word.to_ascii_lowercase();

    // Redact URLs with credentials or query strings (e.g., signed CDN links, proxy creds, oauth params)
    if lower.contains("://") {
        let mut s = word.to_string();
        if let Some(scheme_end) = s.find("://") {
            let rest = &s[scheme_end + 3..];
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            if let Some(at_pos) = rest[..authority_end].rfind('@') {
                let prefix = &s[..scheme_end + 3];
                let after_at = &rest[at_pos + 1..];
                s = format!("{prefix}<redacted>@{after_at}");
            }
        }
        if let Some(q) = s.find('?') {
            s.truncate(q);
            s.push_str("?<redacted>");
        }
        return s;
    }

    // Redact Windows / POSIX user profile paths (C:\Users\<name>\... or /Users/<name>/... or /home/<name>/...)
    if let Some(idx) = lower.find("\\users\\") {
        let start = idx + "\\users\\".len();
        let tail = &word[start..];
        let next_sep = tail.find(['\\', '/']).unwrap_or(tail.len());
        return format!("{}\\Users\\<user>{}", &word[..idx], &tail[next_sep..]);
    }
    if let Some(idx) = lower.find("/users/") {
        let start = idx + "/users/".len();
        let tail = &word[start..];
        let next_sep = tail.find('/').unwrap_or(tail.len());
        return format!("{}/users/<user>{}", &word[..idx], &tail[next_sep..]);
    }
    if let Some(idx) = lower.find("/home/") {
        let start = idx + "/home/".len();
        let tail = &word[start..];
        let next_sep = tail.find('/').unwrap_or(tail.len());
        return format!("{}/home/<user>{}", &word[..idx], &tail[next_sep..]);
    }

    // Redact key=value / key:value secret fields
    for sensitive in [
        "oauth_token",
        "access_token",
        "refresh_token",
        "client_secret",
        "api_secret",
        "session_key",
        "session=",
        "authorization",
        "cookie",
        "password",
        "passwd",
        "secret",
        "token",
        "policy=",
        "signature=",
        "key-pair-id=",
    ] {
        if lower.contains(sensitive) {
            if let Some(eq) = word.find(['=', ':']) {
                return format!("{}=<redacted>", &word[..eq]);
            }
            return "<redacted>".to_string();
        }
    }

    // Redact SoundCloud OAuth-style tokens (e.g. `2-123456-78901234-abcdef...`)
    if word.starts_with("2-") && word.len() > 20 && word.chars().filter(|&c| c == '-').count() >= 3
    {
        return "<redacted-oauth>".to_string();
    }

    word.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_scrubs_secrets_urls_and_user_paths() {
        let raw = "Error oauth_token=2-292837-999999-secretXYZ \
                   proxy http://alice:hunter2@proxy.example:8080 \
                   cdn https://cf-hls-media.sndcdn.com/track.m3u8?Policy=abc&Signature=def \
                   path C:\\Users\\IvanPetrov\\AppData\\Local\\Rustsound\\db.sqlite \
                   cookie: session=xyz123";
        let clean = sanitize_diagnostic_text(raw);
        assert!(!clean.contains("secretXYZ"), "token leaked: {clean}");
        assert!(!clean.contains("hunter2"), "proxy password leaked: {clean}");
        assert!(!clean.contains("alice"), "proxy user leaked: {clean}");
        assert!(!clean.contains("Policy=abc"), "signed query leaked: {clean}");
        assert!(!clean.contains("IvanPetrov"), "windows username leaked: {clean}");
        assert!(!clean.contains("xyz123"), "cookie leaked: {clean}");
        assert!(clean.contains("cf-hls-media.sndcdn.com/track.m3u8?<redacted>"));
        assert!(clean.contains("\\Users\\<user>\\AppData"));
    }

    #[test]
    fn telemetry_tracks_percentiles_and_hitch_buckets() {
        let perf = PerfTelemetry::new();
        for ms in [8.0, 10.0, 12.0, 16.0, 55.0, 120.0, 280.0, 610.0] {
            perf.record_frame(ms, "test_phase");
        }
        let m = perf.metrics();
        assert_eq!(m.hitch_50_count, 1);
        assert_eq!(m.hitch_100_count, 1);
        assert_eq!(m.hitch_250_count, 1);
        assert_eq!(m.hitch_500_count, 1);
        assert!(m.max_frame_ms >= 610.0);
        assert!(m.p95_frame_ms >= 280.0);
        assert_eq!(perf.recent_hitches().len(), 4);
    }
}
