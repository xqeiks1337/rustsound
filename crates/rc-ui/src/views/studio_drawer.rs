use crate::fonts::{FontPreset, font_regular, txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::tr;
use crate::icons::Icon;
use crate::kit::{color_swatch_row, icon_btn, pill_btn, segmented_bar, sleek_slider, toggle_row};
use crate::layout::{GlassBackgroundMode,DockEdge, GlassLayoutState, PanelKind};
use crate::state::DataHub;
use crate::theme::{
    CardDensity, CustomStudioConfig, DockPos, DwmBackdrop, PlayerStyle, UiThemeState, WaveStyle,
    c32_with_alpha,
};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, ScrollArea, Stroke, TextEdit, Ui, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioTab {
    GlassColors,
    TypeWave,
    Layout,
    Presets,
}

pub struct StudioDrawerState {
    pub open: bool,
    pub tab: StudioTab,
    pub layout_edit_overlay: bool,
    pub new_preset_name: String,
    pub share_code_input: String,
    pub fonts_dirty: bool,
    pub cached_wallpapers: Option<Vec<std::path::PathBuf>>,
}

impl Default for StudioDrawerState {
    fn default() -> Self {
        Self {
            open: false,
            tab: StudioTab::GlassColors,
            layout_edit_overlay: false,
            new_preset_name: String::new(),
            share_code_input: String::new(),
            fonts_dirty: false,
            cached_wallpapers: None,
        }
    }
}

impl StudioDrawerState {
    pub fn refresh_wallpapers(&mut self, themes_dir: &std::path::Path) {
        let folder = themes_dir.join("wallpapers");
        let mut wallpapers: Vec<std::path::PathBuf> = std::fs::read_dir(folder)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|file| file.path())
            .filter(|path| crate::live_wallpaper::is_supported_wallpaper_path(path))
            .collect();
        wallpapers.sort();
        self.cached_wallpapers = Some(wallpapers);
    }
}

const ACCENT_SWATCHES: &[[u8; 4]] = &[
    [255, 255, 255, 255],
    [255, 85, 0, 255],
    [255, 130, 50, 255],
    [215, 218, 226, 255],
    [130, 178, 255, 255],
    [168, 130, 255, 255],
];

const SURFACE_SWATCHES: &[[u8; 4]] = &[
    [11, 12, 15, 232],
    [18, 18, 20, 240],
    [4, 4, 5, 255],
    [16, 13, 12, 236],
    [10, 14, 24, 224],
    [22, 23, 28, 200],
];

/// Живая студия кастомизации 2-го режима в эстетике Figma / Apple Settings (0% стандартных egui-виджетов и эмодзи).
#[allow(clippy::too_many_arguments)]
pub fn render_studio_drawer(
    ui: &mut Ui,
    theme: &mut UiThemeState,
    st: &mut StudioDrawerState,
    glass_layout: &mut GlassLayoutState,
    layout_dirty: &mut bool,
    hub: &mut DataHub,
    accent: Color32,
) -> bool {
    let mut changed = false;
    let text_p = Color32::from_rgb(246, 247, 250);
    let text_s = Color32::from_rgb(152, 158, 172);
    let seg_bg = Color32::from_rgba_unmultiplied(255, 255, 255, 10);
    let seg_active = Color32::from_rgba_unmultiplied(255, 255, 255, 28);

    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(15, 16, 21, 246))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 24),
        ))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::symmetric(18, 16))
        .show(ui, |ui| {
            // Заголовок
            ui.horizontal(|ui| {
                ui.label(txt_bold("Оформление · Custom", 15.5, text_p));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(
                        ui,
                        "studio_close",
                        Icon::Close,
                        Vec2::splat(28.0),
                        14.0,
                        Color32::TRANSPARENT,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                        text_s,
                        Color32::WHITE,
                        7.0,
                    )
                    .clicked()
                    {
                        st.open = false;
                        st.layout_edit_overlay = false;
                    }
                    if pill_btn(
                        ui,
                        "studio_reset",
                        "Сброс",
                        None,
                        Vec2::new(62.0, 26.0),
                        seg_bg,
                        seg_active,
                        text_s,
                        None,
                        7.0,
                    )
                    .clicked()
                    {
                        theme.studio = CustomStudioConfig::preset_obsidian_arc();
                        glass_layout.reset_to_clean_background(&mut theme.studio);
                        *layout_dirty = true;
                        st.fonts_dirty = true;
                        changed = true;
                    }
                });
            });

            ui.add_space(12.0);

            segmented_bar(
                ui,
                &mut st.tab,
                &[
                    (StudioTab::GlassColors, "Стекло"),
                    (StudioTab::TypeWave, "Шрифт"),
                    (StudioTab::Layout, "Блоки"),
                    (StudioTab::Presets, "Пресеты"),
                ],
                seg_bg,
                seg_active,
                text_s,
                Color32::WHITE,
                9.0,
            );

            ui.add_space(14.0);

            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match st.tab {
                    StudioTab::GlassColors => {
                        let previous_wallpaper = theme.studio.custom_wallpaper.clone();
                        let previous_backdrop = theme.studio.dwm_backdrop;
                        let mut clean_reset = false;
                        changed |= draw_glass_tab(
                            ui,
                            &mut theme.studio,
                            st,
                            hub,
                            accent,
                            text_p,
                            text_s,
                            seg_bg,
                            seg_active,
                            &mut clean_reset,
                        );
                        if clean_reset {
                            glass_layout.reset_to_clean_background(&mut theme.studio);
                            *layout_dirty = true;
                        } else if theme.studio.custom_wallpaper.is_some()
                            && theme.studio.custom_wallpaper != previous_wallpaper
                        {
                            glass_layout.background_mode = GlassBackgroundMode::Wallpaper;
                            *layout_dirty = true;
                        } else if theme.studio.dwm_backdrop != previous_backdrop {
                            glass_layout.sync_background_mode_for_backdrop(theme.studio.dwm_backdrop);
                            *layout_dirty = true;
                        }
                    }
                    StudioTab::TypeWave => {
                        changed |= draw_type_wave_tab(
                            ui,
                            &mut theme.studio,
                            st,
                            accent,
                            text_p,
                            text_s,
                            seg_bg,
                            seg_active,
                        );
                    }
                    StudioTab::Layout => {
                        changed |= draw_layout_tab(
                            ui,
                            &mut theme.studio,
                            st,
                            glass_layout,
                            layout_dirty,
                            accent,
                            text_p,
                            text_s,
                            seg_bg,
                            seg_active,
                        );
                    }
                    StudioTab::Presets => {
                        changed |= draw_presets_tab(
                            ui,
                            theme,
                            st,
                            glass_layout,
                            layout_dirty,
                            hub,
                            accent,
                            text_p,
                            text_s,
                            seg_bg,
                            seg_active,
                        );
                    }
                });
        });

    changed
}

#[allow(clippy::too_many_arguments)]
fn draw_glass_tab(
    ui: &mut Ui,
    s: &mut CustomStudioConfig,
    st: &mut StudioDrawerState,
    hub: &mut DataHub,
    accent: Color32,
    text_p: Color32,
    text_s: Color32,
    seg_bg: Color32,
    seg_active: Color32,
    clean_reset: &mut bool,
) -> bool {
    let mut changed = false;

    ui.label(txt_semi("Цвета и атмосфера", 12.5, text_s));
    ui.add_space(8.0);
    changed |= toggle_row(
        ui,
        "st_dyn_acc",
        "Авто-акцент от обложки трека",
        &mut s.dynamic_album_accent,
        accent,
        text_p,
    );
    ui.add_space(8.0);
    changed |= color_swatch_row(ui, "Акцент", &mut s.accent_color, ACCENT_SWATCHES, text_p);
    ui.add_space(4.0);
    changed |= color_swatch_row(
        ui,
        "Второй тон",
        &mut s.secondary_accent,
        ACCENT_SWATCHES,
        text_p,
    );
    ui.add_space(4.0);
    changed |= color_swatch_row(ui, "Фон", &mut s.bg_tint, SURFACE_SWATCHES, text_p);
    ui.add_space(4.0);
    changed |= color_swatch_row(ui, "Карточки", &mut s.card_tint, SURFACE_SWATCHES, text_p);
    ui.add_space(6.0);
    #[cfg(any(windows, target_os = "linux"))]
    {
        let target = ui.scope_id().with("screen_pixel");
        #[cfg(target_os = "linux")]
        {
            if let Some((index, rgb)) = poll_wayland_pick_result() {
                if let Some(rgb) = rgb {
                    if index == 0 {
                        s.accent_color = rgb;
                        s.dynamic_album_accent = false;
                    } else {
                        s.bg_tint[..3].copy_from_slice(&rgb[..3]);
                    }
                    changed = true;
                }
            } else if wayland_pick_pending() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
            }
        }
        ui.horizontal_wrapped(|ui| {
            for (index, label) in ["Пипетка акцента", "Пипетка фона"].iter().enumerate() {
                if ui.button(*label).clicked() {
                    #[cfg(target_os = "linux")]
                    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
                        start_wayland_pick_color(index, ui.ctx().clone());
                        continue;
                    }
                    ui.data_mut(|d| d.insert_temp(target, index));
                }
            }
        });
        if let Some(index) = ui.data(|d| d.get_temp::<usize>(target)) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(32));
            let pixel = screen_pixel();
            if let Some(rgb) = pixel {
                ui.colored_label(Color32::from_rgb(rgb[0],rgb[1],rgb[2]),format!("■  #{:02X}{:02X}{:02X}",rgb[0],rgb[1],rgb[2]));
            }
            ui.label("Выбери цвет кликом или нажми Enter. Esc — отмена.");
            let accept = ui.input(|i| i.pointer.primary_pressed()) || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if accept || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                ui.data_mut(|d| d.remove::<usize>(target));
                if accept && let Some(rgb) = pixel {
                    if index == 0 { s.accent_color = rgb; s.dynamic_album_accent = false; }
                    else { s.bg_tint[..3].copy_from_slice(&rgb[..3]); }
                    changed = true;
                }
            }
        }
    }
    // Свободный RGB-пикер для точного подбора своего цвета акцента и фона
    ui.horizontal(|ui| {
        ui.label(txt_reg("Свой цвет акцента / фона", 12.0, text_s));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut bg_c = Color32::from_rgb(s.bg_tint[0], s.bg_tint[1], s.bg_tint[2]);
            if ui.color_edit_button_srgba(&mut bg_c).changed() {
                s.bg_tint[0] = bg_c.r();
                s.bg_tint[1] = bg_c.g();
                s.bg_tint[2] = bg_c.b();
                changed = true;
            }
            let mut acc_c =
                Color32::from_rgb(s.accent_color[0], s.accent_color[1], s.accent_color[2]);
            if ui.color_edit_button_srgba(&mut acc_c).changed() {
                s.accent_color = [acc_c.r(), acc_c.g(), acc_c.b(), 255];
                changed = true;
            }
        });
    });

    ui.add_space(14.0);
    ui.label(txt_semi(
        if cfg!(target_os = "windows") {
            "Шейдер DirectX 12 и анимации"
        } else {
            "GPU-шейдер и анимации"
        },
        12.5,
        text_s,
    ));
    ui.add_space(8.0);

    changed |= slider_row(
        ui,
        "sl_blur",
        "Размытие обложки",
        &mut s.blur_strength,
        0.0..=1.0,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_opac",
        "Плотность стекла",
        &mut s.panel_opacity,
        0.20..=0.96,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_brd",
        "Стеклянная грань",
        &mut s.border_opacity,
        0.0..=0.45,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_glow",
        "Глубина свечения",
        &mut s.glow_intensity,
        0.0..=1.1,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_grain",
        "Зерно матового стекла",
        &mut s.frost_grain,
        0.0..=1.0,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_anim",
        "Скорость анимаций",
        &mut s.animation_speed,
        0.2..=2.2,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_sbw",
        "Ширина бокового меню",
        &mut s.sidebar_width,
        170.0..=270.0,
        accent,
        text_p,
        text_s,
    );
    ui.add_space(6.0);
    changed |= toggle_row(
        ui,
        "st_hover_lift",
        "Эффект при наведении на карточки",
        &mut s.card_hover_lift,
        accent,
        text_p,
    );
    changed |= toggle_row(
        ui,
        "st_rnd_art",
        "Скруглённые обложки треков",
        &mut s.rounded_artwork,
        accent,
        text_p,
    );
    changed |= toggle_row(
        ui,
        "st_compact_pl",
        "Компактный нижний плеер",
        &mut s.compact_player,
        accent,
        text_p,
    );

    ui.add_space(14.0);
    ui.label(txt_semi(
        if cfg!(target_os = "windows") {
            "Подложка окна Windows DWM"
        } else {
            "Подложка окна (прозрачность)"
        },
        12.5,
        text_s,
    ));
    ui.add_space(6.0);
    changed |= segmented_bar(
        ui,
        &mut s.dwm_backdrop,
        &[
            (DwmBackdrop::Acrylic, "Acrylic"),
            (DwmBackdrop::Mica, "Mica"),
            (DwmBackdrop::Transparent, "Стекло"),
            (DwmBackdrop::Solid, "Плотный"),
        ],
        seg_bg,
        seg_active,
        text_s,
        Color32::WHITE,
        8.0,
    );

    ui.add_space(14.0);
    ui.label(txt_semi("Фон (фото, GIF, видео)", 12.5, text_s));
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if pill_btn(
            ui,
            "st_pick_wp",
            "Выбрать фон...",
            Some(Icon::Folder),
            Vec2::new(146.0, 32.0),
            seg_bg,
            seg_active,
            text_p,
            None,
            8.0,
        )
        .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter(
                    "Фон (фото, GIF, видео)",
                    crate::live_wallpaper::WALLPAPER_ALL_EXTS,
                )
                .add_filter(
                    "Видео и GIF",
                    crate::live_wallpaper::WALLPAPER_ANIMATED_EXTS,
                )
                .add_filter("Изображения", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
        {
            let animated = crate::live_wallpaper::is_gif_wallpaper_path(&path)
                || crate::live_wallpaper::is_video_wallpaper_path(&path);
            s.custom_wallpaper = Some(path.to_string_lossy().into_owned());
            hub.push_toast(if animated {
                "Зацикленный фон (видео/GIF) применён"
            } else {
                "Обои применены к фону"
            });
            changed = true;
        }
        if pill_btn(
            ui,
            "st_clr_wp",
            "Без обоев / Чистый фон",
            Some(Icon::Close),
            Vec2::new(178.0, 32.0),
            Color32::TRANSPARENT,
            seg_bg,
            text_p,
            Some(Color32::from_rgba_unmultiplied(255, 255, 255, 28)),
            8.0,
        )
        .clicked()
        {
            *clean_reset = true;
            changed = true;
            hub.push_toast("Установлен чистый фон без обоев");
        }
    });
    if let Some(ref wp) = s.custom_wallpaper
        && let Some(name) = std::path::Path::new(wp).file_name()
    {
        ui.add_space(4.0);
        ui.label(txt_reg(
            format!("Файл: {}", name.to_string_lossy()),
            11.0,
            text_s,
        ));
    }

    if st.cached_wallpapers.is_none() {
        st.refresh_wallpapers(&hub.api.storage().paths().themes_dir);
    }
    let mut want_refresh_wp = false;
    if let Some(wallpapers) = st.cached_wallpapers.as_ref()
        && !wallpapers.is_empty()
    {
        ui.horizontal(|ui| {
            let current = s.custom_wallpaper.clone();
            let title = current
                .as_deref()
                .and_then(|path| std::path::Path::new(path).file_stem())
                .map(|name| name.to_string_lossy())
                .unwrap_or_else(|| "Коллекция обоев".into());
            egui::ComboBox::from_id_salt("st_wallpapers")
                .selected_text(title.as_ref())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut s.custom_wallpaper,
                        None,
                        "Без обоев / Чистый фон",
                    );
                    for wallpaper in wallpapers {
                        let Some(name) = wallpaper.file_stem() else {
                            continue;
                        };
                        ui.selectable_value(
                            &mut s.custom_wallpaper,
                            Some(wallpaper.to_string_lossy().into_owned()),
                            name.to_string_lossy().as_ref(),
                        );
                    }
                });
            if current != s.custom_wallpaper {
                if s.custom_wallpaper.is_none() {
                    *clean_reset = true;
                }
                changed = true;
            }
            if icon_btn(
                ui,
                "st_wp_refresh",
                Icon::Refresh,
                Vec2::splat(26.0),
                13.0,
                seg_bg,
                seg_active,
                text_s,
                Color32::WHITE,
                6.0,
            )
            .on_hover_text("Обновить список обоев")
            .clicked()
            {
                want_refresh_wp = true;
            }
        });
    }
    if want_refresh_wp {
        st.refresh_wallpapers(&hub.api.storage().paths().themes_dir);
    }

    changed
}

#[allow(clippy::too_many_arguments)]
fn draw_type_wave_tab(
    ui: &mut Ui,
    s: &mut CustomStudioConfig,
    st: &mut StudioDrawerState,
    accent: Color32,
    text_p: Color32,
    text_s: Color32,
    seg_bg: Color32,
    seg_active: Color32,
) -> bool {
    let mut changed = false;

    ui.label(txt_semi("Гарнитура шрифта", 12.5, text_s));
    ui.add_space(6.0);
    let previous_font = s.font_preset;
    egui::ComboBox::from_id_salt("st_font_family")
        .selected_text(if s.font_preset.is_available() { s.font_preset.title() } else { "Segoe UI" })
        .show_ui(ui, |ui| {
            for choice in [FontPreset::Inter, FontPreset::Manrope, FontPreset::Onest,
                FontPreset::SegoeUi, FontPreset::Bahnschrift, FontPreset::Calibri, FontPreset::Consolas] {
                if choice.is_available() {
                    ui.selectable_value(&mut s.font_preset, choice, choice.title());
                }
            }
        });
    if s.font_preset != previous_font {
        st.fonts_dirty = true;
        changed = true;
    }
    ui.add_space(8.0);
    if pill_btn(
        ui,
        "st_pick_ttf",
        "Загрузить свой .TTF / .OTF",
        Some(Icon::Folder),
        Vec2::new(220.0, 30.0),
        seg_bg,
        seg_active,
        text_p,
        None,
        8.0,
    )
    .clicked()
        && let Some(path) = rfd::FileDialog::new()
            .add_filter("Шрифты", &["ttf", "otf"])
            .pick_file()
    {
        s.custom_font_path = Some(path.to_string_lossy().into_owned());
        s.font_preset = FontPreset::CustomTtf;
        st.fonts_dirty = true;
        changed = true;
    }

    ui.add_space(12.0);
    changed |= slider_row(
        ui,
        "sl_fscale",
        "Масштаб текста",
        &mut s.font_scale,
        0.88..=1.22,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_cr",
        "Скругление карточек",
        &mut s.card_rounding,
        0.0..=24.0,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_br",
        "Скругление кнопок",
        &mut s.button_rounding,
        0.0..=20.0,
        accent,
        text_p,
        text_s,
    );
    changed |= slider_row(
        ui,
        "sl_gap",
        "Воздух между блоками",
        &mut s.panel_gap,
        6.0..=26.0,
        accent,
        text_p,
        text_s,
    );

    ui.add_space(14.0);
    ui.label(txt_semi("Вид карточек треков", 12.5, text_s));
    ui.add_space(6.0);
    changed |= segmented_bar(
        ui,
        &mut s.card_density,
        &[
            (CardDensity::Grid, "Плитка"),
            (CardDensity::WideWave, "Волны"),
            (CardDensity::CompactRows, "Список"),
        ],
        seg_bg,
        seg_active,
        text_s,
        Color32::WHITE,
        8.0,
    );

    ui.add_space(14.0);
    ui.label(txt_semi("Стиль звуковой волны", 12.5, text_s));
    ui.add_space(6.0);
    changed |= segmented_bar(
        ui,
        &mut s.wave_style,
        &[
            (WaveStyle::ClassicBars, "Classic"),
            (WaveStyle::MirroredBars, "Зеркало"),
            (WaveStyle::NeonCurve, "Кривая"),
            (WaveStyle::LiveFftSpectrum, "FFT"),
        ],
        seg_bg,
        seg_active,
        text_s,
        Color32::WHITE,
        8.0,
    );

    changed
}

#[allow(clippy::too_many_arguments)]
fn draw_layout_tab(
    ui: &mut Ui,
    s: &mut CustomStudioConfig,
    st: &mut StudioDrawerState,
    glass_layout: &mut GlassLayoutState,
    layout_dirty: &mut bool,
    accent: Color32,
    text_p: Color32,
    text_s: Color32,
    seg_bg: Color32,
    seg_active: Color32,
) -> bool {
    let mut changed = false;

    ui.collapsing("Мои раскладки", |ui| {
        let key = ui.scope_id().with("profile_name");
        let mut name = ui.data_mut(|d| d.remove_temp::<String>(key)).unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut name).hint_text("Название").char_limit(48));
        let overwrite = glass_layout.profiles.iter().any(|p| p.name == name.trim());
        if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(if overwrite {
            "Обновить раскладку"
        } else { "Сохранить раскладку" })).clicked() {
            glass_layout.save_profile(name.clone());
            *layout_dirty = true;
        }
        let mut selected = None;
        for profile in &glass_layout.profiles {
            if ui.selectable_label(profile.name == glass_layout.active_profile, &profile.name).clicked() {
                selected = Some(profile.name.clone());
            }
        }
        if let Some(value) = selected {
            glass_layout.load_profile(&value);
            name = value;
            *layout_dirty = true;
        }
        ui.data_mut(|d| d.insert_temp(key,name));
    });
    if toggle_row(
        ui,
        "st_edit_grid",
        &tr("layout.edit_mode"),
        &mut glass_layout.edit_mode,
        accent,
        text_p,
    ) {
        st.layout_edit_overlay = glass_layout.edit_mode;
        *layout_dirty = true;
    }
    ui.add_space(12.0);

    ui.label(txt_semi("Навигационный док", 12.5, text_s));
    ui.add_space(6.0);
    changed |= segmented_bar(
        ui,
        &mut s.dock_position,
        &[
            (DockPos::Left, "Слева"),
            (DockPos::IconsOnlyLeft, "Иконки"),
            (DockPos::Right, "Справа"),
            (DockPos::Top, "Сверху"),
            (DockPos::Bottom, "Снизу"),
        ],
        seg_bg,
        seg_active,
        text_s,
        Color32::WHITE,
        8.0,
    );

    changed |= slider_row(ui, "dock_inset", "Отступ дока от края", &mut s.sidebar_inset,
        0.0..=22.0, accent, text_p, text_s);
    changed |= slider_row(ui, "dock_row_height", "Высота пункта дока", &mut s.sidebar_row_height,
        30.0..=48.0, accent, text_p, text_s);

    ui.add_space(14.0);
    ui.label(txt_semi("Капсула плеера — место", 12.5, text_s));
    ui.add_space(6.0);
    {
        let p_cfg = glass_layout.panel_mut(PanelKind::Player);
        let prev_dock = p_cfg.dock;
        if segmented_bar(
            ui,
            &mut p_cfg.dock,
            &[
                (DockEdge::Bottom, "Снизу"),
                (DockEdge::Top, "Сверху"),
                (DockEdge::Left, "Слева"),
                (DockEdge::Right, "Справа"),
                (DockEdge::Free, "Свободно"),
            ],
            seg_bg,
            seg_active,
            text_s,
            Color32::WHITE,
            8.0,
        ) {
            if p_cfg.dock != prev_dock
                && (p_cfg.dock == DockEdge::Top || s.player_style == PlayerStyle::TopBar)
            {
                s.player_style = PlayerStyle::FloatingIsland;
                changed = true;
            }
            *layout_dirty = true;
        }
        ui.add_space(6.0);
        if slider_row(
            ui,
            "st_pl_h",
            "Высота капсулы",
            &mut p_cfg.size[1],
            48.0..=112.0,
            accent,
            text_p,
            text_s,
        ) { s.compact_player = false; changed = true; *layout_dirty = true; }
        let mut w_val = p_cfg.custom_extent.unwrap_or(p_cfg.size[0]);
        if slider_row(
            ui,
            "st_pl_w",
            "Ширина капсулы",
            &mut w_val,
            520.0..=1200.0,
            accent,
            text_p,
            text_s,
        ) {
            p_cfg.size[0] = w_val;
            p_cfg.custom_extent = Some(w_val);
            *layout_dirty = true;
        }
        *layout_dirty |= slider_row(
            ui,
            "st_pl_op",
            "Прозрачность капсулы",
            &mut p_cfg.opacity,
            0.2..=0.98,
            accent,
            text_p,
            text_s,
        );
        *layout_dirty |= slider_row(
            ui,
            "st_pl_rnd",
            "Скругление капсулы",
            &mut p_cfg.rounding,
            4.0..=32.0,
            accent,
            text_p,
            text_s,
        );
    }

    ui.add_space(10.0);
    ui.label(txt_semi("Стиль капсулы плеера", 12.5, text_s));
    ui.add_space(6.0);
    if segmented_bar(
        ui,
        &mut s.player_style,
        &[
            (PlayerStyle::FloatingIsland, "Остров"),
            (PlayerStyle::FullBottomBar, "Полоса"),
            (PlayerStyle::CornerCapsule, "Капсула"),
            (PlayerStyle::TopBar, "Сверху"),
        ],
        seg_bg,
        seg_active,
        text_s,
        Color32::WHITE,
        8.0,
    ) {
        if s.player_style == PlayerStyle::TopBar {
            glass_layout.panel_mut(PanelKind::Player).dock = DockEdge::Top;
            *layout_dirty = true;
        }
        changed = true;
    }

    ui.add_space(16.0);
    ui.label(txt_semi("Видимость элементов", 12.5, text_s));
    ui.add_space(8.0);
    if toggle_row(
        ui,
        "w_rside",
        "Панель очереди",
        &mut s.widgets.show_right_sidebar,
        accent,
        text_p,
    ) {
        glass_layout.panel_mut(PanelKind::Queue).visible = s.widgets.show_right_sidebar;
        *layout_dirty = true;
        changed = true;
    }
    if s.widgets.show_right_sidebar {
        ui.add_space(4.0);
        let q_cfg = glass_layout.panel_mut(PanelKind::Queue);
        if segmented_bar(
            ui,
            &mut q_cfg.dock,
            &[
                (DockEdge::Right, "Справа"),
                (DockEdge::Left, "Слева"),
                (DockEdge::Top, "Сверху"),
                (DockEdge::Bottom, "Снизу"),
                (DockEdge::Free, "Свободно"),
            ],
            seg_bg,
            seg_active,
            text_s,
            Color32::WHITE,
            8.0,
        ) {
            *layout_dirty = true;
        }
    }
    ui.add_space(5.0);
    changed |= toggle_row(
        ui,
        "w_comm",
        "Комментарии на волне",
        &mut s.widgets.show_waveform_comments,
        accent,
        text_p,
    );
    ui.add_space(5.0);
    changed |= toggle_row(
        ui,
        "w_glow",
        if cfg!(target_os = "windows") {
            "DX12 размытие обложки"
        } else {
            "GPU-размытие обложки"
        },
        &mut s.widgets.show_ambient_glow,
        accent,
        text_p,
    );
    ui.add_space(5.0);
    changed |= toggle_row(
        ui,
        "w_stats",
        "Счётчики прослушиваний",
        &mut s.widgets.show_track_stats,
        accent,
        text_p,
    );
    ui.add_space(5.0);
    changed |= toggle_row(
        ui,
        "w_genre",
        "Теги жанров",
        &mut s.widgets.show_genre_badges,
        accent,
        text_p,
    );

    ui.add_space(16.0);
    ui.label(txt_semi("Порядок секций на Главной", 12.5, text_s));
    ui.add_space(6.0);
    let len = s.section_order.len();
    let mut swap = None;
    for (idx, sec) in s.section_order.iter().enumerate() {
        Frame::new()
            .fill(seg_bg)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(txt_med(sec.title(), 12.5, text_p));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if idx + 1 < len
                            && pill_btn(
                                ui,
                                ("sec_dn", idx),
                                "Ниже",
                                None,
                                Vec2::new(48.0, 22.0),
                                Color32::TRANSPARENT,
                                seg_active,
                                text_s,
                                None,
                                6.0,
                            )
                            .clicked()
                        {
                            swap = Some((idx, idx + 1));
                        }
                        if idx > 0
                            && pill_btn(
                                ui,
                                ("sec_up", idx),
                                "Выше",
                                None,
                                Vec2::new(48.0, 22.0),
                                Color32::TRANSPARENT,
                                seg_active,
                                text_s,
                                None,
                                6.0,
                            )
                            .clicked()
                        {
                            swap = Some((idx, idx - 1));
                        }
                    });
                });
            });
        ui.add_space(4.0);
    }
    if let Some((a, b)) = swap {
        s.section_order.swap(a, b);
        changed = true;
    }

    changed
}

#[allow(clippy::too_many_arguments)]
fn draw_presets_tab(
    ui: &mut Ui,
    theme: &mut UiThemeState,
    st: &mut StudioDrawerState,
    glass_layout: &mut GlassLayoutState,
    layout_dirty: &mut bool,
    hub: &mut DataHub,
    accent: Color32,
    text_p: Color32,
    text_s: Color32,
    seg_bg: Color32,
    seg_active: Color32,
) -> bool {
    let mut changed = false;

    ui.label(txt_semi("Пресеты оформления", 12.5, text_s));
    ui.add_space(8.0);

    let mut apply = None;
    let mut remove_idx = None;
    for (idx, preset) in theme.saved_presets.iter().enumerate() {
        let active = theme.studio.preset_name == preset.preset_name;
        let dot_c = Color32::from_rgb(
            preset.accent_color[0],
            preset.accent_color[1],
            preset.accent_color[2],
        );
        Frame::new()
            .fill(if active { seg_active } else { seg_bg })
            .stroke(Stroke::new(
                1.0,
                if active {
                    c32_with_alpha(accent, 140)
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                },
            ))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 6.0, dot_c);
                    ui.add_space(4.0);
                    ui.label(txt_med(&preset.preset_name, 13.0, text_p));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let is_builtin = CustomStudioConfig::all_builtin_presets()
                            .iter()
                            .any(|b| b.preset_name == preset.preset_name);
                        if !is_builtin
                            && icon_btn(
                                ui,
                                ("rm_pr", idx),
                                Icon::Trash,
                                Vec2::splat(24.0),
                                13.0,
                                Color32::TRANSPARENT,
                                Color32::from_rgba_unmultiplied(255, 85, 0, 40),
                                text_s,
                                Color32::from_rgb(255, 85, 0),
                                6.0,
                            )
                            .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                        if !active
                            && pill_btn(
                                ui,
                                ("ap_pr", idx),
                                "Выбрать",
                                None,
                                Vec2::new(68.0, 24.0),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                                Color32::WHITE,
                                None,
                                6.0,
                            )
                            .clicked()
                        {
                            apply = Some(preset.clone());
                        }
                    });
                });
            });
        ui.add_space(5.0);
    }

    if let Some(p) = apply {
        theme.studio = p;
        glass_layout.sync_background_mode_for_backdrop(theme.studio.dwm_backdrop);
        *layout_dirty = true;
        st.fonts_dirty = true;
        changed = true;
    }
    if let Some(i) = remove_idx {
        theme.saved_presets.remove(i);
        changed = true;
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        Frame::new()
            .fill(seg_bg)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.add(
                    TextEdit::singleline(&mut st.new_preset_name)
                        .frame(Frame::NONE)
                        .font(font_regular(12.5))
                        .hint_text("Название пресета...")
                        .desired_width(185.0),
                );
            });
        if pill_btn(
            ui,
            "st_save_preset",
            "Сохранить",
            None,
            Vec2::new(92.0, 32.0),
            Color32::WHITE,
            Color32::from_rgb(225, 225, 232),
            Color32::from_rgb(14, 14, 16),
            None,
            8.0,
        )
        .clicked()
        {
            let name = st.new_preset_name.trim();
            let final_name = if name.is_empty() {
                format!("Custom #{}", theme.saved_presets.len() + 1)
            } else {
                name.to_string()
            };
            let mut copy = theme.studio.clone();
            copy.preset_name = final_name.clone();
            theme.studio.preset_name = final_name.clone();
            theme.saved_presets.push(copy);
            st.new_preset_name.clear();
            hub.push_toast(format!("Пресет «{final_name}» сохранён"));
            changed = true;
        }
    });

    ui.add_space(16.0);
    ui.label(txt_semi("Экспорт и импорт темы", 12.5, text_s));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if pill_btn(
            ui,
            "st_copy_rc1",
            "Копировать код RC1",
            Some(Icon::Link),
            Vec2::new(158.0, 30.0),
            seg_bg,
            seg_active,
            text_p,
            None,
            8.0,
        )
        .clicked()
            && let Ok(code) = theme.studio.export_share_code()
        {
            ui.ctx().copy_text(code);
            hub.push_toast("Код темы RC1 скопирован");
        }
        if pill_btn(
            ui,
            "st_export_json",
            "Файл .json",
            Some(Icon::Download),
            Vec2::new(112.0, 30.0),
            seg_bg,
            seg_active,
            text_p,
            None,
            8.0,
        )
        .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .set_file_name("rustsound_theme.json")
                .add_filter("JSON тема", &["json"])
                .save_file()
            && let Ok(txt) = serde_json::to_string_pretty(&theme.studio)
        {
            let _ = std::fs::write(&path, txt);
            hub.push_toast("Тема экспортирована в JSON");
        }
    });

    ui.add_space(8.0);
    Frame::new()
        .fill(seg_bg)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.add(
                TextEdit::multiline(&mut st.share_code_input)
                    .frame(Frame::NONE)
                    .font(font_regular(12.0))
                    .hint_text("Вставь код RC1:... или JSON темы")
                    .desired_rows(2)
                    .desired_width(ui.available_width()),
            );
        });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if pill_btn(
            ui,
            "st_import_txt",
            "Применить код",
            None,
            Vec2::new(135.0, 30.0),
            seg_active,
            Color32::from_rgba_unmultiplied(255, 255, 255, 42),
            Color32::WHITE,
            None,
            8.0,
        )
        .clicked()
        {
            match CustomStudioConfig::import_share_code(&st.share_code_input) {
                Ok(imp) => {
                    theme.studio = imp;
                    st.share_code_input.clear();
                    st.fonts_dirty = true;
                    hub.push_toast("Тема успешно импортирована");
                    changed = true;
                }
                Err(e) => hub.push_toast(format!("Ошибка импорта: {e}")),
            }
        }
        if pill_btn(
            ui,
            "st_import_file",
            "Открыть .json",
            Some(Icon::Folder),
            Vec2::new(125.0, 30.0),
            seg_bg,
            seg_active,
            text_p,
            None,
            8.0,
        )
        .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("JSON тема", &["json"])
                .pick_file()
            && let Ok(txt) = std::fs::read_to_string(&path)
            && let Ok(imp) = CustomStudioConfig::import_share_code(&txt)
        {
            theme.studio = imp;
            st.fonts_dirty = true;
            hub.push_toast("Тема загружена из файла");
            changed = true;
        }
    });

    changed
}

#[allow(clippy::too_many_arguments)]
fn slider_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    val: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    accent: Color32,
    text_p: Color32,
    text_s: Color32,
) -> bool {
    ui.horizontal(|ui| {
        ui.label(txt_reg(label, 12.5, text_p));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(txt_reg(format!("{:.2}", *val), 11.0, text_s));
            sleek_slider(ui, id, val, range, 118.0, accent)
        })
        .inner
    })
    .inner
}


#[cfg(windows)]
fn screen_pixel() -> Option<[u8;4]> {
    use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::{GetDC,GetPixel,ReleaseDC}, UI::WindowsAndMessaging::GetCursorPos};
    unsafe {
        let mut p = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut p) == 0 { return None; }
        let desktop = std::ptr::null_mut();
        let dc = GetDC(desktop);
        if dc.is_null() { return None; }
        let color = GetPixel(dc,p.x,p.y);
        ReleaseDC(desktop,dc);
        (color != u32::MAX).then_some([color as u8,(color>>8) as u8,(color>>16) as u8,255])
    }
}

#[cfg(target_os = "linux")]
fn screen_pixel() -> Option<[u8; 4]> {
    crate::platform::screen_pixel_x11()
}

/// Invokes `org.freedesktop.portal.Screenshot.PickColor` asynchronously on Wayland sessions
/// so the egui UI thread never stalls waiting for the user or portal dialog.
#[cfg(target_os = "linux")]
static WAYLAND_PICK_STATE: parking_lot::Mutex<WaylandPickState> =
    parking_lot::Mutex::new(WaylandPickState {
        in_flight: false,
        result: None,
    });

#[cfg(target_os = "linux")]
struct WaylandPickState {
    in_flight: bool,
    result: Option<(usize, Option<[u8; 4]>)>,
}

#[cfg(target_os = "linux")]
fn wayland_pick_pending() -> bool {
    WAYLAND_PICK_STATE.lock().in_flight
}

#[cfg(target_os = "linux")]
fn poll_wayland_pick_result() -> Option<(usize, Option<[u8; 4]>)> {
    WAYLAND_PICK_STATE.lock().result.take()
}

#[cfg(target_os = "linux")]
fn start_wayland_pick_color(target_index: usize, ctx: egui::Context) {
    {
        let mut st = WAYLAND_PICK_STATE.lock();
        if st.in_flight {
            return;
        }
        st.in_flight = true;
        st.result = None;
    }
    let _ = std::thread::Builder::new()
        .name("rc-wayland-pick".into())
        .spawn(move || {
            let color = wayland_pick_color();
            {
                let mut st = WAYLAND_PICK_STATE.lock();
                st.in_flight = false;
                st.result = Some((target_index, color));
            }
            ctx.request_repaint();
        });
}

#[cfg(target_os = "linux")]
fn wayland_pick_color() -> Option<[u8; 4]> {
    use futures_util::StreamExt;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    static PICK_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = PICK_SEQ.fetch_add(1, Ordering::Relaxed);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            let conn = zbus::Connection::session().await.ok()?;
            let token = format!("rustsound_pick_{}_{seq}", std::process::id());
            let unique = conn.unique_name()?.to_string();
            let sender = unique.trim_start_matches(':').replace('.', "_");
            let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");

            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.freedesktop.portal.Request")
                .ok()?
                .member("Response")
                .ok()?
                .path(req_path.as_str())
                .ok()?
                .build();
            let mut stream = zbus::MessageStream::for_match_rule(rule, &conn, Some(4))
                .await
                .ok()?;

            let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
            opts.insert("handle_token", Value::from(token.as_str()));
            let reply = conn
                .call_method(
                    Some("org.freedesktop.portal.Desktop"),
                    "/org/freedesktop/portal/desktop",
                    Some("org.freedesktop.portal.Screenshot"),
                    "PickColor",
                    &("", opts),
                )
                .await
                .ok()?;
            let _handle: OwnedObjectPath = reply.body().deserialize().ok()?;

            if let Some(Ok(msg)) = stream.next().await {
                let (code, results): (u32, HashMap<String, OwnedValue>) =
                    msg.body().deserialize().ok()?;
                if code == 0
                    && let Some(val) = results.get("color")
                    && let Ok(s) = <&zbus::zvariant::Structure<'_>>::try_from(val)
                    && let [rf, gf, bf] = s.fields()
                    && let (Ok(r), Ok(g), Ok(b)) = (
                        f64::try_from(rf),
                        f64::try_from(gf),
                        f64::try_from(bf),
                    )
                {
                    return Some([
                        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
                        255,
                    ]);
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
    })
}
