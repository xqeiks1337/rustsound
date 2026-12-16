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

    /// Call once per frame: throttles OS fullscreen check to every 2s, battery check to 10s, and syncs CPU priority.
    pub fn tick(&mut self, our_app_focused: bool) -> bool {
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
        let want_low_prio =
            (active || self.is_battery_saver_active()) && self.config.low_priority_eco_qos;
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
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    let mut state: i32 = 0;
    let hr = unsafe { SHQueryUserNotificationState(&mut state) };
    if hr == 0 {
        state == QUNS_RUNNING_D3D_FULL_SCREEN
            || state == QUNS_BUSY
            || state == QUNS_PRESENTATION_MODE
    } else {
        false
    }
}

#[cfg(not(target_os = "windows"))]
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

#[cfg(not(target_os = "windows"))]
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

const WM_RELOAD_HOTKEYS: u32 = 0x0400 + 77; // WM_USER + 77

pub struct GlobalHotkeysHandle {
    shared_cfg: Arc<Mutex<GlobalHotkeysConfig>>,
    paused: Arc<AtomicBool>,
    failed_actions: Arc<Mutex<Vec<GlobalHotkeyAction>>>,
    thread_id: Arc<AtomicU32>,
}

impl GlobalHotkeysHandle {
    fn notify_thread(&self) {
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
    let failed_actions = Arc::new(Mutex::new(Vec::new()));
    let thread_id = Arc::new(AtomicU32::new(0));
    let handle = GlobalHotkeysHandle {
        shared_cfg: shared_cfg.clone(),
        paused: paused.clone(),
        failed_actions: failed_actions.clone(),
        thread_id: thread_id.clone(),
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
    let _ = tx;
    (rx, handle)
}

#[cfg(test)]
mod tests {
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
        let dup = cfg.find_duplicate(
            GlobalHotkeyAction::NextTrack,
            cfg.play_pause_bind,
        );
        assert_eq!(dup, Some(GlobalHotkeyAction::PlayPause));

        let custom = HotkeyBinding::new(true, true, false, true, 0x78); // Ctrl+Shift+F9
        cfg.set_binding(GlobalHotkeyAction::MuteToggle, custom);
        assert!(cfg.is_action_enabled(GlobalHotkeyAction::MuteToggle));
        assert_eq!(cfg.find_duplicate(GlobalHotkeyAction::MuteToggle, custom), None);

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
}
