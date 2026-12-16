pub mod discord;
pub mod dsp;
pub mod engine;
pub mod lastfm;
pub mod obs_overlay;
pub mod queue;
pub mod smtc;
pub mod streamer;

pub use dsp::{
    DspConfig, DspPreset, DspProcessor, EQ_BANDS_HZ, EQ_LABELS, LoudnessAnalyzer, SPECTRUM_BARS,
};
pub use engine::{
    AudioDeviceHealth, AudioDeviceStatus, AudioEngine, BatchDownloadProgress, PlayState,
    PlaybackSnapshot, PlaybackStage, RepeatMode, SleepTimerMode,
};
pub use lastfm::{LastFmConfig, LastFmOutcome};
pub use obs_overlay::{ObsControlCommand, ObsNowPlaying, ObsOverlayServer, StreamerOverlayConfig};
pub use queue::{
    QueueEntry, QueueState, RecoveryAction, RecoveryFailureKind, RecoveryPolicyInput,
    classify_playback_error, decide_playback_recovery,
};
