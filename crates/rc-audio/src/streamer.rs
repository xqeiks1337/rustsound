use crate::dsp::LoudnessAnalyzer;
use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use parking_lot::{Mutex, RwLock};
use rc_core::{SoundCloudApi, Track};
use rc_net::NetClient;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::formats::{FormatOptions, TrackType, probe::Hint};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use url::Url;

/// Number of interleaved stereo frames per resident memory page (~5.9s at 44.1 kHz, ~2 MB RAM).
pub const CHUNK_FRAMES: usize = 262_144;
/// Configured upper bound; the disk-backed playback window currently uses at most four pages.
static RESIDENT_CHUNK_BUDGET: AtomicUsize = AtomicUsize::new(4);

pub fn set_pcm_chunk_budget(max_chunks: usize) {
    // Keep one page behind and at least one page ahead for cubic interpolation.
    RESIDENT_CHUNK_BUDGET.store(max_chunks.clamp(3, 4), Ordering::Relaxed);
}

pub fn pcm_chunk_budget() -> usize {
    RESIDENT_CHUNK_BUDGET.load(Ordering::Relaxed)
}

/// Sequential PCM spool: disk holds decoded audio, only a small playback window lives in RAM.
/// The CPAL callback never performs disk I/O or waits for a lock.
struct PcmSpool {
    file: Option<File>,
    path: PathBuf,
    reserved_bytes: u64,
}
impl Drop for PcmSpool {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.path);
        PCM_BYTES_USED.fetch_sub(self.reserved_bytes, Ordering::AcqRel);
    }
}
const MAX_PCM_BYTES: u64 = 8 * 1024 * 1024 * 1024;
static SPOOL_ID: AtomicU64 = AtomicU64::new(0);
static PCM_BYTES_USED: AtomicU64 = AtomicU64::new(0);

pub type PcmPageSnapshot = Arc<HashMap<usize, Arc<Vec<f32>>>>;

pub struct TrackAudioBuffer {
    pub sample_rate: u32,
    pub expected_duration_secs: f64,
    chunks: RwLock<PcmPageSnapshot>,
    spool: Mutex<PcmSpool>,
    highest_frame: AtomicUsize,
    known_total_frames: AtomicUsize,
    pub fully_loaded: AtomicBool,
    pub cancelled: AtomicBool,
    active_chunk: AtomicUsize,
    failure: Mutex<Option<String>>,
    loudness: Mutex<LoudnessAnalyzer>,
    measured_lufs_bits: AtomicU32,
    measured_peak_bits: AtomicU32,
    pub lock_misses: AtomicU64,
    pub missing_pages: AtomicU64,
    pub underruns: AtomicU64,
}

impl TrackAudioBuffer {
    pub fn new(sample_rate: u32, expected_duration_secs: f64) -> Result<Arc<Self>> {
        anyhow::ensure!(sample_rate > 0, "Invalid PCM sample rate");
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let id = SPOOL_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustsound-pcm-{}-{stamp}-{id}.tmp",
            std::process::id()
        ));
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        // Delete on handle close, including process crashes on Windows.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x04000000); // FILE_FLAG_DELETE_ON_CLOSE
        }
        let file = opts
            .open(&path)
            .context("Cannot create temporary PCM cache")?;
        let buf = Arc::new(Self {
            sample_rate,
            expected_duration_secs: expected_duration_secs.max(1.0),
            chunks: RwLock::new(Arc::new(HashMap::new())),
            spool: Mutex::new(PcmSpool {
                file: Some(file),
                path,
                reserved_bytes: 0,
            }),
            highest_frame: AtomicUsize::new(0),
            known_total_frames: AtomicUsize::new(0),
            fully_loaded: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            active_chunk: AtomicUsize::new(0),
            failure: Mutex::new(None),
            loudness: Mutex::new(LoudnessAnalyzer::new(sample_rate)),
            measured_lufs_bits: AtomicU32::new(f32::NAN.to_bits()),
            measured_peak_bits: AtomicU32::new((-120.0_f32).to_bits()),
            lock_misses: AtomicU64::new(0),
            missing_pages: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&buf);
        std::thread::Builder::new()
            .name("rustsound-pcm-cache".into())
            .spawn(move || {
                loop {
                    let Some(b) = weak.upgrade() else {
                        break;
                    };
                    if b.cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Err(e) = b.refresh_pages() {
                        b.fail(format!("PCM cache: {e}"));
                        break;
                    }
                    drop(b);
                    std::thread::sleep(Duration::from_millis(25));
                }
            })?;
        Ok(buf)
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.lock().clone()
    }
    pub fn measured_lufs(&self) -> Option<(f32, f32)> {
        let lufs = f32::from_bits(self.measured_lufs_bits.load(Ordering::Acquire));
        if lufs.is_finite() {
            let peak = f32::from_bits(self.measured_peak_bits.load(Ordering::Acquire));
            Some((lufs, peak))
        } else {
            None
        }
    }
    /// Reads all currently decoded stereo PCM from the spool and downmixes + resamples to 16 kHz mono
    /// for local Whisper ASR alignment. Returns `(pcm_16k_mono, decoded_duration_secs)`.
    pub fn read_mono_16k_pcm(&self) -> Result<(Vec<f32>, f64)> {
        let total_frames = self.highest_frame.load(Ordering::Acquire);
        anyhow::ensure!(total_frames > 0, "Аудио ещё не декодировано");
        let sr = self.sample_rate.max(8_000) as f64;
        let dur_secs = total_frames as f64 / sr;
        let out_len = ((dur_secs * 16_000.0).ceil() as usize).max(1);
        let mut out = Vec::with_capacity(out_len);

        let path = self.spool.lock().path.clone();
        let mut file = File::open(path).context("Cannot open PCM for transcription")?;

        let step = sr / 16_000.0;
        let mut next_src_pos = 0.0_f64;
        let mut block_start_frame = 0usize;
        let mut stereo_buf = vec![0.0_f32; 65_536 * 2];

        while block_start_frame < total_frames {
            let frames_to_read = (total_frames - block_start_frame).min(65_536);
            let slice = &mut stereo_buf[..frames_to_read * 2];
            file.read_exact(bytemuck::cast_slice_mut(slice))?;
            let block_end = block_start_frame + frames_to_read;
            while (next_src_pos as usize) < block_end {
                let idx = next_src_pos as usize - block_start_frame;
                let frac = (next_src_pos - next_src_pos.floor()) as f32;
                let m0 = 0.5 * (slice[idx * 2] + slice[idx * 2 + 1]);
                let m1 = if idx + 1 < frames_to_read {
                    0.5 * (slice[(idx + 1) * 2] + slice[(idx + 1) * 2 + 1])
                } else {
                    m0
                };
                out.push(m0 + (m1 - m0) * frac);
                next_src_pos += step;
            }
            block_start_frame = block_end;
        }
        Ok((out, dur_secs))
    }
    fn fail(&self, message: String) {
        *self.failure.lock() = Some(message);
    }

    // Only contiguous writes are accepted; a missing segment must never turn into silent PCM.
    pub fn write_stereo_at(&self, start_frame: usize, pcm: &[f32]) -> Result<()> {
        anyhow::ensure!(pcm.len().is_multiple_of(2), "Invalid stereo PCM");
        let mut spool = self.spool.lock();
        anyhow::ensure!(
            start_frame == self.highest_frame.load(Ordering::Acquire),
            "Non-contiguous PCM write"
        );
        let end = start_frame
            .checked_add(pcm.len() / 2)
            .context("PCM length overflow")?;
        let wanted = u64::try_from(end)?
            .checked_mul(8)
            .context("PCM size overflow")?;
        let add = wanted.saturating_sub(spool.reserved_bytes);
        PCM_BYTES_USED
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(add)
                    .filter(|total| *total <= MAX_PCM_BYTES)
            })
            .map_err(|_| anyhow!("PCM cache exceeds the shared 8 GiB limit"))?;
        spool.reserved_bytes = wanted;
        let file = spool.file.as_mut().context("PCM cache closed")?;
        file.seek(SeekFrom::Start(start_frame as u64 * 8))?;
        file.write_all(bytemuck::cast_slice(pcm))?;
        self.highest_frame.store(end, Ordering::Release);
        drop(spool);
        {
            let mut analyzer = self.loudness.lock();
            analyzer.feed_stereo_interleaved(pcm);
            if let Some(lufs) = analyzer.integrated_lufs() {
                self.measured_lufs_bits
                    .store(lufs.to_bits(), Ordering::Release);
                self.measured_peak_bits
                    .store(analyzer.true_peak_db().to_bits(), Ordering::Release);
            }
        }
        if let Err(e) = self.refresh_pages() {
            self.fail(format!("PCM cache: {e}"));
            return Err(e);
        }
        Ok(())
    }
    pub fn append_stereo(&self, pcm: &[f32]) -> Result<()> {
        self.write_stereo_at(self.highest_frame.load(Ordering::Acquire), pcm)
    }

    fn refresh_pages(&self) -> Result<()> {
        let mut spool = self.spool.lock();
        let total = self.highest_frame.load(Ordering::Acquire);
        let active = self.active_chunk.load(Ordering::Relaxed);
        let first = active.saturating_sub(1);
        let end = first.saturating_add(pcm_chunk_budget());
        // Keep the old immutable snapshot readable while disk reads and allocations run.
        let current = Arc::clone(&*self.chunks.read());
        let mut expected =
            (first..end).take_while(|page| page.saturating_mul(CHUNK_FRAMES) < total);
        if current.keys().all(|&page| page >= first && page < end)
            && expected.all(|page| {
                let frames = total
                    .saturating_sub(page.saturating_mul(CHUNK_FRAMES))
                    .min(CHUNK_FRAMES);
                current
                    .get(&page)
                    .is_some_and(|pcm| pcm.len() == frames * 2)
            })
        {
            return Ok(());
        }
        let mut pages = (*current).clone();
        drop(current);
        let old_len = pages.len();
        pages.retain(|&k, _| k >= first && k < end);
        let mut changed = pages.len() != old_len;
        let file = spool.file.as_mut().context("PCM cache closed")?;
        for page in first..end {
            let start = page.saturating_mul(CHUNK_FRAMES);
            let frames = total.saturating_sub(start).min(CHUNK_FRAMES);
            if frames == 0 {
                break;
            }
            let len = frames * 2;
            if pages.get(&page).is_some_and(|v| v.len() == len) {
                continue;
            }
            let mut pcm = vec![0.0f32; len];
            file.seek(SeekFrom::Start(start as u64 * 8))?;
            file.read_exact(bytemuck::cast_slice_mut(&mut pcm))?;
            pages.insert(page, Arc::new(pcm));
            changed = true;
        }
        // Swap an immutable `Arc<HashMap>` pointer in nanoseconds; old snapshot drops outside the lock!
        if changed {
            let mut next_snap = Arc::new(pages);
            if let Some(mut live) = self.chunks.try_write() {
                std::mem::swap(&mut *live, &mut next_snap);
            }
            drop(next_snap);
        }
        Ok(())
    }

    /// Acquires an immutable snapshot of resident PCM pages ONCE per realtime output block.
    #[inline]
    pub fn try_snapshot_pages(&self) -> Option<PcmPageSnapshot> {
        match self.chunks.try_read() {
            Some(guard) => Some(Arc::clone(&*guard)),
            None => {
                self.lock_misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Lock-free 4-sample cubic window lookup against a per-block immutable [`PcmPageSnapshot`].
    #[inline]
    pub fn read_cubic_window_from(
        &self,
        snapshot: &PcmPageSnapshot,
        idx: usize,
    ) -> Option<[(f32, f32); 4]> {
        self.active_chunk
            .store(idx / CHUNK_FRAMES, Ordering::Relaxed);
        let fetch = |f_idx: usize| -> Option<(f32, f32)> {
            let off = (f_idx % CHUNK_FRAMES) * 2;
            let c = snapshot.get(&(f_idx / CHUNK_FRAMES))?;
            (off + 1 < c.len()).then(|| (c[off], c[off + 1]))
        };
        let Some(p1) = fetch(idx) else {
            self.missing_pages.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let p2 = fetch(idx + 1).unwrap_or(p1);
        let p0 = if idx > 0 {
            fetch(idx - 1).unwrap_or(p1)
        } else {
            p1
        };
        let p3 = fetch(idx + 2).unwrap_or(p2);
        Some([p0, p1, p2, p3])
    }

    pub fn has_frame(&self, frame_idx: usize) -> bool {
        let local = (frame_idx % CHUNK_FRAMES) * 2;
        self.chunks
            .read()
            .get(&(frame_idx / CHUNK_FRAMES))
            .is_some_and(|c| local + 1 < c.len())
    }
    pub fn request_seek_frame(&self, frame_idx: usize) {
        self.active_chunk
            .store(frame_idx / CHUNK_FRAMES, Ordering::Relaxed);
    }
    #[inline]
    pub fn read_frame(&self, frame_idx: usize) -> Option<(f32, f32)> {
        let chunk_idx = frame_idx / CHUNK_FRAMES;
        self.active_chunk.store(chunk_idx, Ordering::Relaxed);
        let local = (frame_idx % CHUNK_FRAMES) * 2;
        let Some(map) = self.chunks.try_read() else {
            self.lock_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let Some(data) = map.get(&chunk_idx) else {
            self.missing_pages.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        (local + 1 < data.len()).then(|| (data[local], data[local + 1]))
    }
    #[inline]
    pub fn read_cubic_window(&self, idx: usize) -> Option<[(f32, f32); 4]> {
        self.active_chunk
            .store(idx / CHUNK_FRAMES, Ordering::Relaxed);
        let Some(map) = self.chunks.try_read() else {
            self.lock_misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let fetch = |f_idx: usize| -> Option<(f32, f32)> {
            let off = (f_idx % CHUNK_FRAMES) * 2;
            let c = map.get(&(f_idx / CHUNK_FRAMES))?;
            (off + 1 < c.len()).then(|| (c[off], c[off + 1]))
        };
        let Some(p1) = fetch(idx) else {
            self.missing_pages.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let p2 = fetch(idx + 1).unwrap_or(p1);
        let p0 = if idx > 0 {
            fetch(idx - 1).unwrap_or(p1)
        } else {
            p1
        };
        let p3 = fetch(idx + 2).unwrap_or(p2);
        Some([p0, p1, p2, p3])
    }
    pub fn total_frames(&self) -> usize {
        let known = self.known_total_frames.load(Ordering::Acquire);
        if known > 0 {
            known
        } else {
            self.highest_frame.load(Ordering::Acquire)
        }
    }
    pub fn duration_secs(&self) -> f64 {
        let decoded = self.total_frames() as f64 / self.sample_rate as f64;
        if self.fully_loaded.load(Ordering::Acquire) && decoded > 0.0 {
            decoded
        } else {
            self.expected_duration_secs.max(decoded)
        }
    }
    pub fn buffered_fraction(&self) -> f32 {
        if self.fully_loaded.load(Ordering::Acquire) {
            return 1.0;
        }
        (self.highest_frame.load(Ordering::Acquire) as f64
            / self.sample_rate as f64
            / self.expected_duration_secs.max(1.0))
        .clamp(0.0, 1.0) as f32
    }

    pub fn read_stereo_range(&self, first: usize, end: usize) -> Result<Vec<f32>> {
        anyhow::ensure!(
            first < end && end <= self.highest_frame.load(Ordering::Acquire),
            "Этот участок ещё не декодирован"
        );
        let mut pcm = vec![0.0; (end - first) * 2];
        let mut spool = self.spool.lock();
        let file = spool.file.as_mut().context("PCM cache closed")?;
        file.seek(SeekFrom::Start(first as u64 * 8))?;
        file.read_exact(bytemuck::cast_slice_mut(&mut pcm))?;
        Ok(pcm)
    }
    pub fn extract_mono_16k(&self, max_secs: f64) -> (Vec<f32>, bool) {
        let fully = self.fully_loaded.load(Ordering::Acquire);
        let total = self.total_frames();
        let frames = ((max_secs.max(1.0) * self.sample_rate as f64) as usize).min(total);
        let mut spool = self.spool.lock();
        let Some(file) = spool.file.as_mut() else {
            return (Vec::new(), false);
        };
        if file.seek(SeekFrom::Start(0)).is_err() {
            return (Vec::new(), false);
        }
        let mut out = Vec::new();
        let mut block = vec![0.0f32; (CHUNK_FRAMES + 1) * 2];
        let mut next_out = 0u64;
        let output_frames = frames as u64 * 16000 / self.sample_rate as u64;
        for start in (0..frames).step_by(CHUNK_FRAMES) {
            let count = (frames - start).min(CHUNK_FRAMES);
            let read_count = (frames - start).min(count + 1);
            if file.seek(SeekFrom::Start(start as u64 * 8)).is_err()
                || file
                    .read_exact(bytemuck::cast_slice_mut(&mut block[..read_count * 2]))
                    .is_err()
            {
                return (Vec::new(), false);
            }
            while next_out < output_frames {
                let scaled = next_out * self.sample_rate as u64;
                let abs = (scaled / 16000) as usize;
                if abs >= start + count {
                    break;
                }
                let src = abs - start;
                let following = (src + 1).min(read_count - 1);
                let fraction = (scaled % 16000) as f32 / 16000.0;
                let v0 = (block[src * 2] + block[src * 2 + 1]) * 0.5;
                let v1 = (block[following * 2] + block[following * 2 + 1]) * 0.5;
                out.push(v0 + (v1 - v0) * fraction);
                next_out += 1;
            }
        }
        (out, fully)
    }
}

/// Декодирует произвольный аудиофайл (MP3, AAC/fMP4/M4A, OGG, FLAC, WAV) в interleaved stereo `f32` PCM.
pub fn decode_audio_bytes(bytes: Vec<u8>, ext_hint: Option<&str>) -> Result<(u32, Vec<f32>)> {
    let mut pcm = Vec::new();
    let sr = decode_audio(Box::new(Cursor::new(bytes)), ext_hint, None, |_, data| {
        pcm.extend_from_slice(data);
        Ok(())
    })?;
    Ok((sr, pcm))
}

static AUDIO_CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
    codecs
});

fn decode_audio(
    source: Box<dyn MediaSource>,
    ext_hint: Option<&str>,
    cancel: Option<&AtomicBool>,
    mut append: impl FnMut(u32, &[f32]) -> Result<()>,
) -> Result<u32> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }

    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .context("Symphonia не смогла распознать аудиоформат")?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("В потоке не найдена аудиодорожка"))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .context("В потоке отсутствуют параметры аудиокодека")?;
    let mut decoder = AUDIO_CODECS
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .context("Не удалось инициализировать аудиодекодер")?;

    let mut sample_rate = None;
    let mut interleaved = Vec::<f32>::new();
    let mut stereo = Vec::with_capacity(2 * 16_384);

    loop {
        anyhow::ensure!(
            !cancel.is_some_and(|flag| flag.load(Ordering::Acquire)),
            "Загрузка отменена"
        );
        let Some(packet) = format.next_packet().context("Повреждён аудиопоток")?
        else {
            break;
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = decoder
            .decode(&packet)
            .context("Не удалось декодировать аудиопакет")?;
        if decoded.samples_interleaved() == 0 {
            continue;
        }
        let rate = decoded.spec().rate();
        anyhow::ensure!(
            *sample_rate.get_or_insert(rate) == rate,
            "Изменение частоты дискретизации в аудиопотоке"
        );
        let channels = decoded.spec().channels().count().max(1);
        interleaved.resize(decoded.samples_interleaved(), 0.0);
        decoded.copy_to_slice_interleaved(&mut interleaved);
        for frame in interleaved.chunks_exact(channels) {
            let left = frame[0];
            let right = frame.get(1).copied().unwrap_or(left);
            stereo.push(if left.is_finite() { left } else { 0.0 });
            stereo.push(if right.is_finite() { right } else { 0.0 });
        }
        if stereo.len() >= 2 * 16_384 {
            append(rate, &stereo)?;
            stereo.clear();
        }
    }
    let rate = sample_rate.context("Декодирован пустой аудиопоток")?;
    if !stereo.is_empty() {
        append(rate, &stereo)?;
    }
    Ok(rate)
}

async fn decode_file_to_cache(
    path: PathBuf,
    ext: Option<String>,
    seconds: f64,
    cancel: Arc<AtomicBool>,
    temporary: Option<TemporaryAudio>,
) -> Result<Arc<TrackAudioBuffer>> {
    tokio::task::spawn_blocking(move || {
        let _temporary = temporary;
        let file = File::open(&path)
            .with_context(|| format!("Не удалось открыть аудиофайл {}", path.display()))?;
        let mut buffer = None::<Arc<TrackAudioBuffer>>;
        decode_audio(
            Box::new(file),
            ext.as_deref(),
            Some(&cancel),
            |rate, data| {
                if buffer.is_none() {
                    buffer = Some(TrackAudioBuffer::new(rate, seconds)?);
                }
                buffer
                    .as_ref()
                    .context("PCM cache missing")?
                    .append_stereo(data)
            },
        )?;
        let buffer = buffer.context("PCM cache missing")?;
        buffer.fully_loaded.store(true, Ordering::Release);
        Ok(buffer)
    })
    .await?
}

#[derive(Debug, Clone)]
pub struct ParsedHlsPlaylist {
    /// Необязательный init-сегмент (`#EXT-X-MAP:URI="..."`), обязательный для fMP4 / AAC HLS v7.
    pub init_map_url: Option<String>,
    init_map_range: Option<(u64, u64)>,
    pub segment_urls: Vec<String>,
    segment_ranges: Vec<Option<(u64, u64)>>,
    discontinuities: Vec<bool>,
    media_sequence: Option<u64>,
    /// Per-segment duration in seconds parsed from `#EXTINF:`.
    pub segment_durations: Vec<f64>,
    /// A finite VOD playlist ends with EXT-X-ENDLIST; without it SoundCloud may return a sliding window.
    pub end_list: bool,
}

fn hls_resource_url(base: &Url, raw: &str) -> Result<String> {
    let url = base
        .join(raw.trim().trim_matches('"'))
        .context("Invalid HLS resource URL")?;
    anyhow::ensure!(
        is_allowed_hls_scheme(&url) && url.username().is_empty() && url.password().is_none(),
        "HLS resource must use HTTPS"
    );
    Ok(url.into())
}

fn hls_attribute<'a>(mut text: &'a str, expected: &str) -> Option<&'a str> {
    while let Some((name, value)) = text.split_once('=') {
        let (value, rest) = if let Some(quoted) = value.strip_prefix('"') {
            let (value, rest) = quoted.split_once('"')?;
            (value, rest.strip_prefix(',').unwrap_or(rest))
        } else {
            value.split_once(',').unwrap_or((value, ""))
        };
        if name.trim() == expected {
            return Some(value);
        }
        text = rest;
    }
    None
}

fn hls_range(text: &str, previous_end: Option<u64>) -> Result<(u64, u64)> {
    let (length, offset) = text
        .split_once('@')
        .map_or((text, None), |(len, offset)| (len, Some(offset)));
    let length: u64 = length.parse().context("Invalid HLS range length")?;
    anyhow::ensure!(length > 0, "Empty HLS range");
    let start = match offset {
        Some(offset) => offset.parse().context("Invalid HLS range offset")?,
        None => previous_end.context("HLS range has no previous offset")?,
    };
    Ok((
        start,
        start.checked_add(length).context("HLS range overflow")?,
    ))
}

pub fn parse_m3u8_playlist(base_url: &str, m3u8_text: &str) -> Result<ParsedHlsPlaylist> {
    let base = Url::parse(base_url).context("Invalid HLS playlist URL")?;
    anyhow::ensure!(
        m3u8_text
            .lines()
            .next()
            .is_some_and(|line| line.trim() == "#EXTM3U"),
        "Invalid HLS playlist header"
    );
    const MAX_HLS_SEGMENTS: usize = 100_000;

    let mut init_map_url = None;
    let mut init_map_range = None;
    let mut segment_urls = Vec::new();
    let mut segment_ranges = Vec::<Option<(u64, u64)>>::new();
    let mut discontinuities = Vec::new();
    let mut segment_durations = Vec::new();
    let mut media_sequence = None;
    let mut next_dur = None;
    let mut next_range = None;
    let mut discontinuity = false;
    let mut end_list = false;

    for raw_line in m3u8_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let uri = hls_resource_url(
                &base,
                hls_attribute(rest, "URI").context("HLS init URI missing")?,
            )?;
            let range = hls_attribute(rest, "BYTERANGE")
                .map(|text| hls_range(text, None))
                .transpose()?;
            anyhow::ensure!(
                init_map_url
                    .as_ref()
                    .is_none_or(|old| *old == uri && init_map_range == range),
                "HLS changes its initialization segment mid-track"
            );
            anyhow::ensure!(
                segment_urls.is_empty() || init_map_url.is_some(),
                "HLS introduces an initialization segment mid-track"
            );
            init_map_url = Some(uri);
            init_map_range = range;
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            anyhow::ensure!(
                next_dur.is_none() && !end_list,
                "Unexpected HLS duration tag"
            );
            let duration: f64 = rest
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .parse()
                .context("Invalid HLS duration")?;
            anyhow::ensure!(
                duration.is_finite() && duration > 0.0,
                "Invalid HLS duration"
            );
            next_dur = Some(duration);
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            anyhow::ensure!(
                hls_attribute(rest, "METHOD") == Some("NONE"),
                "Encrypted HLS is unsupported"
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            anyhow::ensure!(
                next_range.is_none() && !end_list,
                "Unexpected HLS range tag"
            );
            next_range = Some(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            media_sequence = Some(rest.parse().context("Invalid HLS media sequence")?);
            continue;
        }
        if line.starts_with('#') {
            if line == "#EXT-X-ENDLIST" {
                end_list = true;
            } else if line == "#EXT-X-DISCONTINUITY" {
                discontinuity = true;
            } else if line == "#EXT-X-GAP" {
                return Err(anyhow!("HLS playlist contains a missing segment"));
            }
            continue;
        }
        anyhow::ensure!(
            !end_list && segment_urls.len() < MAX_HLS_SEGMENTS,
            "Unexpected HLS segment or playlist exceeds limit"
        );
        let url = hls_resource_url(&base, line)?;
        let previous_end = (segment_urls.last() == Some(&url))
            .then(|| segment_ranges.last().copied().flatten().map(|(_, end)| end))
            .flatten();
        segment_ranges.push(
            next_range
                .take()
                .map(|text| hls_range(text, previous_end))
                .transpose()?,
        );
        segment_urls.push(url);
        segment_durations.push(next_dur.take().context("HLS segment duration missing")?);
        discontinuities.push(std::mem::take(&mut discontinuity));
    }

    anyhow::ensure!(
        next_dur.is_none() && next_range.is_none() && !discontinuity,
        "Incomplete final HLS segment"
    );
    Ok(ParsedHlsPlaylist {
        init_map_url,
        init_map_range,
        segment_urls,
        segment_ranges,
        discontinuities,
        media_sequence,
        segment_durations,
        end_list,
    })
}

struct TemporaryAudio(PathBuf);

impl Drop for TemporaryAudio {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Запускает мгновенный стриминг трека (локальный файл ПК / оффлайн-кэш / Progressive MP3 / HLS с перемоткой по декодированному кэшу и обновлением CDN-ссылок).
pub async fn start_streaming_track(
    api: Arc<SoundCloudApi>,
    track: Track,
    cancel_flag: Arc<AtomicBool>,
) -> Result<Arc<TrackAudioBuffer>> {
    start_streaming_track_with_preference(api, track, cancel_flag, false).await
}

pub(crate) async fn start_streaming_track_with_preference(
    api: Arc<SoundCloudApi>,
    track: Track,
    cancel_flag: Arc<AtomicBool>,
    prefer_progressive: bool,
) -> Result<Arc<TrackAudioBuffer>> {
    let wait_for_cancellation = async {
        while !cancel_flag.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::select! {
        biased;
        () = wait_for_cancellation => Err(anyhow!("Загрузка отменена")),
        result = prepare_track(api, track, cancel_flag.clone(), prefer_progressive) => result,
    }
}

async fn prepare_track(
    api: Arc<SoundCloudApi>,
    track: Track,
    cancel_flag: Arc<AtomicBool>,
    prefer_progressive: bool,
) -> Result<Arc<TrackAudioBuffer>> {
    let expected_secs = (track.duration_ms() as f64 / 1000.0).max(1.0);
    let duration_known = track.duration_ms() > 0;

    // 0. Локальный файл с ПК пользователя
    if let Some(ref local_p) = track.local_path {
        let path = PathBuf::from(local_p);
        anyhow::ensure!(path.is_file(), "Локальный аудиофайл не найден");
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_owned);
        return decode_file_to_cache(path, ext, expected_secs, cancel_flag, None).await;
    }

    // 1. Оффлайн-кэш на диске
    if let Some(offline_path) = api.storage().get_offline_track_path(track.id) {
        let ext = offline_path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_owned);
        if let Ok(buffer) =
            decode_file_to_cache(offline_path, ext, expected_secs, cancel_flag.clone(), None).await
            && (!duration_known || buffer.duration_secs() + 3.0 >= expected_secs * 0.98)
        {
            return Ok(buffer);
        }
        tracing::warn!(
            track_id = track.id,
            "Ignoring incomplete offline audio; using online source"
        );
    }

    // 2. Разрешаем упорядоченный список доступных CDN-потоков через SoundCloud API v2
    let data_saver = api.net().config().data_saver_mode;
    let mut candidates = api.resolve_stream_candidates(&track, data_saver).await?;
    if prefer_progressive {
        candidates.sort_by_key(|(_, is_hls, _)| *is_hls);
    }
    let net = api.net();

    let mut first_start_err: Option<String> = None;
    let mut last_start_err: Option<String> = None;

    let mut candidates: std::collections::VecDeque<_> = candidates.into();
    let mut refreshed = false;
    let mut cand_idx = 0usize;
    loop {
        if candidates.is_empty() {
            if refreshed || cancel_flag.load(Ordering::Relaxed) {
                break;
            }
            refreshed = true;
            if let Ok(fresh) = api.resolve_fresh_stream_candidates(&track, data_saver).await {
                candidates.extend(fresh);
            }
        }
        let Some((cand_url, is_hls, ext_hint)) = candidates.pop_front() else {
            break;
        };
        cand_idx += 1;
        if cancel_flag.load(Ordering::Relaxed) {
            anyhow::bail!("Загрузка трека отменена");
        }
        if !is_hls {
            let res: Result<Arc<TrackAudioBuffer>> = async {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos();
                let id = SPOOL_ID.fetch_add(1, Ordering::Relaxed);
                let audio = TemporaryAudio(std::env::temp_dir().join(format!(
                    "rustsound-source-{}-{stamp}-{id}.tmp",
                    std::process::id()
                )));
                tokio::time::timeout(
                    std::time::Duration::from_secs(20),
                    net.download_to_file(&cand_url, &audio.0, |_, _| {}),
                )
                .await
                .map_err(|_| anyhow!("Превышено время старта progressive-потока (20с)"))?
                .map_err(|e| {
                    let cat = rc_net::classify_network_error(&format!("{e:#}"));
                    anyhow!("Progressive download failed ({cat})")
                })?;
                let buffer = decode_file_to_cache(
                    audio.0.clone(),
                    Some(ext_hint.clone()),
                    expected_secs,
                    cancel_flag.clone(),
                    Some(audio),
                )
                .await?;
                anyhow::ensure!(
                    !duration_known || buffer.duration_secs() + 3.0 >= expected_secs * 0.98,
                    "CDN вернул неполный аудиофайл"
                );
                Ok(buffer)
            }
            .await;

            match res {
                Ok(buf) => return Ok(buf),
                Err(err) => {
                    let msg = format!("candidate[{cand_idx}](progressive/{ext_hint}): {err}");
                    tracing::warn!("{msg}");
                    if first_start_err.is_none() {
                        first_start_err = Some(msg.clone());
                    }
                    last_start_err = Some(msg);
                    continue;
                }
            }
        }

        // 3. HLS: decode in order; seek within decoded disk cache; refresh expired CDN URLs.
        let mut stream_url = cand_url;
        let initial_res = match tokio::time::timeout(
            std::time::Duration::from_secs(20),
            initial_hls_data(&net, &stream_url, &ext_hint, &cancel_flag),
        ).await.unwrap_or_else(|_| Err(anyhow!("Превышено время загрузки HLS"))) {
            Ok(data) => Ok(data),
            Err(first_err) => {
                if cancel_flag.load(Ordering::Relaxed) {
                    anyhow::bail!("Загрузка трека отменена");
                }
                tracing::warn!(
                    candidate = cand_idx,
                    ext = %ext_hint,
                    err = %first_err,
                    "Initial HLS start failed, refreshing signed URL"
                );
                // Refresh once for matching format before falling back to next transcoding candidate
                if let Ok(fresh_list) = api.resolve_fresh_stream_candidates(&track, data_saver).await
                    && let Some((fresh_url, true, _)) = fresh_list
                        .into_iter()
                        .find(|(_, hls, hint)| *hls && hint == &ext_hint)
                {
                    stream_url = fresh_url;
                    tokio::time::timeout(
                        std::time::Duration::from_secs(20),
                        initial_hls_data(&net, &stream_url, &ext_hint, &cancel_flag),
                    )
                        .await
                        .unwrap_or_else(|_| Err(anyhow!("Превышено время загрузки HLS")))
                        .map_err(|e2| {
                            anyhow!("first: {first_err}; retry: {e2}")
                        })
                } else {
                    Err(first_err)
                }
            }
        };

        let (parsed, init_bytes, initial_bytes, first_count) = match initial_res {
            Ok(data) => data,
            Err(err) => {
                let msg = format!("candidate[{cand_idx}](hls/{ext_hint}): {err}");
                tracing::warn!("{msg}");
                if first_start_err.is_none() {
                    first_start_err = Some(msg.clone());
                }
                last_start_err = Some(msg);
                continue;
            }
        };

        let ext_owned = if parsed.init_map_url.is_some() {
            "mp4".to_string()
        } else {
            ext_hint.clone()
        };
        let ext_for_first = ext_owned.clone();
        let decode_res = tokio::task::spawn_blocking(move || {
            decode_audio_bytes(initial_bytes, Some(&ext_for_first))
        })
        .await;
        let (sr, first_pcm) = match decode_res.map_err(anyhow::Error::from).and_then(|result| result) {
            Ok(v) => v,
            Err(err) => {
                let msg = format!("candidate[{cand_idx}](hls/{ext_hint} decode): {err}");
                if first_start_err.is_none() {
                    first_start_err = Some(msg.clone());
                }
                last_start_err = Some(msg);
                continue;
            }
        };
        let first_expected: f64 = parsed.segment_durations[..first_count].iter().sum();
        if first_pcm.is_empty()
            || first_pcm.len() as f64 / 2.0 / sr as f64 + 0.15 < first_expected * 0.97
        {
            let msg = format!("candidate[{cand_idx}](hls/{ext_hint}): Incomplete initial HLS decode");
            if first_start_err.is_none() {
                first_start_err = Some(msg.clone());
            }
            last_start_err = Some(msg);
            continue;
        }
        let buf = tokio::task::spawn_blocking(move || -> Result<Arc<TrackAudioBuffer>> {
            let buf = TrackAudioBuffer::new(sr, expected_secs)?;
            buf.append_stereo(&first_pcm)?;
            Ok(buf)
        })
        .await??;

        let api_bg = api.clone();
        let track_bg = track.clone();
        let ext_hint_bg = ext_hint.clone();
        spawn_hls_background_loader(
            buf.clone(),
            net.clone(),
            stream_url,
            parsed,
            init_bytes,
            ext_owned,
            first_count,
            expected_secs,
            duration_known,
            cancel_flag,
            move || {
                let api_c = api_bg.clone();
                let track_c = track_bg.clone();
                let ext_c = ext_hint_bg.clone();
                async move {
                    let list = tokio::time::timeout(
                        Duration::from_secs(20),
                        api_c.resolve_fresh_stream_candidates(&track_c, data_saver),
                    )
                    .await
                    .map_err(|_| anyhow!("refresh timeout"))??;
                    list.into_iter()
                        .find(|(_, is_hls, hint)| *is_hls && hint == &ext_c)
                        .map(|(u, _, _)| u)
                        .ok_or_else(|| anyhow!("matching HLS format unavailable"))
                }
            },
        );
        return Ok(buf);
    }

    match (first_start_err, last_start_err) {
        (Some(first), Some(last)) if first != last => {
            Err(anyhow!("Audio start failed (first: {first}; last: {last})"))
        }
        (Some(first), _) => Err(anyhow!("Audio start failed ({first})")),
        _ => Err(anyhow!("Audio start failed: нет доступных потоков")),
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_hls_background_loader<F, Fut>(
    buf_bg: Arc<TrackAudioBuffer>,
    net: Arc<NetClient>,
    mut stream_url: String,
    mut parsed: ParsedHlsPlaylist,
    mut init_bytes: Vec<u8>,
    ext_owned: String,
    first_count: usize,
    expected_secs: f64,
    duration_known: bool,
    cancel_flag: Arc<AtomicBool>,
    refresh_url: F,
) where
    F: Fn() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<String>> + Send + 'static,
{
    tokio::spawn(async move {
        let mut cursor = first_count;
        let mut failures = 0usize;
        let mut renewals = 0usize;
        let mut first_err_cat: Option<String> = None;
        let mut last_err_cat: Option<String> = None;

        let mut record_err = |cat: String| {
            if first_err_cat.is_none() {
                first_err_cat = Some(cat.clone());
            }
            last_err_cat = Some(cat);
        };

        loop {
            if cancel_flag.load(Ordering::Relaxed)
                || buf_bg.cancelled.load(Ordering::Relaxed)
                || buf_bg.failure().is_some()
            {
                return;
            }
            if cursor >= parsed.segment_urls.len() {
                let listed: f64 = parsed.segment_durations.iter().sum();
                if parsed.end_list || (duration_known && listed >= expected_secs * 0.98) {
                    if duration_known && listed + 3.0 < expected_secs * 0.98 {
                        buf_bg.fail("HLS: сервер вернул неполный трек (плейлист короче заявленной длительности).".into());
                        return;
                    }
                    buf_bg.known_total_frames.store(
                        buf_bg.highest_frame.load(Ordering::Acquire),
                        Ordering::Release,
                    );
                    buf_bg.fully_loaded.store(true, Ordering::Release);
                    return;
                }
                sleep_cancellable(Duration::from_secs(1), &cancel_flag).await;
                if cancel_flag.load(Ordering::Relaxed) {
                    return;
                }
                match load_hls_playlist(&net, &stream_url, &cancel_flag).await {
                    Ok(fresh) => {
                        if let Ok(new_init) = load_hls_init(&net, &fresh, &cancel_flag).await
                            && new_init == init_bytes
                            && merge_hls_playlist(&mut parsed, fresh).is_ok()
                            && (cursor < parsed.segment_urls.len() || parsed.end_list)
                        {
                            init_bytes = new_init;
                            failures = 0;
                            continue;
                        }
                        record_err("manifest: sequence/init mismatch".to_string());
                    }
                    Err(e) => {
                        record_err(format!("manifest: {e}"));
                    }
                }
                failures += 1;
            } else {
                let end = hls_batch_end(&parsed, &ext_owned, cursor);
                let mut bytes = init_bytes.clone();
                let mut seg_err: Option<SegmentError> = None;
                for segment in cursor..end {
                    match fetch_segment_status(
                        &net,
                        &parsed.segment_urls[segment],
                        parsed.segment_ranges[segment],
                        &cancel_flag,
                    )
                    .await
                    {
                        Ok(chunk) => bytes.extend_from_slice(&chunk),
                        Err(err) => {
                            seg_err = Some(err);
                            break;
                        }
                    }
                }

                if let Some(err) = seg_err {
                    if matches!(err, SegmentError::Cancelled) {
                        return;
                    }
                    let cat = format!("segment[{cursor}]: {err}");
                    tracing::warn!("{cat}");
                    record_err(cat);
                    match err {
                        SegmentError::Expired(_) if renewals < 4 => {
                            renewals += 1;
                            if let Ok(new_url) = refresh_url().await
                                && let Ok(fresh) =
                                    load_hls_playlist(&net, &new_url, &cancel_flag).await
                                && fresh.init_map_url.is_some() == parsed.init_map_url.is_some()
                                && let Ok(new_init) =
                                    load_hls_init(&net, &fresh, &cancel_flag).await
                                && new_init == init_bytes
                                && merge_hls_playlist(&mut parsed, fresh).is_ok()
                            {
                                stream_url = new_url;
                                init_bytes = new_init;
                                continue;
                            }
                            failures += 1;
                        }
                        SegmentError::RateLimited(retry_after) => {
                            let wait_secs = retry_after.unwrap_or(2).clamp(1, 8);
                            sleep_cancellable(Duration::from_secs(wait_secs), &cancel_flag).await;
                            failures += 1;
                        }
                        _ => {
                            failures += 1;
                        }
                    }
                } else {
                    let ext = ext_owned.clone();
                    let target = buf_bg.clone();
                    let batch_expected: f64 = parsed.segment_durations[cursor..end].iter().sum();
                    let decoded = tokio::task::spawn_blocking(move || -> Result<()> {
                        let (rate, pcm) = decode_audio_bytes(bytes, Some(&ext))?;
                        anyhow::ensure!(
                            rate == target.sample_rate && !pcm.is_empty(),
                            "Invalid HLS PCM batch"
                        );
                        anyhow::ensure!(
                            pcm.len() as f64 / 2.0 / rate as f64 + 0.15 >= batch_expected * 0.97,
                            "Incomplete HLS PCM batch"
                        );
                        target.append_stereo(&pcm)
                    })
                    .await;
                    match decoded {
                        Ok(Ok(())) => {
                            cursor = end;
                            failures = 0;
                            continue;
                        }
                        Ok(Err(e)) => {
                            record_err(format!("decode[{cursor}]: {e}"));
                            failures += 1;
                        }
                        Err(e) => {
                            record_err(format!("decode_task[{cursor}]: {e}"));
                            failures += 1;
                        }
                    }
                }
            }

            if failures >= 3 {
                let diag = match (first_err_cat, last_err_cat) {
                    (Some(f), Some(l)) if f != l => format!("первая: {f}; последняя: {l}"),
                    (Some(f), _) => f,
                    _ => "неизвестный сбой".to_string(),
                };
                buf_bg.fail(format!(
                    "HLS: поток остановлен после повторов ({diag}). Перезапустите трек."
                ));
                return;
            }

            // Refresh signed CDN URLs without changing the order of already decoded segments.
            if let Ok(new_url) = refresh_url().await
                && let Ok(fresh) = load_hls_playlist(&net, &new_url, &cancel_flag).await
                && fresh.init_map_url.is_some() == parsed.init_map_url.is_some()
                && let Ok(new_init) = load_hls_init(&net, &fresh, &cancel_flag).await
                && new_init == init_bytes
                && merge_hls_playlist(&mut parsed, fresh).is_ok()
            {
                stream_url = new_url;
                init_bytes = new_init;
            }
            sleep_cancellable(Duration::from_millis(500), &cancel_flag).await;
        }
    });
}

async fn sleep_cancellable(dur: Duration, cancel_flag: &AtomicBool) {
    let end = tokio::time::Instant::now() + dur;
    while tokio::time::Instant::now() < end {
        if cancel_flag.load(Ordering::Relaxed) {
            return;
        }
        let step = end
            .saturating_duration_since(tokio::time::Instant::now())
            .min(Duration::from_millis(50));
        tokio::time::sleep(step).await;
    }
}

fn is_allowed_hls_scheme(url: &Url) -> bool {
    #[cfg(test)]
    if url.scheme() == "http" && url.host_str() == Some("127.0.0.1") {
        return true;
    }
    url.scheme() == "https"
}

async fn load_hls_playlist(
    net: &Arc<NetClient>,
    url: &str,
    cancel_flag: &AtomicBool,
) -> Result<ParsedHlsPlaylist> {
    let mut url = Url::parse(url).context("manifest: invalid URL")?;
    for _ in 0..4 {
        if cancel_flag.load(Ordering::Relaxed) {
            anyhow::bail!("manifest: cancelled");
        }
        anyhow::ensure!(
            is_allowed_hls_scheme(&url),
            "manifest: HLS playlist must use HTTPS"
        );
        let r = tokio::time::timeout(Duration::from_secs(20), net.get_bytes(url.as_str(), &[]))
            .await
            .map_err(|_| anyhow!("manifest: timeout"))?
            .map_err(|e| {
                let cat = rc_net::classify_network_error(&format!("{e:#}"));
                anyhow!("manifest: {cat}")
            })?;
        match r.status.as_u16() {
            401 | 403 => anyhow::bail!("manifest: HTTP {} (expired/forbidden)", r.status.as_u16()),
            404 => anyhow::bail!("manifest: HTTP 404 (not found)"),
            429 => anyhow::bail!("manifest: HTTP 429 (rate limited)"),
            code if !r.status.is_success() => anyhow::bail!("manifest: HTTP {code}"),
            _ => {}
        }
        let text = r.text().map_err(|_| anyhow!("manifest: invalid UTF-8"))?;
        anyhow::ensure!(
            text.trim_start().starts_with("#EXTM3U"),
            "manifest: invalid #EXTM3U header"
        );
        if let Some(variant) = choose_hls_variant(&text) {
            url = Url::parse(&hls_resource_url(&url, variant)?)?;
            continue;
        }
        let parsed = parse_m3u8_playlist(url.as_str(), &text)?;
        anyhow::ensure!(
            !parsed.segment_urls.is_empty(),
            "manifest: empty or unsupported HLS playlist"
        );
        return Ok(parsed);
    }
    Err(anyhow!("manifest: too many HLS playlist levels"))
}

fn choose_hls_variant(text: &str) -> Option<&str> {
    let mut audio = None;
    let mut variant = None;
    let mut accept_uri = false;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") {
            if hls_attribute(rest, "TYPE") == Some("AUDIO")
                && let Some(uri) = hls_attribute(rest, "URI")
            {
                if hls_attribute(rest, "DEFAULT") == Some("YES") {
                    return Some(uri);
                }
                audio.get_or_insert(uri);
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            accept_uri = hls_attribute(rest, "RESOLUTION").is_none();
        } else if !line.starts_with('#') && accept_uri {
            variant.get_or_insert(line);
            accept_uri = false;
        }
    }
    audio.or(variant)
}

fn hls_batch_end(list: &ParsedHlsPlaylist, ext: &str, start: usize) -> usize {
    let mut end = start + 1;
    if end < list.segment_urls.len()
        && ext != "ogg"
        && ext != "opus"
        && ext != "wav"
        && !list.discontinuities[end]
    {
        end += 1;
    }
    end
}

async fn initial_hls_data(
    net: &Arc<NetClient>,
    url: &str,
    ext: &str,
    cancel_flag: &AtomicBool,
) -> Result<(ParsedHlsPlaylist, Vec<u8>, Vec<u8>, usize)> {
    let parsed = load_hls_playlist(net, url, cancel_flag).await?;
    let init = load_hls_init(net, &parsed, cancel_flag).await?;
    let first_count = hls_batch_end(&parsed, ext, 0);
    let mut bytes = init.clone();
    for index in 0..first_count {
        bytes.extend_from_slice(
            &fetch_segment_checked(
                net,
                &parsed.segment_urls[index],
                parsed.segment_ranges[index],
                cancel_flag,
            )
            .await
            .with_context(|| format!("segment[{index}]"))?,
        );
    }
    Ok((parsed, init, bytes, first_count))
}

async fn load_hls_init(
    net: &Arc<NetClient>,
    parsed: &ParsedHlsPlaylist,
    cancel_flag: &AtomicBool,
) -> Result<Vec<u8>> {
    match &parsed.init_map_url {
        Some(url) => Ok(
            fetch_segment_checked(net, url, parsed.init_map_range, cancel_flag)
                .await
                .context("init segment")?
                .to_vec(),
        ),
        None => Ok(Vec::new()),
    }
}
fn segment_key(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw) else {
        return raw.to_owned();
    };
    let identity: Vec<_> = url
        .query_pairs()
        .filter(|(key, _)| {
            let key = key.to_ascii_lowercase();
            !matches!(
                key.as_str(),
                "policy" | "signature" | "expires" | "key-pair-id" | "token"
            ) && !key.starts_with("x-amz-")
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    url.set_fragment(None);
    if !identity.is_empty() {
        url.query_pairs_mut().extend_pairs(identity);
    }
    url.into()
}
fn merge_hls_playlist(old: &mut ParsedHlsPlaylist, fresh: ParsedHlsPlaylist) -> Result<()> {
    // Match overlapping suffix/prefix, never append a disjoint window with an unknown gap.
    anyhow::ensure!(
        old.init_map_url.is_some() == fresh.init_map_url.is_some(),
        "HLS init map type changed"
    );
    anyhow::ensure!(
        old.init_map_range == fresh.init_map_range
            && old.init_map_url.as_ref().map(|url| segment_key(url))
                == fresh.init_map_url.as_ref().map(|url| segment_key(url)),
        "HLS initialization segment changed during playback"
    );
    let keys = |list: &ParsedHlsPlaylist| {
        list.segment_urls
            .iter()
            .zip(&list.segment_ranges)
            .map(|(url, range)| (segment_key(url), *range))
            .collect::<Vec<_>>()
    };
    let old_keys = keys(old);
    let new_keys = keys(&fresh);
    let start = if let (Some(first), Some(next)) = (old.media_sequence, fresh.media_sequence) {
        usize::try_from(
            next.checked_sub(first)
                .context("HLS media sequence moved backwards")?,
        )?
    } else {
        let unique = |keys: &[(String, Option<(u64, u64)>)]| {
            keys.iter().collect::<std::collections::HashSet<_>>().len() == keys.len()
        };
        anyhow::ensure!(
            unique(&old_keys) && unique(&new_keys),
            "Ambiguous HLS segment identities"
        );
        let overlap = (1..=old_keys.len().min(new_keys.len()))
            .rev()
            .find(|&n| old_keys[old_keys.len() - n..] == new_keys[..n])
            .context("HLS playlist changed without overlap")?;
        old_keys.len() - overlap
    };
    anyhow::ensure!(
        start < old_keys.len() && fresh.segment_urls.len() >= old_keys.len() - start,
        "HLS playlist lost its overlapping tail"
    );
    let overlap = old_keys.len() - start;
    anyhow::ensure!(
        old_keys[start..] == new_keys[..overlap],
        "HLS segment identities changed"
    );
    anyhow::ensure!(
        old.discontinuities[start..] == fresh.discontinuities[..overlap]
            && old.segment_durations[start..]
                .iter()
                .zip(&fresh.segment_durations[..overlap])
                .all(|(old, new)| (old - new).abs() <= 0.001),
        "HLS overlapping segment metadata changed"
    );
    anyhow::ensure!(
        start.saturating_add(fresh.segment_urls.len()) <= 100_000,
        "HLS playlist exceeds segment limit"
    );
    for (i, url) in fresh.segment_urls.into_iter().enumerate() {
        if i < overlap {
            old.segment_urls[start + i] = url;
        } else {
            old.segment_urls.push(url);
            old.segment_durations.push(fresh.segment_durations[i]);
            old.segment_ranges.push(fresh.segment_ranges[i]);
            old.discontinuities.push(fresh.discontinuities[i]);
        }
    }
    old.end_list = fresh.end_list;
    old.init_map_url = fresh.init_map_url;
    old.init_map_range = fresh.init_map_range;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SegmentError {
    Expired(u16),
    NotFound,
    RateLimited(Option<u64>),
    ByteRangeMismatch { expected: String, actual: String },
    Timeout,
    Network(String),
    HttpStatus(u16),
    EmptyBody,
    Cancelled,
}

impl std::fmt::Display for SegmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Expired(code) => write!(f, "HTTP {code} (expired/forbidden)"),
            Self::NotFound => write!(f, "HTTP 404 (segment not found)"),
            Self::RateLimited(Some(s)) => write!(f, "HTTP 429 (Retry-After {s}s)"),
            Self::RateLimited(None) => write!(f, "HTTP 429 (rate limited)"),
            Self::ByteRangeMismatch { expected, actual } => {
                write!(f, "byte range mismatch (expected {expected}, got {actual})")
            }
            Self::Timeout => write!(f, "timeout"),
            Self::Network(cat) => write!(f, "network ({cat})"),
            Self::HttpStatus(code) => write!(f, "HTTP {code}"),
            Self::EmptyBody => write!(f, "empty segment body"),
            Self::Cancelled => write!(f, "cancelled"),
        }
    }
}

fn parse_retry_after(headers: &http::HeaderMap) -> Option<u64> {
    headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

async fn fetch_segment_status(
    net: &Arc<NetClient>,
    url: &str,
    range: Option<(u64, u64)>,
    cancel_flag: &AtomicBool,
) -> std::result::Result<Bytes, SegmentError> {
    let header = range.map(|(start, end)| format!("bytes={start}-{}", end - 1));
    let headers = header.as_deref().map(|value| [("Range", value)]);
    let mut last_err = SegmentError::Timeout;

    for attempt in 0..3 {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err(SegmentError::Cancelled);
        }
        match tokio::time::timeout(
            Duration::from_secs(15),
            net.get_bytes(url, headers.as_ref().map_or(&[], |h| &h[..])),
        )
        .await
        {
            Ok(Ok(r)) => {
                let code = r.status.as_u16();
                if r.status.is_success() {
                    if r.body.is_empty() {
                        last_err = SegmentError::EmptyBody;
                    } else if let Some((start, end)) = range {
                        let expected = format!("bytes {start}-{}/", end - 1);
                        let actual_cr = r
                            .headers
                            .get("content-range")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("missing");
                        if code != 206
                            || r.body.len() as u64 != end - start
                            || !actual_cr.starts_with(&expected)
                        {
                            return Err(SegmentError::ByteRangeMismatch {
                                expected: format!("206 {expected} ({}B)", end - start),
                                actual: format!("{code} {actual_cr} ({}B)", r.body.len()),
                            });
                        }
                        return Ok(r.body);
                    } else {
                        return Ok(r.body);
                    }
                } else {
                    match code {
                        401 | 403 => return Err(SegmentError::Expired(code)),
                        404 => return Err(SegmentError::NotFound),
                        429 => {
                            let ra = parse_retry_after(&r.headers);
                            last_err = SegmentError::RateLimited(ra);
                            if attempt < 2 {
                                let secs = ra.unwrap_or(1).clamp(1, 5);
                                sleep_cancellable(Duration::from_secs(secs), cancel_flag).await;
                                continue;
                            }
                            return Err(last_err);
                        }
                        500..=599 => {
                            last_err = SegmentError::HttpStatus(code);
                        }
                        _ => return Err(SegmentError::HttpStatus(code)),
                    }
                }
            }
            Ok(Err(e)) => {
                let cat = rc_net::classify_network_error(&format!("{e:#}")).to_string();
                last_err = SegmentError::Network(cat);
            }
            Err(_) => {
                last_err = SegmentError::Timeout;
            }
        }
        if attempt < 2 {
            sleep_cancellable(Duration::from_millis(250 * (attempt as u64 + 1)), cancel_flag)
                .await;
        }
    }
    Err(last_err)
}

async fn fetch_segment_checked(
    net: &Arc<NetClient>,
    url: &str,
    range: Option<(u64, u64)>,
    cancel_flag: &AtomicBool,
) -> Result<Bytes> {
    fetch_segment_status(net, url, range, cancel_flag)
        .await
        .map_err(|err| anyhow!("HLS сегмент: {err}"))
}

/// Полностью скачивает трек в оффлайн-библиотеку (в `.mp3` с ID3v2.3 или `.m4a` с MP4 `ilst` тегами и обложкой).
pub async fn download_track_offline(
    api: Arc<SoundCloudApi>,
    track: Track,
    export_to: Option<PathBuf>,
) -> Result<PathBuf> {
    let download_timeout = Duration::from_secs((track.duration_ms() / 1000).clamp(180, 1200));
    let no_cancel = AtomicBool::new(false);
    let (raw_bytes, actual_ext, art_bytes) = tokio::time::timeout(download_timeout, async {
        // Offline downloads always prefer full quality (not Data Saver 64k Opus).
        let (mut stream_url, is_hls, ext_hint) = api
            .resolve_stream_candidates(&track, false)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("Нет доступного потока для офлайн-скачивания"))?;
        let net = api.net();
        let (raw, ext) = if !is_hls {
            let r = net.get_bytes(&stream_url, &[]).await?;
            anyhow::ensure!(r.status.is_success(), "Audio HTTP {}", r.status);
            (r.body.to_vec(), ext_hint)
        } else {
            let first = async {
                let parsed = load_hls_playlist(&net, &stream_url, &no_cancel).await?;
                let init = load_hls_init(&net, &parsed, &no_cancel).await?;
                Ok::<_, anyhow::Error>((parsed, init))
            };
            let (mut parsed, mut all) = match first.await {
                Ok(initial) => initial,
                Err(_) => {
                    let (fresh, hls, fresh_hint) = api
                        .resolve_stream_candidates(&track, false)
                        .await?
                        .into_iter()
                        .next()
                        .ok_or_else(|| anyhow!("Нет доступного потока"))?;
                    anyhow::ensure!(hls && fresh_hint == ext_hint, "HLS stream format changed");
                    stream_url = fresh;
                    let parsed = load_hls_playlist(&net, &stream_url, &no_cancel).await?;
                    let init = load_hls_init(&net, &parsed, &no_cancel).await?;
                    (parsed, init)
                }
            };
            let ext = if parsed.init_map_url.is_some() {
                "m4a".to_string()
            } else {
                ext_hint.clone()
            };
            let init_len = all.len();
            let mut cursor = 0;
            let mut stale = 0;
            let mut renewals = 0;
            loop {
                while cursor < parsed.segment_urls.len() {
                    anyhow::ensure!(
                        !parsed.discontinuities[cursor],
                        "Офлайн-загрузка HLS с разрывом потока пока не поддерживается"
                    );
                    let b = match fetch_segment_status(
                        &net,
                        &parsed.segment_urls[cursor],
                        parsed.segment_ranges[cursor],
                        &no_cancel,
                    )
                    .await
                    {
                        Ok(bytes) => bytes,
                        Err(SegmentError::Expired(_)) if renewals < 3 => {
                            renewals += 1;
                            let (fresh_url, hls, fresh_hint) = api
                                .resolve_stream_candidates(&track, false)
                                .await?
                                .into_iter()
                                .find(|(_, hls, hint)| *hls && hint == &ext_hint)
                                .ok_or_else(|| anyhow!("HLS stream format changed"))?;
                            anyhow::ensure!(
                                hls && fresh_hint == ext_hint,
                                "HLS stream format changed"
                            );
                            let fresh = load_hls_playlist(&net, &fresh_url, &no_cancel).await?;
                            let new_init = load_hls_init(&net, &fresh, &no_cancel).await?;
                            anyhow::ensure!(
                                new_init.as_slice() == &all[..init_len],
                                "HLS initialization changed"
                            );
                            merge_hls_playlist(&mut parsed, fresh)?;
                            stream_url = fresh_url;
                            continue;
                        }
                        Err(err) => {
                            return Err(anyhow!(
                                "Не удалось скачать сегмент[{cursor}] офлайн-трека: {err}"
                            ));
                        }
                    };
                    anyhow::ensure!(
                        all.len().saturating_add(b.len()) <= 256 * 1024 * 1024,
                        "Offline audio exceeds 256 MiB"
                    );
                    all.extend_from_slice(&b);
                    cursor += 1;
                }
                let listed: f64 = parsed.segment_durations.iter().sum();
                if parsed.end_list
                    || (track.duration_ms() > 0
                        && listed >= track.duration_ms() as f64 / 1000.0 * 0.98)
                {
                    anyhow::ensure!(
                        listed + 3.0 >= track.duration_ms() as f64 / 1000.0 * 0.98,
                        "Incomplete HLS duration"
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                let fresh = load_hls_playlist(&net, &stream_url, &no_cancel).await?;
                let new_init = load_hls_init(&net, &fresh, &no_cancel).await?;
                anyhow::ensure!(
                    new_init.as_slice() == &all[..init_len],
                    "HLS initialization changed"
                );
                merge_hls_playlist(&mut parsed, fresh)?;
                if parsed.segment_urls.len() == cursor && !parsed.end_list {
                    stale += 1;
                } else {
                    stale = 0;
                }
                anyhow::ensure!(stale < 3, "Incomplete HLS playlist");
            }
            (all, ext)
        };
        anyhow::ensure!(!raw.is_empty(), "Downloaded audio file is empty");
        let art = if let Some(url) = track.best_artwork_url() {
            tokio::time::timeout(Duration::from_secs(5), api.fetch_image_bytes(&url))
                .await
                .ok()
                .and_then(|r| r.ok())
                .map(|b| b.to_vec())
        } else {
            None
        };
        Ok::<_, anyhow::Error>((raw, ext, art))
    })
    .await
    .context("Истёк общий срок офлайн-загрузки")??;

    let name = sanitize_filename(&format!("{} - {}", track.user.display_name(), track.title));
    let storage = api.storage().clone();
    tokio::task::spawn_blocking(move || {
        // Tagging and validation can inspect the whole file. Keep both off the async runtime.
        let final_bytes = if actual_ext.eq_ignore_ascii_case("mp3") {
            prepend_id3v2_3_tags(raw_bytes, &track, art_bytes.as_deref())
        } else if actual_ext.eq_ignore_ascii_case("m4a") || actual_ext.eq_ignore_ascii_case("mp4") {
            inject_mp4_metadata_atoms(raw_bytes, &track, art_bytes.as_deref())
        } else if actual_ext.eq_ignore_ascii_case("ogg") || actual_ext.eq_ignore_ascii_case("opus") {
            rc_core::inject_ogg_opus_tags(
                raw_bytes,
                &track.title,
                track.user.display_name(),
                track.genre.as_deref(),
                art_bytes.as_deref(),
            )
        } else {
            raw_bytes
        };

        let duration = track.duration_ms() as f64 / 1000.0;
        // Validate the tagged file before changing the library. Reuse its input without a second full PCM allocation.
        let mut frames = 0usize;
        let data = Bytes::from(final_bytes);
        let rate = decode_audio(
            Box::new(Cursor::new(data.clone())),
            Some(&actual_ext),
            None,
            |_, data| {
                frames += data.len() / 2;
                Ok(())
            },
        )?;
        anyhow::ensure!(
            frames as f64 / f64::from(rate) + 3.0 >= duration * 0.98,
            "Неполный офлайн-трек"
        );
        storage.with_offline_file_lock(|| {
            let root = &storage.paths().downloads_dir;
            let previous = storage.get_offline_track_path(track.id);
            let managed = previous
                .as_deref()
                .filter(|path| path.parent() == Some(root.as_path()));
            let dest = managed
                .filter(|path| {
                    path.extension().and_then(|ext| ext.to_str()) == Some(actual_ext.as_str())
                })
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.join(format!("{name} [{}].{actual_ext}", track.id)));
            write_download_atomically(&dest, &data, || {
                storage.register_offline_track(&track, &dest, data.len() as u64)
            })?;
            if let Some(old) = managed.filter(|path| *path != dest)
                && std::fs::remove_file(old).is_err()
            {
                tracing::warn!(
                    track_id = track.id,
                    "Could not remove previous offline copy"
                );
            }
            if let Some(custom_path) = export_to.filter(|path| *path != dest) {
                write_download_atomically(&custom_path, &data, || Ok(()))?;
                return Ok(custom_path);
            }
            Ok(dest)
        })
    })
    .await?
}

pub(crate) fn keep_local_offline(storage: &rc_core::Storage, mut track: Track) -> Result<PathBuf> {
    let source = PathBuf::from(track.local_path.as_deref().context("Missing local source")?);
    let extension = source.extension().and_then(|ext| ext.to_str()).context("Missing format")?;
    let file = std::fs::File::open(&source)?;
    let size = file.metadata()?.len();
    anyhow::ensure!(size > 0, "Empty audio file");
    let name = sanitize_filename(&track.title);
    let dest = storage.paths().downloads_dir.join(format!("{name} [{}].{extension}", track.id));
    if source == dest {
        return Ok(dest);
    }
    track.local_path = Some(dest.to_string_lossy().into_owned());

    storage.with_offline_file_lock(|| {
        write_offline_atomically(
            &dest,
            |output| {
                let mut input = file;
                let copied = std::io::copy(&mut input, output)?;
                anyhow::ensure!(copied == size, "Source file changed while copying");
                Ok(())
            },
            || storage.register_offline_track(&track, &dest, size),
        )?;
        Ok(dest)
    })
}

fn write_download_atomically(
    dest: &Path,
    data: &[u8],
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    write_offline_atomically(dest, |file| Ok(file.write_all(data)?), commit)
}

fn write_offline_atomically(
    dest: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<()>,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let id = SPOOL_ID.fetch_add(1, Ordering::Relaxed);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let temp_name = format!(".rustsound-{}-{stamp}-{id}", std::process::id());
    let part = dest.with_file_name(format!("{temp_name}.part"));
    let backup = dest.with_file_name(format!("{temp_name}.bak"));
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&part)?;
    let result = (|| {
        let mut file = file;
        write(&mut file)?;
        file.sync_all()?;
        drop(file);

        let had_previous = match std::fs::symlink_metadata(dest) {
            Ok(meta) if meta.is_file() => {
                std::fs::rename(dest, &backup).context("Cannot move existing download aside")?;
                true
            }
            Ok(_) => return Err(anyhow!("Download destination is not a regular file")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        let installed = std::fs::rename(&part, dest);
        let replaced = installed.is_ok();
        if let Err(error) = installed
            .map_err(anyhow::Error::from)
            .and_then(|()| commit())
        {
            let undo = if replaced {
                std::fs::remove_file(dest)
            } else {
                Ok(())
            };
            let restore = undo.and_then(|()| {
                if had_previous {
                    std::fs::rename(&backup, dest)
                } else {
                    Ok(())
                }
            });
            if let Err(restore_error) = restore {
                return Err(error).with_context(|| {
                    format!(
                        "Cannot roll back download: {restore_error}. Backup path: {}",
                        backup.display()
                    )
                });
            }
            return Err(error);
        }
        if had_previous {
            let _ = std::fs::remove_file(&backup);
        }
        Ok::<_, anyhow::Error>(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Inserts valid iTunes/MP4 `udta -> meta -> hdlr + ilst` metadata (Title, Artist, Album, Cover Art)
/// into the `moov` box of an `.m4a` / fragmented MP4 audio file.
fn inject_mp4_metadata_atoms(raw: Vec<u8>, track: &Track, artwork: Option<&[u8]>) -> Vec<u8> {
    fn wrap_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let len = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn make_ilst_text(fourcc: &[u8; 4], text: &str) -> Vec<u8> {
        let mut data_payload = Vec::with_capacity(8 + text.len());
        data_payload.extend_from_slice(&1u32.to_be_bytes()); // UTF-8
        data_payload.extend_from_slice(&0u32.to_be_bytes()); // locale
        data_payload.extend_from_slice(text.as_bytes());
        let data_box = wrap_box(b"data", &data_payload);
        wrap_box(fourcc, &data_box)
    }

    let mut ilst_payload = Vec::new();
    if !track.title.trim().is_empty() {
        ilst_payload.extend_from_slice(&make_ilst_text(b"\xA9nam", track.title.trim()));
    }
    if !track.user.display_name().trim().is_empty() {
        ilst_payload.extend_from_slice(&make_ilst_text(
            b"\xA9ART",
            track.user.display_name().trim(),
        ));
    }
    ilst_payload.extend_from_slice(&make_ilst_text(b"\xA9alb", "SoundCloud (Rustsound)"));
    if let Some(img) = artwork
        && !img.is_empty()
        && img.len() < 4 * 1024 * 1024
    {
        let type_code: u32 = if img.starts_with(&[0x89, b'P', b'N', b'G']) {
            14 // PNG
        } else {
            13 // JPEG
        };
        let mut data_payload = Vec::with_capacity(8 + img.len());
        data_payload.extend_from_slice(&type_code.to_be_bytes());
        data_payload.extend_from_slice(&0u32.to_be_bytes());
        data_payload.extend_from_slice(img);
        let data_box = wrap_box(b"data", &data_payload);
        ilst_payload.extend_from_slice(&wrap_box(b"covr", &data_box));
    }

    let ilst_box = wrap_box(b"ilst", &ilst_payload);
    let mut hdlr_payload = Vec::with_capacity(25);
    hdlr_payload.extend_from_slice(&[0u8; 4]); // version + flags
    hdlr_payload.extend_from_slice(&[0u8; 4]); // pre_defined
    hdlr_payload.extend_from_slice(b"mdir");
    hdlr_payload.extend_from_slice(b"appl");
    hdlr_payload.extend_from_slice(&[0u8; 9]);
    let hdlr_box = wrap_box(b"hdlr", &hdlr_payload);

    let mut meta_payload = Vec::with_capacity(4 + hdlr_box.len() + ilst_box.len());
    meta_payload.extend_from_slice(&[0u8; 4]); // FullBox version+flags
    meta_payload.extend_from_slice(&hdlr_box);
    meta_payload.extend_from_slice(&ilst_box);
    let meta_box = wrap_box(b"meta", &meta_payload);
    let udta_box = wrap_box(b"udta", &meta_box);

    // Scan top-level boxes to locate `moov` safely (only patch if `moov` uses 32-bit size and no `stco` conflicts)
    let mut off = 0usize;
    let mut moov_pos: Option<(usize, usize)> = None;
    let mut has_mdat_after_moov = false;
    while off + 8 <= raw.len() {
        let size =
            u32::from_be_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]) as usize;
        if size < 8 || off + size > raw.len() {
            return raw;
        }
        let kind = &raw[off + 4..off + 8];
        if kind == b"moov" {
            moov_pos = Some((off, size));
        } else if kind == b"mdat" && moov_pos.is_some() {
            has_mdat_after_moov = true;
        }
        off += size;
    }

    let Some((m_off, m_size)) = moov_pos else {
        return raw;
    };
    let delta = udta_box.len();
    let new_m_size = match (m_size as u32).checked_add(delta as u32) {
        Some(v) => v,
        None => return raw,
    };

    let mut out = Vec::with_capacity(raw.len() + delta);
    out.extend_from_slice(&raw[..m_off + m_size]);
    out[m_off..m_off + 4].copy_from_slice(&new_m_size.to_be_bytes());
    out.extend_from_slice(&udta_box);
    out.extend_from_slice(&raw[m_off + m_size..]);

    // If non-fragmented MP4 has `mdat` after `moov`, shift 32-bit `stco` offsets inside `moov` by `delta`
    if has_mdat_after_moov {
        patch_mp4_stco_offsets(&mut out[m_off..m_off + new_m_size as usize], delta as u32);
    }
    out
}

fn patch_mp4_stco_offsets(moov_slice: &mut [u8], delta: u32) {
    let mut i = 8usize;
    while i + 16 <= moov_slice.len() {
        if &moov_slice[i + 4..i + 8] == b"stco" {
            let size = u32::from_be_bytes([
                moov_slice[i],
                moov_slice[i + 1],
                moov_slice[i + 2],
                moov_slice[i + 3],
            ]) as usize;
            if size >= 16 && i + size <= moov_slice.len() {
                let count = u32::from_be_bytes([
                    moov_slice[i + 12],
                    moov_slice[i + 13],
                    moov_slice[i + 14],
                    moov_slice[i + 15],
                ]) as usize;
                let mut pos = i + 16;
                for _ in 0..count {
                    if pos + 4 <= i + size {
                        let old = u32::from_be_bytes([
                            moov_slice[pos],
                            moov_slice[pos + 1],
                            moov_slice[pos + 2],
                            moov_slice[pos + 3],
                        ]);
                        let updated = old.saturating_add(delta);
                        moov_slice[pos..pos + 4].copy_from_slice(&updated.to_be_bytes());
                        pos += 4;
                    }
                }
                i += size;
                continue;
            }
        }
        i += 1;
    }
}

/// Builds a clean ID3v2.3 UTF-16LE header (TIT2, TPE1, TALB, optional APIC cover art)
/// and prepends it to raw MP3 bytes (skipping if the MP3 already begins with an ID3 header).
fn prepend_id3v2_3_tags(raw: Vec<u8>, track: &Track, artwork: Option<&[u8]>) -> Vec<u8> {
    if raw.starts_with(b"ID3") {
        return raw;
    }
    let mut frames = Vec::new();
    let push_text_frame = |out: &mut Vec<u8>, id: &[u8; 4], text: &str| {
        if text.trim().is_empty() {
            return;
        }
        let mut body = Vec::with_capacity(3 + text.len() * 2);
        body.push(0x01);
        body.extend_from_slice(&[0xFF, 0xFE]);
        for u in text.encode_utf16() {
            body.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(id);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0x00, 0x00]);
        out.extend_from_slice(&body);
    };

    push_text_frame(&mut frames, b"TIT2", &track.title);
    push_text_frame(&mut frames, b"TPE1", track.user.display_name());
    push_text_frame(&mut frames, b"TALB", "SoundCloud (Rustsound)");

    if let Some(img) = artwork
        && !img.is_empty()
        && img.len() < 4 * 1024 * 1024
    {
        let mime = if img.starts_with(&[0x89, b'P', b'N', b'G']) {
            b"image/png\0".as_slice()
        } else {
            b"image/jpeg\0".as_slice()
        };
        let mut body = Vec::with_capacity(mime.len() + img.len() + 4);
        body.push(0x00);
        body.extend_from_slice(mime);
        body.push(0x03);
        body.push(0x00);
        body.extend_from_slice(img);
        frames.extend_from_slice(b"APIC");
        frames.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frames.extend_from_slice(&[0x00, 0x00]);
        frames.extend_from_slice(&body);
    }

    let size = frames.len() as u32;
    let synchsafe = [
        ((size >> 21) & 0x7F) as u8,
        ((size >> 14) & 0x7F) as u8,
        ((size >> 7) & 0x7F) as u8,
        (size & 0x7F) as u8,
    ];
    let mut out = Vec::with_capacity(10 + frames.len() + raw.len());
    out.extend_from_slice(b"ID3");
    out.extend_from_slice(&[0x03, 0x00, 0x00]);
    out.extend_from_slice(&synchsafe);
    out.extend_from_slice(&frames);
    out.extend_from_slice(&raw);
    out
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect::<String>()
        .chars()
        .take(120)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fmp4_ext_x_map_and_segments_with_durations() {
        let m3u8 = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"https://cdn.example/init.mp4?k=1\"\n#EXTINF:9.5,\nhttps://cdn.example/data000.m4s?k=1\n#EXTINF:10.0,\ndata001.m4s?k=1\n";
        let parsed = parse_m3u8_playlist("https://cdn.example/playlist.m3u8", m3u8).unwrap();
        assert_eq!(
            parsed.init_map_url.as_deref(),
            Some("https://cdn.example/init.mp4?k=1")
        );
        assert_eq!(parsed.segment_urls.len(), 2);
        assert!((parsed.segment_durations[0] - 9.5).abs() < 0.01);
        assert_eq!(
            parsed.segment_urls[1],
            "https://cdn.example/data001.m4s?k=1"
        );
    }

    #[test]
    fn paged_buffer_writes_reads_and_bounds_memory() {
        let buf = TrackAudioBuffer::new(44100, 120.0).unwrap();
        buf.write_stereo_at(0, &[0.25, -0.25, 0.5, -0.5]).unwrap();
        assert_eq!(buf.read_frame(0), Some((0.25, -0.25)));
        assert_eq!(buf.read_frame(1), Some((0.5, -0.5)));
        let win = buf.read_cubic_window(0).unwrap();
        assert_eq!(win[1], (0.25, -0.25));
        assert_eq!(win[2], (0.5, -0.5));
    }
    #[test]
    fn whisper_reads_full_pcm_without_moving_the_playback_reader() {
        let buffer = TrackAudioBuffer::new(16_000, 1.0).unwrap();
        let stereo = [0.2, 0.4, 0.5, 0.25, 0.5, 0.75];
        buffer.write_stereo_at(0, &stereo).unwrap();

        let (mono, duration) = buffer.read_mono_16k_pcm().unwrap();
        assert_eq!(mono.len(), 3);
        assert!((mono[0] - 0.3).abs() < 1e-6);
        assert_eq!(mono[2], 0.625);
        assert_eq!(duration, 3.0 / 16_000.0);
        assert_eq!(buffer.read_stereo_range(1, 3).unwrap(), stereo[2..]);
    }

    #[test]
    fn pcm_restores_pages_after_95_seconds_and_backward_seek() {
        let buf = TrackAudioBuffer::new(44100, 130.0).unwrap();
        let page = vec![0.125f32; CHUNK_FRAMES * 2];
        for _ in 0..20 {
            buf.append_stereo(&page).unwrap();
        }
        assert!(buf.chunks.read().len() <= 4);
        let target = 16 * CHUNK_FRAMES;
        buf.request_seek_frame(target);
        buf.refresh_pages().unwrap();
        assert!(buf.has_frame(target));
        assert_eq!(buf.chunks.read()[&16][0], 0.125);
        buf.request_seek_frame(0);
        buf.refresh_pages().unwrap();
        assert!(buf.has_frame(0));
        assert_eq!(buf.chunks.read()[&0][0], 0.125);
        assert!(buf.write_stereo_at(1, &[0.0, 0.0]).is_err());
    }

    #[tokio::test]
    async fn atomic_download_replaces_existing_file() {
        let id = SPOOL_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rustsound-download-test-{}-{id}",
            std::process::id()
        ));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let dest = dir.join("same-track.mp3");
        write_download_atomically(&dest, b"old audio", || Ok(())).unwrap();
        assert!(
            write_download_atomically(&dest, b"bad", || Err(anyhow!("database unavailable")))
                .is_err()
        );
        assert_eq!(tokio::fs::read(&dest).await.unwrap(), b"old audio");
        write_download_atomically(&dest, b"new audio", || Ok(())).unwrap();
        assert_eq!(tokio::fs::read(&dest).await.unwrap(), b"new audio");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[test]
    fn hls_rejects_truncated_and_gap_playlists() {
        let base = "https://cdn.example/list.m3u8";
        for text in [
            "#EXTM3U\n#EXTINF:4,\n",
            "#EXTM3U\n#EXTINF:4,\n#EXT-X-GAP\na.mp3\n",
            "#EXTM3U\n#EXT-X-ENDLIST\n#EXTINF:4,\na.mp3\n",
        ] {
            assert!(parse_m3u8_playlist(base, text).is_err());
        }
    }

    #[test]
    fn hls_refresh_rejects_changed_overlap_metadata() {
        let base = "https://cdn.example/list.m3u8";
        let mut old = parse_m3u8_playlist(base, "#EXTM3U\n#EXTINF:4,\na.mp3\n").unwrap();
        let fresh = parse_m3u8_playlist(base, "#EXTM3U\n#EXTINF:5,\na.mp3\n").unwrap();
        assert!(merge_hls_playlist(&mut old, fresh).is_err());
    }

    #[test]
    fn hls_refresh_extends_overlap_without_duplicates() {
        let base = "https://cdn.example/list.m3u8";
        let mut old = parse_m3u8_playlist(
            base,
            "#EXTM3U\n#EXTINF:10,\na.mp3?token=old\n#EXTINF:10,\nb.mp3?token=old\n",
        )
        .unwrap();
        let fresh = parse_m3u8_playlist(
            base,
            "#EXTM3U\n#EXTINF:10,\nb.mp3?token=new\n#EXTINF:10,\nc.mp3?token=new\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        merge_hls_playlist(&mut old, fresh).unwrap();
        assert_eq!(old.segment_urls.len(), 3);
        assert!(old.segment_urls[1].ends_with("b.mp3?token=new"));
        assert!(old.end_list);
        let bad = parse_m3u8_playlist(base, "#EXTM3U\n#EXTINF:10,\nz.mp3\n").unwrap();
        assert!(merge_hls_playlist(&mut old, bad).is_err());
    }

    #[test]
    fn hls_refresh_rejects_changed_initialization_segment() {
        let base = "https://cdn.example/list.m3u8";
        let mut old = parse_m3u8_playlist(
            base,
            "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4?token=old\"\n#EXTINF:4,\na.m4s\n",
        )
        .unwrap();
        let renewed = parse_m3u8_playlist(
            base,
            "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4?token=new\"\n#EXTINF:4,\na.m4s\n",
        )
        .unwrap();
        merge_hls_playlist(&mut old, renewed).unwrap();
        let changed = parse_m3u8_playlist(
            base,
            "#EXTM3U\n#EXT-X-MAP:URI=\"different.mp4\"\n#EXTINF:4,\na.m4s\n",
        )
        .unwrap();
        assert!(merge_hls_playlist(&mut old, changed).is_err());
    }
}
#[test]
fn hls_ranges_preserve_offsets_and_query_identity() {
    let base = "https://cdn.example/list.m3u8";
    let text = "#EXTM3U\n#EXT-X-MAP:BYTERANGE=\"32@0\",URI=\"blob.mp4\"\n#EXT-X-BYTERANGE:16@32\n#EXTINF:2,\nblob.mp4\n#EXT-X-BYTERANGE:8\n#EXTINF:2,\nblob.mp4\n";
    let parsed = parse_m3u8_playlist(base, text).unwrap();
    assert_eq!(parsed.init_map_range, Some((0, 32)));
    assert_eq!(parsed.segment_ranges, [Some((32, 48)), Some((48, 56))]);
    assert_ne!(
        segment_key("https://cdn.example/media?id=1&token=a"),
        segment_key("https://cdn.example/media?id=2&token=b")
    );
    assert_eq!(
        choose_hls_variant(
            "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,DEFAULT=YES,URI=\"audio/index.m3u8\"\n"
        ),
        Some("audio/index.m3u8")
    );
}

#[cfg(test)]
mod local_hls_testbed {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn make_wav_segment(sample_rate: u32, secs: f64, amplitude: f32) -> Vec<u8> {
        let frames = (sample_rate as f64 * secs).round() as usize;
        let data_len = (frames * 4) as u32; // stereo i16
        let mut out = Vec::with_capacity(44 + data_len as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&2u16.to_le_bytes()); // stereo
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        let sample = (amplitude.clamp(-1.0, 1.0) * 32767.0) as i16;
        for _ in 0..frames {
            out.extend_from_slice(&sample.to_le_bytes());
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[tokio::test]
    async fn hls_local_stand_handles_first_segment_fail_signed_url_expiry_after_95s_and_seek() {
        use std::sync::atomic::AtomicUsize;

        // 22 segments x 5s = 110s total (>95s / 1:35!).
        // Segment 0 fails once with 503 (tests first-segment retry).
        // Segment 19 (at 95s!) rejects `?token=v1` with 403 (tests signed URL expiry after 1:35
        // -> manifest refresh -> `?token=v2` -> finishes to 110s -> backward seek to 0s and seek to 100s!).
        let wav_seg = Arc::new(make_wav_segment(8000, 5.0, 0.25));
        let seg0_hits = Arc::new(AtomicUsize::new(0));
        let seg0_hits_srv = seg0_hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let wav_srv = wav_seg.clone();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let wav_c = wav_srv.clone();
                let seg0_c = seg0_hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = sock.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");

                    if path.starts_with("/list_v1.m3u8") || path.starts_with("/list_v2.m3u8") {
                        let tok = if path.contains("v2") { "v2" } else { "v1" };
                        let mut m3u = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:5\n");
                        for i in 0..22 {
                            m3u.push_str(&format!("#EXTINF:5.0,\n/seg_{i}.wav?token={tok}\n"));
                        }
                        m3u.push_str("#EXT-X-ENDLIST\n");
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{m3u}",
                            m3u.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if path.starts_with("/seg_0.wav")
                        && seg0_c.fetch_add(1, Ordering::SeqCst) == 0
                    {
                        let _ = sock
                            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbusy")
                            .await;
                    } else if path.starts_with("/seg_19.wav") && path.contains("token=v1") {
                        let _ = sock
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 7\r\nConnection: close\r\n\r\nexpired")
                            .await;
                    } else if path.starts_with("/seg_") {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            wav_c.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&wav_c).await;
                    } else {
                        let _ = sock
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    }
                });
            }
        });

        let net = NetClient::new(rc_net::NetConfig {
            mode: rc_net::NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let url_v1 = format!("http://127.0.0.1:{port}/list_v1.m3u8");
        let url_v2 = format!("http://127.0.0.1:{port}/list_v2.m3u8");

        // Segment 0 fails on first hit with 503 and automatically retries & succeeds!
        let (parsed, init_bytes, initial_bytes, first_count) =
            initial_hls_data(&net, &url_v1, "ogg", &cancel)
                .await
                .unwrap();
        assert_eq!(first_count, 1);
        assert!(seg0_hits.load(Ordering::SeqCst) >= 2);

        let (sr, first_pcm) = decode_audio_bytes(initial_bytes, Some("wav")).unwrap();
        assert_eq!(sr, 8000);
        let buf = TrackAudioBuffer::new(sr, 110.0).unwrap();
        buf.append_stereo(&first_pcm).unwrap();

        let refreshed = Arc::new(AtomicUsize::new(0));
        let refreshed_c = refreshed.clone();
        spawn_hls_background_loader(
            buf.clone(),
            net.clone(),
            url_v1,
            parsed,
            init_bytes,
            "wav".to_string(),
            first_count,
            110.0,
            true,
            cancel.clone(),
            move || {
                let u2 = url_v2.clone();
                let rc = refreshed_c.clone();
                async move {
                    rc.fetch_add(1, Ordering::SeqCst);
                    Ok(u2)
                }
            },
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while !buf.fully_loaded.load(Ordering::Acquire)
            && buf.failure().is_none()
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(buf.failure().is_none(), "unexpected HLS failure: {:?}", buf.failure());
        assert!(buf.fully_loaded.load(Ordering::Acquire), "track must load past 1:35 to 110s");
        assert!(refreshed.load(Ordering::SeqCst) >= 1, "must refresh manifest on 403 at 95s");
        assert!(buf.duration_secs() >= 109.0);

        // Verify seek after 95s and backward seek to 0s both read valid non-zero audio!
        let frame_100s = 100 * 8000;
        buf.request_seek_frame(frame_100s);
        buf.refresh_pages().unwrap();
        let (l_100, _) = buf.read_frame(frame_100s).unwrap();
        assert!(l_100 > 0.2, "audio at 100s must be non-zero, got {l_100}");

        buf.request_seek_frame(0);
        buf.refresh_pages().unwrap();
        let (l_0, _) = buf.read_frame(0).unwrap();
        assert!(l_0 > 0.2, "audio at 0s after backward seek must be non-zero, got {l_0}");

        server.abort();
    }

    #[tokio::test]
    async fn hls_segment_error_categories_and_transcoding_priority() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = s.read(&mut buf).await else { return };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                    let resp: &[u8] = match path {
                        "/404" => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        "/403" => b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        "/429" => b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        "/range" => b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd",
                        _ => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    };
                    let _ = s.write_all(resp).await;
                });
            }
        });

        let net = NetClient::new(rc_net::NetConfig {
            mode: rc_net::NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            ..Default::default()
        });
        let cancel = AtomicBool::new(false);
        assert_eq!(
            fetch_segment_status(&net, &format!("http://127.0.0.1:{port}/404"), None, &cancel)
                .await
                .unwrap_err(),
            SegmentError::NotFound
        );
        assert_eq!(
            fetch_segment_status(&net, &format!("http://127.0.0.1:{port}/403"), None, &cancel)
                .await
                .unwrap_err(),
            SegmentError::Expired(403)
        );
        assert!(matches!(
            fetch_segment_status(&net, &format!("http://127.0.0.1:{port}/range"), Some((0, 4)), &cancel)
                .await
                .unwrap_err(),
            SegmentError::ByteRangeMismatch { .. }
        ));
        // Cancel check
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            fetch_segment_status(&net, &format!("http://127.0.0.1:{port}/429"), None, &cancel)
                .await
                .unwrap_err(),
            SegmentError::Cancelled
        );

        // Compare Normal vs Data Saver transcoding order for the same Track!
        let make_tc = |protocol: &str, mime: &str, preset: &str, quality: &str| rc_core::models::Transcoding {
            url: format!("https://api-v2.soundcloud.com/media/{preset}"),
            preset: preset.to_string(),
            duration: 180_000,
            snipped: false,
            quality: Some(quality.to_string()),
            format: rc_core::models::TranscodingFormat {
                protocol: protocol.to_string(),
                mime_type: mime.to_string(),
            },
        };
        let track = Track {
            id: 42,
            title: "Quality Compare".into(),
            media: Some(rc_core::models::MediaInfo {
                transcodings: vec![
                    make_tc("hls", "audio/ogg; codecs=\"opus\"", "opus_0_0", "sq"),
                    make_tc("progressive", "audio/mpeg", "mp3_0_0", "sq"),
                    make_tc("hls", "audio/mp4; codecs=\"mp4a.40.2\"", "aac_160k", "sq"),
                    make_tc("hls", "audio/mpeg", "mp3_0_0", "sq"),
                ],
            }),
            ..Default::default()
        };
        let normal = track.ordered_transcodings_for_mode(false);
        let saver = track.ordered_transcodings_for_mode(true);
        assert_eq!(normal[0].preset, "aac_160k", "Normal mode must prefer AAC 160k over 128k MP3");
        assert_eq!(normal[1].format.protocol, "progressive", "Progressive MP3 must be immediate fallback");
        assert_eq!(saver[0].preset, "opus_0_0", "Data Saver must prefer Opus 64k");

        server.abort();
    }
}
