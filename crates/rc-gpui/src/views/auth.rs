use crate::app::RustsoundGpuiApp;
use crate::text_input::ActiveTextField;
use crate::theme::GpuiPalette;
use crate::views::{action_pill, section_card, text_box_display};
use gpui::{AnyElement, Context, div, prelude::*, px};
use rc_net::{DesyncStrategy, NetMode};
use rc_ui_core::hub::AuthPhase;
use rc_ui_core::i18n::loc;

pub fn render_auth_screen(
    app: &mut RustsoundGpuiApp,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let waiting = matches!(app.hub.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved);
    let saved_cfg = app.hub.api.net().config();
    app.hub.net_draft.ensure_initialized(&saved_cfg);

    let mut card = section_card(pal).w(px(430.0)).p(px(24.0)).gap(px(12.0));
    card = card
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .text_color(pal.sc_orange)
                        .child("Rustsound · GPUI D3D11"),
                )
                .child(
                    action_pill(
                        "auth_diag_btn",
                        loc("Diagnostics", "Диагностика"),
                        pal.surface,
                        pal.text_primary,
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.show_auth_diagnostics = !this.hub.show_auth_diagnostics;
                        cx.notify();
                    })),
                ),
        )
        .child(
            div()
                .text_xl()
                .text_color(pal.text_primary)
                .child(loc("Connect to SoundCloud", "Подключи SoundCloud")),
        );

    if waiting {
        let mut retry_note: Option<String> = None;
        let stage_msg = if matches!(app.hub.auth, AuthPhase::CheckingSaved) {
            loc("Checking saved session…", "Проверяем сохранённую сессию…").to_string()
        } else if let Some(ref st) = app.hub.browser_login_stage {
            match st {
                rc_core::auth::BrowserLoginStage::ScanningBrowsers => {
                    loc("Scanning browsers for SoundCloud account…", "Ищем аккаунт SoundCloud в браузерах…")
                        .to_string()
                }
                rc_core::auth::BrowserLoginStage::ImportingFromBrowser(browser) => format!(
                    "{} ({browser})…",
                    loc("Signing in from browser", "Подхватываем аккаунт из браузера")
                ),
                rc_core::auth::BrowserLoginStage::LaunchingBrowser => {
                    loc("Launching browser with DPI bypass…", "Открываем окно браузера с обходом…")
                        .to_string()
                }
                rc_core::auth::BrowserLoginStage::WaitingForSignIn => loc(
                    "Finish signing in in the browser window Rustsound opened.",
                    "Заверши вход в окне браузера, которое открыл Rustsound.",
                )
                .to_string(),
                rc_core::auth::BrowserLoginStage::SavingSession => {
                    loc("Saving session securely…", "Сохраняем сессию в защищённое хранилище…")
                        .to_string()
                }
                rc_core::auth::BrowserLoginStage::VerifyingSession => {
                    loc("Confirming SoundCloud session (/me)…", "Подтверждаем сессию (/me)…")
                        .to_string()
                }
                rc_core::auth::BrowserLoginStage::VerificationRetrying {
                    reason,
                    retry_in_secs,
                } => {
                    retry_note = Some(reason.clone());
                    format!(
                        "{} ({retry_in_secs}s)…",
                        loc("Retrying /me verification in", "Повтор проверки /me через")
                    )
                }
            }
        } else {
            loc("Verifying session (/me)…", "Проверяем сессию SoundCloud (/me)…").to_string()
        };

        card = card.child(div().text_sm().text_color(pal.text_secondary).child(stage_msg));
        if let Some(reason) = retry_note {
            card = card.child(div().text_xs().text_color(pal.warn_amber).child(reason));
        }
        let mut row = div().flex().gap(px(8.0));
        if matches!(app.hub.auth, AuthPhase::SigningIn) {
            row = row.child(
                action_pill("auth_cancel", loc("Cancel", "Отмена"), pal.surface, pal.text_primary, pal)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.cancel_signin();
                        cx.notify();
                    })),
            );
        }
        if app.hub.api.has_token() {
            row = row.child(
                action_pill(
                    "auth_retry_check",
                    loc("Retry check without new window", "Проверить снова без нового окна"),
                    pal.sc_orange,
                    pal.accent_fg,
                    pal,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.hub.retry_session_check_now();
                    cx.notify();
                })),
            );
        }
        card = card.child(row);
    } else {
        card = card
            .child(
                div().text_xs().text_color(pal.text_secondary).child(loc(
                    "Sign in via browser or paste your SoundCloud oauth_token below.",
                    "Войди через браузер или вставь OAuth-токен своей сессии SoundCloud ниже.",
                )),
            )
            .child(
                action_pill(
                    "auth_open_default",
                    loc("Open SoundCloud in browser", "Открыть SoundCloud в браузере"),
                    pal.surface,
                    pal.text_primary,
                    pal,
                )
                .w_full()
                .h(px(38.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.hub.open_signin_page();
                    cx.notify();
                })),
            );

        if rc_core::auth::has_supported_login_browser() {
            card = card.child(
                action_pill(
                    "auth_auto_browser",
                    loc(
                        "Sign in without VPN (isolated bypass window)",
                        "Войти без VPN (изолированное окно с обходом)",
                    ),
                    pal.card_hover,
                    pal.text_primary,
                    pal,
                )
                .w_full()
                .h(px(36.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.hub.start_browser_auto_login();
                    cx.notify();
                })),
            );
        }

        let token_focused = app.active_field == ActiveTextField::AuthToken;
        card = card
            .child(
                div()
                    .text_xs()
                    .text_color(pal.text_secondary)
                    .child(loc("Session key (click & Ctrl+V to paste):", "Ключ сессии (кликни и вставь Ctrl+V):")),
            )
            .child(
                text_box_display(
                    "auth_token_box",
                    &app.hub.token_input,
                    loc("SoundCloud oauth_token…", "OAuth-токен SoundCloud…"),
                    token_focused,
                    true,
                    pal,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_field = ActiveTextField::AuthToken;
                    cx.notify();
                })),
            )
            .child(
                action_pill(
                    "auth_submit_token",
                    loc("Connect with key", "Войти по ключу"),
                    pal.accent,
                    pal.accent_fg,
                    pal,
                )
                .w_full()
                .h(px(38.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.hub.submit_manual_token();
                    cx.notify();
                })),
            );

        if let AuthPhase::Required { error: Some(ref err) } = app.hub.auth {
            card = card.child(div().text_xs().text_color(pal.err_red).child(err.clone()));
        }

        let mut footer_row = div().flex().flex_wrap().gap(px(8.0)).child(
            action_pill(
                "auth_toggle_net",
                loc("Connection / Proxy settings", "Настройки подключения / Прокси"),
                pal.surface,
                pal.text_primary,
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.hub.show_login_net_panel = !this.hub.show_login_net_panel;
                cx.notify();
            })),
        );
        if app.hub.api.has_token() {
            footer_row = footer_row.child(
                action_pill(
                    "auth_retry_saved",
                    loc("Retry session", "Проверить сессию"),
                    pal.surface,
                    pal.text_primary,
                    pal,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.hub.retry_session_check_now();
                    cx.notify();
                })),
            );
        }
        card = card.child(footer_row);

        if app.hub.show_login_net_panel {
            let mut net_box = div()
                .p(px(12.0))
                .rounded(px(8.0))
                .bg(pal.bg)
                .border_1()
                .border_color(pal.border)
                .flex()
                .flex_col()
                .gap(px(8.0));

            let mode_cur = app.hub.net_draft.mode;
            let mut mode_row = div().flex().gap(px(6.0));
            for (m, lbl) in [
                (NetMode::AutoAntiBlock, "Авто РФ"),
                (NetMode::UpstreamProxy, "Прокси"),
                (NetMode::Direct, "Прямой"),
            ] {
                let active = mode_cur == m;
                mode_row = mode_row.child(
                    action_pill(
                        ("auth_net_mode", m as usize),
                        lbl,
                        if active { pal.sc_orange } else { pal.surface },
                        if active { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let saved = this.hub.api.net().config();
                        if this.hub.net_draft.set_mode(m, &saved) {
                            this.hub.apply_net_draft(None, true);
                        }
                        cx.notify();
                    })),
                );
            }
            net_box = net_box.child(mode_row);

            if mode_cur == NetMode::AutoAntiBlock {
                let doh = app.hub.net_draft.use_doh;
                let sni = app.hub.net_draft.desync != DesyncStrategy::Disabled;
                net_box = net_box.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(
                            action_pill(
                                "auth_doh_toggle",
                                if doh { "DoH: ON" } else { "DoH: OFF" },
                                if doh { pal.ok_green } else { pal.surface },
                                if doh { pal.accent_fg } else { pal.text_primary },
                                pal,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hub.net_draft.use_doh = !this.hub.net_draft.use_doh;
                                this.hub.net_draft.mark_dirty();
                                this.hub.apply_net_draft(None, true);
                                cx.notify();
                            })),
                        )
                        .child(
                            action_pill(
                                "auth_sni_toggle",
                                if sni { "SNI Desync: ON" } else { "SNI Desync: OFF" },
                                if sni { pal.ok_green } else { pal.surface },
                                if sni { pal.accent_fg } else { pal.text_primary },
                                pal,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                let next = this.hub.net_draft.desync == DesyncStrategy::Disabled;
                                this.hub.net_draft.desync = if next {
                                    DesyncStrategy::Auto
                                } else {
                                    DesyncStrategy::Disabled
                                };
                                this.hub.net_draft.mark_dirty();
                                this.hub.apply_net_draft(None, true);
                                cx.notify();
                            })),
                        ),
                );
            }

            if matches!(mode_cur, NetMode::UpstreamProxy | NetMode::AutoAntiBlock) {
                let focused = app.active_field == ActiveTextField::ProxyUrl;
                let can_apply = app.hub.net_draft.can_apply(&saved_cfg, app.hub.net_config_saving);
                let testing = app.hub.net_draft.probe_testing;
                net_box = net_box
                    .child(
                        text_box_display(
                            "auth_proxy_input",
                            &app.hub.net_draft.upstream_proxy,
                            "socks5://127.0.0.1:1080",
                            focused,
                            false,
                            pal,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_field = ActiveTextField::ProxyUrl;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .child(
                                action_pill(
                                    "auth_proxy_apply",
                                    loc("Apply", "Применить"),
                                    if can_apply { pal.sc_orange } else { pal.surface },
                                    if can_apply { pal.accent_fg } else { pal.text_secondary },
                                    pal,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.hub.apply_net_draft(
                                        Some(loc("Proxy saved", "Настройки прокси сохранены")),
                                        true,
                                    );
                                    cx.notify();
                                })),
                            )
                            .child(
                                action_pill(
                                    "auth_proxy_test",
                                    if testing {
                                        loc("Testing…", "Проверка…")
                                    } else {
                                        loc("Test connection", "Проверить соединение")
                                    },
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
            }

            if let Some(ref res) = app.hub.net_draft.probe_result {
                let (txt, col) = match res {
                    Ok(m) => (m.clone(), pal.ok_green),
                    Err(e) => (e.clone(), pal.warn_amber),
                };
                net_box = net_box.child(div().text_xs().text_color(col).child(txt));
            }
            if let Some(err) = app
                .hub
                .net_draft
                .last_validation_error
                .as_deref()
                .or(app.hub.net_config_error.as_deref())
            {
                net_box = net_box.child(div().text_xs().text_color(pal.err_red).child(err.to_string()));
            }
            card = card.child(net_box);
        }
    }

    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(pal.bg)
        .child(card)
        .into_any_element()
}
