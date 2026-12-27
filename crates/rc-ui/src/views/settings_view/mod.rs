mod diagnostics;
mod network;
mod previews;
pub use diagnostics::render_diagnostics_card;
use network::render_network_card;
use previews::{draw_classic_preview, draw_glass_studio_preview};

use crate::fonts::{font_regular, font_semibold, txt_bold, txt_med, txt_reg, txt_semi};
use crate::game_mode::{
    ALL_HOTKEY_ACTIONS, GameModeConfig, GlobalHotkeyAction, HotkeyBinding, egui_key_to_vk,
    flush_special_capture_keys, poll_special_capture_vk,
};
use crate::i18n::{LanguageSetting, init_language, list_custom_languages, loc, tr};
use crate::icons::{Icon, draw_brand_logo, draw_icon};
use crate::images::ImageStore;
use crate::kit::{
    contrast_fg, help_badge, pill_btn, segmented_bar, segmented_bar_wrapped, sleek_slider,
    toggle_row, toggle_row_with_help,
};
use crate::layout::{
    DockEdge, GlassBackgroundMode, GlassLayoutState, LinkedCapsuleSide, PanelKind,
};
use crate::state::{CloseBehavior, DataHub, PerformanceProfile};
use crate::theme::{
    ClassicVariant, CustomStudioConfig, SC_BG_DARK, SC_ORANGE, SC_SURFACE_DARK, UiMode,
    UiThemeState, c32_with_alpha,
};
use crate::views::studio_drawer::StudioDrawerState;
use crate::widgets::draw_artwork;
use crate::widgets_desktop::{DesktopWidgetsState, WidgetLayer};
use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Pos2, Rect, ScrollArea, Sense,
    Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use rc_audio::AudioEngine;
use rc_net::{DesyncStrategy, NetMode};
use std::sync::Arc;

pub struct SettingsExtras<'a> {
    pub language: &'a mut LanguageSetting,
    pub game_mode: &'a mut GameModeConfig,
    pub glass_layout: &'a mut GlassLayoutState,
    pub desktop_widgets: &'a mut DesktopWidgetsState,
    pub listenbrainz_token: &'a mut String,
    pub capturing_hotkey: &'a mut Option<GlobalHotkeyAction>,
    pub failed_hotkeys: &'a [GlobalHotkeyAction],
    pub perf: &'a rc_ui_core::perf::PerfTelemetry,
    pub game_mode_active: bool,
    pub layout_dirty: bool,
    pub widgets_dirty: bool,
    pub game_mode_dirty: bool,
    pub language_dirty: bool,
}

fn hotkey_action_title(action: GlobalHotkeyAction) -> &'static str {
    match action {
        GlobalHotkeyAction::PlayPause => loc("Play / Pause", "Пауза / Старт"),
        GlobalHotkeyAction::NextTrack => loc("Next track", "Следующий трек"),
        GlobalHotkeyAction::PrevTrack => loc("Previous track", "Предыдущий трек"),
        GlobalHotkeyAction::VolumeUp => loc("Volume up", "Громкость +"),
        GlobalHotkeyAction::VolumeDown => loc("Volume down", "Громкость −"),
        GlobalHotkeyAction::MuteToggle => loc("Mute / Unmute", "Без звука (Mute)"),
        GlobalHotkeyAction::SeekForward => loc("Seek +10s", "Перемотка +10с"),
        GlobalHotkeyAction::SeekBackward => loc("Seek -10s", "Перемотка −10с"),
        GlobalHotkeyAction::LikeCurrentTrack => loc("Like current track", "Лайк текущего трека"),
        GlobalHotkeyAction::ToggleMiniPlayer => loc("Toggle Mini-Player", "Мини-плеер"),
        GlobalHotkeyAction::CycleEqPreset => loc("Cycle EQ Preset", "Сменить EQ-пресет"),
        GlobalHotkeyAction::ToggleGameMode => loc("Toggle Game Mode", "Режим игры"),
        GlobalHotkeyAction::ToggleWidgetsGhost => loc("Widgets Ghost Mode", "Призрак виджетов"),
    }
}

#[allow(clippy::too_many_arguments)]
#[derive(Default)]
struct SettingsMetrics {
    devices: Vec<String>,
    cache_bytes: Option<u64>,

    updated: Option<std::time::Instant>,
    pending: bool,
}

fn settings_metrics(
    ctx: &egui::Context,
    audio: &Arc<AudioEngine>,
    storage: Arc<rc_core::Storage>,
) -> (Vec<String>, Option<u64>) {
    let id = egui::Id::unique("settings_background_metrics");
    let shared = ctx.data_mut(|data| {
        data.get_temp_mut_or_insert_with(id, || {
            Arc::new(std::sync::Mutex::new(SettingsMetrics::default()))
        })
        .clone()
    });
    let mut metrics = shared.lock().unwrap_or_else(|e| e.into_inner());
    if !metrics.pending
        && metrics
            .updated
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(10))
    {
        metrics.pending = true;
        let shared = shared.clone();
        let audio = audio.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let devices = audio.list_output_devices();
            let cache_bytes = storage.cache_size_bytes();
            let mut metrics = shared.lock().unwrap_or_else(|e| e.into_inner());
            metrics.devices = devices;
            metrics.cache_bytes = Some(cache_bytes);
            metrics.updated = Some(std::time::Instant::now());
            metrics.pending = false;
            ctx.request_repaint();
        });
    }
    (metrics.devices.clone(), metrics.cache_bytes)
}

fn sampled_ram(
    ctx: &egui::Context,
    pid: Option<u32>,
) -> Option<crate::win_dwm::ProcessMemory> {
    type Sample = (Option<u32>, std::time::Instant, Option<crate::win_dwm::ProcessMemory>);
    let id = egui::Id::unique(("settings_process_ram", pid.is_some()));
    let cached = ctx.data(|data| data.get_temp::<Sample>(id));
    if let Some((cached_pid, timestamp, sample)) = cached
        && cached_pid == pid && timestamp.elapsed() < std::time::Duration::from_secs(2)
    {
        return sample;
    }
    let sample = crate::win_dwm::get_process_memory(pid);
    ctx.data_mut(|data| data.insert_temp(id, (pid, std::time::Instant::now(), sample)));
    sample
}

#[allow(clippy::too_many_arguments)]
pub fn render_settings_view(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    images: &mut ImageStore,
    theme: &mut UiThemeState,
    studio_drawer: &mut StudioDrawerState,
    discord_enabled: &mut bool,
    extras: &mut SettingsExtras<'_>,
    accent: Color32,
    card_bg: Color32,
    card_stroke: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    rounding: f32,
) -> bool {
    let (cached_devices, cached_bytes) =
        settings_metrics(ui.ctx(), audio, hub.api.storage());
    let mut theme_changed = false;
    let seg_bg = Color32::from_rgba_unmultiplied(128, 132, 146, 28);
    let seg_act = Color32::from_rgba_unmultiplied(128, 132, 146, 64);

    let available = ui.available_rect_before_wrap();
    let width = available.width().min(760.0);
    let settings_rect =
        Rect::from_center_size(available.center(), Vec2::new(width, available.height()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(settings_rect), |ui| {
        ui.label(txt_bold(tr("nav.settings"), 26.0, text_primary));
        ui.add_space(7.0);
        ui.separator();
        ui.add_space(5.0);

        ScrollArea::vertical()
            .id_salt("settings_sections")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(8.0);
                settings_section(card_bg, card_stroke, rounding).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(txt_semi(loc("Appearance", "Оформление"), 15.0, text_primary));
                    ui.add_space(8.0);
                    if toggle_row(
                        ui,
                        "settings_window_transparency",
                        loc("Window transparency", "Прозрачность окна"),
                        &mut hub.prefs.transparent_window,
                        accent,
                        text_primary,
                    ) {
                        hub.save_prefs();
                    }
                    ui.add_space(6.0);
                    if toggle_row(
                        ui,
                        "settings_animations_enabled",
                        loc("Smooth UI animations", "Плавные анимации интерфейса"),
                        &mut hub.prefs.animations_enabled,
                        accent,
                        text_primary,
                    ) {
                        hub.save_prefs();
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(txt_reg(
                            loc("Frame rate limit (FPS):", "Лимит частоты кадров (FPS):"),
                            12.0,
                            text_secondary,
                        ));
                        if segmented_bar(
                            ui,
                            &mut hub.prefs.fps_limit,
                            &[
                                (None, loc("Auto", "Авто")),
                                (Some(30), "30"),
                                (Some(60), "60"),
                                (Some(120), "120"),
                                (Some(144), "144"),
                            ],
                            seg_bg,
                            seg_act,
                            text_secondary,
                            text_primary,
                            7.0,
                        ) {
                            hub.save_prefs();
                        }
                    });
                    ui.add_space(6.0);
                    let frosted = theme.mode == UiMode::CustomGlassStudio
                        && extras.glass_layout.background_mode == GlassBackgroundMode::AcrylicGlass;
                    if pill_btn(
                        ui,
                        "settings_frosted_glass",
                        if frosted { loc("Disable frosted glass", "Выключить матовое стекло") } else { loc("Enable frosted glass", "Включить матовое стекло") },
                        None,
                        Vec2::new(0.0, 32.0),
                        seg_bg,
                        seg_act,
                        text_primary,
                        None,
                        8.0,
                    )
                    .clicked()
                    {
                        theme.mode = UiMode::CustomGlassStudio;
                        if frosted {
                            extras.glass_layout.background_mode = GlassBackgroundMode::Wallpaper;
                            theme.studio.dwm_backdrop = crate::theme::DwmBackdrop::Solid;
                            hub.prefs.transparent_window = false;
                        } else {
                            extras.glass_layout.background_mode = GlassBackgroundMode::AcrylicGlass;
                            theme.studio.dwm_backdrop = crate::theme::DwmBackdrop::Acrylic;
                            hub.prefs.transparent_window = true;
                        }
                        hub.save_prefs();
                        extras.layout_dirty = true;
                        studio_drawer.fonts_dirty = true;
                        theme_changed = true;
                    }
                    ui.add_space(8.0);
                    let mut linked_on = extras.glass_layout.linked_capsule.enabled;
                    if toggle_row(
                        ui,
                        "settings_linked_capsule_enabled",
                        loc(
                            "Separate player capsule window",
                            "Отдельное окно-капсула плеера",
                        ),
                        &mut linked_on,
                        accent,
                        text_primary,
                    ) {
                        extras.glass_layout.linked_capsule.enabled = linked_on;
                        if linked_on {
                            let p = extras.glass_layout.panel_mut(PanelKind::Player);
                            p.detached = false;
                            p.dynamic_island = false;
                        }
                        extras.layout_dirty = true;
                    }
                    if extras.glass_layout.linked_capsule.enabled {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(txt_reg(
                                loc("Capsule side:", "Сторона капсулы:"),
                                12.0,
                                text_secondary,
                            ));
                            let mut side = extras.glass_layout.linked_capsule.side;
                            if segmented_bar(
                                ui,
                                &mut side,
                                &[
                                    (LinkedCapsuleSide::Bottom, loc("▼ Bottom", "▼ Снизу")),
                                    (LinkedCapsuleSide::Top, loc("▲ Top", "▲ Сверху")),
                                    (LinkedCapsuleSide::Left, loc("◀ Left", "◀ Слева")),
                                    (LinkedCapsuleSide::Right, loc("▶ Right", "▶ Справа")),
                                ],
                                seg_bg,
                                seg_act,
                                text_secondary,
                                text_primary,
                                7.0,
                            ) {
                                extras.glass_layout.linked_capsule.side = side;
                                extras.glass_layout.linked_capsule.offset = [0.0, 0.0];
                                extras.layout_dirty = true;
                            }
                            if extras.glass_layout.linked_capsule.offset != [0.0, 0.0]
                                && pill_btn(
                                    ui,
                                    "settings_linked_capsule_reset_off",
                                    loc("Reset", "Сбросить"),
                                    None,
                                    Vec2::new(0.0, 26.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    7.0,
                                )
                                .clicked()
                            {
                                extras.glass_layout.linked_capsule.offset = [0.0, 0.0];
                                extras.layout_dirty = true;
                            }
                        });
                        ui.label(txt_reg(
                            loc(
                                "Drag by the ⋮⋮ grip to snap to any edge, or right-click the capsule. On Maximize it tucks neatly inside the edge.",
                                "Перетаскивай за точки ⋮⋮ к любой стороне окна или жми ПКМ по капсуле. На весь экран капсула аккуратно заезжает внутрь края.",
                            ),
                            11.0,
                            text_secondary,
                        ));
                    }
                });
                ui.add_space(16.0);

                // =========================================================================
                // 0. ПОЛНОШИРИННАЯ КАРТОЧКА «АККАУНТ» ВЫШЕ ВСЕХ НАСТРОЕК (Фото 6!)
                // =========================================================================
                Frame::new()
                    .fill(card_bg)
                    .stroke(Stroke::new(1.0, card_stroke))
                    .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                    .inner_margin(Margin::same(18))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(txt_bold(loc("Account", "Аккаунт"), 16.5, text_primary));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let backend = rc_core::dpapi::active_secret_backend();
                                let label = if crate::i18n::is_russian() {
                                    format!("Сессия защищена · {}", backend.label_ru())
                                } else {
                                    format!("Session protected · {}", backend.label_en())
                                };
                                ui.label(txt_reg(label, 11.5, text_secondary));
                                let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                draw_icon(ui.painter(), ir, Icon::Shield, Color32::WHITE);
                            });
                        });
                        ui.add_space(14.0);

                        if let Some(prof) = hub.api.current_profile() {
                            ui.horizontal_top(|ui| {
                                let av_url = prof.avatar_hq();
                                draw_artwork(
                                    ui,
                                    images,
                                    av_url.as_deref(),
                                    84.0,
                                    42.0,
                                    accent,
                                    false,
                                );
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(txt_bold(prof.display_name(), 20.0, text_primary));
                                        if prof.verified {
                                            Frame::new()
                                                .fill(SC_ORANGE)
                                                .corner_radius(CornerRadius::same(6))
                                                .inner_margin(Margin::symmetric(6, 2))
                                                .show(ui, |ui| {
                                                    ui.label(txt_semi("Verified", 10.5, Color32::WHITE));
                                                });
                                        }
                                        if let Some(ref full) = prof.full_name
                                            && !full.trim().is_empty() && full.trim() != prof.display_name() {
                                                ui.label(txt_reg(format!("({full})"), 13.0, text_secondary));
                                            }
                                    });

                                    let mut loc_parts = Vec::new();
                                    if let Some(ref c) = prof.city
                                        && !c.trim().is_empty() {
                                            loc_parts.push(c.trim().to_string());
                                        }
                                    if let Some(ref cc) = prof.country_code
                                        && !cc.trim().is_empty() {
                                            loc_parts.push(cc.trim().to_string());
                                        }
                                    if !loc_parts.is_empty() {
                                        ui.label(txt_reg(loc_parts.join(", "), 12.0, text_secondary));
                                    }
                                    if let Some(ref desc) = prof.description {
                                        let d = desc.trim();
                                        if !d.is_empty() {
                                            let short: String = d.chars().take(120).collect();
                                            ui.add_space(2.0);
                                            ui.label(txt_reg(short, 12.0, text_secondary));
                                        }
                                    }

                                    ui.add_space(10.0);
                                    // Подробная строка показателей аккаунта
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 14.0;
                                        let stats_items = [
                                            (prof.followers_count.to_string(), loc("Followers", "Подписчики")),
                                            (prof.followings_count.to_string(), loc("Following", "Подписки")),
                                            (prof.likes_count.max(hub.likes.len() as u64).to_string(), loc("Likes", "Лайки")),
                                            (hub.playlists.len().to_string(), loc("Playlists", "Плейлисты")),
                                            (hub.offline.len().to_string(), loc("Offline", "Оффлайн")),
                                            (hub.local_tracks.len().to_string(), loc("Local PC", "На ПК")),
                                        ];
                                        for (val, cap) in stats_items {
                                            Frame::new()
                                                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                                                .corner_radius(CornerRadius::same(8))
                                                .inner_margin(Margin::symmetric(10, 5))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label(txt_bold(val, 13.5, text_primary));
                                                        ui.label(txt_reg(cap, 11.5, text_secondary));
                                                    });
                                                });
                                        }
                                    });

                                    ui.add_space(12.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if pill_btn(
                                            ui,
                                            "acc_open_profile",
                                            loc("My Profile", "Мой профиль"),
                                            Some(Icon::User),
                                            Vec2::new(134.0, 32.0),
                                            Color32::WHITE,
                                            Color32::from_rgb(232, 232, 238),
                                            Color32::from_rgb(16, 17, 21),
                                            None,
                                            8.0,
                                        )
                                        .clicked()
                                        {
                                            hub.open_artist(prof.id);
                                        }
                                        if pill_btn(
                                            ui,
                                            "acc_friends_btn",
                                            loc("Friends", "Друзья"),
                                            Some(Icon::Users),
                                            Vec2::new(112.0, 32.0),
                                            seg_bg,
                                            seg_act,
                                            text_primary,
                                            None,
                                            8.0,
                                        )
                                        .clicked()
                                        {
                                            hub.navigate_to(crate::state::NavPage::Friends);
                                        }
                                        if pill_btn(
                                            ui,
                                            "sync_lib_btn",
                                            loc("Refresh Library", "Обновить медиатеку"),
                                            Some(Icon::Refresh),
                                            Vec2::new(165.0, 32.0),
                                            seg_bg,
                                            seg_act,
                                            text_primary,
                                            None,
                                            8.0,
                                        )
                                        .clicked()
                                        {
                                            hub.refresh_initial_library();
                                            hub.push_toast(loc("Library sync started", "Синхронизация медиатеки запущена"));
                                        }
                                        if pill_btn(
                                            ui,
                                            "reset_browser_profile_acc_btn",
                                            loc("Reset browser profile", "Сбросить профиль"),
                                            Some(Icon::Trash),
                                            Vec2::new(152.0, 32.0),
                                            seg_bg,
                                            seg_act,
                                            text_secondary,
                                            None,
                                            8.0,
                                        )
                                        .on_hover_text(loc(
                                            "Clears saved Google / Apple / SoundCloud cookies in the sign-in browser profile",
                                            "Сбрасывает сохранённые сессии Google / Apple / SoundCloud в профиле входа",
                                        ))
                                        .clicked()
                                        {
                                            hub.reset_browser_signin_profile();
                                        }
                                        if pill_btn(
                                            ui,
                                            "logout_btn",
                                            loc("Sign Out", "Выйти"),
                                            None,
                                            Vec2::new(86.0, 32.0),
                                            Color32::from_rgba_unmultiplied(255, 85, 0, 38),
                                            Color32::from_rgba_unmultiplied(255, 85, 0, 78),
                                            SC_ORANGE,
                                            None,
                                            8.0,
                                        )
                                        .clicked()
                                        {
                                            audio.pause();
                                            hub.logout();
                                        }
                                    });
                                });
                            });
                        }
                    });

                ui.add_space(12.0);
                ui.label(txt_semi(tr("settings.ui_mode"), 15.0, text_primary));
                ui.add_space(10.0);

                // =========================================================================
                // ДВЕ КАРТОЧКИ ВЫБОРА ОФОРМЛЕНИЯ: СЛЕВА «Classic», СПРАВА «Custom» (Фото 4!)
                // =========================================================================
                ui.columns(2, |cols| {
                    // КАРТОЧКА 1: Classic
                    let is_classic = theme.mode == UiMode::SoundCloudClassic;
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(
                            if is_classic { 1.8 } else { 1.0 },
                            if is_classic { text_primary } else { card_stroke },
                        ))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(&mut cols[0], |ui| {
                            draw_classic_preview(ui, theme.classic_variant);
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.label(txt_bold("Classic", 16.0, text_primary));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(txt_med(
                                        if is_classic { loc("Active", "Активен") } else { loc("Default", "Базовый") },
                                        11.5,
                                        if is_classic { SC_ORANGE } else { text_secondary },
                                    ));
                                });
                            });
                            ui.add_space(4.0);
                            ui.label(txt_reg(
                                loc(
                                    "Clean SoundCloud-faithful layout: monochrome header, interactive waveforms, right sidebar & sleek 48px player.",
                                    "Привычный строгий стиль SoundCloud: монохромная шапка, интерактивные волны, правая очередь и классический нижний плеер.",
                                ),
                                12.0,
                                text_secondary,
                            ));
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                let bg = if is_classic { Color32::WHITE } else { seg_bg };
                                if pill_btn(
                                    ui,
                                    "pick_mode_classic",
                                    if is_classic { loc("Selected", "Выбран") } else { loc("Enable Classic", "Включить Classic") },
                                    if is_classic { Some(Icon::Check) } else { None },
                                    Vec2::new(138.0, 34.0),
                                    bg,
                                    if is_classic { Color32::from_rgb(232, 232, 238) } else { seg_act },
                                    if is_classic { contrast_fg(bg) } else { text_primary },
                                    None,
                                    17.0,
                                )
                                .clicked()
                                {
                                    theme.mode = UiMode::SoundCloudClassic;
                                    studio_drawer.open = false;
                                    studio_drawer.layout_edit_overlay = false;
                                    theme_changed = true;
                                }
                                ui.add_space(8.0);
                                if segmented_bar(
                                    ui,
                                    &mut theme.classic_variant,
                                    &[
                                        (ClassicVariant::Dark, loc("Dark", "Тёмный")),
                                        (ClassicVariant::Light, loc("Light", "Светлый")),
                                    ],
                                    seg_bg,
                                    seg_act,
                                    text_secondary,
                                    text_primary,
                                    8.0,
                                ) {
                                    theme_changed = true;
                                }
                            });
                        });

                    // КАРТОЧКА 2: Custom (быстро выбираемые пресеты + расширенная настройка)
                    let is_custom = theme.mode == UiMode::CustomGlassStudio;
                    let st_acc = Color32::from_rgb(
                        theme.studio.accent_color[0],
                        theme.studio.accent_color[1],
                        theme.studio.accent_color[2],
                    );
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(
                            if is_custom { 1.8 } else { 1.0 },
                            if is_custom { st_acc } else { card_stroke },
                        ))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(&mut cols[1], |ui| {
                            draw_glass_studio_preview(ui, st_acc);
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.label(txt_bold("Custom", 16.0, text_primary));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(txt_med(
                                        if is_custom {
                                            loc("Active", "Активен")
                                        } else if cfg!(target_os = "windows") {
                                            "DX12 Glass"
                                        } else {
                                            "GPU Glass"
                                        },
                                        11.5,
                                        if is_custom { SC_ORANGE } else { text_secondary },
                                    ));
                                });
                            });
                            ui.add_space(4.0);
                            ui.label(txt_reg(
                                loc(
                                    "Fully customizable GPU Glass UI: 10 built-in presets, Acrylic/Mica, custom wallpapers, fonts, colors, waves & layout.",
                                    "Полная кастомизация: 10 готовых пресетов, стекло Acrylic/Mica, свои обои, шрифты, цвета, стиль волн и свободная раскладка.",
                                ),
                                12.0,
                                text_secondary,
                            ));
                            ui.add_space(10.0);
                            // Быстрый выбор пресетов Custom прямо на карточке
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                                for pr in CustomStudioConfig::all_builtin_presets().into_iter().take(6) {
                                    let cur = is_custom && theme.studio.preset_name == pr.preset_name;
                                    let pbg = if cur { Color32::WHITE } else { seg_bg };
                                    if pill_btn(
                                        ui,
                                        ("quick_custom_pr", pr.preset_name.as_str()),
                                        &pr.preset_name,
                                        None,
                                        Vec2::new(62.0, 24.0),
                                        pbg,
                                        if cur { Color32::from_rgb(232, 232, 238) } else { seg_act },
                                        if cur { contrast_fg(pbg) } else { text_secondary },
                                        None,
                                        12.0,
                                    )
                                    .clicked()
                                    {
                                        theme.mode = UiMode::CustomGlassStudio;
                                        theme.studio = pr;
                                        extras
                                            .glass_layout
                                            .sync_background_mode_for_backdrop(
                                                theme.studio.dwm_backdrop,
                                            );
                                        extras.layout_dirty = true;
                                        studio_drawer.fonts_dirty = true;
                                        theme_changed = true;
                                    }
                                }
                            });
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                let bg = if is_custom { Color32::WHITE } else { seg_bg };
                                if pill_btn(
                                    ui,
                                    "pick_mode_custom",
                                    if is_custom { loc("Selected", "Выбран") } else { loc("Enable Custom", "Включить Custom") },
                                    if is_custom { Some(Icon::Check) } else { None },
                                    Vec2::new(134.0, 34.0),
                                    bg,
                                    if is_custom { Color32::from_rgb(232, 232, 238) } else { seg_act },
                                    if is_custom { contrast_fg(bg) } else { text_primary },
                                    None,
                                    17.0,
                                )
                                .clicked()
                                {
                                    theme.mode = UiMode::CustomGlassStudio;
                                    theme_changed = true;
                                }
                                ui.add_space(8.0);
                                if pill_btn(
                                    ui,
                                    "open_studio_from_card",
                                    loc("Customize Design", "Настроить дизайн"),
                                    Some(Icon::Palette),
                                    Vec2::new(165.0, 34.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    Some(card_stroke),
                                    17.0,
                                )
                                .clicked()
                                {
                                    theme.mode = UiMode::CustomGlassStudio;
                                    studio_drawer.open = true;
                                    theme_changed = true;
                                }
                            });
                        });
                });

                ui.add_space(12.0);

                // =========================================================================
                // Language, game mode and hotkeys
                // =========================================================================
                ui.vertical(|ui| {
                    // Language Card
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0, card_stroke))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(txt_semi(tr("lang.title"), 14.5, text_primary));
                            ui.add_space(8.0);
                            let lang_dir = hub.api.storage().paths().root.join("lang");
                            let lang_cache_id = egui::Id::unique("settings_custom_languages_cache");
                            let custom_langs: Vec<String> = ui.ctx().data_mut(|d| {
                                d.get_temp_mut_or_insert_with(lang_cache_id, || {
                                    let _ = std::fs::create_dir_all(&lang_dir);
                                    list_custom_languages(&lang_dir)
                                })
                                .clone()
                            });
                            let prev = extras.language.clone();
                            ui.horizontal_wrapped(|ui| {
                                for (variant, lbl) in [
                                    (LanguageSetting::Auto, tr("lang.auto")),
                                    (LanguageSetting::English, tr("lang.en")),
                                    (LanguageSetting::Russian, tr("lang.ru")),
                                ] {
                                    let act = *extras.language == variant;
                                    let bg = if act { Color32::WHITE } else { seg_bg };
                                    let fg = if act { contrast_fg(bg) } else { text_primary };
                                    if pill_btn(
                                        ui,
                                        ("lang_btn", lbl.as_str()),
                                        &lbl,
                                        None,
                                        Vec2::new(108.0, 28.0),
                                        bg,
                                        if act { Color32::from_rgb(230, 230, 236) } else { seg_act },
                                        fg,
                                        None,
                                        14.0,
                                    )
                                    .clicked()
                                    {
                                        *extras.language = variant;
                                    }
                                }
                                for custom_name in &custom_langs {
                                    let variant = LanguageSetting::Custom(custom_name.clone());
                                    let act = *extras.language == variant;
                                    let bg = if act { Color32::WHITE } else { seg_bg };
                                    let fg = if act { contrast_fg(bg) } else { text_primary };
                                    if pill_btn(
                                        ui,
                                        ("lang_custom", custom_name.as_str()),
                                        custom_name,
                                        None,
                                        Vec2::new(82.0, 28.0),
                                        bg,
                                        if act { Color32::from_rgb(230, 230, 236) } else { seg_act },
                                        fg,
                                        None,
                                        14.0,
                                    )
                                    .clicked()
                                    {
                                        *extras.language = variant;
                                    }
                                }
                            });
                            if *extras.language != prev {
                                init_language(extras.language.clone(), Some(&lang_dir));
                                extras.language_dirty = true;
                            }
                            ui.add_space(8.0);
                            ui.label(txt_reg(tr("lang.custom_hint"), 11.5, text_secondary));
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if pill_btn(
                                    ui,
                                    "open_lang_dir",
                                    loc("Open lang/ folder", "Открыть папку lang/"),
                                    Some(Icon::Folder),
                                    Vec2::new(150.0, 26.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    7.0,
                                )
                                .clicked()
                                {
                                    let _ = std::fs::create_dir_all(&lang_dir);
                                    if let Err(error) = crate::platform::open_directory(&lang_dir) {
                                        hub.push_toast(format!(
                                            "{}: {error}",
                                            loc("Could not open folder", "Не удалось открыть папку")
                                        ));
                                    }
                                }
                                if pill_btn(
                                    ui,
                                    "refresh_lang_dir",
                                    loc("Refresh", "Обновить"),
                                    Some(Icon::Refresh),
                                    Vec2::new(98.0, 26.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    7.0,
                                )
                                .clicked()
                                {
                                    let _ = std::fs::create_dir_all(&lang_dir);
                                    let updated = list_custom_languages(&lang_dir);
                                    ui.ctx().data_mut(|d| d.insert_temp(lang_cache_id, updated));
                                }
                            });
                        });

                    ui.add_space(12.0);
                    // Game Mode + Global Hotkeys Card
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(
                            if extras.game_mode_active { 1.6 } else { 1.0 },
                            if extras.game_mode_active { SC_ORANGE } else { card_stroke },
                        ))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (ir, _) = ui.allocate_exact_size(Vec2::splat(17.0), Sense::hover());
                                draw_icon(
                                    ui.painter(),
                                    ir,
                                    Icon::Gamepad,
                                    if extras.game_mode_active { SC_ORANGE } else { text_primary },
                                );
                                ui.label(txt_semi(tr("game.title"), 14.5, text_primary));
                                help_badge(
                                    ui,
                                    "gm_help",
                                    if cfg!(target_os = "windows") {
                                        loc(
                                            "Reduces UI to 15 FPS, stops GPU shader/FFT, enables Windows EcoQoS, and keeps global hotkeys working inside games.",
                                            "Снижает FPS в фоне до 15, отключает шейдеры/спектр, включает EcoQoS и оставляет глобальные хоткеи прямо в играх.",
                                        )
                                    } else {
                                        loc(
                                            "Reduces UI to 15 FPS, stops GPU shader/FFT, lowers background CPU priority, and keeps shortcuts working inside games.",
                                            "Снижает FPS в фоне до 15, отключает шейдеры/спектр, понижает фоновый приоритет CPU и оставляет горячие клавиши в играх.",
                                        )
                                    },
                                );
                                if extras.game_mode_active {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(txt_bold(tr("game.active_badge"), 11.0, SC_ORANGE));
                                    });
                                }
                            });
                            ui.add_space(6.0);
                            ui.label(txt_reg(tr("game.desc"), 11.5, text_secondary));
                            ui.add_space(8.0);
                            if toggle_row(
                                ui,
                                "gm_manual",
                                &tr("game.enable"),
                                &mut extras.game_mode.manual_enabled,
                                accent,
                                text_primary,
                            ) {
                                extras.game_mode_dirty = true;
                            }
                            if toggle_row(
                                ui,
                                "gm_auto_fs",
                                &tr("game.auto_fullscreen"),
                                &mut extras.game_mode.auto_detect_fullscreen,
                                accent,
                                text_primary,
                            ) {
                                extras.game_mode_dirty = true;
                            }
                            if toggle_row(
                                ui,
                                "gm_auto_batt",
                                loc(
                                    "Auto-Lite (15 FPS) on laptop battery",
                                    "Авто-Lite (15 FPS) при работе ноутбука от батареи",
                                ),
                                &mut extras.game_mode.auto_battery_lite,
                                accent,
                                text_primary,
                            ) {
                                extras.game_mode_dirty = true;
                            }
                            if toggle_row(
                                ui,
                                "gm_hide_w",
                                &tr("game.hide_widgets"),
                                &mut extras.game_mode.hide_widgets_in_game,
                                accent,
                                text_primary,
                            ) {
                                extras.game_mode_dirty = true;
                            }
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.label(txt_semi(
                                    loc(
                                        "Custom Keybinds (Global & In-App)",
                                        "Кастомные бинды (глобальные и в окне)",
                                    ),
                                    13.0,
                                    text_primary,
                                ));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if pill_btn(
                                        ui,
                                        "hk_reset_defaults",
                                        loc("Reset", "Сбросить"),
                                        Some(Icon::Refresh),
                                        Vec2::new(88.0, 22.0),
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                                        text_primary,
                                        None,
                                        8.0,
                                    )
                                    .clicked()
                                    {
                                        extras.game_mode.hotkeys.reset_defaults();
                                        *extras.capturing_hotkey = None;
                                        extras.game_mode_dirty = true;
                                        hub.push_toast(loc(
                                            "Hotkeys reset to defaults",
                                            "Бинды сброшены по умолчанию",
                                        ));
                                    }
                                });
                            });
                            ui.add_space(3.0);
                            ui.label(txt_reg(
                                loc(
                                    "Click any bind button and press your key combo (Ctrl/Alt/Shift + key, F1–F24, Numpad, or Media keys work everywhere, including games). Esc cancels, Backspace clears.",
                                    "Нажми на кнопку бинда и введи любую комбинацию (Ctrl/Alt/Shift + клавиша, F1–F24, Numpad или медиа-клавиши работают везде, даже в играх). Esc — отмена, Backspace — очистить.",
                                ),
                                10.8,
                                text_secondary,
                            ));
                            ui.add_space(6.0);

                            // Live key capture handler when recording a custom bind
                            if let Some(target_action) = *extras.capturing_hotkey {
                                ui.ctx().request_repaint_after(std::time::Duration::from_millis(32));
                                let mut captured: Option<Option<HotkeyBinding>> = None;
                                let mut cancelled = false;
                                if let Some((ctrl, alt, shift, vk)) = poll_special_capture_vk() {
                                    captured = Some(Some(HotkeyBinding::new(true, ctrl, alt, shift, vk)));
                                } else {
                                    ui.ctx().input(|i| {
                                        for ev in &i.events {
                                            if let egui::Event::Key {
                                                key,
                                                pressed: true,
                                                repeat: false,
                                                modifiers,
                                                ..
                                            } = ev
                                            {
                                                if *key == egui::Key::Escape {
                                                    cancelled = true;
                                                    break;
                                                }
                                                if (*key == egui::Key::Backspace
                                                    || *key == egui::Key::Delete)
                                                    && !modifiers.ctrl
                                                    && !modifiers.alt
                                                    && !modifiers.shift
                                                {
                                                    captured = Some(None);
                                                    break;
                                                }
                                                if let Some(vk) = egui_key_to_vk(*key) {
                                                    captured = Some(Some(HotkeyBinding::new(
                                                        true,
                                                        modifiers.ctrl,
                                                        modifiers.alt,
                                                        modifiers.shift,
                                                        vk,
                                                    )));
                                                    break;
                                                }
                                            }
                                        }
                                    });
                                }
                                if cancelled {
                                    *extras.capturing_hotkey = None;
                                } else if let Some(maybe_bind) = captured {
                                    match maybe_bind {
                                        None => {
                                            extras.game_mode.hotkeys.set_binding(
                                                target_action,
                                                HotkeyBinding::unassigned(),
                                            );
                                            extras.game_mode_dirty = true;
                                            *extras.capturing_hotkey = None;
                                        }
                                        Some(new_bind) => {
                                            if let Some(prev_owner) = extras
                                                .game_mode
                                                .hotkeys
                                                .find_duplicate(target_action, new_bind)
                                            {
                                                extras.game_mode.hotkeys.set_binding(
                                                    prev_owner,
                                                    HotkeyBinding::unassigned(),
                                                );
                                                hub.push_toast(format!(
                                                    "{}: {} → {}",
                                                    new_bind.label(),
                                                    hotkey_action_title(prev_owner),
                                                    hotkey_action_title(target_action),
                                                ));
                                            }
                                            extras
                                                .game_mode
                                                .hotkeys
                                                .set_binding(target_action, new_bind);
                                            extras.game_mode_dirty = true;
                                            *extras.capturing_hotkey = None;
                                        }
                                    }
                                }
                            }

                            for &action in ALL_HOTKEY_ACTIONS {
                                let bind = extras.game_mode.hotkeys.binding(action);
                                let mut enabled = extras.game_mode.hotkeys.is_action_enabled(action);
                                let is_recording = *extras.capturing_hotkey == Some(action);
                                let is_busy = extras.failed_hotkeys.contains(&action);
                                let in_app_only = enabled && bind.is_assigned() && !bind.is_safe_global();

                                ui.horizontal(|ui| {
                                    ui.add_enabled_ui(bind.is_assigned(), |ui| {
                                        if ui.checkbox(&mut enabled, "").changed() {
                                            extras
                                                .game_mode
                                                .hotkeys
                                                .set_action_enabled(action, enabled);
                                            extras.game_mode_dirty = true;
                                        }
                                    });
                                    ui.label(txt_reg(
                                        hotkey_action_title(action),
                                        11.8,
                                        if enabled || is_recording {
                                            text_primary
                                        } else {
                                            text_secondary
                                        },
                                    ));
                                    if is_busy {
                                        ui.label(txt_med(
                                            loc("Busy in OS", "Занято в ОС"),
                                            10.0,
                                            SC_ORANGE,
                                        ))
                                        .on_hover_text(loc(
                                            "Another app registered this global shortcut. Still works while Rustsound is focused, or pick another combo.",
                                            "Другая программа заняла эту комбинацию глобально. Бинд всё равно работает при фокусе на Rustsound, либо выбери другую комбинацию.",
                                        ));
                                    } else if in_app_only {
                                        ui.label(txt_med(
                                            loc("In-app", "В окне"),
                                            10.0,
                                            text_secondary,
                                        ))
                                        .on_hover_text(loc(
                                            "Single typing keys work only inside Rustsound so they don't block typing elsewhere. Add Ctrl/Alt/Shift (or use F1–F24 / Numpad / Media) for global use.",
                                            "Одиночные буквенные клавиши работают только внутри окна, чтобы не мешать печатать в других программах. Добавь Ctrl/Alt/Shift (или F1–F24 / Numpad / Media) для работы в фоне и играх.",
                                        ));
                                    }

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if bind.is_assigned() && !is_recording {
                                            let clr_id = format!("hk_clr_{}", action.win32_id());
                                            if pill_btn(
                                                ui,
                                                &clr_id,
                                                "×",
                                                None,
                                                Vec2::new(24.0, 24.0),
                                                Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                                                Color32::from_rgba_unmultiplied(255, 90, 90, 46),
                                                text_secondary,
                                                None,
                                                7.0,
                                            )
                                            .on_hover_text(loc("Clear bind", "Очистить бинд"))
                                            .clicked()
                                            {
                                                extras.game_mode.hotkeys.set_binding(
                                                    action,
                                                    HotkeyBinding::unassigned(),
                                                );
                                                extras.game_mode_dirty = true;
                                            }
                                        }
                                        let btn_text = if is_recording {
                                            loc("Press keys… (Esc)", "Нажми клавиши…").to_string()
                                        } else if bind.is_assigned() {
                                            bind.label()
                                        } else {
                                            loc("Set keybind", "Назначить").to_string()
                                        };
                                        let btn_bg = if is_recording {
                                            accent
                                        } else if enabled && bind.is_assigned() {
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 18)
                                        } else {
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 9)
                                        };
                                        let btn_hover = if is_recording {
                                            accent
                                        } else {
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 30)
                                        };
                                        let btn_fg = if is_recording {
                                            contrast_fg(accent)
                                        } else if bind.is_assigned() {
                                            text_primary
                                        } else {
                                            text_secondary
                                        };
                                        let rec_id = format!("hk_rec_{}", action.win32_id());
                                        if pill_btn(
                                            ui,
                                            &rec_id,
                                            &btn_text,
                                            None,
                                            Vec2::new(142.0, 24.0),
                                            btn_bg,
                                            btn_hover,
                                            btn_fg,
                                            if is_recording {
                                                Some(Color32::WHITE)
                                            } else {
                                                Some(card_stroke)
                                            },
                                            7.0,
                                        )
                                        .clicked()
                                        {
                                            if is_recording {
                                                *extras.capturing_hotkey = None;
                                            } else {
                                                flush_special_capture_keys();
                                                *extras.capturing_hotkey = Some(action);
                                            }
                                        }
                                    });
                                });
                                ui.add_space(2.0);
                            }
                        });
                });

                ui.add_space(12.0);

                // =========================================================================
                // Audio, system behavior and local files
                // =========================================================================
                ui.vertical(|ui| {
                    // Audio Device + Window Close + Autostart
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0, card_stroke))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(txt_semi(
                                    if cfg!(target_os = "windows") {
                                        loc("Audio & Windows Behavior", "Аудиовыход и система Windows")
                                    } else {
                                        loc("Audio & System Behavior", "Аудиовыход и система")
                                    },
                                    14.5,
                                    text_primary,
                                ));
                                help_badge(
                                    ui,
                                    "sys_aud_help",
                                    if cfg!(target_os = "windows") {
                                        loc(
                                            "Hot-swaps Bluetooth/USB DACs automatically, configures X close button behavior & Windows autostart.",
                                            "Автоматически подхватывает переключение Bluetooth/USB-наушников, настраивает кнопку закрытия ✕ и автозапуск с Windows.",
                                        )
                                    } else {
                                        loc(
                                            "Hot-swaps Bluetooth/USB DACs automatically, configures X close button behavior & system autostart.",
                                            "Автоматически подхватывает переключение Bluetooth/USB-наушников, настраивает кнопку закрытия ✕ и автозапуск с системой.",
                                        )
                                    },
                                );
                            });
                            ui.add_space(10.0);

                            // Выбор устройства вывода звука
                            let audio_snap = audio.snapshot();
                            let cur_dev = audio_snap.output_device;
                            let devices = &cached_devices;
                            ui.label(txt_reg(loc("Output Audio Device", "Устройство вывода звука"), 12.0, text_secondary));
                            let (actual_txt, actual_col) = match (
                                audio_snap.actual_output_device.as_deref(),
                                audio_snap.output_is_fallback,
                                &audio_snap.device_health,
                            ) {
                                (Some(dev), true, _) => (
                                    format!(
                                        "{}: {dev} ({})",
                                        loc("Active output", "Активный вывод"),
                                        if cfg!(target_os = "windows") {
                                            loc("fallback to Windows default", "запасное устройство Windows")
                                        } else {
                                            loc("fallback to system default", "системное устройство по умолчанию")
                                        }
                                    ),
                                    Color32::from_rgb(245, 180, 65),
                                ),
                                (Some(dev), false, _) => (
                                    format!("{}: {dev}", loc("Active output", "Активный вывод")),
                                    Color32::from_rgb(52, 211, 153),
                                ),
                                (None, _, rc_audio::AudioDeviceHealth::NoOutputDevice) => (
                                    if cfg!(target_os = "windows") {
                                        loc("No active Windows audio output device found", "Аудиоустройство Windows не найдено")
                                    } else {
                                        loc("No active system audio output device found", "Активное аудиоустройство не найдено")
                                    }
                                    .to_string(),
                                    Color32::from_rgb(248, 113, 113),
                                ),
                                (None, _, rc_audio::AudioDeviceHealth::StreamError(e)) => (
                                    format!("{}: {e}", loc("Audio stream error", "Ошибка аудиопотока")),
                                    Color32::from_rgb(248, 113, 113),
                                ),
                                (None, _, _) => (
                                    loc("Initializing audio output…", "Инициализация аудиовыхода…").to_string(),
                                    text_secondary,
                                ),
                            };
                            ui.label(txt_reg(actual_txt, 11.2, actual_col));
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let is_def = cur_dev.is_none();
                                let bg = if is_def { Color32::WHITE } else { seg_bg };
                                if pill_btn(
                                    ui,
                                    "dev_sys_default",
                                    loc("System Default (Auto)", "По умолчанию (Авто)"),
                                    None,
                                    Vec2::new(148.0, 26.0),
                                    bg,
                                    if is_def { Color32::from_rgb(232, 232, 238) } else { seg_act },
                                    if is_def { contrast_fg(bg) } else { text_primary },
                                    None,
                                    12.0,
                                )
                                .clicked()
                                {
                                    audio.set_output_device(None);
                                    hub.push_toast(loc("Audio output: System Default", "Вывод звука: системное устройство"));
                                }
                                for dev_name in devices.iter().take(6) {
                                    let sel = cur_dev.as_deref() == Some(dev_name.as_str());
                                    let short: String = dev_name.chars().take(26).collect();
                                    let dbg = if sel { Color32::WHITE } else { seg_bg };
                                    if pill_btn(
                                        ui,
                                        ("dev_pick", dev_name.as_str()),
                                        &short,
                                        None,
                                        Vec2::new(96.0, 26.0),
                                        dbg,
                                        if sel { Color32::from_rgb(232, 232, 238) } else { seg_act },
                                        if sel { contrast_fg(dbg) } else { text_primary },
                                        None,
                                        12.0,
                                    )
                                    .clicked()
                                    {
                                        audio.set_output_device(Some(dev_name.clone()));
                                        hub.push_toast(format!("Вывод звука: {short}"));
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            if toggle_row(
                                ui,
                                "set_pause_on_dev_disconnect",
                                loc(
                                    "Pause playback when headphones / audio device disconnects",
                                    "Ставить паузу при отключении наушников / аудиовыхода",
                                ),
                                &mut hub.prefs.pause_on_device_disconnect,
                                accent,
                                text_primary,
                            ) {
                                audio.set_pause_on_device_disconnect(hub.prefs.pause_on_device_disconnect);
                                hub.save_prefs();
                            }
                            ui.add_space(4.0);
                            if toggle_row(
                                ui,
                                "set_auto_skip_errors",
                                loc(
                                    "Auto-skip unavailable tracks (stops after 3 errors in a row)",
                                    "Автопропуск недоступных треков (остановка после 3 ошибок подряд)",
                                ),
                                &mut hub.prefs.auto_skip_errors,
                                accent,
                                text_primary,
                            ) {
                                audio.set_auto_skip_errors(hub.prefs.auto_skip_errors);
                                hub.save_prefs();
                            }

                            ui.add_space(10.0);
                            // Loudness Normalization (EBU R128 / ReplayGain)
                            let mut dsp_norm = audio.dsp_config();
                            let mut norm_changed = toggle_row_with_help(
                                ui,
                                "set_loudness_norm",
                                loc(
                                    "Loudness Normalization (EBU R128 / ReplayGain)",
                                    "Нормализация громкости (EBU R128 / ReplayGain)",
                                ),
                                loc(
                                    "Computes integrated LUFS loudness per track, caches it in SQLite, and smoothly levels all tracks to the target LUFS.",
                                    "Рассчитывает интегральную громкость LUFS (EBU R128), кэширует в SQLite и плавно выравнивает все треки под целевой уровень.",
                                ),
                                &mut dsp_norm.normalize_loudness,
                                accent,
                                text_primary,
                            );
                            if dsp_norm.normalize_loudness {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    let lufs_lbl = format!(
                                        "{}: {:.0} LUFS",
                                        loc("Target", "Цель"),
                                        dsp_norm.target_lufs
                                    );
                                    ui.label(txt_reg(lufs_lbl, 11.8, text_secondary));
                                    if sleek_slider(
                                        ui,
                                        "set_target_lufs_slider",
                                        &mut dsp_norm.target_lufs,
                                        -23.0..=-9.0,
                                        120.0,
                                        accent,
                                    ) {
                                        dsp_norm.target_lufs = dsp_norm.target_lufs.round();
                                        norm_changed = true;
                                    }
                                    for preset_lufs in [-16.0_f32, -14.0, -11.0] {
                                        let act = (dsp_norm.target_lufs - preset_lufs).abs() < 0.4;
                                        if pill_btn(
                                            ui,
                                            ("set_lufs_p", preset_lufs as i32),
                                            &format!("{:.0}", preset_lufs),
                                            None,
                                            Vec2::new(38.0, 22.0),
                                            if act { Color32::WHITE } else { seg_bg },
                                            seg_act,
                                            if act { contrast_fg(Color32::WHITE) } else { text_primary },
                                            None,
                                            6.0,
                                        )
                                        .clicked()
                                        {
                                            dsp_norm.target_lufs = preset_lufs;
                                            norm_changed = true;
                                        }
                                    }
                                    if let Some(cur_lufs) = audio.current_track_lufs() {
                                        ui.label(txt_med(
                                            format!("· Трек: {:.1} LUFS", cur_lufs),
                                            11.0,
                                            accent,
                                        ));
                                    }
                                });
                            }
                            if norm_changed {
                                let _ = hub.api.storage().set_json("dsp_config", &dsp_norm);
                                audio.update_dsp(dsp_norm);
                            }

                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.label(txt_reg(
                                    loc("Performance Profile", "Профиль производительности"),
                                    12.0,
                                    text_secondary,
                                ));
                                let ram_gb = crate::views::onboarding::detect_system_ram_gb();
                                if ram_gb > 0 {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let p_accent = crate::views::onboarding::profile_accent(
                                            hub.prefs.performance_profile,
                                        );
                                        Frame::new()
                                            .fill(c32_with_alpha(p_accent, 22))
                                            .stroke(Stroke::new(1.0, c32_with_alpha(p_accent, 72)))
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::symmetric(8, 2))
                                            .show(ui, |ui| {
                                                ui.label(txt_med(
                                                    format!("{} · {ram_gb} ГБ RAM", hub.prefs.performance_profile.title()),
                                                    10.5,
                                                    text_primary,
                                                ));
                                            });
                                    });
                                }
                            });
                            ui.add_space(4.0);
                            if segmented_bar(
                                ui,
                                &mut hub.prefs.performance_profile,
                                &[
                                    (PerformanceProfile::Classic, "Classic"),
                                    (PerformanceProfile::Lite, "Lite"),
                                    (PerformanceProfile::UltraLite, "Ultra-Lite"),
                                ],
                                seg_bg,
                                seg_act,
                                text_secondary,
                                text_primary,
                                8.0,
                            ) {
                                let prof = hub.prefs.performance_profile;
                                images.set_profile(prof);
                                crate::views::onboarding::apply_profile_to_theme(prof, theme);
                                hub.save_prefs();
                                hub.push_toast(format!("{}: {}", loc("Profile", "Профиль"), prof.title()));
                                theme_changed = true;
                            }
                            let prof_now = hub.prefs.performance_profile;
                            let prof_accent = crate::views::onboarding::profile_accent(prof_now);
                            let prof_summary = match prof_now {
                                PerformanceProfile::Classic => loc(
                                    "60 FPS · covers up to 224 px · 32 textures · GPU Glass & live wave",
                                    "60 FPS · обложки до 224 px · 32 текстуры · GPU-стекло и живая волна",
                                ),
                                PerformanceProfile::Lite => loc(
                                    "30 FPS · covers up to 160 px · 24 textures · no heavy blur shaders",
                                    "30 FPS · обложки до 160 px · 24 текстуры · без тяжёлых шейдеров blur",
                                ),
                                PerformanceProfile::UltraLite => loc(
                                    "20 FPS · covers 64 px · 16 textures · flat minimal UI, lowest RAM",
                                    "20 FPS · обложки 64 px · 16 текстур · плоский интерфейс, минимум ОЗУ",
                                ),
                            };
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (dr, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                                ui.painter().circle_filled(dr.center(), 3.0, prof_accent);
                                ui.label(txt_reg(prof_summary, 11.0, text_secondary));
                            });
                            ui.add_space(8.0);
                            if pill_btn(
                                ui,
                                "replay_onboarding",
                                loc("Show Welcome Wizard again", "Показать экран приветствия снова"),
                                None,
                                Vec2::new(220.0, 28.0),
                                text_secondary,
                                seg_bg,
                                seg_act,
                                Some(card_stroke),
                                8.0,
                            )
                            .clicked()
                            {
                                hub.prefs.onboarding_done = false;
                                hub.save_prefs();
                            }

                            ui.add_space(8.0);
                            ui.label(txt_reg(loc("Player controls are part of the main window", "Плеер встроен в основное окно"), 11.5, text_secondary));

                            // Live Performance HUD (RAM + GPU texture count + instant RAM flush)
                            ui.add_space(10.0);
                            let memory = sampled_ram(ui.ctx(), None);
                            let memory_label = memory.map_or_else(
                                || loc("RAM unavailable", "Память недоступна").to_owned(),
                                |memory| {
                                    let label = if memory.private {
                                        loc("Private RAM", "Приватная RAM")
                                    } else {
                                        loc("Total working set", "Общий рабочий набор")
                                    };
                                    format!("{label} · {:.1} MiB", memory.mib)
                                },
                            );
                            let (tex_cnt, bg_cnt) = images.cache_stats();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(txt_med(
                                    format!("{memory_label} · {} {tex_cnt} · {} {bg_cnt}", loc("Textures", "Текстур"), loc("Backdrop", "Фон")),
                                    11.5,
                                    accent,
                                ));
                                if pill_btn(
                                    ui,
                                    "flush_ram_cache",
                                    loc("Clear RAM", "Очистить RAM"),
                                    None,
                                    Vec2::new(104.0, 24.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                {
                                    images.clear_ram_cache();
                                    hub.push_toast(loc("RAM texture cache cleared", "Кэш текстур RAM очищен"));
                                }
                            });

                            ui.add_space(12.0);
                            ui.label(txt_reg(loc("When clicking ✕ Close button", "При нажатии крестика ✕"), 12.0, text_secondary));
                            ui.add_space(4.0);
                            if segmented_bar(
                                ui,
                                &mut hub.prefs.close_behavior,
                                &[
                                    (CloseBehavior::MinimizeToTray, loc("To Tray", "В трей")),
                                    (CloseBehavior::QuitApp, loc("Exit", "Выход")),
                                    (CloseBehavior::AskEveryTime, loc("Ask", "Спросить")),
                                ],
                                seg_bg,
                                seg_act,
                                text_secondary,
                                text_primary,
                                8.0,
                            ) {
                                hub.save_prefs();
                            }

                            ui.add_space(10.0);
                            let mut auto_w = hub.prefs.autostart_windows;
                            if toggle_row(
                                ui,
                                "pref_autostart",
                                loc("Launch at system startup", "Запускать вместе с системой"),
                                &mut auto_w,
                                accent,
                                text_primary,
                            ) {
                                hub.prefs.autostart_windows = auto_w;
                                let _ = crate::win_dwm::set_windows_autostart(auto_w, hub.prefs.autostart_minimized);
                                hub.save_prefs();
                            }
                            if hub.prefs.autostart_windows {
                                let mut min_w = hub.prefs.autostart_minimized;
                                if toggle_row(
                                    ui,
                                    "pref_autostart_min",
                                    loc("Start minimized to tray", "Запускать свёрнутым в трей"),
                                    &mut min_w,
                                    accent,
                                    text_primary,
                                ) {
                                    hub.prefs.autostart_minimized = min_w;
                                    let _ = crate::win_dwm::set_windows_autostart(true, min_w);
                                    hub.save_prefs();
                                }
                            }
                            #[cfg(target_os = "linux")]
                            {
                                ui.add_space(10.0);
                                let mut ssd = hub.prefs.linux_ssd_decorations;
                                if toggle_row(
                                    ui,
                                    "pref_linux_ssd",
                                    loc(
                                        "System window frame (SSD, restart required)",
                                        "Системная рамка окна (SSD, нужен перезапуск)",
                                    ),
                                    &mut ssd,
                                    accent,
                                    text_primary,
                                ) {
                                    hub.prefs.linux_ssd_decorations = ssd;
                                    hub.save_prefs();
                                }
                            }
                        });

                    ui.add_space(12.0);
                    // Local PC Music Library + Offline Auto-Download + Cache Quota
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0, card_stroke))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                draw_icon(ui.painter(), ir, Icon::HardDrive, text_primary);
                                ui.label(txt_semi(loc("Local PC Music & Offline Cache", "Локальная музыка и Оффлайн"), 14.5, text_primary));
                                help_badge(
                                    ui,
                                    "loc_help",
                                    loc(
                                        "Add PC folders with MP3/FLAC/WAV/M4A files to play them alongside SoundCloud using the same DSP & queue.",
                                        "Добавь папки с MP3/FLAC/WAV/M4A на ПК — слушай их вперемешку с SoundCloud через тот же эквалайзер и Slowed+Reverb.",
                                    ),
                                );
                            });
                            ui.add_space(8.0);


                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if pill_btn(
                                    ui,
                                    "add_local_folder",
                                    loc("Add Music Folder...", "Добавить папку..."),
                                    Some(Icon::Folder),
                                    Vec2::new(146.0, 28.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                    && let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                        let p = dir.to_string_lossy().to_string();
                                        if !hub.prefs.local_music_folders.contains(&p) {
                                            hub.prefs.local_music_folders.push(p);
                                            hub.save_prefs();
                                            hub.rescan_local_tracks_notify();
                                        }
                                    }
                                if pill_btn(
                                    ui,
                                    "rescan_local_btn",
                                    loc("Rescan", "Обновить"),
                                    Some(Icon::Refresh),
                                    Vec2::new(98.0, 28.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                {
                                    hub.rescan_local_tracks_notify();
                                }
                            });

                            if !hub.prefs.local_music_folders.is_empty() {
                                ui.add_space(6.0);
                                let mut remove_idx = None;
                                for (i, folder) in hub.prefs.local_music_folders.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        let short: String = folder.chars().take(42).collect();
                                        ui.label(txt_reg(short, 11.5, text_secondary));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if pill_btn(
                                                ui,
                                                ("rm_ldir", i),
                                                "×",
                                                None,
                                                Vec2::new(26.0, 22.0),
                                                seg_bg,
                                                seg_act,
                                                text_secondary,
                                                None,
                                                6.0,
                                            )
                                            .clicked()
                                            {
                                                remove_idx = Some(i);
                                            }
                                        });
                                    });
                                }
                                if let Some(i) = remove_idx {
                                    hub.prefs.local_music_folders.remove(i);
                                    hub.save_prefs();
                                    hub.rescan_local_tracks();
                                }
                            }

                            ui.add_space(10.0);
                            let storage_ref = hub.api.storage();
                            let cache_mb = cached_bytes.unwrap_or(0) as f64 / (1024.0 * 1024.0);
                            ui.label(txt_reg(
                                format!(
                                    "{}: {:.1} МБ / {} МБ ({})",
                                    loc("Cache size", "Кэш медиа"),
                                    cache_mb,
                                    hub.prefs.cache_quota_mb,
                                    if storage_ref.paths().is_portable { "Portable" } else { "AppData" }
                                ),
                                12.0,
                                text_secondary,
                            ));
                            ui.add_space(4.0);
                            if segmented_bar(
                                ui,
                                &mut hub.prefs.cache_quota_mb,
                                &[(250u32, "250 MB"), (500u32, "500 MB"), (1000u32, "1 GB"), (2000u32, "2 GB")],
                                seg_bg,
                                seg_act,
                                text_secondary,
                                text_primary,
                                7.0,
                            ) {
                                hub.save_prefs();
                                let _ = storage_ref
                                    .enforce_cache_quota((hub.prefs.cache_quota_mb as u64) * 1024 * 1024);
                            }
                        });
                });

                ui.add_space(12.0);

                // =========================================================================
                // Layout and desktop widgets
                // =========================================================================
                ui.vertical(|ui| {
                    // Floating Glass Panels & Transparent Background Card
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0, card_stroke))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(txt_semi(tr("layout.title"), 14.5, text_primary));
                            ui.add_space(8.0);
                            ui.label(txt_reg(tr("layout.bg_mode"), 12.0, text_secondary));
                            ui.add_space(4.0);
                            if segmented_bar(
                                ui,
                                &mut extras.glass_layout.background_mode,
                                &[
                                    (GlassBackgroundMode::TransparentDesktop, &tr("layout.bg_transparent")),
                                    (GlassBackgroundMode::AcrylicGlass, &tr("layout.bg_acrylic")),
                                    (GlassBackgroundMode::Wallpaper, &tr("layout.bg_wallpaper")),
                                ],
                                seg_bg,
                                seg_act,
                                text_secondary,
                                text_primary,
                                7.0,
                            ) {
                                extras.layout_dirty = true;
                            }
                            if extras.glass_layout.background_mode == GlassBackgroundMode::Wallpaper {
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    if pill_btn(
                                        ui,
                                        "set_pick_wp",
                                        loc("Pick photo / GIF / video…", "Выбрать фото / GIF / видео…"),
                                        Some(Icon::Folder),
                                        Vec2::new(210.0, 30.0),
                                        seg_bg,
                                        seg_act,
                                        text_primary,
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
                                        theme.studio.custom_wallpaper =
                                            Some(path.to_string_lossy().into_owned());
                                        theme_changed = true;
                                        hub.push_toast(if animated {
                                            "Зацикленный фон (видео/GIF) применён"
                                        } else {
                                            "Обои применены к фону"
                                        });
                                    }
                                });
                            }
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                if pill_btn(
                                    ui,
                                    "set_clean_bg",
                                    loc("No wallpaper / Clean background", "Без обоев / Чистый фон"),
                                    Some(Icon::Close),
                                    Vec2::new(220.0, 28.0),
                                    Color32::TRANSPARENT,
                                    seg_act,
                                    text_primary,
                                    Some(card_stroke),
                                    8.0,
                                )
                                .clicked()
                                {
                                    extras
                                        .glass_layout
                                        .reset_to_clean_background(&mut theme.studio);
                                    extras.layout_dirty = true;
                                    theme_changed = true;
                                    hub.push_toast(loc(
                                        "Reset to clean solid background",
                                        "Установлен чистый фон без обоев",
                                    ));
                                }
                                if let Some(ref wp) = theme.studio.custom_wallpaper
                                    && let Some(name) = std::path::Path::new(wp).file_name()
                                {
                                    ui.label(txt_reg(
                                        format!("Файл: {}", name.to_string_lossy()),
                                        11.0,
                                        text_secondary,
                                    ));
                                }
                            });

                            ui.add_space(10.0);
                            if toggle_row(
                                ui,
                                "layout_edit_sw",
                                &tr("layout.edit_mode"),
                                &mut extras.glass_layout.edit_mode,
                                accent,
                                text_primary,
                            ) {
                                extras.layout_dirty = true;
                            }

                            ui.add_space(8.0);
                            extras.glass_layout.ensure_all_panels();
                            let mut disable_linked_capsule = false;
                            for &kind in PanelKind::all() {
                                let panel = extras.glass_layout.panel_mut(kind);
                                ui.horizontal(|ui| {
                                    if toggle_row(
                                        ui,
                                        ("pan_vis", kind as u8),
                                        &tr(kind.i18n_key()),
                                        &mut panel.visible,
                                        accent,
                                        text_primary,
                                    ) {
                                        if kind == PanelKind::Queue {
                                            theme.studio.widgets.show_right_sidebar = panel.visible;
                                            theme_changed = true;
                                        }
                                        extras.layout_dirty = true;
                                    }
                                });
                                if panel.visible {
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.0);
                                        for edge in [
                                            DockEdge::Free,
                                            DockEdge::Top,
                                            DockEdge::Bottom,
                                            DockEdge::Left,
                                            DockEdge::Right,
                                        ] {
                                            let act = panel.dock == edge;
                                            let pbg = if act { Color32::WHITE } else { seg_bg };
                                            let pfg = if act { contrast_fg(pbg) } else { text_primary };
                                            if pill_btn(
                                                ui,
                                                ("pan_dock", kind as u8, edge as u8),
                                                &tr(edge.i18n_key()),
                                                None,
                                                Vec2::new(56.0, 22.0),
                                                pbg,
                                                seg_act,
                                                pfg,
                                                None,
                                                10.0,
                                            )
                                            .clicked()
                                            {
                                                panel.dock = edge;
                                                if kind == PanelKind::Player
                                                    && edge != DockEdge::Top
                                                    && theme.studio.player_style == crate::theme::PlayerStyle::TopBar
                                                {
                                                    theme.studio.player_style = crate::theme::PlayerStyle::FloatingIsland;
                                                    theme_changed = true;
                                                }
                                                extras.layout_dirty = true;
                                            }
                                        }
                                    });
                                    if kind == PanelKind::Player {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add_space(8.0);
                                            if ui
                                                .checkbox(
                                                    &mut panel.detached,
                                                    loc("Detach outside window", "Открепить (свободный виджет)"),
                                                )
                                                .changed()
                                            {
                                                if panel.detached {
                                                    disable_linked_capsule = true;
                                                }
                                                extras.layout_dirty = true;
                                            }
                                            if panel.detached
                                                && ui
                                                    .checkbox(
                                                        &mut panel.dynamic_island,
                                                        "Dynamic Island",
                                                    )
                                                    .changed()
                                            {
                                                extras.layout_dirty = true;
                                            }
                                        });
                                    }
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.0);
                                        ui.label(txt_reg(tr("layout.opacity"), 11.0, text_secondary));
                                        if sleek_slider(ui, ("pan_op", kind as u8), &mut panel.opacity, 0.2..=0.98, 86.0, accent) {
                                            extras.layout_dirty = true;
                                        }
                                        ui.label(txt_reg(tr("layout.rounding"), 11.0, text_secondary));
                                        if sleek_slider(ui, ("pan_rnd", kind as u8), &mut panel.rounding, 4.0..=32.0, 72.0, accent) {
                                            extras.layout_dirty = true;
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.0);
                                        ui.label(txt_reg(tr("layout.width"), 11.0, text_secondary));
                                        let mut w_val = panel.custom_extent.unwrap_or(panel.size[0]);
                                        if sleek_slider(ui, ("pan_w", kind as u8), &mut w_val, 170.0..=1180.0, 86.0, accent) {
                                            panel.size[0] = w_val;
                                            panel.custom_extent = Some(w_val);
                                            extras.layout_dirty = true;
                                        }
                                        ui.label(txt_reg(tr("layout.height"), 11.0, text_secondary));
                                        if sleek_slider(ui, ("pan_h", kind as u8), &mut panel.size[1], 44.0..=520.0, 72.0, accent) {
                                            extras.layout_dirty = true;
                                        }
                                    });
                                }
                                ui.add_space(4.0);
                            }
                            if disable_linked_capsule {
                                extras.glass_layout.linked_capsule.enabled = false;
                            }

                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if pill_btn(
                                    ui,
                                    "lay_reset",
                                    &tr("layout.reset"),
                                    Some(Icon::Refresh),
                                    Vec2::new(112.0, 28.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                {
                                    *extras.glass_layout = GlassLayoutState::default();
                                    extras.layout_dirty = true;
                                }
                                if pill_btn(
                                    ui,
                                    "lay_exp",
                                    &tr("layout.export"),
                                    Some(Icon::Download),
                                    Vec2::new(138.0, 28.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                    && let Some(path) = rfd::FileDialog::new()
                                        .set_file_name("rustsound_layout.json")
                                        .add_filter("JSON", &["json"])
                                        .save_file()
                                        && let Ok(js) = extras.glass_layout.export_json() {
                                            let _ = std::fs::write(&path, js);
                                            hub.push_toast(loc("Layout exported", "Раскладка сохранена"));
                                        }
                                if pill_btn(
                                    ui,
                                    "lay_imp",
                                    &tr("layout.import"),
                                    Some(Icon::Folder),
                                    Vec2::new(138.0, 28.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                    && let Some(path) = rfd::FileDialog::new()
                                        .add_filter("JSON", &["json"])
                                        .pick_file()
                                        && let Ok(raw) = std::fs::read_to_string(&path)
                                            && let Ok(loaded) = GlassLayoutState::import_json(&raw) {
                                                *extras.glass_layout = loaded;
                                                extras.layout_dirty = true;
                                                hub.push_toast(loc("Layout imported", "Раскладка загружена"));
                                            }
                            });
                        });

                    ui.add_space(12.0);
                    // Desktop Widgets Card
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0, card_stroke))
                        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(txt_semi(tr("widgets.title"), 14.5, text_primary));
                            ui.add_space(4.0);
                            ui.label(txt_reg(tr("widgets.desc"), 11.5, text_secondary));
                            ui.add_space(10.0);

                            for (id_s, lbl, wcfg) in [
                                ("dw_np", tr("widgets.now_playing"), &mut extras.desktop_widgets.now_playing),
                                ("dw_lyr", loc("Widget «Karaoke Lyrics»", "Виджет «Караоке-текст»").to_string(), &mut extras.desktop_widgets.lyrics),
                                ("dw_vis", tr("widgets.visualizer"), &mut extras.desktop_widgets.visualizer),
                                ("dw_st", tr("widgets.stats"), &mut extras.desktop_widgets.stats),
                            ] {
                                if toggle_row(ui, id_s, &lbl, &mut wcfg.enabled, accent, text_primary) {
                                    extras.widgets_dirty = true;
                                }
                                if wcfg.enabled {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add_space(10.0);
                                        ui.label(txt_reg(tr("layout.opacity"), 11.0, text_secondary));
                                        if sleek_slider(ui, (id_s, "op"), &mut wcfg.opacity, 0.2..=0.96, 86.0, accent) {
                                            extras.widgets_dirty = true;
                                        }
                                        if segmented_bar(
                                            ui,
                                            &mut wcfg.layer,
                                            &[
                                                (WidgetLayer::Desktop, loc("Desktop", "Стол")),
                                                (WidgetLayer::AlwaysOnTop, loc("Top", "Поверх")),
                                                (WidgetLayer::Normal, loc("Normal", "Обычн.")),
                                            ],
                                            seg_bg,
                                            seg_act,
                                            text_secondary,
                                            text_primary,
                                            6.0,
                                        ) {
                                            wcfg.always_on_top = wcfg.layer == WidgetLayer::AlwaysOnTop;
                                            extras.widgets_dirty = true;
                                        }
                                        if ui
                                            .checkbox(&mut wcfg.click_through, loc("Ghost (Ctrl+Shift+T)", "Призрак"))
                                            .changed()
                                        {
                                            extras.widgets_dirty = true;
                                        }
                                    });
                                }
                                ui.add_space(6.0);
                            }
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                if pill_btn(
                                    ui,
                                    "dw_hide_all",
                                    loc("Hide all", "Скрыть все"),
                                    Some(Icon::Close),
                                    Vec2::new(112.0, 26.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                {
                                    extras.desktop_widgets.disable_all();
                                    crate::widgets_desktop::clear_all_widget_style_caches();
                                    extras.widgets_dirty = true;
                                }
                                if pill_btn(
                                    ui,
                                    "dw_reset_pos",
                                    loc("Reset positions", "Сбросить позиции"),
                                    Some(Icon::Refresh),
                                    Vec2::new(146.0, 26.0),
                                    seg_bg,
                                    seg_act,
                                    text_primary,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                {
                                    extras.desktop_widgets.reset_positions();
                                    crate::widgets_desktop::clear_all_widget_style_caches();
                                    extras.widgets_dirty = true;
                                    hub.push_toast(loc(
                                        "Widget positions reset",
                                        "Позиции виджетов сброшены",
                                    ));
                                }
                            });
                        });
                });

                ui.add_space(12.0);

                // =========================================================================
                // СЕТЕВОЕ АНТИ-БЛОК ЯДРО (РФ БЕЗ VPN / ZAPRET)
                // =========================================================================
                render_network_card(
                    ui,
                    hub,
                    accent,
                    card_bg,
                    card_stroke,
                    text_primary,
                    text_secondary,
                    rounding,
                    seg_bg,
                    seg_act,
                );

                ui.add_space(12.0);

                settings_section(card_bg, card_stroke, rounding)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(txt_semi(loc("Integrations", "Интеграции"), 15.0, text_primary));
                        ui.add_space(8.0);
                        if toggle_row(
                            ui,
                            "set_discord",
                            &tr("settings.discord"),
                            discord_enabled,
                            accent,
                            text_primary,
                        ) {
                            audio.set_discord_enabled(*discord_enabled);
                            let _ = hub.api.storage().set_json("discord_rpc", discord_enabled);
                        }
                        ui.add_space(8.0);
                        if *discord_enabled {
                            if let Some(track) = audio.snapshot().current_track {
                                ui.label(txt_med(format!("{} · {}", track.title, track.user.display_name()), 13.0, text_primary));
                            }
                            use rc_audio::discord::DiscordStatus;
                            let label = match audio.discord_status() {
                                DiscordStatus::Disabled => loc("Disabled", "Выключено"),
                                DiscordStatus::Waiting => loc("Waiting for desktop Discord", "Ожидание настольного Discord"),
                                DiscordStatus::Ready => loc("Discord connected", "Discord подключён"),
                                DiscordStatus::Active => loc("Activity accepted by Discord", "Discord принял активность"),
                                DiscordStatus::Rejected => loc("Discord rejected the connection or activity", "Discord отклонил подключение или активность"),
                            };
                            ui.label(txt_reg(label, 12.0, text_secondary));
                            ui.add_space(8.0);
                        }
                        ui.add_space(10.0);
                        ui.label(txt_reg(tr("settings.scrobble"), 11.5, text_secondary));
                        ui.add_space(3.0);
                        Frame::new()
                            .fill(seg_bg)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                let lb_resp = ui.add(
                                    TextEdit::singleline(extras.listenbrainz_token)
                                        .password(true)
                                        .frame(Frame::NONE)
                                        .font(font_regular(12.0))
                                        .hint_text("ListenBrainz user token...")
                                        .desired_width((ui.available_width() - 96.0).max(120.0)),
                                );
                                let lb_enter = lb_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let lb_dirty_id = egui::Id::unique("lb_token_dirty");
                                let mut lb_dirty: bool = ui
                                    .ctx()
                                    .data_mut(|d| d.get_temp::<bool>(lb_dirty_id).unwrap_or(false));
                                if lb_resp.changed() {
                                    lb_dirty = true;
                                }
                                let lb_save_clicked = ui.horizontal(|ui| {
                                    pill_btn(
                                        ui,
                                        "save_lb_token",
                                        loc("Apply", "Применить"),
                                        None,
                                        Vec2::new(86.0, 22.0),
                                        if lb_dirty { accent } else { seg_bg },
                                        seg_act,
                                        if lb_dirty { contrast_fg(accent) } else { text_secondary },
                                        None,
                                        6.0,
                                    )
                                    .clicked()
                                }).inner;
                                if (lb_dirty && (lb_resp.lost_focus() || lb_enter)) || lb_save_clicked {
                                    lb_dirty = false;
                                    if audio
                                        .set_listenbrainz_token(Some(extras.listenbrainz_token.clone()))
                                        .is_err()
                                    {
                                        ui.label(loc(
                                            "Could not save credentials",
                                            "Не удалось сохранить учётные данные",
                                        ));
                                    } else {
                                        hub.push_toast(loc(
                                            "ListenBrainz token saved",
                                            "Токен ListenBrainz сохранён",
                                        ));
                                    }
                                }
                                ui.ctx().data_mut(|d| d.insert_temp(lb_dirty_id, lb_dirty));
                            });

                        ui.add_space(10.0);
                        let mut lfm = audio.lastfm_config();
                        let lfm_draft_id = egui::Id::unique("lastfm_creds_draft");
                        let mut lfm_draft: (String, String, String, bool) = ui.ctx().data_mut(|d| {
                            d.get_temp_mut_or_insert_with(lfm_draft_id, || {
                                (
                                    lfm.api_key.clone(),
                                    lfm.api_secret.clone(),
                                    lfm.session_key.clone(),
                                    false,
                                )
                            })
                            .clone()
                        });
                        let mut lfm_commit = toggle_row(
                            ui,
                            "set_lastfm_on",
                            "Last.fm Scrobbling",
                            &mut lfm.enabled,
                            accent,
                            text_primary,
                        );
                        if lfm.enabled {
                            let mut any_blur_or_enter = false;
                            for (hint, val, secret) in [
                                ("Last.fm API Key", &mut lfm_draft.0, false),
                                ("Last.fm API Secret", &mut lfm_draft.1, true),
                                ("Last.fm Session Key (sk)", &mut lfm_draft.2, true),
                            ] {
                                ui.add_space(3.0);
                                Frame::new()
                                    .fill(seg_bg)
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .show(ui, |ui| {
                                        let r = ui.add(
                                            TextEdit::singleline(val)
                                                .password(secret)
                                                .frame(Frame::NONE)
                                                .font(font_regular(11.5))
                                                .hint_text(hint)
                                                .desired_width(ui.available_width()),
                                        );
                                        if r.changed() {
                                            lfm_draft.3 = true;
                                        }
                                        if r.lost_focus()
                                            || (r.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                                        {
                                            any_blur_or_enter = true;
                                        }
                                    });
                            }
                            ui.add_space(4.0);
                            if pill_btn(
                                ui,
                                "save_lfm_creds",
                                loc("Apply Last.fm", "Применить Last.fm"),
                                None,
                                Vec2::new(132.0, 24.0),
                                if lfm_draft.3 { accent } else { seg_bg },
                                seg_act,
                                if lfm_draft.3 {
                                    contrast_fg(accent)
                                } else {
                                    text_secondary
                                },
                                None,
                                6.0,
                            )
                            .clicked()
                                || (lfm_draft.3 && any_blur_or_enter)
                            {
                                lfm_commit = true;
                            }
                        }
                        if lfm_commit {
                            lfm.api_key = lfm_draft.0.clone();
                            lfm.api_secret = lfm_draft.1.clone();
                            lfm.session_key = lfm_draft.2.clone();
                            lfm_draft.3 = false;
                            if audio.set_lastfm_config(lfm).is_err() {
                                ui.label(loc(
                                    "Could not save credentials",
                                    "Не удалось сохранить учётные данные",
                                ));
                            } else {
                                hub.push_toast(loc(
                                    "Last.fm settings saved",
                                    "Настройки Last.fm сохранены",
                                ));
                            }
                        }
                        ui.ctx().data_mut(|d| d.insert_temp(lfm_draft_id, lfm_draft));

                        ui.add_space(12.0);
                        let mut obs_cfg = audio.streamer_overlay_config();
                        let mut obs_changed = toggle_row(
                            ui,
                            "set_streamer_obs",
                            loc(
                                "Streamer Mode (OBS Browser Overlay)",
                                "Режим стримера (OBS Overlay localhost)",
                            ),
                            &mut obs_cfg.enabled,
                            accent,
                            text_primary,
                        );
                        if obs_cfg.enabled {
                            let obs_url = format!("http://127.0.0.1:{}/overlay", obs_cfg.port);
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(txt_reg("Порт:", 11.5, text_secondary));
                                let draft_id = egui::Id::unique("obs_overlay_port_draft");
                                let mut port_str: String = ui.ctx().data_mut(|d| {
                                    d.get_temp_mut_or_insert_with(draft_id, || {
                                        obs_cfg.port.to_string()
                                    })
                                    .clone()
                                });
                                let resp = ui.add(
                                    TextEdit::singleline(&mut port_str).desired_width(64.0),
                                );
                                let enter = resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if resp.changed() {
                                    port_str.retain(|c| c.is_ascii_digit());
                                    if port_str.len() > 5 {
                                        port_str.truncate(5);
                                    }
                                }
                                if resp.lost_focus() || enter {
                                    if let Ok(p) = port_str.trim().parse::<u16>()
                                        && p >= 1024
                                    {
                                        if p != obs_cfg.port {
                                            obs_cfg.port = p;
                                            obs_changed = true;
                                        }
                                        port_str = p.to_string();
                                    } else {
                                        port_str = obs_cfg.port.to_string();
                                        hub.push_toast(loc(
                                            "OBS port must be between 1024 and 65535",
                                            "Порт OBS должен быть от 1024 до 65535",
                                        ));
                                    }
                                }
                                ui.ctx().data_mut(|d| d.insert_temp(draft_id, port_str));
                                if pill_btn(
                                    ui,
                                    "copy_obs_url",
                                    "Копировать URL OBS",
                                    None,
                                    Vec2::new(136.0, 24.0),
                                    seg_bg,
                                    seg_act,
                                    accent,
                                    None,
                                    6.0,
                                )
                                .clicked()
                                {
                                    ui.ctx().copy_text(obs_url.clone());
                                    hub.push_toast(format!("Скопировано: {obs_url}"));
                                }
                            });
                            ui.label(txt_reg(
                                format!("OBS Browser Source: {obs_url} · JSON: /now.json"),
                                10.5,
                                text_secondary,
                            ));
                            ui.add_space(6.0);
                            obs_changed |= toggle_row(
                                ui,
                                "set_obs_ctrl_api",
                                loc(
                                    "Local HTTP/JSON Control API (127.0.0.1 only)",
                                    "Локальный HTTP/JSON API управления (только 127.0.0.1)",
                                ),
                                &mut obs_cfg.enable_control_api,
                                accent,
                                text_primary,
                            );
                            if obs_cfg.enable_control_api {
                                let tok_draft_id = egui::Id::unique("obs_api_token_draft");
                                let mut tok_str: String = ui.ctx().data_mut(|d| {
                                    d.get_temp_mut_or_insert_with(tok_draft_id, || {
                                        obs_cfg.api_token.clone().unwrap_or_default()
                                    })
                                    .clone()
                                });
                                ui.add_space(3.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(txt_reg(
                                        loc("API Token (optional):", "Токен API (опц.):"),
                                        11.0,
                                        text_secondary,
                                    ));
                                    let tok_r = ui.add(
                                        TextEdit::singleline(&mut tok_str)
                                            .password(true)
                                            .hint_text(loc("No token (open on localhost)", "Без токена"))
                                            .desired_width(140.0),
                                    );
                                    let tok_enter = tok_r.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    if tok_r.lost_focus() || tok_enter {
                                        let next_tok = {
                                            let t = tok_str.trim();
                                            if t.is_empty() { None } else { Some(t.to_string()) }
                                        };
                                        if next_tok != obs_cfg.api_token {
                                            obs_cfg.api_token = next_tok;
                                            obs_changed = true;
                                        }
                                    }
                                    if pill_btn(
                                        ui,
                                        "gen_obs_tok",
                                        loc("Generate", "Сгенерировать"),
                                        None,
                                        Vec2::new(104.0, 22.0),
                                        seg_bg,
                                        seg_act,
                                        text_primary,
                                        None,
                                        6.0,
                                    )
                                    .clicked()
                                    {
                                        let nanos = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map(|d| d.as_nanos())
                                            .unwrap_or(1);
                                        let generated = format!(
                                            "rs_{:016x}",
                                            (nanos as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                                                ^ (std::process::id() as u64)
                                        );
                                        tok_str = generated.clone();
                                        obs_cfg.api_token = Some(generated.clone());
                                        obs_changed = true;
                                        ui.ctx().copy_text(generated);
                                        hub.push_toast(loc(
                                            "API token generated and copied",
                                            "Токен API создан и скопирован",
                                        ));
                                    }
                                });
                                ui.ctx().data_mut(|d| d.insert_temp(tok_draft_id, tok_str));
                                ui.label(txt_reg(
                                    "Endpoints: GET /api/status · POST /api/toggle, /api/next, /api/prev, /api/volume?value=0.8, /api/eq",
                                    10.2,
                                    text_secondary,
                                ));
                            }
                        }
                        if obs_changed {
                            audio.set_streamer_overlay_config(obs_cfg);
                        }

                        ui.add_space(8.0);
                        ui.label(txt_reg(
                            if cfg!(target_os = "windows") {
                                loc(
                                    "Windows media controls, taskbar progress and global hotkeys",
                                    "Системное управление медиа, прогресс в панели задач и глобальные горячие клавиши",
                                )
                            } else {
                                loc(
                                    "MPRIS2 media controls, taskbar progress and global hotkeys",
                                    "Управление медиа MPRIS2, прогресс в панели задач и глобальные горячие клавиши",
                                )
                            },
                            12.0,
                            text_secondary,
                        ));
                    });

                ui.add_space(12.0);

                settings_section(card_bg, card_stroke, rounding)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(txt_semi(loc("Storage", "Хранилище"), 15.0, text_primary));
                        ui.add_space(8.0);
                        if toggle_row(
                            ui,
                            "auto_trim_ram_cache",
                            loc("Manage image memory automatically", "Автоматическая очистка кэша в RAM"),
                            &mut hub.prefs.auto_trim_ram_cache,
                            accent,
                            text_primary,
                        ) {
                            hub.save_prefs();
                        }
                        ui.label(txt_reg(
                            if cfg!(target_os = "windows") {
                                loc(
                                    "Frees old artwork when the cache grows or Windows is low on memory.",
                                    "Освобождает старые обложки, когда кэш растёт или Windows не хватает памяти.",
                                )
                            } else {
                                loc(
                                    "Frees old artwork when the cache grows or the system is low on memory.",
                                    "Освобождает старые обложки, когда кэш растёт или системе не хватает памяти.",
                                )
                            },
                            12.0,
                            text_secondary,
                        ));
                        ui.add_space(8.0);
                        let storage_ref = hub.api.storage();
                        let paths = storage_ref.paths();
                        let cache_mb = cached_bytes.unwrap_or(0) as f64 / (1024.0 * 1024.0);
                        ui.label(txt_reg(
                            format!(
                                "{} · Кэш медиа: {:.1} МБ",
                                if paths.is_portable { "Portable" } else { "AppData" },
                                cache_mb
                            ),
                            12.0,
                            text_secondary,
                        ));
                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            if pill_btn(
                                ui,
                                "clear_cache_btn",
                                loc("Clear Cache", "Очистить кэш"),
                                Some(Icon::Trash),
                                Vec2::new(135.0, 28.0),
                                seg_bg,
                                seg_act,
                                text_primary,
                                None,
                                8.0,
                            )
                            .clicked()
                            {
                                hub.clear_media_cache_bg();
                            }
                            if pill_btn(
                                ui,
                                "open_mp3_dir",
                                loc("Downloads Folder", "Папка загрузок"),
                                Some(Icon::Folder),
                                Vec2::new(136.0, 28.0),
                                seg_bg,
                                seg_act,
                                text_primary,
                                None,
                                8.0,
                            )
                            .clicked()
                                && let Err(error) = crate::platform::open_directory(&paths.downloads_dir)
                            {
                                hub.push_toast(format!(
                                    "{}: {error}",
                                    loc("Could not open downloads", "Не удалось открыть папку загрузок")
                                ));
                            }
                            if pill_btn(
                                ui,
                                "exp_likes_json",
                                "Экспорт JSON",
                                Some(Icon::Download),
                                Vec2::new(118.0, 28.0),
                                seg_bg,
                                seg_act,
                                text_primary,
                                None,
                                8.0,
                            )
                            .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .set_file_name("rustsound_likes.json")
                                    .add_filter("JSON", &["json"])
                                    .save_file()
                                    && let Ok(js) = rc_core::export_tracks_json(&hub.likes) {
                                        let _ = std::fs::write(&path, js);
                                        hub.push_toast(format!("Сохранено {} треков (JSON)", hub.likes.len()));
                                    }
                            if pill_btn(
                                ui,
                                "exp_likes_m3u8",
                                "Экспорт M3U8",
                                Some(Icon::Download),
                                Vec2::new(122.0, 28.0),
                                seg_bg,
                                seg_act,
                                text_primary,
                                None,
                                8.0,
                            )
                            .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .set_file_name("rustsound_likes.m3u8")
                                    .add_filter("M3U8", &["m3u8", "m3u"])
                                    .save_file()
                                {
                                    let m3u = rc_core::export_tracks_m3u8(&hub.likes);
                                    let _ = std::fs::write(&path, m3u);
                                    hub.push_toast(format!("Сохранено {} треков (M3U8)", hub.likes.len()));
                                }
                            if pill_btn(
                                ui,
                                "imp_likes_file",
                                "Импорт JSON",
                                Some(Icon::Folder),
                                Vec2::new(136.0, 28.0),
                                seg_bg,
                                seg_act,
                                text_primary,
                                None,
                                8.0,
                            )
                            .clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter("RustSound JSON", &["json"])
                                    .pick_file()
                                    && let Ok(raw) = std::fs::read_to_string(&path) {
                                        if let Ok(list) = rc_core::import_tracks_json(&raw) {
                                            let n = list.len();
                                            for tr in list {
                                                if !hub.likes.iter().any(|x| x.id == tr.id) {
                                                    hub.likes.push(tr);
                                                }
                                            }
                                            hub.push_toast(format!("Импортировано {n} треков из JSON"));
                                        } else {
                                            hub.push_toast("Файл не похож на экспорт RustSound в JSON".to_string());
                                        }
                                    }
                        });
                    });

                ui.add_space(12.0);

                settings_section(card_bg, card_stroke, rounding)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let import_hdr = ui.label(txt_semi(loc("Import music", "Импорт музыки"), 15.0, text_primary));
                        if std::mem::take(&mut hub.import_focus_requested) {
                            import_hdr.scroll_to_me(Some(egui::Align::TOP));
                        }
                        ui.add_space(6.0);
                        ui.label(txt_reg("Spotify · Яндекс Музыка · VK Музыка · Deezer · YouTube Music", 11.5, text_secondary));
                        ui.add_space(4.0);
                        ui.label(txt_reg(
                            loc(
                                "VK Music: 1) Share → copy link to a public playlist. 2) If VK hides tracks behind login/JS, paste «Artist - Title» lines below or export CSV/M3U.",
                                "Как перенести из VK Музыки: 1) «Поделиться» → скопируй ссылку на публичный плейлист. 2) Если плейлист закрыт или не грузится без входа, вставь список «Исполнитель - Трек» ниже или загрузи CSV/M3U.",
                            ),
                            11.5,
                            text_secondary,
                        ));
                        ui.add_space(8.0);
                        let ready = !hub.import_running && hub.import_review.is_none();
                        ui.label(txt_med(loc("Public link", "Публичная ссылка"), 12.0, text_primary));
                        let response = ui.add_enabled(ready,
                            TextEdit::singleline(&mut hub.import_playlist_url)
                                .font(font_regular(13.0))
                                .margin(Margin::symmetric(10, 7))
                                .hint_text(loc("Paste playlist or VK track URL", "Вставь ссылку на плейлист или трек VK"))
                                .desired_width(ui.available_width()));
                        if response.changed() { hub.import_error = None; }
                        let submit = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let valid = !hub.import_playlist_url.trim().is_empty();
                        ui.add_space(5.0);
                        let button = egui::Button::new(txt_semi(
                            if hub.import_running { loc("Searching…", "Поиск треков…") } else { loc("Find on SoundCloud", "Найти в SoundCloud") },
                            12.5, if ready && valid { contrast_fg(accent) } else { text_secondary }))
                            .fill(if ready && valid { accent } else { seg_bg })
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(162.0, 32.0));
                        if (ui.add_enabled(ready && valid, button).clicked() || submit) && ready && valid {
                            hub.start_external_playlist_import();
                        }
                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(txt_med(
                            loc("Paste track list (text)", "Вставить списком (текст)"),
                            12.0,
                            text_primary,
                        ));
                        let text_resp = ui.add_enabled(
                            ready,
                            TextEdit::multiline(&mut hub.import_text_list)
                                .font(font_regular(12.5))
                                .desired_rows(4)
                                .desired_width(ui.available_width())
                                .hint_text(loc(
                                    "Artist - Track\nOne song per line (up to 1000)",
                                    "Исполнитель - Трек\nПо одной песне на строку (до 1000)",
                                )),
                        );
                        if text_resp.changed() {
                            hub.import_error = None;
                        }
                        let text_valid = !hub.import_text_list.trim().is_empty();
                        ui.add_space(5.0);
                        if ui
                            .add_enabled(
                                ready && text_valid,
                                egui::Button::new(txt_semi(
                                    loc("Match text list", "Найти список в SoundCloud"),
                                    12.5,
                                    if ready && text_valid {
                                        contrast_fg(accent)
                                    } else {
                                        text_secondary
                                    },
                                ))
                                .fill(if ready && text_valid { accent } else { seg_bg })
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(186.0, 32.0)),
                            )
                            .clicked()
                        {
                            hub.start_plain_text_import();
                        }
                        if hub.import_running {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(txt_reg(loc("Matching tracks…", "Сопоставляем треки…"), 11.5, text_secondary));
                            });
                        }
                        if let Some(error) = &hub.import_error {
                            ui.add_space(4.0);
                            ui.label(txt_reg(error.as_str(), 12.0, text_primary));
                        }
                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(txt_med(loc("Import a file", "Импорт из файла"), 12.0, text_primary));
                        ui.label(txt_reg(loc(
                            "Use a track list with artist and title for Apple Music, Tidal or restricted playlists. YouTube links require an API key.",
                            "Для Apple Music, Tidal и закрытых плейлистов — файл с названиями и исполнителями. Для ссылок YouTube нужен API-ключ."), 11.5, text_secondary));
                        if ui.add_enabled(ready, egui::Button::new(txt_med(
                            loc("Choose M3U / CSV / TSV", "Выбрать M3U / CSV / TSV"), 12.0, text_primary))
                            .fill(seg_act).corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(162.0, 32.0))).clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter("Playlists", &["m3u", "m3u8", "csv", "tsv"])
                                .pick_file()
                        {
                            hub.start_playlist_file_import(path);
                        }
                    });

                ui.add_space(12.0);

                settings_section(card_bg, card_stroke, rounding)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(txt_semi(loc("Player", "Плеер"), 15.0, text_primary));
                        ui.add_space(8.0);
                        if toggle_row(
                            ui,
                            "settings_center_playback_controls",
                            loc("Center playback controls", "Кнопки воспроизведения по центру"),
                            &mut hub.prefs.center_player_controls,
                            accent,
                            text_primary,
                        ) {
                            hub.save_prefs();
                        }
                    });
                ui.add_space(14.0);

                let ui_mode_label = match theme.mode {
                    UiMode::CustomGlassStudio => "Glass Studio",
                    _ => "Classic",
                };
                render_diagnostics_card(
                    ui,
                    hub,
                    audio,
                    extras.perf,
                    ui_mode_label,
                    accent,
                    card_bg,
                    card_stroke,
                    text_primary,
                    text_secondary,
                    rounding,
                    seg_bg,
                    seg_act,
                );
                ui.add_space(16.0);

                // Bottom row: YooMoney support button (left) + Telegram community button (right)
                const YOOMONEY_URL: &str = "https://yoomoney.ru/to/4100119625191730";
                const TELEGRAM_URL: &str = "https://t.me/rustsound";
                let btn_h = 42.0;
                let btn_gap = 12.0;
                let icon_sz = 20.0;
                let icon_gap = 9.0;
                let yoo_label = loc("Support developer", "Поддержать разработчика");
                let tg_label = loc("Our community", "Наше сообщество");
                let yoo_galley_w = ui
                    .painter()
                    .layout_no_wrap(yoo_label.to_string(), font_semibold(13.5), Color32::WHITE)
                    .size()
                    .x;
                let tg_galley_w = ui
                    .painter()
                    .layout_no_wrap(tg_label.to_string(), font_semibold(13.5), Color32::WHITE)
                    .size()
                    .x;
                let min_btn_w = (yoo_galley_w.max(tg_galley_w) + icon_sz + icon_gap + 32.0).max(200.0);
                let avail_w = ui.available_width();
                let stacked = avail_w < min_btn_w * 2.0 + btn_gap;
                let btn_w = if stacked {
                    avail_w.min(320.0)
                } else {
                    ((avail_w - btn_gap) * 0.5).clamp(min_btn_w, min_btn_w.max(268.0))
                };

                let render_yoomoney_btn = |ui: &mut Ui, hub: &mut DataHub, w: f32| {
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(w, btn_h), Sense::click());
                    let base = Color32::from_rgb(139, 63, 253); // #8B3FFD YooMoney brand violet
                    let hover = Color32::from_rgb(156, 88, 255);
                    let active = Color32::from_rgb(118, 44, 228);
                    let bg = if resp.is_pointer_button_down_on() {
                        active
                    } else if resp.hovered() {
                        hover
                    } else {
                        base
                    };
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    ui.painter().rect_filled(rect, CornerRadius::same(11), bg);
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(11),
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(
                                255,
                                255,
                                255,
                                if resp.hovered() { 72 } else { 38 },
                            ),
                        ),
                        egui::StrokeKind::Inside,
                    );
                    let label_text = loc("Support developer", "Поддержать разработчика");
                    let galley = ui.painter().layout_no_wrap(
                        label_text.to_string(),
                        font_semibold(13.5),
                        Color32::WHITE,
                    );
                    let icon_sz = 20.0;
                    let gap = 9.0;
                    let total_w = icon_sz + gap + galley.size().x;
                    let start_x = rect.center().x - total_w * 0.5;
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(start_x + icon_sz * 0.5, rect.center().y),
                        Vec2::splat(icon_sz),
                    );
                    crate::icons::draw_yoomoney_icon(
                        ui.painter(),
                        icon_rect,
                        Color32::WHITE,
                        bg,
                    );
                    let text_pos = Pos2::new(
                        start_x + icon_sz + gap,
                        rect.center().y - galley.size().y * 0.5,
                    );
                    ui.painter().galley(text_pos, galley, Color32::WHITE);
                    if resp.on_hover_text(YOOMONEY_URL).clicked()
                        && !crate::win_dwm::open_support_url(YOOMONEY_URL)
                    {
                        hub.push_toast(loc(
                            "Could not open browser. Link copied.",
                            "Не удалось открыть браузер. Ссылка скопирована.",
                        ));
                        ui.ctx().copy_text(YOOMONEY_URL.to_string());
                    }
                };

                let render_telegram_btn = |ui: &mut Ui, hub: &mut DataHub, w: f32| {
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(w, btn_h), Sense::click());
                    let base = Color32::from_rgb(42, 171, 238); // #2AABEE Telegram brand blue
                    let hover = Color32::from_rgb(55, 184, 245); // #37B8F5
                    let active = Color32::from_rgb(30, 150, 209); // #1E96D1
                    let bg = if resp.is_pointer_button_down_on() {
                        active
                    } else if resp.hovered() {
                        hover
                    } else {
                        base
                    };
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    ui.painter().rect_filled(rect, CornerRadius::same(11), bg);
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(11),
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(
                                255,
                                255,
                                255,
                                if resp.hovered() { 76 } else { 42 },
                            ),
                        ),
                        egui::StrokeKind::Inside,
                    );
                    let label_text = loc("Our community", "Наше сообщество");
                    let galley = ui.painter().layout_no_wrap(
                        label_text.to_string(),
                        font_semibold(13.5),
                        Color32::WHITE,
                    );
                    let icon_sz = 20.0;
                    let gap = 9.0;
                    let total_w = icon_sz + gap + galley.size().x;
                    let start_x = rect.center().x - total_w * 0.5;
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(start_x + icon_sz * 0.5, rect.center().y),
                        Vec2::splat(icon_sz),
                    );
                    crate::icons::draw_telegram_icon(
                        ui.painter(),
                        icon_rect,
                        Color32::WHITE,
                        bg,
                    );
                    let text_pos = Pos2::new(
                        start_x + icon_sz + gap,
                        rect.center().y - galley.size().y * 0.5,
                    );
                    ui.painter().galley(text_pos, galley, Color32::WHITE);
                    if resp.on_hover_text(TELEGRAM_URL).clicked()
                        && !crate::win_dwm::open_community_url(TELEGRAM_URL)
                    {
                        hub.push_toast(loc(
                            "Could not open browser. Link copied.",
                            "Не удалось открыть браузер. Ссылка скопирована.",
                        ));
                        ui.ctx().copy_text(TELEGRAM_URL.to_string());
                    }
                };

                if stacked {
                    ui.vertical_centered(|ui| {
                        render_yoomoney_btn(ui, hub, btn_w);
                        ui.add_space(10.0);
                        render_telegram_btn(ui, hub, btn_w);
                    });
                } else {
                    let row_w = btn_w * 2.0 + btn_gap;
                    let pad_left = ((avail_w - row_w) * 0.5).max(0.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(pad_left);
                        render_yoomoney_btn(ui, hub, btn_w);
                        ui.add_space(btn_gap);
                        render_telegram_btn(ui, hub, btn_w);
                    });
                }
                ui.add_space(22.0);
            });
    });

    render_import_review(ui.ctx(), hub);
    theme_changed
}

pub(super) fn settings_section(bg: Color32, border: Color32, rounding: f32) -> Frame {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(rounding.clamp(8.0, 12.0) as u8))
        .inner_margin(Margin::same(18))
}

fn render_import_review(ctx: &egui::Context, hub: &mut DataHub) {
    let Some(report) = &mut hub.import_review else {
        return;
    };
    let mut lookup = None;
    let mut retry_failed = false;
    let mut closed = false;
    let mut create = None;
    let busy = hub.import_lookup.is_some();
    let filter_id = egui::Id::unique("playlist_import_filter_tab");
    let mut filter_tab: u8 = ctx.data_mut(|d| *d.get_temp_mut_or(filter_id, 0u8));

    egui::Window::new(loc("Review matches", "Проверка совпадений"))
        .id(egui::Id::unique("playlist_import_review"))
        .collapsible(false)
        .default_width(640.0)
        .show(ctx, |ui| {
            let count = report.rows.iter().filter(|row| row.selected.is_some()).count();
            let ambiguous = report
                .rows
                .iter()
                .filter(|row| !row.lookup_failed && row.selected.is_none() && !row.candidates.is_empty())
                .count();
            let missing = report
                .rows
                .iter()
                .filter(|row| row.candidates.is_empty() && !row.lookup_failed)
                .count();
            let failed = report.rows.iter().filter(|row| row.lookup_failed).count();
            ui.label(format!(
                "Выбрано {count} · неоднозначных {ambiguous} · не найдено {missing} · ошибки сети {failed} · проверено {} из {}",
                report.rows.len(),
                report.total_found
            ));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut filter_tab, 0, format!("Все ({})", report.rows.len()));
                ui.selectable_value(&mut filter_tab, 1, format!("Неоднозначные ({ambiguous})"));
                ui.selectable_value(&mut filter_tab, 2, format!("Не найдено ({missing})"));
                ui.selectable_value(&mut filter_tab, 3, format!("Ошибки сети ({failed})"));
                if failed > 0
                    && ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(loc(
                                "Retry errors only",
                                "Повторить только ошибки",
                            )),
                        )
                        .clicked()
                {
                    retry_failed = true;
                }
            });
            ui.add_space(4.0);
            ui.label(loc("Playlist name", "Название плейлиста"));
            ui.text_edit_singleline(&mut hub.import_name);
            let visible_indices: Vec<usize> = report
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| match filter_tab {
                    1 => !row.lookup_failed && row.selected.is_none() && !row.candidates.is_empty(),
                    2 => !row.lookup_failed && row.candidates.is_empty(),
                    3 => row.lookup_failed,
                    _ => true,
                })
                .map(|(i, _)| i)
                .collect();
            egui::ScrollArea::vertical().max_height(380.0).show_rows(
                ui,
                64.0,
                visible_indices.len(),
                |ui, range| {
                    for &index in &visible_indices[range] {
                        let row = &mut report.rows[index];
                        ui.push_id(index, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut row.query).desired_width(260.0));
                                if ui.add_enabled(!busy, egui::Button::new("Найти")).clicked() {
                                    lookup = Some((index, row.query.clone()));
                                }
                                if row.lookup_failed {
                                    ui.label(txt_reg(
                                        loc("Network error", "Ошибка сети"),
                                        11.0,
                                        Color32::from_rgb(248, 113, 113),
                                    ));
                                } else if row.selected.is_none() && !row.candidates.is_empty() {
                                    ui.label(txt_reg(
                                        loc("Ambiguous", "Нужен выбор"),
                                        11.0,
                                        Color32::from_rgb(245, 180, 65),
                                    ));
                                }
                            });
                            let label = row
                                .selected
                                .and_then(|id| row.candidates.iter().find(|track| track.id == id))
                                .map(|track| track.title.as_str())
                                .unwrap_or(if row.lookup_failed {
                                    "Повтори поиск"
                                } else if row.candidates.is_empty() {
                                    "Не найдено"
                                } else {
                                    "Выбрать совпадение"
                                });
                            egui::ComboBox::from_id_salt("candidate").selected_text(label).show_ui(ui, |ui| {
                                ui.selectable_value(&mut row.selected, None, "Пропустить");
                                for track in &row.candidates {
                                    ui.selectable_value(
                                        &mut row.selected,
                                        Some(track.id),
                                        format!("{} · {}", track.title, track.user.username),
                                    );
                                }
                            });
                            ui.add_space(12.0);
                        });
                    }
                },
            );
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new("Отмена")).clicked() {
                    closed = true;
                }
                if ui
                    .add_enabled(
                        !busy && count > 0 && !hub.import_name.trim().is_empty(),
                        egui::Button::new("Создать плейлист"),
                    )
                    .clicked()
                {
                    let mut seen = std::collections::HashSet::new();
                    let ids = report
                        .rows
                        .iter()
                        .filter_map(|row| row.selected)
                        .filter(|id| seen.insert(*id))
                        .collect::<Vec<_>>();
                    create = Some((hub.import_name.clone(), ids));
                }
            });
        });
    ctx.data_mut(|d| d.insert_temp(filter_id, filter_tab));
    if retry_failed {
        hub.retry_failed_import_rows();
    } else if let Some((index, query)) = lookup {
        hub.lookup_import_row(index, query);
    }
    if closed {
        hub.clear_import_retry_queue();
        hub.import_review = None;
    }
    if let Some((title, ids)) = create {
        hub.clear_import_retry_queue();
        hub.create_playlist_with_tracks(title, ids, false);
        hub.import_review = None;
    }
}
