use crate::discord::{DiscordRpc, DiscordStatus};
use crate::dsp::{DspConfig, DspPreset, DspProcessor, SPECTRUM_BARS};
use crate::lastfm::{LastFmConfig, submit_lastfm_scrobble};
use crate::obs_overlay::{
    ObsControlCommand, ObsNowPlaying, ObsOverlayServer, StreamerOverlayConfig,
};
use crate::rt_priority::AudioThreadBoost;
use crate::smtc::{MediaKeyEvent, MediaUiEvent, WindowsSmtc};
use crate::streamer::{
    TrackAudioBuffer, download_track_offline, keep_local_offline, start_streaming_track,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::{Mutex, RwLock};
use rc_core::{SoundCloudApi, Track};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Loading,
    Buffering,
    Seeking,
    Playing,
    Paused,
    Finished,
    Error,
}

impl PlayState {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Playing | Self::Buffering | Self::Seeking | Self::Loading
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepTimerMode {
    Off,
    EndOfTrack,
    Countdown,
}

#[derive(Debug, Clone, Default)]
pub struct BatchDownloadProgress {
    pub active: bool,
    pub completed: usize,
    pub total: usize,
    pub failed: usize,
    pub current_title: String,
    pub started_at: Option<Instant>,
    pub last_failed: Option<String>,
    pub cancel_requested: bool,
    pub paused: bool,
    pub paused_for_game: bool,
}

impl BatchDownloadProgress {
    fn start(total: usize) -> Self {
        Self {
            active: true,
            total,
            ..Self::default()
        }
    }

    fn begin_track(&mut self, title: String) -> bool {
        if !self.active || self.cancel_requested {
            return false;
        }
        self.current_title = title;
        self.started_at = Some(Instant::now());
        true
    }

    fn record_result(&mut self, success: bool) {
        self.completed += 1;
        if !success {
            self.failed += 1;
            // Never expose raw network errors: they can contain signed URLs.
            self.last_failed = Some(self.current_title.clone());
        }
        self.started_at = None;
        self.current_title.clear();
    }

    fn request_cancel(&mut self) {
        if self.active {
            self.cancel_requested = true;
        }
    }

    fn finish(&mut self) -> bool {
        let cancelled = self.cancel_requested && self.completed < self.total;
        self.active = false;
        self.started_at = None;
        self.current_title.clear();
        self.cancel_requested = false;
        self.paused = false;
        self.paused_for_game = false;
        cancelled
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AudioDeviceHealth {
    #[default]
    Initializing,
    Ready,
    FallbackToDefault,
    NoOutputDevice,
    StreamError(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioDeviceStatus {
    pub actual_device: Option<String>,
    pub desired_device: Option<String>,
    pub is_fallback: bool,
    pub health: AudioDeviceHealth,
    pub disconnected_event_seq: u64,
}

/// Clear human-understandable loading/playback stage so the UI explains any pause at 0:00.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackStage {
    #[default]
    Idle,
    WaitingNetwork,
    Reconnecting,
    DecodingAudio,
    WaitingAudioDevice,
    Playing,
    Paused,
    Error,
}

impl PlaybackStage {
    pub fn label_ru(self) -> &'static str {
        match self {
            Self::Idle => "Ожидание",
            Self::WaitingNetwork => "Ожидание потока SoundCloud",
            Self::Reconnecting => "Восстанавливаем соединение",
            Self::DecodingAudio => "Декодирование аудио",
            Self::WaitingAudioDevice => {
                if cfg!(target_os = "windows") {
                    "Ожидание аудиоустройства Windows"
                } else {
                    "Ожидание аудиоустройства"
                }
            }
            Self::Playing => "Воспроизведение",
            Self::Paused => "Пауза",
            Self::Error => "Ошибка воспроизведения",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlaybackSnapshot {
    pub state: PlayState,
    pub current_track: Option<Track>,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub buffered_fraction: f32,
    pub volume: f32,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub queue: Arc<Vec<Track>>,
    pub queue_index: usize,
    pub spectrum: [f32; SPECTRUM_BARS],
    pub dsp: DspConfig,
    pub auto_radio: bool,
    pub personal_wave: bool,
    pub wave_loading: bool,
    pub sleep_mode: SleepTimerMode,
    pub sleep_remaining_secs: Option<u64>,
    pub output_device: Option<String>,
    pub actual_output_device: Option<String>,
    pub output_is_fallback: bool,
    pub device_health: AudioDeviceHealth,
    pub playback_stage: PlaybackStage,
    pub pcm_underruns: u64,
    pub pcm_lock_misses: u64,
    pub pcm_missing_pages: u64,
    pub consecutive_errors: u32,
    pub download_progress: BatchDownloadProgress,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedSession {
    volume: f32,
    muted: bool,
    shuffle: bool,
    repeat: RepeatMode,
    #[serde(serialize_with = "serialize_session_queue", deserialize_with = "deserialize_session_queue")]
    queue: Arc<Vec<Track>>,
    queue_index: usize,
    position_secs: f64,
    #[serde(default)]
    shuffle_played: Vec<usize>,
    #[serde(default)]
    shuffle_history: Vec<usize>,
    #[serde(default)]
    priority_next: Vec<usize>,
}

fn serialize_session_queue<S: serde::Serializer>(
    tracks: &Arc<Vec<Track>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    tracks.as_slice().serialize(serializer)
}

fn deserialize_session_queue<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Arc<Vec<Track>>, D::Error> {
    Vec::deserialize(deserializer).map(Arc::new)
}

#[allow(clippy::large_enum_variant)]
enum PlaybackWrite {
    Session(PersistedSession),
    Play(Track, u64, i64),
    Flush(mpsc::Sender<()>),
}

/// Lock-free atomic audio parameters shared directly with the real-time CPAL audio callback.
struct AtomicAudioParams {
    playhead_frames_bits: AtomicU64,
    is_playing: AtomicBool,
    volume_bits: AtomicU32,
    muted: AtomicBool,
    sleep_fade_bits: AtomicU32,
    sleep_end_of_track: AtomicBool,
    game_mode: AtomicBool,
    spectrum_active: AtomicBool,
    loop_a_bits: AtomicU64,
    loop_b_bits: AtomicU64,
    crossfade_bits: AtomicU32,
    skip_silence: AtomicBool,
    finished_playhead: AtomicU64,
    finished_mix_micros: AtomicU64,
    finished_mix_track: AtomicU64,
    rendered_micros: AtomicU64,
    seeking: AtomicBool,
    buffering: AtomicBool,
    dsp_dirty: AtomicBool,
    device_dirty: AtomicBool,
    track_lufs_bits: AtomicU32,
    spectrum: [AtomicU32; SPECTRUM_BARS],
    event_thread: std::sync::OnceLock<std::thread::Thread>,
}

impl AtomicAudioParams {
    fn new(volume: f32, muted: bool) -> Self {
        Self {
            playhead_frames_bits: AtomicU64::new(0f64.to_bits()),
            is_playing: AtomicBool::new(false),
            volume_bits: AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()),
            muted: AtomicBool::new(muted),
            sleep_fade_bits: AtomicU32::new(1.0f32.to_bits()),
            sleep_end_of_track: AtomicBool::new(false),
            game_mode: AtomicBool::new(false),
            spectrum_active: AtomicBool::new(true),
            loop_a_bits: AtomicU64::new(f64::NAN.to_bits()),
            loop_b_bits: AtomicU64::new(f64::NAN.to_bits()),
            crossfade_bits: AtomicU32::new(0f32.to_bits()),
            skip_silence: AtomicBool::new(false),
            finished_playhead: AtomicU64::new(u64::MAX),
            finished_mix_micros: AtomicU64::new(0),
            finished_mix_track: AtomicU64::new(0),
            rendered_micros: AtomicU64::new(0),
            seeking: AtomicBool::new(false),
            buffering: AtomicBool::new(false),
            dsp_dirty: AtomicBool::new(true),
            device_dirty: AtomicBool::new(false),
            track_lufs_bits: AtomicU32::new(f32::NAN.to_bits()),
            spectrum: std::array::from_fn(|_| AtomicU32::new(0f32.to_bits())),
            event_thread: std::sync::OnceLock::new(),
        }
    }

    #[inline]
    fn wake_event_loop(&self) {
        if let Some(t) = self.event_thread.get() {
            t.unpark();
        }
    }

    #[inline]
    fn track_lufs(&self) -> Option<f32> {
        let v = f32::from_bits(self.track_lufs_bits.load(Ordering::Relaxed));
        v.is_finite().then_some(v)
    }

    #[inline]
    fn set_track_lufs(&self, lufs: Option<f32>) {
        self.track_lufs_bits
            .store(lufs.unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    fn playhead(&self) -> f64 {
        Self::position(self.playhead_frames_bits.load(Ordering::Acquire))
    }

    #[inline]
    fn set_playhead(&self, frames: f64) {
        // Store the command generation and fixed-point frame together so a callback
        // cannot overwrite a seek, including a seek to its current position.
        let _ = self
            .playhead_frames_bits
            .try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                Some(Self::encode_position(old.wrapping_add(1 << 44), frames))
            });
    }

    fn position(stamped: u64) -> f64 {
        (stamped & ((1 << 44) - 1)) as f64 / 4096.0
    }

    fn encode_position(stamped: u64, frames: f64) -> u64 {
        const POSITION_MASK: u64 = (1 << 44) - 1;
        (stamped & !POSITION_MASK) | ((frames.max(0.0) * 4096.0) as u64).min(POSITION_MASK)
    }

    #[inline]
    fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    #[inline]
    fn set_volume(&self, v: f32) {
        self.volume_bits
            .store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    #[inline]
    fn sleep_fade(&self) -> f32 {
        f32::from_bits(self.sleep_fade_bits.load(Ordering::Relaxed))
    }

    #[inline]
    fn set_sleep_fade(&self, v: f32) {
        self.sleep_fade_bits
            .store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    fn read_spectrum(&self) -> [f32; SPECTRUM_BARS] {
        std::array::from_fn(|i| f32::from_bits(self.spectrum[i].load(Ordering::Relaxed)))
    }

    fn write_spectrum(&self, spec: &[f32; SPECTRUM_BARS]) {
        for (slot, &val) in self.spectrum.iter().zip(spec.iter()) {
            slot.store(val.to_bits(), Ordering::Relaxed);
        }
    }

    fn clear_spectrum(&self) {
        for slot in &self.spectrum {
            slot.store(0f32.to_bits(), Ordering::Relaxed);
        }
    }
}

type Prebuffer = (u64, Arc<TrackAudioBuffer>, Arc<AtomicBool>);

struct SharedBuffers {
    buffer: Option<Arc<TrackAudioBuffer>>,
    buffer_track_id: Option<u64>,
    retired_buffer: Option<Arc<TrackAudioBuffer>>,
    retired_pages: Option<crate::streamer::PcmPageSnapshot>,
    mix_next: Option<(u64, Arc<TrackAudioBuffer>)>,
    retired_mix: Option<(u64, Arc<TrackAudioBuffer>)>,
    dsp_cfg: DspConfig,
    desired_device: Option<String>,
}

/// Переписанный потокобезопасный аудиодвижок Rustsound:
/// lock-free real-time путь, кубический ресемплинг Catmull-Rom, чанковый буфер, предзагрузка (gapless),
/// горячее переключение устройств вывода, таймер сна и сохранение сессии (без кроссфейда).
pub struct AudioEngine {
    rt: Handle,
    api: Arc<SoundCloudApi>,
    atomics: Arc<AtomicAudioParams>,
    shared: Arc<Mutex<SharedBuffers>>,
    meta: RwLock<EngineMeta>,
    current_cancel: Mutex<Option<Arc<AtomicBool>>>,
    prebuffer: Mutex<Option<Prebuffer>>,
    prebuffer_in_flight: Mutex<Option<(u64, Arc<AtomicBool>)>>,
    prebuffer_failed: Mutex<Option<u64>>,
    shuffle_seed: AtomicU64,
    download_prog: Mutex<BatchDownloadProgress>,
    download_gate: Arc<tokio::sync::Semaphore>,
    download_changed: tokio::sync::Notify,
    download_failures: Mutex<Vec<Track>>,
    discord: DiscordRpc,
    obs_overlay: Mutex<ObsOverlayServer>,
    smtc: Mutex<WindowsSmtc>,
    smtc_rx: Mutex<Option<mpsc::Receiver<MediaKeyEvent>>>,
    media_ui_events: Mutex<Vec<MediaUiEvent>>,
    events_lock: Mutex<()>,
    ui_waker: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    _audio_thread_alive: Arc<AtomicBool>,
    storage_writes: mpsc::Sender<PlaybackWrite>,
    loudness_cache: RwLock<std::collections::HashMap<u64, Option<f32>>>,
    device_watch_rx: tokio::sync::watch::Receiver<AudioDeviceStatus>,
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self._audio_thread_alive.store(false, Ordering::Release);
        if let Some(t) = self.atomics.event_thread.get() {
            t.unpark();
        }
    }
}

struct EngineMeta {
    state: PlayState,
    queue_state: crate::queue::QueueState,
    repeat: RepeatMode,
    auto_radio: bool,
    radio_loading: bool,
    radio_generation: u64,
    personal_wave: bool,
    wave_request: u64,
    error: Option<String>,
    auto_skip_errors: bool,
    pause_on_device_disconnect: bool,
    consecutive_failures: u32,
    failed_streak_entries: std::collections::HashSet<u64>,
    last_device_disconnect_seq: u64,
    discord_enabled: bool,
    listenbrainz_token: Option<String>,
    lastfm_cfg: LastFmConfig,
    obs_cfg: StreamerOverlayConfig,
    last_saved_lufs_track_id: u64,
    sleep_mode: SleepTimerMode,
    sleep_deadline: Option<Instant>,
    pending_restore_pos_secs: Option<f64>,
    tried_stream_recovery: bool,
    network_retry_attempts: u8,
    last_session_save: Instant,
    tracked_track: Option<(Track, i64)>,
    volume_changed_at: Option<Instant>,
    tracked_listened_ms: f64,
    tracked_recorded: bool,
    last_started_track_id: Option<u64>,
}

impl AudioEngine {
    pub fn new(
        rt: Handle,
        api: Arc<SoundCloudApi>,
        initial_dsp: DspConfig,
        discord_enabled: bool,
    ) -> Arc<Self> {
        let auto_radio: bool = api.storage().get_json("audio_auto_radio").unwrap_or(true);
        let lb_token: Option<String> = api
            .storage()
            .get_protected_json("listenbrainz_token")
            .unwrap_or_else(|_| {
                tracing::warn!("Unable to load ListenBrainz credentials");
                None
            })
            .flatten();
        let lastfm_cfg: LastFmConfig = api
            .storage()
            .get_protected_json("lastfm_config_v1")
            .unwrap_or_else(|_| {
                tracing::warn!("Unable to load Last.fm credentials");
                None
            })
            .unwrap_or_default();
        let obs_cfg: StreamerOverlayConfig = api
            .storage()
            .get_json("streamer_obs_cfg_v1")
            .unwrap_or_default();
        let mut obs_server = ObsOverlayServer::new();
        obs_server.sync_config(&rt, &obs_cfg);
        let saved_device: Option<String> = api
            .storage()
            .get_json::<Option<String>>("audio_output_device")
            .flatten();
        let persisted: Option<PersistedSession> = api.storage().get_json("playback_session_v1");

        let (init_vol, init_muted, init_rep, init_queue, init_pos) =
            if let Some(p) = persisted {
                let idx = if p.queue.is_empty() {
                    0
                } else {
                    p.queue_index.min(p.queue.len() - 1)
                };
                let tracks = Arc::unwrap_or_clone(p.queue);
                let mut queue = crate::queue::QueueState::new(tracks, idx, p.shuffle);
                queue.restore_shuffle_state(p.shuffle_played, p.shuffle_history, p.priority_next);
                (
                    p.volume.clamp(0.0, 1.0),
                    p.muted,
                    p.repeat,
                    queue,
                    if p.position_secs > 2.0 {
                        Some(p.position_secs)
                    } else {
                        None
                    },
                )
            } else {
                (0.80, false, RepeatMode::Off, crate::queue::QueueState::default(), None)
            };

        let atomics = Arc::new(AtomicAudioParams::new(init_vol, init_muted));
        let shared = Arc::new(Mutex::new(SharedBuffers {
            buffer: None,
            buffer_track_id: None,
            retired_buffer: None,
            retired_pages: None,
            mix_next: None,
            retired_mix: None,
            dsp_cfg: initial_dsp,
            desired_device: saved_device.clone(),
        }));

        let (device_watch_tx, device_watch_rx) = tokio::sync::watch::channel(AudioDeviceStatus {
            actual_device: None,
            desired_device: saved_device,
            is_fallback: false,
            health: AudioDeviceHealth::Initializing,
            disconnected_event_seq: 0,
        });

        let alive = Arc::new(AtomicBool::new(true));
        spawn_cpal_output_thread(
            atomics.clone(),
            shared.clone(),
            alive.clone(),
            device_watch_tx,
        );

        let init_state = if init_queue.is_empty() {
            PlayState::Stopped
        } else {
            PlayState::Paused
        };

        let storage = api.storage();
        let (storage_writes, writes) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(write) = writes.recv() {
                let result = match write {
                    PlaybackWrite::Session(session) => {
                        storage.set_json("playback_session_v1", &session)
                    }
                    PlaybackWrite::Play(track, listened_ms, started_at) => {
                        storage.upsert_play_at(&track, listened_ms, started_at)
                    }
                    PlaybackWrite::Flush(done) => {
                        let _ = done.send(());
                        continue;
                    }
                };
                if let Err(error) = result {
                    tracing::warn!("Could not save playback data: {error}");
                }
            }
        });

        let engine = Arc::new(Self {
            rt,
            api,
            storage_writes,
            atomics: atomics.clone(),
            shared,
            meta: RwLock::new(EngineMeta {
                state: init_state,
                queue_state: init_queue,
                repeat: init_rep,
                auto_radio,
                radio_loading: false,
                radio_generation: 1,
                personal_wave: false,
                wave_request: 0,
                error: None,
                auto_skip_errors: true,
                pause_on_device_disconnect: true,
                consecutive_failures: 0,
                failed_streak_entries: Default::default(),
                last_device_disconnect_seq: 0,
                discord_enabled,
                listenbrainz_token: lb_token,
                lastfm_cfg,
                obs_cfg,
                last_saved_lufs_track_id: 0,
                sleep_mode: SleepTimerMode::Off,
                sleep_deadline: None,
                pending_restore_pos_secs: init_pos,
                tried_stream_recovery: false,
                network_retry_attempts: 0,
                last_session_save: Instant::now(),
                tracked_track: None,
                volume_changed_at: None,
                tracked_listened_ms: 0.0,
                tracked_recorded: false,
                last_started_track_id: None,
            }),
            current_cancel: Mutex::new(None),
            prebuffer: Mutex::new(None),
            prebuffer_in_flight: Mutex::new(None),
            prebuffer_failed: Mutex::new(None),
            shuffle_seed: AtomicU64::new(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(1, |time| time.as_nanos() as u64),
            ),
            download_prog: Mutex::new(BatchDownloadProgress::default()),
            download_gate: Arc::new(tokio::sync::Semaphore::new(1)),
            download_changed: tokio::sync::Notify::new(),
            download_failures: Mutex::new(Vec::new()),
            discord: DiscordRpc::new(discord_enabled),
            obs_overlay: Mutex::new(obs_server),
            smtc: Mutex::new(WindowsSmtc::empty()),
            smtc_rx: Mutex::new(None),
            media_ui_events: Mutex::new(Vec::new()),
            events_lock: Mutex::new(()),
            ui_waker: Mutex::new(None),
            _audio_thread_alive: alive.clone(),
            loudness_cache: RwLock::new(std::collections::HashMap::new()),
            device_watch_rx,
        });

        // Background event loop: ensures autoplay, repeat, sleep timer, SMTC and OBS
        // keep working smoothly even when the window is minimized or hidden to tray.
        let weak_eng = Arc::downgrade(&engine);
        let atomics_bg = atomics;
        let alive_bg = alive;
        let _ = std::thread::Builder::new()
            .name("rustsound-audio-events".into())
            .spawn(move || {
                let _ = atomics_bg.event_thread.set(std::thread::current());
                while alive_bg.load(Ordering::Relaxed) {
                    let Some(eng) = weak_eng.upgrade() else {
                        break;
                    };
                    eng.poll_events();
                    drop(eng);
                    std::thread::park_timeout(Duration::from_millis(120));
                }
            });

        engine
    }

    pub fn set_ui_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        *self.ui_waker.lock() = Some(waker);
    }

    fn wake_ui(&self) {
        if let Some(w) = self.ui_waker.lock().clone() {
            w();
        }
    }

    pub fn list_output_devices(&self) -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devs) = host.output_devices() else {
            return Vec::new();
        };
        let mut names: Vec<String> = devs.filter_map(|d| d.name().ok()).collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn set_output_device(&self, name: Option<String>) {
        let clean = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        self.shared.lock().desired_device = clean.clone();
        self.atomics.device_dirty.store(true, Ordering::Release);
        let _ = self.api.storage().set_json("audio_output_device", &clean);
    }

    pub fn set_auto_radio(&self, enabled: bool) {
        self.meta.write().auto_radio = enabled;
        let _ = self.api.storage().set_json("audio_auto_radio", &enabled);
    }

    pub fn set_game_mode(&self, enabled: bool) {
        let previous = self.atomics.game_mode.swap(enabled, Ordering::Relaxed);
        if previous != enabled {
            if enabled {
                self.atomics.clear_spectrum();
            }
            self.download_changed.notify_one();
        }
    }

    pub fn set_spectrum_enabled(&self, enabled: bool) {
        let prev = self
            .atomics
            .spectrum_active
            .swap(enabled, Ordering::Relaxed);
        if prev && !enabled {
            self.atomics.clear_spectrum();
        }
    }

    pub fn set_low_memory_mode(&self, _low_mem: bool) {
        // Three resident pages (~17.8s stereo audio) keep 1 page behind + active + 1 full look-ahead
        // page for smooth cubic interpolation while staying well inside the 200 MiB RAM budget.
        crate::streamer::set_pcm_chunk_budget(3);
    }

    pub fn set_loop_a(&self, secs: Option<f64>) {
        self.atomics
            .loop_a_bits
            .store(secs.unwrap_or(f64::NAN).to_bits(), Ordering::Relaxed);
    }

    pub fn set_loop_b(&self, secs: Option<f64>) {
        self.atomics
            .loop_b_bits
            .store(secs.unwrap_or(f64::NAN).to_bits(), Ordering::Relaxed);
    }

    pub fn clear_ab_loop(&self) {
        self.set_loop_a(None);
        self.set_loop_b(None);
    }

    pub fn ab_loop(&self) -> (Option<f64>, Option<f64>) {
        let a = f64::from_bits(self.atomics.loop_a_bits.load(Ordering::Relaxed));
        let b = f64::from_bits(self.atomics.loop_b_bits.load(Ordering::Relaxed));
        (
            if a.is_finite() { Some(a) } else { None },
            if b.is_finite() { Some(b) } else { None },
        )
    }

    /// Exports `[start_secs..end_secs]` of the currently buffered track as a 16-bit stereo WAV ringtone.
    pub fn export_ringtone_wav(
        &self,
        start_secs: f64,
        end_secs: f64,
        dest: std::path::PathBuf,
    ) -> anyhow::Result<std::path::PathBuf> {
        let buf = self
            .shared
            .lock()
            .buffer
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Сначала включите трек"))?;
        let sr = buf.sample_rate;
        let total = buf.total_frames().max(1);
        let s_frame = ((start_secs.max(0.0) * sr as f64).round() as usize).min(total);
        let e_frame = ((end_secs.max(start_secs + 0.5) * sr as f64).round() as usize).min(total);
        if e_frame <= s_frame {
            anyhow::bail!("Интервал рингтона пуст");
        }
        let pcm = buf.read_stereo_range(s_frame, e_frame)?;
        let wav =
            rc_core::encode_ringtone_wav(&pcm, sr, 0.0, (e_frame - s_frame) as f64 / sr as f64)?;
        std::fs::write(&dest, wav)?;
        Ok(dest)
    }

    pub fn set_listenbrainz_token(&self, token: Option<String>) -> anyhow::Result<()> {
        let clean = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        self.api
            .storage()
            .set_protected_json("listenbrainz_token", &clean)?;
        self.meta.write().listenbrainz_token = clean;
        Ok(())
    }

    pub fn lastfm_config(&self) -> LastFmConfig {
        self.meta.read().lastfm_cfg.clone()
    }

    pub fn set_lastfm_config(&self, cfg: LastFmConfig) -> anyhow::Result<()> {
        self.api
            .storage()
            .set_protected_json("lastfm_config_v1", &cfg)?;
        self.meta.write().lastfm_cfg = cfg;
        Ok(())
    }

    pub fn streamer_overlay_config(&self) -> StreamerOverlayConfig {
        self.meta.read().obs_cfg.clone()
    }

    pub fn set_streamer_overlay_config(&self, cfg: StreamerOverlayConfig) {
        self.meta.write().obs_cfg = cfg.clone();
        let _ = self.api.storage().set_json("streamer_obs_cfg_v1", &cfg);
        self.obs_overlay.lock().sync_config(&self.rt, &cfg);
    }

    pub fn current_track_lufs(&self) -> Option<f32> {
        self.atomics.track_lufs()
    }

    /// Cycles to the next built-in EQ/DSP preset (preserving loudness normalization & crossfade settings),
    /// persists to SQLite, and returns the newly selected preset.
    pub fn cycle_dsp_preset(&self) -> DspPreset {
        const CYCLE: &[DspPreset] = &[
            DspPreset::Flat,
            DspPreset::BassBoost,
            DspPreset::UltraBass,
            DspPreset::PhonkHard,
            DspPreset::Electronic,
            DspPreset::VocalClarity,
            DspPreset::SlowedReverb,
            DspPreset::Nightcore,
            DspPreset::LoFiWarm,
            DspPreset::ClubHall,
            DspPreset::NightDrive,
        ];
        let cur = self.dsp_config();
        let idx = CYCLE.iter().position(|&p| p == cur.preset).unwrap_or(0);
        let next_preset = CYCLE[(idx + 1) % CYCLE.len()];
        self.apply_dsp_preset_preserving_playback_opts(next_preset);
        next_preset
    }

    fn apply_dsp_preset_preserving_playback_opts(&self, preset: DspPreset) {
        let cur = self.dsp_config();
        let mut next = DspConfig::from_preset(preset);
        next.normalize_loudness = cur.normalize_loudness;
        next.target_lufs = cur.target_lufs;
        next.crossfade_secs = cur.crossfade_secs;
        next.skip_silence = cur.skip_silence;
        next.wasapi_exclusive = cur.wasapi_exclusive;
        let _ = self.api.storage().set_json("dsp_config", &next);
        self.update_dsp(next);
    }

    pub fn lyrics_audio_buffer(&self, track_id: u64) -> anyhow::Result<Option<Arc<TrackAudioBuffer>>> {
        if self.current_track().is_none_or(|track| track.id != track_id) {
            anyhow::bail!("Отменено");
        }
        let shared = self.shared.lock();
        let Some(buffer) = shared.buffer.as_ref().filter(|_| shared.buffer_track_id == Some(track_id)) else {
            return Ok(None);
        };
        if let Some(error) = buffer.failure() {
            anyhow::bail!("{error}");
        }
        Ok(buffer.fully_loaded.load(Ordering::Acquire).then(|| buffer.clone()))
    }

    /// Extracts currently decoded PCM as 16 kHz mono for local Whisper ASR alignment.
    pub fn extract_current_track_pcm_16k(&self) -> anyhow::Result<(u64, Vec<f32>, f64)> {
        let track_id = self
            .current_track()
            .map(|t| t.id)
            .ok_or_else(|| anyhow::anyhow!("Сначала включите трек"))?;
        let buf = self
            .shared
            .lock()
            .buffer
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Буфер аудио ещё не готов — подождите 1–2 секунды"))?;
        let (pcm, dur) = buf.read_mono_16k_pcm()?;
        Ok((track_id, pcm, dur))
    }

    pub fn set_sleep_timer_minutes(&self, minutes: Option<u32>) {
        let mut m = self.meta.write();
        self.atomics.sleep_end_of_track.store(false, Ordering::Release);
        self.atomics.set_sleep_fade(1.0);
        match minutes {
            Some(mins) if mins > 0 => {
                m.sleep_mode = SleepTimerMode::Countdown;
                m.sleep_deadline = Some(Instant::now() + Duration::from_secs(mins as u64 * 60));
            }
            _ => {
                m.sleep_mode = SleepTimerMode::Off;
                m.sleep_deadline = None;
            }
        }
    }

    pub fn set_sleep_timer_end_of_track(&self) {
        let mut m = self.meta.write();
        m.sleep_mode = SleepTimerMode::EndOfTrack;
        m.sleep_deadline = None;
        self.atomics.sleep_end_of_track.store(true, Ordering::Release);
        self.atomics.set_sleep_fade(1.0);
    }

    pub fn cancel_sleep_timer(&self) {
        self.set_sleep_timer_minutes(None);
    }

    pub fn set_auto_skip_errors(&self, enabled: bool) {
        self.meta.write().auto_skip_errors = enabled;
    }

    pub fn set_pause_on_device_disconnect(&self, enabled: bool) {
        self.meta.write().pause_on_device_disconnect = enabled;
    }

    pub fn device_status(&self) -> AudioDeviceStatus {
        self.device_watch_rx.borrow().clone()
    }

    pub fn radio_generation(&self) -> u64 {
        self.meta.read().radio_generation
    }

    /// Retries loading the currently selected track from scratch (or current position).
    pub fn retry_current_track(self: &Arc<Self>) {
        let tr = {
            let mut m = self.meta.write();
            m.consecutive_failures = 0;
            m.failed_streak_entries.clear();
            m.tried_stream_recovery = false;
            m.error = None;
            let t = m.queue_state.current_track().cloned();
            if t.is_some() {
                m.state = PlayState::Loading;
            }
            t
        };
        if let Some(tr) = tr {
            self.start_loading_track(tr, None);
        }
    }

    pub fn persist_session_now(&self) {
        let m = self.meta.read();
        let cur_track_id = m.queue_state.current_track().map(|t| t.id);
        let (buf, buf_matches_current) = {
            let s = self.shared.lock();
            (s.buffer.clone(), s.buffer_track_id.is_some() && s.buffer_track_id == cur_track_id)
        };
        let pos_secs = if buf_matches_current {
            buf.as_ref()
                .map(|b| self.atomics.playhead() / b.sample_rate as f64)
                .unwrap_or(0.0)
        } else {
            m.pending_restore_pos_secs.unwrap_or(0.0)
        };
        let (shuffle_played, shuffle_history, priority_next) = m.queue_state.saved_shuffle_state();
        let session = PersistedSession {
            volume: self.atomics.volume(),
            muted: self.atomics.muted.load(Ordering::Relaxed),
            shuffle: m.queue_state.shuffle,
            repeat: m.repeat,
            queue: m.queue_state.tracks_arc(),
            queue_index: m.queue_state.current_index(),
            position_secs: pos_secs,
            shuffle_played,
            shuffle_history,
            priority_next,
        };
        let _ = self.storage_writes.send(PlaybackWrite::Session(session));
    }

    pub fn flush_playback_storage(&self) {
        self.finish_listening();
        self.persist_session_now();
        let (done, wait) = mpsc::channel();
        if self.storage_writes.send(PlaybackWrite::Flush(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }
    }

    fn finish_listening(&self) {
        let mut m = self.meta.write();
        if let Some((track, started_at)) = m.tracked_track.take() {
            let pending = self.atomics.rendered_micros.swap(0, Ordering::AcqRel) / 1000;
            let listened_ms = m.tracked_listened_ms as u64 + pending;
            if listened_ms >= 1_000 {
                let _ = self
                    .storage_writes
                    .send(PlaybackWrite::Play(track, listened_ms, started_at));
            }
        }
        m.tracked_listened_ms = 0.0;
        m.tracked_recorded = false;
    }

    pub fn seek_seconds(&self, target_secs: f64) {
        let shared = self.shared.lock();
        let buf_opt = shared.buffer.clone();
        if let Some(buf) = buf_opt {
            let sr = buf.sample_rate as f64;
            let dur = buf.duration_secs().max(1.0);
            let clamped_secs = target_secs.clamp(0.0, (dur - 0.1).max(0.0));
            let target_frame = (clamped_secs * sr).round() as usize;
            // Instant random-access HLS seek: wake background downloader for this exact frame!
            buf.request_seek_frame(target_frame);
            self.atomics.seeking.store(true, Ordering::Release);
            self.atomics.set_playhead(target_frame as f64);
            drop(shared);
            self.smtc.lock().emit_seeked(clamped_secs);
            let playing = self.atomics.is_playing.load(Ordering::Relaxed);
            if let Some(tr) = self.current_track() {
                self.discord.update_track(&tr, playing, clamped_secs);
            }
        }
    }

    pub fn seek_fraction(&self, frac: f32) {
        let f = frac.clamp(0.0, 0.999) as f64;
        let dur = self
            .shared
            .lock()
            .buffer
            .as_ref()
            .map(|b| b.duration_secs())
            .unwrap_or(0.0);
        if dur > 0.1 {
            self.seek_seconds(dur * f);
        }
    }

    pub fn attach_windows_smtc(&self, hwnd_raw: isize) {
        let (tx, rx) = mpsc::channel();
        let controls = WindowsSmtc::attach(hwnd_raw, tx);
        let (repeat, shuffle) = {
            let m = self.meta.read();
            (m.repeat, m.queue_state.shuffle)
        };
        controls.set_volume(self.atomics.volume());
        controls.set_repeat(repeat);
        controls.set_shuffle(shuffle);
        #[cfg(target_os = "linux")]
        if let Some(track) = self.current_track() {
            controls.update_metadata(&track, self.atomics.is_playing.load(Ordering::Relaxed));
        }
        *self.smtc.lock() = controls;
        *self.smtc_rx.lock() = Some(rx);
    }

    pub fn drain_media_ui_events(&self) -> Vec<MediaUiEvent> {
        let mut q = self.media_ui_events.lock();
        if q.is_empty() {
            Vec::new()
        } else {
            std::mem::take(&mut *q)
        }
    }

    pub fn set_discord_enabled(&self, enabled: bool) {
        self.meta.write().discord_enabled = enabled;
        self.discord.set_enabled(enabled);
        if enabled {
            self.refresh_discord_activity();
        }
    }

    pub fn discord_status(&self) -> DiscordStatus {
        self.discord.status()
    }

    fn refresh_discord_activity(&self) {
        let snapshot = self.snapshot();
        if let Some(track) = snapshot.current_track {
            self.discord.update_track(&track, snapshot.state.is_active(), snapshot.position_secs);
        }
    }

    /// Обрабатывает события аудиодвижка (вызывается фоновым потоком даже при скрытом окне и безопасно из UI):
    /// SMTC, таймер сна, предзагрузка следующего трека (gapless), автопереход + Auto-Radio, статистика и автосохранение.
    pub fn poll_events(self: &Arc<Self>) {
        let Some(_poll_guard) = self.events_lock.try_lock() else {
            return;
        };
        // 1. Клавиши Windows SMTC
        let pending_keys: Vec<MediaKeyEvent> = {
            let guard = self.smtc_rx.lock();
            if let Some(ref rx) = *guard {
                rx.try_iter().collect()
            } else {
                Vec::new()
            }
        };
        for key in pending_keys {
            match key {
                MediaKeyEvent::Play => self.play(),
                MediaKeyEvent::Pause => self.pause(),
                MediaKeyEvent::TogglePlayPause => self.toggle_play_pause(),
                MediaKeyEvent::Next => self.next_track(),
                MediaKeyEvent::Previous => self.prev_track(),
                MediaKeyEvent::Stop => self.pause(),
                MediaKeyEvent::SeekRelativeUs(offset_us) => {
                    let cur = self.snapshot().position_secs;
                    self.seek_seconds(cur + (offset_us as f64 / 1_000_000.0));
                }
                MediaKeyEvent::SetPositionUs(pos_us) => {
                    self.seek_seconds(pos_us.max(0) as f64 / 1_000_000.0);
                }
                MediaKeyEvent::SetVolume(vol) => self.set_volume(vol),
                MediaKeyEvent::SetRepeat(mode) => self.set_repeat(mode),
                MediaKeyEvent::SetShuffle(enabled) => self.set_shuffle(enabled),
                MediaKeyEvent::Raise => {
                    let mut q = self.media_ui_events.lock();
                    if q.len() < 16 {
                        q.push(MediaUiEvent::Raise);
                    }
                    drop(q);
                    if let Some(waker) = self.ui_waker.lock().clone() {
                        waker();
                    }
                }
                MediaKeyEvent::Quit => {
                    let mut q = self.media_ui_events.lock();
                    if q.len() < 16 {
                        q.push(MediaUiEvent::Quit);
                    }
                    drop(q);
                    if let Some(waker) = self.ui_waker.lock().clone() {
                        waker();
                    }
                }
            }
        }

        // 1b. Local HTTP/JSON Control API commands (127.0.0.1)
        let obs_cmds = self.obs_overlay.lock().drain_commands();
        for cmd in obs_cmds {
            match cmd {
                ObsControlCommand::Play => self.play(),
                ObsControlCommand::Pause => self.pause(),
                ObsControlCommand::Toggle => self.toggle_play_pause(),
                ObsControlCommand::Next => self.next_track(),
                ObsControlCommand::Prev => self.prev_track(),
                ObsControlCommand::SetVolume(v) => self.set_volume(v),
                ObsControlCommand::Seek(secs) => self.seek_seconds(secs),
                ObsControlCommand::SetEqPreset(preset_name) => match preset_name.as_deref() {
                    Some(name) => {
                        let low = name.trim().to_ascii_lowercase();
                        let picked = match low.as_str() {
                            "flat" => Some(DspPreset::Flat),
                            "bassboost" | "bass" => Some(DspPreset::BassBoost),
                            "ultrabass" => Some(DspPreset::UltraBass),
                            "phonk" | "phonkhard" => Some(DspPreset::PhonkHard),
                            "electronic" => Some(DspPreset::Electronic),
                            "vocal" | "vocalclarity" => Some(DspPreset::VocalClarity),
                            "slowed" | "slowedreverb" => Some(DspPreset::SlowedReverb),
                            "nightcore" => Some(DspPreset::Nightcore),
                            "lofi" | "lofiwarm" => Some(DspPreset::LoFiWarm),
                            "club" | "clubhall" => Some(DspPreset::ClubHall),
                            "nightdrive" => Some(DspPreset::NightDrive),
                            _ => None,
                        };
                        if let Some(p) = picked {
                            self.apply_dsp_preset_preserving_playback_opts(p);
                        } else {
                            let _ = self.cycle_dsp_preset();
                        }
                    }
                    None => {
                        let _ = self.cycle_dsp_preset();
                    }
                },
            }
        }

        // 2. Sleep Timer countdown with smooth 20s cosine fade-out
        let mut trigger_sleep_pause = false;
        {
            let mut m = self.meta.write();
            if m.sleep_mode == SleepTimerMode::Countdown {
                if let Some(dl) = m.sleep_deadline {
                    let now = Instant::now();
                    if now >= dl {
                        m.sleep_mode = SleepTimerMode::Off;
                        m.sleep_deadline = None;
                        trigger_sleep_pause = true;
                    } else {
                        let rem = dl.duration_since(now).as_secs_f32();
                        let fade = if rem < 20.0 {
                            let x = (rem / 20.0).clamp(0.0, 1.0);
                            0.5 - 0.5 * (std::f32::consts::PI * x).cos()
                        } else {
                            1.0
                        };
                        self.atomics.set_sleep_fade(fade);
                    }
                }
            } else {
                self.atomics.set_sleep_fade(1.0);
            }
        }
        if trigger_sleep_pause {
            self.pause();
            self.atomics.set_sleep_fade(1.0);
            self.wake_ui();
        }

        // 2b. Check audio output device disconnect (e.g. unplugged headphones -> auto-pause if configured)
        let mut trigger_device_pause = false;
        {
            let dev_st = self.device_watch_rx.borrow().clone();
            let mut m = self.meta.write();
            if dev_st.disconnected_event_seq > m.last_device_disconnect_seq {
                m.last_device_disconnect_seq = dev_st.disconnected_event_seq;
                if m.pause_on_device_disconnect
                    && (self.atomics.is_playing.load(Ordering::Relaxed)
                        || matches!(m.state, PlayState::Playing | PlayState::Loading))
                {
                    trigger_device_pause = true;
                }
            }
        }
        if trigger_device_pause {
            self.pause();
            self.wake_ui();
        }

        // 3. Play history (>= 30s) + periodic session persistence
        let is_actively_playing = self.atomics.is_playing.load(Ordering::Relaxed);
        let mut need_persist = false;
        {
            let mut m = self.meta.write();
            let rendered_ms =
                self.atomics.rendered_micros.swap(0, Ordering::AcqRel) as f64 / 1000.0;
            if rendered_ms > 50.0 {
                m.network_retry_attempts = 0;
                if m.consecutive_failures > 0 {
                    m.consecutive_failures = 0;
                    m.failed_streak_entries.clear();
                }
            }
            let cur_track = m.queue_state.current_track().cloned();
            if let Some(tr) = cur_track {
                if m.tracked_track.is_none() && is_actively_playing && m.state == PlayState::Playing
                {
                    let started_at = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |time| time.as_secs() as i64);
                    m.tracked_track = Some((tr.clone(), started_at));
                }
                m.tracked_listened_ms += rendered_ms;
                // Periodically checkpoint active listening progress (~every 30s) via upsert
                // so a sudden exit/crash never loses the track from Year in Review.
                let cur_ms = m.tracked_listened_ms as u64;
                if cur_ms >= 30_000
                    && (cur_ms / 30_000) > ((m.tracked_listened_ms - rendered_ms).max(0.0) as u64 / 30_000)
                    && let Some((ref t_track, t_started)) = m.tracked_track
                {
                    let _ = self.storage_writes.send(PlaybackWrite::Play(
                        t_track.clone(),
                        cur_ms,
                        t_started,
                    ));
                }
                if !m.tracked_recorded && m.tracked_listened_ms >= 30_000.0 {
                    m.tracked_recorded = true;
                    if let Some(ref lb_tok) = m.listenbrainz_token {
                        let net = self.api.net();
                        let tok = lb_tok.clone();
                        let tr_c = tr.clone();
                        self.rt.spawn(async move {
                            let _ = submit_listenbrainz_scrobble(&net, &tok, &tr_c).await;
                        });
                    }
                    if m.lastfm_cfg.is_ready() {
                        let net = self.api.net();
                        let lfm = m.lastfm_cfg.clone();
                        let tr_c = tr.clone();
                        let ts = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        self.rt.spawn(async move {
                            match submit_lastfm_scrobble(&net, &lfm, &tr_c, ts).await {
                                Ok(crate::lastfm::LastFmOutcome::Accepted) => {}
                                Ok(other) => {
                                    tracing::warn!("Last.fm scrobble non-accepted: {other:?}");
                                }
                                Err(err) => {
                                    tracing::warn!("Last.fm scrobble failed: {err}");
                                }
                            }
                        });
                    }
                }
            }
            if m.obs_cfg.enabled {
                let dur = m
                    .queue_state
                    .current_track()
                    .map(|t| t.duration_ms() as f64 / 1000.0)
                    .unwrap_or(0.0);
                let (pos_s, eq_preset_title) = {
                    let s = self.shared.lock();
                    let sr = s
                        .buffer
                        .as_ref()
                        .map(|b| b.sample_rate as f64)
                        .unwrap_or(44100.0);
                    (self.atomics.playhead() / sr, s.dsp_cfg.preset.title().to_string())
                };
                let cur_tr = m.queue_state.current_track();
                let rep_str = match m.repeat {
                    RepeatMode::Off => "off",
                    RepeatMode::All => "all",
                    RepeatMode::One => "one",
                };
                self.obs_overlay.lock().update_state(ObsNowPlaying {
                    track_id: cur_tr.map(|t| t.id).unwrap_or(0),
                    playing: is_actively_playing,
                    title: cur_tr.map(|t| t.title.clone()).unwrap_or_default(),
                    artist: cur_tr
                        .map(|t| t.user.display_name().to_string())
                        .unwrap_or_default(),
                    artwork_url: cur_tr
                        .and_then(|t| t.best_artwork_url())
                        .unwrap_or_default(),
                    position_secs: pos_s,
                    duration_secs: dur,
                    progress: if dur > 0.5 {
                        (pos_s / dur).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    },
                    volume: self.atomics.volume(),
                    muted: self.atomics.muted.load(Ordering::Relaxed),
                    shuffle: m.queue_state.shuffle,
                    repeat: rep_str.to_string(),
                    eq_preset: eq_preset_title,
                    loudness_lufs: self.atomics.track_lufs(),
                });
            }
            #[cfg(target_os = "linux")]
            {
                let pos_now = {
                    let s = self.shared.lock();
                    let sr = s
                        .buffer
                        .as_ref()
                        .map(|b| b.sample_rate as f64)
                        .unwrap_or(44100.0);
                    self.atomics.playhead() / sr
                };
                let vol_now = self.atomics.volume();
                let smtc = self.smtc.lock();
                smtc.set_position(pos_now);
                smtc.set_volume(vol_now);
            }
            if m.volume_changed_at
                .is_some_and(|change| change.elapsed() >= Duration::from_millis(400))
            {
                m.volume_changed_at = None;
                need_persist = true;
            }
            if is_actively_playing && m.last_session_save.elapsed() >= Duration::from_secs(12) {
                m.last_session_save = Instant::now();
                need_persist = true;
            }
        }
        if need_persist {
            self.persist_session_now();
        }

        // Keep the active buffer, its playhead and the current track paired while
        // publishing measurements or a stream error.
        let Some(current_load) = self.current_cancel.try_lock() else {
            return;
        };
        let active_buffer = self.shared.lock().buffer.clone();
        if let Some(ref buffer) = active_buffer
            && let Some((lufs, peak)) = buffer.measured_lufs()
        {
            if self.atomics.track_lufs().is_none() || buffer.fully_loaded.load(Ordering::Acquire) {
                self.atomics.set_track_lufs(Some(lufs));
            }
            if buffer.fully_loaded.load(Ordering::Acquire) {
                let mut m = self.meta.write();
                let cur_tid = m.queue_state.current_track().map_or(0, |t| t.id);
                if m.state != PlayState::Loading
                    && cur_tid != 0
                    && m.last_saved_lufs_track_id != cur_tid
                {
                    m.last_saved_lufs_track_id = cur_tid;
                    let st = self.api.storage();
                    self.rt.spawn_blocking(move || {
                        let _ = st.set_track_loudness(
                            cur_tid,
                            rc_core::TrackLoudness {
                                integrated_lufs: lufs,
                                true_peak_db: peak,
                            },
                        );
                    });
                }
            }
        }
        let playhead = self.atomics.playhead();
        if let Some(buffer) = active_buffer
            && let Some(error) = buffer.failure()
            && (playhead + 2.0 >= buffer.total_frames() as f64
                || !buffer.has_frame(playhead as usize))
        {
            let mut meta = self.meta.write();
            if matches!(meta.state, PlayState::Playing | PlayState::Paused) {
                let dev_health = self.device_watch_rx.borrow().health.clone();
                let failure_kind = if matches!(
                    dev_health,
                    AudioDeviceHealth::NoOutputDevice | AudioDeviceHealth::StreamError(_)
                ) {
                    crate::queue::RecoveryFailureKind::AudioDeviceUnavailable
                } else {
                    crate::queue::classify_playback_error(&error)
                };
                if failure_kind == crate::queue::RecoveryFailureKind::NetworkDown
                    && meta.state == PlayState::Playing
                    && meta.network_retry_attempts < 3
                    && let Some(generation) = current_load.as_ref().cloned()
                    && let Some(track) = meta.queue_state.current_track().filter(|track| !track.is_local()).cloned()
                {
                    let position = (playhead / buffer.sample_rate as f64).max(0.0);
                    meta.network_retry_attempts += 1;
                    let attempt = meta.network_retry_attempts;
                    meta.state = PlayState::Loading;
                    meta.pending_restore_pos_secs = Some(position);
                    self.atomics.is_playing.store(false, Ordering::Release);
                    drop(meta);
                    drop(current_load);
                    self.schedule_network_retry(track, Some(position), generation, attempt);
                    self.wake_ui();
                    return;
                }
                if let Some(eid) = meta.queue_state.current_entry_id() {
                    meta.failed_streak_entries.insert(eid);
                }
                let has_next = meta.queue_state.can_advance(meta.personal_wave, meta.repeat == RepeatMode::All);
                let action = crate::queue::decide_playback_recovery(
                    crate::queue::RecoveryPolicyInput {
                        failure_kind,
                        already_retried_current: meta.tried_stream_recovery
                            || meta
                                .queue_state
                                .current_track()
                                .is_none_or(|t| t.is_local()),
                        auto_skip_enabled: meta.auto_skip_errors && meta.state == PlayState::Playing,
                        consecutive_failures: meta.consecutive_failures,
                        queue_len: meta.queue_state.len(),
                        failed_unique_in_streak: meta.failed_streak_entries.len(),
                        has_next_track: has_next,
                    },
                );
                match action {
                    crate::queue::RecoveryAction::RetryCurrent
                        if current_load.is_some()
                            && meta
                                .queue_state
                                .current_track()
                                .is_some_and(|t| !t.is_local()) =>
                    {
                        let track = meta.queue_state.current_track().cloned().unwrap();
                        let position = (playhead / buffer.sample_rate as f64).max(0.0);
                        meta.tried_stream_recovery = true;
                        meta.state = PlayState::Loading;
                        drop(meta);
                        let generation = current_load.as_ref().cloned();
                        drop(current_load);
                        self.start_loading_track_with_preference(track, Some(position), generation);
                        self.wake_ui();
                        return;
                    }
                    crate::queue::RecoveryAction::SkipNext => {
                        meta.consecutive_failures = meta.consecutive_failures.saturating_add(1);
                        meta.tried_stream_recovery = false;
                        drop(meta);
                        drop(current_load);
                        self.advance_next(None);
                        self.wake_ui();
                        return;
                    }
                    crate::queue::RecoveryAction::PreservePositionAndStop { reason }
                    | crate::queue::RecoveryAction::StopWithDiagnostics { reason } => {
                        self.atomics.is_playing.store(false, Ordering::Release);
                        meta.state = PlayState::Error;
                        meta.error = Some(format!("{reason} ({error})"));
                        drop(meta);
                        self.smtc.lock().set_status(false);
                        self.discord.clear_activity();
                        self.wake_ui();
                        return;
                    }
                    crate::queue::RecoveryAction::RetryCurrent => {
                        self.atomics.is_playing.store(false, Ordering::Release);
                        meta.state = PlayState::Error;
                        meta.error = Some(error);
                        drop(meta);
                        self.smtc.lock().set_status(false);
                        self.discord.clear_activity();
                        self.wake_ui();
                        return;
                    }
                }
            }
        }
        drop(current_load);

        // 4. Gapless pre-buffering of the next track ~12s before end
        if is_actively_playing {
            self.maybe_prebuffer_next();
        }

        // 5. Auto-advance on track finish (+ SleepTimer::EndOfTrack + Auto-Radio)
        let finished = self
            .atomics
            .finished_playhead
            .swap(u64::MAX, Ordering::AcqRel);
        if finished != u64::MAX
            && finished == self.atomics.playhead_frames_bits.load(Ordering::Acquire)
        {
            self.atomics.is_playing.store(false, Ordering::Release);
            self.finish_listening();
            let sleep_eot = {
                let mut m = self.meta.write();
                if m.sleep_mode == SleepTimerMode::EndOfTrack {
                    m.sleep_mode = SleepTimerMode::Off;
                    true
                } else {
                    false
                }
            };
            if sleep_eot {
                self.atomics.sleep_end_of_track.store(false, Ordering::Release);
                self.pause();
                self.meta.write().state = PlayState::Finished;
                self.wake_ui();
                return;
            }

            let repeat = self.meta.read().repeat;
            match repeat {
                RepeatMode::One => {
                    self.seek_seconds(0.0);
                    self.play();
                    self.wake_ui();
                }
                RepeatMode::All | RepeatMode::Off => {
                    let (can_next, radio_seed) = {
                        let m = self.meta.read();
                        let next_ok = m.queue_state.can_advance(m.personal_wave, repeat == RepeatMode::All);
                        let seed =
                            if !next_ok && (m.auto_radio || m.personal_wave) && !m.radio_loading {
                                m.queue_state.current_track().cloned()
                            } else {
                                None
                            };
                        (next_ok, seed)
                    };
                    if can_next {
                        let next_id = self.atomics.finished_mix_track.load(Ordering::Acquire);
                        let heard = self.atomics.finished_mix_micros.load(Ordering::Acquire) as f64
                            / 1_000_000.0;
                        self.advance_next((heard > 0.0).then_some((next_id, heard)));
                        self.wake_ui();
                    } else if let Some(seed_track) = radio_seed {
                        if seed_track.is_local() {
                            self.meta.write().state = PlayState::Paused;
                            self.smtc.lock().set_status(false);
                            self.wake_ui();
                            return;
                        }
                        if self.meta.read().personal_wave {
                            self.refill_wave(Some(seed_track.id), false);
                            self.wake_ui();
                            return;
                        }
                        let request = {
                            let mut m = self.meta.write();
                            m.radio_loading = true;
                            m.wave_request
                        };
                        let eng = self.clone();
                        let api = self.api.clone();
                        let session = api.session_generation();
                        self.rt.spawn(async move {
                            let res = api.get_related_tracks(seed_track.id, 15).await;
                            let next_to_play = {
                                let mut m = eng.meta.write();
                                if m.wave_request != request {
                                    return;
                                }
                                if api.session_generation() != session {
                                    m.radio_loading = false;
                                    return;
                                }
                                m.radio_loading = false;
                                let user_paused = m.state == PlayState::Paused;
                                match res {
                                    Ok(rel) if !rel.is_empty() => {
                                        let existing: std::collections::HashSet<u64> =
                                            m.queue_state.tracks_slice().iter().map(|t| t.id).collect();
                                        let fresh: Vec<Track> = rel
                                            .into_iter()
                                            .filter(|t| !existing.contains(&t.id))
                                            .collect();
                                        if fresh.is_empty() {
                                            m.state = PlayState::Paused;
                                            None
                                        } else {
                                            let next_idx = m.queue_state.len();
                                            m.queue_state.extend_end(fresh);
                                            if user_paused {
                                                // User explicitly paused while radio was loading: keep tracks queued without resuming audio!
                                                None
                                            } else {
                                                m.state = PlayState::Loading;
                                                m.queue_state.jump_to(next_idx)
                                            }
                                        }
                                    }
                                    _ => {
                                        m.state = PlayState::Paused;
                                        None
                                    }
                                }
                            };
                            if let Some(tr) = next_to_play {
                                eng.start_loading_track(tr, None);
                            } else {
                                eng.smtc.lock().set_status(false);
                                eng.refresh_discord_activity();
                            }
                        });
                    } else {
                        self.meta.write().state = PlayState::Finished;
                        self.smtc.lock().set_status(false);
                        self.discord.clear_activity();
                    }
                }
            }
        }
    }

    fn maybe_prebuffer_next(self: &Arc<Self>) {
        let buf_opt = self.shared.lock().buffer.clone();
        let Some(buf) = buf_opt else {
            return;
        };
        let pos = self.atomics.playhead() / buf.sample_rate as f64;
        let dur = buf.duration_secs();
        if dur < 4.0 || (dur - pos) > (dur * 0.5).min(14.0) {
            return;
        }
        let next_track = {
            let m = self.meta.read();
            if m.repeat == RepeatMode::One {
                None
            } else {
                m.queue_state
                    .peek_next_index(m.personal_wave, m.repeat == RepeatMode::All)
                    .or_else(|| {
                        (m.queue_state.shuffle && !m.personal_wave
                            && m.queue_state.can_advance(false, m.repeat == RepeatMode::All))
                            .then(|| m.queue_state.shuffle_next_index(self.shuffle_seed.load(Ordering::Relaxed) as usize))
                            .flatten()
                    })
                    .and_then(|idx| m.queue_state.get(idx).cloned())
            }
        };
        let Some(next) = next_track else {
            self.cancel_pending_prebuffer();
            self.shared.lock().mix_next = None;
            return;
        };
        let cached = self.prebuffer.lock().as_ref()
            .filter(|(id, _, _)| *id == next.id)
            .map(|(_, buffer, _)| Arc::clone(buffer));
        if let Some(buffer) = cached {
            self.cancel_pending_prebuffer();
            let mut shared = self.shared.lock();
            if shared.mix_next.as_ref().is_none_or(|(id, _)| *id != next.id) {
                shared.mix_next = Some((next.id, buffer));
            }
            return;
        }
        if *self.prebuffer_failed.lock() == Some(next.id) {
            return;
        }
        self.shared.lock().mix_next = None;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut in_flight = self.prebuffer_in_flight.lock();
            if in_flight.as_ref().is_some_and(|(id, _)| *id == next.id) {
                return;
            }
            if let Some((_, previous)) = in_flight.replace((next.id, cancel.clone())) {
                previous.store(true, Ordering::Release);
            }
        }

        let eng = self.clone();
        let api = self.api.clone();
        let track_id = next.id;
        let cancel_c = cancel.clone();
        self.rt.spawn(async move {
            let result = start_streaming_track(api, next, cancel_c.clone()).await;
            let mut in_flight = eng.prebuffer_in_flight.lock();
            if !in_flight
                .as_ref()
                .is_some_and(|(_, active)| Arc::ptr_eq(active, &cancel_c))
            {
                return;
            }
            *in_flight = None;
            if let Ok(pb) = result {
                let mut slot = eng.prebuffer.lock();
                eng.shared.lock().mix_next = Some((track_id, pb.clone()));
                if let Some((_, old_b, old_c)) = slot.replace((track_id, pb, cancel)) {
                    old_c.store(true, Ordering::Release);
                    old_b.cancelled.store(true, Ordering::Release);
                }
            } else {
                *eng.prebuffer_failed.lock() = Some(track_id);
            }
        });
    }

    fn cancel_pending_prebuffer(&self) {
        if let Some((_, cancel)) = self.prebuffer_in_flight.lock().take() {
            cancel.store(true, Ordering::Release);
        }
    }

    pub fn play_queue(self: &Arc<Self>, queue: Vec<Track>, start_index: usize) {
        if queue.is_empty() {
            return;
        }
        let idx = start_index.min(queue.len() - 1);
        let track = queue[idx].clone();
        {
            let mut m = self.meta.write();
            m.personal_wave = false;
            m.radio_loading = false;
            m.wave_request = m.wave_request.wrapping_add(1);
            m.radio_generation = m.radio_generation.wrapping_add(1);
            m.queue_state.replace_all(queue, idx);
            m.state = PlayState::Loading;
            m.error = None;
            m.consecutive_failures = 0;
            m.failed_streak_entries.clear();
            m.pending_restore_pos_secs = None;
        }
        self.persist_session_now();
        self.start_loading_track(track, None);
    }

    pub fn start_personal_wave(self: &Arc<Self>, seed: Option<u64>) {
        self.refill_wave(seed, true);
    }

    pub fn hide_wave_track(self: &Arc<Self>, track_id: u64) {
        let mut hidden: std::collections::HashSet<u64> = self
            .api
            .storage()
            .get_json("wave_hidden_tracks")
            .unwrap_or_default();
        hidden.insert(track_id);
        let _ = self.api.storage().set_json("wave_hidden_tracks", &hidden);
        self.next_track();
    }

    fn refill_wave(self: &Arc<Self>, seed: Option<u64>, initial: bool) {
        let (request, seen) = {
            let mut m = self.meta.write();
            if m.radio_loading {
                return;
            }
            m.radio_loading = true;
            m.personal_wave = true;
            m.wave_request = m.wave_request.wrapping_add(1);
            if initial {
                m.radio_generation = m.radio_generation.wrapping_add(1);
            }
            let seen = if initial {
                Default::default()
            } else {
                m.queue_state.tracks_slice().iter().map(|t| t.id).collect()
            };
            (m.wave_request, seen)
        };
        let engine = self.clone();
        let session = self.api.session_generation();
        self.rt.spawn(async move {
            let result = engine.api.get_personal_wave(seed, &seen).await;
            let track = {
                let mut m = engine.meta.write();
                if m.wave_request != request || !m.personal_wave {
                    return;
                }
                if engine.api.session_generation() != session {
                    m.radio_loading = false;
                    m.personal_wave = false;
                    m.state = PlayState::Paused;
                    return;
                }
                m.radio_loading = false;
                let tracks = match result {
                    Ok(tracks) if !tracks.is_empty() => tracks,
                    _ => {
                        m.error = Some(
                            "Для волны сейчас нет новых треков. Попробуй начать с другого трека."
                                .into(),
                        );
                        if initial {
                            m.personal_wave = false;
                        } else {
                            m.state = PlayState::Paused;
                        }
                        return;
                    }
                };
                let user_paused = !initial && m.state == PlayState::Paused;
                if initial {
                    m.queue_state.replace_all(tracks, 0);
                } else {
                    if m.queue_state.len() > 150 {
                        let trim = m.queue_state.len() - 150;
                        m.queue_state.trim_front(trim);
                    }
                    let next_idx = m.queue_state.len();
                    m.queue_state.extend_end(tracks);
                    if user_paused {
                        return;
                    }
                    let _ = m.queue_state.jump_to(next_idx);
                }
                m.state = PlayState::Loading;
                m.error = None;
                m.consecutive_failures = 0;
                m.failed_streak_entries.clear();
                m.pending_restore_pos_secs = None;
                let Some(t) = m.queue_state.current_track().cloned() else {
                    return;
                };
                t
            };
            engine.persist_session_now();
            engine.start_loading_track(track, None);
        });
    }

    pub fn play_single(self: &Arc<Self>, track: Track) {
        self.play_queue(vec![track], 0);
    }

    pub fn play_at_offset(
        self: &Arc<Self>,
        queue: Vec<Track>,
        start_index: usize,
        offset_secs: f64,
    ) {
        if queue.is_empty() {
            return;
        }
        let idx = start_index.min(queue.len() - 1);
        let track = queue[idx].clone();
        {
            let mut m = self.meta.write();
            m.personal_wave = false;
            m.radio_loading = false;
            m.wave_request = m.wave_request.wrapping_add(1);
            m.radio_generation = m.radio_generation.wrapping_add(1);
            m.queue_state.replace_all(queue, idx);
            m.state = PlayState::Loading;
            m.error = None;
            m.consecutive_failures = 0;
            m.failed_streak_entries.clear();
            m.pending_restore_pos_secs = None;
        }
        self.start_loading_track(track, Some(offset_secs));
    }

    pub fn enqueue_next(&self, track: Track) {
        let mut m = self.meta.write();
        m.queue_state.enqueue_next(track);
        drop(m);
        self.persist_session_now();
    }

    /// Inserts a radio recommendation batch right after the currently playing track
    /// in exact API order (never reversed), ignoring stale responses after queue replacement.
    pub fn enqueue_radio_batch(&self, expected_generation: u64, tracks: Vec<Track>) -> bool {
        if tracks.is_empty() {
            return false;
        }
        let mut m = self.meta.write();
        if m.radio_generation != expected_generation {
            return false;
        }
        let mut existing: std::collections::HashSet<u64> =
            m.queue_state.tracks_slice().iter().map(|t| t.id).collect();
        let fresh: Vec<Track> = tracks
            .into_iter()
            .filter(|t| existing.insert(t.id))
            .collect();
        if fresh.is_empty() {
            return false;
        }
        m.queue_state.insert_batch_after_current(fresh);
        drop(m);
        self.persist_session_now();
        true
    }

    pub fn enqueue_end(&self, track: Track) {
        let mut m = self.meta.write();
        m.queue_state.enqueue_end(track);
        drop(m);
        self.persist_session_now();
    }

    pub fn remove_from_queue(&self, idx: usize) {
        let changed = self.meta.write().queue_state.remove_at(idx);
        if changed {
            self.persist_session_now();
        }
    }

    pub fn move_queue_item(&self, from: usize, to: usize) {
        let changed = self.meta.write().queue_state.move_item(from, to);
        if changed {
            self.persist_session_now();
        }
    }

    pub fn jump_to_queue_index(self: &Arc<Self>, idx: usize) {
        let tr = {
            let mut m = self.meta.write();
            let Some(track) = m.queue_state.jump_to(idx) else {
                return;
            };
            m.state = PlayState::Loading;
            m.error = None;
            m.consecutive_failures = 0;
            m.failed_streak_entries.clear();
            m.pending_restore_pos_secs = None;
            track
        };
        self.persist_session_now();
        self.start_loading_track(tr, None);
    }

    pub fn clear_upcoming_queue(&self) {
        let mut m = self.meta.write();
        if m.queue_state.len() <= 1 {
            return;
        }
        m.radio_generation = m.radio_generation.wrapping_add(1);
        m.queue_state.clear_upcoming();
        drop(m);
        self.persist_session_now();
    }

    fn schedule_network_retry(
        self: &Arc<Self>,
        track: Track,
        position: Option<f64>,
        generation: Arc<AtomicBool>,
        attempt: u8,
    ) {
        self.smtc.lock().set_status(false);
        self.atomics.buffering.store(true, Ordering::Release);
        let engine = Arc::downgrade(self);
        self.rt.spawn(async move {
            tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
            if let Some(engine) = engine.upgrade() {
                engine.start_loading_track_with_preference(track, position, Some(generation));
            }
        });
    }

    fn start_loading_track(self: &Arc<Self>, track: Track, initial_seek_secs: Option<f64>) {
        self.start_loading_track_with_preference(track, initial_seek_secs, None);
    }

    fn start_loading_track_with_preference(
        self: &Arc<Self>, track: Track, initial_seek_secs: Option<f64>,
        recover_generation: Option<Arc<AtomicBool>>,
    ) {
        let mut current = self.current_cancel.lock();
        if let Some(generation) = &recover_generation
            && (!current.as_ref().is_some_and(|active| Arc::ptr_eq(active, generation))
                || self.current_track().is_none_or(|active| active.id != track.id))
        {
            return;
        }
        let recovering = recover_generation.is_some();
        if recovering && self.meta.read().state == PlayState::Paused {
            if let Some(cancel) = current.take() {
                cancel.store(true, Ordering::Release);
            }
            self.atomics.buffering.store(false, Ordering::Release);
            return;
        }
        // Automatically clear A-B loop when switching to a different track (even while the previous
        // track is still buffering); preserve on same-track recovery/restore.
        let prev_started = {
            let mut m = self.meta.write();
            let prev = m.last_started_track_id.replace(track.id);
            m.tried_stream_recovery = recovering;
            if !recovering {
                m.network_retry_attempts = 0;
            }
            prev
        };
        let prev_buf_track = self.shared.lock().buffer_track_id;
        let switched_track = prev_started.is_some_and(|prev_id| prev_id != track.id)
            || prev_buf_track.is_some_and(|prev_id| prev_id != track.id);
        if !recovering && switched_track {
            self.clear_ab_loop();
        }
        self.cancel_pending_prebuffer();
        *self.prebuffer_failed.lock() = None;
        self.shared.lock().mix_next = None;
        self.atomics.is_playing.store(false, Ordering::Release);
        self.atomics.seeking.store(false, Ordering::Release);
        self.atomics.buffering.store(true, Ordering::Release);
        self.atomics.set_playhead(self.atomics.playhead());
        self.finish_listening();
        self.atomics.rendered_micros.store(0, Ordering::Release);
        // Never block the caller/UI thread reading SQLite loudness on track switch:
        // check in-memory cache first, and populate asynchronously from SQLite on miss.
        let cached_opt = self.loudness_cache.read().get(&track.id).copied();
        if let Some(lufs) = cached_opt {
            self.atomics.set_track_lufs(lufs);
        } else {
            self.atomics.set_track_lufs(None);
            let eng_lufs = Arc::downgrade(self);
            let st_lufs = self.api.storage();
            let tid_lufs = track.id;
            self.rt.spawn_blocking(move || {
                let lufs = st_lufs
                    .get_track_loudness(tid_lufs)
                    .map(|l| l.integrated_lufs);
                if let Some(eng) = eng_lufs.upgrade() {
                    {
                        let mut cache = eng.loudness_cache.write();
                        if cache.len() >= 1024 {
                            cache.clear();
                        }
                        cache.insert(tid_lufs, lufs);
                    }
                    if eng.current_track().is_some_and(|t| t.id == tid_lufs) {
                        eng.atomics.set_track_lufs(lufs);
                    }
                }
            });
        }
        if let Some(prev) = current.take() {
            prev.store(true, Ordering::Relaxed);
        }

        // Fast gapless path: check if this track was already pre-buffered!
        let prebuf_hit = {
            let mut slot = self.prebuffer.lock();
            if slot
                .as_ref()
                .is_some_and(|(id, buffer, _)| *id == track.id && buffer.failure().is_none())
            {
                slot.take()
            } else {
                if let Some((_, buffer, cancel)) = slot.take() {
                    cancel.store(true, Ordering::Release);
                    buffer.cancelled.store(true, Ordering::Release);
                }
                None
            }
        };

        if let Some((_, buf, cancel)) = prebuf_hit {
            *current = Some(cancel);
            let start_frame = initial_seek_secs
                .map(|sec| {
                    let f = (sec.max(0.0) * buf.sample_rate as f64).round() as usize;
                    buf.request_seek_frame(f);
                    f as f64
                })
                .unwrap_or(0.0);
            let old_buf = {
                let mut s = self.shared.lock();
                s.buffer_track_id = Some(track.id);
                let old = s.buffer.replace(buf);
                self.atomics.set_playhead(start_frame);
                old
            };
            if let Some(old) = old_buf {
                old.cancelled.store(true, Ordering::Relaxed);
                self.rt.spawn_blocking(move || drop(old));
            }
            self.atomics.is_playing.store(true, Ordering::Release);
            {
                let mut m = self.meta.write();
                m.state = PlayState::Playing;
                m.error = None;
            }
            self.smtc.lock().update_metadata(&track, true);
            self.discord
                .update_track(&track, true, initial_seek_secs.unwrap_or(0.0));
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        *current = Some(cancel.clone());

        let old_buf = {
            let mut s = self.shared.lock();
            s.buffer_track_id = None;
            let old = s.buffer.take();
            self.atomics.is_playing.store(false, Ordering::Release);
            self.atomics.set_playhead(0.0);
            old
        };
        if let Some(old) = old_buf {
            old.cancelled.store(true, Ordering::Relaxed);
            self.rt.spawn_blocking(move || drop(old));
        }
        self.atomics.clear_spectrum();

        let engine = self.clone();
        let api = self.api.clone();
        let track_for_meta = track.clone();

        self.rt.spawn(async move {
            let local = track.is_local();
            let start = crate::streamer::start_streaming_track_with_preference(
                api, track, cancel.clone(), recovering,
            );
            let result = if local {
                start.await
            } else {
                tokio::time::timeout(Duration::from_secs(60), start).await
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Таймаут запуска трека. Проверь сеть и аудиовыход.")))
            };
            match result {
                Ok(buf) => {
                    let current = engine.current_cancel.lock();
                    if !current
                        .as_ref()
                        .is_some_and(|active| Arc::ptr_eq(active, &cancel))
                    {
                        buf.cancelled.store(true, Ordering::Relaxed);
                        return;
                    }
                    let start_secs = initial_seek_secs.unwrap_or(0.0);
                    let start_frame = if start_secs > 0.5 {
                        let f = (start_secs * buf.sample_rate as f64).round() as usize;
                        buf.request_seek_frame(f);
                        f as f64
                    } else {
                        0.0
                    };
                    let old_buf = {
                        let mut s = engine.shared.lock();
                        s.buffer_track_id = Some(track_for_meta.id);
                        let old = s.buffer.replace(buf);
                        engine.atomics.set_playhead(start_frame);
                        old
                    };
                    if let Some(old) = old_buf {
                        old.cancelled.store(true, Ordering::Relaxed);
                        engine.rt.spawn_blocking(move || drop(old));
                    }
                    let playing = {
                        let mut m = engine.meta.write();
                        let playing = m.state != PlayState::Paused;
                        if playing {
                            m.state = PlayState::Playing;
                        }
                        m.error = None;
                        playing
                    };
                    engine.atomics.is_playing.store(playing, Ordering::Release);
                    engine.smtc.lock().update_metadata(&track_for_meta, playing);
                    engine
                        .discord
                        .update_track(&track_for_meta, playing, start_secs);
                }
                Err(e) => {
                    let err_str = e.to_string();
                    let diagnostic = format!("{e:#}");
                    let decision = {
                        let mut current = engine.current_cancel.lock();
                        if !current
                            .as_ref()
                            .is_some_and(|active| Arc::ptr_eq(active, &cancel))
                        {
                            return;
                        }
                        let mut m = engine.meta.write();
                        let dev_health = engine.device_watch_rx.borrow().health.clone();
                        let failure_kind = if matches!(
                            dev_health,
                            AudioDeviceHealth::NoOutputDevice | AudioDeviceHealth::StreamError(_)
                        ) {
                            crate::queue::RecoveryFailureKind::AudioDeviceUnavailable
                        } else {
                            crate::queue::classify_playback_error(&diagnostic)
                        };
                        if failure_kind == crate::queue::RecoveryFailureKind::NetworkDown
                            && m.state != PlayState::Paused
                            && !track_for_meta.is_local()
                            && m.network_retry_attempts < 3
                        {
                            m.network_retry_attempts += 1;
                            let attempt = m.network_retry_attempts;
                            m.state = PlayState::Loading;
                            m.pending_restore_pos_secs = initial_seek_secs;
                            drop(m);
                            drop(current);
                            engine.schedule_network_retry(
                                track_for_meta.clone(), initial_seek_secs, Arc::clone(&cancel), attempt,
                            );
                            engine.wake_ui();
                            return;
                        }
                        if let Some(eid) = m.queue_state.current_entry_id() {
                            m.failed_streak_entries.insert(eid);
                        }
                        let has_next = m.queue_state.can_advance(m.personal_wave, m.repeat == RepeatMode::All);
                        let user_paused = m.state == PlayState::Paused;
                        let action = crate::queue::decide_playback_recovery(
                            crate::queue::RecoveryPolicyInput {
                                failure_kind,
                                already_retried_current: recovering
                                    || m.tried_stream_recovery
                                    || track_for_meta.is_local(),
                                auto_skip_enabled: m.auto_skip_errors && !user_paused,
                                consecutive_failures: m.consecutive_failures,
                                queue_len: m.queue_state.len(),
                                failed_unique_in_streak: m.failed_streak_entries.len(),
                                has_next_track: has_next,
                            },
                        );
                        match action {
                            crate::queue::RecoveryAction::RetryCurrent if !user_paused => {
                                m.tried_stream_recovery = true;
                                m.state = PlayState::Loading;
                                let retry_gen = current.clone();
                                (Some((track_for_meta.clone(), initial_seek_secs, retry_gen)), false)
                            }
                            crate::queue::RecoveryAction::SkipNext => {
                                current.take();
                                m.consecutive_failures = m.consecutive_failures.saturating_add(1);
                                m.tried_stream_recovery = false;
                                (None, true)
                            }
                            crate::queue::RecoveryAction::PreservePositionAndStop { reason }
                            | crate::queue::RecoveryAction::StopWithDiagnostics { reason } => {
                                current.take();
                                m.state = PlayState::Error;
                                m.pending_restore_pos_secs = initial_seek_secs;
                                m.error = Some(format!("{reason} ({err_str})"));
                                engine.atomics.buffering.store(false, Ordering::Release);
                                (None, false)
                            }
                            crate::queue::RecoveryAction::RetryCurrent => {
                                current.take();
                                m.state = PlayState::Error;
                                m.error = Some(err_str);
                                engine.atomics.buffering.store(false, Ordering::Release);
                                (None, false)
                            }
                        }
                    };
                    if let Some((retry_track, seek_pos, retry_gen)) = decision.0 {
                        engine.start_loading_track_with_preference(retry_track, seek_pos, retry_gen);
                    } else if decision.1 {
                        engine.advance_next(None);
                    }
                }
            }
            engine.wake_ui();
        });
    }

    pub fn play(self: &Arc<Self>) {
        let current = self.current_cancel.lock();
        let buffer = self.shared.lock().buffer.clone();
        let has_buf = buffer.is_some();
        if let Some(buffer) = buffer.filter(|buf| buf.failure().is_some()) {
            let pos = self.atomics.playhead() / buffer.sample_rate as f64;
            let Some(track) = self.current_track() else {
                return;
            };
            {
                let mut meta = self.meta.write();
                meta.state = PlayState::Loading;
                meta.error = None;
            }
            drop(current);
            self.start_loading_track(track, Some(pos));
            return;
        }
        if has_buf {
            if self.meta.read().state == PlayState::Finished {
                self.seek_seconds(0.0);
            }
            self.atomics.is_playing.store(true, Ordering::Release);
            let pos = self
                .shared
                .lock()
                .buffer
                .as_ref()
                .map(|b| self.atomics.playhead() / b.sample_rate as f64)
                .unwrap_or(0.0);
            self.meta.write().state = PlayState::Playing;
            self.smtc.lock().set_status(true);
            if let Some(tr) = self.current_track() {
                self.discord.update_track(&tr, true, pos);
            }
        } else {
            if current.is_some() {
                self.meta.write().state = PlayState::Loading;
                return;
            }
            // Restored session after restart: load the saved track at the saved timestamp!
            let resume = {
                let mut m = self.meta.write();
                let tr = m.queue_state.current_track().cloned();
                let pos = m.pending_restore_pos_secs.take();
                if tr.is_some() {
                    m.state = PlayState::Loading;
                    m.error = None;
                }
                tr.map(|t| (t, pos))
            };
            if let Some((tr, pos)) = resume {
                drop(current);
                self.start_loading_track(tr, pos);
            }
        }
    }

    pub fn pause(&self) {
        let _current = self.current_cancel.lock();
        self.atomics.is_playing.store(false, Ordering::Release);
        {
            let mut m = self.meta.write();
            if matches!(m.state, PlayState::Playing | PlayState::Loading) {
                m.state = PlayState::Paused;
            }
        }
        self.persist_session_now();
        self.smtc.lock().set_status(false);
        self.refresh_discord_activity();
    }

    pub fn toggle_play_pause(self: &Arc<Self>) {
        if self.atomics.is_playing.load(Ordering::Relaxed)
            || self.meta.read().state == PlayState::Loading
        {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn next_track(self: &Arc<Self>) {
        let can_next = {
            let m = self.meta.read();
            m.personal_wave || m.queue_state.can_advance(false, m.repeat == RepeatMode::All)
        };
        if can_next {
            self.advance_next(None);
        }
    }

    fn advance_next(self: &Arc<Self>, mixed: Option<(u64, f64)>) {
        let wave_tail = {
            let m = self.meta.read();
            if m.personal_wave && !m.queue_state.can_advance(true, false) {
                m.queue_state.current_track().map(|track| track.id)
            } else {
                None
            }
        };
        if let Some(seed) = wave_tail {
            self.refill_wave(Some(seed), false);
            return;
        }
        let next_t = {
            let mut m = self.meta.write();
            if m.queue_state.is_empty() {
                return;
            }
            let seed = self.shuffle_seed.load(Ordering::Relaxed);
            let personal_wave = m.personal_wave;
            let Some(track) = m.queue_state.advance_next(personal_wave, seed as usize) else {
                return;
            };
            let mut next_seed = seed | 1;
            next_seed ^= next_seed << 13;
            next_seed ^= next_seed >> 7;
            next_seed ^= next_seed << 17;
            self.shuffle_seed.store(next_seed, Ordering::Relaxed);
            m.state = PlayState::Loading;
            m.pending_restore_pos_secs = None;
            track
        };
        self.persist_session_now();
        let resume = mixed
            .filter(|(id, _)| *id == next_t.id)
            .map(|(_, seconds)| seconds);
        self.start_loading_track(next_t, resume);
    }

    pub fn prev_track(self: &Arc<Self>) {
        let elapsed = self.snapshot().position_secs;
        if elapsed > 3.5 {
            self.seek_seconds(0.0);
            return;
        }
        let prev_t = {
            let mut m = self.meta.write();
            let Some(track) = m.queue_state.step_prev() else {
                return;
            };
            m.state = PlayState::Loading;
            m.pending_restore_pos_secs = None;
            track
        };
        self.persist_session_now();
        self.start_loading_track(prev_t, None);
    }

    pub fn set_volume(&self, vol: f32) {
        let clamped = vol.clamp(0.0, 1.0);
        self.atomics.set_volume(clamped);
        if clamped > 0.01 {
            self.atomics.muted.store(false, Ordering::Relaxed);
        }
        self.smtc.lock().set_volume(clamped);
        self.meta.write().volume_changed_at = Some(Instant::now());
    }

    pub fn adjust_volume(&self, delta: f32) -> f32 {
        let next = (self.atomics.volume() + delta).clamp(0.0, 1.0);
        self.set_volume(next);
        next
    }

    pub fn toggle_mute(&self) {
        let prev = self.atomics.muted.load(Ordering::Relaxed);
        self.atomics.muted.store(!prev, Ordering::Relaxed);
        self.persist_session_now();
    }

    pub fn set_shuffle(&self, shuffle: bool) {
        let mut m = self.meta.write();
        m.queue_state.set_shuffle(shuffle);
        drop(m);
        self.smtc.lock().set_shuffle(shuffle);
        self.persist_session_now();
    }

    pub fn toggle_shuffle(&self) {
        let next = !self.meta.read().queue_state.shuffle;
        self.set_shuffle(next);
    }

    pub fn set_repeat(&self, repeat: RepeatMode) {
        let mut m = self.meta.write();
        m.repeat = repeat;
        drop(m);
        self.smtc.lock().set_repeat(repeat);
        self.persist_session_now();
    }

    pub fn cycle_repeat(&self) {
        let next = match self.meta.read().repeat {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
        self.set_repeat(next);
    }

    pub fn update_dsp(&self, cfg: DspConfig) {
        self.shared.lock().dsp_cfg = cfg;
        self.atomics.dsp_dirty.store(true, Ordering::Release);
    }

    pub fn dsp_config(&self) -> DspConfig {
        self.shared.lock().dsp_cfg.clone()
    }

    pub fn current_track(&self) -> Option<Track> {
        let m = self.meta.read();
        m.queue_state.current_track().cloned()
    }

    /// Extracts decoded audio of the currently loaded track as 16 kHz mono PCM for Whisper vocal alignment.
    pub fn extract_current_pcm_16k(
        &self,
        expected_track_id: u64,
        max_secs: f64,
    ) -> Option<(Vec<f32>, bool)> {
        let cur_id = self.current_track().map(|t| t.id)?;
        if cur_id != expected_track_id {
            return None;
        }
        let buf = self.shared.lock().buffer.clone()?;
        Some(buf.extract_mono_16k(max_secs))
    }

    pub fn download_offline(
        &self,
        track: Track,
        export_path: Option<PathBuf>,
        on_done: impl FnOnce(anyhow::Result<PathBuf>) + Send + 'static,
    ) {
        let api = self.api.clone();
        let gate = Arc::clone(&self.download_gate);
        self.rt.spawn(async move {
            let res = match gate.acquire().await {
                Ok(_permit) => download_track_offline(api, track, export_path).await,
                Err(error) => Err(error.into()),
            };
            on_done(res);
        });
    }

    /// Downloads a playlist sequentially. Returns false if a batch is already
    /// running or no eligible tracks remain. Cancellation finishes the current track.
    pub fn download_batch_offline(
        self: &Arc<Self>,
        tracks: Vec<Track>,
        on_finish: impl FnOnce(usize, usize, bool) + Send + 'static,
    ) -> bool {
        if self.download_prog.lock().active {
            return false;
        }
        let mut seen = std::collections::HashSet::new();
        let pending: Vec<Track> = tracks.into_iter()
            .filter(|track| seen.insert(track.id) && self.api.storage().get_offline_track_path(track.id).is_none())
            .collect();
        let total = pending.len();
        if total == 0 {
            return false;
        }
        {
            let mut p = self.download_prog.lock();
            // Check again under the same lock used to publish the new batch.
            if p.active {
                return false;
            }
            *p = BatchDownloadProgress::start(total);
            self.download_failures.lock().clear();
        }
        let eng = self.clone();
        let api = self.api.clone();
        self.rt.spawn(async move {
            let mut ok = 0usize;
            let mut fail = 0usize;
            for tr in pending {
                let title = format!("{} — {}", tr.user.display_name(), tr.title);
                let permit = loop {
                    let wait = eng.download_changed.notified();
                    let paused = {
                        let mut progress = eng.download_prog.lock();
                        let game = eng.atomics.game_mode.load(Ordering::Relaxed);
                        progress.paused_for_game = game;
                        if progress.cancel_requested {
                            break None;
                        }
                        progress.paused || game
                    };
                    if paused {
                        eng.wake_ui();
                        wait.await;
                        continue;
                    }
                    let Ok(permit) = eng.download_gate.acquire().await else {
                        break None;
                    };
                    let mut progress = eng.download_prog.lock();
                    if !progress.paused && !eng.atomics.game_mode.load(Ordering::Relaxed) {
                        break progress.begin_track(title.clone()).then_some(permit);
                    }
                };
                let Some(_permit) = permit else {
                    break;
                };
                eng.wake_ui();
                let success = if tr.is_local() {
                    let storage = api.storage();
                    let track = tr.clone();
                    tokio::task::spawn_blocking(move || keep_local_offline(&storage, track))
                        .await
                        .is_ok_and(|result| result.is_ok())
                } else {
                    download_track_offline(api.clone(), tr.clone(), None).await.is_ok()
                };
                if success {
                    ok += 1;
                } else {
                    fail += 1;
                    eng.download_failures.lock().push(tr);
                }
                eng.download_prog.lock().record_result(success);
            }
            let cancelled = eng.download_prog.lock().finish();
            eng.wake_ui();
            on_finish(ok, fail, cancelled);
        });
        true
    }

    pub fn cancel_batch_download(&self) {
        self.download_prog.lock().request_cancel();
        self.download_changed.notify_one();
    }

    pub fn pause_batch_download(&self, paused: bool) {
        let mut progress = self.download_prog.lock();
        if progress.active && !progress.cancel_requested {
            progress.paused = paused;
            self.download_changed.notify_one();
        }
    }

    pub fn retry_batch_download(
        self: &Arc<Self>,
        on_finish: impl FnOnce(usize, usize, bool) + Send + 'static,
    ) -> bool {
        if self.download_prog.lock().active {
            return false;
        }
        let failed = self.download_failures.lock().clone();
        self.download_batch_offline(failed, on_finish)
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        let m = self.meta.read();
        let s = self.shared.lock();
        let (pos, dur, buf_frac, pcm_underruns, pcm_lock_misses, pcm_missing_pages, has_buf) =
            if let Some(ref b) = s.buffer {
                (
                    self.atomics.playhead() / b.sample_rate as f64,
                    b.duration_secs(),
                    b.buffered_fraction(),
                    b.underruns.load(Ordering::Relaxed),
                    b.lock_misses.load(Ordering::Relaxed),
                    b.missing_pages.load(Ordering::Relaxed),
                    true,
                )
            } else {
                let expected = m
                    .queue_state
                    .current_track()
                    .map(|t| t.duration_ms() as f64 / 1000.0)
                    .unwrap_or(0.0);
                (
                    m.pending_restore_pos_secs.unwrap_or(0.0),
                    expected,
                    0.0,
                    0,
                    0,
                    0,
                    false,
                )
            };
        let sleep_rem = match m.sleep_mode {
            SleepTimerMode::Countdown => m
                .sleep_deadline
                .map(|dl| dl.saturating_duration_since(Instant::now()).as_secs()),
            _ => None,
        };
        let dsp = s.dsp_cfg.clone();
        let output_device = s.desired_device.clone();
        drop(s);

        let dev_st = self.device_watch_rx.borrow().clone();
        let state = match m.state {
            PlayState::Playing if self.atomics.seeking.load(Ordering::Acquire) => {
                PlayState::Seeking
            }
            PlayState::Playing if self.atomics.buffering.load(Ordering::Acquire) => {
                PlayState::Buffering
            }
            state => state,
        };
        let playback_stage = match state {
            PlayState::Stopped | PlayState::Finished => PlaybackStage::Idle,
            PlayState::Paused => PlaybackStage::Paused,
            PlayState::Error => PlaybackStage::Error,
            PlayState::Loading if m.network_retry_attempts > 0 => PlaybackStage::Reconnecting,
            PlayState::Loading | PlayState::Buffering | PlayState::Seeking => {
                if matches!(
                    dev_st.health,
                    AudioDeviceHealth::NoOutputDevice | AudioDeviceHealth::StreamError(_)
                ) {
                    PlaybackStage::WaitingAudioDevice
                } else if has_buf && buf_frac > 0.005 {
                    PlaybackStage::DecodingAudio
                } else {
                    PlaybackStage::WaitingNetwork
                }
            }
            PlayState::Playing => {
                if matches!(
                    dev_st.health,
                    AudioDeviceHealth::NoOutputDevice | AudioDeviceHealth::StreamError(_)
                ) {
                    PlaybackStage::WaitingAudioDevice
                } else {
                    PlaybackStage::Playing
                }
            }
        };
        PlaybackSnapshot {
            state,
            current_track: m.queue_state.current_track().cloned(),
            position_secs: pos,
            duration_secs: dur,
            buffered_fraction: buf_frac,
            volume: self.atomics.volume(),
            muted: self.atomics.muted.load(Ordering::Relaxed),
            shuffle: m.queue_state.shuffle,
            repeat: m.repeat,
            queue: m.queue_state.tracks_arc(),
            queue_index: m.queue_state.current_index(),
            spectrum: self.atomics.read_spectrum(),
            dsp,
            auto_radio: m.auto_radio,
            personal_wave: m.personal_wave,
            wave_loading: m.radio_loading && m.personal_wave,
            sleep_mode: m.sleep_mode,
            sleep_remaining_secs: sleep_rem,
            output_device,
            actual_output_device: dev_st.actual_device,
            output_is_fallback: dev_st.is_fallback,
            device_health: dev_st.health,
            playback_stage,
            pcm_underruns,
            pcm_lock_misses,
            pcm_missing_pages,
            consecutive_errors: m.consecutive_failures,
            download_progress: self.download_prog.lock().clone(),
            error: m.error.clone(),
        }
    }
}

/// 4-point Catmull-Rom cubic interpolation for crisp resampling & Slowed/Nightcore playback.
#[inline(always)]
fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
}

fn pick_output_device(desired_name: Option<&str>) -> Option<(cpal::Device, bool)> {
    let host = cpal::default_host();
    if let Some(want) = desired_name
        && let Ok(devs) = host.output_devices()
    {
        for d in devs {
            if d.name().ok().as_deref() == Some(want) {
                return Some((d, false));
            }
        }
        return host.default_output_device().map(|d| (d, true));
    }
    host.default_output_device().map(|d| (d, false))
}

/// Audio queued ahead of the device, so short stalls such as page faults stay inaudible.
pub(crate) const OUTPUT_BUFFER_MS: u32 = 100;

/// Real-time CPAL output supervisor with automatic device hot-swap recovery (Bluetooth / USB DAC switch).
fn spawn_cpal_output_thread(
    atomics: Arc<AtomicAudioParams>,
    shared: Arc<Mutex<SharedBuffers>>,
    alive: Arc<AtomicBool>,
    device_watch_tx: tokio::sync::watch::Sender<AudioDeviceStatus>,
) {
    let _ = std::thread::Builder::new()
        .name("rc-audio-output".to_string())
        .spawn(move || {
            #[cfg(windows)]
            let _timer_guard = {
                #[link(name = "winmm")]
                unsafe extern "system" {
                    fn timeBeginPeriod(uperiod: u32) -> u32;
                    fn timeEndPeriod(uperiod: u32) -> u32;
                }
                struct TimerGuard;
                impl Drop for TimerGuard {
                    fn drop(&mut self) {
                        unsafe {
                            timeEndPeriod(1);
                        }
                    }
                }
                unsafe {
                    timeBeginPeriod(1);
                }
                TimerGuard
            };
            let mut default_buffer_device: Option<String> = None;
            let mut disconnect_seq: u64 = 0;
            let mut had_active_device = false;
            while alive.load(Ordering::Relaxed) {
                let desired = shared.lock().desired_device.clone();
                let Some((device, is_fallback)) = pick_output_device(desired.as_deref()) else {
                    if had_active_device {
                        disconnect_seq = disconnect_seq.saturating_add(1);
                        had_active_device = false;
                    }
                    let _ = device_watch_tx.send(AudioDeviceStatus {
                        actual_device: None,
                        desired_device: desired,
                        is_fallback: false,
                        health: AudioDeviceHealth::NoOutputDevice,
                        disconnected_event_seq: disconnect_seq,
                    });
                    std::thread::sleep(Duration::from_millis(800));
                    continue;
                };
                let active_dev_name = device.name().ok();
                let Ok(supported) = device.default_output_config() else {
                    let _ = device_watch_tx.send(AudioDeviceStatus {
                        actual_device: active_dev_name,
                        desired_device: desired,
                        is_fallback,
                        health: AudioDeviceHealth::StreamError(
                            "Не удалось получить конфигурацию аудиовыхода".into(),
                        ),
                        disconnected_event_seq: disconnect_seq,
                    });
                    std::thread::sleep(Duration::from_millis(800));
                    continue;
                };

                let out_channels = supported.channels() as usize;
                let out_sr = supported.sample_rate().0;
                let device_key = active_dev_name.clone().unwrap_or_default();
                let fixed_buffer = default_buffer_device.as_deref() != Some(device_key.as_str());
                let initial_cfg = shared.lock().dsp_cfg.clone();
                let mut dsp = DspProcessor::new(out_sr, initial_cfg);
                let mut cached_buf: Option<Arc<TrackAudioBuffer>> = shared.lock().buffer.clone();
                let mut mix_next: Option<(u64, Arc<TrackAudioBuffer>)> = None;
                let mut current_speed: f64 = dsp.config.speed.clamp(0.55, 1.55) as f64;

                let stream_broken = Arc::new(AtomicBool::new(false));
                let broken_cb = stream_broken.clone();
                let atomics_cb = atomics.clone();
                let shared_cb = shared.clone();

                atomics.device_dirty.store(false, Ordering::Release);

                // WASAPI may stop delivering callbacks without reporting a device error.
                let heartbeat = Arc::new(AtomicU64::new(0));
                let callback_heartbeat = heartbeat.clone();
                let mut silent_frames = 0usize;
                let mut playback_generation = u64::MAX;
                let mut output_gain = 0.0f32;
                let gain_step = 1.0 / (out_sr as f32 * 0.012).max(1.0);
                let mut mixed_micros = 0u64;
                let mut thread_boost = None;
                let render = move |data: &mut [f32]| {
                    thread_boost.get_or_insert_with(AudioThreadBoost::for_current_thread);
                    callback_heartbeat.fetch_add(1, Ordering::Relaxed);
                    // Lock-free hot path: try_lock only when updating buffer pointer or DSP config!
                    let stamped = atomics_cb.playhead_frames_bits.load(Ordering::Acquire);
                    let generation = stamped >> 44;
                    if playback_generation != generation {
                        playback_generation = generation;
                        output_gain = 0.0;
                        dsp.reset_state();
                        silent_frames = 0;
                        mixed_micros = 0;
                    }
                    if let Some(mut st) = shared_cb.try_lock() {
                        let need_swap = match (&cached_buf, &st.buffer) {
                            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                            (None, None) => false,
                            _ => true,
                        };
                        if need_swap && st.retired_buffer.is_none() {
                            let next = st.buffer.clone();
                            st.retired_buffer = std::mem::replace(&mut cached_buf, next);
                            dsp.reset_state();
                        }
                        let next_changed = match (&mix_next, &st.mix_next) {
                            (Some((_, a)), Some((_, b))) => !Arc::ptr_eq(a, b),
                            (None, None) => false,
                            _ => true,
                        };
                        if next_changed && st.retired_mix.is_none() {
                            let next = st.mix_next.clone();
                            st.retired_mix = std::mem::replace(&mut mix_next, next);
                            mixed_micros = 0;
                        }
                        if atomics_cb.dsp_dirty.swap(false, Ordering::AcqRel) {
                            let cfg = st.dsp_cfg.clone();
                            current_speed = cfg.speed.clamp(0.55, 1.55) as f64;
                            atomics_cb.crossfade_bits.store(
                                cfg.crossfade_secs.clamp(0.0, 12.0).to_bits(),
                                Ordering::Relaxed,
                            );
                            atomics_cb
                                .skip_silence
                                .store(cfg.skip_silence, Ordering::Relaxed);
                            dsp.apply_config(cfg);
                        }
                    }

                    let gm = atomics_cb.game_mode.load(Ordering::Relaxed);
                    let spec_on = !gm && atomics_cb.spectrum_active.load(Ordering::Relaxed);
                    dsp.fft_enabled = spec_on;
                    dsp.set_track_loudness(atomics_cb.track_lufs());

                    let vol = atomics_cb.volume();
                    let muted = atomics_cb.muted.load(Ordering::Relaxed);
                    let fade = atomics_cb.sleep_fade();
                    let gain = if muted { 0.0 } else { vol * vol * fade };

                    let is_playing = atomics_cb.is_playing.load(Ordering::Relaxed);
                    if !is_playing || cached_buf.is_none() {
                        data.fill(0.0);
                        if spec_on {
                            for v in &mut dsp.spectrum {
                                *v *= 0.86;
                            }
                            atomics_cb.write_spectrum(&dsp.spectrum);
                        }
                        return;
                    }

                    let Some(ref buf_arc) = cached_buf else {
                        data.fill(0.0);
                        return;
                    };
                    if buf_arc.cancelled.load(Ordering::Acquire) {
                        data.fill(0.0);
                        return;
                    }

                    // Snapshot resident PCM pages ONCE for the entire realtime block (zero per-frame locks!).
                    let page_snap = buf_arc.try_snapshot_pages();
                    let next_page_snap = mix_next
                        .as_ref()
                        .and_then(|(_, next)| next.try_snapshot_pages());

                    let in_sr = buf_arc.sample_rate as f64;
                    let step = (in_sr / out_sr as f64) * current_speed;
                    let fully_loaded = buf_arc.fully_loaded.load(Ordering::Acquire);
                    let known_total = buf_arc.total_frames();
                    let mut pos = AtomicAudioParams::position(stamped);
                    let mut finished_now = false;

                    let loop_a = f64::from_bits(atomics_cb.loop_a_bits.load(Ordering::Relaxed));
                    let loop_b = f64::from_bits(atomics_cb.loop_b_bits.load(Ordering::Relaxed));
                    let has_ab = loop_a.is_finite() && loop_b.is_finite() && loop_b > loop_a + 0.2;
                    let xfade = if atomics_cb.sleep_end_of_track.load(Ordering::Acquire) {
                        0.0
                    } else {
                        f32::from_bits(atomics_cb.crossfade_bits.load(Ordering::Relaxed)) as f64
                    };
                    let skip_sil = atomics_cb.skip_silence.load(Ordering::Relaxed);
                    let mut rendered_frames = 0u64;

                    for frame in data.chunks_mut(out_channels) {
                        if has_ab && (pos / in_sr) >= loop_b {
                            pos = loop_a * in_sr;
                        }
                        let idx = pos.floor() as usize;
                        let (mut raw_l, mut raw_r) = if let Some(ref snap) = page_snap
                            && let Some(win) = buf_arc.read_cubic_window_from(snap, idx)
                        {
                            rendered_frames += 1;
                            let frac = (pos - idx as f64) as f32;
                            let l = catmull_rom(win[0].0, win[1].0, win[2].0, win[3].0, frac);
                            let r = catmull_rom(win[0].1, win[1].1, win[2].1, win[3].1, frac);
                            if skip_sil && l.abs() < 0.004 && r.abs() < 0.004 {
                                silent_frames += 1;
                                let pos_s = pos / in_sr;
                                if pos_s < 12.0 {
                                    pos += step * 4.0;
                                } else {
                                    pos += step;
                                    if fully_loaded
                                        && known_total > 0
                                        && ((known_total as f64 - pos) / in_sr) < 10.0
                                        && silent_frames > (out_sr as usize / 2)
                                    {
                                        finished_now = true;
                                    }
                                }
                            } else {
                                silent_frames = 0;
                                pos += step;
                            }
                            (l, r)
                        } else if fully_loaded && known_total > 0 && idx + 1 >= known_total {
                            finished_now = true;
                            (0.0, 0.0)
                        } else {
                            // Still buffering target chunk (e.g. mid-seek on HLS) — output silence cleanly
                            (0.0, 0.0)
                        };

                        if fully_loaded
                            && xfade > 0.25
                            && !has_ab
                            && idx < known_total
                            && let Some((_, next)) = mix_next.as_ref()
                            && !next.cancelled.load(Ordering::Acquire)
                            && let Some(ref n_snap) = next_page_snap
                        {
                            let remaining = (known_total - idx) as f64 / in_sr;
                            let overlap = xfade
                                .min(known_total as f64 / in_sr / 2.0)
                                .min(next.duration_secs() / 2.0);
                            let begun = overlap - remaining;
                            if begun > 0.0 && (mixed_micros > 0 || begun < 0.1) {
                                let next_pos = begun * f64::from(next.sample_rate);
                                if let Some(window) =
                                    next.read_cubic_window_from(n_snap, next_pos as usize)
                                {
                                    let frac = next_pos.fract() as f32;
                                    let l = catmull_rom(
                                        window[0].0,
                                        window[1].0,
                                        window[2].0,
                                        window[3].0,
                                        frac,
                                    );
                                    let r = catmull_rom(
                                        window[0].1,
                                        window[1].1,
                                        window[2].1,
                                        window[3].1,
                                        frac,
                                    );
                                    let mix = crossfade_gains((begun / overlap) as f32);
                                    raw_l = raw_l * mix.0 + l * mix.1;
                                    raw_r = raw_r * mix.0 + r * mix.1;
                                    mixed_micros = ((begun + current_speed / f64::from(out_sr))
                                        * 1_000_000.0)
                                        as u64;
                                }
                            }
                        }

                        output_gain += (gain - output_gain).clamp(-gain_step, gain_step);
                        let (fl, fr) = dsp.process_with_gain(raw_l, raw_r, output_gain);

                        if out_channels == 1 {
                            frame[0] = 0.5 * (fl + fr);
                        } else {
                            frame[0] = fl;
                            frame[1] = fr;
                            for extra in &mut frame[2..] {
                                *extra = 0.0;
                            }
                        }
                    }

                    // Retire the Arc snapshot off the realtime thread if we happen to hold the last reference.
                    if let Some(snap) = page_snap
                        && Arc::strong_count(&snap) == 1
                        && let Some(mut st) = shared_cb.try_lock()
                        && st.retired_pages.is_none()
                    {
                        st.retired_pages = Some(snap);
                    }

                    if rendered_frames < (data.len() / out_channels) as u64 && !finished_now {
                        buf_arc.underruns.fetch_add(1, Ordering::Relaxed);
                    }

                    let updated = AtomicAudioParams::encode_position(stamped, pos);
                    let advanced = atomics_cb
                        .playhead_frames_bits
                        .compare_exchange(stamped, updated, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok();
                    if advanced {
                        atomics_cb
                            .buffering
                            .store(rendered_frames == 0 && !finished_now, Ordering::Release);
                        if rendered_frames > 0 {
                            atomics_cb.seeking.store(false, Ordering::Release);
                        }
                        atomics_cb.rendered_micros.fetch_add(
                            rendered_frames * 1_000_000 / u64::from(out_sr),
                            Ordering::Relaxed,
                        );
                    }
                    if finished_now && advanced {
                        atomics_cb.finished_mix_track.store(
                            mix_next.as_ref().map_or(0, |(id, _)| *id),
                            Ordering::Release,
                        );
                        atomics_cb
                            .finished_mix_micros
                            .store(mixed_micros, Ordering::Release);
                        atomics_cb
                            .finished_playhead
                            .store(updated, Ordering::Release);
                        atomics_cb.wake_event_loop();
                    }
                    if !spec_on {
                        atomics_cb.clear_spectrum();
                    } else {
                        atomics_cb.write_spectrum(&dsp.spectrum);
                    }
                };
                let on_error = move |err| {
                    tracing::warn!("CPAL audio stream error (will hot-swap): {err}");
                    broken_cb.store(true, Ordering::Release);
                };
                let format = supported.sample_format();
                let mut cfg: cpal::StreamConfig = supported.into();
                if fixed_buffer {
                    cfg.buffer_size = cpal::BufferSize::Fixed(out_sr * OUTPUT_BUFFER_MS / 1000);
                }
                let stream_res = match format {
                    cpal::SampleFormat::F32 => {
                        let mut render = render;
                        device.build_output_stream(
                            &cfg,
                            move |data, _| render(data),
                            on_error,
                            None,
                        )
                    }
                    cpal::SampleFormat::I16 => {
                        converted_output::<i16>(&device, &cfg, render, on_error)
                    }
                    cpal::SampleFormat::U16 => {
                        converted_output::<u16>(&device, &cfg, render, on_error)
                    }
                    cpal::SampleFormat::I32 => {
                        converted_output::<i32>(&device, &cfg, render, on_error)
                    }
                    cpal::SampleFormat::U32 => {
                        converted_output::<u32>(&device, &cfg, render, on_error)
                    }
                    cpal::SampleFormat::F64 => {
                        converted_output::<f64>(&device, &cfg, render, on_error)
                    }
                    _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
                };

                let Ok(stream) = stream_res else {
                    if fixed_buffer {
                        default_buffer_device = Some(device_key);
                        continue;
                    }
                    let _ = device_watch_tx.send(AudioDeviceStatus {
                        actual_device: active_dev_name,
                        desired_device: desired,
                        is_fallback,
                        health: AudioDeviceHealth::StreamError(
                            "Не удалось создать аудиопоток WASAPI".into(),
                        ),
                        disconnected_event_seq: disconnect_seq,
                    });
                    std::thread::sleep(Duration::from_millis(800));
                    continue;
                };
                if stream.play().is_err() {
                    if fixed_buffer {
                        default_buffer_device = Some(device_key);
                        continue;
                    }
                    let _ = device_watch_tx.send(AudioDeviceStatus {
                        actual_device: active_dev_name,
                        desired_device: desired,
                        is_fallback,
                        health: AudioDeviceHealth::StreamError(
                            "Не удалось запустить воспроизведение на устройстве".into(),
                        ),
                        disconnected_event_seq: disconnect_seq,
                    });
                    std::thread::sleep(Duration::from_millis(800));
                    continue;
                }

                had_active_device = true;
                let _ = device_watch_tx.send(AudioDeviceStatus {
                    actual_device: active_dev_name.clone(),
                    desired_device: desired.clone(),
                    is_fallback,
                    health: if is_fallback {
                        AudioDeviceHealth::FallbackToDefault
                    } else {
                        AudioDeviceHealth::Ready
                    },
                    disconnected_event_seq: disconnect_seq,
                });

                let mut last_default_check = Instant::now();
                let mut last_callback = Instant::now();
                let mut previous_heartbeat = 0;
                while alive.load(Ordering::Relaxed) {
                    let retired = {
                        let mut buffers = shared.lock();
                        (
                            buffers.retired_buffer.take(),
                            buffers.retired_mix.take(),
                            buffers.retired_pages.take(),
                        )
                    };
                    drop(retired);
                    let beat = heartbeat.load(Ordering::Relaxed);
                    if beat != previous_heartbeat || !atomics.is_playing.load(Ordering::Acquire) {
                        previous_heartbeat = beat;
                        last_callback = Instant::now();
                    } else if last_callback.elapsed() > Duration::from_secs(3) {
                        tracing::warn!("No output callbacks for three seconds, reopening the device");
                        if fixed_buffer { default_buffer_device = Some(device_key.clone()); }
                        break;
                    }
                    if stream_broken.load(Ordering::Acquire) {
                        disconnect_seq = disconnect_seq.saturating_add(1);
                        let _ = device_watch_tx.send(AudioDeviceStatus {
                            actual_device: active_dev_name.clone(),
                            desired_device: desired.clone(),
                            is_fallback,
                            health: AudioDeviceHealth::StreamError(
                                "Аудиоустройство отключилось".into(),
                            ),
                            disconnected_event_seq: disconnect_seq,
                        });
                        atomics.wake_event_loop();
                        break;
                    }
                    if atomics.device_dirty.load(Ordering::Acquire) {
                        break;
                    }
                    if last_default_check.elapsed() >= Duration::from_millis(1600) {
                        last_default_check = Instant::now();
                        if let Some(ref want) = desired {
                            // If running on fallback because preferred headphones were unplugged,
                            // check periodically if the preferred device has come back!
                            if is_fallback
                                && cpal::default_host()
                                    .output_devices()
                                    .ok()
                                    .is_some_and(|mut devs| {
                                        devs.any(|d| d.name().ok().as_deref() == Some(want.as_str()))
                                    })
                            {
                                tracing::info!(
                                    "Preferred audio device '{want}' returned -> rebuilding CPAL stream"
                                );
                                break;
                            }
                        } else {
                            // When using system default device, detect Windows default output hot-swap (e.g. Bluetooth)
                            let cur_default = cpal::default_host()
                                .default_output_device()
                                .and_then(|d| d.name().ok());
                            if cur_default != active_dev_name && cur_default.is_some() {
                                tracing::info!(
                                    "Detected Windows output device switch -> rebuilding CPAL stream"
                                );
                                break;
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                drop(stream);
            }
        });
}

fn crossfade_gains(progress: f32) -> (f32, f32) {
    let theta = progress.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    let (incoming, outgoing) = theta.sin_cos();
    (outgoing, incoming)
}

fn converted_output<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut render: impl FnMut(&mut [f32]) + Send + 'static,
    on_error: impl FnMut(cpal::StreamError) + Send + 'static,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let frames = match config.buffer_size {
        cpal::BufferSize::Fixed(frames) => frames.clamp(1024, 8192) as usize,
        cpal::BufferSize::Default => 2048,
    };
    let mut scratch = vec![0.0; usize::from(config.channels) * frames];
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            for chunk in data.chunks_mut(scratch.len()) {
                let rendered = &mut scratch[..chunk.len()];
                render(rendered);
                for (out, sample) in chunk.iter_mut().zip(rendered) {
                    *out = T::from_sample(*sample);
                }
            }
        },
        on_error,
        None,
    )
}

/// Optional ListenBrainz single-track scrobble (`POST https://api.listenbrainz.org/1/submit-listens`).
async fn submit_listenbrainz_scrobble(
    net: &Arc<rc_net::NetClient>,
    token: &str,
    track: &Track,
) -> anyhow::Result<()> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let payload = serde_json::json!({
        "listen_type": "single",
        "payload": [{
            "listened_at": ts,
            "track_metadata": {
                "artist_name": track.user.display_name(),
                "track_name": track.title,
                "additional_info": {
                    "media_player": "Rustsound",
                    "origin_url": track.permalink_url.as_deref().unwrap_or("https://soundcloud.com")
                }
            }
        }]
    });
    let body = bytes::Bytes::from(serde_json::to_vec(&payload)?);
    let auth_hdr = format!("Token {token}");
    let _ = net
        .request(
            http::Method::POST,
            "https://api.listenbrainz.org/1/submit-listens",
            &[
                ("Authorization", auth_hdr.as_str()),
                ("Content-Type", "application/json"),
            ],
            Some(body),
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod batch_download_tests {
    use super::BatchDownloadProgress;

    #[test]
    fn cancellation_finishes_current_track_and_skips_next() {
        let mut p = BatchDownloadProgress::start(3);
        assert!(p.begin_track("first".into()));
        assert!(p.started_at.is_some());
        p.request_cancel();
        p.record_result(true);
        assert!(!p.begin_track("second".into()));
        assert!(p.finish());
        assert!(!p.active);
        assert_eq!(p.completed, 1);
        assert!(!p.cancel_requested);
    }

    #[test]
    fn failed_track_is_counted_and_next_track_can_start() {
        let mut p = BatchDownloadProgress::start(2);
        assert!(p.begin_track("first".into()));
        p.record_result(false);
        assert_eq!(p.last_failed.as_deref(), Some("first"));
        assert_eq!(p.failed, 1);
        assert!(p.begin_track("second".into()));
        p.record_result(true);
        p.request_cancel();
        assert!(!p.finish());
        assert_eq!(p.completed, 2);
        assert!(p.started_at.is_none());
        let fresh = BatchDownloadProgress::start(1);
        assert_eq!(fresh.failed, 0);
        assert!(fresh.last_failed.is_none());
    }
}
#[test]
fn callback_cannot_overwrite_a_seek_to_the_same_position() {
    let audio = AtomicAudioParams::new(0.5, false);
    audio.set_playhead(100.0);
    let reading = audio.playhead_frames_bits.load(Ordering::Acquire);
    audio.set_playhead(100.0);
    let advanced = AtomicAudioParams::encode_position(reading, 105.0);
    assert!(
        audio
            .playhead_frames_bits
            .compare_exchange(reading, advanced, Ordering::AcqRel, Ordering::Acquire,)
            .is_err()
    );
    assert_eq!(audio.playhead(), 100.0);
}

#[test]
fn hidden_window_background_loop_advances_once_and_handles_repeat_and_sleep() {
    use std::sync::atomic::AtomicUsize;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustsound-hidden-bg-loop-{}-{tick}",
        std::process::id()
    ));
    std::fs::create_dir(&root).unwrap();
    let paths = rc_core::AppPaths {
        db_path: root.join("rustsound.db"),
        is_portable: true,
        artwork_cache: root.join("art"),
        waveform_cache: root.join("wave"),
        audio_cache: root.join("audio"),
        downloads_dir: root.join("downloads"),
        themes_dir: root.join("themes"),
        root: root.clone(),
    };
    let storage = rc_core::Storage::open_at(paths).unwrap();
    let net = rc_net::NetClient::new(rc_net::NetConfig {
        mode: rc_net::NetMode::Direct,
        use_doh: false,
        use_cf_edge_pool: false,
        ..Default::default()
    });
    let api = rc_core::SoundCloudApi::new(net, storage);
    let engine = AudioEngine::new(rt.handle().clone(), api, DspConfig::default(), false);
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_c = wakes.clone();
    engine.set_ui_waker(Arc::new(move || {
        wakes_c.fetch_add(1, Ordering::SeqCst);
    }));

    // Seed two local-like tracks so advance_next doesn't hit network
    let make_track = |id: u64, title: &str| Track {
        id,
        title: title.to_string(),
        duration: 60_000,
        local_path: Some(root.join(format!("missing_{id}.mp3")).to_string_lossy().into_owned()),
        ..Default::default()
    };
    {
        let mut m = engine.meta.write();
        m.queue_state = crate::queue::QueueState::new(
            vec![make_track(1, "Track 1"), make_track(2, "Track 2")],
            1,
            true,
        );
        m.repeat = RepeatMode::Off;
        m.auto_radio = false;
        m.auto_skip_errors = false;
        m.state = PlayState::Playing;
    }

    // Wait briefly for the background event thread to register itself
    std::thread::sleep(Duration::from_millis(60));

    // Simulate CPAL signaling track finish while NO UI frames are ever rendered!
    let cur_bits = engine.atomics.playhead_frames_bits.load(Ordering::Acquire);
    engine.atomics.finished_playhead.store(cur_bits, Ordering::Release);
    engine.atomics.wake_event_loop();

    let deadline = Instant::now() + Duration::from_secs(2);
    while (engine.meta.read().queue_state.current_index() == 1 || wakes.load(Ordering::SeqCst) == 0)
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Shuffle must advance from the last queue slot even with repeat disabled.
    assert_eq!(engine.meta.read().queue_state.current_index(), 0);
    assert!(wakes.load(Ordering::SeqCst) >= 1, "UI waker must be notified on background advance");
    std::thread::sleep(Duration::from_millis(160));
    assert_eq!(engine.meta.read().queue_state.current_index(), 0, "must advance exactly once");
    assert!(!engine.meta.read().queue_state.has_unplayed_shuffle_track());

    // Verify enqueue_radio_batch preserves exact API order [10, 11, 12] and rejects stale generation
    let gen_before = engine.radio_generation();
    assert!(engine.enqueue_radio_batch(
        gen_before,
        vec![make_track(10, "R1"), make_track(11, "R2"), make_track(12, "R3")]
    ));
    let ids: Vec<u64> = engine
        .meta
        .read()
        .queue_state
        .tracks_slice()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids, vec![1, 10, 11, 12, 2]);
    assert!(
        !engine.enqueue_radio_batch(gen_before + 99, vec![make_track(20, "Stale")]),
        "stale radio generation must be ignored"
    );

    // Verify SleepTimerMode::EndOfTrack pauses cleanly into PlayState::Finished without advancing
    {
        let mut m = engine.meta.write();
        let _ = m.queue_state.jump_to(0);
        m.sleep_mode = SleepTimerMode::EndOfTrack;
        m.state = PlayState::Playing;
    }
    let cur_bits2 = engine.atomics.playhead_frames_bits.load(Ordering::Acquire);
    engine.atomics.finished_playhead.store(cur_bits2, Ordering::Release);
    engine.atomics.wake_event_loop();
    let deadline2 = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline2 {
        let meta = engine.meta.read();
        if meta.sleep_mode == SleepTimerMode::Off && meta.state == PlayState::Finished {
            break;
        }
        drop(meta);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(engine.meta.read().sleep_mode, SleepTimerMode::Off);
    assert_eq!(engine.meta.read().queue_state.current_index(), 0, "EndOfTrack sleep must not advance to next track");
    assert_eq!(engine.meta.read().state, PlayState::Finished);

    // Stop background threads cleanly
    engine._audio_thread_alive.store(false, Ordering::Release);
    engine.atomics.wake_event_loop();
    drop(engine);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stress_100_rapid_track_switches_clear_ab_loop_and_preserve_session() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustsound-switch100-{}-{tick}",
        std::process::id()
    ));
    std::fs::create_dir(&root).unwrap();
    let paths = rc_core::AppPaths {
        db_path: root.join("rustsound.db"),
        is_portable: true,
        artwork_cache: root.join("art"),
        waveform_cache: root.join("wave"),
        audio_cache: root.join("audio"),
        downloads_dir: root.join("downloads"),
        themes_dir: root.join("themes"),
        root: root.clone(),
    };
    let storage = rc_core::Storage::open_at(paths).unwrap();
    let net = rc_net::NetClient::new(rc_net::NetConfig {
        mode: rc_net::NetMode::Direct,
        use_doh: false,
        use_cf_edge_pool: false,
        ..Default::default()
    });
    let api = SoundCloudApi::new(net, storage);
    let engine = AudioEngine::new(rt.handle().clone(), api, DspConfig::default(), false);

    let tracks: Vec<Track> = (1..=101u64)
        .map(|id| Track {
            id,
            title: format!("Switch Track {id}"),
            duration: 180_000,
            ..Default::default()
        })
        .collect();

    engine.play_queue(tracks, 0);
    // Activate A-B loop on track #1
    engine.set_loop_a(Some(10.0));
    engine.set_loop_b(Some(25.0));
    assert_eq!(engine.ab_loop(), (Some(10.0), Some(25.0)));

    let t0 = Instant::now();
    for idx in 1..=100usize {
        engine.jump_to_queue_index(idx);
    }
    let switch_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let snap = engine.snapshot();
    assert_eq!(snap.current_track.as_ref().map(|t| t.id), Some(101));
    assert_eq!(engine.meta.read().queue_state.current_index(), 100);
    assert_eq!(
        engine.ab_loop(),
        (None, None),
        "A-B loop must auto-clear on track switch"
    );
    assert!(
        snap.position_secs < 1.0,
        "new track must not inherit stale playhead position"
    );
    println!("[BENCH_SWITCH_100] elapsed_ms={switch_ms:.2}");

    engine._audio_thread_alive.store(false, Ordering::Release);
    engine.atomics.wake_event_loop();
    drop(engine);
    let _ = std::fs::remove_dir_all(&root);
}
