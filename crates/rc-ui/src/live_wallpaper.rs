use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use parking_lot::Mutex;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const MAX_LIVE_WIDTH: u32 = 1280;
const MAX_LIVE_HEIGHT: u32 = 720;
const MAX_RAM_FRAME_BYTES: usize = 48 * 1024 * 1024;
const MAX_RAM_FRAMES: usize = 240;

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
enum LiveKind {
    Gif,
    AnimatedWebp,
    Video,
}

struct SharedState {
    stop: AtomicBool,
    paused: AtomicBool,
    frame_seq: AtomicU64,
    latest_frame: Mutex<Option<ColorImage>>,
    error: Mutex<Option<String>>,
}

struct WorkerHandle {
    path: String,
    shared: Arc<SharedState>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        // Do not block the UI thread waiting for slow I/O; let the worker exit cleanly on its own.
        let _ = self.join.take();
    }
}

/// Декодер и плеер зацикленного живого фона (GIF, анимированный WebP и видео MP4/WebM/MOV/WMV).
#[derive(Default)]
pub struct LiveWallpaperPlayer {
    worker: Option<WorkerHandle>,
    texture: Option<TextureHandle>,
    uploaded_seq: u64,
    /// Cache classification for `.webp` paths so we don't re-open static WebP files every UI frame.
    checked_static_path: Option<String>,
    pending_error: Option<String>,
}

impl LiveWallpaperPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop(&mut self) {
        self.worker = None;
        self.texture = None;
        self.uploaded_seq = 0;
        self.checked_static_path = None;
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
        self.worker
            .as_ref()
            .is_some_and(|w| !w.shared.paused.load(Ordering::Relaxed))
    }

    /// Возвращает `true`, если путь обслуживается живым плеером (GIF / анимированный WebP / видео),
    /// а не статическим `ImageStore`.
    pub fn handles_path(&mut self, path: &str) -> bool {
        self.classify(path).is_some()
    }

    fn classify(&mut self, path: &str) -> Option<LiveKind> {
        let p = Path::new(path);
        if is_gif_wallpaper_path(p) {
            return Some(LiveKind::Gif);
        }
        if is_video_wallpaper_path(p) {
            return Some(LiveKind::Video);
        }
        if p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("webp"))
        {
            if self.worker.as_ref().is_some_and(|w| w.path == path) {
                return Some(LiveKind::AnimatedWebp);
            }
            if self.checked_static_path.as_deref() == Some(path) {
                return None;
            }
            if is_animated_webp_file(p) {
                return Some(LiveKind::AnimatedWebp);
            }
            self.checked_static_path = Some(path.to_string());
        }
        None
    }

    /// Обновляет GPU-текстуру текущего кадра и возвращает её для отрисовки.
    /// Если файл статичный (PNG/JPG/статичный WebP) или не задан — останавливает поток и возвращает `None`.
    pub fn frame_texture(
        &mut self,
        ctx: &Context,
        path: Option<&str>,
        paused: bool,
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

        let needs_spawn = self.worker.as_ref().is_none_or(|w| w.path != path);
        if needs_spawn {
            self.worker = None;
            self.texture = None;
            self.uploaded_seq = 0;

            let shared = Arc::new(SharedState {
                stop: AtomicBool::new(false),
                paused: AtomicBool::new(paused),
                frame_seq: AtomicU64::new(0),
                latest_frame: Mutex::new(None),
                error: Mutex::new(None),
            });
            let shared_bg = shared.clone();
            let ctx_bg = ctx.clone();
            let path_bg = PathBuf::from(path);
            let join = std::thread::Builder::new()
                .name("rc-live-wp".to_string())
                .spawn(move || {
                    let res = match kind {
                        LiveKind::Gif => run_gif_loop(&path_bg, &shared_bg, &ctx_bg),
                        LiveKind::AnimatedWebp => run_webp_loop(&path_bg, &shared_bg, &ctx_bg),
                        LiveKind::Video => run_video_loop(&path_bg, &shared_bg, &ctx_bg),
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
                shared,
                join,
            });
        }

        if let Some(ref w) = self.worker {
            w.shared.paused.store(paused, Ordering::Relaxed);
            if let Some(err) = w.shared.error.lock().take() {
                self.pending_error = Some(err);
            }
            let seq = w.shared.frame_seq.load(Ordering::Acquire);
            if seq != self.uploaded_seq
                && let Some(img) = w.shared.latest_frame.lock().take()
            {
                if let Some(ref mut tex) = self.texture {
                    tex.set(img, TextureOptions::LINEAR);
                } else {
                    self.texture = Some(ctx.load_texture(
                        "rc_live_wallpaper_tex",
                        img,
                        TextureOptions::LINEAR,
                    ));
                }
                self.uploaded_seq = seq;
            }
        }

        self.texture.as_ref()
    }
}

fn publish_frame(shared: &SharedState, ctx: &Context, w: u32, h: u32, rgba: Vec<u8>) {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || rgba.len() != expected {
        return;
    }
    let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    *shared.latest_frame.lock() = Some(img);
    shared.frame_seq.fetch_add(1, Ordering::Release);
    ctx.request_repaint();
}

fn sleep_interruptible(shared: &SharedState, total: Duration) -> bool {
    let deadline = Instant::now() + total;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        if shared.paused.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(60));
            return !shared.stop.load(Ordering::Acquire);
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let step = (deadline - now).min(Duration::from_millis(16));
        std::thread::sleep(step);
    }
}

fn wait_while_paused(shared: &SharedState) -> bool {
    while shared.paused.load(Ordering::Relaxed) {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(60));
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

fn downscale_rgba_fast(src: &[u8], src_w: u32, src_h: u32) -> (u32, u32, Vec<u8>) {
    let (dst_w, dst_h) = fit_dimensions(src_w, src_h, MAX_LIVE_WIDTH, MAX_LIVE_HEIGHT);
    if dst_w == src_w && dst_h == src_h {
        return (src_w, src_h, src.to_vec());
    }
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for dy in 0..dst_h {
        let sy = ((dy as u64 * src_h as u64) / dst_h as u64).min(src_h as u64 - 1) as usize;
        let src_row = sy * (src_w as usize) * 4;
        let dst_row = (dy as usize) * (dst_w as usize) * 4;
        for dx in 0..dst_w {
            let sx = ((dx as u64 * src_w as u64) / dst_w as u64).min(src_w as u64 - 1) as usize;
            let s = src_row + sx * 4;
            let d = dst_row + (dx as usize) * 4;
            dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    (dst_w, dst_h, dst)
}

fn frame_delay_duration(delay: image::Delay) -> Duration {
    let (num, den) = delay.numer_denom_ms();
    let ms = if den == 0 {
        66
    } else {
        (num as u64 / den as u64).clamp(20, 2000)
    };
    // Browsers treat 0ms / 10ms GIF delays as ~100ms or ~33ms; clamp 20ms+ so animations stay smooth.
    Duration::from_millis(if num == 0 { 66 } else { ms })
}

struct CachedAnimFrame {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    delay: Duration,
}

fn run_gif_loop(path: &Path, shared: &SharedState, ctx: &Context) -> Result<(), String> {
    use image::AnimationDecoder;
    run_image_anim_loop(path, shared, ctx, |file| {
        let dec = image::codecs::gif::GifDecoder::new(BufReader::new(file))
            .map_err(|e| format!("Не удалось открыть GIF: {e}"))?;
        Ok(dec.into_frames())
    })
}

fn run_webp_loop(path: &Path, shared: &SharedState, ctx: &Context) -> Result<(), String> {
    use image::AnimationDecoder;
    run_image_anim_loop(path, shared, ctx, |file| {
        let dec = image::codecs::webp::WebPDecoder::new(BufReader::new(file))
            .map_err(|e| format!("Не удалось открыть WebP: {e}"))?;
        Ok(dec.into_frames())
    })
}

fn run_image_anim_loop<F>(
    path: &Path,
    shared: &SharedState,
    ctx: &Context,
    open_frames: F,
) -> Result<(), String>
where
    F: Fn(File) -> Result<image::Frames<'static>, String>,
{
    let mut cache: Vec<CachedAnimFrame> = Vec::new();
    let mut cache_bytes: usize = 0;
    let mut cache_complete = true;

    // First streaming pass: display every frame immediately while populating bounded RAM cache.
    {
        let file = File::open(path).map_err(|e| format!("Не удалось открыть файл фона: {e}"))?;
        let frames = open_frames(file)?;
        let mut count = 0usize;
        for frame_res in frames {
            if !wait_while_paused(shared) {
                return Ok(());
            }
            let frame = match frame_res {
                Ok(f) => f,
                Err(_) if count > 0 => break,
                Err(e) => return Err(format!("Ошибка декодирования кадра: {e}")),
            };
            let delay = frame_delay_duration(frame.delay());
            let buf = frame.into_buffer();
            let (w, h, rgba) = downscale_rgba_fast(buf.as_raw(), buf.width(), buf.height());
            count += 1;

            if cache_complete
                && cache.len() < MAX_RAM_FRAMES
                && cache_bytes.saturating_add(rgba.len()) <= MAX_RAM_FRAME_BYTES
            {
                cache_bytes += rgba.len();
                cache.push(CachedAnimFrame {
                    w,
                    h,
                    rgba: rgba.clone(),
                    delay,
                });
            } else {
                cache_complete = false;
                cache.clear();
                cache.shrink_to_fit();
            }

            publish_frame(shared, ctx, w, h, rgba);
            if !sleep_interruptible(shared, delay) {
                return Ok(());
            }
        }
        if count == 0 {
            return Err("Файл анимации не содержит кадров".to_string());
        }
        if count == 1 {
            // Single-frame GIF: first frame is already shown, no loop CPU needed.
            return Ok(());
        }
    }

    // Fast infinite loop from RAM cache if it fit inside budget.
    if cache_complete && !cache.is_empty() {
        while !shared.stop.load(Ordering::Acquire) {
            for f in &cache {
                if !wait_while_paused(shared) {
                    return Ok(());
                }
                publish_frame(shared, ctx, f.w, f.h, f.rgba.clone());
                if !sleep_interruptible(shared, f.delay) {
                    return Ok(());
                }
            }
        }
        return Ok(());
    }

    // Streaming loop for oversized GIFs (>48 MiB) without retaining all frames in RAM.
    while !shared.stop.load(Ordering::Acquire) {
        let file = File::open(path).map_err(|e| format!("Не удалось переоткрыть фон: {e}"))?;
        let frames = open_frames(file)?;
        for frame_res in frames {
            if !wait_while_paused(shared) {
                return Ok(());
            }
            let Ok(frame) = frame_res else {
                break;
            };
            let delay = frame_delay_duration(frame.delay());
            let buf = frame.into_buffer();
            let (w, h, rgba) = downscale_rgba_fast(buf.as_raw(), buf.width(), buf.height());
            publish_frame(shared, ctx, w, h, rgba);
            if !sleep_interruptible(shared, delay) {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn run_video_loop(_path: &Path, _shared: &SharedState, _ctx: &Context) -> Result<(), String> {
    Err("Видеофон поддерживается только на Windows".to_string())
}

#[cfg(target_os = "windows")]
fn run_video_loop(path: &Path, shared: &SharedState, ctx: &Context) -> Result<(), String> {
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

    let (mut reader, mut src_w, mut src_h, mut stride) = open_reader()?;
    let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    let mut anchor_wall: Option<Instant> = None;
    let mut anchor_pts_100ns: i64 = 0;
    let mut last_pts_100ns: Option<i64> = None;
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
            // Re-open on transient loop error
            match open_reader() {
                Ok((r, w, h, st)) => {
                    reader = r;
                    src_w = w;
                    src_h = h;
                    stride = st;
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
            }
            anchor_wall = None;
            last_pts_100ns = None;
            frames_in_loop = 0;
            continue;
        }

        let Some(sample) = sample_opt else {
            continue;
        };

        let Ok(buffer) = (unsafe { sample.ConvertToContiguousBuffer() }) else {
            continue;
        };
        let mut ptr = std::ptr::null_mut();
        let mut cur_len: u32 = 0;
        if unsafe { buffer.Lock(&mut ptr, None, Some(&mut cur_len)) }.is_err() || ptr.is_null() {
            continue;
        }
        let converted = {
            let raw = unsafe { std::slice::from_raw_parts(ptr as *const u8, cur_len as usize) };
            bgrx_to_scaled_rgba(raw, src_w, src_h, stride)
        };
        unsafe {
            let _ = buffer.Unlock();
        }

        let Some((dst_w, dst_h, rgba)) = converted else {
            continue;
        };

        // Accurate wall-clock frame pacing using video PTS (100ns ticks).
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

        publish_frame(shared, ctx, dst_w, dst_h, rgba);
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

/// Converts Windows Media Foundation `MFVideoFormat_RGB32` (BGRX, positive or negative stride)
/// into tight RGBA, scaling down proportionally to at most 1280×720 for smooth GPU uploads.
fn bgrx_to_scaled_rgba(raw: &[u8], src_w: u32, src_h: u32, stride: i32) -> Option<(u32, u32, Vec<u8>)> {
    if src_w == 0 || src_h == 0 {
        return None;
    }
    let row_bytes = stride.unsigned_abs() as usize;
    let min_row = (src_w as usize).saturating_mul(4);
    if row_bytes < min_row {
        return None;
    }
    let needed = row_bytes.saturating_mul(src_h as usize);
    if raw.len() < needed {
        return None;
    }
    let bottom_up = stride < 0;
    let (dst_w, dst_h) = fit_dimensions(src_w, src_h, MAX_LIVE_WIDTH, MAX_LIVE_HEIGHT);
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];

    for dy in 0..dst_h {
        let sy_top = ((dy as u64 * src_h as u64) / dst_h as u64).min(src_h as u64 - 1) as usize;
        let sy = if bottom_up {
            (src_h as usize - 1).saturating_sub(sy_top)
        } else {
            sy_top
        };
        let src_row = sy * row_bytes;
        let dst_row = (dy as usize) * (dst_w as usize) * 4;
        for dx in 0..dst_w {
            let sx = ((dx as u64 * src_w as u64) / dst_w as u64).min(src_w as u64 - 1) as usize;
            let s = src_row + sx * 4;
            let d = dst_row + (dx as usize) * 4;
            out[d] = raw[s + 2]; // R
            out[d + 1] = raw[s + 1]; // G
            out[d + 2] = raw[s]; // B
            out[d + 3] = 255; // A
        }
    }
    Some((dst_w, dst_h, out))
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
}
