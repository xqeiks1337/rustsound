use crate::i18n::{loc, tr};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CloseBehavior {
    #[default]
    MinimizeToTray,
    QuitApp,
    AskEveryTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PerformanceProfile {
    /// Полный режим: DX12/D3D11 Glass, 60+ FPS, обложки до 640px.
    #[default]
    Classic,
    /// Слабый ПК: без DWM blur и GPU-шейдеров, 30 FPS, обложки 160px.
    Lite,
    /// Минимальный расход RAM: обложки 64px, без визуализаций и анимаций, 20 FPS.
    UltraLite,
}

impl PerformanceProfile {
    pub fn title(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Lite => "Lite",
            Self::UltraLite => "Ultra-Lite",
        }
    }

    pub fn is_lite(self) -> bool {
        !matches!(self, Self::Classic)
    }

    pub fn max_cover_px(self) -> u32 {
        match self {
            Self::Classic => 640,
            Self::Lite => 160,
            Self::UltraLite => 64,
        }
    }

    pub fn max_cached_textures(self) -> usize {
        match self {
            Self::Classic => 128,
            Self::Lite => 48,
            Self::UltraLite => 24,
        }
    }

    pub fn from_tag(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "classic" => Some(Self::Classic),
            "lite" => Some(Self::Lite),
            "ultralite" | "ultra-lite" | "ultra_lite" => Some(Self::UltraLite),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WhisperModelPref {
    #[default]
    Base,
    Small,
}

#[derive(Debug, Clone)]
pub struct WhisperUiProgress {
    pub label: String,
    pub fraction: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPrefs {
    #[serde(default)]
    pub close_behavior: CloseBehavior,
    #[serde(default)]
    pub autostart_windows: bool,
    #[serde(default = "default_true_pref")]
    pub autostart_minimized: bool,
    #[serde(default = "default_cache_quota")]
    pub cache_quota_mb: u32,
    #[serde(default)]
    pub auto_download_likes: bool,
    #[serde(default)]
    pub local_music_folders: Vec<String>,
    #[serde(default)]
    pub performance_profile: PerformanceProfile,
    #[serde(default)]
    pub onboarding_done: bool,
    #[serde(default)]
    pub center_player_controls: bool,
    #[serde(default)]
    pub transparent_window: bool,
    #[serde(default = "default_true_pref")]
    pub linked_player: bool,
    #[serde(default)]
    pub linked_player_offset: [f32; 2],
    #[serde(default = "default_true_pref")]
    pub auto_trim_ram_cache: bool,
    #[serde(default)]
    pub whisper_model: WhisperModelPref,
    #[serde(default = "default_true_pref")]
    pub animations_enabled: bool,
    #[serde(default)]
    pub fps_limit: Option<u32>,
    #[serde(default = "default_true_pref")]
    pub auto_skip_errors: bool,
    #[serde(default = "default_true_pref")]
    pub pause_on_device_disconnect: bool,
    #[serde(default)]
    pub perf_hud_open: bool,
}

fn default_true_pref() -> bool {
    true
}

fn default_cache_quota() -> u32 {
    500
}

impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            close_behavior: CloseBehavior::MinimizeToTray,
            autostart_windows: false,
            autostart_minimized: true,
            cache_quota_mb: 500,
            auto_download_likes: false,
            local_music_folders: Vec::new(),
            performance_profile: PerformanceProfile::Classic,
            onboarding_done: false,
            center_player_controls: false,
            transparent_window: false,
            linked_player: true,
            linked_player_offset: [0.0, 0.0],
            auto_trim_ram_cache: true,
            whisper_model: WhisperModelPref::Base,
            animations_enabled: true,
            fps_limit: None,
            auto_skip_errors: true,
            pause_on_device_disconnect: true,
            perf_hud_open: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedDurationFilter {
    All,
    TracksUnder10m,
    MixesOver15m,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSortMode {
    Newest,
    Oldest,
    Title,
    Artist,
    Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryTab {
    Likes,
    Playlists,
    History,
    Offline,
    Local,
}

impl LibraryTab {
    pub fn title(self) -> &'static str {
        match self {
            Self::Likes => loc("Likes", "Лайки"),
            Self::Playlists => loc("Playlists", "Плейлисты"),
            Self::History => loc("History", "История"),
            Self::Offline => loc("Offline", "Оффлайн"),
            Self::Local => loc("Local PC", "Локальные"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavPage {
    Home,
    Feed,
    Reels,
    Friends,
    Library,
    Search,
    Stats,
    TrackDetail,
    Artist,
    PlaylistDetail,
    Settings,
}

impl NavPage {
    pub fn title(self) -> String {
        match self {
            Self::Home => tr("nav.home"),
            Self::Feed => tr("nav.feed"),
            Self::Reels => tr("nav.reels"),
            Self::Friends => tr("nav.friends"),
            Self::Library => tr("nav.library"),
            Self::Search => tr("nav.search"),
            Self::Stats => tr("nav.stats"),
            Self::TrackDetail => loc("Track", "Трек").to_string(),
            Self::Artist => loc("Artist", "Артист").to_string(),
            Self::PlaylistDetail => loc("Playlist", "Плейлист").to_string(),
            Self::Settings => tr("nav.settings"),
        }
    }
}
