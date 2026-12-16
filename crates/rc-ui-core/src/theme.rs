use anyhow::{Context, Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FontPreset {
    /// Inter (4 веса — максимально близок к Söhne на сайте SoundCloud)
    #[default]
    Inter,
    /// Manrope (мягкий современный геометрический гротеск)
    Manrope,
    /// Onest (чистый скандинавский гротеск с эталонной кириллицей)
    Onest,
    /// Пользовательский .TTF / .OTF с диска
    CustomTtf,
    SegoeUi,
    Bahnschrift,
    Calibri,
    Consolas,
}

impl FontPreset {
    pub fn is_available(self) -> bool {
        true
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Inter => "Inter (SoundCloud)",
            Self::Manrope => "Manrope",
            Self::Onest => "Onest",
            Self::CustomTtf => "Свой TTF",
            Self::SegoeUi => "Segoe UI",
            Self::Bahnschrift => "Bahnschrift",
            Self::Calibri => "Calibri",
            Self::Consolas => "Consolas",
        }
    }
}

/// Главный переключатель режима дизайна (2 крупные карточки в Настройках).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum UiMode {
    /// Карточка 1 (по умолчанию): 1-в-1 монохромный сайт soundcloud.com (#121212 / #303030 / #FFF).
    #[default]
    SoundCloudClassic,
    /// Карточка 2: премиальный Apple Music / Arc Obsidian Glass с живой студией редактирования.
    CustomGlassStudio,
}

/// Палитра внутри классического режима SoundCloud (Карточка 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ClassicVariant {
    /// Актуальная тёмная тема soundcloud.com (по умолчанию на сайте: #121212 + #303030 + #FFF).
    #[default]
    Dark,
    /// Светлая тема soundcloud.com (#FFFFFF + #F3F3F3 + #121212).
    Light,
}

/// Тип системной прозрачности окна Windows DWM во 2-м режиме.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DwmBackdrop {
    Acrylic,
    Mica,
    Transparent,
    Solid,
}

impl DwmBackdrop {
    pub fn title(self) -> &'static str {
        match self {
            Self::Acrylic => "Acrylic",
            Self::Mica => "Mica",
            Self::Transparent => "Стекло",
            Self::Solid => "Плотный",
        }
    }
}

/// Плотность и стиль карточек треков во 2-м режиме.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CardDensity {
    Grid,
    WideWave,
    CompactRows,
}

impl CardDensity {
    pub fn title(self) -> &'static str {
        match self {
            Self::Grid => "Плитка",
            Self::WideWave => "Волны",
            Self::CompactRows => "Список",
        }
    }
}

/// Стиль отрисовки звуковой волны.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaveStyle {
    ClassicBars,
    MirroredBars,
    NeonCurve,
    LiveFftSpectrum,
}

impl WaveStyle {
    pub fn title(self) -> &'static str {
        match self {
            Self::ClassicBars => "SoundCloud",
            Self::MirroredBars => "Зеркальная",
            Self::NeonCurve => "Линия",
            Self::LiveFftSpectrum => "FFT Спектр",
        }
    }
}

/// Положение навигационного дока во 2-м режиме.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockPos {
    Left,
    IconsOnlyLeft,
    Right,
    Top,
    Bottom,
}

impl DockPos {
    pub fn title(self) -> &'static str {
        match self {
            Self::Left => "Слева",
            Self::IconsOnlyLeft => "Иконки",
            Self::Right => "Справа",
            Self::Top => "Сверху",
            Self::Bottom => "Снизу",
        }
    }
}

/// Стиль и положение плеера во 2-м режиме.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerStyle {
    FloatingIsland,
    FullBottomBar,
    CornerCapsule,
    TopBar,
}

impl PlayerStyle {
    pub fn title(self) -> &'static str {
        match self {
            Self::FloatingIsland => "Остров",
            Self::FullBottomBar => "Полоса",
            Self::CornerCapsule => "Капсула",
            Self::TopBar => "Сверху",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HomeSection {
    ShelvesAndCharts,
    StreamPreview,
    LikesQuickRow,
    OfflineReady,
}

impl HomeSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::ShelvesAndCharts => "Подборки и тренды",
            Self::StreamPreview => "Свежее из подписок",
            Self::LikesQuickRow => "Недавние лайки",
            Self::OfflineReady => "Оффлайн на ПК",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WidgetVisibility {
    pub show_waveform_comments: bool,
    pub show_right_sidebar: bool,
    pub show_live_spectrum_bg: bool,
    pub show_track_stats: bool,
    pub show_genre_badges: bool,
    pub show_ambient_glow: bool,
    pub show_net_status_pill: bool,
}

impl Default for WidgetVisibility {
    fn default() -> Self {
        Self {
            show_waveform_comments: true,
            show_right_sidebar: true,
            show_live_spectrum_bg: false,
            show_track_stats: true,
            show_genre_badges: true,
            show_ambient_glow: false,
            show_net_status_pill: true,
        }
    }
}

/// Полная сериализуемая конфигурация 2-го режима (`Obsidian / Apple / Arc Glass Studio`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomStudioConfig {
    pub preset_name: String,
    pub dynamic_album_accent: bool,
    pub accent_color: [u8; 4],
    pub secondary_accent: [u8; 4],
    pub bg_tint: [u8; 4],
    pub card_tint: [u8; 4],
    pub text_primary: [u8; 4],
    pub text_secondary: [u8; 4],
    pub blur_strength: f32,
    pub panel_opacity: f32,
    pub border_opacity: f32,
    pub frost_grain: f32,
    pub glow_intensity: f32,
    pub animation_speed: f32,
    pub dwm_backdrop: DwmBackdrop,
    pub custom_wallpaper: Option<String>,
    pub card_rounding: f32,
    pub button_rounding: f32,
    pub panel_gap: f32,
    pub card_density: CardDensity,
    #[serde(default)]
    pub font_preset: FontPreset,
    pub font_scale: f32,
    pub custom_font_path: Option<String>,
    pub wave_style: WaveStyle,
    pub dock_position: DockPos,
    pub player_style: PlayerStyle,
    pub widgets: WidgetVisibility,
    pub section_order: Vec<HomeSection>,
    #[serde(default = "default_true_theme")]
    pub card_hover_lift: bool,
    #[serde(default = "default_true_theme")]
    pub rounded_artwork: bool,
    #[serde(default)]
    pub compact_player: bool,
    #[serde(default = "default_sidebar_w")]
    pub sidebar_width: f32,
    #[serde(default)]
    pub sidebar_inset: f32,
    #[serde(default = "default_sidebar_row_height")]
    pub sidebar_row_height: f32,
}

fn default_true_theme() -> bool {
    true
}

fn default_sidebar_row_height() -> f32 {
    36.0
}

fn default_sidebar_w() -> f32 {
    216.0
}

impl Default for CustomStudioConfig {
    fn default() -> Self {
        Self::preset_obsidian_arc()
    }
}

impl CustomStudioConfig {
    /// Флагманский спокойный пресет в духе Apple Music / Arc Glass (без кислотности).
    pub fn preset_obsidian_arc() -> Self {
        Self {
            preset_name: "Obsidian Glass".to_string(),
            dynamic_album_accent: false,
            accent_color: [255, 255, 255, 255],
            secondary_accent: [120, 145, 210, 255],
            bg_tint: [22, 23, 25, 245],
            card_tint: [36, 37, 39, 225],
            text_primary: [248, 248, 250, 255],
            text_secondary: [152, 156, 168, 255],
            blur_strength: 0.35,
            panel_opacity: 0.94,
            border_opacity: 0.08,
            frost_grain: 0.0,
            glow_intensity: 0.0,
            animation_speed: 1.0,
            dwm_backdrop: DwmBackdrop::Solid,
            custom_wallpaper: None,
            card_rounding: 8.0,
            button_rounding: 8.0,
            panel_gap: 16.0,
            card_density: CardDensity::Grid,
            font_preset: FontPreset::Inter,
            font_scale: 1.0,
            custom_font_path: None,
            wave_style: WaveStyle::ClassicBars,
            dock_position: DockPos::Left,
            player_style: PlayerStyle::FullBottomBar,
            widgets: WidgetVisibility::default(),
            section_order: vec![
                HomeSection::ShelvesAndCharts,
                HomeSection::StreamPreview,
                HomeSection::LikesQuickRow,
                HomeSection::OfflineReady,
            ],
            card_hover_lift: false,
            rounded_artwork: true,
            compact_player: false,
            sidebar_width: 216.0,
            sidebar_inset: 0.0,
            sidebar_row_height: default_sidebar_row_height(),
        }
    }

    pub fn preset_vision_monochrome() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "Vision Monochrome".to_string();
        s.dynamic_album_accent = false;
        s.accent_color = [255, 255, 255, 255];
        s.secondary_accent = [180, 184, 196, 255];
        s.bg_tint = [14, 14, 16, 200];
        s.card_tint = [32, 33, 38, 130];
        s.panel_opacity = 0.50;
        s.border_opacity = 0.16;
        s.glow_intensity = 0.35;
        s.dwm_backdrop = DwmBackdrop::Mica;
        s.font_preset = FontPreset::Manrope;
        s.card_rounding = 18.0;
        s
    }

    pub fn preset_amoled_pure() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "AMOLED Pure".to_string();
        s.dynamic_album_accent = false;
        s.accent_color = [239, 104, 111, 255];
        s.secondary_accent = s.accent_color;
        s.bg_tint = [12, 12, 14, 255];
        s.card_tint = [24, 24, 28, 235];
        s.blur_strength = 0.45;
        s.panel_opacity = 0.90;
        s.glow_intensity = 0.28;
        s.dwm_backdrop = DwmBackdrop::Solid;
        s.card_rounding = 10.0;
        s.card_density = CardDensity::WideWave;
        s.player_style = PlayerStyle::FloatingIsland;
        s
    }

    pub fn update_amoled_palette(&mut self) {
        if self.preset_name != "AMOLED Pure" {
            return;
        }
        let current = Self::preset_amoled_pure();
        if matches!(self.accent_color, [255, 85, 0, 255] | [255, 0, 0, 255]) {
            self.accent_color = current.accent_color;
        }
        if self.secondary_accent == [255, 130, 60, 255] {
            self.secondary_accent = current.secondary_accent;
        }
        if self.bg_tint == [4, 4, 5, 255] {
            self.bg_tint = current.bg_tint;
        }
        if self.card_tint == [16, 16, 18, 235] {
            self.card_tint = current.card_tint;
        }
    }

    pub fn preset_midnight_frost() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "Midnight Frost".to_string();
        s.dynamic_album_accent = true;
        s.accent_color = [130, 178, 255, 255];
        s.secondary_accent = [165, 130, 255, 255];
        s.bg_tint = [9, 12, 20, 220];
        s.card_tint = [20, 25, 38, 148];
        s.blur_strength = 0.92;
        s.panel_opacity = 0.54;
        s.border_opacity = 0.15;
        s.glow_intensity = 0.72;
        s.font_preset = FontPreset::Onest;
        s.wave_style = WaveStyle::MirroredBars;
        s.dock_position = DockPos::IconsOnlyLeft;
        s
    }

    pub fn preset_carbon_matte() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "Carbon Matte".to_string();
        s.dynamic_album_accent = false;
        s.accent_color = [255, 255, 255, 255];
        s.secondary_accent = [255, 85, 0, 255];
        s.bg_tint = [12, 12, 14, 248];
        s.card_tint = [24, 24, 28, 224];
        s.blur_strength = 0.35;
        s.panel_opacity = 0.88;
        s.border_opacity = 0.14;
        s.glow_intensity = 0.18;
        s.dwm_backdrop = DwmBackdrop::Solid;
        s.card_rounding = 8.0;
        s.button_rounding = 6.0;
        s.player_style = PlayerStyle::FullBottomBar;
        s
    }

    pub fn preset_solar_ember() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "Solar Ember".to_string();
        s.dynamic_album_accent = false;
        s.accent_color = [255, 85, 0, 255];
        s.secondary_accent = [255, 160, 72, 255];
        s.bg_tint = [14, 10, 9, 236];
        s.card_tint = [28, 21, 19, 175];
        s.blur_strength = 0.78;
        s.panel_opacity = 0.68;
        s.glow_intensity = 0.65;
        s.wave_style = WaveStyle::ClassicBars;
        s.card_rounding = 16.0;
        s.player_style = PlayerStyle::FloatingIsland;
        s
    }

    pub fn preset_stealth_minimal() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "Stealth Minimal".to_string();
        s.dynamic_album_accent = false;
        s.accent_color = [235, 235, 240, 255];
        s.secondary_accent = [140, 142, 152, 255];
        s.bg_tint = [6, 6, 7, 252];
        s.card_tint = [16, 16, 18, 220];
        s.blur_strength = 0.20;
        s.panel_opacity = 0.92;
        s.border_opacity = 0.08;
        s.glow_intensity = 0.05;
        s.frost_grain = 0.0;
        s.dwm_backdrop = DwmBackdrop::Solid;
        s.card_rounding = 6.0;
        s.card_density = CardDensity::CompactRows;
        s.dock_position = DockPos::IconsOnlyLeft;
        s.compact_player = true;
        s
    }

    pub fn preset_liquid_quartz() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "Liquid Quartz".to_string();
        s.dynamic_album_accent = true;
        s.accent_color = [255, 255, 255, 255];
        s.secondary_accent = [200, 210, 230, 255];
        s.bg_tint = [16, 17, 22, 180];
        s.card_tint = [34, 36, 44, 128];
        s.blur_strength = 0.96;
        s.panel_opacity = 0.44;
        s.border_opacity = 0.24;
        s.frost_grain = 0.28;
        s.glow_intensity = 0.78;
        s.dwm_backdrop = DwmBackdrop::Acrylic;
        s.card_rounding = 20.0;
        s.button_rounding = 16.0;
        s.font_preset = FontPreset::Manrope;
        s.wave_style = WaveStyle::LiveFftSpectrum;
        s
    }

    pub fn preset_studio_orange_glass() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "SoundCloud Glass".to_string();
        s.dynamic_album_accent = false;
        s.accent_color = [255, 85, 0, 255];
        s.secondary_accent = [255, 255, 255, 255];
        s.bg_tint = [15, 15, 16, 222];
        s.card_tint = [28, 28, 31, 168];
        s.blur_strength = 0.72;
        s.panel_opacity = 0.66;
        s.border_opacity = 0.14;
        s.glow_intensity = 0.46;
        s.dwm_backdrop = DwmBackdrop::Mica;
        s.card_rounding = 14.0;
        s.card_density = CardDensity::WideWave;
        s.dock_position = DockPos::Top;
        s.player_style = PlayerStyle::FloatingIsland;
        s
    }

    pub fn preset_cyber_slate() -> Self {
        let mut s = Self::preset_obsidian_arc();
        s.preset_name = "Cyber Slate".to_string();
        s.dynamic_album_accent = false;
        s.accent_color = [255, 102, 0, 255];
        s.secondary_accent = [220, 224, 232, 255];
        s.bg_tint = [13, 15, 19, 236];
        s.card_tint = [23, 26, 33, 185];
        s.blur_strength = 0.60;
        s.panel_opacity = 0.74;
        s.border_opacity = 0.18;
        s.glow_intensity = 0.40;
        s.font_preset = FontPreset::Onest;
        s.wave_style = WaveStyle::NeonCurve;
        s.dock_position = DockPos::Right;
        s.player_style = PlayerStyle::CornerCapsule;
        s
    }

    pub fn all_builtin_presets() -> Vec<Self> {
        vec![
            Self::preset_obsidian_arc(),
            Self::preset_vision_monochrome(),
            Self::preset_amoled_pure(),
            Self::preset_studio_orange_glass(),
            Self::preset_carbon_matte(),
            Self::preset_solar_ember(),
            Self::preset_liquid_quartz(),
            Self::preset_stealth_minimal(),
            Self::preset_cyber_slate(),
            Self::preset_midnight_frost(),
        ]
    }

    pub fn export_share_code(&self) -> Result<String> {
        let json = serde_json::to_vec(self)?;
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&json)?;
        let compressed = enc.finish()?;
        Ok(format!("RC1:{}", URL_SAFE_NO_PAD.encode(compressed)))
    }

    pub fn import_share_code(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        let mut cfg: Self = if let Some(b64) = trimmed.strip_prefix("RC1:") {
            let compressed = URL_SAFE_NO_PAD
                .decode(b64.trim())
                .context("Некорректный формат кода темы RC1")?;
            let mut dec = ZlibDecoder::new(&compressed[..]);
            let mut json = Vec::new();
            dec.read_to_end(&mut json)
                .context("Не удалось распаковать код темы RC1")?;
            serde_json::from_slice(&json).context("Повреждённая структура темы RC1")?
        } else {
            serde_json::from_str(trimmed)
                .map_err(|e| anyhow!("Ожидался код RC1:... или JSON темы ({e})"))?
        };
        cfg.sanitize();
        Ok(cfg)
    }

    pub fn sanitize(&mut self) {
        let finite_or = |v: f32, def: f32, lo: f32, hi: f32| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.blur_strength = finite_or(self.blur_strength, 0.72, 0.0, 1.0);
        self.panel_opacity = finite_or(self.panel_opacity, 0.72, 0.05, 1.0);
        self.border_opacity = finite_or(self.border_opacity, 0.18, 0.0, 0.6);
        self.frost_grain = finite_or(self.frost_grain, 0.06, 0.0, 0.5);
        self.glow_intensity = finite_or(self.glow_intensity, 0.45, 0.0, 1.0);
        self.card_rounding = finite_or(self.card_rounding, 14.0, 0.0, 28.0);
        self.button_rounding = finite_or(self.button_rounding, 10.0, 0.0, 24.0);
        self.panel_gap = finite_or(self.panel_gap, 14.0, 4.0, 26.0);
        self.animation_speed = finite_or(self.animation_speed, 1.0, 0.3, 2.5);
        self.font_scale = finite_or(self.font_scale, 1.0, 0.88, 1.22);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiThemeState {
    pub mode: UiMode,
    pub classic_variant: ClassicVariant,
    pub studio: CustomStudioConfig,
    pub saved_presets: Vec<CustomStudioConfig>,
}

impl Default for UiThemeState {
    fn default() -> Self {
        Self {
            mode: UiMode::SoundCloudClassic,
            classic_variant: ClassicVariant::Dark,
            studio: CustomStudioConfig::preset_obsidian_arc(),
            saved_presets: CustomStudioConfig::all_builtin_presets(),
        }
    }
}

/// Извлекает сочный доминантный цвет из обложки трека (для Hero-баннера SoundCloud и Dynamic Accent).
pub fn extract_dominant_accent(rgba: &[u8]) -> Option<[u8; 4]> {
    if rgba.len() < 16 {
        return None;
    }
    let mut buckets = [(0u64, 0u64, 0u64, 0u64); 12];
    let step = (rgba.len() / 4 / 1024).max(1) * 4;

    let mut i = 0;
    while i + 3 < rgba.len() {
        let r = rgba[i] as f32 / 255.0;
        let g = rgba[i + 1] as f32 / 255.0;
        let b = rgba[i + 2] as f32 / 255.0;
        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let delta = max_c - min_c;
        let sat = if max_c > 0.01 { delta / max_c } else { 0.0 };

        if sat > 0.18 && max_c > 0.16 && max_c < 0.96 {
            let hue = if delta < 0.0001 {
                0.0
            } else if (max_c - r).abs() < 0.001 {
                60.0 * (((g - b) / delta).rem_euclid(6.0))
            } else if (max_c - g).abs() < 0.001 {
                60.0 * (((b - r) / delta) + 2.0)
            } else {
                60.0 * (((r - g) / delta) + 4.0)
            };
            let idx = ((hue / 30.0).floor() as usize).min(11);
            let w = ((sat * sat * max_c) * 100.0) as u64 + 1;
            buckets[idx].0 += w;
            buckets[idx].1 += (rgba[i] as u64) * w;
            buckets[idx].2 += (rgba[i + 1] as u64) * w;
            buckets[idx].3 += (rgba[i + 2] as u64) * w;
        }
        i += step;
    }

    let best = buckets.iter().max_by_key(|b| b.0)?;
    if best.0 == 0 {
        return None;
    }
    let mut r = (best.1 / best.0) as f32;
    let mut g = (best.2 / best.0) as f32;
    let mut b = (best.3 / best.0) as f32;

    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    if lum < 110.0 {
        let boost = (120.0 / lum.max(25.0)).min(2.1);
        r = (r * boost).min(255.0);
        g = (g * boost).min(255.0);
        b = (b * boost).min(255.0);
    }

    Some([r as u8, g as u8, b as u8, 255])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_share_code_roundtrip_preserves_settings() {
        let mut cfg = CustomStudioConfig::preset_midnight_frost();
        cfg.card_rounding = 20.5;
        cfg.dock_position = DockPos::Right;
        cfg.font_preset = FontPreset::Manrope;
        let code = cfg.export_share_code().expect("export must work");
        assert!(code.starts_with("RC1:"));
        let imported = CustomStudioConfig::import_share_code(&code).expect("import must work");
        assert_eq!(imported.preset_name, "Midnight Frost");
        assert!((imported.card_rounding - 20.5).abs() < 0.01);
        assert_eq!(imported.dock_position, DockPos::Right);
        assert_eq!(imported.font_preset, FontPreset::Manrope);
    }
}
