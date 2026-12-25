//! Linux MPRIS2 (`org.mpris.MediaPlayer2.rustsound`) over D-Bus via `zbus 5`.
//! Works natively with GNOME, KDE Plasma, XFCE (Kali), Hyprland, Sway, Waybar,
//! KDE Connect, Bluetooth headsets, and `playerctl`.

use crate::engine::RepeatMode;
use crate::smtc::MediaKeyEvent;
use parking_lot::{Mutex, RwLock};
use rc_core::Track;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use tokio::sync::mpsc as async_mpsc;
use zbus::connection::Builder as ConnectionBuilder;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

const MPRIS_BUS_NAME: &str = "org.mpris.MediaPlayer2.rustsound";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";

#[derive(Clone, PartialEq)]
struct MprisSnapshot {
    title: String,
    artist: String,
    album: String,
    art_url: String,
    track_id: String,
    length_us: i64,
    position_us: i64,
    volume: f64,
    repeat: RepeatMode,
    shuffle: bool,
    is_playing: bool,
    has_track: bool,
}

impl Default for MprisSnapshot {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            art_url: String::new(),
            track_id: String::new(),
            length_us: 0,
            position_us: 0,
            volume: 1.0,
            repeat: RepeatMode::Off,
            shuffle: false,
            is_playing: false,
            has_track: false,
        }
    }
}

fn repeat_to_loop_status(repeat: RepeatMode) -> &'static str {
    match repeat {
        RepeatMode::Off => "None",
        RepeatMode::All => "Playlist",
        RepeatMode::One => "Track",
    }
}

fn loop_status_to_repeat(status: &str) -> Option<RepeatMode> {
    match status {
        "None" => Some(RepeatMode::Off),
        "Playlist" => Some(RepeatMode::All),
        "Track" => Some(RepeatMode::One),
        _ => None,
    }
}

enum MprisUpdate {
    PlaybackStatus,
    Metadata,
    Volume,
    LoopStatus,
    Shuffle,
    Seeked(i64),
    Shutdown,
}

struct MprisRoot {
    tx: Mutex<Sender<MediaKeyEvent>>,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl MprisRoot {
    fn raise(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::Raise);
    }
    fn quit(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::Quit);
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn identity(&self) -> String {
        "Rustsound".to_string()
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> String {
        "rustsound".to_string()
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        vec!["https".to_string(), "soundcloud".to_string()]
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct MprisPlayer {
    state: Arc<RwLock<MprisSnapshot>>,
    tx: Mutex<Sender<MediaKeyEvent>>,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl MprisPlayer {
    fn next(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::Next);
    }
    fn previous(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::Previous);
    }
    fn pause(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::Pause);
    }
    fn play_pause(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::TogglePlayPause);
    }
    fn stop(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::Stop);
    }
    fn play(&self) {
        let _ = self.tx.lock().send(MediaKeyEvent::Play);
    }
    fn seek(&self, offset: i64) {
        if self.state.read().has_track {
            let _ = self.tx.lock().send(MediaKeyEvent::SeekRelativeUs(offset));
        }
    }
    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        let matches_current = {
            let s = self.state.read();
            s.has_track && !s.track_id.is_empty() && s.track_id == track_id.as_str()
        };
        if matches_current {
            let clamped = position.max(0);
            let _ = self.tx.lock().send(MediaKeyEvent::SetPositionUs(clamped));
        }
    }
    fn open_uri(&self, _uri: String) {}

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        let s = self.state.read();
        if !s.has_track {
            "Stopped".to_string()
        } else if s.is_playing {
            "Playing".to_string()
        } else {
            "Paused".to_string()
        }
    }
    #[zbus(property)]
    fn loop_status(&self) -> String {
        repeat_to_loop_status(self.state.read().repeat).to_string()
    }
    #[zbus(property)]
    fn set_loop_status(&self, status: String) -> zbus::fdo::Result<()> {
        let mode = loop_status_to_repeat(&status).ok_or_else(|| {
            zbus::fdo::Error::InvalidArgs(format!(
                "Invalid LoopStatus '{status}' (expected None, Track, or Playlist)"
            ))
        })?;
        self.state.write().repeat = mode;
        let _ = self.tx.lock().send(MediaKeyEvent::SetRepeat(mode));
        Ok(())
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.state.read().shuffle
    }
    #[zbus(property)]
    fn set_shuffle(&self, shuffle: bool) {
        self.state.write().shuffle = shuffle;
        let _ = self.tx.lock().send(MediaKeyEvent::SetShuffle(shuffle));
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, Value<'static>> {
        let s = self.state.read();
        let mut map: HashMap<String, Value<'static>> = HashMap::new();
        if !s.has_track {
            return map;
        }
        let path_str = if s.track_id.is_empty() {
            "/org/mpris/MediaPlayer2/Track/0".to_string()
        } else {
            s.track_id.clone()
        };
        if let Ok(obj_path) = OwnedObjectPath::try_from(path_str) {
            map.insert(
                "mpris:trackid".into(),
                Value::ObjectPath(obj_path.into_inner()),
            );
        }
        if s.length_us > 0 {
            map.insert("mpris:length".into(), Value::from(s.length_us));
        }
        if !s.art_url.is_empty() {
            map.insert("mpris:artUrl".into(), Value::from(s.art_url.clone()));
        }
        map.insert("xesam:title".into(), Value::from(s.title.clone()));
        map.insert("xesam:artist".into(), Value::from(vec![s.artist.clone()]));
        map.insert("xesam:album".into(), Value::from(s.album.clone()));
        map
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.state.read().volume.clamp(0.0, 1.0)
    }
    #[zbus(property)]
    fn set_volume(&self, volume: f64) {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.state.write().volume = clamped;
        let _ = self.tx.lock().send(MediaKeyEvent::SetVolume(clamped as f32));
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.state.read().position_us.max(0)
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.state.read().has_track
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

pub struct LinuxMpris {
    state: Arc<RwLock<MprisSnapshot>>,
    notify_tx: Option<async_mpsc::UnboundedSender<MprisUpdate>>,
}

impl LinuxMpris {
    pub fn empty() -> Self {
        Self {
            state: Arc::new(RwLock::new(MprisSnapshot::default())),
            notify_tx: None,
        }
    }

    pub fn attach(tx: Sender<MediaKeyEvent>) -> Self {
        let state = Arc::new(RwLock::new(MprisSnapshot::default()));
        let (notify_tx, mut notify_rx) = async_mpsc::unbounded_channel();
        let state_bg = state.clone();
        let root_tx = tx.clone();

        let spawned = std::thread::Builder::new()
            .name("rc-mpris2".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(async move {
                    let root = MprisRoot {
                        tx: Mutex::new(root_tx),
                    };
                    let player = MprisPlayer {
                        state: state_bg,
                        tx: Mutex::new(tx),
                    };
                    let conn = match ConnectionBuilder::session()
                        .and_then(|b| b.name(MPRIS_BUS_NAME))
                        .and_then(|b| b.serve_at(MPRIS_PATH, root))
                        .and_then(|b| b.serve_at(MPRIS_PATH, player))
                    {
                        Ok(builder) => match builder.build().await {
                            Ok(c) => c,
                            Err(err) => {
                                tracing::debug!("MPRIS2 unavailable (no session bus?): {err}");
                                return;
                            }
                        },
                        Err(err) => {
                            tracing::debug!("MPRIS2 setup failed: {err}");
                            return;
                        }
                    };

                    let iface_ref = conn
                        .object_server()
                        .interface::<_, MprisPlayer>(MPRIS_PATH)
                        .await
                        .ok();
                    while let Some(msg) = notify_rx.recv().await {
                        match msg {
                            MprisUpdate::Shutdown => break,
                            MprisUpdate::PlaybackStatus => {
                                if let Some(ref iref) = iface_ref {
                                    let emitter = iref.signal_emitter();
                                    let player = iref.get().await;
                                    let _ = player.playback_status_changed(emitter).await;
                                }
                            }
                            MprisUpdate::Metadata => {
                                if let Some(ref iref) = iface_ref {
                                    let emitter = iref.signal_emitter();
                                    let player = iref.get().await;
                                    let _ = player.playback_status_changed(emitter).await;
                                    let _ = player.metadata_changed(emitter).await;
                                    let _ = player.can_seek_changed(emitter).await;
                                }
                            }
                            MprisUpdate::Volume => {
                                if let Some(ref iref) = iface_ref {
                                    let emitter = iref.signal_emitter();
                                    let player = iref.get().await;
                                    let _ = player.volume_changed(emitter).await;
                                }
                            }
                            MprisUpdate::LoopStatus => {
                                if let Some(ref iref) = iface_ref {
                                    let emitter = iref.signal_emitter();
                                    let player = iref.get().await;
                                    let _ = player.loop_status_changed(emitter).await;
                                }
                            }
                            MprisUpdate::Shuffle => {
                                if let Some(ref iref) = iface_ref {
                                    let emitter = iref.signal_emitter();
                                    let player = iref.get().await;
                                    let _ = player.shuffle_changed(emitter).await;
                                }
                            }
                            MprisUpdate::Seeked(pos_us) => {
                                if let Some(ref iref) = iface_ref {
                                    let emitter = iref.signal_emitter();
                                    let _ = MprisPlayer::seeked(emitter, pos_us).await;
                                }
                            }
                        }
                    }
                });
            });

        if spawned.is_err() {
            return Self::empty();
        }
        Self {
            state,
            notify_tx: Some(notify_tx),
        }
    }

    pub fn update_metadata(&self, track: &Track, is_playing: bool) {
        let changed = {
            let mut s = self.state.write();
            let title = track.title.clone();
            let artist = track.user.display_name().to_string();
            let album = "Rustsound · SoundCloud".to_string();
            let art_url = track.best_artwork_url().unwrap_or_default();
            let track_id = format!("/org/mpris/MediaPlayer2/Track/{}", track.id);
            let length_us = track.duration_ms().saturating_mul(1000).min(i64::MAX as u64) as i64;
            let meta_changed = s.title != title
                || s.artist != artist
                || s.album != album
                || s.art_url != art_url
                || s.track_id != track_id
                || s.length_us != length_us
                || !s.has_track;
            let status_changed = s.is_playing != is_playing;
            s.title = title;
            s.artist = artist;
            s.album = album;
            s.art_url = art_url;
            s.track_id = track_id;
            s.length_us = length_us;
            s.is_playing = is_playing;
            s.has_track = true;
            (meta_changed, status_changed)
        };
        if let Some(ref tx) = self.notify_tx {
            if changed.0 {
                let _ = tx.send(MprisUpdate::Metadata);
            } else if changed.1 {
                let _ = tx.send(MprisUpdate::PlaybackStatus);
            }
        }
    }

    pub fn set_status(&self, is_playing: bool) {
        let changed = {
            let mut s = self.state.write();
            let c = s.is_playing != is_playing;
            s.is_playing = is_playing;
            c
        };
        if changed
            && let Some(ref tx) = self.notify_tx
        {
            let _ = tx.send(MprisUpdate::PlaybackStatus);
        }
    }

    pub fn set_position(&self, position_secs: f64) {
        let pos_us = if position_secs.is_finite() && position_secs > 0.0 {
            (position_secs * 1_000_000.0).round().min(i64::MAX as f64) as i64
        } else {
            0
        };
        self.state.write().position_us = pos_us;
    }

    pub fn emit_seeked(&self, position_secs: f64) {
        let pos_us = if position_secs.is_finite() && position_secs > 0.0 {
            (position_secs * 1_000_000.0).round().min(i64::MAX as f64) as i64
        } else {
            0
        };
        self.state.write().position_us = pos_us;
        if let Some(ref tx) = self.notify_tx {
            let _ = tx.send(MprisUpdate::Seeked(pos_us));
        }
    }

    pub fn set_volume(&self, volume: f32) {
        let clamped = if volume.is_finite() {
            (volume as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let changed = {
            let mut s = self.state.write();
            let c = (s.volume - clamped).abs() > 0.001;
            s.volume = clamped;
            c
        };
        if changed
            && let Some(ref tx) = self.notify_tx
        {
            let _ = tx.send(MprisUpdate::Volume);
        }
    }

    pub fn set_repeat(&self, repeat: RepeatMode) {
        let changed = {
            let mut s = self.state.write();
            let c = s.repeat != repeat;
            s.repeat = repeat;
            c
        };
        if changed
            && let Some(ref tx) = self.notify_tx
        {
            let _ = tx.send(MprisUpdate::LoopStatus);
        }
    }

    pub fn set_shuffle(&self, shuffle: bool) {
        let changed = {
            let mut s = self.state.write();
            let c = s.shuffle != shuffle;
            s.shuffle = shuffle;
            c
        };
        if changed
            && let Some(ref tx) = self.notify_tx
        {
            let _ = tx.send(MprisUpdate::Shuffle);
        }
    }
}

impl Drop for LinuxMpris {
    fn drop(&mut self) {
        if let Some(ref tx) = self.notify_tx {
            let _ = tx.send(MprisUpdate::Shutdown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_status_roundtrip() {
        for mode in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
            let s = repeat_to_loop_status(mode);
            assert_eq!(loop_status_to_repeat(s), Some(mode));
        }
        assert_eq!(loop_status_to_repeat("Invalid"), None);
    }
}
