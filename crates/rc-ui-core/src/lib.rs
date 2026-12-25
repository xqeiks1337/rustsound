pub mod anim;
pub mod hub;
pub mod i18n;
pub mod net_draft;
pub mod perf;
pub mod prefs;
pub mod theme;
pub mod win_sys;

use parking_lot::Mutex;
use std::sync::Arc;

pub type UiWakeFn = Arc<dyn Fn() + Send + Sync>;
pub type UiWakeSlot = Arc<Mutex<Option<UiWakeFn>>>;

pub fn new_wake_slot() -> UiWakeSlot {
    Arc::new(Mutex::new(None))
}

pub fn wake_ui(slot: &UiWakeSlot) {
    if let Some(cb) = slot.lock().as_ref().cloned() {
        cb();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ShowWindow,
    PrevTrack,
    TogglePlayPause,
    NextTrack,
    LikeCurrentTrack(u64),
    ToggleMiniPlayer,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayMenuSnapshot {
    pub track_title: Option<String>,
    pub track_artist: Option<String>,
    pub is_playing: bool,
    pub is_liked: bool,
    pub is_russian: bool,
    pub like_target: Option<u64>,
}

impl Default for TrayMenuSnapshot {
    fn default() -> Self {
        Self {
            track_title: None,
            track_artist: None,
            is_playing: false,
            is_liked: false,
            is_russian: true,
            like_target: None,
        }
    }
}
