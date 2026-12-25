use crate::fonts::{txt_bold, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::icons::draw_brand_logo;
use crate::state::PerformanceProfile;
use crate::theme::{ClassicVariant, DwmBackdrop, SC_ORANGE, UiMode, UiThemeState};
use egui::{
    Align, Color32, Context, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use std::time::Instant;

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
                    && let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok())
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
    let step_t = (st.step_changed_at.elapsed().as_secs_f32() / 0.35).clamp(0.0, 1.0);
    if step_t < 1.0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
    let ease = 1.0 - (1.0 - step_t).powi(3);

    let avail = ui.available_rect_before_wrap();

    let mut action = OnboardingAction::None;

    ui.vertical_centered(|ui| {
        ui.add_space((avail.height() * 0.07).max(20.0));

        // Step indicator dots
        ui.horizontal(|ui| {
            let total_w = 104.0;
            let pad = ((ui.available_width() - total_w) * 0.5).max(0.0);
            ui.add_space(pad);
            for (i, s) in [
                OnboardingStep::Welcome,
                OnboardingStep::Profile,
                OnboardingStep::Design,
            ]
            .iter()
            .enumerate()
            {
                let active = *s == st.step;
                let w = if active { 32.0 } else { 14.0 };
                let (r, _) = ui.allocate_exact_size(Vec2::new(w, 6.0), Sense::hover());
                let col = if active {
                    SC_ORANGE
                } else if (i as u8) < step_index(st.step) {
                    Color32::from_rgba_unmultiplied(255, 85, 0, 130)
                } else {
                    Color32::from_rgb(52, 54, 62)
                };
                ui.painter().rect_filled(r, CornerRadius::same(3), col);
                ui.add_space(8.0);
            }
        });

        ui.add_space(26.0 + (1.0 - ease) * 16.0);

        match st.step {
            OnboardingStep::Welcome => {
                let logo_sz = 92.0 * (0.85 + 0.15 * ease);
                let (lr, _) = ui.allocate_exact_size(Vec2::splat(logo_sz), Sense::hover());
                draw_brand_logo(ctx, ui.painter(), lr, Color32::WHITE);

                ui.add_space(20.0);
                ui.label(txt_bold(
                    loc("Welcome to Rustsound", "Добро пожаловать в Rustsound"),
                    32.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * ease) as u8),
                ));
                ui.add_space(10.0);
                ui.label(txt_reg(
                    if cfg!(target_os = "windows") {
                        loc(
                            "A desktop SoundCloud player for Windows.",
                            "Плеер SoundCloud для Windows.",
                        )
                    } else if cfg!(target_os = "linux") {
                        loc(
                            "A desktop SoundCloud player for Linux.",
                            "Плеер SoundCloud для Linux.",
                        )
                    } else {
                        loc("A desktop SoundCloud player.", "Настольный плеер SoundCloud.")
                    },
                    14.5,
                    Color32::from_rgb(168, 174, 188),
                ));

                ui.add_space(28.0);
                if primary_cta_btn(
                    ui,
                    "onboard_start",
                    loc("Get Started  →", "Настроить  →"),
                    Vec2::new(220.0, 46.0),
                )
                .clicked()
                    || ctx.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    st.step = OnboardingStep::Profile;
                    st.step_changed_at = Instant::now();
                }
            }

            OnboardingStep::Profile => {
                ui.label(txt_bold(
                    loc("Choose Performance Mode", "Выберите режим работы"),
                    26.0,
                    Color32::WHITE,
                ));
                ui.add_space(6.0);
                let ram_hint = if st.ram_gb > 0 {
                    format!(
                        "{}: {} ГБ RAM",
                        loc("Detected on this PC", "Обнаружено на этом ПК"),
                        st.ram_gb
                    )
                } else {
                    loc(
                        "You can change this anytime in Settings",
                        "Режим можно сменить в любой момент в Настройках",
                    )
                    .to_string()
                };
                ui.label(txt_reg(ram_hint, 13.0, Color32::from_rgb(156, 162, 176)));
                ui.add_space(24.0);

                let card_row_w = 840.0_f32.min(avail.width() - 48.0);
                let gap = 14.0;
                let card_w = ((card_row_w - gap * 2.0) / 3.0).max(0.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let pad = ((ui.available_width() - (card_w * 3.0 + gap * 2.0)) * 0.5).max(0.0);
                    ui.add_space(pad);

                    if profile_card(
                        ui,
                        "prof_classic",
                        card_w,
                        "Classic",
                        loc("Full visual quality", "Максимум графики"),
                        &[
                            if cfg!(target_os = "windows") {
                                loc("• DX12 Glass & DWM Acrylic", "• DX12 стекло и DWM Acrylic")
                            } else {
                                loc("• GPU Glass & blur", "• GPU-стекло и размытие")
                            },
                            loc("• 60 FPS smooth animations", "• Плавные анимации 60 FPS"),
                            loc("• HD covers up to 640px", "• HD-обложки до 640px"),
                        ],
                        st.selected_profile == PerformanceProfile::Classic,
                        st.recommended_profile == PerformanceProfile::Classic,
                    ) {
                        st.selected_profile = PerformanceProfile::Classic;
                    }
                    if profile_card(
                        ui,
                        "prof_lite",
                        card_w,
                        "Lite",
                        loc("Best for weak PCs", "Для слабого ПК"),
                        &[
                            loc("• No heavy shaders / blur", "• Без тяжёлых шейдеров и blur"),
                            loc("• 30 FPS + sleep in tray", "• 30 FPS и сон в трее"),
                            loc("• Fast 160px cover cache", "• Быстрый кэш обложек 160px"),
                        ],
                        st.selected_profile == PerformanceProfile::Lite,
                        st.recommended_profile == PerformanceProfile::Lite,
                    ) {
                        st.selected_profile = PerformanceProfile::Lite;
                        st.selected_mode = UiMode::SoundCloudClassic;
                    }
                    if profile_card(
                        ui,
                        "prof_ultra",
                        card_w,
                        "Ultra-Lite",
                        loc("Lowest memory use", "Минимальный расход памяти"),
                        &[
                            loc("• 64px tiny covers", "• Обложки 64px, минимум ОЗУ"),
                            loc("• No visualizer / backdrop", "• Отключён фон и визуализация"),
                            loc("• Instant launch, low CPU", "• Мгновенный запуск, 20 FPS"),
                        ],
                        st.selected_profile == PerformanceProfile::UltraLite,
                        st.recommended_profile == PerformanceProfile::UltraLite,
                    ) {
                        st.selected_profile = PerformanceProfile::UltraLite;
                        st.selected_mode = UiMode::SoundCloudClassic;
                    }
                });

                ui.add_space(28.0);
                ui.horizontal(|ui| {
                    let row_w = 360.0;
                    let pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                    ui.add_space(pad);
                    if secondary_btn(ui, "onboard_back_1", loc("← Back", "← Назад"), Vec2::new(130.0, 42.0)).clicked() {
                        st.step = OnboardingStep::Welcome;
                        st.step_changed_at = Instant::now();
                    }
                    ui.add_space(14.0);
                    if primary_cta_btn(ui, "onboard_next_1", loc("Choose Design →", "Выбрать дизайн →"), Vec2::new(210.0, 42.0)).clicked()
                        || ctx.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        st.step = OnboardingStep::Design;
                        st.step_changed_at = Instant::now();
                    }
                });
            }

            OnboardingStep::Design => {
                ui.label(txt_bold(
                    loc("Pick Your Style", "Выберите дизайн"),
                    26.0,
                    Color32::WHITE,
                ));
                ui.add_space(6.0);
                ui.label(txt_reg(
                    if st.selected_profile.is_lite() {
                        loc(
                            "Lite/Ultra-Lite disables heavy GPU blur for max speed",
                            "В Lite / Ultra-Lite тяжёлый GPU-blur отключён для максимальной скорости",
                        )
                    } else {
                        loc(
                            "Classic SoundCloud look or Custom Glass Studio",
                            "Классический SoundCloud или Custom Glass Studio с пресетами",
                        )
                    },
                    13.0,
                    Color32::from_rgb(156, 162, 176),
                ));
                ui.add_space(22.0);

                let row_w = 720.0_f32.min(avail.width() - 48.0);
                let card_w = (row_w - 28.0) / 3.0;
                ui.horizontal(|ui| {
                    let pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                    ui.add_space(pad);

                    if design_card(
                        ui,
                        "des_sc_dark",
                        card_w,
                        "Classic Dark",
                        loc("Dark monochrome", "Тёмная монохромная тема"),
                        Color32::from_gray(18),
                        Color32::from_gray(230),
                        st.selected_mode == UiMode::SoundCloudClassic
                            && st.selected_classic_variant == ClassicVariant::Dark,
                    ) {
                        st.selected_mode = UiMode::SoundCloudClassic;
                        st.selected_classic_variant = ClassicVariant::Dark;
                    }
                    ui.add_space(14.0);
                    if design_card(
                        ui,
                        "des_sc_light",
                        card_w,
                        "Classic Light",
                        loc("Light monochrome", "Светлая монохромная тема"),
                        Color32::from_gray(242),
                        Color32::from_gray(20),
                        st.selected_mode == UiMode::SoundCloudClassic
                            && st.selected_classic_variant == ClassicVariant::Light,
                    ) {
                        st.selected_mode = UiMode::SoundCloudClassic;
                        st.selected_classic_variant = ClassicVariant::Light;
                    }
                    ui.add_space(14.0);
                    if design_card(
                        ui,
                        "des_glass",
                        card_w,
                        "Custom Studio",
                        if st.selected_profile.is_lite() {
                            loc("Matte presets (no blur)", "Матовые пресеты (без blur)")
                        } else {
                            if cfg!(target_os = "windows") {
                                loc("DX12 Glass + 10 presets", "DX12 стекло + 10 пресетов")
                            } else {
                                loc("GPU Glass + 10 presets", "GPU-стекло + 10 пресетов")
                            }
                        },
                        Color32::from_rgb(24, 28, 42),
                        Color32::from_rgb(120, 170, 255),
                        st.selected_mode == UiMode::CustomGlassStudio,
                    ) {
                        st.selected_mode = UiMode::CustomGlassStudio;
                    }
                });

                if st.selected_mode == UiMode::CustomGlassStudio && !theme.saved_presets.is_empty() {
                    ui.add_space(16.0);
                    ui.horizontal_wrapped(|ui| {
                        let wrap_w = 720.0_f32.min(avail.width() - 48.0);
                        let pad = ((ui.available_width() - wrap_w) * 0.5).max(0.0);
                        ui.add_space(pad);
                        for (idx, pr) in theme.saved_presets.iter().take(6).enumerate() {
                            let active = st.selected_preset_idx == idx;
                            let fill = if active {
                                Color32::from_rgba_unmultiplied(255, 85, 0, 42)
                            } else {
                                Color32::from_rgb(26, 28, 34)
                            };
                            let stroke = if active {
                                Stroke::new(1.5, SC_ORANGE)
                            } else {
                                Stroke::new(1.0, Color32::from_rgb(48, 52, 62))
                            };
                            let r = ui
                                .add(
                                    egui::Button::new(txt_semi(&pr.preset_name, 12.0, Color32::WHITE))
                                        .fill(fill)
                                        .stroke(stroke)
                                        .corner_radius(CornerRadius::same(8))
                                        .min_size(Vec2::new(108.0, 32.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand);
                            if r.clicked() {
                                st.selected_preset_idx = idx;
                            }
                        }
                    });
                }

                ui.add_space(28.0);
                ui.horizontal(|ui| {
                    let row_w = 360.0;
                    let pad = ((ui.available_width() - row_w) * 0.5).max(0.0);
                    ui.add_space(pad);
                    if secondary_btn(ui, "onboard_back_2", loc("← Back", "← Назад"), Vec2::new(130.0, 42.0)).clicked() {
                        st.step = OnboardingStep::Profile;
                        st.step_changed_at = Instant::now();
                    }
                    ui.add_space(14.0);
                    if primary_cta_btn(ui, "onboard_done", loc("Launch Rustsound", "Запустить Rustsound"), Vec2::new(210.0, 42.0)).clicked()
                        || ctx.input(|i| i.key_pressed(egui::Key::Enter))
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

fn step_index(step: OnboardingStep) -> u8 {
    match step {
        OnboardingStep::Welcome => 0,
        OnboardingStep::Profile => 1,
        OnboardingStep::Design => 2,
    }
}

#[allow(clippy::too_many_arguments)]
fn profile_card(
    ui: &mut Ui,
    id_salt: &str,
    width: f32,
    title: &str,
    subtitle: &str,
    bullets: &[&str],
    selected: bool,
    recommended: bool,
) -> bool {
    let height = 210.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let bg = if selected {
        Color32::from_gray(37)
    } else if hovered {
        Color32::from_gray(31)
    } else {
        Color32::from_gray(23)
    };
    let stroke = if selected {
        Stroke::new(2.0, Color32::WHITE)
    } else if hovered {
        Stroke::new(1.2, Color32::from_rgb(82, 86, 100))
    } else {
        Stroke::new(1.0, Color32::from_rgb(42, 45, 54))
    };

    p.rect(rect, CornerRadius::same(16), bg, stroke, StrokeKind::Inside);

    let inner = rect.shrink(16.0);
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(id_salt));
    content.set_clip_rect(ui.clip_rect().intersect(rect));
    content.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(txt_bold(title, 19.0, Color32::WHITE));
            if recommended {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    Frame::new()
                        .fill(Color32::from_gray(55))
                        .stroke(Stroke::new(1.0, Color32::from_gray(107)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.label(txt_semi(loc("Best fit", "Ваш ПК"), 10.5, Color32::WHITE));
                        });
                });
            }
        });
        ui.add_space(4.0);
        ui.label(txt_semi(
            subtitle,
            12.5,
            if selected {
                Color32::WHITE
            } else {
                Color32::from_rgb(160, 166, 180)
            },
        ));
        ui.add_space(12.0);
        for b in bullets {
            ui.label(txt_reg(*b, 12.0, Color32::from_rgb(196, 202, 214)));
            ui.add_space(5.0);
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
    preview_accent: Color32,
    selected: bool,
) -> bool {
    let height = 165.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();

    let bg = if selected {
        Color32::from_gray(37)
    } else if hovered {
        Color32::from_gray(31)
    } else {
        Color32::from_gray(23)
    };
    let stroke = if selected {
        Stroke::new(2.0, Color32::WHITE)
    } else {
        Stroke::new(1.0, Color32::from_rgb(44, 47, 56))
    };
    p.rect(rect, CornerRadius::same(16), bg, stroke, StrokeKind::Inside);

    // Mini window preview
    let preview = Rect::from_min_size(
        egui::pos2(rect.left() + 14.0, rect.top() + 14.0),
        Vec2::new(width - 28.0, 74.0),
    );
    p.rect(
        preview,
        CornerRadius::same(10),
        preview_bg,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 50)),
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_size(preview.min + Vec2::new(10.0, 14.0), Vec2::new(48.0, 10.0)),
        CornerRadius::same(4),
        preview_accent,
    );
    p.rect_filled(
        Rect::from_min_size(
            preview.min + Vec2::new(10.0, 32.0),
            Vec2::new(width - 62.0, 8.0),
        ),
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(140, 146, 160, 75),
    );
    p.rect_filled(
        Rect::from_min_size(
            preview.min + Vec2::new(10.0, 48.0),
            Vec2::new((width - 62.0) * 0.65, 8.0),
        ),
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(140, 146, 160, 45),
    );

    let text_rect = Rect::from_min_max(
        egui::pos2(rect.left() + 14.0, preview.bottom() + 12.0),
        egui::pos2(rect.right() - 14.0, rect.bottom() - 10.0),
    );
    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).id_salt(id_salt));
    content.set_clip_rect(ui.clip_rect().intersect(rect));
    content.vertical(|ui| {
        ui.label(txt_bold(title, 15.0, Color32::WHITE));
        ui.add_space(3.0);
        ui.label(txt_reg(subtitle, 12.0, Color32::from_gray(176)));
    });
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn primary_cta_btn(ui: &mut Ui, id_salt: &str, label: &str, size: Vec2) -> egui::Response {
    let _ = id_salt;
    ui.add(
        egui::Button::new(txt_bold(label, 14.0, Color32::from_gray(20)))
            .fill(Color32::from_gray(235))
            .corner_radius(CornerRadius::same(10))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn secondary_btn(ui: &mut Ui, id_salt: &str, label: &str, size: Vec2) -> egui::Response {
    let _ = id_salt;
    ui.add(
        egui::Button::new(txt_semi(label, 13.5, Color32::from_rgb(205, 210, 222)))
            .fill(Color32::from_rgb(28, 30, 38))
            .stroke(Stroke::new(1.0, Color32::from_rgb(56, 60, 72)))
            .corner_radius(CornerRadius::same(10))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}
