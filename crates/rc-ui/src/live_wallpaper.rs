use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use parking_lot::Mutex;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Resolution caps for animated wallpapers (rendered behind frosted/dimmed glass panels).
const MAX_LIVE_WIDTH_CLASSIC: u32 = 768;
const MAX_LIVE_HEIGHT_CLASSIC: u32 = 432;
const MAX_LIVE_WIDTH_LITE: u32 = 640;
const MAX_LIVE_HEIGHT_LITE: u32 = 360;

/// Resolution caps for static wallpapers (single GPU texture, zero per-frame upload cost).
const MAX_STATIC_WIDTH_CLASSIC: u32 = 1024;
const MAX_STATIC_HEIGHT_CLASSIC: u32 = 576;
const MAX_STATIC_WIDTH_LITE: u32 = 768;
const MAX_STATIC_HEIGHT_LITE: u32 = 432;

/// Hard cap for compressed delta-frame RAM cache (8 MiB instead of 48 MiB raw RGBA!).
const MAX_RAM_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_RAM_FRAMES: usize = 180;

/// Max local file size for static wallpapers (24 MiB) & dimension safety limits.
const MAX_STATIC_FILE_BYTES: u64 = 24 * 1024 * 1024;
const MAX_ANIM_SOURCE_DIM: u32 = 4096;
const MAX_STATIC_CACHE_FILES: usize = 8;

/// Dynamic frame pacing caps (exact 1.0× speed via frame coalescing).
const MIN_FRAME_MS_CLASSIC: u32 = 55; // ~18 FPS focused (smooth behind glass, ~25% less GPU/CPU than 24 FPS)
const MIN_FRAME_MS_LITE: u32 = 83; // ~12 FPS focused
const MIN_FRAME_MS_UNFOCUSED: u32 = 250; // ~4 FPS fallback when unfocused (normally paused by UI)

/// Dark backdrop RGB used when alpha-compositing transparent GIF pixels.
const BG_R: u16 = 16;
const BG_G: u16 = 18;
const BG_B: u16 = 23;

pub const WALLPAPER_ALL_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "mp4", "webm", "mov", "m4v", "wmv", "avi", "mkv",
];

pub const WALLPAPER_ANIMATED_EXTS: &[&str] = &["gif", "mp4", "webm", "mov", "m4v", "wmv", "avi", "mkv"];

pub fn is_supported_wallpaper_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            let low = ext.to_ascii_lowercase();
            WALLPAPER_ALL_EXTS.contains(&low.as_str())
        })
}

pub fn is_video_wallpaper_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "webm" | "mov" | "m4v" | "wmv" | "avi" | "mkv"
            )
        })
}

pub fn is_gif_wallpaper_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

fn is_animated_webp_file(path: &Path) -> bool {
    if !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("webp"))
    {
        return false;
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    image::codecs::webp::WebPDecoder::new(BufReader::new(file))
        .map(|dec| dec.has_animation())
        .unwrap_or(false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WallpaperKind {
    Static,
    Gif,
    AnimatedWebp,
    Video,
}

impl WallpaperKind {
    fn is_animated(self) -> bool {
        !matches!(self, Self::Static)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirtyRect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl DirtyRect {
    fn full(w: usize, h: usize) -> Self {
        Self { x: 0, y: 0, w, h }
    }

    fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }

    fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = (self.x + self.w).max(other.x + other.w);
        let y1 = (self.y + self.h).max(other.y + other.h);
        Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

struct PendingFrame {
    full_size: [usize; 2],
    rect: DirtyRect,
    image: ColorImage,
}

struct SharedState {
    stop: AtomicBool,
    paused: AtomicBool,
    need_full_frame: AtomicBool,
    min_frame_ms: AtomicU32,
    frame_seq: AtomicU64,
    latest_frame: Mutex<Option<PendingFrame>>,
    error: Mutex<Option<String>>,
}

struct WorkerHandle {
    path: String,
    lite: bool,
    kind: WallpaperKind,
    shared: Arc<SharedState>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.latest_frame.lock().take();
        // Do not block the UI thread waiting for slow I/O; the worker checks `stop` frequently.
        let _ = self.join.take();
    }
}

/// Unified low-RAM / low-GPU wallpaper engine for static images (PNG/JPG/WebP),
/// animated GIF / WebP, and looped Windows Media Foundation video backgrounds.
#[derive(Default)]
pub struct LiveWallpaperPlayer {
    worker: Option<WorkerHandle>,
    texture: Option<TextureHandle>,
    uploaded_seq: u64,
    suspended_video_path: Option<String>,
    /// Cache classification for `.webp` paths so we don't re-open static WebP files every UI frame.
    checked_static_path: Option<String>,
    pending_error: Option<String>,
    static_cache_dir: Option<PathBuf>,
}

impl LiveWallpaperPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_cache_dir(cache_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&cache_dir);
        Self {
            static_cache_dir: Some(cache_dir),
            ..Self::default()
        }
    }

    pub fn stop(&mut self) {
        self.worker = None;
        self.texture = None;
        self.uploaded_seq = 0;
        self.suspended_video_path = None;
        self.checked_static_path = None;
    }

    /// Pauses animated wallpaper decoding without dropping the GPU texture (avoids DX12 texture
    /// recreate/staging spikes when toggling temporary overlays like Zen F11 or Mini Player).
    pub fn pause(&mut self) {
        if let Some(ref w) = self.worker {
            w.shared.paused.store(true, Ordering::Relaxed);
        }
    }

    pub fn take_error(&mut self) -> Option<String> {
        if let Some(ref w) = self.worker
            && let Some(err) = w.shared.error.lock().take()
        {
            self.pending_error = Some(err);
        }
        self.pending_error.take()
    }

    pub fn is_active(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| {
            w.kind.is_animated() && !w.shared.paused.load(Ordering::Relaxed)
        })
    }

    /// Возвращает `true`, если путь обслуживается живым анимированным плеером (GIF / анимированный WebP / видео).
    pub fn handles_path(&mut self, path: &str) -> bool {
        self.classify(path).is_some_and(WallpaperKind::is_animated)
    }

    fn classify(&mut self, path: &str) -> Option<WallpaperKind> {
        let p = Path::new(path);
        if !is_supported_wallpaper_path(p) {
            return None;
        }
        if is_gif_wallpaper_path(p) {
            return Some(WallpaperKind::Gif);
        }
        if is_video_wallpaper_path(p) {
            return Some(WallpaperKind::Video);
        }
        if p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("webp"))
        {
            if let Some(ref w) = self.worker
                && w.path == path
            {
                return Some(w.kind);
            }
            if self.checked_static_path.as_deref() == Some(path) {
                return Some(WallpaperKind::Static);
            }
            if is_animated_webp_file(p) {
                return Some(WallpaperKind::AnimatedWebp);
            }
            self.checked_static_path = Some(path.to_string());
        }
        Some(WallpaperKind::Static)
    }

    /// Backward-compatible wrapper for animated-only callers.
    pub fn frame_texture(
        &mut self,
        ctx: &Context,
        path: Option<&str>,
        paused: bool,
    ) -> Option<&TextureHandle> {
        let Some(p) = path.filter(|s| !s.trim().is_empty()) else {
            if self.worker.is_some() || self.texture.is_some() {
                self.stop();
            }
            return None;
        };
        if !self.handles_path(p) {
            if self.worker.is_some() || self.texture.is_some() {
                self.stop();
            }
            return None;
        }
        self.wallpaper_texture(ctx, Some(p), paused, true, false)
    }

    /// Loads or updates the single GPU wallpaper texture (static PNG/JPG/WebP or animated GIF/WebP/video).
    /// Reuses the existing DX12 texture & bind group in-place via `set_partial` on animation frames,
    /// eliminating per-frame GPU texture allocation churn.
    pub fn wallpaper_texture(
        &mut self,
        ctx: &Context,
        path: Option<&str>,
        paused: bool,
        focused: bool,
        lite: bool,
    ) -> Option<&TextureHandle> {
        let Some(path) = path.filter(|s| !s.trim().is_empty()) else {
            if self.worker.is_some() || self.texture.is_some() {
                self.stop();
            }
            return None;
        };

        let Some(kind) = self.classify(path) else {
            if self.worker.is_some() || self.texture.is_some() {
                self.stop();
            }
            return None;
        };

        let min_frame_ms = target_min_frame_ms(focused, lite);
        let needs_spawn = self
            .worker
            .as_ref()
            .is_none_or(|w| w.path != path || w.lite != lite || w.kind != kind);

        if kind == WallpaperKind::Video && paused {
            // Keep the uploaded frame when the window is unfocused. Dropping the worker
            // also stops the decoder and releases the FFmpeg process on Linux.
            if let Some(worker) = self.worker.take() {
                self.suspended_video_path = (worker.path == path).then(|| path.to_owned());
            }
            if self.suspended_video_path.as_deref() != Some(path) {
                self.texture = None;
            }
            return self.texture.as_ref();
        }

        if needs_spawn {
            self.suspended_video_path = None;
            self.worker = None;
            self.texture = None;
            self.uploaded_seq = 0;

            let shared = Arc::new(SharedState {
                stop: AtomicBool::new(false),
                paused: AtomicBool::new(paused),
                need_full_frame: AtomicBool::new(true),
                min_frame_ms: AtomicU32::new(min_frame_ms),
                frame_seq: AtomicU64::new(0),
                latest_frame: Mutex::new(None),
                error: Mutex::new(None),
            });
            let shared_bg = shared.clone();
            let ctx_bg = ctx.clone();
            let path_bg = PathBuf::from(path);
            let cache_dir_bg = self.static_cache_dir.clone();
            let join = std::thread::Builder::new()
                .name("rc-wallpaper".to_string())
                .spawn(move || {
                    let res = match kind {
                        WallpaperKind::Static => {
                            run_static_load(&path_bg, cache_dir_bg.as_deref(), lite, &shared_bg, &ctx_bg)
                        }
                        WallpaperKind::Gif => run_gif_loop(&path_bg, lite, &shared_bg, &ctx_bg),
                        WallpaperKind::AnimatedWebp => {
                            run_webp_loop(&path_bg, lite, &shared_bg, &ctx_bg)
                        }
                        WallpaperKind::Video => run_video_loop(&path_bg, lite, &shared_bg, &ctx_bg),
                    };
                    if let Err(err) = res
                        && !shared_bg.stop.load(Ordering::Acquire)
                    {
                        *shared_bg.error.lock() = Some(err);
                        ctx_bg.request_repaint();
                    }
                })
                .ok();
            self.worker = Some(WorkerHandle {
                path: path.to_string(),
                lite,
                kind,
                shared,
                join,
            });
        }

        if let Some(ref w) = self.worker {
            w.shared.paused.store(paused, Ordering::Relaxed);
            w.shared.min_frame_ms.store(min_frame_ms, Ordering::Relaxed);
            if let Some(err) = w.shared.error.lock().take() {
                self.pending_error = Some(err);
            }
            let seq = w.shared.frame_seq.load(Ordering::Acquire);
            if seq != self.uploaded_seq
                && let Some(pending) = w.shared.latest_frame.lock().take()
            {
                let same_size = self
                    .texture
                    .as_ref()
                    .is_some_and(|t| t.resolution() == pending.full_size);
                if same_size && let Some(ref mut tex) = self.texture {
                    // `set_partial` sets `ImageDelta::pos = Some(...)`, which makes egui-wgpu
                    // update the existing D3D12 texture and reuse its bind group in-place!
                    tex.set_partial(
                        [pending.rect.x, pending.rect.y],
                        pending.image,
                        TextureOptions::LINEAR,
                    );
                } else if pending.rect.x == 0
                    && pending.rect.y == 0
                    && pending.image.resolution() == pending.full_size
                {
                    self.texture = Some(ctx.load_texture(
                        "rc_live_wallpaper_tex",
                        pending.image,
                        TextureOptions::LINEAR,
                    ));
                } else {
                    // Texture didn't match full size yet; ask worker to send a full keyframe.
                    w.shared.need_full_frame.store(true, Ordering::Release);
                }
                self.uploaded_seq = seq;
            }
        }

        self.texture.as_ref()
    }
}

#[inline]
fn target_min_frame_ms(focused: bool, lite: bool) -> u32 {
    if !focused {
        MIN_FRAME_MS_UNFOCUSED
    } else if lite {
        MIN_FRAME_MS_LITE
    } else {
        MIN_FRAME_MS_CLASSIC
    }
}

#[inline]
fn live_max_dims(lite: bool) -> (u32, u32) {
    if lite {
        (MAX_LIVE_WIDTH_LITE, MAX_LIVE_HEIGHT_LITE)
    } else {
        (MAX_LIVE_WIDTH_CLASSIC, MAX_LIVE_HEIGHT_CLASSIC)
    }
}

#[inline]
fn static_max_dims(lite: bool) -> (u32, u32) {
    if lite {
        (MAX_STATIC_WIDTH_LITE, MAX_STATIC_HEIGHT_LITE)
    } else {
        (MAX_STATIC_WIDTH_CLASSIC, MAX_STATIC_HEIGHT_CLASSIC)
    }
}

/// Extracts `rect` from a tight RGB24 canvas into a compact `ColorImage` (opaque fast path).
fn extract_rgb_rect_to_color_image(
    rgb: &[u8],
    full_w: usize,
    full_h: usize,
    rect: DirtyRect,
) -> Option<ColorImage> {
    if full_w == 0
        || full_h == 0
        || rect.is_empty()
        || rect.x + rect.w > full_w
        || rect.y + rect.h > full_h
        || rgb.len() != full_w * full_h * 3
    {
        return None;
    }
    let mut pixels = Vec::with_capacity(rect.w * rect.h);
    let row_stride = full_w * 3;
    for y in rect.y..(rect.y + rect.h) {
        let start = y * row_stride + rect.x * 3;
        let slice = &rgb[start..start + rect.w * 3];
        for px in slice.as_chunks::<3>().0 {
            pixels.push(Color32::from_rgb(px[0], px[1], px[2]));
        }
    }
    Some(ColorImage::new([rect.w, rect.h], pixels))
}

fn publish_dirty_rgb(
    shared: &SharedState,
    ctx: &Context,
    rgb: &[u8],
    full_w: usize,
    full_h: usize,
    dirty: DirtyRect,
) {
    if full_w == 0 || full_h == 0 || rgb.len() != full_w * full_h * 3 {
        return;
    }
    let mut guard = shared.latest_frame.lock();
    let need_full = shared.need_full_frame.swap(false, Ordering::AcqRel);
    let upload_rect = if need_full {
        DirtyRect::full(full_w, full_h)
    } else if let Some(prev) = guard.as_ref()
        && prev.full_size == [full_w, full_h]
    {
        prev.rect.union(dirty)
    } else {
        dirty
    };
    if upload_rect.is_empty() {
        return;
    }
    let Some(image) = extract_rgb_rect_to_color_image(rgb, full_w, full_h, upload_rect) else {
        return;
    };
    *guard = Some(PendingFrame {
        full_size: [full_w, full_h],
        rect: upload_rect,
        image,
    });
    drop(guard);
    shared.frame_seq.fetch_add(1, Ordering::Release);
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

fn sleep_interruptible(shared: &SharedState, total: Duration) -> bool {
    let deadline = Instant::now() + total;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        if shared.paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(80));
            return !shared.stop.load(Ordering::Acquire);
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let step = (deadline - now).min(Duration::from_millis(24));
        std::thread::sleep(step);
    }
}

fn wait_while_paused(shared: &SharedState) -> bool {
    while shared.paused.load(Ordering::Relaxed) {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !shared.stop.load(Ordering::Acquire)
}

fn fit_dimensions(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (0, 0);
    }
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let dst_w = ((src_w as f64 * scale).round() as u32).clamp(1, max_w);
    let dst_h = ((src_h as f64 * scale).round() as u32).clamp(1, max_h);
    (dst_w, dst_h)
}

fn build_x_map(src_w: u32, dst_w: u32) -> Vec<usize> {
    let mut map = Vec::with_capacity(dst_w as usize);
    for dx in 0..dst_w {
        let sx = ((dx as u64 * src_w as u64) / dst_w as u64).min(src_w as u64 - 1) as usize;
        map.push(sx * 4);
    }
    map
}

/// Zero-allocation, division-free RGBA -> RGB24 downscaler with dark backdrop alpha-compositing.
fn downscale_rgba_into_rgb(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    x_map: &[usize],
    dst: &mut Vec<u8>,
) {
    let total = (dst_w as usize) * (dst_h as usize) * 3;
    dst.resize(total, 0);
    let src_row_bytes = (src_w as usize) * 4;
    let dst_row_bytes = (dst_w as usize) * 3;
    let same_size = src_w == dst_w && src_h == dst_h;

    if same_size {
        for (px_in, px_out) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst.as_chunks_mut::<3>().0.iter_mut())
        {
            let a = px_in[3];
            if a == 255 {
                px_out[0] = px_in[0];
                px_out[1] = px_in[1];
                px_out[2] = px_in[2];
            } else {
                let a16 = a as u16;
                let inv = 255 - a16;
                px_out[0] = ((px_in[0] as u16 * a16 + BG_R * inv) / 255) as u8;
                px_out[1] = ((px_in[1] as u16 * a16 + BG_G * inv) / 255) as u8;
                px_out[2] = ((px_in[2] as u16 * a16 + BG_B * inv) / 255) as u8;
            }
        }
        return;
    }

    for dy in 0..dst_h {
        let sy = ((dy as u64 * src_h as u64) / dst_h as u64).min(src_h as u64 - 1) as usize;
        let src_row = &src[sy * src_row_bytes..(sy + 1) * src_row_bytes];
        let dst_row = &mut dst[(dy as usize) * dst_row_bytes..(dy as usize + 1) * dst_row_bytes];
        for (dx, &sx_off) in x_map.iter().enumerate() {
            let d = dx * 3;
            let a = src_row[sx_off + 3];
            if a == 255 {
                dst_row[d] = src_row[sx_off];
                dst_row[d + 1] = src_row[sx_off + 1];
                dst_row[d + 2] = src_row[sx_off + 2];
            } else {
                let a16 = a as u16;
                let inv = 255 - a16;
                dst_row[d] = ((src_row[sx_off] as u16 * a16 + BG_R * inv) / 255) as u8;
                dst_row[d + 1] = ((src_row[sx_off + 1] as u16 * a16 + BG_G * inv) / 255) as u8;
                dst_row[d + 2] = ((src_row[sx_off + 2] as u16 * a16 + BG_B * inv) / 255) as u8;
            }
        }
    }
}

/// Computes the tightest bounding box where `curr` differs from `prev` (RGB24).
fn compute_dirty_rect_rgb(prev: &[u8], curr: &[u8], w: usize, h: usize) -> DirtyRect {
    if prev.len() != curr.len() || curr.len() != w * h * 3 || w == 0 || h == 0 {
        return DirtyRect::full(w, h);
    }
    let row_bytes = w * 3;
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any = false;

    for y in 0..h {
        let start = y * row_bytes;
        let pr = &prev[start..start + row_bytes];
        let cr = &curr[start..start + row_bytes];
        if pr == cr {
            continue;
        }
        any = true;
        if y < min_y {
            min_y = y;
        }
        max_y = y;
        let mut x = 0usize;
        while x < min_x && pr[x * 3..x * 3 + 3] == cr[x * 3..x * 3 + 3] {
            x += 1;
        }
        if x < min_x {
            min_x = x;
        }
        let mut rx = w;
        while rx > max_x + 1 && pr[(rx - 1) * 3..rx * 3] == cr[(rx - 1) * 3..rx * 3] {
            rx -= 1;
        }
        if rx > 0 && rx - 1 > max_x {
            max_x = rx - 1;
        }
    }

    if !any || min_x > max_x || min_y > max_y {
        DirtyRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        }
    } else {
        DirtyRect {
            x: min_x,
            y: min_y,
            w: max_x - min_x + 1,
            h: max_y - min_y + 1,
        }
    }
}

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn static_cache_path(cache_dir: &Path, src: &Path, max_w: u32, max_h: u32) -> Option<PathBuf> {
    let meta = std::fs::metadata(src).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path_hash = fnv1a_64(src.to_string_lossy().as_bytes());
    Some(cache_dir.join(format!(
        "wp_{path_hash:016x}_{}_{}_{max_w}x{max_h}.jpg",
        meta.len(),
        mtime
    )))
}

fn prune_static_cache_dir(cache_dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("jpg") {
                return None;
            }
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((mtime, p))
        })
        .collect();
    if entries.len() <= keep {
        return;
    }
    entries.sort_by_key(|(t, _)| *t);
    let to_drop = entries.len().saturating_sub(keep);
    for (_, p) in entries.into_iter().take(to_drop) {
        let _ = std::fs::remove_file(p);
    }
}

fn run_static_load(
    path: &Path,
    cache_dir: Option<&Path>,
    lite: bool,
    shared: &SharedState,
    ctx: &Context,
) -> Result<(), String> {
    if shared.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let (max_w, max_h) = static_max_dims(lite);

    // 1. Warm path: load pre-resized disk cache JPEG (~80-150 KB -> zero 4K decode spike!).
    let cached_path = cache_dir.and_then(|dir| static_cache_path(dir, path, max_w, max_h));
    if let Some(ref cp) = cached_path
        && let Ok(bytes) = std::fs::read(cp)
        && let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()
        && let Ok(img) = reader.decode()
    {
        if shared.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let rgb = img.to_rgb8();
        let (w, h) = rgb.dimensions();
        let raw = rgb.into_raw();
        publish_dirty_rgb(shared, ctx, &raw, w as usize, h as usize, DirtyRect::full(w as usize, h as usize));
        return Ok(());
    }

    // 2. Cold path: decode original with strict safety limits, resize once, persist small JPEG cache.
    let meta = std::fs::metadata(path).map_err(|e| format!("Не удалось открыть обои: {e}"))?;
    if meta.len() > MAX_STATIC_FILE_BYTES {
        return Err("Файл обоев слишком большой (> 24 МБ)".to_string());
    }
    let file = File::open(path).map_err(|e| format!("Не удалось открыть обои: {e}"))?;
    let mut reader = image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|e| format!("Не удалось определить формат обоев: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);

    let img = reader
        .decode()
        .map_err(|e| format!("Не удалось декодировать обои: {e}"))?;
    if shared.stop.load(Ordering::Acquire) {
        return Ok(());
    }

    let (dst_w, dst_h) = fit_dimensions(img.width(), img.height(), max_w, max_h);
    let resized = if dst_w != img.width() || dst_h != img.height() {
        img.resize_exact(dst_w, dst_h, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let (w, h) = rgb.dimensions();
    let raw = rgb.into_raw();

    if let Some(cp) = cached_path {
        if let Some(dir) = cache_dir {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut encoded = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 88);
        if enc
            .encode(&raw, w, h, image::ExtendedColorType::Rgb8)
            .is_ok()
        {
            let _ = std::fs::write(&cp, &encoded);
            if let Some(dir) = cache_dir {
                prune_static_cache_dir(dir, MAX_STATIC_CACHE_FILES);
            }
        }
    }

    if !shared.stop.load(Ordering::Acquire) {
        publish_dirty_rgb(
            shared,
            ctx,
            &raw,
            w as usize,
            h as usize,
            DirtyRect::full(w as usize, h as usize),
        );
    }
    Ok(())
}

fn raw_frame_delay(delay: image::Delay) -> Duration {
    let (num, den) = delay.numer_denom_ms();
    if num == 0 {
        return Duration::from_millis(66);
    }
    let ms = if den == 0 {
        66
    } else {
        (num as u64 / den as u64).clamp(10, 2000)
    };
    Duration::from_millis(ms)
}

struct CachedDeltaFrame {
    rect: DirtyRect,
    is_keyframe: bool,
    compressed: bool,
    data: Vec<u8>,
    delay: Duration,
}

#[allow(clippy::too_many_arguments)]
fn encode_delta_frame(
    prev_rgb: &[u8],
    curr_rgb: &[u8],
    full_w: usize,
    rect: DirtyRect,
    is_keyframe: bool,
    delay: Duration,
    scratch_raw: &mut Vec<u8>,
    scratch_cmp: &mut Vec<u8>,
) -> CachedDeltaFrame {
    let row_stride = full_w * 3;
    let payload_len = rect.w * rect.h * 3;
    scratch_raw.clear();
    scratch_raw.reserve(payload_len);

    if is_keyframe {
        for y in rect.y..(rect.y + rect.h) {
            let start = y * row_stride + rect.x * 3;
            scratch_raw.extend_from_slice(&curr_rgb[start..start + rect.w * 3]);
        }
    } else {
        for y in rect.y..(rect.y + rect.h) {
            let start = y * row_stride + rect.x * 3;
            let p_row = &prev_rgb[start..start + rect.w * 3];
            let c_row = &curr_rgb[start..start + rect.w * 3];
            for (&p, &c) in p_row.iter().zip(c_row.iter()) {
                scratch_raw.push(p ^ c);
            }
        }
    }

    scratch_cmp.clear();
    let cmp_ok = {
        let mut enc = DeflateEncoder::new(&mut *scratch_cmp, Compression::fast());
        enc.write_all(scratch_raw).is_ok() && enc.finish().is_ok()
    };

    if cmp_ok && scratch_cmp.len() + 16 < scratch_raw.len() {
        CachedDeltaFrame {
            rect,
            is_keyframe,
            compressed: true,
            data: scratch_cmp.clone(),
            delay,
        }
    } else {
        CachedDeltaFrame {
            rect,
            is_keyframe,
            compressed: false,
            data: scratch_raw.clone(),
            delay,
        }
    }
}

fn apply_cached_frame(
    frame: &CachedDeltaFrame,
    canvas_rgb: &mut Vec<u8>,
    full_w: usize,
    full_h: usize,
    scratch: &mut Vec<u8>,
) -> DirtyRect {
    let payload: &[u8] = if frame.compressed {
        scratch.clear();
        let mut dec = DeflateDecoder::new(frame.data.as_slice());
        if dec.read_to_end(scratch).is_err() {
            return DirtyRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            };
        }
        scratch.as_slice()
    } else {
        frame.data.as_slice()
    };

    let expected = frame.rect.w * frame.rect.h * 3;
    if payload.len() != expected {
        return DirtyRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
    }

    let row_stride = full_w * 3;
    if frame.is_keyframe {
        let dirty = if canvas_rgb.len() == payload.len() && frame.rect == DirtyRect::full(full_w, full_h) {
            compute_dirty_rect_rgb(canvas_rgb, payload, full_w, full_h)
        } else {
            frame.rect
        };
        if canvas_rgb.len() != full_w * full_h * 3 {
            canvas_rgb.resize(full_w * full_h * 3, 0);
        }
        for (i, y) in (frame.rect.y..(frame.rect.y + frame.rect.h)).enumerate() {
            let dst_start = y * row_stride + frame.rect.x * 3;
            let src_start = i * frame.rect.w * 3;
            canvas_rgb[dst_start..dst_start + frame.rect.w * 3]
                .copy_from_slice(&payload[src_start..src_start + frame.rect.w * 3]);
        }
        dirty
    } else {
        for (i, y) in (frame.rect.y..(frame.rect.y + frame.rect.h)).enumerate() {
            let dst_start = y * row_stride + frame.rect.x * 3;
            let src_start = i * frame.rect.w * 3;
            let dst_slice = &mut canvas_rgb[dst_start..dst_start + frame.rect.w * 3];
            let src_slice = &payload[src_start..src_start + frame.rect.w * 3];
            for (d, &s) in dst_slice.iter_mut().zip(src_slice.iter()) {
                *d ^= s;
            }
        }
        frame.rect
    }
}

fn run_gif_loop(path: &Path, lite: bool, shared: &SharedState, ctx: &Context) -> Result<(), String> {
    use image::{AnimationDecoder, ImageDecoder};
    run_image_anim_loop(path, lite, shared, ctx, |file| {
        let dec = image::codecs::gif::GifDecoder::new(BufReader::new(file))
            .map_err(|e| format!("Не удалось открыть GIF: {e}"))?;
        let (w, h) = dec.dimensions();
        if w == 0 || h == 0 || w > MAX_ANIM_SOURCE_DIM || h > MAX_ANIM_SOURCE_DIM {
            return Err(format!("Слишком большой размер GIF ({w}×{h})"));
        }
        Ok(dec.into_frames())
    })
}

fn run_webp_loop(
    path: &Path,
    lite: bool,
    shared: &SharedState,
    ctx: &Context,
) -> Result<(), String> {
    use image::{AnimationDecoder, ImageDecoder};
    run_image_anim_loop(path, lite, shared, ctx, |file| {
        let dec = image::codecs::webp::WebPDecoder::new(BufReader::new(file))
            .map_err(|e| format!("Не удалось открыть WebP: {e}"))?;
        let (w, h) = dec.dimensions();
        if w == 0 || h == 0 || w > MAX_ANIM_SOURCE_DIM || h > MAX_ANIM_SOURCE_DIM {
            return Err(format!("Слишком большой размер WebP ({w}×{h})"));
        }
        Ok(dec.into_frames())
    })
}

/// Phase-accumulator frame coalescer: caps high-FPS GIFs (e.g. 50-100 FPS) to `min_interval`
/// (~24 FPS Classic / ~15 FPS Lite) while keeping 30 FPS GIFs smooth (~24 FPS) and preserving
/// exact 1.0x total animation duration.
struct FrameCoalescer {
    min_interval: Duration,
    timeline: Duration,
    next_emit_at: Duration,
    last_emit_at: Duration,
    emitted_any: bool,
}

impl FrameCoalescer {
    fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            timeline: Duration::ZERO,
            next_emit_at: Duration::ZERO,
            last_emit_at: Duration::ZERO,
            emitted_any: false,
        }
    }

    /// Feeds one source frame's delay. Returns `Some(display_delay)` if this frame should be
    /// emitted, or `None` if it should be skipped (its time is folded into the surrounding cadence).
    fn step(&mut self, raw_delay: Duration) -> Option<Duration> {
        self.timeline += raw_delay;
        if !self.emitted_any {
            self.emitted_any = true;
            self.last_emit_at = self.timeline;
            self.next_emit_at = self.min_interval;
            while self.next_emit_at <= self.timeline {
                self.next_emit_at += self.min_interval;
            }
            return Some(raw_delay);
        }
        if self.timeline >= self.next_emit_at {
            let display_delay = self.timeline.saturating_sub(self.last_emit_at);
            self.last_emit_at = self.timeline;
            while self.next_emit_at <= self.timeline {
                self.next_emit_at += self.min_interval;
            }
            Some(display_delay)
        } else {
            None
        }
    }

    fn trailing_delay(&self) -> Duration {
        self.timeline.saturating_sub(self.last_emit_at)
    }
}

fn run_image_anim_loop<F>(
    path: &Path,
    lite: bool,
    shared: &SharedState,
    ctx: &Context,
    open_frames: F,
) -> Result<(), String>
where
    F: Fn(File) -> Result<image::Frames<'static>, String>,
{
    let (max_w, max_h) = live_max_dims(lite);
    let base_min_delay = Duration::from_millis(if lite {
        MIN_FRAME_MS_LITE as u64
    } else {
        MIN_FRAME_MS_CLASSIC as u64
    });

    let mut cache: Vec<CachedDeltaFrame> = Vec::new();
    let mut cache_bytes: usize = 0;
    let mut cache_complete = true;

    let mut prev_rgb: Vec<u8> = Vec::new();
    let mut curr_rgb: Vec<u8> = Vec::new();
    let mut scratch_raw: Vec<u8> = Vec::new();
    let mut scratch_cmp: Vec<u8> = Vec::new();
    let mut x_map: Vec<usize> = Vec::new();
    let mut geom: Option<(u32, u32, u32, u32)> = None;

    // Pass 1: stream frames immediately while building a compact <= 6 MiB compressed XOR-delta cache.
    {
        let file = File::open(path).map_err(|e| format!("Не удалось открыть файл фона: {e}"))?;
        let frames = open_frames(file)?;
        let mut emitted = 0usize;
        let mut coalescer = FrameCoalescer::new(base_min_delay);

        for frame_res in frames {
            if !wait_while_paused(shared) {
                return Ok(());
            }
            let frame = match frame_res {
                Ok(f) => f,
                Err(_) if emitted > 0 => break,
                Err(e) => return Err(format!("Ошибка декодирования кадра: {e}")),
            };
            let raw_delay = raw_frame_delay(frame.delay());
            let Some(step_delay) = coalescer.step(raw_delay) else {
                continue;
            };

            let buf = frame.into_buffer();
            let (src_w, src_h) = (buf.width(), buf.height());
            let (dst_w, dst_h) = match geom {
                Some((sw, sh, dw, dh)) if sw == src_w && sh == src_h => (dw, dh),
                _ => {
                    let (dw, dh) = fit_dimensions(src_w, src_h, max_w, max_h);
                    if dw == 0 || dh == 0 {
                        continue;
                    }
                    x_map = build_x_map(src_w, dw);
                    geom = Some((src_w, src_h, dw, dh));
                    if emitted > 0 {
                        cache_complete = false;
                        cache.clear();
                        cache.shrink_to_fit();
                        prev_rgb.clear();
                    }
                    (dw, dh)
                }
            };

            downscale_rgba_into_rgb(buf.as_raw(), src_w, src_h, dst_w, dst_h, &x_map, &mut curr_rgb);
            drop(buf);

            let (fw, fh) = (dst_w as usize, dst_h as usize);
            let is_keyframe = emitted == 0 || prev_rgb.len() != curr_rgb.len();
            let dirty = if is_keyframe {
                DirtyRect::full(fw, fh)
            } else {
                compute_dirty_rect_rgb(&prev_rgb, &curr_rgb, fw, fh)
            };

            if !is_keyframe && dirty.is_empty() {
                if cache_complete
                    && let Some(last) = cache.last_mut()
                {
                    last.delay += step_delay;
                }
                if !sleep_interruptible(shared, step_delay) {
                    return Ok(());
                }
                continue;
            }

            if cache_complete {
                let encoded = encode_delta_frame(
                    &prev_rgb,
                    &curr_rgb,
                    fw,
                    dirty,
                    is_keyframe,
                    step_delay,
                    &mut scratch_raw,
                    &mut scratch_cmp,
                );
                let frame_cost = encoded.data.len() + std::mem::size_of::<CachedDeltaFrame>();
                if cache.len() < MAX_RAM_FRAMES
                    && cache_bytes.saturating_add(frame_cost) <= MAX_RAM_CACHE_BYTES
                {
                    cache_bytes += frame_cost;
                    cache.push(encoded);
                } else {
                    cache_complete = false;
                    cache.clear();
                    cache.shrink_to_fit();
                }
            }

            publish_dirty_rgb(shared, ctx, &curr_rgb, fw, fh, dirty);
            std::mem::swap(&mut prev_rgb, &mut curr_rgb);
            emitted += 1;

            if !sleep_interruptible(shared, step_delay) {
                return Ok(());
            }
        }

        if emitted == 0 {
            return Err("Файл анимации не содержит кадров".to_string());
        }
        let trailing = coalescer.trailing_delay();
        if !trailing.is_zero() {
            if cache_complete
                && let Some(last) = cache.last_mut()
            {
                last.delay += trailing;
            }
            if !sleep_interruptible(shared, trailing) {
                return Ok(());
            }
        }
        if emitted == 1 {
            // Single-frame GIF: already uploaded, exit worker cleanly (0% CPU).
            return Ok(());
        }
    }

    // Release temporary encode buffers before entering playback loop.
    drop(scratch_cmp);

    // Pass 2a: Ultra-lean compressed delta-frame loop (<= 6 MiB cache + single reusable RGB canvas).
    if cache_complete && !cache.is_empty() {
        let Some((_, _, dst_w, dst_h)) = geom else {
            return Ok(());
        };
        let (fw, fh) = (dst_w as usize, dst_h as usize);
        // `prev_rgb` currently holds the last displayed frame from Pass 1.
        drop(curr_rgb);
        scratch_raw.clear();
        scratch_raw.shrink_to_fit();

        let mut idx = 0usize;
        while !shared.stop.load(Ordering::Acquire) {
            if !wait_while_paused(shared) {
                return Ok(());
            }
            let min_wait = Duration::from_millis(shared.min_frame_ms.load(Ordering::Relaxed) as u64);
            let mut accum_delay = Duration::ZERO;
            let mut accum_dirty = DirtyRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            };

            // Advance one or more cached delta frames until reaching `min_wait` (e.g. 160ms unfocused),
            // preserving exact 1.0x speed while cutting GPU uploads & UI repaints to ~6 FPS!
            loop {
                let f = &cache[idx];
                let d = apply_cached_frame(f, &mut prev_rgb, fw, fh, &mut scratch_raw);
                accum_dirty = accum_dirty.union(d);
                accum_delay += f.delay;
                idx = (idx + 1) % cache.len();
                if accum_delay >= min_wait || idx == 0 {
                    break;
                }
            }

            if !accum_dirty.is_empty() || shared.need_full_frame.load(Ordering::Relaxed) {
                publish_dirty_rgb(shared, ctx, &prev_rgb, fw, fh, accum_dirty);
            }
            if !sleep_interruptible(shared, accum_delay) {
                return Ok(());
            }
        }
        return Ok(());
    }

    // Pass 2b: Streaming loop for huge animations (> 6 MiB even after delta-deflate).
    // Uses only ~2.5 MiB working memory, zero per-frame RGB allocations, and dynamic FPS skipping.
    drop(scratch_raw);
    while !shared.stop.load(Ordering::Acquire) {
        let file = File::open(path).map_err(|e| format!("Не удалось переоткрыть фон: {e}"))?;
        let frames = open_frames(file)?;
        let mut pending_delay = Duration::ZERO;

        for frame_res in frames {
            if !wait_while_paused(shared) {
                return Ok(());
            }
            let Ok(frame) = frame_res else {
                break;
            };
            let raw_delay = raw_frame_delay(frame.delay());
            pending_delay += raw_delay;
            let min_wait = Duration::from_millis(shared.min_frame_ms.load(Ordering::Relaxed) as u64);
            if pending_delay < min_wait {
                continue;
            }
            let step_delay = pending_delay;
            pending_delay = Duration::ZERO;

            let buf = frame.into_buffer();
            let (src_w, src_h) = (buf.width(), buf.height());
            let (dst_w, dst_h) = match geom {
                Some((sw, sh, dw, dh)) if sw == src_w && sh == src_h => (dw, dh),
                _ => {
                    let (dw, dh) = fit_dimensions(src_w, src_h, max_w, max_h);
                    if dw == 0 || dh == 0 {
                        continue;
                    }
                    x_map = build_x_map(src_w, dw);
                    geom = Some((src_w, src_h, dw, dh));
                    prev_rgb.clear();
                    (dw, dh)
                }
            };
            downscale_rgba_into_rgb(buf.as_raw(), src_w, src_h, dst_w, dst_h, &x_map, &mut curr_rgb);
            drop(buf);

            let (fw, fh) = (dst_w as usize, dst_h as usize);
            let dirty = if prev_rgb.len() != curr_rgb.len() {
                DirtyRect::full(fw, fh)
            } else {
                compute_dirty_rect_rgb(&prev_rgb, &curr_rgb, fw, fh)
            };
            if !dirty.is_empty() || shared.need_full_frame.load(Ordering::Relaxed) {
                publish_dirty_rgb(shared, ctx, &curr_rgb, fw, fh, dirty);
                std::mem::swap(&mut prev_rgb, &mut curr_rgb);
            }
            if !sleep_interruptible(shared, step_delay) {
                return Ok(());
            }
        }
        if !pending_delay.is_zero() && !sleep_interruptible(shared, pending_delay) {
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_video_loop(
    path: &Path,
    lite: bool,
    shared: &SharedState,
    ctx: &Context,
) -> Result<(), String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let (max_w, max_h) = live_max_dims(lite);
    let max_fps: u32 = if lite { 12 } else { 18 };
    let input_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());

    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate",
            "-of",
            "json",
        ])
        .arg(&input_path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| {
            "Для живых видео-обоев установите ffmpeg (Arch: sudo pacman -S ffmpeg, Debian/Kali/Ubuntu: sudo apt install ffmpeg)".to_string()
        })?;
    if !probe.status.success() {
        return Err("ffprobe не смог прочитать видеофайл".to_string());
    }
    let meta: serde_json::Value = serde_json::from_slice(&probe.stdout)
        .map_err(|e| format!("Некорректный ответ ffprobe: {e}"))?;
    let stream = meta["streams"]
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or_else(|| "Видеопоток не найден".to_string())?;
    let src_w = stream["width"].as_u64().unwrap_or(0) as u32;
    let src_h = stream["height"].as_u64().unwrap_or(0) as u32;
    if src_w == 0 || src_h == 0 {
        return Err("Некорректные размеры видео".to_string());
    }
    let (dst_w_raw, dst_h_raw) = fit_dimensions(src_w, src_h, max_w, max_h);
    let dst_w = (dst_w_raw & !1).max(2);
    let dst_h = (dst_h_raw & !1).max(2);

    let src_fps = stream["r_frame_rate"]
        .as_str()
        .and_then(|s| {
            let (n, d) = s.split_once('/')?;
            let num: f64 = n.parse().ok()?;
            let den: f64 = d.parse().ok()?;
            (den > 0.0 && num > 0.0).then_some(num / den)
        })
        .unwrap_or(30.0)
        .clamp(1.0, max_fps as f64);
    let frame_period = Duration::from_secs_f64(1.0 / src_fps);
    let frame_bytes = (dst_w as usize) * (dst_h as usize) * 3;
    let filter = format!("scale={dst_w}:{dst_h},fps={src_fps:.2}");

    let spawn_ffmpeg = |hwaccel: bool| -> Result<ChildGuard, String> {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-stream_loop", "-1"]);
        if hwaccel {
            cmd.args(["-hwaccel", "auto"]);
        }
        cmd.arg("-i")
            .arg(&input_path)
            .args([
                "-an",
                "-sn",
                "-dn",
                "-vf",
                &filter,
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let parent_pid = std::process::id() as libc::pid_t;
        unsafe {
            cmd.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong);
                if libc::getppid() != parent_pid {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
        cmd.spawn()
            .map(ChildGuard)
            .map_err(|e| format!("Не удалось запустить ffmpeg: {e}"))
    };

    let mut curr_rgb = vec![0u8; frame_bytes];
    let mut prev_rgb = Vec::<u8>::new();
    let (fw, fh) = (dst_w as usize, dst_h as usize);

    for use_hw in [true, false] {
        let mut guard = spawn_ffmpeg(use_hw)?;
        let Some(mut stdout) = guard.0.stdout.take() else {
            return Err("Не удалось открыть stdout ffmpeg".to_string());
        };
        let mut got_any_frame = false;
        while !shared.stop.load(Ordering::Acquire) {
            if !wait_while_paused(shared) {
                return Ok(());
            }
            if stdout.read_exact(&mut curr_rgb).is_err() {
                break;
            }
            got_any_frame = true;
            let dirty = if prev_rgb.len() != curr_rgb.len() {
                DirtyRect::full(fw, fh)
            } else {
                compute_dirty_rect_rgb(&prev_rgb, &curr_rgb, fw, fh)
            };
            if !dirty.is_empty() || shared.need_full_frame.load(Ordering::Relaxed) {
                publish_dirty_rgb(shared, ctx, &curr_rgb, fw, fh, dirty);
                std::mem::swap(&mut prev_rgb, &mut curr_rgb);
                if curr_rgb.len() != frame_bytes {
                    curr_rgb.resize(frame_bytes, 0);
                }
            }
            let min_wait = Duration::from_millis(shared.min_frame_ms.load(Ordering::Relaxed) as u64);
            let delay = frame_period.max(min_wait);
            if !sleep_interruptible(shared, delay) {
                return Ok(());
            }
        }
        if got_any_frame || shared.stop.load(Ordering::Acquire) {
            return Ok(());
        }
    }
    Err("ffmpeg не смог декодировать видео-обои".to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn run_video_loop(
    _path: &Path,
    _lite: bool,
    _shared: &SharedState,
    _ctx: &Context,
) -> Result<(), String> {
    Err("Видеофон не поддерживается на этой платформе".to_string())
}

#[cfg(target_os = "windows")]
fn run_video_loop(
    path: &Path,
    lite: bool,
    shared: &SharedState,
    ctx: &Context,
) -> Result<(), String> {
    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, IMFMediaType, IMFSourceReader, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
        MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION, MFCreateAttributes, MFCreateMediaType,
        MFCreateSourceReaderFromURL, MFMediaType_Video, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup,
        MFVideoFormat_RGB32,
    };
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::Variant::VT_I8;
    use windows::core::{GUID, HSTRING};

    struct ComMfGuard {
        com_ok: bool,
        mf_ok: bool,
    }
    impl Drop for ComMfGuard {
        fn drop(&mut self) {
            unsafe {
                if self.mf_ok {
                    let _ = MFShutdown();
                }
                if self.com_ok {
                    CoUninitialize();
                }
            }
        }
    }

    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let com_ok = com_hr.is_ok();
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }
        .map_err(|e| format!("Windows Media Foundation недоступен: {e}"))?;
    let _guard = ComMfGuard {
        com_ok,
        mf_ok: true,
    };

    let open_reader = || -> Result<(IMFSourceReader, u32, u32, i32), String> {
        let mut attrs_opt: Option<IMFAttributes> = None;
        unsafe { MFCreateAttributes(&mut attrs_opt, 1) }
            .map_err(|e| format!("MFCreateAttributes: {e}"))?;
        let attrs = attrs_opt.ok_or_else(|| "Не удалось создать MF attributes".to_string())?;
        unsafe { attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) }
            .map_err(|e| format!("MF video processing attr: {e}"))?;

        let url = HSTRING::from(path.as_os_str());
        let reader = unsafe { MFCreateSourceReaderFromURL(&url, &attrs) }.map_err(|e| {
            format!(
                "Не удалось открыть видеофон (проверь формат MP4/WMV/MOV или кодек Windows): {e}"
            )
        })?;

        let all_streams = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
        let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        unsafe {
            let _ = reader.SetStreamSelection(all_streams, false);
            reader
                .SetStreamSelection(first_video, true)
                .map_err(|e| format!("В файле не найдена видеодорожка: {e}"))?;

            let req_type: IMFMediaType =
                MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
            req_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| format!("SetGUID major: {e}"))?;
            req_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
                .map_err(|e| format!("SetGUID RGB32: {e}"))?;
            reader
                .SetCurrentMediaType(first_video, None, &req_type)
                .map_err(|e| format!("Не удалось декодировать видео в RGB32: {e}"))?;
        }

        let (w, h, stride) = query_video_geometry(&reader)?;
        Ok((reader, w, h, stride))
    };

    let (max_w, max_h) = live_max_dims(lite);
    let (mut reader, mut src_w, mut src_h, mut stride) = open_reader()?;
    let (mut dst_w, mut dst_h) = fit_dimensions(src_w, src_h, max_w, max_h);
    let mut x_map = build_x_map(src_w, dst_w.max(1));
    let mut prev_rgb: Vec<u8> = Vec::new();
    let mut curr_rgb: Vec<u8> = Vec::new();
    let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    let mut anchor_wall: Option<Instant> = None;
    let mut anchor_pts_100ns: i64 = 0;
    let mut last_pts_100ns: Option<i64> = None;
    let mut last_publish_at: Option<Instant> = None;
    let mut frames_in_loop: u64 = 0;

    while !shared.stop.load(Ordering::Acquire) {
        if shared.paused.load(Ordering::Relaxed) {
            if !wait_while_paused(shared) {
                break;
            }
            anchor_wall = None;
            continue;
        }

        let mut flags: u32 = 0;
        let mut timestamp_100ns: i64 = 0;
        let mut sample_opt = None;
        let read_res = unsafe {
            reader.ReadSample(
                first_video,
                0,
                None,
                Some(&mut flags),
                Some(&mut timestamp_100ns),
                Some(&mut sample_opt),
            )
        };
        if read_res.is_err() {
            if frames_in_loop == 0 {
                return Err("Не удалось прочитать кадры видеофона".to_string());
            }
            match open_reader() {
                Ok((r, w, h, st)) => {
                    reader = r;
                    src_w = w;
                    src_h = h;
                    stride = st;
                    let (dw, dh) = fit_dimensions(src_w, src_h, max_w, max_h);
                    dst_w = dw;
                    dst_h = dh;
                    x_map = build_x_map(src_w, dst_w.max(1));
                    prev_rgb.clear();
                    anchor_wall = None;
                    last_pts_100ns = None;
                    frames_in_loop = 0;
                    continue;
                }
                Err(e) => return Err(e),
            }
        }

        if (flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0
            && let Ok((w, h, st)) = query_video_geometry(&reader)
        {
            src_w = w;
            src_h = h;
            stride = st;
            let (dw, dh) = fit_dimensions(src_w, src_h, max_w, max_h);
            dst_w = dw;
            dst_h = dh;
            x_map = build_x_map(src_w, dst_w.max(1));
            prev_rgb.clear();
        }

        if (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
            if frames_in_loop == 0 {
                return Err("Видеофайл не содержит видеокадров".to_string());
            }
            let mut zero = PROPVARIANT::default();
            unsafe {
                (*zero.Anonymous.Anonymous).vt = VT_I8;
                (*zero.Anonymous.Anonymous).Anonymous.hVal = 0;
            }
            let seek_ok = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &zero) }.is_ok();
            if !seek_ok {
                let (r, w, h, st) = open_reader()?;
                reader = r;
                src_w = w;
                src_h = h;
                stride = st;
                let (dw, dh) = fit_dimensions(src_w, src_h, max_w, max_h);
                dst_w = dw;
                dst_h = dh;
                x_map = build_x_map(src_w, dst_w.max(1));
                prev_rgb.clear();
            }
            anchor_wall = None;
            last_pts_100ns = None;
            frames_in_loop = 0;
            continue;
        }

        let Some(sample) = sample_opt else {
            continue;
        };

        // Accurate wall-clock frame pacing BEFORE buffer lock/conversion so dropped frames cost zero CPU!
        if let Some(wall0) = anchor_wall {
            let delta_100ns = timestamp_100ns.saturating_sub(anchor_pts_100ns);
            if delta_100ns > 0 {
                let target = wall0 + Duration::from_nanos((delta_100ns as u64).saturating_mul(100));
                let now = Instant::now();
                if target > now {
                    let wait = (target - now).min(Duration::from_millis(250));
                    if !sleep_interruptible(shared, wait) {
                        break;
                    }
                }
            } else if let Some(prev) = last_pts_100ns
                && timestamp_100ns <= prev
                && !sleep_interruptible(shared, Duration::from_millis(33))
            {
                break;
            }
        } else {
            anchor_wall = Some(Instant::now());
            anchor_pts_100ns = timestamp_100ns;
        }
        last_pts_100ns = Some(timestamp_100ns);
        frames_in_loop += 1;

        // Dynamic FPS cap (24 FPS Classic, 15 FPS Lite, 6 FPS unfocused): skip intermediate samples
        // before locking/converting pixels so 60 FPS videos drop ~60-90% of CPU & GPU overhead!
        let min_wait = Duration::from_millis(shared.min_frame_ms.load(Ordering::Relaxed) as u64);
        if let Some(last_pub) = last_publish_at
            && last_pub.elapsed() < min_wait
            && !shared.need_full_frame.load(Ordering::Relaxed)
        {
            continue;
        }

        let Ok(buffer) = (unsafe { sample.ConvertToContiguousBuffer() }) else {
            continue;
        };
        let mut ptr = std::ptr::null_mut();
        let mut cur_len: u32 = 0;
        if unsafe { buffer.Lock(&mut ptr, None, Some(&mut cur_len)) }.is_err() || ptr.is_null() {
            continue;
        }
        let ok = {
            let raw = unsafe { std::slice::from_raw_parts(ptr as *const u8, cur_len as usize) };
            bgrx_to_scaled_rgb_into(raw, src_w, src_h, stride, dst_w, dst_h, &x_map, &mut curr_rgb)
        };
        unsafe {
            let _ = buffer.Unlock();
        }

        if !ok {
            continue;
        }

        let (fw, fh) = (dst_w as usize, dst_h as usize);
        let dirty = if prev_rgb.len() != curr_rgb.len() {
            DirtyRect::full(fw, fh)
        } else {
            compute_dirty_rect_rgb(&prev_rgb, &curr_rgb, fw, fh)
        };
        if !dirty.is_empty() || shared.need_full_frame.load(Ordering::Relaxed) {
            publish_dirty_rgb(shared, ctx, &curr_rgb, fw, fh, dirty);
            std::mem::swap(&mut prev_rgb, &mut curr_rgb);
        }
        last_publish_at = Some(Instant::now());
    }

    Ok(())
}

#[cfg(target_os = "windows")]
fn query_video_geometry(
    reader: &windows::Win32::Media::MediaFoundation::IMFSourceReader,
) -> Result<(u32, u32, i32), String> {
    use windows::Win32::Media::MediaFoundation::{
        MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    };
    let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let cur = unsafe { reader.GetCurrentMediaType(first_video) }
        .map_err(|e| format!("GetCurrentMediaType: {e}"))?;
    let packed = unsafe { cur.GetUINT64(&MF_MT_FRAME_SIZE) }
        .map_err(|e| format!("MF_MT_FRAME_SIZE: {e}"))?;
    let w = (packed >> 32) as u32;
    let h = (packed & 0xFFFF_FFFF) as u32;
    if w == 0 || h == 0 {
        return Err("Нулевой размер кадра видео".to_string());
    }
    let stride = unsafe { cur.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
        .map(|v| v as i32)
        .unwrap_or((w * 4) as i32);
    Ok((w, h, stride))
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn bgrx_to_scaled_rgb_into(
    raw: &[u8],
    src_w: u32,
    src_h: u32,
    stride: i32,
    dst_w: u32,
    dst_h: u32,
    x_map: &[usize],
    out: &mut Vec<u8>,
) -> bool {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 || x_map.len() != dst_w as usize {
        return false;
    }
    let row_bytes = stride.unsigned_abs() as usize;
    let min_row = (src_w as usize).saturating_mul(4);
    if row_bytes < min_row {
        return false;
    }
    let needed = row_bytes.saturating_mul(src_h as usize);
    if raw.len() < needed {
        return false;
    }
    let bottom_up = stride < 0;
    let dst_row_bytes = (dst_w as usize) * 3;
    out.resize((dst_h as usize) * dst_row_bytes, 0);

    for dy in 0..dst_h {
        let sy_top = ((dy as u64 * src_h as u64) / dst_h as u64).min(src_h as u64 - 1) as usize;
        let sy = if bottom_up {
            (src_h as usize - 1).saturating_sub(sy_top)
        } else {
            sy_top
        };
        let src_row = &raw[sy * row_bytes..sy * row_bytes + row_bytes];
        let dst_row = &mut out[(dy as usize) * dst_row_bytes..(dy as usize + 1) * dst_row_bytes];
        for (dx, &sx_off) in x_map.iter().enumerate() {
            let d = dx * 3;
            dst_row[d] = src_row[sx_off + 2]; // R
            dst_row[d + 1] = src_row[sx_off + 1]; // G
            dst_row[d + 2] = src_row[sx_off]; // B
        }
    }
    true
}

/// Converts Windows Media Foundation `MFVideoFormat_RGB32` (BGRX, positive or negative stride)
/// into tight RGBA, scaling down proportionally to at most `MAX_LIVE_WIDTH_CLASSIC × MAX_LIVE_HEIGHT_CLASSIC`.
#[cfg(test)]
fn bgrx_to_scaled_rgba(
    raw: &[u8],
    src_w: u32,
    src_h: u32,
    stride: i32,
) -> Option<(u32, u32, Vec<u8>)> {
    let (dst_w, dst_h) = fit_dimensions(src_w, src_h, MAX_LIVE_WIDTH_CLASSIC, MAX_LIVE_HEIGHT_CLASSIC);
    if dst_w == 0 || dst_h == 0 {
        return None;
    }
    let x_map = build_x_map(src_w, dst_w);
    let mut rgb = Vec::new();
    if !bgrx_to_scaled_rgb_into(raw, src_w, src_h, stride, dst_w, dst_h, &x_map, &mut rgb) {
        return None;
    }
    let mut rgba = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
    for px in rgb.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    Some((dst_w, dst_h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_gif_video_and_image_wallpaper_extensions() {
        assert!(is_supported_wallpaper_path(Path::new("loop.mp4")));
        assert!(is_supported_wallpaper_path(Path::new("anim.GIF")));
        assert!(is_supported_wallpaper_path(Path::new("clip.webm")));
        assert!(is_supported_wallpaper_path(Path::new("photo.png")));
        assert!(!is_supported_wallpaper_path(Path::new("notes.txt")));
        assert!(is_video_wallpaper_path(Path::new("bg.MP4")));
        assert!(is_gif_wallpaper_path(Path::new("bg.gif")));
        assert!(!is_video_wallpaper_path(Path::new("bg.gif")));
    }

    #[test]
    fn bgrx_converter_handles_top_down_and_bottom_up_strides() {
        // 2x2 image: top-left red (BGRX: 0,0,255,0), bottom-right blue (BGRX: 255,0,0,0)
        let top_down = [
            0, 0, 255, 0, 0, 255, 0, 0, // row 0: red, green
            255, 255, 255, 0, 255, 0, 0, 0, // row 1: white, blue
        ];
        let (w, h, rgba) = bgrx_to_scaled_rgba(&top_down, 2, 2, 8).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]); // red
        assert_eq!(&rgba[12..16], &[0, 0, 255, 255]); // blue

        // Bottom-up stride (-8): row 0 in buffer is bottom row
        let (_, _, rgba_bu) = bgrx_to_scaled_rgba(&top_down, 2, 2, -8).unwrap();
        assert_eq!(&rgba_bu[0..4], &[255, 255, 255, 255]); // row 1 moved to top-left
        assert_eq!(&rgba_bu[8..12], &[255, 0, 0, 255]); // row 0 moved to bottom-left
    }

    #[test]
    fn fit_dimensions_preserves_aspect_and_caps_at_720p() {
        assert_eq!(fit_dimensions(3840, 2160, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(640, 360, 1280, 720), (640, 360));
        assert_eq!(fit_dimensions(1080, 1920, 1280, 720), (405, 720));
    }

    #[test]
    fn dirty_rect_and_delta_roundtrip_are_bit_exact_and_compact() {
        let (w, h) = (64usize, 48usize);
        let mut frame0 = vec![20u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 3;
                frame0[i] = (x * 3) as u8;
                frame0[i + 1] = (y * 4) as u8;
                frame0[i + 2] = 90;
            }
        }
        // Mutate only a small 10x8 sub-region in frame1
        let mut frame1 = frame0.clone();
        for y in 12..20 {
            for x in 18..28 {
                let i = (y * w + x) * 3;
                frame1[i] = 240;
                frame1[i + 1] = 100;
                frame1[i + 2] = 40;
            }
        }

        let dirty = compute_dirty_rect_rgb(&frame0, &frame1, w, h);
        assert_eq!(
            dirty,
            DirtyRect {
                x: 18,
                y: 12,
                w: 10,
                h: 8
            }
        );
        // Identical frames yield empty dirty rect
        assert!(compute_dirty_rect_rgb(&frame1, &frame1, w, h).is_empty());

        let mut s_raw = Vec::new();
        let mut s_cmp = Vec::new();
        let key = encode_delta_frame(
            &[],
            &frame0,
            w,
            DirtyRect::full(w, h),
            true,
            Duration::from_millis(42),
            &mut s_raw,
            &mut s_cmp,
        );
        let delta = encode_delta_frame(
            &frame0,
            &frame1,
            w,
            dirty,
            false,
            Duration::from_millis(42),
            &mut s_raw,
            &mut s_cmp,
        );
        assert!(
            delta.data.len() < frame1.len() / 10,
            "delta frame should be tiny: {} vs raw {}",
            delta.data.len(),
            frame1.len()
        );

        // Apply keyframe then delta onto a fresh canvas and verify bit-exact reconstruction
        let mut canvas = Vec::new();
        let mut scratch = Vec::new();
        let d0 = apply_cached_frame(&key, &mut canvas, w, h, &mut scratch);
        assert_eq!(d0, DirtyRect::full(w, h));
        assert_eq!(canvas, frame0);

        let d1 = apply_cached_frame(&delta, &mut canvas, w, h, &mut scratch);
        assert_eq!(d1, dirty);
        assert_eq!(canvas, frame1);

        // Looping back to keyframe detects only the mutated region as dirty!
        let d_loop = apply_cached_frame(&key, &mut canvas, w, h, &mut scratch);
        assert_eq!(d_loop, dirty);
        assert_eq!(canvas, frame0);
    }

    #[test]
    fn dirty_rect_union_combines_overlapping_and_disjoint_regions() {
        let empty = DirtyRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        let a = DirtyRect {
            x: 10,
            y: 20,
            w: 15,
            h: 10,
        };
        let b = DirtyRect {
            x: 40,
            y: 5,
            w: 10,
            h: 20,
        };
        assert_eq!(empty.union(a), a);
        assert_eq!(a.union(empty), a);
        assert_eq!(
            a.union(b),
            DirtyRect {
                x: 10,
                y: 5,
                w: 40,
                h: 25
            }
        );
    }

    #[test]
    fn static_wallpaper_load_resizes_and_writes_bounded_disk_cache() {
        let tmp = std::env::temp_dir().join(format!(
            "rustsound-wp-static-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cache_dir = tmp.join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();

        // Create a 2000x1200 test PNG
        let src_path = tmp.join("big.png");
        let img = image::RgbImage::from_fn(2000, 1200, |x, y| {
            image::Rgb([(x & 255) as u8, (y & 255) as u8, 128])
        });
        img.save(&src_path).unwrap();

        let ctx = egui::Context::default();
        let shared = Arc::new(SharedState {
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            need_full_frame: AtomicBool::new(true),
            min_frame_ms: AtomicU32::new(42),
            frame_seq: AtomicU64::new(0),
            latest_frame: Mutex::new(None),
            error: Mutex::new(None),
        });

        run_static_load(&src_path, Some(&cache_dir), false, &shared, &ctx).unwrap();
        let first = shared.latest_frame.lock().take().unwrap();
        assert_eq!(first.full_size, [960, 576]);
        assert_eq!(first.image.resolution(), [960, 576]);

        // Verify disk cache JPEG was written
        let cached_files: Vec<_> = std::fs::read_dir(&cache_dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(cached_files.len(), 1);

        // Warm load from disk cache produces same dimensions without full-res decode
        shared.need_full_frame.store(true, Ordering::Release);
        run_static_load(&src_path, Some(&cache_dir), false, &shared, &ctx).unwrap();
        let second = shared.latest_frame.lock().take().unwrap();
        assert_eq!(second.full_size, [960, 576]);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn frame_pacing_throttles_lite_and_unfocused_windows() {
        assert_eq!(target_min_frame_ms(true, false), MIN_FRAME_MS_CLASSIC);
        assert_eq!(target_min_frame_ms(true, true), MIN_FRAME_MS_LITE);
        assert_eq!(target_min_frame_ms(false, false), MIN_FRAME_MS_UNFOCUSED);
        assert_eq!(target_min_frame_ms(false, true), MIN_FRAME_MS_UNFOCUSED);
    }

    #[test]
    fn frame_coalescer_caps_fps_without_slowing_down_playback() {
        // 50 FPS GIF (100 frames x 20ms = 2000ms) capped at 42ms (~24 FPS)
        let mut c50 = FrameCoalescer::new(Duration::from_millis(42));
        let mut emitted50 = 0usize;
        let mut total50 = Duration::ZERO;
        for _ in 0..100 {
            if let Some(d) = c50.step(Duration::from_millis(20)) {
                emitted50 += 1;
                total50 += d;
            }
        }
        total50 += c50.trailing_delay();
        assert!(
            (40..=55).contains(&emitted50),
            "expected ~48 emitted frames for 50fps->24fps, got {emitted50}"
        );
        assert_eq!(total50, Duration::from_millis(2000));

        // 30 FPS GIF (60 frames x 33ms = 1980ms) stays smooth (~45-50 frames, NOT 30 frames / 15fps!)
        let mut c30 = FrameCoalescer::new(Duration::from_millis(42));
        let mut emitted30 = 0usize;
        let mut total30 = Duration::ZERO;
        for _ in 0..60 {
            if let Some(d) = c30.step(Duration::from_millis(33)) {
                emitted30 += 1;
                total30 += d;
            }
        }
        total30 += c30.trailing_delay();
        assert!(
            (42..=52).contains(&emitted30),
            "expected ~47 emitted frames for 30fps->24fps, got {emitted30}"
        );
        assert_eq!(total30, Duration::from_millis(1980));

        // 10 FPS GIF (20 frames x 100ms = 2000ms) drops zero frames
        let mut c10 = FrameCoalescer::new(Duration::from_millis(42));
        let mut emitted10 = 0usize;
        let mut total10 = Duration::ZERO;
        for _ in 0..20 {
            if let Some(d) = c10.step(Duration::from_millis(100)) {
                emitted10 += 1;
                total10 += d;
            }
        }
        total10 += c10.trailing_delay();
        assert_eq!(emitted10, 20);
        assert_eq!(total10, Duration::from_millis(2000));
    }

    #[test]
    fn gif_loop_downscales_and_emits_partial_dirty_frames_within_ram_cap() {
        let tmp = std::env::temp_dir().join(format!(
            "rustsound-wp-gif-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let gif_path = tmp.join("anim.gif");

        // Build a real 1000x600 10-frame animated GIF where only a 40x40 square moves
        {
            let file = File::create(&gif_path).unwrap();
            let mut enc = image::codecs::gif::GifEncoder::new(file);
            for f in 0..10u32 {
                let mut img = image::RgbaImage::from_pixel(1000, 600, image::Rgba([20, 30, 45, 255]));
                let ox = 100 + f * 30;
                for y in 200..240 {
                    for x in ox..(ox + 40) {
                        img.put_pixel(x, y, image::Rgba([255, 85, 0, 255]));
                    }
                }
                let frame = image::Frame::from_parts(
                    img,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(40, 1),
                );
                enc.encode_frame(frame).unwrap();
            }
        }

        let ctx = egui::Context::default();
        let shared = Arc::new(SharedState {
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            need_full_frame: AtomicBool::new(true),
            min_frame_ms: AtomicU32::new(MIN_FRAME_MS_CLASSIC),
            frame_seq: AtomicU64::new(0),
            latest_frame: Mutex::new(None),
            error: Mutex::new(None),
        });
        let shared_bg = shared.clone();
        let ctx_bg = ctx.clone();
        let path_bg = gif_path.clone();
        let handle = std::thread::spawn(move || {
            run_gif_loop(&path_bg, false, &shared_bg, &ctx_bg).unwrap();
        });

        let mut saw_full = false;
        let mut saw_partial = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !(saw_full && saw_partial) {
            if let Some(pending) = shared.latest_frame.lock().take() {
                assert_eq!(pending.full_size, [720, 432]);
                if pending.rect == DirtyRect::full(720, 432) {
                    saw_full = true;
                } else if pending.rect.w < 720 && pending.rect.h < 432 && !pending.rect.is_empty() {
                    saw_partial = true;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        shared.stop.store(true, Ordering::Release);
        handle.join().unwrap();
        assert!(saw_full, "first GIF frame must be full keyframe");
        assert!(
            saw_partial,
            "subsequent GIF frames with localized motion must emit compact partial dirty rects"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
