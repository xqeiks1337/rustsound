use gpui::{Rgba, WindowBackgroundAppearance, rgba};
use rc_ui_core::theme::{ClassicVariant, DwmBackdrop, UiMode, UiThemeState};

#[derive(Debug, Clone, Copy)]
pub struct GpuiPalette {
    pub bg: Rgba,
    pub sidebar_bg: Rgba,
    pub topbar_bg: Rgba,
    pub player_bg: Rgba,
    pub card: Rgba,
    pub card_hover: Rgba,
    pub surface: Rgba,
    pub border: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub accent: Rgba,
    pub accent_fg: Rgba,
    pub sc_orange: Rgba,
    pub ok_green: Rgba,
    pub warn_amber: Rgba,
    pub err_red: Rgba,
    pub card_rounding: f32,
    pub btn_rounding: f32,
}

#[inline]
pub fn rgba_u8(r: u8, g: u8, b: u8, a: u8) -> Rgba {
    let v = ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32);
    rgba(v)
}

#[inline]
pub fn rgba_arr(c: [u8; 4]) -> Rgba {
    rgba_u8(c[0], c[1], c[2], c[3])
}

#[inline]
pub fn contrast_fg(c: [u8; 4]) -> Rgba {
    let lum = 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32;
    if lum > 155.0 {
        rgba_u8(16, 17, 20, 255)
    } else {
        rgba_u8(255, 255, 255, 255)
    }
}

pub fn backdrop_appearance(
    theme: &UiThemeState,
    transparent_window: bool,
    safe_mode: bool,
) -> WindowBackgroundAppearance {
    if safe_mode {
        return WindowBackgroundAppearance::Opaque;
    }
    match theme.mode {
        UiMode::SoundCloudClassic => {
            if transparent_window {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Opaque
            }
        }
        UiMode::CustomGlassStudio => match theme.studio.dwm_backdrop {
            DwmBackdrop::Acrylic => WindowBackgroundAppearance::Blurred,
            DwmBackdrop::Mica => WindowBackgroundAppearance::MicaBackdrop,
            DwmBackdrop::Transparent => WindowBackgroundAppearance::Transparent,
            DwmBackdrop::Solid => WindowBackgroundAppearance::Opaque,
        },
    }
}

pub fn palette_from_theme(
    theme: &UiThemeState,
    dynamic_accent: Option<[u8; 4]>,
    transparent_window: bool,
    safe_mode: bool,
) -> GpuiPalette {
    let sc_orange = rgba_u8(255, 85, 0, 255);
    let ok_green = rgba_u8(52, 211, 153, 255);
    let warn_amber = rgba_u8(245, 180, 65, 255);
    let err_red = rgba_u8(248, 113, 113, 255);

    match theme.mode {
        UiMode::SoundCloudClassic => match theme.classic_variant {
            ClassicVariant::Dark => {
                let bg_a = if transparent_window && !safe_mode { 222 } else { 255 };
                GpuiPalette {
                    bg: rgba_u8(16, 16, 18, bg_a),
                    sidebar_bg: rgba_u8(13, 13, 15, bg_a),
                    topbar_bg: rgba_u8(18, 18, 21, bg_a),
                    player_bg: rgba_u8(20, 20, 23, 250),
                    card: rgba_u8(26, 26, 30, 240),
                    card_hover: rgba_u8(38, 38, 44, 245),
                    surface: rgba_u8(32, 32, 37, 245),
                    border: rgba_u8(255, 255, 255, 22),
                    text_primary: rgba_u8(255, 255, 255, 255),
                    text_secondary: rgba_u8(170, 174, 184, 255),
                    accent: rgba_u8(255, 255, 255, 255),
                    accent_fg: rgba_u8(16, 16, 18, 255),
                    sc_orange,
                    ok_green,
                    warn_amber,
                    err_red,
                    card_rounding: 8.0,
                    btn_rounding: 8.0,
                }
            }
            ClassicVariant::Light => GpuiPalette {
                bg: rgba_u8(250, 250, 252, 255),
                sidebar_bg: rgba_u8(243, 244, 247, 255),
                topbar_bg: rgba_u8(255, 255, 255, 255),
                player_bg: rgba_u8(246, 246, 249, 255),
                card: rgba_u8(255, 255, 255, 255),
                card_hover: rgba_u8(236, 238, 243, 255),
                surface: rgba_u8(238, 239, 243, 255),
                border: rgba_u8(18, 20, 26, 24),
                text_primary: rgba_u8(18, 18, 22, 255),
                text_secondary: rgba_u8(98, 102, 114, 255),
                accent: rgba_u8(18, 18, 22, 255),
                accent_fg: rgba_u8(255, 255, 255, 255),
                sc_orange,
                ok_green,
                warn_amber,
                err_red,
                card_rounding: 8.0,
                btn_rounding: 8.0,
            },
        },
        UiMode::CustomGlassStudio => {
            let s = &theme.studio;
            let acc = if s.dynamic_album_accent {
                dynamic_accent.unwrap_or(s.accent_color)
            } else {
                s.accent_color
            };
            let bg_alpha = if safe_mode || s.dwm_backdrop == DwmBackdrop::Solid {
                255
            } else {
                (s.panel_opacity.clamp(0.45, 0.96) * 245.0).round() as u8
            };
            let card_alpha = (s.panel_opacity.clamp(0.38, 0.95) * 225.0).round() as u8;
            let border_alpha = (s.border_opacity.clamp(0.06, 0.45) * 255.0).round() as u8;
            GpuiPalette {
                bg: rgba_u8(s.bg_tint[0], s.bg_tint[1], s.bg_tint[2], bg_alpha),
                sidebar_bg: rgba_u8(
                    s.bg_tint[0].saturating_sub(4),
                    s.bg_tint[1].saturating_sub(4),
                    s.bg_tint[2].saturating_sub(4),
                    bg_alpha.saturating_add(8),
                ),
                topbar_bg: rgba_u8(s.bg_tint[0], s.bg_tint[1], s.bg_tint[2], bg_alpha.saturating_add(12)),
                player_bg: rgba_u8(s.card_tint[0], s.card_tint[1], s.card_tint[2], 238),
                card: rgba_u8(s.card_tint[0], s.card_tint[1], s.card_tint[2], card_alpha),
                card_hover: rgba_u8(
                    s.card_tint[0].saturating_add(16),
                    s.card_tint[1].saturating_add(16),
                    s.card_tint[2].saturating_add(20),
                    card_alpha.saturating_add(20),
                ),
                surface: rgba_u8(
                    s.card_tint[0].saturating_add(8),
                    s.card_tint[1].saturating_add(8),
                    s.card_tint[2].saturating_add(12),
                    220,
                ),
                border: rgba_u8(255, 255, 255, border_alpha),
                text_primary: rgba_arr(s.text_primary),
                text_secondary: rgba_arr(s.text_secondary),
                accent: rgba_arr(acc),
                accent_fg: contrast_fg(acc),
                sc_orange,
                ok_green,
                warn_amber,
                err_red,
                card_rounding: s.card_rounding.clamp(4.0, 24.0),
                btn_rounding: s.button_rounding.clamp(4.0, 20.0),
            }
        }
    }
}
