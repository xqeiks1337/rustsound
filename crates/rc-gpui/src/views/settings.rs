use crate::app::RustsoundGpuiApp;
use crate::text_input::ActiveTextField;
use crate::theme::{GpuiPalette, backdrop_appearance};
use crate::views::{action_pill, section_card, text_box_display};
use gpui::{AnyElement, ClipboardItem, Context, div, prelude::*, px};
use rc_audio::{AudioDeviceHealth, PlaybackSnapshot};
use rc_net::{DesyncStrategy, NetMode};
use rc_ui_core::i18n::{LanguageSetting, init_language, loc, tr};
use rc_ui_core::prefs::{CloseBehavior, PerformanceProfile};
use rc_ui_core::theme::{ClassicVariant, CustomStudioConfig, DwmBackdrop, UiMode};

pub fn render_settings(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let mut scroll = div()
        .id("gpui_settings_scroll")
        .size_full()
        .overflow_y_scroll()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0));

    scroll = scroll.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_xl().text_color(pal.text_primary).child(tr("nav.settings")))
            .child(
                action_pill("set_logout", loc("Sign out", "Выйти из аккаунта"), pal.surface, pal.err_red, pal)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.logout();
                        cx.notify();
                    })),
            ),
    );

    // 1. Design Mode & Appearance (Classic Dark/Light + Glass Studio + Transparent + Animations + FPS Limit + Profile + Language)
    let is_classic = app.theme.mode == UiMode::SoundCloudClassic;
    let is_light = app.theme.classic_variant == ClassicVariant::Light;
    let transp = app.hub.prefs.transparent_window;
    let anim_on = app.hub.prefs.animations_enabled;
    let cur_fps = app.hub.prefs.fps_limit;
    let cur_prof = app.hub.prefs.performance_profile;

    let mut appearance = section_card(pal)
        .child(div().text_base().text_color(pal.text_primary).child(loc("Appearance & Performance", "Оформление и производительность")))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    action_pill(
                        "mode_classic_dark",
                        "SoundCloud Classic · Dark",
                        if is_classic && !is_light { pal.sc_orange } else { pal.surface },
                        if is_classic && !is_light { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.theme.mode = UiMode::SoundCloudClassic;
                        this.theme.classic_variant = ClassicVariant::Dark;
                        this.save_theme();
                        window.set_background_appearance(backdrop_appearance(
                            &this.theme,
                            this.hub.prefs.transparent_window,
                            this.safe_mode,
                        ));
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "mode_classic_light",
                        "SoundCloud Classic · Light",
                        if is_classic && is_light { pal.sc_orange } else { pal.surface },
                        if is_classic && is_light { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.theme.mode = UiMode::SoundCloudClassic;
                        this.theme.classic_variant = ClassicVariant::Light;
                        this.save_theme();
                        window.set_background_appearance(backdrop_appearance(
                            &this.theme,
                            this.hub.prefs.transparent_window,
                            this.safe_mode,
                        ));
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "mode_glass_studio",
                        "Glass Studio (Obsidian / Acrylic / Mica)",
                        if !is_classic { pal.sc_orange } else { pal.surface },
                        if !is_classic { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.theme.mode = UiMode::CustomGlassStudio;
                        this.save_theme();
                        window.set_background_appearance(backdrop_appearance(
                            &this.theme,
                            this.hub.prefs.transparent_window,
                            this.safe_mode,
                        ));
                        cx.notify();
                    })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    action_pill(
                        "set_transp",
                        if transp { "Прозрачность окна: ВКЛ" } else { "Прозрачность окна: ВЫКЛ" },
                        if transp { pal.ok_green } else { pal.surface },
                        if transp { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.hub.prefs.transparent_window = !this.hub.prefs.transparent_window;
                        this.hub.save_prefs();
                        window.set_background_appearance(backdrop_appearance(
                            &this.theme,
                            this.hub.prefs.transparent_window,
                            this.safe_mode,
                        ));
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "set_anim_toggle",
                        if anim_on { "Анимации: ВКЛ" } else { "Анимации: ВЫКЛ" },
                        if anim_on { pal.ok_green } else { pal.surface },
                        if anim_on { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.prefs.animations_enabled = !this.hub.prefs.animations_enabled;
                        this.hub.save_prefs();
                        cx.notify();
                    })),
                ),
        );

    // FPS Limit + Profile + Language row
    let mut fps_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(div().text_xs().text_color(pal.text_secondary).child("FPS:"));
    for (opt, lbl) in [
        (None, "Авто"),
        (Some(30), "30"),
        (Some(60), "60"),
        (Some(120), "120"),
        (Some(144), "144"),
    ] {
        let sel = cur_fps == opt;
        fps_row = fps_row.child(
            action_pill(
                ("set_fps", opt.unwrap_or(0) as usize),
                lbl,
                if sel { pal.sc_orange } else { pal.surface },
                if sel { pal.accent_fg } else { pal.text_primary },
                pal,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.hub.prefs.fps_limit = opt;
                this.hub.save_prefs();
                cx.notify();
            })),
        );
    }
    fps_row = fps_row.child(div().ml(px(10.0)).text_xs().text_color(pal.text_secondary).child("Профиль:"));
    for p in [
        PerformanceProfile::Classic,
        PerformanceProfile::Lite,
        PerformanceProfile::UltraLite,
    ] {
        let sel = cur_prof == p;
        fps_row = fps_row.child(
            action_pill(
                ("set_prof", p as usize),
                p.title(),
                if sel { pal.sc_orange } else { pal.surface },
                if sel { pal.accent_fg } else { pal.text_primary },
                pal,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.hub.prefs.performance_profile = p;
                this.images.set_max_entries(p.max_cached_textures());
                this.audio.set_low_memory_mode(p.is_lite());
                this.hub.save_prefs();
                cx.notify();
            })),
        );
    }
    fps_row = fps_row
        .child(div().ml(px(10.0)).text_xs().text_color(pal.text_secondary).child("Язык:"))
        .child(
            action_pill("lang_ru", "RU", pal.surface, pal.text_primary, pal).on_click(cx.listener(
                |this, _, _, cx| {
                    this.language = LanguageSetting::Russian;
                    init_language(LanguageSetting::Russian, None);
                    let st = this.hub.api.storage();
                    this.hub.rt.spawn_blocking(move || {
                        let _ = st.set_json("app_language_v1", &LanguageSetting::Russian);
                    });
                    cx.notify();
                },
            )),
        )
        .child(
            action_pill("lang_en", "EN", pal.surface, pal.text_primary, pal).on_click(cx.listener(
                |this, _, _, cx| {
                    this.language = LanguageSetting::English;
                    init_language(LanguageSetting::English, None);
                    let st = this.hub.api.storage();
                    this.hub.rt.spawn_blocking(move || {
                        let _ = st.set_json("app_language_v1", &LanguageSetting::English);
                    });
                    cx.notify();
                },
            )),
        );
    appearance = appearance.child(fps_row);

    // Glass Studio presets & DWM Backdrop selector
    if !is_classic {
        let mut preset_row = div().flex().flex_wrap().gap(px(6.0));
        for (idx, preset) in CustomStudioConfig::all_builtin_presets().into_iter().enumerate() {
            let active = app.theme.studio.preset_name == preset.preset_name;
            let p_name = preset.preset_name.clone();
            preset_row = preset_row.child(
                action_pill(
                    ("gs_preset", idx),
                    p_name,
                    if active { pal.sc_orange } else { pal.surface },
                    if active { pal.accent_fg } else { pal.text_primary },
                    pal,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.theme.studio = preset.clone();
                    this.save_theme();
                    window.set_background_appearance(backdrop_appearance(
                        &this.theme,
                        this.hub.prefs.transparent_window,
                        this.safe_mode,
                    ));
                    cx.notify();
                })),
            );
        }
        let mut bd_row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(div().text_xs().text_color(pal.text_secondary).child("DWM Backdrop:"));
        for bd in [
            DwmBackdrop::Acrylic,
            DwmBackdrop::Mica,
            DwmBackdrop::Transparent,
            DwmBackdrop::Solid,
        ] {
            let sel = app.theme.studio.dwm_backdrop == bd;
            bd_row = bd_row.child(
                action_pill(
                    ("gs_bd", bd as usize),
                    bd.title(),
                    if sel { pal.sc_orange } else { pal.surface },
                    if sel { pal.accent_fg } else { pal.text_primary },
                    pal,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.theme.studio.dwm_backdrop = bd;
                    this.save_theme();
                    window.set_background_appearance(backdrop_appearance(
                        &this.theme,
                        this.hub.prefs.transparent_window,
                        this.safe_mode,
                    ));
                    cx.notify();
                })),
            );
        }
        appearance = appearance.child(preset_row).child(bd_row);
    }
    scroll = scroll.child(appearance);

    // 2. Network & Anti-Block (shared NetConfigDraft + Network Doctor + Quick Selftest)
    let saved_cfg = app.hub.api.net().config();
    app.hub.net_draft.ensure_initialized(&saved_cfg);
    let telem = app.hub.api.net().telemetry_snapshot();
    let mode_cur = app.hub.net_draft.mode;
    let can_apply = app.hub.net_draft.can_apply(&saved_cfg, app.hub.net_config_saving);
    let mut net_card = section_card(pal)
        .child(
            div()
                .flex()
                .justify_between()
                .child(div().text_base().text_color(pal.text_primary).child(tr("net.title")))
                .child(
                    div()
                        .text_xs()
                        .text_color(if telem.connected_ok { pal.ok_green } else { pal.warn_amber })
                        .child(format!("{} · {} · OK {}", telem.status_label, telem.active_strategy, telem.requests_ok)),
                ),
        );

    let mut mode_row = div().flex().flex_wrap().gap(px(6.0));
    for (m, lbl) in [
        (NetMode::AutoAntiBlock, "Авто РФ"),
        (NetMode::UpstreamProxy, "Прокси"),
        (NetMode::Direct, "Прямой"),
    ] {
        let sel = mode_cur == m;
        mode_row = mode_row.child(
            action_pill(
                ("set_net_m", m as usize),
                lbl,
                if sel { pal.sc_orange } else { pal.surface },
                if sel { pal.accent_fg } else { pal.text_primary },
                pal,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let saved = this.hub.api.net().config();
                if this.hub.net_draft.set_mode(m, &saved) {
                    this.hub.apply_net_draft(None, false);
                }
                cx.notify();
            })),
        );
    }
    mode_row = mode_row
        .child(
            action_pill(
                "set_run_diag",
                if app.hub.diag_running { "Проверка…" } else { "Network Doctor" },
                pal.surface,
                pal.text_primary,
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.hub.run_diagnostics();
                cx.notify();
            })),
        )
        .child(
            action_pill(
                "set_run_self",
                if app.hub.selftest_running { "Самотест…" } else { "Авто-самотест + пинг" },
                pal.surface,
                pal.text_primary,
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.hub.run_quick_selftest();
                cx.notify();
            })),
        );
    net_card = net_card.child(mode_row);

    if mode_cur == NetMode::AutoAntiBlock {
        let cur_desync = app.hub.net_draft.desync;
        let mut drow = div().flex().flex_wrap().gap(px(6.0));
        for (idx, (ds, lbl)) in [
            (DesyncStrategy::Auto, "Auto"),
            (DesyncStrategy::TlsSniMultiRecord, "SNI Multi"),
            (DesyncStrategy::TlsRecordSplit, "TLS Split"),
            (DesyncStrategy::SplitSni, "TCP SNI"),
            (DesyncStrategy::Disabled, "Off"),
        ]
        .into_iter()
        .enumerate()
        {
            drow = drow.child(
                action_pill(
                    ("set_ds", idx),
                    lbl,
                    if cur_desync == ds { pal.sc_orange } else { pal.surface },
                    if cur_desync == ds { pal.accent_fg } else { pal.text_primary },
                    pal,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.net_draft.desync = ds;
                    this.hub.net_draft.mark_dirty();
                    this.hub.apply_net_draft(None, false);
                    cx.notify();
                })),
            );
        }
        net_card = net_card.child(drow);
    }

    net_card = net_card
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(
                    text_box_display(
                        "set_proxy_box",
                        &app.hub.net_draft.upstream_proxy,
                        "socks5://127.0.0.1:1080 | https://proxy:8443",
                        app.active_field == ActiveTextField::ProxyUrl,
                        false,
                        pal,
                    )
                    .flex_1()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveTextField::ProxyUrl;
                        cx.notify();
                    })),
                )
                .child(
                    text_box_display(
                        "set_relay_box",
                        &app.hub.net_draft.api_relay_base,
                        "https://worker.workers.dev (API relay)",
                        app.active_field == ActiveTextField::RelayUrl,
                        false,
                        pal,
                    )
                    .flex_1()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveTextField::RelayUrl;
                        cx.notify();
                    })),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(
                    action_pill(
                        "set_net_apply",
                        loc("Apply Proxy / Relay", "Применить прокси / релей"),
                        if can_apply { pal.sc_orange } else { pal.surface },
                        if can_apply { pal.accent_fg } else { pal.text_secondary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.apply_net_draft(Some("Настройки прокси / релея сохранены"), false);
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "set_net_test",
                        if app.hub.net_draft.probe_testing { "Проверка…" } else { "Проверить соединение" },
                        pal.surface,
                        pal.text_primary,
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.test_net_draft_connectivity();
                        cx.notify();
                    })),
                ),
        );

    if let Some(ref res) = app.hub.net_draft.probe_result {
        let (t, c) = match res {
            Ok(m) => (m.clone(), pal.ok_green),
            Err(e) => (e.clone(), pal.warn_amber),
        };
        net_card = net_card.child(div().text_xs().text_color(c).child(t));
    }
    if let Some(err) = app
        .hub
        .net_draft
        .last_validation_error
        .as_deref()
        .or(app.hub.net_config_error.as_deref())
    {
        net_card = net_card.child(div().text_xs().text_color(pal.err_red).child(err.to_string()));
    }
    if let Some(ref rep) = app.hub.diag_report {
        net_card = net_card.child(
            div()
                .text_xs()
                .text_color(if rep.overall_ok { pal.ok_green } else { pal.warn_amber })
                .child(format!(
                    "DoH:{} ({}ms) · API:{} ({}ms) · CDN:{} ({}ms) · Web:{} ({}ms) — {}",
                    if rep.doh_ok { "OK" } else { "FAIL" },
                    rep.doh_latency_ms,
                    if rep.api_ok { "OK" } else { "FAIL" },
                    rep.api_latency_ms,
                    if rep.audio_cdn_ok { "OK" } else { "FAIL" },
                    rep.cdn_latency_ms,
                    if rep.website_ok { "OK" } else { "FAIL" },
                    rep.website_latency_ms,
                    rep.recommendation
                )),
        );
    }
    scroll = scroll.child(net_card);

    // 3. Audio Output, Windows Behavior & Cache
    let (actual_txt, actual_col) = match (
        snap.actual_output_device.as_deref(),
        snap.output_is_fallback,
        &snap.device_health,
    ) {
        (Some(d), true, _) => (format!("Активный вывод: {d} (запасное устройство Windows)"), pal.warn_amber),
        (Some(d), false, _) => (format!("Активный вывод: {d}"), pal.ok_green),
        (None, _, AudioDeviceHealth::NoOutputDevice) => ("Аудиоустройство Windows не найдено".into(), pal.err_red),
        (None, _, AudioDeviceHealth::StreamError(e)) => (format!("Ошибка аудиопотока: {e}"), pal.err_red),
        _ => ("Инициализация аудиовыхода…".into(), pal.text_secondary),
    };
    let devices = app.cached_output_devices.clone();
    let cur_desired = snap.output_device.clone();
    let mut dev_row = div().flex().flex_wrap().gap(px(6.0)).child(
        action_pill(
            "aud_dev_def",
            "По умолчанию (Авто)",
            if cur_desired.is_none() { pal.sc_orange } else { pal.surface },
            if cur_desired.is_none() { pal.accent_fg } else { pal.text_primary },
            pal,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.audio.set_output_device(None);
            this.hub.push_toast("Вывод звука: системное устройство");
            cx.notify();
        })),
    );
    for (idx, d) in devices.into_iter().take(6).enumerate() {
        let sel = cur_desired.as_deref() == Some(d.as_str());
        let short: String = d.chars().take(28).collect();
        let d_set = d.clone();
        dev_row = dev_row.child(
            action_pill(
                ("aud_dev", idx),
                short,
                if sel { pal.sc_orange } else { pal.surface },
                if sel { pal.accent_fg } else { pal.text_primary },
                pal,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.audio.set_output_device(Some(d_set.clone()));
                cx.notify();
            })),
        );
    }

    let pause_disc = app.hub.prefs.pause_on_device_disconnect;
    let auto_skip = app.hub.prefs.auto_skip_errors;
    let autostart = app.hub.prefs.autostart_windows;
    let close_beh = app.hub.prefs.close_behavior;
    let disc_on = app.discord_enabled;
    let audio_card = section_card(pal)
        .child(div().text_base().text_color(pal.text_primary).child("Аудиовыход, кэш и система Windows"))
        .child(div().text_xs().text_color(actual_col).child(actual_txt))
        .child(dev_row)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    action_pill(
                        "aud_pause_disc",
                        if pause_disc { "Пауза при отключении наушников: ВКЛ" } else { "Пауза при отключении наушников: ВЫКЛ" },
                        if pause_disc { pal.ok_green } else { pal.surface },
                        if pause_disc { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.prefs.pause_on_device_disconnect = !this.hub.prefs.pause_on_device_disconnect;
                        this.audio.set_pause_on_device_disconnect(this.hub.prefs.pause_on_device_disconnect);
                        this.hub.save_prefs();
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "aud_auto_skip",
                        if auto_skip { "Автопропуск ошибок (до 3): ВКЛ" } else { "Автопропуск ошибок: ВЫКЛ" },
                        if auto_skip { pal.ok_green } else { pal.surface },
                        if auto_skip { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.prefs.auto_skip_errors = !this.hub.prefs.auto_skip_errors;
                        this.audio.set_auto_skip_errors(this.hub.prefs.auto_skip_errors);
                        this.hub.save_prefs();
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "win_autostart",
                        if autostart { "Автозапуск Windows: ВКЛ" } else { "Автозапуск Windows: ВЫКЛ" },
                        if autostart { pal.ok_green } else { pal.surface },
                        if autostart { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let next = !this.hub.prefs.autostart_windows;
                        if rc_ui_core::win_sys::set_windows_autostart(next, this.hub.prefs.autostart_minimized) {
                            this.hub.prefs.autostart_windows = next;
                            this.hub.save_prefs();
                        }
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "win_close_beh",
                        match close_beh {
                            CloseBehavior::MinimizeToTray => "Закрытие ✕: в трей",
                            CloseBehavior::QuitApp => "Закрытие ✕: выход",
                            CloseBehavior::AskEveryTime => "Закрытие ✕: спрашивать",
                        },
                        pal.surface,
                        pal.text_primary,
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.prefs.close_behavior = match this.hub.prefs.close_behavior {
                            CloseBehavior::MinimizeToTray => CloseBehavior::QuitApp,
                            CloseBehavior::QuitApp => CloseBehavior::AskEveryTime,
                            CloseBehavior::AskEveryTime => CloseBehavior::MinimizeToTray,
                        };
                        this.hub.save_prefs();
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "set_discord",
                        if disc_on { "Discord RPC: ВКЛ" } else { "Discord RPC: ВЫКЛ" },
                        if disc_on { pal.ok_green } else { pal.surface },
                        if disc_on { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.discord_enabled = !this.discord_enabled;
                        this.audio.set_discord_enabled(this.discord_enabled);
                        let st = this.hub.api.storage();
                        let val = this.discord_enabled;
                        this.hub.rt.spawn_blocking(move || {
                            let _ = st.set_json("discord_rpc_enabled", &val);
                        });
                        cx.notify();
                    })),
                )
                .child(
                    action_pill("set_clear_cache", "Очистить медиа-кэш", pal.surface, pal.err_red, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.hub.clear_media_cache_bg();
                            cx.notify();
                        })),
                ),
        );
    scroll = scroll.child(audio_card);

    // 4. Playlist Import card
    let import_card = section_card(pal)
        .child(div().text_base().text_color(pal.text_primary).child("Импорт плейлистов (Spotify / Яндекс / YouTube / M3U / CSV)"))
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(
                    text_box_display(
                        "set_import_url",
                        &app.hub.import_playlist_url,
                        "https://open.spotify.com/playlist/… или Яндекс / YouTube",
                        app.active_field == ActiveTextField::ImportUrl,
                        false,
                        pal,
                    )
                    .flex_1()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveTextField::ImportUrl;
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "set_import_go",
                        if app.hub.import_running { "Импорт…" } else { "Импортировать" },
                        pal.sc_orange,
                        pal.accent_fg,
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.start_external_playlist_import();
                        cx.notify();
                    })),
                ),
        );
    scroll = scroll.child(import_card);

    // 5. Diagnostics & Support Report (Section 5 requirement!)
    scroll = scroll.child(render_diagnostics_section(app, snap, pal, cx));

    scroll.into_any_element()
}

pub fn render_diagnostics_section(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let m = app.perf.metrics();
    let st = app.perf.startup_timings();
    let report = app.build_support_report_text(snap);
    let report_copy = report.clone();
    let report_save = report.clone();

    section_card(pal)
        .child(
            div()
                .flex()
                .justify_between()
                .child(div().text_base().text_color(pal.text_primary).child(loc(
                    "Diagnostics & Support Report",
                    "Диагностика и отчёт для поддержки",
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.ok_green)
                        .child(loc("No tokens · No auto-send", "Без токенов · Без автоотправки")),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(pal.text_secondary)
                .child(format!(
                    "FPS {:.0} (p50 {:.1} / p95 {:.1} / p99 {:.1} / max {:.1} ms) · Hitches >50:{} >100:{} >250:{} >500:{} · RAM {} MiB",
                    m.fps,
                    m.p50_frame_ms,
                    m.p95_frame_ms,
                    m.p99_frame_ms,
                    m.max_frame_ms,
                    m.hitch_50_count,
                    m.hitch_100_count,
                    m.hitch_250_count,
                    m.hitch_500_count,
                    m.ram_mib.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into())
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(pal.text_secondary)
                .child(format!(
                    "Startup DB:{}ms 1stFrame:{}ms · Audio buf {:.1}s (ur:{} lock:{} miss:{}) · Inbox {} · Tex {} ({}h/{}ev)",
                    st.storage_open_ms.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                    st.first_frame_ms.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                    m.audio_buffered_secs,
                    m.pcm_underruns,
                    m.pcm_lock_misses,
                    m.pcm_missing_pages,
                    m.inbox_queue_depth,
                    m.cached_textures,
                    m.texture_cache_hits,
                    m.texture_cache_evictions
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    action_pill("gpui_diag_copy", loc("Copy Report", "Скопировать отчёт"), pal.sc_orange, pal.accent_fg, pal)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(report_copy.clone()));
                            this.hub.push_toast("Отчёт поддержки скопирован (без секретов)");
                            cx.notify();
                        })),
                )
                .child(
                    action_pill("gpui_diag_save", loc("Save TXT…", "Сохранить TXT…"), pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(path) = rfd::FileDialog::new()
                                .set_file_name("rustsound-gpui-diagnostics.txt")
                                .add_filter("Text Report", &["txt"])
                                .save_file()
                            {
                                match std::fs::write(&path, &report_save) {
                                    Ok(()) => this.hub.push_toast("Отчёт диагностики сохранён в TXT"),
                                    Err(e) => this.hub.push_toast(format!("Ошибка сохранения: {e}")),
                                }
                            }
                            cx.notify();
                        })),
                )
                .child(
                    action_pill(
                        "gpui_diag_hud",
                        if app.hub.prefs.perf_hud_open {
                            "Скрыть Perf HUD (Ctrl+Shift+P)"
                        } else {
                            "Показать Perf HUD (Ctrl+Shift+P)"
                        },
                        if app.hub.prefs.perf_hud_open { pal.sc_orange } else { pal.surface },
                        if app.hub.prefs.perf_hud_open { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.prefs.perf_hud_open = !this.hub.prefs.perf_hud_open;
                        this.hub.save_prefs();
                        cx.notify();
                    })),
                )
                .child(
                    action_pill("gpui_diag_reset", loc("Reset Peaks", "Сбросить пики"), pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.perf.reset_frame_peaks();
                            this.hub.push_toast("Пики кадров сброшены");
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .id("gpui_diag_preview")
                .max_h(px(180.0))
                .overflow_y_scroll()
                .p(px(10.0))
                .rounded(px(6.0))
                .bg(pal.bg)
                .border_1()
                .border_color(pal.border)
                .text_xs()
                .text_color(pal.text_secondary)
                .child(report),
        )
        .into_any_element()
}
