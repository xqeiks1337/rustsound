use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::icons::{Icon, draw_brand_logo, draw_icon};
use crate::kit::lerp_color;
use crate::state::PerformanceProfile;
use crate::theme::{ClassicVariant, DwmBackdrop, SC_ORANGE, UiMode, UiThemeState, c32_with_alpha};
use egui::{
    Align, Align2, Color32, Context, CornerRadius, CursorIcon, Frame, Key, Layout, Margin, Pos2,
    Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::time::Instant;

// Calibrated Precision Tooling palette (from design-craft OKLCH tokens)
const CANVAS: Color32 = Color32::from_rgb(14, 17, 21);
const SURFACE: Color32 = Color32::from_rgb(21, 25, 29);
const RAISED: Color32 = Color32::from_rgb(30, 34, 38);
const BORDER_HAIR: Color32 = Color32::from_rgb(41, 45, 50);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(52, 56, 62);
const TEXT_PRI: Color32 = Color32::from_rgb(231, 234, 237);
const TEXT_SEC: Color32 = Color32::from_rgb(177, 181, 187);
const TEXT_MUTED: Color32 = Color32::from_rgb(143, 147, 153);

// Per-profile refined accents (low-glare, high-legibility on dark surface)
const ACCENT_CLASSIC: Color32 = Color32::from_rgb(252, 89, 20);
const ACCENT_LITE: Color32 = Color32::from_rgb(91, 158, 255);
const ACCENT_ULTRA: Color32 = Color32::from_rgb(78, 194, 134);

// Unified corner radius scale
const R_XS: u8 = 3;
const R_SM: u8 = 6;
const R_MD: u8 = 10;
const R_LG: u8 = 14;

pub fn profile_accent(p: PerformanceProfile) -> Color32 {
    match p {
        PerformanceProfile::Classic => ACCENT_CLASSIC,
        PerformanceProfile::Lite => ACCENT_LITE,
        PerformanceProfile::UltraLite => ACCENT_ULTRA,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    Welcome,
    Profile,
    Design,
}

pub struct OnboardingState {
    pub step: OnboardingStep,
    pub started_at: Option<Instant>,
    pub step_changed_at: Instant,
    pub selected_profile: PerformanceProfile,
    pub recommended_profile: PerformanceProfile,
    pub ram_gb: u64,
    pub selected_mode: UiMode,
    pub selected_classic_variant: ClassicVariant,
    pub selected_preset_idx: usize,
}

impl OnboardingState {
    pub fn new(initial_profile: PerformanceProfile) -> Self {
        let ram_gb = detect_system_ram_gb();
        let recommended = if ram_gb > 0 && ram_gb <= 4 {
            PerformanceProfile::UltraLite
        } else if ram_gb > 0 && ram_gb <= 8 {
            PerformanceProfile::Lite
        } else {
            PerformanceProfile::Classic
        };
        let chosen = if initial_profile != PerformanceProfile::Classic {
            initial_profile
        } else {
            recommended
        };
        Self {
            step: OnboardingStep::Welcome,
            started_at: None,
            step_changed_at: Instant::now(),
            selected_profile: chosen,
            recommended_profile: recommended,
            ram_gb,
            selected_mode: UiMode::SoundCloudClassic,
            selected_classic_variant: ClassicVariant::Dark,
            selected_preset_idx: 0,
        }
    }

    pub fn reset(&mut self) {
        self.step = OnboardingStep::Welcome;
        self.started_at = Some(Instant::now());
        self.step_changed_at = Instant::now();
    }
}

pub fn detect_system_ram_gb() -> u64 {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            dw_length: u32,
            dw_memory_load: u32,
            ull_total_phys: u64,
            ull_avail_phys: u64,
            ull_total_page_file: u64,
            ull_avail_page_file: u64,
            ull_total_virtual: u64,
            ull_avail_virtual: u64,
            ull_avail_extended_virtual: u64,
        }
        unsafe extern "system" {
            fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        }
        let mut st = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
            dw_memory_load: 0,
            ull_total_phys: 0,
            ull_avail_phys: 0,
            ull_total_page_file: 0,
            ull_avail_page_file: 0,
            ull_total_virtual: 0,
            ull_avail_virtual: 0,
            ull_avail_extended_virtual: 0,
        };
        if unsafe { GlobalMemoryStatusEx(&mut st) } != 0 {
            return (st.ull_total_phys + (512 * 1024 * 1024)) / (1024 * 1024 * 1024);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:")
                    && let Some(kb) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                {
                    return (kb + 512 * 1024) / (1024 * 1024);
                }
            }
        }
    }
    0
}

pub enum OnboardingAction {
    None,
    Completed {
        profile: PerformanceProfile,
        mode: UiMode,
        classic_variant: ClassicVariant,
        preset_idx: usize,
    },
}

pub fn render_onboarding_screen(
    ui: &mut Ui,
    ctx: &Context,
    st: &mut OnboardingState,
    theme: &UiThemeState,
) -> OnboardingAction {
    if st.started_at.is_none() {
        let start = Instant::now();
        st.started_at = Some(start);
        st.step_changed_at = start;
    }
    let step_t = (st.step_changed_at.elapsed().as_secs_f32() / 0.36).clamp(0.0, 1.0);
    if step_t < 1.0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
    let ease = 1.0 - (1.0 - step_t).powi(3);

    // Keyboard navigation: Left/Right cycle cards, Enter advances, Escape steps back
    let (key_left, key_right, key_enter, key_esc) = ctx.input(|i| {
        (
            i.key_pressed(Key::ArrowLeft),
            i.key_pressed(Key::ArrowRight),
            i.key_pressed(Key::Enter),
            i.key_pressed(Key::Escape),
        )
    });
    match st.step {
        OnboardingStep::Welcome => {}
        OnboardingStep::Profile => {
            let profiles = [
                PerformanceProfile::Classic,
                PerformanceProfile::Lite,
                PerformanceProfile::UltraLite,
            ];
            let idx = profiles
                .iter()
                .position(|p| *p == st.selected_profile)
                .unwrap_or(0);
            if key_left {
                let next = profiles[(idx + profiles.len() - 1) % profiles.len()];
                st.selected_profile = next;
                if next.is_lite() {
                    st.selected_mode = UiMode::SoundCloudClassic;
                }
            } else if key_right {
                let next = profiles[(idx + 1) % profiles.len()];
                st.selected_profile = next;
                if next.is_lite() {
                    st.selected_mode = UiMode::SoundCloudClassic;
                }
            } else if key_esc {
                st.step = OnboardingStep::Welcome;
                st.step_changed_at = Instant::now();
            }
        }
        OnboardingStep::Design => {
            let idx = if st.selected_mode == UiMode::CustomGlassStudio {
                2usize
            } else if st.selected_classic_variant == ClassicVariant::Light {
                1
            } else {
                0
            };
            let set_design = |st: &mut OnboardingState, target: usize| match target {
                0 => {
                    st.selected_mode = UiMode::SoundCloudClassic;
                    st.selected_classic_variant = ClassicVariant::Dark;
                }
                1 => {
                    st.selected_mode = UiMode::SoundCloudClassic;
                    st.selected_classic_variant = ClassicVariant::Light;
                }
                _ => {
                    st.selected_mode = UiMode::CustomGlassStudio;
                }
            };
            if key_left {
                set_design(st, (idx + 2) % 3);
            } else if key_right {
                set_design(st, (idx + 1) % 3);
            } else if key_esc {
                st.step = OnboardingStep::Profile;
                st.step_changed_at = Instant::now();
            }
        }
    }

    let avail = ui.available_rect_before_wrap();

    // Subtle atmospheric ambient glow matching active step/profile/preset
    let ambient_accent = match st.step {
        OnboardingStep::Welcome => ACCENT_CLASSIC,
        OnboardingStep::Profile => profile_accent(st.selected_profile),
        OnboardingStep::Design => {
            if st.selected_mode == UiMode::CustomGlassStudio
                && let Some(pr) = theme.saved_presets.get(st.selected_preset_idx)
            {
                Color32::from_rgb(pr.accent_color[0], pr.accent_color[1], pr.accent_color[2])
            } else if st.selected_classic_variant == ClassicVariant::Light {
                Color32::from_rgb(198, 204, 218)
            } else {
                Color32::from_rgb(145, 154, 176)
            }
        }
    };
    let bg_p = ui.painter();
    bg_p.rect_filled(avail, 0.0, CANVAS);
    let glow_center = Pos2::new(avail.center().x, avail.top() + avail.height() * 0.14);
    for (r_frac, a) in [(0.56_f32, 6u8), (0.36, 10), (0.20, 14)] {
        bg_p.circle_filled(
            glow_center,
            avail.width().max(avail.height()) * r_frac,
            c32_with_alpha(ambient_accent, a),
        );
    }

    let mut action = OnboardingAction::None;

    ui.vertical_centered(|ui| {
        ui.add_space((avail.height() * 0.055).max(16.0));

        // Animated stepper with short labels
        draw_stepper(ui, st.step, ambient_accent);

        ui.add_space(22.0 + (1.0 - ease) * 14.0);

        match st.step {
            OnboardingStep::Welcome => {
                // Soft glow emblem around brand logo
                let logo_wrap = 112.0;
                let (lr_outer, _) = ui.allocate_exact_size(Vec2::splat(logo_wrap), Sense::hover());
                let c = lr_outer.center();
                ui.painter()
                    .circle_filled(c, 52.0 * (0.9 + 0.1 * ease), c32_with_alpha(SC_ORANGE, 18));
                ui.painter()
                    .circle_filled(c, 38.0 * (0.9 + 0.1 * ease), c32_with_alpha(SC_ORANGE, 24));
                let logo_rect = Rect::from_center_size(c, Vec2::splat(80.0 * (0.88 + 0.12 * ease)));
                draw_brand_logo(ctx, ui.painter(), logo_rect, Color32::WHITE);

                ui.add_space(18.0);
                ui.label(txt_bold(
                    loc("Welcome to Rustsound", "Добро пожаловать в Rustsound"),
                    32.0,
                    Color32::from_rgba_unmultiplied(TEXT_PRI.r(), TEXT_PRI.g(), TEXT_PRI.b(), (255.0 * ease) as u8),
                ));
                ui.add_space(8.0);
                ui.label(txt_reg(
                    if cfg!(target_os = "windows") {
                        loc(
                            "A fast native SoundCloud client for Windows — zero ads, built-in bypass.",
                            "Быстрый нативный клиент SoundCloud для Windows — без рекламы и с обходом.",
                        )
                    } else if cfg!(target_os = "linux") {
                        loc(
                            "A fast native SoundCloud client for Linux.",
                            "Быстрый нативный клиент SoundCloud для Linux.",
                        )
                    } else {
                        loc(
                            "A fast native SoundCloud client.",
                            "Быстрый нативный клиент SoundCloud.",
                        )
                    },
                    14.0,
                    TEXT_SEC,
                ));

                ui.add_space(18.0);
                // Feature trust pills
                ui.horizontal(|ui| {
                    let chips = [
                        (Icon::Sparkles, loc("Lossless DSP & EQ", "Эквалайзер и DSP")),
                        (Icon::Shield, loc("Smart Bypass", "Встроенный обход")),
                        (Icon::Palette, loc("10 Glass Themes", "10 тем оформления")),
                    ];
                    let total_w: f32 = chips
                        .iter()
                        .map(|(_, t)| {
                            ui.painter()
                                .layout_no_wrap((*t).to_string(), crate::fonts::font_medium(11.5), TEXT_SEC)
                                .size()
                                .x
                                + 39.0
                        })
                        .sum::<f32>()
                        + 16.0;
                    ui.add_space(((ui.available_width() - total_w) * 0.5).max(0.0));
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (ic, text) in chips {
                        feature_chip(ui, ic, text);
                    }
                });

                ui.add_space(28.0);
                if primary_cta_btn(
                    ui,
                    loc("Get Started  →", "Настроить  →"),
                    ACCENT_CLASSIC,
                    Vec2::new(224.0, 44.0),
                )
                .clicked()
                    || key_enter
                {
                    st.step = OnboardingStep::Profile;
                    st.step_changed_at = Instant::now();
                }

                ui.add_space(10.0);
                ui.label(txt_reg(
                    loc(
                        "Takes 10 seconds · You can change everything later in Settings",
                        "Займёт 10 секунд · Всё можно поменять позже в Настройках",
                    ),
                    11.5,
                    TEXT_MUTED,
                ));
            }

            OnboardingStep::Profile => {
                ui.label(txt_bold(
                    loc("Choose Performance Mode", "Выберите режим работы"),
                    27.0,
                    TEXT_PRI,
                ));
                ui.add_space(6.0);
                let ram_hint = if st.ram_gb > 0 {
                    format!(
                        "{}: {} ГБ RAM · {}",
                        loc("Detected on this PC", "Обнаружено на этом ПК"),
                        st.ram_gb,
                        loc("use ←/→ to switch", "стрелки ←/→ для выбора")
                    )
                } else {
                    loc(
                        "You can change this anytime in Settings · use ←/→ to switch",
                        "Режим можно сменить в Настройках · стрелки ←/→ для выбора",
                    )
                    .to_string()
                };
                ui.label(txt_reg(ram_hint, 12.5, TEXT_SEC));
                ui.add_space(22.0);

                let card_row_w = 876.0_f32.min(avail.width() - 48.0);
                let gap = 14.0;
                let card_w = ((card_row_w - gap * 2.0) / 3.0).max(200.0);

                let specs: [ProfileCardSpec<'_>; 3] = [
                    ProfileCardSpec {
                        id: "prof_classic",
                        profile: PerformanceProfile::Classic,
                        icon: Icon::Sparkles,
                        accent: ACCENT_CLASSIC,
                        title: "Classic",
                        subtitle: loc("Full visual craft", "Максимум графики"),
                        chips: &["60 FPS", "224 px", "32 tex"],
                        meters: [
                            (loc("Graphics", "Графика"), 1.0),
                            (loc("Smoothness", "Плавность"), 1.0),
                            (loc("RAM saving", "Экономия ОЗУ"), 0.45),
                        ],
                        bullets: &[
                            if cfg!(target_os = "windows") {
                                loc("DX12 Glass & DWM Acrylic", "DX12 стекло и DWM Acrylic")
                            } else {
                                loc("GPU Glass & blur effects", "GPU-стекло и размытие")
                            },
                            loc("Live wave & smooth motion", "Живая волна и анимации"),
                            loc("Covers up to 224 px cached", "Обложки до 224 px в кэше"),
                        ],
                    },
                    ProfileCardSpec {
                        id: "prof_lite",
                        profile: PerformanceProfile::Lite,
                        icon: Icon::Sliders,
                        accent: ACCENT_LITE,
                        title: "Lite",
                        subtitle: loc("Balanced for older PCs", "Для слабого ПК"),
                        chips: &["30 FPS", "160 px", "24 tex"],
                        meters: [
                            (loc("Graphics", "Графика"), 0.62),
                            (loc("Smoothness", "Плавность"), 0.68),
                            (loc("RAM saving", "Экономия ОЗУ"), 0.78),
                        ],
                        bullets: &[
                            loc("No heavy shaders or blur", "Без тяжёлых шейдеров и blur"),
                            loc("Sleeps quietly in tray", "Экономичный сон в трее"),
                            loc("Fast 160 px cover cache", "Быстрый кэш обложек 160 px"),
                        ],
                    },
                    ProfileCardSpec {
                        id: "prof_ultra",
                        profile: PerformanceProfile::UltraLite,
                        icon: Icon::HardDrive,
                        accent: ACCENT_ULTRA,
                        title: "Ultra-Lite",
                        subtitle: loc("Lowest memory footprint", "Минимум памяти и CPU"),
                        chips: &["20 FPS", "64 px", "16 tex"],
                        meters: [
                            (loc("Graphics", "Графика"), 0.30),
                            (loc("Smoothness", "Плавность"), 0.45),
                            (loc("RAM saving", "Экономия ОЗУ"), 1.0),
                        ],
                        bullets: &[
                            loc("Tiny 64 px covers, low RAM", "Обложки 64 px, минимум ОЗУ"),
                            loc("Flat clean My Wave card", "Плоская «Моя волна» без GPU"),
                            loc("Instant start, minimal CPU", "Мгновенный запуск, низкий CPU"),
                        ],
                    },
                ];

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let pad = ((ui.available_width() - (card_w * 3.0 + gap * 2.0)) * 0.5).max(0.0);
                    ui.add_space(pad);

                    for spec in specs {
                        let is_selected = st.selected_profile == spec.profile;
                        let is_rec = st.recommended_profile == spec.profile;
                        if profile_card(ui, card_w, &spec, st.ram_gb, is_selected, is_rec) {
                            st.selected_profile = spec.profile;
                            if spec.profile.is_lite() {
                                st.selected_mode = UiMode::SoundCloudClassic;
                            }
                        }
                    }
                });

                ui.add_space(26.0);
                ui.horizontal(|ui| {
                    let row_w = 374.0;
                    let pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                    ui.add_space(pad);
                    if secondary_btn(ui, loc("← Back", "← Назад"), Vec2::new(136.0, 42.0)).clicked()
                    {
                        st.step = OnboardingStep::Welcome;
                        st.step_changed_at = Instant::now();
                    }
                    ui.add_space(14.0);
                    if primary_cta_btn(
                        ui,
                        loc("Choose Style  →", "Выбрать дизайн  →"),
                        profile_accent(st.selected_profile),
                        Vec2::new(224.0, 42.0),
                    )
                    .clicked()
                        || key_enter
                    {
                        st.step = OnboardingStep::Design;
                        st.step_changed_at = Instant::now();
                    }
                });
            }

            OnboardingStep::Design => {
                ui.label(txt_bold(
                    loc("Pick Your Style", "Выберите дизайн"),
                    27.0,
                    TEXT_PRI,
                ));
                ui.add_space(6.0);
                ui.label(txt_reg(
                    if st.selected_profile.is_lite() {
                        loc(
                            "Lite / Ultra-Lite disables heavy GPU blur for max speed",
                            "В Lite / Ultra-Lite тяжёлый GPU-blur отключён для максимальной скорости",
                        )
                    } else {
                        loc(
                            "Classic SoundCloud look or Custom Glass Studio with 10 presets",
                            "Классический SoundCloud или Custom Glass Studio с 10 пресетами",
                        )
                    },
                    12.5,
                    TEXT_SEC,
                ));
                ui.add_space(20.0);

                let row_w = 780.0_f32.min(avail.width() - 48.0);
                let gap = 14.0;
                let card_w = (row_w - gap * 2.0) / 3.0;

                // Live preview colors for Custom Studio card follow the selected preset!
                let (studio_bg, studio_card, studio_accent, studio_name) = theme
                    .saved_presets
                    .get(st.selected_preset_idx)
                    .map(|pr| {
                        (
                            Color32::from_rgb(pr.bg_tint[0], pr.bg_tint[1], pr.bg_tint[2]),
                            Color32::from_rgb(pr.card_tint[0], pr.card_tint[1], pr.card_tint[2]),
                            Color32::from_rgb(
                                pr.accent_color[0],
                                pr.accent_color[1],
                                pr.accent_color[2],
                            ),
                            pr.preset_name.as_str(),
                        )
                    })
                    .unwrap_or((
                        Color32::from_rgb(18, 22, 34),
                        Color32::from_rgb(28, 34, 52),
                        Color32::from_rgb(130, 178, 255),
                        "Obsidian Glass",
                    ));

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                    ui.add_space(pad);

                    if design_card(
                        ui,
                        "des_sc_dark",
                        card_w,
                        "Classic Dark",
                        loc("Monochrome dark", "Тёмный монохром"),
                        Color32::from_rgb(16, 16, 18),
                        Color32::from_rgb(28, 28, 32),
                        Color32::from_rgb(235, 237, 240),
                        st.selected_mode == UiMode::SoundCloudClassic
                            && st.selected_classic_variant == ClassicVariant::Dark,
                    ) {
                        st.selected_mode = UiMode::SoundCloudClassic;
                        st.selected_classic_variant = ClassicVariant::Dark;
                    }
                    if design_card(
                        ui,
                        "des_sc_light",
                        card_w,
                        "Classic Light",
                        loc("Monochrome light", "Светлый монохром"),
                        Color32::from_rgb(244, 245, 248),
                        Color32::from_rgb(228, 230, 236),
                        Color32::from_rgb(20, 22, 26),
                        st.selected_mode == UiMode::SoundCloudClassic
                            && st.selected_classic_variant == ClassicVariant::Light,
                    ) {
                        st.selected_mode = UiMode::SoundCloudClassic;
                        st.selected_classic_variant = ClassicVariant::Light;
                    }
                    if design_card(
                        ui,
                        "des_glass",
                        card_w,
                        "Custom Studio",
                        if st.selected_profile.is_lite() {
                            loc("Matte glass preset", "Матовый пресет (без blur)")
                        } else {
                            studio_name
                        },
                        studio_bg,
                        studio_card,
                        studio_accent,
                        st.selected_mode == UiMode::CustomGlassStudio,
                    ) {
                        st.selected_mode = UiMode::CustomGlassStudio;
                    }
                });

                // All 10 Custom Studio presets with color swatches!
                if st.selected_mode == UiMode::CustomGlassStudio && !theme.saved_presets.is_empty()
                {
                    ui.add_space(16.0);
                    let presets_w = 780.0_f32.min(avail.width() - 48.0);
                    let cols = 5usize;
                    let p_gap = 8.0;
                    let pill_w = ((presets_w - p_gap * (cols as f32 - 1.0)) / cols as f32).max(116.0);

                    for chunk in theme.saved_presets.chunks(cols).enumerate() {
                        let (row_i, items) = chunk;
                        if row_i > 0 {
                            ui.add_space(8.0);
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = p_gap;
                            let row_actual_w =
                                items.len() as f32 * pill_w + (items.len().saturating_sub(1)) as f32 * p_gap;
                            let pad = ((ui.available_width() - row_actual_w) * 0.5).max(0.0);
                            ui.add_space(pad);

                            for (col_i, pr) in items.iter().enumerate() {
                                let idx = row_i * cols + col_i;
                                let active = st.selected_preset_idx == idx;
                                let sw_bg = Color32::from_rgb(pr.bg_tint[0], pr.bg_tint[1], pr.bg_tint[2]);
                                let sw_ac = Color32::from_rgb(
                                    pr.accent_color[0],
                                    pr.accent_color[1],
                                    pr.accent_color[2],
                                );
                                if preset_swatch_chip(ui, &pr.preset_name, sw_bg, sw_ac, pill_w, active) {
                                    st.selected_preset_idx = idx;
                                }
                            }
                        });
                    }
                } else {
                    ui.add_space(16.0);
                    ui.label(txt_reg(
                        loc(
                            "Tip: select Custom Studio to browse all 10 Glass presets with live preview",
                            "Совет: выберите Custom Studio, чтобы открыть все 10 пресетов с предпросмотром",
                        ),
                        11.5,
                        TEXT_MUTED,
                    ));
                }

                ui.add_space(24.0);
                ui.horizontal(|ui| {
                    let row_w = 374.0;
                    let pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                    ui.add_space(pad);
                    if secondary_btn(ui, loc("← Back", "← Назад"), Vec2::new(136.0, 42.0)).clicked()
                    {
                        st.step = OnboardingStep::Profile;
                        st.step_changed_at = Instant::now();
                    }
                    ui.add_space(14.0);
                    let cta_col = if st.selected_mode == UiMode::CustomGlassStudio {
                        if studio_accent.r() as u16 + studio_accent.g() as u16 + studio_accent.b() as u16 > 90 {
                            studio_accent
                        } else {
                            ACCENT_CLASSIC
                        }
                    } else {
                        ACCENT_CLASSIC
                    };
                    if primary_cta_btn(
                        ui,
                        loc("Launch Rustsound", "Запустить Rustsound"),
                        cta_col,
                        Vec2::new(224.0, 42.0),
                    )
                    .clicked()
                        || key_enter
                    {
                        action = OnboardingAction::Completed {
                            profile: st.selected_profile,
                            mode: st.selected_mode,
                            classic_variant: st.selected_classic_variant,
                            preset_idx: st.selected_preset_idx,
                        };
                    }
                });
            }
        }
    });

    action
}

pub fn apply_profile_to_theme(profile: PerformanceProfile, theme: &mut UiThemeState) {
    if profile.is_lite() {
        theme.studio.dwm_backdrop = DwmBackdrop::Solid;
        theme.studio.dynamic_album_accent = false;
    }
}

fn step_index(step: OnboardingStep) -> usize {
    match step {
        OnboardingStep::Welcome => 0,
        OnboardingStep::Profile => 1,
        OnboardingStep::Design => 2,
    }
}

fn draw_stepper(ui: &mut Ui, step: OnboardingStep, accent: Color32) {
    let cur = step_index(step);
    let labels = [
        loc("Welcome", "Старт"),
        loc("Performance", "Режим ПК"),
        loc("Style", "Дизайн"),
    ];
    let step_w = 104.0;
    let total_w = step_w * 3.0;
    ui.horizontal(|ui| {
        let pad = ((ui.available_width() - total_w) * 0.5).max(0.0);
        ui.add_space(pad);
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, label) in labels.iter().enumerate() {
            let active = i == cur;
            let done = i < cur;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(step_w, 28.0), Sense::hover());
            let bar_col = if active {
                accent
            } else if done {
                c32_with_alpha(accent, 145)
            } else {
                BORDER_SUBTLE
            };
            let bar_w = if active { 46.0 } else { 26.0 };
            let bar_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.top() + 5.0),
                Vec2::new(bar_w, 4.0),
            );
            ui.painter()
                .rect_filled(bar_rect, CornerRadius::same(R_XS), bar_col);
            let txt_col = if active {
                TEXT_PRI
            } else if done {
                TEXT_SEC
            } else {
                TEXT_MUTED
            };
            ui.painter().text(
                Pos2::new(rect.center().x, rect.top() + 20.0),
                Align2::CENTER_CENTER,
                *label,
                if active {
                    crate::fonts::font_semibold(11.0)
                } else {
                    crate::fonts::font_regular(11.0)
                },
                txt_col,
            );
        }
    });
}

fn feature_chip(ui: &mut Ui, icon: Icon, label: &str) {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), crate::fonts::font_medium(11.5), TEXT_SEC);
    let size = Vec2::new(galley.size().x + 39.0, 26.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(R_LG),
        SURFACE,
        Stroke::new(1.0, BORDER_HAIR),
        StrokeKind::Inside,
    );
    let icon_r = Rect::from_center_size(Pos2::new(rect.left() + 17.0, rect.center().y), Vec2::splat(13.0));
    draw_icon(ui.painter(), icon_r, icon, ACCENT_CLASSIC);
    ui.painter().galley(
        Pos2::new(rect.left() + 29.0, rect.center().y - galley.size().y * 0.5),
        galley,
        TEXT_SEC,
    );
}

struct ProfileCardSpec<'a> {
    id: &'a str,
    profile: PerformanceProfile,
    icon: Icon,
    accent: Color32,
    title: &'a str,
    subtitle: &'a str,
    chips: &'a [&'a str],
    meters: [(&'a str, f32); 3],
    bullets: &'a [&'a str],
}

fn profile_card(
    ui: &mut Ui,
    width: f32,
    spec: &ProfileCardSpec<'_>,
    ram_gb: u64,
    selected: bool,
    recommended: bool,
) -> bool {
    let height = 278.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hovered = resp.hovered();
    let ht = ui
        .ctx()
        .animate_bool_responsive(ui.make_persistent_id((spec.id, "hover")), hovered);
    let st = ui
        .ctx()
        .animate_bool_responsive(ui.make_persistent_id((spec.id, "sel")), selected);

    let p = ui.painter();
    let base_bg = lerp_color(SURFACE, RAISED, ht * 0.65);
    let bg = lerp_color(base_bg, spec.accent, st * 0.09);
    let stroke_col = if selected {
        spec.accent
    } else {
        lerp_color(BORDER_HAIR, BORDER_SUBTLE, ht)
    };
    let stroke_w = if selected { 1.6 } else { 1.0 };

    // Subtle soft glow behind selected card
    if st > 0.05 {
        p.rect_filled(
            rect.expand(3.0),
            CornerRadius::same(R_LG),
            c32_with_alpha(spec.accent, (24.0 * st) as u8),
        );
    }
    p.rect(
        rect,
        CornerRadius::same(R_LG),
        bg,
        Stroke::new(stroke_w, stroke_col),
        StrokeKind::Inside,
    );

    // Top subtle accent hairline on selected card
    if st > 0.05 {
        p.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left() + 16.0, rect.top() + 1.0),
                Pos2::new(rect.right() - 16.0, rect.top() + 2.5),
            ),
            CornerRadius::same(R_XS),
            c32_with_alpha(spec.accent, (180.0 * st) as u8),
        );
    }

    let inner = rect.shrink(16.0);
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(spec.id));
    content.set_clip_rect(ui.clip_rect().intersect(rect));
    content.vertical(|ui| {
        // Header: Icon badge + Recommended pill + Check circle
        ui.horizontal(|ui| {
            let (ir, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
            ui.painter().rect(
                ir,
                CornerRadius::same(R_MD),
                c32_with_alpha(spec.accent, if selected { 42 } else { 24 }),
                Stroke::new(1.0, c32_with_alpha(spec.accent, if selected { 120 } else { 52 })),
                StrokeKind::Inside,
            );
            draw_icon(ui.painter(), ir.shrink(8.0), spec.icon, spec.accent);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Selection check circle
                let (cr, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                if selected {
                    ui.painter().circle_filled(cr.center(), 10.0, spec.accent);
                    draw_icon(
                        ui.painter(),
                        cr.shrink(4.5),
                        Icon::Check,
                        best_fg(spec.accent),
                    );
                } else {
                    ui.painter()
                        .circle_stroke(cr.center(), 9.0, Stroke::new(1.2, BORDER_SUBTLE));
                }

                if recommended {
                    ui.add_space(6.0);
                    let badge_txt = if ram_gb > 0 {
                        format!("{} · {ram_gb} ГБ", loc("Your PC", "Ваш ПК"))
                    } else {
                        loc("Recommended", "Рекомендуем").to_string()
                    };
                    Frame::new()
                        .fill(c32_with_alpha(spec.accent, 28))
                        .stroke(Stroke::new(1.0, c32_with_alpha(spec.accent, 90)))
                        .corner_radius(CornerRadius::same(R_SM))
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(txt_semi(badge_txt, 10.0, TEXT_PRI));
                        });
                }
            });
        });

        ui.add_space(12.0);
        ui.label(txt_bold(spec.title, 19.0, TEXT_PRI));
        ui.add_space(2.0);
        ui.label(txt_reg(spec.subtitle, 12.0, if selected { TEXT_SEC } else { TEXT_MUTED }));

        ui.add_space(10.0);
        // Spec chips (real values from code)
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
            for chip in spec.chips {
                Frame::new()
                    .fill(RAISED)
                    .stroke(Stroke::new(1.0, BORDER_HAIR))
                    .corner_radius(CornerRadius::same(R_SM))
                    .inner_margin(Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        ui.label(txt_med(*chip, 10.5, TEXT_SEC));
                    });
            }
        });

        ui.add_space(12.0);
        // 3 compact hardware meter bars
        for (lbl, val) in spec.meters {
            ui.horizontal(|ui| {
                ui.set_height(14.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(86.0, 14.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(txt_reg(lbl, 10.5, TEXT_MUTED));
                    },
                );
                let bar_w = (ui.available_width() - 2.0).max(40.0);
                let (br, _) = ui.allocate_exact_size(Vec2::new(bar_w, 5.0), Sense::hover());
                ui.painter().rect_filled(br, CornerRadius::same(R_XS), RAISED);
                let fill_w = (br.width() * val.clamp(0.1, 1.0)).max(6.0);
                ui.painter().rect_filled(
                    Rect::from_min_size(br.min, Vec2::new(fill_w, br.height())),
                    CornerRadius::same(R_XS),
                    lerp_color(c32_with_alpha(spec.accent, 140), spec.accent, st),
                );
            });
            ui.add_space(3.0);
        }

        ui.add_space(8.0);
        let (dr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(dr, 0.0, BORDER_HAIR);
        ui.add_space(8.0);

        for b in spec.bullets {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                ui.painter().circle_filled(
                    dot_r.center(),
                    2.0,
                    c32_with_alpha(spec.accent, if selected { 230 } else { 150 }),
                );
                ui.label(txt_reg(*b, 11.5, TEXT_SEC));
            });
            ui.add_space(3.0);
        }
    });

    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[allow(clippy::too_many_arguments)]
fn design_card(
    ui: &mut Ui,
    id_salt: &str,
    width: f32,
    title: &str,
    subtitle: &str,
    preview_bg: Color32,
    preview_card: Color32,
    preview_accent: Color32,
    selected: bool,
) -> bool {
    let height = 174.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hovered = resp.hovered();
    let ht = ui
        .ctx()
        .animate_bool_responsive(ui.make_persistent_id((id_salt, "dh")), hovered);
    let st = ui
        .ctx()
        .animate_bool_responsive(ui.make_persistent_id((id_salt, "ds")), selected);
    let p = ui.painter();

    let bg = lerp_color(SURFACE, RAISED, (ht * 0.65).max(st * 0.55));
    let stroke_col = if selected {
        TEXT_PRI
    } else {
        lerp_color(BORDER_HAIR, BORDER_SUBTLE, ht)
    };
    p.rect(
        rect,
        CornerRadius::same(R_LG),
        bg,
        Stroke::new(if selected { 1.6 } else { 1.0 }, stroke_col),
        StrokeKind::Inside,
    );

    // Mini window mockup with sidebar + hero bar + track rows
    let preview = Rect::from_min_size(
        Pos2::new(rect.left() + 12.0, rect.top() + 12.0),
        Vec2::new(width - 24.0, 92.0),
    );
    p.rect(
        preview,
        CornerRadius::same(R_MD),
        preview_bg,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 55)),
        StrokeKind::Inside,
    );
    // Mini sidebar
    p.rect_filled(
        Rect::from_min_size(preview.min + Vec2::new(8.0, 10.0), Vec2::new(30.0, 72.0)),
        CornerRadius::same(R_SM),
        preview_card,
    );
    // Mini wave hero card
    let mini_hero = Rect::from_min_size(
        preview.min + Vec2::new(44.0, 10.0),
        Vec2::new((preview.width() - 52.0).max(40.0), 34.0),
    );
    p.rect_filled(mini_hero, CornerRadius::same(R_SM), lerp_color(preview_card, preview_accent, 0.22));
    p.rect_filled(
        Rect::from_min_size(mini_hero.min + Vec2::new(8.0, 12.0), Vec2::new(34.0, 8.0)),
        CornerRadius::same(R_XS),
        preview_accent,
    );
    // Mini wave bars on right side of hero
    for b in 0..7 {
        let bx = mini_hero.right() - 40.0 + b as f32 * 5.0;
        let bh = 6.0 + ((b as f32 * 1.3).sin().abs()) * 14.0;
        p.rect_filled(
            Rect::from_center_size(Pos2::new(bx, mini_hero.center().y), Vec2::new(2.5, bh)),
            CornerRadius::same(R_XS),
            c32_with_alpha(preview_accent, 190),
        );
    }
    // Mini shelf tiles
    let tile_w = ((preview.width() - 62.0) / 3.0).max(16.0);
    for t in 0..3 {
        p.rect_filled(
            Rect::from_min_size(
                preview.min + Vec2::new(44.0 + t as f32 * (tile_w + 5.0), 50.0),
                Vec2::new(tile_w, 32.0),
            ),
            CornerRadius::same(R_SM),
            preview_card,
        );
    }

    let text_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 14.0, preview.bottom() + 10.0),
        Pos2::new(rect.right() - 14.0, rect.bottom() - 10.0),
    );
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).id_salt(id_salt));
    content.set_clip_rect(ui.clip_rect().intersect(rect));
    content.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(txt_bold(title, 15.0, TEXT_PRI));
            if selected {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (cr, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    ui.painter().circle_filled(cr.center(), 9.0, TEXT_PRI);
                    draw_icon(ui.painter(), cr.shrink(4.0), Icon::Check, CANVAS);
                });
            }
        });
        ui.add_space(2.0);
        ui.add(egui::Label::new(txt_reg(subtitle, 12.0, TEXT_MUTED)).truncate());
    });
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn preset_swatch_chip(
    ui: &mut Ui,
    name: &str,
    bg_col: Color32,
    accent_col: Color32,
    width: f32,
    active: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    let fill = if active {
        lerp_color(RAISED, accent_col, 0.16)
    } else if hovered {
        RAISED
    } else {
        SURFACE
    };
    let stroke = if active {
        Stroke::new(1.5, accent_col)
    } else if hovered {
        Stroke::new(1.0, BORDER_SUBTLE)
    } else {
        Stroke::new(1.0, BORDER_HAIR)
    };
    p.rect(rect, CornerRadius::same(R_MD), fill, stroke, StrokeKind::Inside);

    // Circular swatch (outer bg ring + inner accent dot)
    let sw_c = Pos2::new(rect.left() + 15.0, rect.center().y);
    p.circle_filled(sw_c, 7.0, bg_col);
    p.circle_stroke(sw_c, 7.0, Stroke::new(1.0, BORDER_SUBTLE));
    p.circle_filled(sw_c, 4.0, accent_col);

    let text_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 28.0, rect.top()),
        Pos2::new(rect.right() - 8.0, rect.bottom()),
    );
    let mut txt_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_rect));
    txt_ui.set_clip_rect(ui.clip_rect().intersect(text_rect));
    txt_ui.horizontal_centered(|ui| {
        ui.add(
            egui::Label::new(txt_semi(
                name,
                11.0,
                if active { TEXT_PRI } else { TEXT_SEC },
            ))
            .truncate(),
        );
    });
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn best_fg(bg: Color32) -> Color32 {
    let ch = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let l = 0.2126 * ch(bg.r()) + 0.7152 * ch(bg.g()) + 0.0722 * ch(bg.b());
    if (l + 0.05) / 0.065 >= 1.05 / (l + 0.05) {
        Color32::from_rgb(17, 18, 20)
    } else {
        Color32::from_rgb(249, 250, 252)
    }
}

fn primary_cta_btn(ui: &mut Ui, label: &str, accent: Color32, size: Vec2) -> egui::Response {
    let fg = best_fg(accent);
    ui.add(
        egui::Button::new(txt_bold(label, 13.5, fg))
            .fill(accent)
            .corner_radius(CornerRadius::same(R_MD))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn secondary_btn(ui: &mut Ui, label: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(txt_semi(label, 13.0, TEXT_SEC))
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(R_MD))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}
