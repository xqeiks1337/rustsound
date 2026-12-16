use anyhow::{Context, Result, anyhow};
use rc_core::{LyricLine, LyricWord, TrackLyrics};
use rc_net::NetClient;
use serde::Deserialize;
use std::f32::consts::PI;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex as AsyncMutex;

const WHISPER_BIN_ZIP_URL: &str =
    "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip";
const WHISPER_BIN_SHA256: &str = "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b";
const WHISPER_BIN_DIR_NAME: &str = "bin-cpu-b5907";

const BASE_MODEL_FILENAME: &str = "ggml-base-q5_1.bin";
const BASE_MODEL_SHA256: &str =
    "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898";
const BASE_MODEL_URLS: &[&str] = &[
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/0b364b566045a405be7225ee1e415a073e04da77/ggml-base-q5_1.bin",
    "https://hf-mirror.com/ggerganov/whisper.cpp/resolve/0b364b566045a405be7225ee1e415a073e04da77/ggml-base-q5_1.bin",
];

const SMALL_MODEL_FILENAME: &str = "ggml-small-q5_1.bin";
const SMALL_MODEL_SHA256: &str =
    "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";
const SMALL_MODEL_URLS: &[&str] = &[
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/0b364b566045a405be7225ee1e415a073e04da77/ggml-small-q5_1.bin",
    "https://hf-mirror.com/ggerganov/whisper.cpp/resolve/0b364b566045a405be7225ee1e415a073e04da77/ggml-small-q5_1.bin",
];

/// Локальная модель Whisper для расстановки таймкодов.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum AsrModel {
    #[default]
    Base,
    Small,
}

impl AsrModel {
    pub fn filename(self) -> &'static str {
        match self {
            Self::Base => BASE_MODEL_FILENAME,
            Self::Small => SMALL_MODEL_FILENAME,
        }
    }

    pub fn sha256(self) -> &'static str {
        match self {
            Self::Base => BASE_MODEL_SHA256,
            Self::Small => SMALL_MODEL_SHA256,
        }
    }

    pub fn urls(self) -> &'static [&'static str] {
        match self {
            Self::Base => BASE_MODEL_URLS,
            Self::Small => SMALL_MODEL_URLS,
        }
    }

    pub fn dtw_preset(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Small => "small",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsrStage {
    DownloadingEngine { done: u64, total: u64 },
    DownloadingModel { done: u64, total: u64 },
    Extracting,
    Transcribing { percent: u8 },
    Aligning,
}

static DOWNLOAD_LOCK: std::sync::OnceLock<AsyncMutex<()>> = std::sync::OnceLock::new();
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn dl_lock() -> &'static AsyncMutex<()> {
    DOWNLOAD_LOCK.get_or_init(|| AsyncMutex::new(()))
}

#[derive(Debug, Clone)]
pub struct AsrEnginePaths {
    pub cli_exe: PathBuf,
    pub model_bin: PathBuf,
    pub model: AsrModel,
}

#[cfg(windows)]
struct SpeechJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl SpeechJob {
    fn new() -> Result<Self> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(std::io::Error::last_os_error())
                .context("Cannot create speech process job");
        }
        let guard = Self(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error())
                .context("Cannot configure speech process job");
        }
        Ok(guard)
    }

    fn assign(&self, child: &std::process::Child) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            return Err(std::io::Error::last_os_error())
                .context("Cannot isolate speech engine process");
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for SpeechJob {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[derive(Debug)]
struct AsrTempDir(PathBuf);

impl AsrTempDir {
    fn new(parent: &Path) -> Result<Self> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(
            ".rustsound-asr-{}-{stamp}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for AsrTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn asr_root_dir(storage_root: &Path) -> PathBuf {
    storage_root.join("models").join("asr")
}

fn find_cli_exe(asr_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        asr_dir.join("Release").join("whisper-cli.exe"),
        asr_dir.join("bin").join("Release").join("whisper-cli.exe"),
        asr_dir.join("bin").join("whisper-cli.exe"),
        asr_dir.join("whisper-cli.exe"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

async fn file_matches(path: &Path, expected: &'static str) -> Result<bool> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        Ok(file_digest(&mut file)? == expected)
    })
    .await?
}

fn file_digest(mut input: impl Read) -> Result<String> {
    let mut sha = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0; 64 * 1024];
    loop {
        let len = input.read(&mut buf)?;
        if len == 0 {
            break;
        }
        sha.update(&buf[..len]);
    }
    Ok(sha
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

async fn wait_cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

fn fast_marker_matches(path: &Path, expected_sha: &str) -> bool {
    let marker_path = path.with_extension("verified");
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(marker) = std::fs::read_to_string(&marker_path) else {
        return false;
    };
    let expected = format!("{expected_sha}:{}", meta.len());
    marker.trim() == expected
}

fn write_fast_marker(path: &Path, sha: &str) {
    if let Ok(meta) = std::fs::metadata(path) {
        let marker_path = path.with_extension("verified");
        let _ = std::fs::write(marker_path, format!("{sha}:{}", meta.len()));
    }
}

async fn ensure_verified_asset<F>(
    net: &NetClient,
    path: &Path,
    urls: &[&str],
    expected: &'static str,
    cancel: &AtomicBool,
    mut on_bytes: F,
) -> Result<()>
where
    F: FnMut(u64, u64) + Send,
{
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("Отменено");
    }
    if fast_marker_matches(path, expected) {
        return Ok(());
    }
    if file_matches(path, expected).await? {
        write_fast_marker(path, expected);
        return Ok(());
    }
    let stage = AsrTempDir::new(path.parent().context("ASR cache directory missing")?)?;
    let payload = stage.0.join("payload");
    let mut last_err: Option<String> = None;
    for url in urls {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("Отменено");
        }
        let _ = std::fs::remove_file(&payload);
        on_bytes(0, 0);
        let dl_res = tokio::select! {
            biased;
            _ = wait_cancelled(cancel) => {
                anyhow::bail!("Отменено");
            }
            res = tokio::time::timeout(
                Duration::from_secs(720),
                net.download_to_file(url, &payload, &mut on_bytes),
            ) => res,
        };
        match dl_res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                last_err = Some(format!("{e:#}"));
                continue;
            }
            Err(_) => {
                last_err = Some("Таймаут скачивания (12 мин)".to_string());
                continue;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("Отменено");
        }
        if !file_matches(&payload, expected).await? {
            last_err = Some("Контрольная сумма SHA-256 не совпала".to_string());
            continue;
        }
        let previous = stage.0.join("previous");
        let moved = match tokio::fs::rename(path, &previous).await {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = tokio::fs::rename(&payload, path).await {
            if moved && tokio::fs::rename(&previous, path).await.is_err() {
                let keep = stage.0.clone();
                std::mem::forget(stage);
                return Err(error)
                    .with_context(|| format!("Previous asset remains at {}", keep.display()));
            }
            return Err(error.into());
        }
        write_fast_marker(path, expected);
        return Ok(());
    }
    Err(anyhow!(
        "Не удалось скачать компонент Whisper ({})",
        last_err.unwrap_or_else(|| "проверь подключение".to_string())
    ))
}

/// Обратная совместимость: готовит движок с моделью по умолчанию без прогресса.
pub async fn ensure_engine_ready(
    net: &Arc<NetClient>,
    storage_root: &Path,
) -> Result<AsrEnginePaths> {
    let never_cancel = AtomicBool::new(false);
    ensure_engine_ready_with_progress(net, storage_root, AsrModel::default(), &never_cancel, |_| {})
        .await
}

/// Проверяет и кэширует бинарник `whisper-cli.exe` и выбранную модель с отменой и живым прогрессом.
pub async fn ensure_engine_ready_with_progress<F>(
    net: &Arc<NetClient>,
    storage_root: &Path,
    model: AsrModel,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<AsrEnginePaths>
where
    F: FnMut(AsrStage) + Send,
{
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("Отменено");
    }
    let _guard = tokio::select! {
        biased;
        _ = wait_cancelled(cancel) => anyhow::bail!("Отменено"),
        guard = dl_lock().lock() => guard,
    };
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("Отменено");
    }
    let dir = asr_root_dir(storage_root);
    tokio::fs::create_dir_all(&dir).await?;

    let progress = std::sync::Mutex::new(&mut on_progress);
    let model_bin = dir.join(model.filename());
    let (cli_exe, model_ready) = tokio::join!(
        ensure_cpu_engine(net, &dir, cancel, |stage| progress.lock().unwrap_or_else(|error| error.into_inner())(stage)),
        ensure_verified_asset(
            net, &model_bin, model.urls(), model.sha256(), cancel,
            |done, total| progress.lock().unwrap_or_else(|error| error.into_inner())(AsrStage::DownloadingModel { done, total }),
        ),
    );
    model_ready?;
    Ok(AsrEnginePaths { cli_exe: cli_exe?, model_bin, model })
}

async fn ensure_cpu_engine(
    net: &NetClient,
    dir: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(AsrStage) + Send,
) -> Result<PathBuf> {
    let persistent_bin_dir = dir.join(WHISPER_BIN_DIR_NAME);
    let bin_marker = persistent_bin_dir.join(".verified");
    let cached_cli = find_cli_exe(&persistent_bin_dir).filter(|_| {
        std::fs::read_to_string(&bin_marker)
            .ok()
            .is_some_and(|s| s.trim() == WHISPER_BIN_SHA256)
    });

    let cli_exe = if let Some(cli) = cached_cli {
        cli
    } else {
        let zip_path = dir.join("whisper-cpu-b5907.zip");
        ensure_verified_asset(
            net,
            &zip_path,
            &[WHISPER_BIN_ZIP_URL],
            WHISPER_BIN_SHA256,
            cancel,
            |done, total| on_progress(AsrStage::DownloadingEngine { done, total }),
        )
        .await?;
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("Отменено");
        }
        on_progress(AsrStage::Extracting);
        let dir_for_extract = dir.to_path_buf();
        let target_bin = persistent_bin_dir.to_path_buf();
        tokio::task::spawn_blocking(move || -> Result<PathBuf> {
            let stage = AsrTempDir::new(&dir_for_extract)?;
            let mut file = std::fs::File::open(&zip_path)?;
            anyhow::ensure!(
                file_digest(&mut file)? == WHISPER_BIN_SHA256,
                "Архив Whisper повреждён перед распаковкой"
            );
            drop(file);
            let unpacked = stage.0.join("bin");
            extract_zip_native(&zip_path, &unpacked)
                .context("Не удалось распаковать архив Whisper")?;
            let cli = find_cli_exe(&unpacked)
                .context("В архиве Whisper не найден whisper-cli.exe")?;
            let relative_cli = cli.strip_prefix(&unpacked)?;
            let _ = std::fs::remove_dir_all(&target_bin);
            if std::fs::rename(&unpacked, &target_bin).is_err() {
                copy_dir_recursive(&unpacked, &target_bin)?;
            }
            let _ = std::fs::write(target_bin.join(".verified"), WHISPER_BIN_SHA256);
            Ok(target_bin.join(relative_cli))
        })
        .await??
    };

    Ok(cli_exe)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Vocal-isolation pre-filter for music tracks:
/// 1) 145 Hz 2nd-order Butterworth high-pass removes booming Phonk/Trap sub-bass.
/// 2) 6800 Hz 2nd-order Butterworth low-pass reduces hi-hat / cymbal bleed.
/// 3) Soft RMS loudness normalization brings vocals into optimal dynamic range.
pub fn vocal_isolate_pcm_16k(pcm: &[f32]) -> Vec<f32> {
    if pcm.is_empty() {
        return Vec::new();
    }
    let mut buf = pcm.to_vec();
    apply_biquad_in_place(&mut buf, Biquad::high_pass(16_000.0, 145.0, 0.707));
    apply_biquad_in_place(&mut buf, Biquad::low_pass(16_000.0, 6_800.0, 0.707));

    let rms = (buf.iter().map(|&s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
    if rms > 1e-4 {
        let gain = (0.16 / rms).clamp(0.4, 4.0);
        for s in &mut buf {
            *s = (*s * gain).tanh();
        }
    }
    buf
}

struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Biquad {
    fn high_pass(sr: f32, freq: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * freq / sr;
        let cos_w = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + cos_w) * 0.5) / a0,
            b1: -(1.0 + cos_w) / a0,
            b2: ((1.0 + cos_w) * 0.5) / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn low_pass(sr: f32, freq: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * freq / sr;
        let cos_w = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w) * 0.5) / a0,
            b1: (1.0 - cos_w) / a0,
            b2: ((1.0 - cos_w) * 0.5) / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }
}

fn apply_biquad_in_place(buf: &mut [f32], f: Biquad) {
    let (mut x1, mut x2, mut y1, mut y2) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    for s in buf.iter_mut() {
        let x0 = *s;
        let y0 = f.b0 * x0 + f.b1 * x1 + f.b2 * x2 - f.a1 * y1 - f.a2 * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        *s = y0;
    }
}

/// Writes 16-bit mono 16 kHz RIFF WAVE to `path`.
fn write_wav_16k_mono(path: &Path, pcm: &[f32]) -> Result<()> {
    let data_bytes = (pcm.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&16_000u32.to_le_bytes()); // sample rate
    out.extend_from_slice(&32_000u32.to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in pcm {
        let clamped = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&clamped.to_le_bytes());
    }
    std::fs::write(path, out)?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct WhisperJsonRoot {
    #[serde(default)]
    transcription: Vec<WhisperJsonSegment>,
}

#[derive(Debug, Deserialize)]
struct WhisperJsonSegment {
    offsets: WhisperOffsets,
    text: String,
    #[serde(default)]
    tokens: Vec<WhisperJsonToken>,
}

#[derive(Debug, Deserialize)]
struct WhisperOffsets {
    from: i64,
    to: i64,
}

#[derive(Debug, Deserialize)]
struct WhisperJsonToken {
    text: String,
    #[serde(default)]
    offsets: Option<WhisperOffsets>,
    #[serde(default)]
    t_dtw: Option<i64>,
}

/// Runs the native CPU `whisper-cli.exe` on a full track or large window with real-time progress parsing!
pub fn transcribe_window_native(
    paths: &AsrEnginePaths,
    pcm_16k_slice: &[f32],
    time_offset_secs: f64,
    lang_hint: Option<&str>,
    cancel: &AtomicBool,
) -> Result<Vec<LyricLine>> {
    transcribe_window_with_progress(paths, pcm_16k_slice, time_offset_secs, lang_hint, cancel, |_| {})
}

pub fn transcribe_window_with_progress<F>(
    paths: &AsrEnginePaths,
    pcm_16k_slice: &[f32],
    time_offset_secs: f64,
    lang_hint: Option<&str>,
    cancel: &AtomicBool,
    mut on_percent: F,
) -> Result<Vec<LyricLine>>
where
    F: FnMut(u8) + Send,
{
    if pcm_16k_slice.len() < 8_000 || cancel.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let rms =
        (pcm_16k_slice.iter().map(|s| s * s).sum::<f32>() / pcm_16k_slice.len() as f32).sqrt();
    if rms < 0.008 {
        return Ok(Vec::new());
    }

    let isolated = vocal_isolate_pcm_16k(pcm_16k_slice);
    let temp = AsrTempDir::new(&std::env::temp_dir())?;
    let wav_path = temp.0.join("input.wav");
    let out_prefix = temp.0.join("result");
    let json_path = out_prefix.with_extension("json");

    write_wav_16k_mono(&wav_path, &isolated)?;

    let audio_secs = (pcm_16k_slice.len() as f64 / 16_000.0).max(10.0);
    // Try with `-dtw` first for word-level centisecond alignment; fallback without `-dtw` if CLI rejects it.
    match run_whisper_cli_once(
        paths,
        &wav_path,
        &out_prefix,
        lang_hint,
        true,
        audio_secs,
        cancel,
        &mut on_percent,
    ) {
        Ok(()) => {}
        Err(first_err) => {
            if cancel.load(Ordering::Relaxed) {
                return Err(first_err);
            }
            let _ = std::fs::remove_file(&json_path);
            run_whisper_cli_once(
                paths,
                &wav_path,
                &out_prefix,
                lang_hint,
                false,
                audio_secs,
                cancel,
                &mut on_percent,
            )
            .with_context(|| format!("Первая попытка с DTW: {first_err:#}"))?;
        }
    }

    let raw_json = std::fs::read_to_string(&json_path)
        .context("Whisper завершился без JSON-файла результата")?;
    let parsed: WhisperJsonRoot =
        serde_json::from_str(&raw_json).context("Некорректный JSON-ответ Whisper")?;

    Ok(convert_json_segments(
        parsed.transcription,
        time_offset_secs,
    ))
}

static WHISPER_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn running_whisper_pid() -> Option<u32> {
    let pid = WHISPER_PID.load(Ordering::Acquire);
    (pid != 0).then_some(pid)
}

struct WhisperProcess(u32);

impl Drop for WhisperProcess {
    fn drop(&mut self) {
        let _ = WHISPER_PID.compare_exchange(self.0, 0, Ordering::AcqRel, Ordering::Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_whisper_cli_once<F>(
    paths: &AsrEnginePaths,
    wav_path: &Path,
    out_prefix: &Path,
    lang_hint: Option<&str>,
    use_dtw: bool,
    audio_secs: f64,
    cancel: &AtomicBool,
    on_percent: &mut F,
) -> Result<()>
where
    F: FnMut(u8),
{
    use std::io::{BufRead, BufReader};
    use std::sync::atomic::AtomicU8;

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().saturating_sub(1).clamp(1, 8))
        .unwrap_or(4);
    let lang = lang_hint.unwrap_or("auto");

    let mut cmd = Command::new(&paths.cli_exe);
    if let Some(parent) = paths.cli_exe.parent() {
        cmd.current_dir(parent);
    }
    let mut args = vec![
        "-m".to_string(),
        paths.model_bin.to_string_lossy().into_owned(),
        "-f".to_string(),
        wav_path.to_string_lossy().into_owned(),
        "-of".to_string(),
        out_prefix.to_string_lossy().into_owned(),
        "-ojf".to_string(),
        "-l".to_string(),
        lang.to_string(),
        "-t".to_string(),
        threads.to_string(),
        "-bs".to_string(),
        "1".to_string(),
        "-bo".to_string(),
        "1".to_string(),
        "-ml".to_string(),
        "46".to_string(),
        "-sow".to_string(),
        "-sns".to_string(),
        "-et".to_string(),
        "2.2".to_string(),
        "-nth".to_string(),
        "0.58".to_string(),
        "-pp".to_string(),
    ];
    if use_dtw {
        args.push("-dtw".to_string());
        args.push(paths.model.dtw_preset().to_string());
    }
    cmd.args(&args);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    #[cfg(windows)]
    let job = SpeechJob::new()?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Не удалось запустить whisper-cli.exe")?;
    #[cfg(windows)]
    if let Err(error) = job.assign(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }

    let _active_process = WhisperProcess(child.id());
    WHISPER_PID.store(child.id(), Ordering::Release);
    let progress_pct = Arc::new(AtomicU8::new(0));
    let stderr_tail = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
    let stderr_thread = child.stderr.take().map(|err_pipe| {
        let pct_clone = progress_pct.clone();
        let tail_clone = stderr_tail.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(err_pipe);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(p) = parse_whisper_progress_percent(&line) {
                    pct_clone.store(p, Ordering::Relaxed);
                }
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    let mut guard = tail_clone.lock();
                    if guard.len() >= 8 {
                        guard.remove(0);
                    }
                    guard.push(trimmed.to_string());
                }
            }
        })
    });

    // Dynamic timeout scaled to track length (min 120s, max 360s)
    let timeout_secs = (audio_secs * 2.5).clamp(120.0, 360.0) as u64;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut last_reported = 255u8;
    loop {
        let cur_pct = progress_pct.load(Ordering::Relaxed);
        if cur_pct != last_reported {
            last_reported = cur_pct;
            on_percent(cur_pct);
        }
        let cancelled = cancel.load(Ordering::Relaxed);
        if cancelled || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(t) = stderr_thread {
                let _ = t.join();
            }
            anyhow::bail!(if cancelled {
                "Отменено"
            } else {
                "Превышено время работы локального Whisper"
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if let Some(t) = stderr_thread {
                    let _ = t.join();
                }
                if !status.success() {
                    let tail = stderr_tail.lock().join(" | ");
                    if tail.is_empty() {
                        anyhow::bail!("whisper-cli завершился с кодом {status}");
                    } else {
                        anyhow::bail!("whisper-cli ({status}): {tail}");
                    }
                }
                on_percent(100);
                break;
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(t) = stderr_thread {
                    let _ = t.join();
                }
                return Err(error).context("Не удалось проверить статус процесса Whisper");
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    Ok(())
}

fn parse_whisper_progress_percent(line: &str) -> Option<u8> {
    let idx = line.find("progress")?;
    let after = &line[idx..];
    let eq = after.find('=')?;
    let num_str: String = after[eq + 1..]
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    num_str.parse::<u8>().ok().map(|v| v.min(100))
}

/// Транскрибирует весь трек одним проходом (до 8 минут) или крупными 4-минутными окнами с перекрытием 4с.
pub fn transcribe_full_track_native<F>(
    paths: &AsrEnginePaths,
    pcm_16k: &[f32],
    lang_hint: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<Vec<LyricLine>>
where
    F: FnMut(AsrStage) + Send,
{
    static TRANSCRIPTION: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _job = TRANSCRIPTION.lock().unwrap_or_else(|error| error.into_inner());
    anyhow::ensure!(!cancel.load(Ordering::Relaxed), "Отменено");
    const SINGLE_PASS_LIMIT: usize = 8 * 60 * 16_000;
    const LARGE_WINDOW: usize = 4 * 60 * 16_000;
    const OVERLAP_SAMPLES: usize = 4 * 16_000;

    if pcm_16k.len() <= SINGLE_PASS_LIMIT {
        on_progress(AsrStage::Transcribing { percent: 0 });
        return transcribe_window_with_progress(paths, pcm_16k, 0.0, lang_hint, cancel, |pct| {
            on_progress(AsrStage::Transcribing { percent: pct });
        });
    }

    let step = LARGE_WINDOW - OVERLAP_SAMPLES;
    let total_chunks = pcm_16k.len().div_ceil(step).max(1);
    let mut all_lines: Vec<LyricLine> = Vec::new();
    let mut start = 0usize;
    let mut chunk_idx = 0usize;
    while start < pcm_16k.len() {
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("Отменено");
        }
        let end = (start + LARGE_WINDOW).min(pcm_16k.len());
        let offset_secs = start as f64 / 16_000.0;
        let base_pct = (chunk_idx * 100 / total_chunks) as u8;
        let span_pct = (100 / total_chunks).max(1) as u8;
        let chunk_lines = transcribe_window_with_progress(
            paths,
            &pcm_16k[start..end],
            offset_secs,
            lang_hint,
            cancel,
            |pct| {
                let global = base_pct.saturating_add(((pct as u16 * span_pct as u16) / 100) as u8);
                on_progress(AsrStage::Transcribing {
                    percent: global.min(99),
                });
            },
        )?;
        for line in chunk_lines {
            let duplicate = all_lines.last().is_some_and(|prev| {
                (line.time_secs - prev.time_secs).abs() < 2.2
                    && prev.text.eq_ignore_ascii_case(&line.text)
            });
            if !duplicate {
                all_lines.push(line);
            }
        }
        if end >= pcm_16k.len() {
            break;
        }
        start = start.saturating_add(step);
        chunk_idx += 1;
    }
    on_progress(AsrStage::Transcribing { percent: 100 });
    Ok(all_lines)
}

fn convert_json_segments(segs: Vec<WhisperJsonSegment>, time_offset_secs: f64) -> Vec<LyricLine> {
    let mut out: Vec<LyricLine> = Vec::new();
    for seg in segs {
        let clean_text = seg
            .text
            .replace("[BLANK_AUDIO]", "")
            .replace("(музыка)", "")
            .replace("(Музыка)", "")
            .replace("[музыка]", "")
            .replace("[Музыка]", "")
            .replace("[Music]", "")
            .replace("(Music)", "")
            .replace('♪', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        if clean_text.chars().count() < 2 || is_hallucination(&clean_text) {
            continue;
        }
        let line_start = time_offset_secs + (seg.offsets.from.max(0) as f64 / 1000.0);
        let line_end =
            time_offset_secs + (seg.offsets.to.max(seg.offsets.from + 200) as f64 / 1000.0);

        if let Some(prev) = out.last()
            && prev.text.eq_ignore_ascii_case(&clean_text)
            && (line_start - prev.time_secs).abs() < 1.2
        {
            continue;
        }

        // Reconstruct exact word-level karaoke timings from subword tokens + DTW timestamps
        let words = build_word_timings(
            &seg.tokens,
            &clean_text,
            time_offset_secs,
            line_start,
            line_end,
        );

        out.push(LyricLine {
            time_secs: line_start,
            end_secs: Some(line_end),
            text: clean_text,
            words,
            section: None,
        });
    }
    out
}

fn build_word_timings(
    tokens: &[WhisperJsonToken],
    clean_text: &str,
    offset_secs: f64,
    line_start: f64,
    line_end: f64,
) -> Vec<LyricWord> {
    let mut raw_words: Vec<(String, f64, f64)> = Vec::new();
    for tok in tokens {
        let t = tok.text.as_str();
        if t.starts_with("[_") && t.ends_with(']') {
            continue;
        }
        let starts_new = t.starts_with(' ') || raw_words.is_empty();
        let trimmed = t.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Prefer DTW timestamp (`t_dtw` is in centiseconds = 10ms) when valid, else token offsets (ms)
        let (st, en) = if let Some(dtw) = tok.t_dtw.filter(|&v| v > 0) {
            let t_s = offset_secs + dtw as f64 * 0.01;
            (t_s, (t_s + 0.24).min(line_end))
        } else if let Some(ref off) = tok.offsets {
            (
                offset_secs + off.from.max(0) as f64 / 1000.0,
                offset_secs + off.to.max(off.from + 60) as f64 / 1000.0,
            )
        } else {
            (line_start, line_end)
        };

        if starts_new {
            raw_words.push((trimmed.to_string(), st, en));
        } else if let Some(last) = raw_words.last_mut() {
            last.0.push_str(trimmed);
            last.2 = last.2.max(en);
        }
    }

    // Ensure token count matches whitespace split of `clean_text` for exact UI alignment
    let expected_tokens: Vec<&str> = clean_text.split_whitespace().collect();
    if raw_words.len() != expected_tokens.len() || raw_words.is_empty() {
        return Vec::new();
    }

    // Enforce smooth monotonic non-overlapping word intervals
    let mut out = Vec::with_capacity(raw_words.len());
    for i in 0..raw_words.len() {
        let mut st = raw_words[i].1.clamp(line_start, line_end);
        if let Some(prev) = out.last() {
            let prev_w: &LyricWord = prev;
            if st < prev_w.start_secs {
                st = prev_w.end_secs;
            }
        }
        let next_st = raw_words
            .get(i + 1)
            .map(|r| r.1.clamp(st + 0.08, line_end))
            .unwrap_or(line_end);
        let en = raw_words[i].2.max(st + 0.10).min(next_st.max(st + 0.10));
        out.push(LyricWord {
            start_secs: st,
            end_secs: en,
            text: expected_tokens[i].to_string(),
        });
    }
    out
}

/// Detects probable spoken language hint (`Some("ru")` if title/artist contains Cyrillic, else `None` = auto).
pub fn guess_lang_hint(title: &str, artist: &str) -> Option<&'static str> {
    let has_cyrillic = title
        .chars()
        .chain(artist.chars())
        .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    if has_cyrillic { Some("ru") } else { None }
}

fn is_hallucination(text: &str) -> bool {
    let low = text.to_lowercase();
    const JUNK: &[&str] = &[
        "субтитры",
        "редактор субтитров",
        "н.новикова",
        "новикова",
        "торзок",
        "torzok",
        "корректор",
        "продолжение следует",
        "подписывайтесь на канал",
        "подпишись",
        "поставьте лайк",
        "музыкальная заставка",
        "спасибо за просмотр",
        "subtitles by",
        "thank you for watching",
        "thanks for watching",
        "subscribe to my channel",
        "amara.org",
        "www.",
        "http",
    ];
    JUNK.iter().any(|j| low.contains(j))
}

fn candidate_overlap(
    synced: &[LyricLine],
    plain: Option<&str>,
    voice: &std::collections::HashSet<String>,
) -> f64 {
    let candidate: std::collections::HashSet<_> = if synced.is_empty() {
        tokenize_for_align(plain.unwrap_or_default()).into_iter().collect()
    } else {
        synced.iter().flat_map(|line| tokenize_for_align(&line.text)).collect()
    };
    let total = candidate.len() + voice.len();
    if total == 0 {
        return 0.0;
    }
    2.0 * candidate.intersection(voice).count() as f64 / total as f64
}

/// Fuses voice-recognized lines with online lyrics:
/// - Matching vocals (`recall >= 0.22`): snaps clean online lines to exact voice timestamps!
/// - Mismatched vocals (wrong version / Speed Up remix / censorship) OR no online lyrics:
///   uses exact voice-transcribed lines with real word timings, preserving old candidate in `alternatives`!
pub fn fuse_voice_with_lyrics(
    existing: Option<TrackLyrics>,
    track_id: u64,
    voice_lines: Vec<LyricLine>,
    track_dur_secs: f64,
    is_final_pass: bool,
) -> Option<TrackLyrics> {
    if voice_lines.is_empty() {
        return existing;
    }

    let mut base = existing.unwrap_or_else(|| TrackLyrics::not_found(track_id, None));
    if is_final_pass && !base.alternatives.is_empty() {
        let voice = voice_lines.iter().flat_map(|line| tokenize_for_align(&line.text)).collect();
        let current = candidate_overlap(&base.synced, base.plain.as_deref(), &voice);
        if let Some((index, overlap)) = base.alternatives.iter().enumerate()
            .map(|(index, candidate)| {
                (index, candidate_overlap(&candidate.synced, candidate.plain.as_deref(), &voice))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            && overlap >= 0.38 && overlap >= current + 0.15
        {
            base.apply_alternative(index);
        }
    }

    let known_entries: Vec<(String, Option<String>)> = if !base.synced.is_empty() && !base.whisper_aligned {
        base.synced
            .iter()
            .map(|l| (l.text.clone(), l.section.clone()))
            .collect()
    } else if let Some(ref p) = base.plain {
        let mut entries = Vec::new();
        let mut pending_section: Option<String> = None;
        for line in rc_core::normalize_plain_lyrics_lines(p) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(sec) = rc_core::parse_section_header(trimmed) {
                pending_section = Some(sec.label);
                continue;
            }
            entries.push((trimmed.to_string(), pending_section.take()));
        }
        entries
    } else {
        Vec::new()
    };

    if known_entries.is_empty() {
        base.synced = voice_lines;
        base.source = "Синхронный текст".to_string();
        base.found = true;
        base.offset_secs = 0.0;
        base.whisper_aligned = is_final_pass;
        return Some(base);
    }

    // Compare voice transcription with online text
    let v_tokens = tokenize_for_align(
        &voice_lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    );
    let known_joined = known_entries
        .iter()
        .map(|(t, _)| t.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let k_tokens = tokenize_for_align(&known_joined);
    let overlap = token_recall(&v_tokens, &k_tokens);

    let aligned = (is_final_pass && overlap >= 0.24)
        .then(|| align_known_lines_to_voice(&known_entries, &voice_lines, track_dur_secs))
        .flatten();
    if overlap < 0.24 || (is_final_pass && aligned.is_none()) {
        // Real audio differs from online lyrics (e.g. different edit / uncensored / remix)!
        // Keep online version in `alternatives` so user can still switch if desired.
        if base.found && (!base.synced.is_empty() || base.plain.is_some()) && !base.whisper_aligned {
            let prev = rc_core::LyricCandidate {
                title: base.matched_title.clone().unwrap_or_default(),
                artist: base.matched_artist.clone().unwrap_or_default(),
                source: base.source.clone(),
                duration_secs: None,
                match_badge: "версия из базы".to_string(),
                synced: base.synced.clone(),
                plain: base.plain.clone(),
                time_scale: base.time_scale,
            };
            if !base
                .alternatives
                .iter()
                .any(|a| a.title == prev.title && a.source == prev.source)
            {
                base.alternatives.insert(0, prev);
            }
        }
        base.synced = voice_lines;
        base.source = "Синхронный текст".to_string();
        base.found = true;
        base.offset_secs = 0.0;
        base.whisper_aligned = is_final_pass;
        return Some(base);
    }

    // Same song! Snap known clean lyrics to exact voice timestamps (preserving section headers & word timings)!
    if let Some(aligned) = aligned {
        base.synced = aligned;
        base.source = "Синхронный текст".to_string();
        base.found = true;
        base.offset_secs = 0.0;
        base.whisper_aligned = true;
    } else {
        // Early partial pass: compute median time delta between first few matched lines and shift existing LRC immediately!
        if !base.synced.is_empty() {
            if let Some(delta) = estimate_initial_shift(&base.synced, &voice_lines) {
                for l in &mut base.synced {
                    l.time_secs = (l.time_secs + delta).max(0.0);
                    if let Some(ref mut e) = l.end_secs {
                        *e = (*e + delta).max(0.0);
                    }
                }
            }
        } else {
            base.synced = voice_lines;
            base.found = true;
        }
    }
    Some(base)
}

fn estimate_initial_shift(existing: &[LyricLine], voice: &[LyricLine]) -> Option<f64> {
    let mut deltas = Vec::new();
    for v in voice {
        let vt = tokenize_for_align(&v.text);
        if vt.len() < 2 {
            continue;
        }
        let best = existing
            .iter()
            .filter_map(|e| {
                let et = tokenize_for_align(&e.text);
                let sim = token_recall(&vt, &et).max(token_recall(&et, &vt));
                if sim >= 0.45 {
                    Some((v.time_secs - e.time_secs, (sim * 100.0) as i32))
                } else {
                    None
                }
            })
            .max_by_key(|(_, sc)| *sc);
        if let Some((d, _)) = best
            && d.abs() <= 25.0
        {
            deltas.push(d);
        }
    }
    if deltas.is_empty() {
        return None;
    }
    deltas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(deltas[deltas.len() / 2])
}

fn align_known_lines_to_voice(
    known: &[(String, Option<String>)],
    voice: &[LyricLine],
    track_dur_secs: f64,
) -> Option<Vec<LyricLine>> {
    let n = known.len();
    let m = voice.len();
    let known_toks: Vec<Vec<String>> = known.iter().map(|(s, _)| tokenize_for_align(s)).collect();
    let voice_toks: Vec<Vec<String>> = voice.iter().map(|l| tokenize_for_align(&l.text)).collect();

    let mut anchors: Vec<Option<usize>> = vec![None; n];
    let mut v_cursor = 0usize;

    for i in 0..n {
        let mut best_j = None;
        let mut best_sim = 0.34_f64;
        let search_end = (v_cursor + 7).min(m);
        for (j, token) in voice_toks
            .iter()
            .enumerate()
            .take(search_end)
            .skip(v_cursor)
        {
            let sim = token_recall(&known_toks[i], token).max(token_recall(token, &known_toks[i]));
            if sim > best_sim {
                best_sim = sim;
                best_j = Some(j);
            }
        }
        if let Some(j) = best_j {
            anchors[i] = Some(j);
            v_cursor = j + 1;
        }
    }

    if anchors.iter().filter(|anchor| anchor.is_some()).count() * 3 < n {
        return None;
    }
    let first_t = voice.first().map(|l| l.time_secs).unwrap_or(0.0);
    let last_t = voice
        .last()
        .and_then(|l| l.end_secs)
        .unwrap_or(track_dur_secs.max(first_t + 10.0));

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (st, end_opt, words) = if let Some(vj) = anchors[i] {
            let vline = &voice[vj];
            let mapped = project_voice_words_onto_line(
                &known[i].0,
                &vline.words,
                vline.time_secs,
                vline.end_secs.unwrap_or(vline.time_secs + 2.5),
            );
            (vline.time_secs, vline.end_secs, mapped)
        } else {
            let prev = (0..i).rev().find_map(|p| anchors[p].map(|vj| (p, voice[vj].time_secs)));
            let next = ((i + 1)..n).find_map(|q| anchors[q].map(|vj| (q, voice[vj].time_secs)));
            let est = match (prev, next) {
                (Some((pi, pt)), Some((ni, nt))) => {
                    let frac = (i - pi) as f64 / (ni - pi) as f64;
                    pt + (nt - pt) * frac
                }
                (Some((pi, pt)), None) => {
                    let rem = (n - pi) as f64;
                    pt + ((last_t - pt).max(2.0) * ((i - pi) as f64 / rem))
                }
                (None, Some((ni, nt))) => {
                    let frac = i as f64 / ni.max(1) as f64;
                    first_t + (nt - first_t).max(0.5) * frac
                }
                (None, None) => first_t + (last_t - first_t) * (i as f64 / n.max(1) as f64),
            };
            (est.max(0.0), None, Vec::new())
        };
        out.push(LyricLine {
            time_secs: st,
            end_secs: end_opt,
            text: known[i].0.clone(),
            words,
            section: known[i].1.clone(),
        });
    }
    Some(out)
}

/// Переносит реальные пословные таймкоды Whisper на чистую строку текста (с интерполяцией пропусков).
fn project_voice_words_onto_line(
    clean_text: &str,
    voice_words: &[LyricWord],
    line_start: f64,
    line_end: f64,
) -> Vec<LyricWord> {
    let tokens: Vec<&str> = clean_text.split_whitespace().collect();
    if tokens.is_empty() || voice_words.is_empty() {
        return Vec::new();
    }
    if tokens.len() == voice_words.len() {
        return tokens
            .into_iter()
            .zip(voice_words.iter())
            .map(|(tok, vw)| LyricWord {
                start_secs: vw.start_secs,
                end_secs: vw.end_secs,
                text: tok.to_string(),
            })
            .collect();
    }
    let clean_norm: Vec<String> = tokens
        .iter()
        .map(|t| {
            t.to_lowercase()
                .replace('ё', "е")
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect()
        })
        .collect();
    let voice_norm: Vec<String> = voice_words
        .iter()
        .map(|w| {
            w.text
                .to_lowercase()
                .replace('ё', "е")
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect()
        })
        .collect();

    let mut matched: Vec<Option<(f64, f64)>> = vec![None; tokens.len()];
    let mut vc = 0usize;
    for (i, cn) in clean_norm.iter().enumerate() {
        if cn.is_empty() {
            continue;
        }
        let search_end = (vc + 4).min(voice_norm.len());
        for (j, vn) in voice_norm.iter().enumerate().take(search_end).skip(vc) {
            if !vn.is_empty()
                && (vn == cn
                    || (cn.chars().count() >= 3
                        && vn.chars().count() >= 3
                        && (vn.starts_with(cn.as_str()) || cn.starts_with(vn.as_str()))))
            {
                matched[i] = Some((voice_words[j].start_secs, voice_words[j].end_secs));
                vc = j + 1;
                break;
            }
        }
    }

    let safe_end = line_end.max(line_start + 0.35);
    let mut out = Vec::with_capacity(tokens.len());
    for i in 0..tokens.len() {
        let (mut st, mut en) = if let Some(m) = matched[i] {
            m
        } else {
            let prev = (0..i)
                .rev()
                .find_map(|p| matched[p].map(|(_, pe)| (p, pe)));
            let next = ((i + 1)..tokens.len()).find_map(|q| matched[q].map(|(qs, _)| (q, qs)));
            let (seg_start, seg_end, rel, span) = match (prev, next) {
                (Some((pi, pe)), Some((ni, ns))) => (pe, ns.max(pe + 0.08), i - pi - 1, ni - pi - 1),
                (Some((pi, pe)), None) => (pe, safe_end.max(pe + 0.08), i - pi - 1, tokens.len() - pi - 1),
                (None, Some((ni, ns))) => (line_start, ns.max(line_start + 0.08), i, ni),
                (None, None) => (line_start, safe_end, i, tokens.len()),
            };
            let span_f = span.max(1) as f64;
            let step = (seg_end - seg_start).max(0.08) / span_f;
            let s = seg_start + step * rel as f64;
            (s, s + step)
        };
        if let Some(prev_w) = out.last() {
            let pw: &LyricWord = prev_w;
            if st < pw.start_secs {
                st = pw.end_secs;
            }
        }
        st = st.clamp(line_start, safe_end);
        en = en.max(st + 0.06).min(safe_end.max(st + 0.06));
        out.push(LyricWord {
            start_secs: st,
            end_secs: en,
            text: tokens[i].to_string(),
        });
    }
    out
}

fn tokenize_for_align(s: &str) -> Vec<String> {
    s.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| w.to_string())
        .collect()
}

fn token_recall(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let hits = a
        .iter()
        .filter(|w| {
            b.iter().any(|bw| {
                bw == *w
                    || (w.chars().count() >= 4
                        && bw.chars().count() >= 4
                        && (bw.starts_with(w.as_str()) || w.starts_with(bw.as_str())))
            })
        })
        .count();
    hits as f64 / a.len() as f64
}

/// Pure-Rust, zero-PowerShell PKZIP extractor (supports Stored & Deflate, rejects Zip-Slip & oversized archives).
fn extract_zip_native(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    use flate2::read::DeflateDecoder;
    use std::io::{Read, Write};

    const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
    const MAX_UNPACKED_TOTAL: u64 = 512 * 1024 * 1024;
    const MAX_ENTRIES: usize = 512;

    let data = std::fs::read(archive_path)
        .with_context(|| format!("Не удалось прочитать ZIP {}", archive_path.display()))?;
    anyhow::ensure!(
        data.len() >= 22 && data.len() <= MAX_ARCHIVE_BYTES,
        "Некорректный размер ZIP-архива"
    );

    let search_start = data.len().saturating_sub(22 + 65_535);
    let eocd_pos = (search_start..=data.len() - 22)
        .rev()
        .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
        .ok_or_else(|| anyhow!("ZIP EOCD signature not found"))?;

    let read_u16 = |off: usize| -> Result<u16> {
        let s = data
            .get(off..off + 2)
            .ok_or_else(|| anyhow!("Truncated ZIP header"))?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    };
    let read_u32 = |off: usize| -> Result<u32> {
        let s = data
            .get(off..off + 4)
            .ok_or_else(|| anyhow!("Truncated ZIP header"))?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };

    let entry_count = read_u16(eocd_pos + 10)? as usize;
    anyhow::ensure!(entry_count <= MAX_ENTRIES, "Too many entries in ZIP archive");
    let cd_size = read_u32(eocd_pos + 12)? as usize;
    let cd_offset = read_u32(eocd_pos + 16)? as usize;
    anyhow::ensure!(
        cd_offset.saturating_add(cd_size) <= eocd_pos,
        "Invalid ZIP central directory bounds"
    );

    std::fs::create_dir_all(dest_dir)?;
    let mut cursor = cd_offset;
    let mut total_unpacked: u64 = 0;

    for _ in 0..entry_count {
        anyhow::ensure!(
            data.get(cursor..cursor + 4) == Some(b"PK\x01\x02".as_slice()),
            "Invalid ZIP central directory signature"
        );
        let method = read_u16(cursor + 10)?;
        let comp_size = read_u32(cursor + 20)? as usize;
        let uncomp_size = read_u32(cursor + 24)? as u64;
        let name_len = read_u16(cursor + 28)? as usize;
        let extra_len = read_u16(cursor + 30)? as usize;
        let comment_len = read_u16(cursor + 32)? as usize;
        let local_off = read_u32(cursor + 42)? as usize;

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        let raw_name = std::str::from_utf8(
            data.get(name_start..name_end)
                .ok_or_else(|| anyhow!("Truncated ZIP entry name"))?,
        )
        .context("Invalid UTF-8 in ZIP entry name")?;
        cursor = name_end + extra_len + comment_len;

        let normalized = raw_name.replace('\\', "/");
        if normalized.starts_with('/')
            || normalized.contains(':')
            || normalized.split('/').any(|p| p == "..")
        {
            anyhow::bail!("Unsafe path in ZIP archive: {raw_name}");
        }
        let is_dir = normalized.ends_with('/');
        let rel = normalized.trim_end_matches('/');
        if rel.is_empty() {
            continue;
        }
        let out_path = dest_dir.join(rel);
        if is_dir {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }

        anyhow::ensure!(
            data.get(local_off..local_off + 4) == Some(b"PK\x03\x04".as_slice()),
            "Invalid ZIP local header signature"
        );
        let l_name_len = read_u16(local_off + 26)? as usize;
        let l_extra_len = read_u16(local_off + 28)? as usize;
        let payload_start = local_off + 30 + l_name_len + l_extra_len;
        let payload_end = payload_start.saturating_add(comp_size);
        let comp_slice = data
            .get(payload_start..payload_end)
            .ok_or_else(|| anyhow!("Truncated ZIP entry payload"))?;

        total_unpacked = total_unpacked.saturating_add(uncomp_size);
        anyhow::ensure!(
            total_unpacked <= MAX_UNPACKED_TOTAL,
            "ZIP unpacked size exceeds safety limit"
        );

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_file = std::fs::File::create(&out_path)?;
        match method {
            0 => {
                anyhow::ensure!(comp_slice.len() as u64 == uncomp_size, "ZIP stored size mismatch");
                out_file.write_all(comp_slice)?;
            }
            8 => {
                let mut dec = DeflateDecoder::new(comp_slice).take(uncomp_size.saturating_add(1));
                let written = std::io::copy(&mut dec, &mut out_file)?;
                anyhow::ensure!(written == uncomp_size, "ZIP deflate size mismatch");
            }
            other => anyhow::bail!("Unsupported ZIP compression method: {other}"),
        }
        out_file.sync_all()?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn closing_speech_job_stops_the_process() {
        use std::os::windows::process::CommandExt;
        let job = SpeechJob::new().unwrap();
        let mut child = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ])
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        job.assign(&child).unwrap();
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("Speech process remained alive after closing its job");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(windows)]
    #[test]
    fn closing_speech_job_stops_descendants() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        const SYNCHRONIZE: u32 = 0x0010_0000;
        const PARENT_DIR: &str = "RUSTSOUND_TEST_SPEECH_JOB_PARENT";
        const CHILD: &str = "RUSTSOUND_TEST_SPEECH_JOB_CHILD";
        let helper = || {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "tests::closing_speech_job_stops_descendants"]);
            command
        };

        if std::env::var_os(CHILD).is_some() {
            std::thread::sleep(Duration::from_secs(30));
            return;
        }
        if let Some(dir) = std::env::var_os(PARENT_DIR) {
            let dir = PathBuf::from(dir);
            let deadline = Instant::now() + Duration::from_secs(10);
            while !dir.join("assigned").is_file() {
                assert!(Instant::now() < deadline, "Parent was not assigned to its job");
                std::thread::sleep(Duration::from_millis(20));
            }
            let mut child = helper().env_remove(PARENT_DIR).env(CHILD, "1").spawn().unwrap();
            std::fs::write(dir.join("child.pid"), child.id().to_string()).unwrap();
            child.wait().unwrap();
            return;
        }

        let scratch = AsrTempDir::new(&std::env::temp_dir()).unwrap();
        let pid_file = scratch.0.join("child.pid");
        let job = SpeechJob::new().unwrap();
        let mut parent = helper().env(PARENT_DIR, &scratch.0).spawn().unwrap();
        job.assign(&parent).unwrap();
        std::fs::write(scratch.0.join("assigned"), []).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            if let Ok(value) = std::fs::read_to_string(&pid_file)
                && let Ok(parsed) = value.trim().parse::<u32>()
            {
                break parsed;
            }
            assert!(Instant::now() < deadline, "Child process did not start");
            std::thread::sleep(Duration::from_millis(20));
        };
        let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
        assert!(!handle.is_null());
        drop(job);
        let result = unsafe { WaitForSingleObject(handle, 5000) };
        unsafe {
            CloseHandle(handle);
        }
        let _ = parent.wait();
        assert_eq!(result, WAIT_OBJECT_0, "Descendant remained alive");
    }

    #[test]
    fn vocal_isolation_filter_keeps_finite_samples() {
        let pcm: Vec<f32> = (0..1600).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let out = vocal_isolate_pcm_16k(&pcm);
        assert_eq!(out.len(), pcm.len());
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }

    #[test]
    fn voice_fusion_replaces_wrong_text_and_aligns_matching_text() {
        let voice = vec![
            LyricLine {
                time_secs: 4.5,
                end_secs: Some(7.0),
                text: "Когда я вырасту я трахну лесбиянку".into(),
                words: vec![],
                section: None,
            },
            LyricLine {
                time_secs: 7.5,
                end_secs: Some(10.5),
                text: "Я не хочу быть копом".into(),
                words: vec![],
                section: None,
            },
        ];
        let wrong = TrackLyrics {
            synced: vec![LyricLine {
                time_secs: 1.0,
                end_secs: None,
                text: "Completely wrong song lyrics".into(),
                words: vec![],
                section: None,
            }],
            found: true,
            source: "LRCLIB".into(),
            ..TrackLyrics::not_found(1, None)
        };
        let res1 = fuse_voice_with_lyrics(Some(wrong), 1, voice.clone(), 120.0, true).unwrap();
        assert_eq!(res1.synced[0].text, "Когда я вырасту я трахну лесбиянку");
        assert!(!res1.source.contains("Whisper"));
        assert!(!res1.source.contains("AI"));
        assert_eq!(res1.alternatives.len(), 1);

        let shifted = TrackLyrics {
            synced: vec![
                LyricLine {
                    time_secs: 18.0,
                    end_secs: None,
                    text: "Когда я вырасту я трахну лесбиянку".into(),
                    words: vec![],
                    section: Some("Куплет 1".into()),
                },
                LyricLine {
                    time_secs: 24.0,
                    end_secs: None,
                    text: "Я не хочу быть копом".into(),
                    words: vec![],
                    section: None,
                },
            ],
            found: true,
            source: "LRCLIB".into(),
            ..TrackLyrics::not_found(2, None)
        };
        let res2 = fuse_voice_with_lyrics(Some(shifted), 2, voice, 120.0, true).unwrap();
        assert!((res2.synced[0].time_secs - 4.5).abs() < 0.01);
        assert!((res2.synced[1].time_secs - 7.5).abs() < 0.01);
        assert_eq!(res2.synced[0].section.as_deref(), Some("Куплет 1"));
        assert!(!res2.source.contains("Whisper"));
    }

    fn build_test_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::DeflateEncoder;
        use std::io::Write;

        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, data, deflate) in entries {
            let local_off = out.len() as u32;
            let (method, payload) = if deflate {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(data).unwrap();
                (8u16, enc.finish().unwrap())
            } else {
                (0u16, data.to_vec())
            };
            let name_bytes = name.as_bytes();
            // Local file header
            out.extend_from_slice(&0x04034b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // crc unused in test
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&payload);

            // Central directory header
            central.extend_from_slice(&0x02014b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&local_off.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_off = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        // End of Central Directory
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn finds_whisper_cli_in_the_official_windows_cpu_archive_layout() {
        let scratch = AsrTempDir::new(&std::env::temp_dir()).unwrap();
        let archive = scratch.0.join("engine.zip");
        let unpacked = scratch.0.join("unpacked");
        std::fs::write(&archive, build_test_zip(&[
            ("Release/whisper-cli.exe", b"MZ", false),
            ("Release/ggml.dll", b"ggml", false),
        ])).unwrap();
        extract_zip_native(&archive, &unpacked).unwrap();
        assert_eq!(
            find_cli_exe(&unpacked),
            Some(unpacked.join("Release").join("whisper-cli.exe")),
        );
    }

    #[test]
    fn native_zip_extractor_unpacks_stored_and_deflate_and_blocks_zip_slip() {
        let dir = std::env::temp_dir().join(format!(
            "rustsound-asr-zip-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let good_zip = dir.join("good.zip");
        let bytes = build_test_zip(&[
            ("bin/whisper-cli.exe", b"MZ-stored-payload", false),
            ("bin/ggml.dll", b"deflated-dll-bytes-1234567890-abcdef", true),
        ]);
        std::fs::write(&good_zip, bytes).unwrap();
        let out_dir = dir.join("out");
        extract_zip_native(&good_zip, &out_dir).unwrap();
        assert_eq!(
            std::fs::read(out_dir.join("bin/whisper-cli.exe")).unwrap(),
            b"MZ-stored-payload"
        );
        assert_eq!(
            std::fs::read(out_dir.join("bin/ggml.dll")).unwrap(),
            b"deflated-dll-bytes-1234567890-abcdef"
        );

        let evil_zip = dir.join("evil.zip");
        std::fs::write(&evil_zip, build_test_zip(&[("../escape.txt", b"bad", false)])).unwrap();
        assert!(extract_zip_native(&evil_zip, &dir.join("out2")).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
