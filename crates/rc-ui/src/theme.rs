use egui::Color32;

pub use rc_ui_core::theme::*;

/// Настоящие цветовые токены, замеренные с живого `soundcloud.com` (2026 Dark / Light).
pub const SC_ORANGE: Color32 = Color32::from_rgb(255, 85, 0);
pub const SC_BG_DARK: Color32 = Color32::from_gray(16);
pub const SC_SURFACE_DARK: Color32 = Color32::from_gray(26);
pub const SC_HOVER_DARK: Color32 = Color32::from_gray(38);
pub const SC_TEXT_PRIMARY_DARK: Color32 = Color32::WHITE; // #FFFFFF
pub const SC_TEXT_SECONDARY_DARK: Color32 = Color32::from_gray(176);
pub const SC_LINK_DARK: Color32 = Color32::from_rgb(105, 159, 255); // #699FFF

pub fn rgba_to_c32(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

pub fn c32_with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}
