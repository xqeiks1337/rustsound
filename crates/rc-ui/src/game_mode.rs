use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBinding {
    pub enabled: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Win32 Virtual-Key code (`VK_*`). `0` means unassigned.
    pub vk: u32,
}

impl HotkeyBinding {
    pub const fn new(enabled: bool, ctrl: bool, alt: bool, shift: bool, vk: u32) -> Self {
        Self {
            enabled,
            ctrl,
            alt,
            shift,
            vk,
        }
    }

    pub const fn unassigned() -> Self {
        Self {
            enabled: false,
            ctrl: false,
            alt: false,
            shift: false,
            vk: 0,
        }
    }

    pub const fn is_assigned(self) -> bool {
        self.vk != 0
    }

    pub const fn same_combo(self, other: Self) -> bool {
        self.vk != 0
            && self.vk == other.vk
            && self.ctrl == other.ctrl
            && self.alt == other.alt
            && self.shift == other.shift
    }

    /// Returns `true` when this binding can be safely registered globally via Windows `RegisterHotKey`
    /// without hijacking ordinary typing keys across other apps.
    pub const fn is_safe_global(self) -> bool {
        if self.vk == 0 {
            return false;
        }
        if self.ctrl || self.alt || self.shift {
            return true;
        }
        matches!(
            self.vk,
            0x13 // Pause
                | 0x60..=0x6F // Numpad 0-9 & operators
                | 0x70..=0x87 // F1..F24
                | 0xAD..=0xB3 // Volume / Media hardware keys
        )
    }

    pub fn label(self) -> String {
        if self.vk == 0 {
            return "—".to_string();
        }
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(vk_label(self.vk));
        parts.join("+")
    }

    pub fn matches_egui_input(self, input: &egui::InputState) -> bool {
        if !self.enabled || self.vk == 0 {
            return false;
        }
        let Some(expected_key) = vk_to_egui_key(self.vk) else {
            return false;
        };
        input.modifiers.ctrl == self.ctrl
            && input.modifiers.alt == self.alt
            && input.modifiers.shift == self.shift
            && input.key_pressed(expected_key)
    }
}

pub fn vk_label(vk: u32) -> &'static str {
    match vk {
        0 => "—",
        0x09 => "Tab",
        0x0D => "Enter",
        0x13 => "Pause",
        0x20 => "Space",
        0x21 => "PgUp",
        0x22 => "PgDn",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Ins",
        0x2E => "Del",
        0x30 => "0",
        0x31 => "1",
        0x32 => "2",
        0x33 => "3",
        0x34 => "4",
        0x35 => "5",
        0x36 => "6",
        0x37 => "7",
        0x38 => "8",
        0x39 => "9",
        0x41 => "A",
        0x42 => "B",
        0x43 => "C",
        0x44 => "D",
        0x45 => "E",
        0x46 => "F",
        0x47 => "G",
        0x48 => "H",
        0x49 => "I",
        0x4A => "J",
        0x4B => "K",
        0x4C => "L",
        0x4D => "M",
        0x4E => "N",
        0x4F => "O",
        0x50 => "P",
        0x51 => "Q",
        0x52 => "R",
        0x53 => "S",
        0x54 => "T",
        0x55 => "U",
        0x56 => "V",
        0x57 => "W",
        0x58 => "X",
        0x59 => "Y",
        0x5A => "Z",
        0x60 => "Num0",
        0x61 => "Num1",
        0x62 => "Num2",
        0x63 => "Num3",
        0x64 => "Num4",
        0x65 => "Num5",
        0x66 => "Num6",
        0x67 => "Num7",
        0x68 => "Num8",
        0x69 => "Num9",
        0x6A => "Num*",
        0x6B => "Num+",
        0x6D => "Num-",
        0x6E => "Num.",
        0x6F => "Num/",
        0x70 => "F1",
        0x71 => "F2",
        0x72 => "F3",
        0x73 => "F4",
        0x74 => "F5",
        0x75 => "F6",
        0x76 => "F7",
        0x77 => "F8",
        0x78 => "F9",
        0x79 => "F10",
        0x7A => "F11",
        0x7B => "F12",
        0x7C => "F13",
        0x7D => "F14",
        0x7E => "F15",
        0x7F => "F16",
        0x80 => "F17",
        0x81 => "F18",
        0x82 => "F19",
        0x83 => "F20",
        0x84 => "F21",
        0x85 => "F22",
        0x86 => "F23",
        0x87 => "F24",
        0xAD => "VolMute",
        0xAE => "VolDown",
        0xAF => "VolUp",
        0xB0 => "MediaNext",
        0xB1 => "MediaPrev",
        0xB2 => "MediaStop",
        0xB3 => "MediaPlayPause",
        0xBA => ";",
        0xBB => "=",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC => "\\",
        0xDD => "]",
        0xDE => "'",
        _ => "Key",
    }
}

pub fn egui_key_to_vk(key: egui::Key) -> Option<u32> {
    use egui::Key;
    Some(match key {
        Key::Tab => 0x09,
        Key::Enter => 0x0D,
        Key::Space => 0x20,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Num0 => 0x30,
        Key::Num1 => 0x31,
        Key::Num2 => 0x32,
        Key::Num3 => 0x33,
        Key::Num4 => 0x34,
        Key::Num5 => 0x35,
        Key::Num6 => 0x36,
        Key::Num7 => 0x37,
        Key::Num8 => 0x38,
        Key::Num9 => 0x39,
        Key::A => 0x41,
        Key::B => 0x42,
        Key::C => 0x43,
        Key::D => 0x44,
        Key::E => 0x45,
        Key::F => 0x46,
        Key::G => 0x47,
        Key::H => 0x48,
        Key::I => 0x49,
        Key::J => 0x4A,
        Key::K => 0x4B,
        Key::L => 0x4C,
        Key::M => 0x4D,
        Key::N => 0x4E,
        Key::O => 0x4F,
        Key::P => 0x50,
        Key::Q => 0x51,
        Key::R => 0x52,
        Key::S => 0x53,
        Key::T => 0x54,
        Key::U => 0x55,
        Key::V => 0x56,
        Key::W => 0x57,
        Key::X => 0x58,
        Key::Y => 0x59,
        Key::Z => 0x5A,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        Key::F13 => 0x7C,
        Key::F14 => 0x7D,
        Key::F15 => 0x7E,
        Key::F16 => 0x7F,
        Key::F17 => 0x80,
        Key::F18 => 0x81,
        Key::F19 => 0x82,
        Key::F20 => 0x83,
        Key::F21 => 0x84,
        Key::F22 => 0x85,
        Key::F23 => 0x86,
        Key::F24 => 0x87,
        Key::Semicolon => 0xBA,
        Key::Equals | Key::Plus => 0xBB,
        Key::Comma => 0xBC,
        Key::Minus => 0xBD,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::Backtick => 0xC0,
        Key::OpenBracket => 0xDB,
        Key::Backslash => 0xDC,
        Key::CloseBracket => 0xDD,
        Key::Quote => 0xDE,
        _ => return None,
    })
}

pub fn vk_to_egui_key(vk: u32) -> Option<egui::Key> {
    use egui::Key;
    Some(match vk {
        0x09 => Key::Tab,
        0x0D => Key::Enter,
        0x20 => Key::Space,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x23 => Key::End,
        0x24 => Key::Home,
        0x25 => Key::ArrowLeft,
        0x26 => Key::ArrowUp,
        0x27 => Key::ArrowRight,
        0x28 => Key::ArrowDown,
        0x2D => Key::Insert,
        0x2E => Key::Delete,
        0x30 => Key::Num0,
        0x31 => Key::Num1,
        0x32 => Key::Num2,
        0x33 => Key::Num3,
        0x34 => Key::Num4,
        0x35 => Key::Num5,
        0x36 => Key::Num6,
        0x37 => Key::Num7,
        0x38 => Key::Num8,
        0x39 => Key::Num9,
        0x41 => Key::A,
        0x42 => Key::B,
        0x43 => Key::C,
        0x44 => Key::D,
        0x45 => Key::E,
        0x46 => Key::F,
        0x47 => Key::G,
        0x48 => Key::H,
        0x49 => Key::I,
        0x4A => Key::J,
        0x4B => Key::K,
        0x4C => Key::L,
        0x4D => Key::M,
        0x4E => Key::N,
        0x4F => Key::O,
        0x50 => Key::P,
        0x51 => Key::Q,
        0x52 => Key::R,
        0x53 => Key::S,
        0x54 => Key::T,
        0x55 => Key::U,
        0x56 => Key::V,
        0x57 => Key::W,
        0x58 => Key::X,
        0x59 => Key::Y,
        0x5A => Key::Z,
        0x70 => Key::F1,
        0x71 => Key::F2,
        0x72 => Key::F3,
        0x73 => Key::F4,
        0x74 => Key::F5,
        0x75 => Key::F6,
        0x76 => Key::F7,
        0x77 => Key::F8,
        0x78 => Key::F9,
        0x79 => Key::F10,
        0x7A => Key::F11,
        0x7B => Key::F12,
        0x7C => Key::F13,
        0x7D => Key::F14,
        0x7E => Key::F15,
        0x7F => Key::F16,
        0x80 => Key::F17,
        0x81 => Key::F18,
        0x82 => Key::F19,
        0x83 => Key::F20,
        0x84 => Key::F21,
        0x85 => Key::F22,
        0x86 => Key::F23,
        0x87 => Key::F24,
        0xBA => Key::Semicolon,
        0xBB => Key::Equals,
        0xBC => Key::Comma,
        0xBD => Key::Minus,
        0xBE => Key::Period,
        0xBF => Key::Slash,
        0xC0 => Key::Backtick,
        0xDB => Key::OpenBracket,
        0xDC => Key::Backslash,
        0xDD => Key::CloseBracket,
        0xDE => Key::Quote,
        _ => return None,
    })
}

/// Captures special hardware keys (MediaPlayPause/Next/Prev/Stop, Numpad, Pause) that egui/winit
/// does not always report via `egui::Event::Key`.
#[cfg(target_os = "windows")]
pub fn poll_special_capture_vk() -> Option<(bool, bool, bool, u32)> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    const SPECIAL_VKS: &[u32] = &[
        0xB3, 0xB0, 0xB1, 0xB2, // Media PlayPause, Next, Prev, Stop
        0x13, // Pause
        0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, // Numpad 0..9
        0x6A, 0x6B, 0x6D, 0x6E, 0x6F, // Numpad * + - . /
    ];
    unsafe {
        let ctrl = (GetAsyncKeyState(0x11) as u16 & 0x8000) != 0;
        let alt = (GetAsyncKeyState(0x12) as u16 & 0x8000) != 0;
        let shift = (GetAsyncKeyState(0x10) as u16 & 0x8000) != 0;
        for &vk in SPECIAL_VKS {
            let state = GetAsyncKeyState(vk as i32) as u16;
            if (state & 0x0001) != 0 {
                return Some((ctrl, alt, shift, vk));
            }
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
pub fn poll_special_capture_vk() -> Option<(bool, bool, bool, u32)> {
    None
}

/// Flushes pending `GetAsyncKeyState` press bits right before starting hotkey capture.
#[cfg(target_os = "windows")]
pub fn flush_special_capture_keys() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    const SPECIAL_VKS: &[u32] = &[
        0xB3, 0xB0, 0xB1, 0xB2, 0x13, 0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
        0x6A, 0x6B, 0x6D, 0x6E, 0x6F,
    ];
    unsafe {
        for &vk in SPECIAL_VKS {
            let _ = GetAsyncKeyState(vk as i32);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn flush_special_capture_keys() {}

pub const PLAY_PAUSE_PRESETS: &[HotkeyBinding] = &[
    HotkeyBinding::new(true, false, false, false, 0xB3), // MediaPlayPause
    HotkeyBinding::new(true, true, true, false, 0x50),   // Ctrl+Alt+P
    HotkeyBinding::new(true, true, false, true, 0x20),   // Ctrl+Shift+Space
    HotkeyBinding::new(true, false, true, false, 0x77),  // Alt+F8
];

pub const NEXT_PRESETS: &[HotkeyBinding] = &[
    HotkeyBinding::new(true, false, false, false, 0xB0), // MediaNext
    HotkeyBinding::new(true, true, true, false, 0x27),   // Ctrl+Alt+Right
    HotkeyBinding::new(true, false, true, false, 0x4E),  // Alt+N
];

pub const PREV_PRESETS: &[HotkeyBinding] = &[
    HotkeyBinding::new(true, false, false, false, 0xB1), // MediaPrev
    HotkeyBinding::new(true, true, true, false, 0x25),   // Ctrl+Alt+Left
    HotkeyBinding::new(true, false, true, false, 0x50),  // Alt+P
];

pub const LIKE_PRESETS: &[HotkeyBinding] = &[
    HotkeyBinding::new(true, false, true, false, 0x4C), // Alt+L
    HotkeyBinding::new(true, true, true, false, 0x4C),  // Ctrl+Alt+L
    HotkeyBinding::new(true, true, false, true, 0x4C),  // Ctrl+Shift+L
];

pub const MINI_PLAYER_PRESETS: &[HotkeyBinding] = &[
    HotkeyBinding::new(true, true, false, true, 0x4D), // Ctrl+Shift+M
    HotkeyBinding::new(true, true, true, false, 0x4D), // Ctrl+Alt+M
    HotkeyBinding::new(true, false, true, false, 0x4D), // Alt+M
];

pub const EQ_CYCLE_PRESETS: &[HotkeyBinding] = &[
    HotkeyBinding::new(true, true, false, true, 0x45), // Ctrl+Shift+E
    HotkeyBinding::new(true, true, true, false, 0x45), // Ctrl+Alt+E
    HotkeyBinding::new(true, false, true, false, 0x45), // Alt+E
];

fn default_play_pause_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, false, false, false, 0xB3)
}
fn default_next_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, false, false, false, 0xB0)
}
fn default_prev_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, false, false, false, 0xB1)
}
fn default_like_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, false, true, false, 0x4C)
}
fn default_mini_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, true, false, true, 0x4D)
}
fn default_eq_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, true, false, true, 0x45)
}
fn default_volume_up_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, false, true, false, 0x26) // Alt+Up
}
fn default_volume_down_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, false, true, false, 0x28) // Alt+Down
}
fn default_mute_bind() -> HotkeyBinding {
    HotkeyBinding::unassigned()
}
fn default_seek_forward_bind() -> HotkeyBinding {
    HotkeyBinding::unassigned()
}
fn default_seek_backward_bind() -> HotkeyBinding {
    HotkeyBinding::unassigned()
}
fn default_game_mode_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, true, false, true, 0x47) // Ctrl+Shift+G
}
fn default_widgets_ghost_bind() -> HotkeyBinding {
    HotkeyBinding::new(true, true, false, true, 0x54) // Ctrl+Shift+T
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalHotkeysConfig {
    #[serde(default = "default_true")]
    pub media_keys_enabled: bool,
    /// `Alt+L` — like currently playing track even while inside a fullscreen game!
    #[serde(default = "default_true")]
    pub alt_l_like: bool,
    /// `Alt+Up / Alt+Down` — adjust Rustsound-only volume without touching game volume!
    #[serde(default = "default_true")]
    pub alt_arrows_volume: bool,
    /// `Ctrl+Shift+G` — toggle Game Mode globally.
    #[serde(default = "default_true")]
    pub ctrl_shift_g_game_mode: bool,
    /// Customizable global binding for Play/Pause.
    #[serde(default = "default_play_pause_bind")]
    pub play_pause_bind: HotkeyBinding,
    /// Customizable global binding for Next Track.
    #[serde(default = "default_next_bind")]
    pub next_track_bind: HotkeyBinding,
    /// Customizable global binding for Previous Track.
    #[serde(default = "default_prev_bind")]
    pub prev_track_bind: HotkeyBinding,
    /// Customizable global binding for Like Track.
    #[serde(default = "default_like_bind")]
    pub like_track_bind: HotkeyBinding,
    /// Customizable global binding for Mini-Player Toggle.
    #[serde(default = "default_mini_bind")]
    pub mini_player_bind: HotkeyBinding,
    /// Customizable global binding for Cycling EQ Preset.
    #[serde(default = "default_eq_bind")]
    pub eq_preset_bind: HotkeyBinding,
    /// Customizable binding for Volume Up.
    #[serde(default = "default_volume_up_bind")]
    pub volume_up_bind: HotkeyBinding,
    /// Customizable binding for Volume Down.
    #[serde(default = "default_volume_down_bind")]
    pub volume_down_bind: HotkeyBinding,
    /// Customizable binding for Mute / Unmute.
    #[serde(default = "default_mute_bind")]
    pub mute_bind: HotkeyBinding,
    /// Customizable binding for Seek Forward (+10s).
    #[serde(default = "default_seek_forward_bind")]
    pub seek_forward_bind: HotkeyBinding,
    /// Customizable binding for Seek Backward (-10s).
    #[serde(default = "default_seek_backward_bind")]
    pub seek_backward_bind: HotkeyBinding,
    /// Customizable binding for Toggle Game Mode.
    #[serde(default = "default_game_mode_bind")]
    pub game_mode_bind: HotkeyBinding,
    /// Customizable binding for Toggle Widgets Ghost Mode.
    #[serde(default = "default_widgets_ghost_bind")]
    pub widgets_ghost_bind: HotkeyBinding,
}

impl GlobalHotkeysConfig {
    pub fn binding(&self, action: GlobalHotkeyAction) -> HotkeyBinding {
        match action {
            GlobalHotkeyAction::PlayPause => self.play_pause_bind,
            GlobalHotkeyAction::NextTrack => self.next_track_bind,
            GlobalHotkeyAction::PrevTrack => self.prev_track_bind,
            GlobalHotkeyAction::VolumeUp => self.volume_up_bind,
            GlobalHotkeyAction::VolumeDown => self.volume_down_bind,
            GlobalHotkeyAction::MuteToggle => self.mute_bind,
            GlobalHotkeyAction::SeekForward => self.seek_forward_bind,
            GlobalHotkeyAction::SeekBackward => self.seek_backward_bind,
            GlobalHotkeyAction::LikeCurrentTrack => self.like_track_bind,
            GlobalHotkeyAction::ToggleMiniPlayer => self.mini_player_bind,
            GlobalHotkeyAction::CycleEqPreset => self.eq_preset_bind,
            GlobalHotkeyAction::ToggleGameMode => self.game_mode_bind,
            GlobalHotkeyAction::ToggleWidgetsGhost => self.widgets_ghost_bind,
        }
    }

    pub fn binding_mut(&mut self, action: GlobalHotkeyAction) -> &mut HotkeyBinding {
        match action {
            GlobalHotkeyAction::PlayPause => &mut self.play_pause_bind,
            GlobalHotkeyAction::NextTrack => &mut self.next_track_bind,
            GlobalHotkeyAction::PrevTrack => &mut self.prev_track_bind,
            GlobalHotkeyAction::VolumeUp => &mut self.volume_up_bind,
            GlobalHotkeyAction::VolumeDown => &mut self.volume_down_bind,
            GlobalHotkeyAction::MuteToggle => &mut self.mute_bind,
            GlobalHotkeyAction::SeekForward => &mut self.seek_forward_bind,
            GlobalHotkeyAction::SeekBackward => &mut self.seek_backward_bind,
            GlobalHotkeyAction::LikeCurrentTrack => &mut self.like_track_bind,
            GlobalHotkeyAction::ToggleMiniPlayer => &mut self.mini_player_bind,
            GlobalHotkeyAction::CycleEqPreset => &mut self.eq_preset_bind,
            GlobalHotkeyAction::ToggleGameMode => &mut self.game_mode_bind,
            GlobalHotkeyAction::ToggleWidgetsGhost => &mut self.widgets_ghost_bind,
        }
    }

    pub fn is_action_enabled(&self, action: GlobalHotkeyAction) -> bool {
        let bind = self.binding(action);
        if !bind.enabled || !bind.is_assigned() {
            return false;
        }
        match action {
            GlobalHotkeyAction::PlayPause
            | GlobalHotkeyAction::NextTrack
            | GlobalHotkeyAction::PrevTrack => self.media_keys_enabled,
            GlobalHotkeyAction::LikeCurrentTrack => self.alt_l_like,
            GlobalHotkeyAction::VolumeUp | GlobalHotkeyAction::VolumeDown => self.alt_arrows_volume,
            GlobalHotkeyAction::ToggleGameMode => self.ctrl_shift_g_game_mode,
            GlobalHotkeyAction::MuteToggle
            | GlobalHotkeyAction::SeekForward
            | GlobalHotkeyAction::SeekBackward
            | GlobalHotkeyAction::ToggleMiniPlayer
            | GlobalHotkeyAction::CycleEqPreset
            | GlobalHotkeyAction::ToggleWidgetsGhost => true,
        }
    }

    pub fn set_binding(&mut self, action: GlobalHotkeyAction, bind: HotkeyBinding) {
        *self.binding_mut(action) = bind;
        if bind.enabled && bind.is_assigned() {
            match action {
                GlobalHotkeyAction::PlayPause
                | GlobalHotkeyAction::NextTrack
                | GlobalHotkeyAction::PrevTrack => self.media_keys_enabled = true,
                GlobalHotkeyAction::LikeCurrentTrack => self.alt_l_like = true,
                GlobalHotkeyAction::VolumeUp | GlobalHotkeyAction::VolumeDown => {
                    self.alt_arrows_volume = true;
                }
                GlobalHotkeyAction::ToggleGameMode => self.ctrl_shift_g_game_mode = true,
                _ => {}
            }
        }
    }

    pub fn set_action_enabled(&mut self, action: GlobalHotkeyAction, enabled: bool) {
        self.binding_mut(action).enabled = enabled;
        if enabled {
            match action {
                GlobalHotkeyAction::PlayPause
                | GlobalHotkeyAction::NextTrack
                | GlobalHotkeyAction::PrevTrack => self.media_keys_enabled = true,
                GlobalHotkeyAction::LikeCurrentTrack => self.alt_l_like = true,
                GlobalHotkeyAction::VolumeUp | GlobalHotkeyAction::VolumeDown => {
                    self.alt_arrows_volume = true;
                }
                GlobalHotkeyAction::ToggleGameMode => self.ctrl_shift_g_game_mode = true,
                _ => {}
            }
        }
    }

    pub fn find_duplicate(
        &self,
        action: GlobalHotkeyAction,
        candidate: HotkeyBinding,
    ) -> Option<GlobalHotkeyAction> {
        if !candidate.enabled || !candidate.is_assigned() {
            return None;
        }
        ALL_HOTKEY_ACTIONS.iter().copied().find(|&other| {
            other != action
                && self.is_action_enabled(other)
                && self.binding(other).same_combo(candidate)
        })
    }

    pub fn reset_defaults(&mut self) {
        *self = Self::default();
    }
}

impl Default for GlobalHotkeysConfig {
    fn default() -> Self {
        Self {
            media_keys_enabled: true,
            alt_l_like: true,
            alt_arrows_volume: true,
            ctrl_shift_g_game_mode: true,
            play_pause_bind: default_play_pause_bind(),
            next_track_bind: default_next_bind(),
            prev_track_bind: default_prev_bind(),
            like_track_bind: default_like_bind(),
            mini_player_bind: default_mini_bind(),
            eq_preset_bind: default_eq_bind(),
            volume_up_bind: default_volume_up_bind(),
            volume_down_bind: default_volume_down_bind(),
            mute_bind: default_mute_bind(),
            seek_forward_bind: default_seek_forward_bind(),
            seek_backward_bind: default_seek_backward_bind(),
            game_mode_bind: default_game_mode_bind(),
            widgets_ghost_bind: default_widgets_ghost_bind(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameModeConfig {
    #[serde(default)]
    pub manual_enabled: bool,
    #[serde(default = "default_true")]
    pub auto_detect_fullscreen: bool,
    #[serde(default = "default_true")]
    pub hide_widgets_in_game: bool,
    #[serde(default = "default_true")]
    pub low_priority_eco_qos: bool,
    /// Automatically drop into Lite / 15 FPS when laptop is running on battery.
    #[serde(default = "default_true")]
    pub auto_battery_lite: bool,
    #[serde(default)]
    pub hotkeys: GlobalHotkeysConfig,
}

fn default_true() -> bool {
    true
}

impl Default for GameModeConfig {
    fn default() -> Self {
        Self {
            manual_enabled: false,
            auto_detect_fullscreen: true,
            hide_widgets_in_game: true,
            low_priority_eco_qos: true,
            auto_battery_lite: true,
            hotkeys: GlobalHotkeysConfig::default(),
        }
    }
}

/// Runtime Game Mode & Laptop Battery monitor: checks fullscreen apps lazily every 2s,
/// battery power every 10s, and applies Windows `BELOW_NORMAL_PRIORITY_CLASS` + EcoQoS cleanly.
pub struct GameModeController {
    pub config: GameModeConfig,
    auto_fullscreen_detected: bool,
    on_battery_detected: bool,
    last_check: Instant,
    last_battery_check: Instant,
    applied_low_prio: bool,
    probe: Option<mpsc::Receiver<(Option<bool>, Option<bool>)>>,
}

impl GameModeController {
    pub fn new(config: GameModeConfig) -> Self {
        Self {
            config,
            auto_fullscreen_detected: false,
            on_battery_detected: false,
            last_check: Instant::now() - Duration::from_secs(10),
            last_battery_check: Instant::now() - Duration::from_secs(20),
            applied_low_prio: false,
            probe: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.config.manual_enabled
            || (self.config.auto_detect_fullscreen && self.auto_fullscreen_detected)
    }

    pub fn is_battery_saver_active(&self) -> bool {
        self.config.auto_battery_lite && self.on_battery_detected
    }

    pub fn is_auto_detected(&self) -> bool {
        self.config.auto_detect_fullscreen && self.auto_fullscreen_detected
    }

    fn should_lower_process_priority(&self, audio_active: bool) -> bool {
        !audio_active
            && (self.is_active() || self.is_battery_saver_active())
            && self.config.low_priority_eco_qos
    }

    /// Call once per frame: throttles OS fullscreen check to every 2s, battery check to 10s, and syncs CPU priority.
    pub fn tick(&mut self, our_app_focused: bool, audio_active: bool) -> bool {
        if let Some(probe) = &self.probe {
            match probe.try_recv() {
                Ok((fullscreen, battery)) => {
                    if let Some(fullscreen) = fullscreen {
                        self.auto_fullscreen_detected = fullscreen && !our_app_focused;
                    }
                    if let Some(battery) = battery {
                        self.on_battery_detected = battery;
                    }
                    self.probe = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.probe = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if our_app_focused || !self.config.auto_detect_fullscreen {
            self.auto_fullscreen_detected = false;
        }
        let check_fullscreen = !our_app_focused
            && self.config.auto_detect_fullscreen
            && self.last_check.elapsed() >= Duration::from_secs(2);
        let check_battery = self.config.auto_battery_lite
            && self.last_battery_check.elapsed() >= Duration::from_secs(10);
        if self.probe.is_none() && (check_fullscreen || check_battery) {
            if check_fullscreen {
                self.last_check = Instant::now();
            }
            if check_battery {
                self.last_battery_check = Instant::now();
            }
            let (send, receive) = mpsc::channel();
            self.probe = Some(receive);
            std::thread::spawn(move || {
                let battery = check_battery.then(crate::win_dwm::is_on_battery);
                let fullscreen = check_fullscreen.then(detect_fullscreen_game_active);
                let _ = send.send((fullscreen, battery));
            });
        }

        let active = self.is_active();
        // EcoQoS on the whole process also throttles decoding/network and the
        // audio callback. A maximized foreground app must only reduce UI work.
        let want_low_prio = self.should_lower_process_priority(audio_active);
        if want_low_prio != self.applied_low_prio {
            apply_windows_eco_priority(want_low_prio);
            self.applied_low_prio = want_low_prio;
        }
        active
    }
}

#[cfg(target_os = "windows")]
fn detect_fullscreen_game_active() -> bool {
    use windows_sys::Win32::UI::Shell::{
        QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
    };
    let mut state: i32 = 0;
    let hr = unsafe { SHQueryUserNotificationState(&mut state) };
    if hr == 0 {
        state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE
    } else {
        false
    }
}

#[cfg(target_os = "linux")]
fn detect_fullscreen_game_active() -> bool {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let Ok((conn, screen_num)) = x11rb::rust_connection::RustConnection::connect(None) else {
        return false;
    };
    let Some(screen) = conn.setup().roots.get(screen_num) else {
        return false;
    };
    let (Ok(active_a), Ok(state_a), Ok(fs_a)) = (
        conn.intern_atom(false, b"_NET_ACTIVE_WINDOW"),
        conn.intern_atom(false, b"_NET_WM_STATE"),
        conn.intern_atom(false, b"_NET_WM_STATE_FULLSCREEN"),
    ) else {
        return false;
    };
    let (Ok(active_r), Ok(state_r), Ok(fs_r)) = (active_a.reply(), state_a.reply(), fs_a.reply())
    else {
        return false;
    };
    let Some(active_win) = conn
        .get_property(false, screen.root, active_r.atom, AtomEnum::WINDOW, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().and_then(|mut it| it.next()))
    else {
        return false;
    };
    if active_win == 0 {
        return false;
    }
    conn.get_property(false, active_win, state_r.atom, AtomEnum::ATOM, 0, 32)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().map(|mut it| it.any(|a| a == fs_r.atom)))
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn detect_fullscreen_game_active() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn apply_windows_eco_priority(low_power: bool) {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, NORMAL_PRIORITY_CLASS,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetPriorityClass,
        SetProcessInformation,
    };
    unsafe {
        let proc = GetCurrentProcess();
        let prio = if low_power {
            BELOW_NORMAL_PRIORITY_CLASS
        } else {
            NORMAL_PRIORITY_CLASS
        };
        let _ = SetPriorityClass(proc, prio);

        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if low_power {
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            } else {
                0
            },
        };
        let _ = SetProcessInformation(
            proc,
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

#[cfg(target_os = "linux")]
fn apply_windows_eco_priority(low_power: bool) {
    unsafe {
        let _ = libc::setpriority(libc::PRIO_PROCESS, 0, if low_power { 10 } else { 0 });
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn apply_windows_eco_priority(_low_power: bool) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlobalHotkeyAction {
    PlayPause,
    NextTrack,
    PrevTrack,
    ToggleGameMode,
    LikeCurrentTrack,
    VolumeUp,
    VolumeDown,
    ToggleWidgetsGhost,
    ToggleMiniPlayer,
    CycleEqPreset,
    MuteToggle,
    SeekForward,
    SeekBackward,
}

pub const ALL_HOTKEY_ACTIONS: &[GlobalHotkeyAction] = &[
    GlobalHotkeyAction::PlayPause,
    GlobalHotkeyAction::NextTrack,
    GlobalHotkeyAction::PrevTrack,
    GlobalHotkeyAction::VolumeUp,
    GlobalHotkeyAction::VolumeDown,
    GlobalHotkeyAction::MuteToggle,
    GlobalHotkeyAction::SeekForward,
    GlobalHotkeyAction::SeekBackward,
    GlobalHotkeyAction::LikeCurrentTrack,
    GlobalHotkeyAction::ToggleMiniPlayer,
    GlobalHotkeyAction::CycleEqPreset,
    GlobalHotkeyAction::ToggleGameMode,
    GlobalHotkeyAction::ToggleWidgetsGhost,
];

impl GlobalHotkeyAction {
    pub const fn win32_id(self) -> i32 {
        match self {
            Self::PlayPause => 1,
            Self::NextTrack => 2,
            Self::PrevTrack => 3,
            Self::ToggleGameMode => 4,
            Self::LikeCurrentTrack => 5,
            Self::VolumeUp => 6,
            Self::VolumeDown => 7,
            Self::ToggleWidgetsGhost => 8,
            Self::ToggleMiniPlayer => 9,
            Self::CycleEqPreset => 10,
            Self::MuteToggle => 11,
            Self::SeekForward => 12,
            Self::SeekBackward => 13,
        }
    }

    pub const fn from_win32_id(id: usize) -> Option<Self> {
        match id {
            1 => Some(Self::PlayPause),
            2 => Some(Self::NextTrack),
            3 => Some(Self::PrevTrack),
            4 => Some(Self::ToggleGameMode),
            5 => Some(Self::LikeCurrentTrack),
            6 => Some(Self::VolumeUp),
            7 => Some(Self::VolumeDown),
            8 => Some(Self::ToggleWidgetsGhost),
            9 => Some(Self::ToggleMiniPlayer),
            10 => Some(Self::CycleEqPreset),
            11 => Some(Self::MuteToggle),
            12 => Some(Self::SeekForward),
            13 => Some(Self::SeekBackward),
            _ => None,
        }
    }
}

#[cfg(target_os = "windows")]
const WM_RELOAD_HOTKEYS: u32 = 0x0400 + 77; // WM_USER + 77

pub struct GlobalHotkeysHandle {
    shared_cfg: Arc<Mutex<GlobalHotkeysConfig>>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    failed_actions: Arc<Mutex<Vec<GlobalHotkeyAction>>>,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    thread_id: Arc<AtomicU32>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    reload_gen: Arc<AtomicU32>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    cfg_gen: Arc<AtomicU32>,
}

impl Drop for GlobalHotkeysHandle {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.notify_thread();
    }
}

impl GlobalHotkeysHandle {
    fn notify_thread(&self) {
        self.reload_gen.fetch_add(1, Ordering::AcqRel);
        #[cfg(target_os = "windows")]
        {
            let tid = self.thread_id.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        tid,
                        WM_RELOAD_HOTKEYS,
                        0,
                        0,
                    );
                }
            }
        }
    }

    pub fn reload(&self, cfg: GlobalHotkeysConfig) {
        *self.shared_cfg.lock() = cfg;
        self.cfg_gen.fetch_add(1, Ordering::AcqRel);
        self.notify_thread();
    }

    /// Temporarily unregisters all global hotkeys while the user is recording a custom keybind.
    pub fn set_paused(&self, paused: bool) {
        let prev = self.paused.swap(paused, Ordering::AcqRel);
        if prev != paused {
            self.notify_thread();
        }
    }

    /// Actions whose Windows `RegisterHotKey` call failed (usually already taken by another app).
    pub fn failed_actions(&self) -> Vec<GlobalHotkeyAction> {
        self.failed_actions.lock().clone()
    }
}

/// Spawns a background message-pump thread registering configurable global Windows hotkeys
/// (Play/Pause, Next/Prev, Volume, Mute, Seek, Like, Mini-Player toggle, EQ preset cycle, Game Mode).
pub fn spawn_global_media_hotkeys(
    initial: GlobalHotkeysConfig,
) -> (mpsc::Receiver<GlobalHotkeyAction>, GlobalHotkeysHandle) {
    let (tx, rx) = mpsc::channel();
    let shared_cfg = Arc::new(Mutex::new(initial));
    let paused = Arc::new(AtomicBool::new(false));
    let stopped = Arc::new(AtomicBool::new(false));
    let failed_actions = Arc::new(Mutex::new(Vec::new()));
    let thread_id = Arc::new(AtomicU32::new(0));
    let reload_gen = Arc::new(AtomicU32::new(0));
    let cfg_gen = Arc::new(AtomicU32::new(0));
    let handle = GlobalHotkeysHandle {
        shared_cfg: shared_cfg.clone(),
        paused: paused.clone(),
        stopped: stopped.clone(),
        failed_actions: failed_actions.clone(),
        thread_id: thread_id.clone(),
        reload_gen: reload_gen.clone(),
        cfg_gen: cfg_gen.clone(),
    };

    #[cfg(target_os = "windows")]
    {
        let _ = std::thread::Builder::new()
            .name("rc-global-hotkeys".to_string())
            .spawn(move || {
                use windows_sys::Win32::System::Threading::GetCurrentThreadId;
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                    MOD_ALT, MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
                };
                use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

                let mods_of = |b: HotkeyBinding| -> u32 {
                    let mut m = 0u32;
                    if b.ctrl {
                        m |= MOD_CONTROL;
                    }
                    if b.alt {
                        m |= MOD_ALT;
                    }
                    if b.shift {
                        m |= MOD_SHIFT;
                    }
                    m
                };

                let register_all = |cfg: &GlobalHotkeysConfig, is_paused: bool| unsafe {
                    for &action in ALL_HOTKEY_ACTIONS {
                        let _ = UnregisterHotKey(std::ptr::null_mut(), action.win32_id());
                    }
                    if is_paused {
                        failed_actions.lock().clear();
                        return;
                    }
                    let mut failed = Vec::new();
                    for &action in ALL_HOTKEY_ACTIONS {
                        if !cfg.is_action_enabled(action) {
                            continue;
                        }
                        let bind = cfg.binding(action);
                        if !bind.is_safe_global() {
                            // Single typing keys (without Ctrl/Alt/Shift) work inside the focused window
                            // without hijacking global keyboard input across other applications.
                            continue;
                        }
                        let ok = RegisterHotKey(
                            std::ptr::null_mut(),
                            action.win32_id(),
                            mods_of(bind),
                            bind.vk,
                        );
                        if ok == 0 {
                            failed.push(action);
                        }
                    }
                    *failed_actions.lock() = failed;
                };

                unsafe {
                    thread_id.store(GetCurrentThreadId(), Ordering::Release);
                    let initial_cfg = shared_cfg.lock().clone();
                    register_all(&initial_cfg, paused.load(Ordering::Acquire));

                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        if msg.message == WM_RELOAD_HOTKEYS {
                            let next_cfg = shared_cfg.lock().clone();
                            register_all(&next_cfg, paused.load(Ordering::Acquire));
                        } else if msg.message == WM_HOTKEY
                            && !paused.load(Ordering::Acquire)
                            && let Some(a) = GlobalHotkeyAction::from_win32_id(msg.wParam)
                            && tx.send(a).is_err()
                        {
                            break;
                        }
                    }
                    for &action in ALL_HOTKEY_ACTIONS {
                        let _ = UnregisterHotKey(std::ptr::null_mut(), action.win32_id());
                    }
                }
            });
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::thread::Builder::new()
            .name("rc-global-hotkeys-linux".to_string())
            .spawn(move || {
                linux_hotkeys::run_loop(
                    shared_cfg,
                    paused,
                    stopped,
                    failed_actions,
                    reload_gen,
                    cfg_gen,
                    tx,
                );
            });
    }
    let _ = tx;
    (rx, handle)
}

#[cfg(target_os = "linux")]
mod linux_hotkeys {
    use super::{ALL_HOTKEY_ACTIONS, GlobalHotkeyAction, GlobalHotkeysConfig, HotkeyBinding};
    use parking_lot::Mutex;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{ConnectionExt, GrabMode, ModMask};
    use x11rb::rust_connection::RustConnection;

    const MOD_CTRL: u16 = 0x0004; // ModMask::CONTROL
    const MOD_ALT: u16 = 0x0008; // ModMask::M1
    const MOD_SHIFT: u16 = 0x0001; // ModMask::SHIFT
    const MOD_CAPS: u16 = 0x0002; // ModMask::LOCK
    const MOD_NUM: u16 = 0x0010; // ModMask::M2

    pub fn vk_to_x11_keysym(vk: u32) -> Option<u32> {
        Some(match vk {
            0x09 => 0xFF09, // Tab
            0x0D => 0xFF0D, // Return
            0x13 => 0xFF13, // Pause
            0x20 => 0x0020, // space
            0x21 => 0xFF55, // Page_Up
            0x22 => 0xFF56, // Page_Down
            0x23 => 0xFF57, // End
            0x24 => 0xFF50, // Home
            0x25 => 0xFF51, // Left
            0x26 => 0xFF52, // Up
            0x27 => 0xFF53, // Right
            0x28 => 0xFF54, // Down
            0x2D => 0xFF63, // Insert
            0x2E => 0xFFFF, // Delete
            0x30..=0x39 => vk,
            0x41..=0x5A => vk + 0x20, // ASCII lowercase keysym
            0x60..=0x69 => 0xFFB0 + (vk - 0x60), // KP_0..KP_9
            0x6A => 0xFFAA, // KP_Multiply
            0x6B => 0xFFAB, // KP_Add
            0x6D => 0xFFAD, // KP_Subtract
            0x6E => 0xFFAE, // KP_Decimal
            0x6F => 0xFFAF, // KP_Divide
            0x70..=0x87 => 0xFFBE + (vk - 0x70), // F1..F24
            0xAD => 0x1008_FF12, // XF86AudioMute
            0xAE => 0x1008_FF11, // XF86AudioLowerVolume
            0xAF => 0x1008_FF13, // XF86AudioRaiseVolume
            0xB0 => 0x1008_FF17, // XF86AudioNext
            0xB1 => 0x1008_FF16, // XF86AudioPrev
            0xB2 => 0x1008_FF15, // XF86AudioStop
            0xB3 => 0x1008_FF14, // XF86AudioPlay
            0xBA => 0x003B,      // semicolon
            0xBB => 0x003D,      // equal
            0xBC => 0x002C,      // comma
            0xBD => 0x002D,      // minus
            0xBE => 0x002E,      // period
            0xBF => 0x002F,      // slash
            0xC0 => 0x0060,      // grave
            0xDB => 0x005B,      // bracketleft
            0xDC => 0x005C,      // backslash
            0xDD => 0x005D,      // bracketright
            0xDE => 0x0027,      // apostrophe
            _ => return None,
        })
    }

    pub fn action_id(action: GlobalHotkeyAction) -> &'static str {
        match action {
            GlobalHotkeyAction::PlayPause => "play_pause",
            GlobalHotkeyAction::NextTrack => "next_track",
            GlobalHotkeyAction::PrevTrack => "prev_track",
            GlobalHotkeyAction::ToggleGameMode => "toggle_game_mode",
            GlobalHotkeyAction::LikeCurrentTrack => "like_track",
            GlobalHotkeyAction::VolumeUp => "volume_up",
            GlobalHotkeyAction::VolumeDown => "volume_down",
            GlobalHotkeyAction::ToggleWidgetsGhost => "toggle_widgets_ghost",
            GlobalHotkeyAction::ToggleMiniPlayer => "toggle_mini_player",
            GlobalHotkeyAction::CycleEqPreset => "cycle_eq_preset",
            GlobalHotkeyAction::MuteToggle => "mute_toggle",
            GlobalHotkeyAction::SeekForward => "seek_forward",
            GlobalHotkeyAction::SeekBackward => "seek_backward",
        }
    }

    pub fn action_from_id(id: &str) -> Option<GlobalHotkeyAction> {
        match id {
            "play_pause" => Some(GlobalHotkeyAction::PlayPause),
            "next_track" => Some(GlobalHotkeyAction::NextTrack),
            "prev_track" => Some(GlobalHotkeyAction::PrevTrack),
            "toggle_game_mode" => Some(GlobalHotkeyAction::ToggleGameMode),
            "like_track" => Some(GlobalHotkeyAction::LikeCurrentTrack),
            "volume_up" => Some(GlobalHotkeyAction::VolumeUp),
            "volume_down" => Some(GlobalHotkeyAction::VolumeDown),
            "toggle_widgets_ghost" => Some(GlobalHotkeyAction::ToggleWidgetsGhost),
            "toggle_mini_player" => Some(GlobalHotkeyAction::ToggleMiniPlayer),
            "cycle_eq_preset" => Some(GlobalHotkeyAction::CycleEqPreset),
            "mute_toggle" => Some(GlobalHotkeyAction::MuteToggle),
            "seek_forward" => Some(GlobalHotkeyAction::SeekForward),
            "seek_backward" => Some(GlobalHotkeyAction::SeekBackward),
            _ => None,
        }
    }

    fn action_description(action: GlobalHotkeyAction) -> &'static str {
        match action {
            GlobalHotkeyAction::PlayPause => "Play / Pause",
            GlobalHotkeyAction::NextTrack => "Next Track",
            GlobalHotkeyAction::PrevTrack => "Previous Track",
            GlobalHotkeyAction::ToggleGameMode => "Toggle Game Mode",
            GlobalHotkeyAction::LikeCurrentTrack => "Like Current Track",
            GlobalHotkeyAction::VolumeUp => "Volume Up",
            GlobalHotkeyAction::VolumeDown => "Volume Down",
            GlobalHotkeyAction::ToggleWidgetsGhost => "Toggle Widgets Ghost Mode",
            GlobalHotkeyAction::ToggleMiniPlayer => "Toggle Mini-Player",
            GlobalHotkeyAction::CycleEqPreset => "Cycle EQ Preset",
            GlobalHotkeyAction::MuteToggle => "Mute / Unmute",
            GlobalHotkeyAction::SeekForward => "Seek Forward +10s",
            GlobalHotkeyAction::SeekBackward => "Seek Backward -10s",
        }
    }

    fn vk_to_xkb_key_name(vk: u32) -> Option<String> {
        let name = match vk {
            0x09 => "Tab",
            0x0D => "Return",
            0x13 => "Pause",
            0x20 => "space",
            0x21 => "Page_Up",
            0x22 => "Page_Down",
            0x23 => "End",
            0x24 => "Home",
            0x25 => "Left",
            0x26 => "Up",
            0x27 => "Right",
            0x28 => "Down",
            0x2D => "Insert",
            0x2E => "Delete",
            0x30..=0x39 => return Some((vk as u8 as char).to_string()),
            0x41..=0x5A => return Some(((vk + 0x20) as u8 as char).to_string()),
            0x60..=0x69 => return Some(format!("KP_{}", vk - 0x60)),
            0x6A => "KP_Multiply",
            0x6B => "KP_Add",
            0x6D => "KP_Subtract",
            0x6E => "KP_Decimal",
            0x6F => "KP_Divide",
            0x70..=0x87 => return Some(format!("F{}", vk - 0x70 + 1)),
            0xAD => "XF86AudioMute",
            0xAE => "XF86AudioLowerVolume",
            0xAF => "XF86AudioRaiseVolume",
            0xB0 => "XF86AudioNext",
            0xB1 => "XF86AudioPrev",
            0xB2 => "XF86AudioStop",
            0xB3 => "XF86AudioPlay",
            0xBA => "semicolon",
            0xBB => "equal",
            0xBC => "comma",
            0xBD => "minus",
            0xBE => "period",
            0xBF => "slash",
            0xC0 => "grave",
            0xDB => "bracketleft",
            0xDC => "backslash",
            0xDD => "bracketright",
            0xDE => "apostrophe",
            _ => return None,
        };
        Some(name.to_string())
    }

    pub fn binding_to_portal_trigger(bind: HotkeyBinding) -> Option<String> {
        if !bind.is_assigned() || !bind.is_safe_global() {
            return None;
        }
        let key = vk_to_xkb_key_name(bind.vk)?;
        let mut parts = Vec::with_capacity(4);
        if bind.ctrl {
            parts.push("CTRL".to_string());
        }
        if bind.alt {
            parts.push("ALT".to_string());
        }
        if bind.shift {
            parts.push("SHIFT".to_string());
        }
        parts.push(key);
        Some(parts.join("+"))
    }

    enum PortalOutcome {
        Closed,
        Unavailable,
    }

    fn run_wayland_portal_loop(
        shared_cfg: &Arc<Mutex<GlobalHotkeysConfig>>,
        paused: &Arc<AtomicBool>,
        stopped: &Arc<AtomicBool>,
        failed_actions: &Arc<Mutex<Vec<GlobalHotkeyAction>>>,
        cfg_gen: &Arc<AtomicU32>,
        tx: &mpsc::Sender<GlobalHotkeyAction>,
    ) -> PortalOutcome {
        use futures_util::StreamExt;
        use std::sync::atomic::AtomicU64;
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

        const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
        const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
        const GS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
        const REQ_IFACE: &str = "org.freedesktop.portal.Request";
        const SESS_IFACE: &str = "org.freedesktop.portal.Session";

        static REQ_SEQ: AtomicU64 = AtomicU64::new(1);

        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return PortalOutcome::Unavailable;
        };

        rt.block_on(async {
            let Ok(Ok(conn)) =
                tokio::time::timeout(Duration::from_secs(2), zbus::Connection::session()).await
            else {
                return PortalOutcome::Unavailable;
            };

            // Query Properties.Get directly so D-Bus activates org.freedesktop.portal.Desktop
            // if it is activatable instead of falsely failing a NameHasOwner check.
            let has_gs_iface = tokio::time::timeout(
                Duration::from_millis(2000),
                conn.call_method(
                    Some(PORTAL_BUS),
                    PORTAL_PATH,
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &(GS_IFACE, "version"),
                ),
            )
            .await
            .is_ok_and(|r| r.is_ok());
            if !has_gs_iface {
                return PortalOutcome::Unavailable;
            }

            let Some(unique) = conn.unique_name().map(|u| u.to_string()) else {
                return PortalOutcome::Unavailable;
            };
            let sender = unique.trim_start_matches(':').replace('.', "_");

            let Ok(act_rule) = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(GS_IFACE)
                .and_then(|b| b.member("Activated"))
                .and_then(|b| b.path(PORTAL_PATH))
                .map(|b| b.build())
            else {
                return PortalOutcome::Unavailable;
            };
            let Ok(mut act_stream) =
                zbus::MessageStream::for_match_rule(act_rule, &conn, Some(32)).await
            else {
                return PortalOutcome::Unavailable;
            };

            let mut active_session: Option<OwnedObjectPath> = None;
            let mut last_cfg_gen = u32::MAX;

            loop {
                if stopped.load(Ordering::Acquire) {
                    if let Some(s) = active_session.take() {
                        let _ = conn
                            .call_method(
                                Some(PORTAL_BUS),
                                s.as_str(),
                                Some(SESS_IFACE),
                                "Close",
                                &(),
                            )
                            .await;
                    }
                    return PortalOutcome::Closed;
                }
                let cur_gen = cfg_gen.load(Ordering::Acquire);
                if cur_gen != last_cfg_gen {
                    last_cfg_gen = cur_gen;
                    if let Some(old_sess) = active_session.take() {
                        let _ = conn
                            .call_method(
                                Some(PORTAL_BUS),
                                old_sess.as_str(),
                                Some(SESS_IFACE),
                                "Close",
                                &(),
                            )
                            .await;
                    }

                    let cfg = shared_cfg.lock().clone();
                    let mut requested: Vec<(GlobalHotkeyAction, String)> = Vec::new();
                    let mut unmappable: Vec<GlobalHotkeyAction> = Vec::new();
                    for &action in ALL_HOTKEY_ACTIONS {
                        if !cfg.is_action_enabled(action) {
                            continue;
                        }
                        let bind = cfg.binding(action);
                        if !bind.is_safe_global() {
                            continue;
                        }
                        if let Some(trigger) = binding_to_portal_trigger(bind) {
                            requested.push((action, trigger));
                        } else {
                            unmappable.push(action);
                        }
                    }

                    if requested.is_empty() {
                        *failed_actions.lock() = unmappable;
                    } else {
                        let seq = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
                        let req_token = format!("rustsound_gs_req_{}_{seq}", std::process::id());
                        let sess_token = format!("rustsound_gs_sess_{}_{seq}", std::process::id());
                        let req_path = format!(
                            "/org/freedesktop/portal/desktop/request/{sender}/{req_token}"
                        );
                        let Ok(req_rule) = zbus::MatchRule::builder()
                            .msg_type(zbus::message::Type::Signal)
                            .interface(REQ_IFACE)
                            .and_then(|b| b.member("Response"))
                            .and_then(|b| b.path(req_path.as_str()))
                            .map(|b| b.build())
                        else {
                            return PortalOutcome::Unavailable;
                        };
                        let Ok(mut resp_stream) =
                            zbus::MessageStream::for_match_rule(req_rule, &conn, Some(4)).await
                        else {
                            return PortalOutcome::Unavailable;
                        };
                        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
                        opts.insert("handle_token", Value::from(req_token.as_str()));
                        opts.insert("session_handle_token", Value::from(sess_token.as_str()));
                        let create_ok = tokio::time::timeout(
                            Duration::from_secs(3),
                            conn.call_method(
                                Some(PORTAL_BUS),
                                PORTAL_PATH,
                                Some(GS_IFACE),
                                "CreateSession",
                                &(opts,),
                            ),
                        )
                        .await
                        .is_ok_and(|r| r.is_ok());
                        if !create_ok {
                            return PortalOutcome::Unavailable;
                        }
                        let sess_path = match tokio::time::timeout(
                            Duration::from_secs(5),
                            resp_stream.next(),
                        )
                        .await
                        {
                            Ok(Some(Ok(msg))) => {
                                let Ok((code, results)): Result<
                                    (u32, HashMap<String, OwnedValue>),
                                    _,
                                > = msg.body().deserialize()
                                else {
                                    return PortalOutcome::Unavailable;
                                };
                                if code != 0 {
                                    tracing::info!(
                                        "GlobalShortcuts CreateSession denied/failed (code={code})"
                                    );
                                    return PortalOutcome::Unavailable;
                                }
                                let extracted = results.get("session_handle").and_then(|v| {
                                    <&str>::try_from(v)
                                        .ok()
                                        .and_then(|s| OwnedObjectPath::try_from(s).ok())
                                        .or_else(|| {
                                            <&zbus::zvariant::ObjectPath<'_>>::try_from(v)
                                                .ok()
                                                .and_then(|p| {
                                                    OwnedObjectPath::try_from(p.as_str()).ok()
                                                })
                                        })
                                });
                                let Some(p) = extracted else {
                                    return PortalOutcome::Unavailable;
                                };
                                p
                            }
                            _ => return PortalOutcome::Unavailable,
                        };
                        drop(resp_stream);

                        // Bind requested shortcuts inside the newly opened portal session.
                        let bseq = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
                        let bind_token = format!("rustsound_gs_bind_{}_{bseq}", std::process::id());
                        let bind_path = format!(
                            "/org/freedesktop/portal/desktop/request/{sender}/{bind_token}"
                        );
                        let Ok(bind_rule) = zbus::MatchRule::builder()
                            .msg_type(zbus::message::Type::Signal)
                            .interface(REQ_IFACE)
                            .and_then(|b| b.member("Response"))
                            .and_then(|b| b.path(bind_path.as_str()))
                            .map(|b| b.build())
                        else {
                            let _ = conn
                                .call_method(
                                    Some(PORTAL_BUS),
                                    sess_path.as_str(),
                                    Some(SESS_IFACE),
                                    "Close",
                                    &(),
                                )
                                .await;
                            return PortalOutcome::Unavailable;
                        };
                        let Ok(mut bind_stream) =
                            zbus::MessageStream::for_match_rule(bind_rule, &conn, Some(4)).await
                        else {
                            let _ = conn
                                .call_method(
                                    Some(PORTAL_BUS),
                                    sess_path.as_str(),
                                    Some(SESS_IFACE),
                                    "Close",
                                    &(),
                                )
                                .await;
                            return PortalOutcome::Unavailable;
                        };

                        let shortcuts: Vec<(&str, HashMap<&str, Value<'_>>)> = requested
                            .iter()
                            .map(|(act, trigger)| {
                                let mut props: HashMap<&str, Value<'_>> = HashMap::new();
                                props.insert(
                                    "description",
                                    Value::from(action_description(*act)),
                                );
                                props.insert(
                                    "preferred_trigger",
                                    Value::from(trigger.as_str()),
                                );
                                (action_id(*act), props)
                            })
                            .collect();
                        let mut bind_opts: HashMap<&str, Value<'_>> = HashMap::new();
                        bind_opts.insert("handle_token", Value::from(bind_token.as_str()));

                        let bind_call_ok = tokio::time::timeout(
                            Duration::from_secs(3),
                            conn.call_method(
                                Some(PORTAL_BUS),
                                PORTAL_PATH,
                                Some(GS_IFACE),
                                "BindShortcuts",
                                &(sess_path.clone(), shortcuts, "", bind_opts),
                            ),
                        )
                        .await
                        .is_ok_and(|r| r.is_ok());
                        if !bind_call_ok {
                            let _ = conn
                                .call_method(
                                    Some(PORTAL_BUS),
                                    sess_path.as_str(),
                                    Some(SESS_IFACE),
                                    "Close",
                                    &(),
                                )
                                .await;
                            return PortalOutcome::Unavailable;
                        }

                        match tokio::time::timeout(Duration::from_secs(60), bind_stream.next())
                            .await
                        {
                            Ok(Some(Ok(msg))) => {
                                let Ok((code, _results)): Result<
                                    (u32, HashMap<String, OwnedValue>),
                                    _,
                                > = msg.body().deserialize()
                                else {
                                    let _ = conn
                                        .call_method(
                                            Some(PORTAL_BUS),
                                            sess_path.as_str(),
                                            Some(SESS_IFACE),
                                            "Close",
                                            &(),
                                        )
                                        .await;
                                    return PortalOutcome::Unavailable;
                                };
                                if code != 0 {
                                    tracing::info!(
                                        "GlobalShortcuts BindShortcuts denied/cancelled (code={code})"
                                    );
                                    let _ = conn
                                        .call_method(
                                            Some(PORTAL_BUS),
                                            sess_path.as_str(),
                                            Some(SESS_IFACE),
                                            "Close",
                                            &(),
                                        )
                                        .await;
                                    return PortalOutcome::Unavailable;
                                }
                                active_session = Some(sess_path);
                                *failed_actions.lock() = unmappable;
                                tracing::info!(
                                    "Wayland GlobalShortcuts portal active ({} bindings)",
                                    requested.len()
                                );
                            }
                            _ => {
                                let _ = conn
                                    .call_method(
                                        Some(PORTAL_BUS),
                                        sess_path.as_str(),
                                        Some(SESS_IFACE),
                                        "Close",
                                        &(),
                                    )
                                    .await;
                                return PortalOutcome::Unavailable;
                            }
                        }
                    }
                }

                tokio::select! {
                    maybe_msg = act_stream.next() => {
                        let Some(Ok(msg)) = maybe_msg else {
                            break;
                        };
                        if paused.load(Ordering::Acquire) {
                            continue;
                        }
                        if let Ok((sess, shortcut_id, _ts, _opts)) = msg.body().deserialize::<(
                            OwnedObjectPath,
                            String,
                            u64,
                            HashMap<String, OwnedValue>,
                        )>()
                            && active_session.as_ref() == Some(&sess)
                            && let Some(action) = action_from_id(&shortcut_id)
                            && tx.send(action).is_err()
                        {
                            if let Some(s) = active_session.take() {
                                let _ = conn
                                    .call_method(
                                        Some(PORTAL_BUS),
                                        s.as_str(),
                                        Some(SESS_IFACE),
                                        "Close",
                                        &(),
                                    )
                                    .await;
                            }
                            return PortalOutcome::Closed;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(120)) => {}
                }
            }

            if let Some(s) = active_session.take() {
                let _ = conn
                    .call_method(
                        Some(PORTAL_BUS),
                        s.as_str(),
                        Some(SESS_IFACE),
                        "Close",
                        &(),
                    )
                    .await;
            }
            PortalOutcome::Unavailable
        })
    }

    pub fn run_loop(
        shared_cfg: Arc<Mutex<GlobalHotkeysConfig>>,
        paused: Arc<AtomicBool>,
        stopped: Arc<AtomicBool>,
        failed_actions: Arc<Mutex<Vec<GlobalHotkeyAction>>>,
        reload_gen: Arc<AtomicU32>,
        cfg_gen: Arc<AtomicU32>,
        tx: mpsc::Sender<GlobalHotkeyAction>,
    ) {
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let has_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        if has_wayland {
            match run_wayland_portal_loop(
                &shared_cfg,
                &paused,
                &stopped,
                &failed_actions,
                &cfg_gen,
                &tx,
            ) {
                PortalOutcome::Closed => return,
                PortalOutcome::Unavailable => {
                    if !has_display {
                        tracing::info!("Wayland GlobalShortcuts portal unavailable and no X11 DISPLAY; global hotkeys rely on MPRIS2/compositor binds");
                        let cfg = shared_cfg.lock().clone();
                        let active_failed: Vec<_> = ALL_HOTKEY_ACTIONS
                            .iter()
                            .copied()
                            .filter(|&a| cfg.is_action_enabled(a) && cfg.binding(a).is_safe_global())
                            .collect();
                        *failed_actions.lock() = active_failed;
                        return;
                    }
                    tracing::warn!("Wayland GlobalShortcuts portal unavailable or denied; falling back to X11 GrabKey (active for focused XWayland windows)");
                }
            }
        }
        let Ok((conn, screen_num)) = RustConnection::connect(None) else {
            return;
        };
        let Some(root) = conn.setup().roots.get(screen_num).map(|s| s.root) else {
            return;
        };
        let keymap = build_keysym_map(&conn);

        let mut grabbed: HashMap<(u8, u16), GlobalHotkeyAction> = HashMap::new();
        let mut last_gen = u32::MAX;

        loop {
            if stopped.load(Ordering::Acquire) {
                for &(kc, mods) in grabbed.keys() {
                    for extra in [0u16, MOD_CAPS, MOD_NUM, MOD_CAPS | MOD_NUM] {
                        let _ = conn.ungrab_key(kc, root, ModMask::from(mods | extra));
                    }
                }
                let _ = conn.flush();
                return;
            }
            let cur_gen = reload_gen.load(Ordering::Acquire);
            if cur_gen != last_gen {
                last_gen = cur_gen;
                // Ungrab previous keys
                for &(kc, mods) in grabbed.keys() {
                    for extra in [0u16, MOD_CAPS, MOD_NUM, MOD_CAPS | MOD_NUM] {
                        let _ = conn.ungrab_key(kc, root, ModMask::from(mods | extra));
                    }
                }
                grabbed.clear();
                let mut failed = Vec::new();
                if !paused.load(Ordering::Acquire) {
                    let cfg = shared_cfg.lock().clone();
                    for &action in ALL_HOTKEY_ACTIONS {
                        if !cfg.is_action_enabled(action) {
                            continue;
                        }
                        let bind = cfg.binding(action);
                        if !bind.is_safe_global() {
                            continue;
                        }
                        let Some(keysym) = vk_to_x11_keysym(bind.vk) else {
                            failed.push(action);
                            continue;
                        };
                        let Some(&kc) = keymap.get(&keysym) else {
                            failed.push(action);
                            continue;
                        };
                        let mods = binding_mods(bind);
                        let mut ok = true;
                        for extra in [0u16, MOD_CAPS, MOD_NUM, MOD_CAPS | MOD_NUM] {
                            let grabbed_ok = conn
                                .grab_key(
                                    false,
                                    root,
                                    ModMask::from(mods | extra),
                                    kc,
                                    GrabMode::ASYNC,
                                    GrabMode::ASYNC,
                                )
                                .ok()
                                .is_some_and(|cookie| cookie.check().is_ok());
                            if !grabbed_ok {
                                ok = false;
                            }
                        }
                        if ok {
                            grabbed.insert((kc, mods), action);
                        } else {
                            failed.push(action);
                        }
                    }
                }
                let _ = conn.flush();
                *failed_actions.lock() = failed;
            }

            loop {
                match conn.poll_for_event() {
                    Ok(Some(Event::KeyPress(ev))) => {
                        if !paused.load(Ordering::Acquire) {
                            let state_bits = u16::from(ev.state);
                            let clean_mods = state_bits & (MOD_CTRL | MOD_ALT | MOD_SHIFT);
                            if let Some(&action) = grabbed.get(&(ev.detail, clean_mods))
                                && tx.send(action).is_err()
                            {
                                return;
                            }
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => return,
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn binding_mods(bind: HotkeyBinding) -> u16 {
        let mut m = 0u16;
        if bind.ctrl {
            m |= MOD_CTRL;
        }
        if bind.alt {
            m |= MOD_ALT;
        }
        if bind.shift {
            m |= MOD_SHIFT;
        }
        m
    }

    fn build_keysym_map(conn: &RustConnection) -> HashMap<u32, u8> {
        let min_kc = conn.setup().min_keycode;
        let max_kc = conn.setup().max_keycode;
        let count = max_kc.saturating_sub(min_kc).saturating_add(1);
        let mut map = HashMap::new();
        let Some(reply) = conn
            .get_keyboard_mapping(min_kc, count)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return map;
        };
        let per = reply.keysyms_per_keycode as usize;
        if per == 0 {
            return map;
        }
        for (i, chunk) in reply.keysyms.chunks(per).enumerate() {
            let kc = min_kc.saturating_add(i as u8);
            for &sym in chunk.iter().take(2) {
                if sym != 0 {
                    map.entry(sym).or_insert(kc);
                }
            }
        }
        map
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn foreground_fullscreen_and_battery_saver_never_throttle_active_audio() {
        let mut controller = super::GameModeController::new(super::GameModeConfig::default());
        controller.auto_fullscreen_detected = true;
        assert!(controller.should_lower_process_priority(false));
        assert!(!controller.should_lower_process_priority(true));
        controller.auto_fullscreen_detected = false;
        controller.on_battery_detected = true;
        assert!(controller.should_lower_process_priority(false));
        assert!(!controller.should_lower_process_priority(true));
    }

    use super::*;

    #[test]
    fn hotkey_binding_labels_and_safety() {
        assert_eq!(HotkeyBinding::unassigned().label(), "—");
        assert!(!HotkeyBinding::unassigned().is_safe_global());

        let media = HotkeyBinding::new(true, false, false, false, 0xB3);
        assert_eq!(media.label(), "MediaPlayPause");
        assert!(media.is_safe_global());

        let fn_key = HotkeyBinding::new(true, false, false, false, 0x77);
        assert_eq!(fn_key.label(), "F8");
        assert!(fn_key.is_safe_global());

        let bare_letter = HotkeyBinding::new(true, false, false, false, 0x4E);
        assert_eq!(bare_letter.label(), "N");
        assert!(!bare_letter.is_safe_global());

        let combo = HotkeyBinding::new(true, true, true, false, 0x27);
        assert_eq!(combo.label(), "Ctrl+Alt+Right");
        assert!(combo.is_safe_global());
    }

    #[test]
    fn legacy_hotkeys_json_deserializes_with_new_defaults() {
        let legacy = r#"{
            "media_keys_enabled": true,
            "alt_l_like": true,
            "alt_arrows_volume": true,
            "ctrl_shift_g_game_mode": false,
            "play_pause_bind": {"enabled": true, "ctrl": true, "alt": true, "shift": false, "vk": 80}
        }"#;
        let cfg: GlobalHotkeysConfig = serde_json::from_str(legacy).expect("legacy json");
        assert_eq!(cfg.play_pause_bind.label(), "Ctrl+Alt+P");
        assert_eq!(cfg.volume_up_bind.label(), "Alt+Up");
        assert_eq!(cfg.volume_down_bind.label(), "Alt+Down");
        assert!(!cfg.mute_bind.is_assigned());
        assert!(!cfg.is_action_enabled(GlobalHotkeyAction::ToggleGameMode));
    }

    #[test]
    fn duplicate_detection_and_vk_roundtrip() {
        let mut cfg = GlobalHotkeysConfig::default();
        let dup = cfg.find_duplicate(GlobalHotkeyAction::NextTrack, cfg.play_pause_bind);
        assert_eq!(dup, Some(GlobalHotkeyAction::PlayPause));

        let custom = HotkeyBinding::new(true, true, false, true, 0x78); // Ctrl+Shift+F9
        cfg.set_binding(GlobalHotkeyAction::MuteToggle, custom);
        assert!(cfg.is_action_enabled(GlobalHotkeyAction::MuteToggle));
        assert_eq!(
            cfg.find_duplicate(GlobalHotkeyAction::MuteToggle, custom),
            None
        );

        for key in [
            egui::Key::A,
            egui::Key::Z,
            egui::Key::Num0,
            egui::Key::Num9,
            egui::Key::F1,
            egui::Key::F12,
            egui::Key::Space,
            egui::Key::ArrowRight,
        ] {
            let vk = egui_key_to_vk(key).expect("vk");
            assert_eq!(vk_to_egui_key(vk), Some(key));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_keysym_mapping_covers_media_and_common_keys() {
        use super::linux_hotkeys::{
            action_from_id, action_id, binding_to_portal_trigger, vk_to_x11_keysym,
        };
        assert_eq!(vk_to_x11_keysym(0xB3), Some(0x1008_FF14)); // Play/Pause
        assert_eq!(vk_to_x11_keysym(0xB0), Some(0x1008_FF17)); // Next
        assert_eq!(vk_to_x11_keysym(0xB1), Some(0x1008_FF16)); // Prev
        assert_eq!(vk_to_x11_keysym(0x41), Some(0x61)); // A -> 'a'
        assert_eq!(vk_to_x11_keysym(0x20), Some(0x20)); // Space
        assert_eq!(vk_to_x11_keysym(0x70), Some(0xFFBE)); // F1
        assert_eq!(vk_to_x11_keysym(0x00), None);

        for &act in ALL_HOTKEY_ACTIONS {
            assert_eq!(action_from_id(action_id(act)), Some(act));
        }
        assert_eq!(
            binding_to_portal_trigger(HotkeyBinding::new(true, true, true, false, 0x50)),
            Some("CTRL+ALT+p".to_string())
        );
        assert_eq!(
            binding_to_portal_trigger(HotkeyBinding::new(true, false, false, false, 0xB3)),
            Some("XF86AudioPlay".to_string())
        );
        assert_eq!(
            binding_to_portal_trigger(HotkeyBinding::new(true, false, false, false, 0x4E)),
            None
        );
    }
}
