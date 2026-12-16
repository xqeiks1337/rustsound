use crate::gpu_glass::PendingBackdropUpload;
use crate::state::PerformanceProfile;
use crate::theme::extract_dominant_accent;
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use parking_lot::Mutex;
use rc_core::SoundCloudApi;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::runtime::Handle;

const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_FAILED_COVERS: usize = 512;
const MAX_ACCENTS: usize = 512;
const MAX_RAW_THUMBS: usize = 16;
const MAX_RETRIES_PER_URL: u8 = 4;
const FRAME_UPLOAD_BUDGET_MICROS: u128 = 1_500; // 1.5 ms per UI frame budget for texture uploads
const MAX_UPLOADS_PER_FRAME: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImagePriority {
    /// Currently playing track cover / hero artwork (never throttled by grid fetches).
    CurrentTrack,
    /// On-screen visible list/grid artwork.
    Visible,
    /// Background prefetch (only dispatched when spare worker slots are free).
    Prefetch,
}

/// Computes cover retry backoff delay in seconds: 15s -> 45s -> 120s -> 600s.
pub fn cover_retry_delay_secs(attempt: u8) -> u64 {
    match attempt {
        1 => 15,
        2 => 45,
        3 => 120,
        _ => 600,
    }
}

/// Records a failed cover attempt and returns `(next_attempt_count, delay_secs)` without
/// prematurely pruning the current key's previous attempt counter!
fn record_cover_failure(
    failed: &mut HashMap<String, (Instant, u8)>,
    key: &str,
    now: Instant,
) -> (u8, u64) {
    let prev_tries = failed.get(key).map(|(_, n)| *n).unwrap_or(0);
    // Prune truly expired entries for *other* keys (keep recent failure memory up to 15 min so retry count survives).
    let stale_cutoff = Duration::from_secs(900);
    failed.retain(|k, (expiry, _)| {
        k == key || *expiry > now || now.saturating_duration_since(*expiry) < stale_cutoff
    });
    let tries = prev_tries.saturating_add(1).min(MAX_RETRIES_PER_URL);
    let delay_secs = cover_retry_delay_secs(tries);
    if !failed.contains_key(key)
        && failed.len() >= MAX_FAILED_COVERS
        && let Some(oldest) = failed
            .iter()
            .min_by_key(|(_, (expiry, _))| *expiry)
            .map(|(k, _)| k.clone())
    {
        failed.remove(&oldest);
    }
    failed.insert(key.to_string(), (now + Duration::from_secs(delay_secs), tries));
    (tries, delay_secs)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageCacheMetrics {
    pub hits: u64,
    pub evictions: u64,
    pub texture_to_placeholder: u64,
    pub cached_textures: usize,
    pub in_flight: usize,
}

fn alternate_size_variant(url: &str) -> Option<String> {
    if url.contains("-t500x500.") {
        Some(url.replacen("-t500x500.", "-t300x300.", 1))
    } else if url.contains("-t300x300.") {
        Some(url.replacen("-t300x300.", "-t500x500.", 1))
    } else if url.contains("-large.") {
        Some(url.replacen("-large.", "-t500x500.", 1))
    } else {
        None
    }
}

struct InFlightGuard {
    in_flight: Arc<Mutex<HashSet<String>>>,
    key: String,
    disarmed: bool,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if !self.disarmed {
            self.in_flight.lock().remove(&self.key);
        }
    }
}

struct DecodedEntry {
    key: String,
    generation: u64,
    priority: ImagePriority,
    max_px: u32,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    /// Compact 96x96 RGBA copy for blurred GPU glass shader (~36 KB instead of 1.6 MB!).
    backdrop_thumb: Option<(u32, u32, Vec<u8>)>,
    dominant_accent: Option<[u8; 4]>,
}

/// Асинхронный LRU-кэш обложек с дисковым кэшем миниатюр, приоритетами и бюджетом загрузки на кадр.
pub struct ImageStore {
    rt: Handle,
    api: Arc<SoundCloudApi>,
    thumbs_dir: PathBuf,
    textures: HashMap<String, TextureHandle>,
    last_used: HashMap<String, u64>,
    use_clock: u64,
    accents: HashMap<String, [u8; 4]>,
    accent_last_used: HashMap<String, u64>,
    raw_thumbs: HashMap<String, (u32, u32, Vec<u8>)>,
    raw_thumb_last_used: HashMap<String, u64>,
    prev_visible: HashSet<String>,
    curr_visible: HashSet<String>,
    ever_loaded: HashSet<String>,
    last_current_cover: Option<TextureHandle>,
    hits: u64,
    evictions: u64,
    texture_to_placeholder: u64,
    in_flight: Arc<Mutex<HashSet<String>>>,
    retry_after: Arc<Mutex<HashMap<String, (Instant, u8)>>>,
    decoded_rx: Arc<Mutex<Vec<DecodedEntry>>>,
    gpu_backdrop_slot: Arc<Mutex<Option<PendingBackdropUpload>>>,
    active_backdrop_key: String,
    fetch_generation: Arc<std::sync::atomic::AtomicU64>,
    next_tag: u64,
    profile: PerformanceProfile,
    last_auto_trim: Instant,
}

impl ImageStore {
    pub fn new(
        rt: Handle,
        api: Arc<SoundCloudApi>,
        gpu_backdrop_slot: Arc<Mutex<Option<PendingBackdropUpload>>>,
    ) -> Self {
        let thumbs_dir = api.storage().paths().artwork_cache.join("thumbs");
        let _ = std::fs::create_dir_all(&thumbs_dir);
        Self {
            rt,
            api,
            thumbs_dir,
            textures: HashMap::new(),
            last_used: HashMap::new(),
            use_clock: 1,
            accents: HashMap::new(),
            accent_last_used: HashMap::new(),
            raw_thumbs: HashMap::new(),
            raw_thumb_last_used: HashMap::new(),
            prev_visible: HashSet::new(),
            curr_visible: HashSet::new(),
            ever_loaded: HashSet::new(),
            last_current_cover: None,
            hits: 0,
            evictions: 0,
            texture_to_placeholder: 0,
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            retry_after: Arc::new(Mutex::new(HashMap::new())),
            decoded_rx: Arc::new(Mutex::new(Vec::new())),
            gpu_backdrop_slot,
            active_backdrop_key: String::new(),
            fetch_generation: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            next_tag: 1,
            profile: PerformanceProfile::Classic,
            last_auto_trim: Instant::now(),
        }
    }

    /// Cancels in-flight non-current-track image tasks when switching pages or profiles.
    pub fn cancel_stale_fetches(&mut self) {
        self.fetch_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// Call once at the start of each UI frame so visible covers from the previous/current
    /// frame are pinned and never evicted into placeholder flicker.
    pub fn begin_frame(&mut self) {
        std::mem::swap(&mut self.prev_visible, &mut self.curr_visible);
        self.curr_visible.clear();
    }

    pub fn metrics(&self) -> ImageCacheMetrics {
        ImageCacheMetrics {
            hits: self.hits,
            evictions: self.evictions,
            texture_to_placeholder: self.texture_to_placeholder,
            cached_textures: self.textures.len(),
            in_flight: self.in_flight.lock().len(),
        }
    }

    fn is_pinned(&self, key: &str) -> bool {
        key == self.active_backdrop_key
            || self.curr_visible.contains(key)
            || self.prev_visible.contains(key)
    }

    pub fn set_profile(&mut self, profile: PerformanceProfile) {
        if self.profile != profile {
            self.profile = profile;
            self.cancel_stale_fetches();
            // Old textures were decoded at the previous profile's size. Reload
            // visible covers at the new size instead of keeping HD copies in Lite.
            self.textures.clear();
            self.last_used.clear();
            self.ever_loaded.clear();
            if profile.is_lite() {
                self.raw_thumbs.clear();
                self.raw_thumb_last_used.clear();
                self.active_backdrop_key.clear();
            }
            self.evict_lru_to(profile.max_cached_textures());
        }
    }

    pub fn clear_ram_cache(&mut self) {
        self.textures.clear();
        self.last_used.clear();
        self.raw_thumbs.clear();
        self.raw_thumb_last_used.clear();
        self.active_backdrop_key.clear();
        self.prev_visible.clear();
        self.curr_visible.clear();
        self.ever_loaded.clear();
        let queued = std::mem::take(&mut *self.decoded_rx.lock());
        let mut in_flight = self.in_flight.lock();
        for item in queued {
            in_flight.remove(&item.key);
        }
        self.retry_after.lock().clear();
    }

    pub fn trim_ram_cache_if_needed(&mut self) {
        const MIB: usize = 1024 * 1024;
        if self.last_auto_trim.elapsed() < std::time::Duration::from_secs(12) {
            return;
        }
        self.last_auto_trim = Instant::now();
        self.evict_lru_to(self.profile.max_cached_textures());
        let budget = if crate::win_dwm::has_memory_pressure()
            || self.profile == crate::state::PerformanceProfile::UltraLite
        {
            32 * MIB
        } else if self.profile.is_lite() {
            72 * MIB
        } else {
            160 * MIB
        };
        let mut bytes = self
            .textures
            .values()
            .map(TextureHandle::byte_size)
            .sum::<usize>()
            + self
                .raw_thumbs
                .values()
                .map(|(_, _, rgba)| rgba.len())
                .sum::<usize>();
        if bytes <= budget {
            return;
        }
        let target = budget * 3 / 4;
        // 1. Evict non-pinned textures oldest-first (never drop currently visible covers!).
        let mut tex_keys: Vec<(String, u64)> = self
            .textures
            .keys()
            .filter(|k| !self.is_pinned(k))
            .map(|k| (k.clone(), self.last_used.get(k).copied().unwrap_or(0)))
            .collect();
        tex_keys.sort_by_key(|&(_, ts)| ts);
        for (key, _) in tex_keys {
            if bytes <= target {
                break;
            }
            if let Some(texture) = self.textures.remove(&key) {
                bytes = bytes.saturating_sub(texture.byte_size());
                self.last_used.remove(&key);
                self.evictions += 1;
            }
        }
        // 2. Evict non-pinned raw backdrop thumbs using raw_thumb_last_used.
        if bytes > target {
            let mut thumb_keys: Vec<(String, u64)> = self
                .raw_thumbs
                .keys()
                .filter(|k| !self.is_pinned(k))
                .map(|k| {
                    (
                        k.clone(),
                        self.raw_thumb_last_used.get(k).copied().unwrap_or(0),
                    )
                })
                .collect();
            thumb_keys.sort_by_key(|&(_, ts)| ts);
            for (key, _) in thumb_keys {
                if bytes <= target {
                    break;
                }
                if let Some((_, _, rgba)) = self.raw_thumbs.remove(&key) {
                    bytes = bytes.saturating_sub(rgba.len());
                    self.raw_thumb_last_used.remove(&key);
                }
            }
        }
    }

    /// Returns `(cached_textures_count, cached_backdrop_thumbs_count)`.
    pub fn cache_stats(&self) -> (usize, usize) {
        (self.textures.len(), self.raw_thumbs.len())
    }

    fn evict_lru_to(&mut self, max_tex: usize) {
        if self.textures.len() <= max_tex {
            return;
        }
        let to_remove = self.textures.len().saturating_sub(max_tex);
        let victims = select_lru_eviction_victims(
            &self.last_used,
            |k| self.is_pinned(k),
            to_remove,
        );
        for k in victims {
            if self.textures.remove(&k).is_some() {
                self.last_used.remove(&k);
                self.evictions += 1;
            }
        }
        // Visible covers are pinned until the next frame to avoid eviction/reload loops.
    }

    fn insert_accent(&mut self, key: String, acc: [u8; 4]) {
        self.use_clock = self.use_clock.wrapping_add(1);
        if !self.accents.contains_key(&key)
            && self.accents.len() >= MAX_ACCENTS
            && let Some(oldest) = self
                .accents
                .keys()
                .min_by_key(|k| self.accent_last_used.get(*k).copied().unwrap_or(0))
                .cloned()
        {
            self.accents.remove(&oldest);
            self.accent_last_used.remove(&oldest);
        }
        self.accent_last_used.insert(key.clone(), self.use_clock);
        self.accents.insert(key, acc);
    }

    fn insert_raw_thumb(&mut self, key: String, thumb: (u32, u32, Vec<u8>)) {
        self.use_clock = self.use_clock.wrapping_add(1);
        if !self.raw_thumbs.contains_key(&key) && self.raw_thumbs.len() >= MAX_RAW_THUMBS {
            let victim = self
                .raw_thumbs
                .keys()
                .filter(|k| k.as_str() != self.active_backdrop_key.as_str())
                .min_by_key(|k| self.raw_thumb_last_used.get(*k).copied().unwrap_or(0))
                .cloned()
                .or_else(|| {
                    self.raw_thumbs
                        .keys()
                        .min_by_key(|k| self.raw_thumb_last_used.get(*k).copied().unwrap_or(0))
                        .cloned()
                });
            if let Some(old_k) = victim {
                self.raw_thumbs.remove(&old_k);
                self.raw_thumb_last_used.remove(&old_k);
            }
        }
        self.raw_thumb_last_used.insert(key.clone(), self.use_clock);
        self.raw_thumbs.insert(key, thumb);
    }

    /// Uploads decoded RGBA images to GPU textures within a strict 1.5 ms frame budget.
    /// Returns `true` when additional decoded images remain queued for the next frame.
    pub fn poll_decoded(&mut self, ctx: &Context) -> bool {
        let mut batch: Vec<DecodedEntry> = {
            let mut q = self.decoded_rx.lock();
            if q.is_empty() {
                return false;
            }
            std::mem::take(&mut *q)
        };

        // Upload highest-priority CurrentTrack artwork first.
        batch.sort_by_key(|item| match item.priority {
            ImagePriority::CurrentTrack => 0u8,
            ImagePriority::Visible => 1,
            ImagePriority::Prefetch => 2,
        });

        let cur_gen = self
            .fetch_generation
            .load(std::sync::atomic::Ordering::Acquire);
        let max_tex = self.profile.max_cached_textures();
        let started = Instant::now();
        let mut uploaded = 0usize;
        let mut remaining = Vec::new();
        let mut iter = batch.into_iter();

        while let Some(item) = iter.next() {
            if item.priority != ImagePriority::CurrentTrack
                && item.generation != cur_gen
                && !self.is_pinned(&item.key)
            {
                self.in_flight.lock().remove(&item.key);
                continue;
            }
            if uploaded >= MAX_UPLOADS_PER_FRAME
                || (uploaded > 0 && started.elapsed().as_micros() >= FRAME_UPLOAD_BUDGET_MICROS)
            {
                remaining.push(item);
                remaining.extend(iter);
                break;
            }

            self.in_flight.lock().remove(&item.key);
            // A decode started before a profile switch must not restore an old,
            // potentially much larger texture (or a low-resolution one in Classic).
            if item.max_px != self.profile.max_cover_px() {
                continue;
            }
            if let Some(acc) = item.dominant_accent {
                self.insert_accent(item.key.clone(), acc);
            }
            // Compact 96x96 backdrop copy (~36 KB each, LRU-capped to 16 entries => < 0.6 MB RAM!)
            if !self.profile.is_lite()
                && let Some(bt) = item.backdrop_thumb
            {
                self.insert_raw_thumb(item.key.clone(), bt);
            }

            if self.textures.len() >= max_tex {
                self.evict_lru_to(max_tex.saturating_sub(1));
            }
            let color_img = ColorImage::from_rgba_unmultiplied(
                [item.width as usize, item.height as usize],
                &item.rgba,
            );
            let handle = ctx.load_texture(&item.key, color_img, TextureOptions::LINEAR);
            if item.priority == ImagePriority::CurrentTrack {
                self.last_current_cover = Some(handle.clone());
            }
            self.use_clock = self.use_clock.wrapping_add(1);
            self.last_used.insert(item.key.clone(), self.use_clock);
            if self.ever_loaded.len() >= 2048 {
                self.ever_loaded.clear();
            }
            self.ever_loaded.insert(item.key.clone());
            self.textures.insert(item.key, handle);
            uploaded += 1;
        }

        if !remaining.is_empty() {
            let mut q = self.decoded_rx.lock();
            remaining.extend(q.drain(..));
            *q = remaining;
            ctx.request_repaint();
            return true;
        }
        false
    }

    fn schedule_fetch(&self, ctx: &Context, url: &str, priority: ImagePriority) {
        let now = Instant::now();
        if self
            .retry_after
            .lock()
            .get(url)
            .is_some_and(|&(retry, _)| retry > now)
        {
            return;
        }
        let mut flight = self.in_flight.lock();
        let max_in_flight = match priority {
            ImagePriority::CurrentTrack => 12,
            ImagePriority::Visible => if self.profile.is_lite() { 4 } else { 8 },
            ImagePriority::Prefetch => if self.profile.is_lite() { 2 } else { 4 },
        };
        if !flight.contains(url) && flight.len() < max_in_flight {
            flight.insert(url.to_string());
            drop(flight);

            let key = url.to_string();
            let api = self.api.clone();
            let rx = self.decoded_rx.clone();
            let flight_cl = self.in_flight.clone();
            let retry_after = self.retry_after.clone();
            let ctx_cl = ctx.clone();
            let max_px = self.profile.max_cover_px();
            let need_backdrop = !self.profile.is_lite();
            let skip_accent = self.profile == PerformanceProfile::UltraLite;
            let gen_counter = self.fetch_generation.clone();
            let my_gen = gen_counter.load(std::sync::atomic::Ordering::Acquire);
            let thumb_path =
                self.thumbs_dir
                    .join(format!("{:016x}_{}.jpg", fnv1a_64(url.as_bytes()), max_px));

            self.rt.spawn(async move {
                let mut guard = InFlightGuard {
                    in_flight: flight_cl,
                    key: key.clone(),
                    disarmed: false,
                };
                if priority != ImagePriority::CurrentTrack
                    && gen_counter.load(std::sync::atomic::Ordering::Acquire) != my_gen
                {
                    return;
                }
                // 1. Fast path: pre-resized thumbnail on disk avoids re-decoding 2000px originals on CPU!
                if let Ok(cached_bytes) = read_small_image(&thumb_path).await {
                    let key_dec = key.clone();
                    let decoded = tokio::task::spawn_blocking(move || {
                        decode_and_pack(
                            key_dec,
                            my_gen,
                            priority,
                            &cached_bytes,
                            max_px,
                            need_backdrop,
                            skip_accent,
                            None,
                        )
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(entry) = decoded {
                        if let Ok(file) = tokio::fs::OpenOptions::new()
                            .write(true)
                            .open(&thumb_path)
                            .await
                        {
                            let _ = file
                                .into_std()
                                .await
                                .set_modified(std::time::SystemTime::now());
                        }
                        rx.lock().push(entry);
                        guard.disarmed = true; // removed in poll_decoded when uploaded
                        ctx_cl.request_repaint();
                        return;
                    }
                }

                if priority != ImagePriority::CurrentTrack
                    && gen_counter.load(std::sync::atomic::Ordering::Acquire) != my_gen
                {
                    return;
                }

                // 2. Network or local file fetch
                let bytes_res = if let Some(local_path) = key.strip_prefix("file://") {
                    read_small_image(std::path::Path::new(local_path))
                        .await
                        .map(bytes::Bytes::from)
                        .map_err(Into::into)
                } else {
                    api.fetch_image_bytes(&key).await
                };

                if priority != ImagePriority::CurrentTrack
                    && gen_counter.load(std::sync::atomic::Ordering::Acquire) != my_gen
                {
                    return;
                }

                if let Ok(bytes) = bytes_res {
                    let key_dec = key.clone();
                    let save_to = Some(thumb_path);
                    let decoded = tokio::task::spawn_blocking(move || {
                        decode_and_pack(
                            key_dec,
                            my_gen,
                            priority,
                            &bytes,
                            max_px,
                            need_backdrop,
                            skip_accent,
                            save_to,
                        )
                    })
                    .await
                    .ok()
                    .flatten();

                    if let Some(entry) = decoded {
                        retry_after.lock().remove(&key);
                        rx.lock().push(entry);
                        guard.disarmed = true;
                        ctx_cl.request_repaint();
                        return;
                    }
                }

                // Exponential backoff: 15s -> 45s -> 120s -> 600s (preserving previous attempt count!)
                let (tries, delay_secs) = {
                    let mut failed = retry_after.lock();
                    record_cover_failure(&mut failed, &key, Instant::now())
                };
                drop(guard);
                if tries < MAX_RETRIES_PER_URL {
                    ctx_cl.request_repaint_after(Duration::from_secs(delay_secs));
                }
            });
        }
    }

    pub fn get_or_load(&mut self, ctx: &Context, url: &str) -> Option<&TextureHandle> {
        self.get_or_load_with_priority(ctx, url, ImagePriority::Visible)
    }

    /// Loads artwork for the active/now-playing track with highest priority, keeping the previous
    /// track's texture visible until the new cover finishes decoding (zero placeholder flash!).
    pub fn get_or_load_current_track(&mut self, ctx: &Context, url: &str) -> Option<&TextureHandle> {
        if let Some(tex) = self.get_or_load_with_priority(ctx, url, ImagePriority::CurrentTrack) {
            let cloned = tex.clone();
            self.last_current_cover = Some(cloned);
            return self.textures.get(url).or(self.last_current_cover.as_ref());
        }
        self.last_current_cover.as_ref()
    }

    pub fn prefetch(&mut self, ctx: &Context, url: &str) {
        if url.is_empty() || self.textures.contains_key(url) {
            return;
        }
        self.schedule_fetch(ctx, url, ImagePriority::Prefetch);
    }

    pub fn get_or_load_with_priority(
        &mut self,
        ctx: &Context,
        url: &str,
        priority: ImagePriority,
    ) -> Option<&TextureHandle> {
        if url.is_empty() {
            return None;
        }
        if !self.curr_visible.contains(url) {
            self.curr_visible.insert(url.to_string());
        }
        if self.textures.contains_key(url) {
            self.hits += 1;
            self.use_clock = self.use_clock.wrapping_add(1);
            if let Some(ts) = self.last_used.get_mut(url) {
                *ts = self.use_clock;
            } else {
                self.last_used.insert(url.to_string(), self.use_clock);
            }
            return self.textures.get(url);
        }

        // Hold an already-cached size variant (-t300x300 <-> -t500x500) while upgrading in background
        // so switching views or playing a track NEVER flashes back to placeholder!
        if let Some(alt) = alternate_size_variant(url)
            && self.textures.contains_key(&alt)
        {
            if !self.curr_visible.contains(&alt) {
                self.curr_visible.insert(alt.clone());
            }
            self.hits += 1;
            self.use_clock = self.use_clock.wrapping_add(1);
            if let Some(ts) = self.last_used.get_mut(&alt) {
                *ts = self.use_clock;
            }
            self.schedule_fetch(ctx, url, priority);
            return self.textures.get(&alt);
        }

        if self.ever_loaded.contains(url) {
            self.texture_to_placeholder += 1;
        }
        self.schedule_fetch(ctx, url, priority);
        None
    }

    pub fn accent_for_url(&self, url: &str) -> Option<[u8; 4]> {
        self.accents.get(url).copied()
    }

    /// Синхронизирует фоновую текстуру DX12 WGSL-шейдера (компактная 96x96 копия).
    pub fn sync_gpu_backdrop(&mut self, ctx: &Context, preferred_key: Option<&str>) {
        if self.profile.is_lite() {
            return;
        }
        let Some(key) = preferred_key.filter(|s| !s.is_empty()) else {
            return;
        };
        if self.active_backdrop_key == key {
            return;
        }
        let _ = self.get_or_load(ctx, key);
        if let Some((w, h, rgba)) = self.raw_thumbs.get(key) {
            self.use_clock = self.use_clock.wrapping_add(1);
            self.raw_thumb_last_used
                .insert(key.to_string(), self.use_clock);
            self.active_backdrop_key = key.to_string();
            self.next_tag += 1;
            *self.gpu_backdrop_slot.lock() = Some(PendingBackdropUpload {
                id_tag: self.next_tag,
                width: *w,
                height: *h,
                rgba: rgba.clone(),
            });
        }
    }
}

async fn read_small_image(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take((MAX_IMAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
fn decode_and_pack(
    key: String,
    generation: u64,
    priority: ImagePriority,
    bytes: &[u8],
    max_px: u32,
    need_backdrop: bool,
    skip_accent: bool,
    save_thumb_path: Option<PathBuf>,
) -> Option<DecodedEntry> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let capped = if img.width() > max_px || img.height() > max_px {
        img.thumbnail(max_px, max_px)
    } else {
        img
    };

    if let Some(path) = save_thumb_path {
        let rgb = capped.to_rgb8();
        let mut buf = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut buf);
        if rgb.write_to(&mut cursor, image::ImageFormat::Jpeg).is_ok() {
            let _ = std::fs::write(path, buf);
        }
    }

    // Compact 96x96 RGBA copy for blurred GPU glass shader (cuts ~75 MB -> < 1 MB RAM!)
    let backdrop_thumb = if need_backdrop {
        let small = if capped.width() > 96 || capped.height() > 96 {
            capped.thumbnail(96, 96).to_rgba8()
        } else {
            capped.to_rgba8()
        };
        let (bw, bh) = small.dimensions();
        Some((bw, bh, small.into_raw()))
    } else {
        None
    };

    let rgba_img = capped.to_rgba8();
    let (w, h) = rgba_img.dimensions();
    let raw = rgba_img.into_raw();
    let accent = if skip_accent {
        None
    } else if let Some((_, _, ref b_raw)) = backdrop_thumb {
        // Compute dominant accent on the tiny 96x96 buffer (40x faster!)
        extract_dominant_accent(b_raw)
    } else {
        extract_dominant_accent(&raw)
    };

    Some(DecodedEntry {
        key,
        generation,
        priority,
        max_px,
        width: w,
        height: h,
        rgba: raw,
        backdrop_thumb,
        dominant_accent: accent,
    })
}

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn select_lru_eviction_victims(
    last_used: &HashMap<String, u64>,
    is_pinned: impl Fn(&str) -> bool,
    to_remove: usize,
) -> Vec<String> {
    if to_remove == 0 {
        return Vec::new();
    }
    let mut candidates: Vec<(String, u64)> = last_used
        .iter()
        .filter(|(k, _)| !is_pinned(k))
        .map(|(k, &ts)| (k.clone(), ts))
        .collect();
    candidates.sort_by_key(|&(_, ts)| ts);
    candidates
        .into_iter()
        .take(to_remove)
        .map(|(k, _)| k)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_is_deterministic_and_distinct() {
        assert_eq!(fnv1a_64(b"cover_a"), fnv1a_64(b"cover_a"));
        assert_ne!(fnv1a_64(b"cover_a"), fnv1a_64(b"cover_b"));
    }

    #[test]
    fn cover_failure_backoff_progresses_15_45_120_600() {
        let mut failed = HashMap::new();
        let t0 = Instant::now();
        let (n1, d1) = record_cover_failure(&mut failed, "https://bad/1.jpg", t0);
        assert_eq!((n1, d1), (1, 15));
        let (n2, d2) =
            record_cover_failure(&mut failed, "https://bad/1.jpg", t0 + Duration::from_secs(16));
        assert_eq!((n2, d2), (2, 45));
        let (n3, d3) =
            record_cover_failure(&mut failed, "https://bad/1.jpg", t0 + Duration::from_secs(62));
        assert_eq!((n3, d3), (3, 120));
        let (n4, d4) =
            record_cover_failure(&mut failed, "https://bad/1.jpg", t0 + Duration::from_secs(185));
        assert_eq!((n4, d4), (4, 600));
        let (n5, d5) =
            record_cover_failure(&mut failed, "https://bad/1.jpg", t0 + Duration::from_secs(800));
        assert_eq!((n5, d5), (4, 600));
    }

    #[test]
    fn raw_thumbs_and_accents_use_bounded_lru_eviction() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let net = rc_net::NetClient::new(rc_net::NetConfig::default());
        let tmp = std::env::temp_dir().join(format!(
            "rustsound-img-lru-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let paths = rc_core::AppPaths {
            db_path: tmp.join("test.db"),
            is_portable: true,
            artwork_cache: tmp.join("art"),
            waveform_cache: tmp.join("wf"),
            audio_cache: tmp.join("aud"),
            downloads_dir: tmp.join("dl"),
            themes_dir: tmp.join("th"),
            root: tmp.clone(),
        };
        std::fs::create_dir_all(&tmp).unwrap();
        let storage = rc_core::Storage::open_at(paths).unwrap();
        let api = rc_core::SoundCloudApi::new(net, storage);
        let mut store = ImageStore::new(rt.handle().clone(), api, Arc::new(Mutex::new(None)));

        // Pin thumb_0 as active backdrop and insert MAX_RAW_THUMBS + 2 thumbs
        store.active_backdrop_key = "thumb_0".to_string();
        for i in 0..(MAX_RAW_THUMBS + 2) {
            store.insert_raw_thumb(format!("thumb_{i}"), (2, 2, vec![0u8; 16]));
        }
        assert_eq!(store.raw_thumbs.len(), MAX_RAW_THUMBS);
        assert!(store.raw_thumbs.contains_key("thumb_0"), "active backdrop must be retained");
        assert!(!store.raw_thumbs.contains_key("thumb_1"), "oldest non-active thumb must be evicted");
        assert!(store.raw_thumbs.contains_key(&format!("thumb_{}", MAX_RAW_THUMBS + 1)));

        for i in 0..(MAX_ACCENTS + 10) {
            store.insert_accent(format!("acc_{i}"), [255, 85, 0, 255]);
        }
        assert_eq!(store.accents.len(), MAX_ACCENTS);
        assert!(!store.accents.contains_key("acc_0"));
        assert!(store.accents.contains_key(&format!("acc_{}", MAX_ACCENTS + 9)));

        drop(store);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn visible_covers_are_never_evicted_and_scrolling_stays_bounded() {
        let mut last_used: HashMap<String, u64> = HashMap::new();
        let mut pinned: HashSet<String> = HashSet::new();

        // Simulate 20 stationary visible covers (0..20) + 10 offscreen covers (20..30) in a 24-slot cache
        for i in 0..30u64 {
            let k = format!("https://i1.sndcdn.com/artworks-{i}-t300x300.jpg");
            last_used.insert(k.clone(), i + 1);
            if i < 20 {
                pinned.insert(k);
            }
        }
        // Evict 10 entries: MUST ONLY evict offscreen covers (20..30), NEVER visible covers (0..20)!
        let victims = select_lru_eviction_victims(&last_used, |k| pinned.contains(k), 10);
        assert_eq!(victims.len(), 10);
        for v in &victims {
            assert!(!pinned.contains(v), "visible cover {v} must NEVER be evicted");
        }

        // Simulate scrolling a 300-item library where only a 12-item viewport is visible at a time
        let max_tex = 24usize;
        let mut cache: HashMap<String, u64> = HashMap::new();
        let mut clock = 1u64;
        for scroll_start in (0..280).step_by(6) {
            let visible: HashSet<String> = (scroll_start..scroll_start + 12)
                .map(|i| format!("cover_{i}"))
                .collect();
            for k in &visible {
                clock += 1;
                cache.insert(k.clone(), clock);
            }
            if cache.len() > max_tex {
                let to_drop = cache.len() - max_tex;
                for v in select_lru_eviction_victims(&cache, |k| visible.contains(k), to_drop) {
                    cache.remove(&v);
                }
            }
            assert!(cache.len() <= max_tex, "cache must stay bounded at {max_tex}");
            for k in &visible {
                assert!(cache.contains_key(k), "visible key {k} must stay resident");
            }
        }

        // Alternate size variant lookup prevents -t300x300 <-> -t500x500 placeholder flash
        assert_eq!(
            alternate_size_variant("https://i1.sndcdn.com/artworks-1-t500x500.jpg").as_deref(),
            Some("https://i1.sndcdn.com/artworks-1-t300x300.jpg")
        );
        assert_eq!(
            alternate_size_variant("https://i1.sndcdn.com/artworks-1-t300x300.jpg").as_deref(),
            Some("https://i1.sndcdn.com/artworks-1-t500x500.jpg")
        );
    }
}
