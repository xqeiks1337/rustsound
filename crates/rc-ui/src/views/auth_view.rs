use crate::fonts::{txt_bold, txt_med, txt_reg};
use crate::i18n::loc;
use crate::icons::draw_brand_logo;
use crate::kit::{pill_btn, segmented_bar, toggle_row};
use crate::state::{AuthPhase, DataHub};
use crate::theme::{SC_BG_DARK, SC_SURFACE_DARK, SC_TEXT_SECONDARY_DARK};
use egui::{Color32, CornerRadius, Frame, Margin, Stroke, TextEdit, Ui, Vec2};
use rc_net::{DesyncStrategy, NetMode};

/// Keep credentials and security checks on SoundCloud's own page.
pub fn render_mandatory_auth_screen(ui: &mut Ui, hub: &mut DataHub) {
    let avail = ui.available_size();
    let width = (avail.x - 78.0).clamp(245.0, 372.0);
    let muted = Color32::from_rgb(174, 178, 191);
    let surface = Color32::from_rgb(32, 36, 47);
    let border = Color32::from_rgb(52, 57, 72);
    let accent = Color32::from_rgb(191, 212, 255);
    let waiting = matches!(hub.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(((avail.y - 430.0) * 0.4).max(16.0));
            Frame::new()
                .fill(Color32::from_rgb(23, 26, 34))
                .stroke(Stroke::new(1.0, border))
                .corner_radius(CornerRadius::same(18))
                .inner_margin(Margin::same(24))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(32.0, 23.0), egui::Sense::hover());
                        draw_brand_logo(ui.ctx(), ui.painter(), rect, accent);
                        ui.label(txt_med("Rustsound", 14.0, accent));
                    });
                    ui.label(txt_bold(loc("Connect to SoundCloud", "Подключи SoundCloud"), 25.0, Color32::WHITE));
                    if waiting {
                        let mut retry_reason: Option<String> = None;
                        ui.horizontal_wrapped(|ui| {
                            ui.spinner();
                            let message: String = if matches!(hub.auth, AuthPhase::CheckingSaved) {
                                loc("Checking saved session…", "Проверяем сохранённую сессию…").to_string()
                            } else if let Some(ref stage) = hub.browser_login_stage {
                                match stage {
                                    rc_core::auth::BrowserLoginStage::LaunchingBrowser => loc(
                                        "Launching isolated browser with bypass…",
                                        "Открываем окно браузера со встроенным обходом…",
                                    )
                                    .to_string(),
                                    rc_core::auth::BrowserLoginStage::WaitingForSignIn => loc(
                                        "Finish signing in in the browser window Rustsound opened.",
                                        "Заверши вход в окне браузера, которое открыл Rustsound.",
                                    )
                                    .to_string(),
                                    rc_core::auth::BrowserLoginStage::SavingSession => loc(
                                        "Saving captured session securely…",
                                        "Сохраняем полученную сессию в защищённое хранилище…",
                                    )
                                    .to_string(),
                                    rc_core::auth::BrowserLoginStage::VerifyingSession => loc(
                                        "Confirming SoundCloud session (/me)…",
                                        "Подтверждаем сессию SoundCloud (/me)…",
                                    )
                                    .to_string(),
                                    rc_core::auth::BrowserLoginStage::VerificationRetrying {
                                        reason,
                                        retry_in_secs,
                                    } => {
                                        retry_reason = Some(reason.clone());
                                        format!(
                                            "{} ({retry_in_secs}s)…",
                                            loc(
                                                "Session captured, retrying /me verification in",
                                                "Сессия получена, повтор проверки /me через",
                                            )
                                        )
                                    }
                                }
                            } else if hub.browser_signin_opened && matches!(hub.auth, AuthPhase::SigningIn) {
                                loc(
                                    "Finish signing in in your default browser.",
                                    "Заверши вход в браузере по умолчанию.",
                                )
                                .to_string()
                            } else {
                                loc("Verifying session (/me)…", "Проверяем сессию SoundCloud (/me)…")
                                    .to_string()
                            };
                            ui.label(txt_reg(message, 13.0, muted));
                        });
                        if let Some(reason) = retry_reason {
                            ui.label(txt_reg(
                                reason,
                                11.5,
                                Color32::from_rgb(245, 180, 65),
                            ));
                        }
                        ui.horizontal_wrapped(|ui| {
                            if matches!(hub.auth, AuthPhase::SigningIn)
                                && ui.button(loc("Cancel", "Отмена")).clicked()
                            {
                                hub.cancel_signin();
                            }
                            if hub.api.has_token()
                                && ui
                                    .button(loc(
                                        "Retry check without new window",
                                        "Проверить снова без нового окна",
                                    ))
                                    .clicked()
                            {
                                hub.retry_session_check_now();
                            }
                            if ui
                                .button(loc("Diagnostics", "Диагностика"))
                                .clicked()
                            {
                                hub.show_auth_diagnostics = !hub.show_auth_diagnostics;
                            }
                        });
                        return;
                    }

                    let official = rc_core::oauth::configured();
                    let automatic = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(
                        egui::Id::unique("supported_browser"),rc_core::auth::has_supported_login_browser));
                    if official {
                        ui.label(txt_reg(
                            loc(
                                "Opens a new tab in your default browser to sign in with SoundCloud.",
                                "Откроет новую вкладку в твоём обычном браузере по умолчанию.",
                            ),
                            13.0,
                            muted,
                        ));
                        if pill_btn(
                            ui,
                            "auth_browser",
                            loc("Sign in in default browser", "Войти через браузер по умолчанию"),
                            None,
                            Vec2::new(width, 44.0),
                            surface,
                            Color32::from_rgb(45, 54, 72),
                            Color32::WHITE,
                            Some(border),
                            12.0,
                        )
                        .clicked()
                        {
                            hub.open_official_signin();
                        }
                    } else {
                        ui.label(txt_reg(
                            loc(
                                "Official OAuth is not configured. Signing in on the website alone cannot connect this app.",
                                "В этой сборке вход через обычную вкладку недоступен. Используй отдельное окно входа, если оно доступно, или ключ сессии.",
                            ),
                            13.0,
                            muted,
                        ));
                        if automatic
                            && ui
                                .button(loc(
                                    "Sign in without VPN (isolated bypass window)",
                                    "Войти в отдельном окне SoundCloud",
                                ))
                                .on_hover_text(loc(
                                    "Fallback: launches a separate temporary browser profile with built-in DPI bypass and automatic session capture.",
                                    "Запасной вариант: запускает отдельное временное окно со встроенным обходом и автоподхватом сессии.",
                                ))
                                .clicked()
                        {
                            hub.start_browser_auto_login();
                        }
                    }

                    ui.separator();
                    ui.label(txt_med(loc("Use your session key", "Войти по своему ключу"), 15.0, Color32::WHITE));
                    ui.label(txt_reg(loc("Enter the OAuth token for your SoundCloud session.", "Вставь OAuth-токен своей сессии SoundCloud."), 12.0, muted));
                    let response = ui.add_sized([width, 37.0], TextEdit::singleline(&mut hub.token_input)
                        .password(true)
                        .hint_text(loc("SoundCloud OAuth token", "OAuth-токен SoundCloud")));
                    let has_token = !hub.token_input.trim().is_empty();
                    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let connect = ui.add_enabled_ui(has_token, |ui| {
                        pill_btn(ui, "auth_token", loc("Connect with key", "Войти по ключу"), None,
                            Vec2::new(width, 42.0), accent, Color32::from_rgb(218, 231, 255),
                            Color32::from_rgb(19, 30, 52), None, 12.0).clicked()
                    }).inner;
                    if has_token && (connect || enter) {
                        hub.submit_manual_token();
                    }
                    if let AuthPhase::Required { error: Some(ref error) } = hub.auth {
                        ui.label(txt_reg(error, 12.5, Color32::from_rgb(250, 151, 155)));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(loc("Open SoundCloud website", "Открыть сайт SoundCloud")).on_hover_text(
                            loc("Opens the website only", "Только открывает сайт"),
                        ).clicked() {
                            hub.open_signin_page();
                        }
                        if ui.button(loc("Connection settings", "Настройки подключения")).clicked() {
                            hub.show_login_net_panel = !hub.show_login_net_panel;
                        }
                        if hub.api.has_token()
                            && ui.button(loc("Retry check", "Проверить сессию")).clicked()
                        {
                            hub.retry_session_check_now();
                        }
                        if ui.button(loc("Diagnostics", "Диагностика")).clicked() {
                            hub.show_auth_diagnostics = !hub.show_auth_diagnostics;
                        }
                    });
                    if hub.show_login_net_panel {
                        render_compact_net_drawer(ui, hub);
                    }
                });
            ui.add_space(20.0);
        });
    });
}

fn render_compact_net_drawer(ui: &mut Ui, hub: &mut DataHub) {
    let saved_cfg = hub.api.net().config();
    hub.net_draft.ensure_initialized(&saved_cfg);
    let mut should_apply = false;
    let mut should_test = false;

    Frame::new()
        .fill(Color32::from_rgb(22, 22, 26))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            if hub.net_config_saving {
                ui.disable();
            }
            let mut mode_pick = hub.net_draft.mode;
            if segmented_bar(
                ui,
                &mut mode_pick,
                &[
                    (NetMode::AutoAntiBlock, "Авто РФ"),
                    (NetMode::UpstreamProxy, "Прокси"),
                    (NetMode::Direct, "Прямой"),
                ],
                SC_BG_DARK,
                SC_SURFACE_DARK,
                SC_TEXT_SECONDARY_DARK,
                Color32::WHITE,
                7.0,
            ) && hub.net_draft.set_mode(mode_pick, &saved_cfg)
            {
                should_apply = true;
            }
            ui.add_space(8.0);
            if hub.net_draft.mode == NetMode::AutoAntiBlock {
                if toggle_row(
                    ui,
                    "auth_doh",
                    "DNS-over-HTTPS",
                    &mut hub.net_draft.use_doh,
                    Color32::WHITE,
                    Color32::WHITE,
                ) {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
                let mut sni = hub.net_draft.desync != DesyncStrategy::Disabled;
                if toggle_row(
                    ui,
                    "auth_sni",
                    "TLS SNI Desync",
                    &mut sni,
                    Color32::WHITE,
                    Color32::WHITE,
                ) {
                    hub.net_draft.desync = if sni {
                        DesyncStrategy::Auto
                    } else {
                        DesyncStrategy::Disabled
                    };
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
            }
            if matches!(
                hub.net_draft.mode,
                NetMode::UpstreamProxy | NetMode::AutoAntiBlock
            ) {
                ui.add_space(4.0);
                ui.label(txt_reg(
                    if hub.net_draft.mode == NetMode::UpstreamProxy {
                        loc("Proxy URL (required)", "Адрес прокси (обязательно)")
                    } else {
                        loc("Fallback proxy (optional)", "Резервный прокси (опционально)")
                    },
                    11.0,
                    SC_TEXT_SECONDARY_DARK,
                ));
                Frame::new()
                    .fill(SC_SURFACE_DARK)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        let resp = ui.add(
                            TextEdit::singleline(&mut hub.net_draft.upstream_proxy)
                                .char_limit(4096)
                                .frame(Frame::NONE)
                                .hint_text("socks5://127.0.0.1:1080")
                                .desired_width(300.0),
                        );
                        if resp.changed() {
                            hub.net_draft.mark_dirty();
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            should_apply = true;
                        }
                    });
                ui.add_space(6.0);
                let can_apply = hub.net_draft.can_apply(&saved_cfg, hub.net_config_saving);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            can_apply,
                            egui::Button::new(loc("Apply proxy", "Применить")),
                        )
                        .clicked()
                    {
                        should_apply = true;
                    }
                    if ui
                        .add_enabled(
                            !hub.net_draft.probe_testing && !hub.net_config_saving,
                            egui::Button::new(if hub.net_draft.probe_testing {
                                loc("Testing…", "Проверка…")
                            } else {
                                loc("Test connection", "Проверить соединение")
                            }),
                        )
                        .clicked()
                    {
                        should_test = true;
                    }
                });
            }
            if let Some(ref probe_res) = hub.net_draft.probe_result {
                ui.add_space(4.0);
                match probe_res {
                    Ok(ok_msg) => {
                        ui.label(txt_reg(ok_msg, 11.0, Color32::from_rgb(52, 211, 153)));
                    }
                    Err(err_msg) => {
                        ui.label(txt_reg(err_msg, 11.0, Color32::from_rgb(245, 180, 65)));
                    }
                }
            }
            let inline_err = hub
                .net_draft
                .last_validation_error
                .as_deref()
                .or(hub.net_config_error.as_deref());
            if let Some(err) = inline_err {
                ui.add_space(4.0);
                ui.label(txt_reg(err, 11.0, Color32::from_rgb(244, 133, 141)));
            }
        });

    if should_test {
        hub.test_net_draft_connectivity();
    }
    if should_apply {
        hub.apply_net_draft(
            Some(loc("Connection settings saved", "Настройки подключения сохранены")),
            true,
        );
    }
}
