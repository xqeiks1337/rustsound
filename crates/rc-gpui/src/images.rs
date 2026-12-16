use gpui::{Image, ImageFormat};
use parking_lot::Mutex;
use rc_core::Storage;
use rc_net::NetClient;
use rc_ui_core::{UiWakeSlot, wake_ui};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

#[derive(Debug, Clone, Copy, Default)]
pub struct ImageStoreMetrics {
    pub in_flight: usize,
    pub cached_textures: usize,
    pub hits: u64,
    pub evictions: u64,
}

struct CachedImageEntry {
    image: Arc<Image>,
    dominant_accent: Option<[u8; 4]>,
    last_used: u64,
}

enum DecodedMsg {
    Ready {
        url: String,
        generation: u64,
        bytes: Vec<u8>,
        format: ImageFormat,
        accent: Option<[u8; 4]>,
    },
    Failed {
        url: String,
    },
}

/// Async SoundCloud artwork loader & bounded LRU cache for GPUI.
/// - Downloads exclusively through `rc_net::NetClient` (preserving anti-block DPI/proxy routes)
/// - Persists decoded artwork in `Storage::paths().artwork_cache`
/// - Enforces concurrency budget, generation cancellation on page switch, and 15s->45s->120s->600s retry backoff
/// - Preserves previous current-track cover until the new cover finishes decoding (zero black flash)
pub struct GpuiImageStore {
    rt: Handle,
    net: Arc<NetClient>,
    cache_dir: PathBuf,
    wake: UiWakeSlot,
    tx: std::sync::mpsc::Sender<DecodedMsg>,
    rx: std::sync::mpsc::Receiver<DecodedMsg>,
    cache: HashMap<String, CachedImageEntry>,
    in_flight: HashSet<String>,
    failed: HashMap<String, (Instant, u8)>,
    max_entries: usize,
    tick: u64,
    generation: u64,
    hits: u64,
    evictions: u64,
    last_current_cover: Option<(String, Arc<Image>, Option<[u8; 4]>)>,
    semaphore: Arc<tokio::sync::Semaphore>,
    _guard_marker: Arc<Mutex<()>>,
}

impl GpuiImageStore {
    pub fn new(rt: Handle, net: Arc<NetClient>, storage: &Storage, wake: UiWakeSlot) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let cache_dir = storage.paths().artwork_cache.clone();
        let _ = std::fs::create_dir_all(&cache_dir);
        Self {
            rt,
            net,
            cache_dir,
            wake,
            tx,
            rx,
            cache: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashMap::new(),
            max_entries: 128,
            tick: 0,
            generation: 1,
            hits: 0,
            evictions: 0,
            last_current_cover: None,
            semaphore: Arc::new(tokio::sync::Semaphore::new(4)),
            _guard_marker: Arc::new(Mutex::new(())),
        }
    }

    pub fn set_max_entries(&mut self, max_entries: usize) {
        self.max_entries = max_entries.clamp(24, 256);
        self.evict_if_needed();
    }

    pub fn cancel_stale_fetches(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn metrics(&self) -> ImageStoreMetrics {
        ImageStoreMetrics {
            in_flight: self.in_flight.len(),
            cached_textures: self.cache.len(),
            hits: self.hits,
            evictions: self.evictions,
        }
    }

    pub fn current_track_accent(&self) -> Option<[u8; 4]> {
        self.last_current_cover.as_ref().and_then(|(_, _, acc)| *acc)
    }

    /// Drains newly downloaded images within a bounded per-frame budget (max 4 uploads / 1.5ms).
    pub fn poll_decoded(&mut self) -> bool {
        let start = Instant::now();
        let mut count = 0usize;
        let mut more = false;
        while count < 4 && start.elapsed() < Duration::from_micros(1500) {
            let Ok(msg) = self.rx.try_recv() else {
                break;
            };
            match msg {
                DecodedMsg::Ready {
                    url,
                    generation,
                    bytes,
                    format,
                    accent,
                } => {
                    self.in_flight.remove(&url);
                    if generation != self.generation && self.cache.len() >= self.max_entries {
                        continue;
                    }
                    self.tick = self.tick.wrapping_add(1);
                    let img = Arc::new(Image::from_bytes(format, bytes));
                    self.cache.insert(
                        url,
                        CachedImageEntry {
                            image: img,
                            dominant_accent: accent,
                            last_used: self.tick,
                        },
                    );
                    self.evict_if_needed();
                    count += 1;
                }
                DecodedMsg::Failed { url } => {
                    self.in_flight.remove(&url);
                    self.record_failure(&url);
                }
            }
        }
        if count >= 4 {
            more = true;
        }
        more
    }

    fn record_failure(&mut self, url: &str) {
        let now = Instant::now();
        let prev_tries = self.failed.get(url).map(|(_, n)| *n).unwrap_or(0);
        let tries = prev_tries.saturating_add(1);
        let backoff_secs = match tries {
            1 => 15,
            2 => 45,
            3 => 120,
            _ => 600,
        };
        self.failed
            .retain(|_, (exp, _)| *exp > now);
        self.failed
            .insert(url.to_string(), (now + Duration::from_secs(backoff_secs), tries));
    }

    fn evict_if_needed(&mut self) {
        while self.cache.len() > self.max_entries {
            let oldest = self
                .cache
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                self.cache.remove(&k);
                self.evictions = self.evictions.saturating_add(1);
            } else {
                break;
            }
        }
    }

    pub fn get_or_load(&mut self, url: &str) -> Option<Arc<Image>> {
        if url.is_empty() {
            return None;
        }
        if let Some(entry) = self.cache.get_mut(url) {
            self.tick = self.tick.wrapping_add(1);
            entry.last_used = self.tick;
            self.hits = self.hits.saturating_add(1);
            return Some(Arc::clone(&entry.image));
        }
        if self.in_flight.contains(url) {
            return None;
        }
        if self
            .failed
            .get(url)
            .is_some_and(|(until, _)| Instant::now() < *until)
        {
            return None;
        }
        self.in_flight.insert(url.to_string());
        let url_owned = url.to_string();
        let net = self.net.clone();
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let sem = self.semaphore.clone();
        let cache_path = self.cache_dir.join(format!("{:016x}.img", fnv1a_64(url)));
        let generation = self.generation;

        self.rt.spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                let _ = tx.send(DecodedMsg::Failed { url: url_owned });
                return;
            };
            let disk_bytes = tokio::task::spawn_blocking({
                let p = cache_path.clone();
                move || std::fs::read(p).ok().filter(|b| b.len() > 64)
            })
            .await
            .ok()
            .flatten();

            let raw_bytes: Option<Vec<u8>> = if let Some(b) = disk_bytes {
                Some(b)
            } else {
                match net.get_bytes(&url_owned, &[]).await {
                    Ok(resp) if resp.status.as_u16() < 400 && resp.body.len() > 64 => {
                        let vec = resp.body.to_vec();
                        let vec_save = vec.clone();
                        let p_save = cache_path.clone();
                        tokio::task::spawn_blocking(move || {
                            let _ = std::fs::write(p_save, vec_save);
                        });
                        Some(vec)
                    }
                    _ => None,
                }
            };

            let Some(bytes) = raw_bytes else {
                let _ = tx.send(DecodedMsg::Failed { url: url_owned });
                wake_ui(&wake);
                return;
            };

            let format = detect_format(&bytes);
            let accent = tokio::task::spawn_blocking({
                let sample = bytes.clone();
                move || {
                    let img = image::load_from_memory(&sample).ok()?;
                    let thumb = img.thumbnail(48, 48).to_rgba8();
                    rc_ui_core::theme::extract_dominant_accent(thumb.as_raw())
                }
            })
            .await
            .ok()
            .flatten();

            let _ = tx.send(DecodedMsg::Ready {
                url: url_owned,
                generation,
                bytes,
                format,
                accent,
            });
            wake_ui(&wake);
        });
        None
    }

    /// Loads current-track artwork while retaining the previous track's cover until the new image is ready.
    pub fn get_or_load_current_track(&mut self, url: Option<&str>) -> Option<Arc<Image>> {
        let Some(u) = url.filter(|s| !s.is_empty()) else {
            return self.last_current_cover.as_ref().map(|(_, i, _)| Arc::clone(i));
        };
        if let Some(img) = self.get_or_load(u) {
            let acc = self.cache.get(u).and_then(|e| e.dominant_accent);
            self.last_current_cover = Some((u.to_string(), Arc::clone(&img), acc));
            return Some(img);
        }
        self.last_current_cover.as_ref().map(|(_, i, _)| Arc::clone(i))
    }
}

fn detect_format(bytes: &[u8]) -> ImageFormat {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        ImageFormat::Png
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else {
        ImageFormat::Jpeg
    }
}

fn fnv1a_64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_and_format_detection_work() {
        assert_ne!(fnv1a_64("https://a.jpg"), fnv1a_64("https://b.jpg"));
        assert_eq!(detect_format(&[0x89, b'P', b'N', b'G', 0, 0]), ImageFormat::Png);
        assert_eq!(detect_format(b"RIFF\x00\x00\x00\x00WEBP"), ImageFormat::Webp);
        assert_eq!(detect_format(&[0xFF, 0xD8, 0xFF]), ImageFormat::Jpeg);
    }
}
