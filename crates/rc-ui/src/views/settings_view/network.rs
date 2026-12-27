use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_network_card(
    ui: &mut Ui,
    hub: &mut DataHub,
    accent: Color32,
    card_bg: Color32,
    card_stroke: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    rounding: f32,
    seg_bg: Color32,
    seg_act: Color32,
) {
    let saved_cfg = hub.api.net().config();
    hub.net_draft.ensure_initialized(&saved_cfg);
    let telem = hub.api.net().telemetry_snapshot();
    let mut should_apply = false;
    let mut should_test_draft = false;
    let mut apply_toast: Option<&str> = None;

    settings_section(card_bg, card_stroke, rounding).show(ui, |ui| {
            if hub.net_config_saving {
                ui.disable();
            }
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                let partial = hub.diag_report.as_ref().is_some_and(|r|
                    !(r.website_ok && r.api_ok && r.audio_cdn_ok && r.doh_ok));
                let dot = if telem.connected_ok && !partial {
                    Color32::from_rgb(52, 211, 153)
                } else {
                    Color32::from_rgb(245, 180, 65)
                };
                draw_icon(ui.painter(), ir, Icon::Shield, dot);
                ui.add_space(4.0);
                ui.label(txt_semi(tr("net.title"), 14.5, text_primary));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(txt_med(if partial { loc("Last check: partial access", "Последняя проверка · частичный доступ") } else { &telem.status_label }, 12.0, dot));
                });
            });

            ui.add_space(6.0);
            ui.label(txt_reg(
                format!(
                    "{}  ·  {}  ·  OK: {} (Pool: {})  ·  {:.1} MB",
                    telem.doh_provider,
                    telem.active_strategy,
                    telem.requests_ok,
                    telem.pool_hits,
                    telem.bytes_rx as f64 / (1024.0 * 1024.0)
                ),
                12.0,
                text_secondary,
            ));

            ui.add_space(12.0);
            let mut mode_pick = hub.net_draft.mode;
            if segmented_bar_wrapped(
                ui,
                &mut mode_pick,
                &[
                    (NetMode::AutoAntiBlock, &tr("net.mode_auto")),
                    (NetMode::UpstreamProxy, &tr("net.mode_proxy")),
                    (NetMode::WsProxy, "WS Proxy"),
                    (NetMode::Direct, &tr("net.mode_direct")),
                ],
                seg_bg,
                seg_act,
                text_secondary,
                text_primary,
                8.0,
            ) && hub.net_draft.set_mode(mode_pick, &saved_cfg)
            {
                should_apply = true;
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let diag_lbl = if hub.diag_running {
                    tr("net.diag_running")
                } else {
                    tr("net.check_conn")
                };
                if pill_btn(
                    ui,
                    "net_diag_btn",
                    &diag_lbl,
                    Some(Icon::Shield),
                    Vec2::new(168.0, 30.0),
                    accent,
                    accent,
                    Color32::WHITE,
                    None,
                    8.0,
                )
                .clicked()
                {
                    hub.run_diagnostics();
                }
                if pill_btn(
                    ui,
                    "net_rescan_btn",
                    &tr("net.refresh_routes"),
                    Some(Icon::Refresh),
                    Vec2::new(146.0, 30.0),
                    seg_bg,
                    seg_act,
                    text_primary,
                    None,
                    8.0,
                )
                .clicked()
                {
                    hub.refresh_routes_bg();
                }
            });

            if hub.net_draft.mode == NetMode::AutoAntiBlock {
                ui.add_space(12.0);
                ui.columns(2, |cols| {
                    if toggle_row(
                        &mut cols[0],
                        "net_doh_sw",
                        "DNS-over-HTTPS (AdGuard / CF / Google)",
                        &mut hub.net_draft.use_doh,
                        accent,
                        text_primary,
                    ) {
                        hub.net_draft.mark_dirty();
                        should_apply = true;
                    }
                    if toggle_row(
                        &mut cols[1],
                        "net_cf_sw",
                        loc(
                            "CloudFront Clean Edge Pool",
                            "Авто-пул чистых CloudFront IP",
                        ),
                        &mut hub.net_draft.use_cf_edge_pool,
                        accent,
                        text_primary,
                    ) {
                        hub.net_draft.mark_dirty();
                        should_apply = true;
                    }
                });
                ui.add_space(6.0);
                if toggle_row(
                    ui,
                    "net_auto_ref_sw",
                    &tr("net.auto_refresh"),
                    &mut hub.net_draft.auto_refresh_routes,
                    accent,
                    text_primary,
                ) {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
                ui.add_space(8.0);
                ui.label(txt_reg(tr("net.strategy"), 12.5, text_secondary));
                ui.add_space(4.0);
                if segmented_bar_wrapped(
                    ui,
                    &mut hub.net_draft.desync,
                    &[
                        (DesyncStrategy::Auto, "Auto"),
                        (DesyncStrategy::TlsMultiSplitSld, "midsld+KS"),
                        (DesyncStrategy::TlsKeyShareSplit, "KeyShare"),
                        (DesyncStrategy::TlsSni1ByteRecord, "SNI 1-Byte"),
                        (DesyncStrategy::TlsHeaderSplitSni, "Header+SNI"),
                        (DesyncStrategy::TlsSniMultiRecord, "SNI Multi"),
                        (DesyncStrategy::MicroChunks(2), "SNI Micro"),
                        (DesyncStrategy::TlsRecordSplit, "TLS Split"),
                        (DesyncStrategy::TlsRecordMicro, "TLS Micro"),
                        (DesyncStrategy::SplitSni, "TCP SNI"),
                        (DesyncStrategy::Split1Byte, "1-Byte"),
                        (DesyncStrategy::Disabled, "Off"),
                    ],
                    seg_bg,
                    seg_act,
                    text_secondary,
                    text_primary,
                    7.0,
                ) {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
                ui.add_space(6.0);
                if toggle_row(
                    ui,
                    "net_h1_fallback_sw",
                    loc(
                        "ALPN HTTP/1.1 fallback when HTTP/2 stalls",
                        "Авто-откат HTTP/2 → HTTP/1.1 при зависании потока",
                    ),
                    &mut hub.net_draft.prefer_http1_fallback,
                    accent,
                    text_primary,
                ) {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
                if toggle_row(
                    ui,
                    "net_oauth_pac_sw",
                    loc(
                        "Also route Google / Apple login pages via local PAC bridge",
                        "Маршрутизировать также страницы входа Google / Apple через PAC-мост",
                    ),
                    &mut hub.net_draft.auth_proxy_oauth_providers,
                    accent,
                    text_primary,
                ) {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
            }

            // Network Doctor visual summary panel (DoH, API, CloudFront CDN, Website, Strategy & CF Edge ping)
            ui.add_space(10.0);
            let ok_green = Color32::from_rgb(52, 211, 153);
            let bad_red = Color32::from_rgb(248, 113, 113);
            let warn_amber = Color32::from_rgb(245, 180, 65);
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 64))
                .stroke(Stroke::new(
                    1.0,
                    if let Some(ref rep) = hub.diag_report {
                        if rep.overall_ok {
                            Color32::from_rgba_unmultiplied(52, 211, 153, 110)
                        } else {
                            Color32::from_rgba_unmultiplied(248, 113, 113, 120)
                        }
                    } else {
                        card_stroke
                    },
                ))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(txt_bold("Network Doctor", 13.5, text_primary));
                        ui.add_space(6.0);
                        let edge_info = if let Some(ref rep) = hub.diag_report {
                            match (&rep.cf_edge_ip, rep.cf_edge_ping_ms) {
                                (Some(ip), Some(ms)) => {
                                    format!("{} · CF Edge {ip} ({ms} ms)", rep.active_strategy)
                                }
                                (Some(ip), None) => format!("{} · CF Edge {ip}", rep.active_strategy),
                                _ => rep.active_strategy.clone(),
                            }
                        } else if let Some(ref ip) = telem.active_edge_ip {
                            format!(
                                "{} · CF Edge {ip} ({} ms)",
                                telem.active_strategy, telem.edge_latency_ms
                            )
                        } else {
                            telem.active_strategy.clone()
                        };
                        ui.label(txt_reg(edge_info, 11.5, text_secondary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if pill_btn(
                                ui,
                                "net_doctor_copy_report",
                                loc("Copy report", "Скопировать отчёт"),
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
                                let mut report = format!(
                                    "Rustsound {} · Network Doctor Report\nOS: {} / {}\nMode: {:?}\nStrategy: {}\nDoH Provider: {}\nCF Edge: {} ({} ms)\n",
                                    env!("CARGO_PKG_VERSION"),
                                    std::env::consts::OS,
                                    std::env::consts::ARCH,
                                    saved_cfg.mode,
                                    telem.active_strategy,
                                    telem.doh_provider,
                                    telem.active_edge_ip.as_deref().unwrap_or("none"),
                                    telem.edge_latency_ms
                                );
                                if let Some(ref rep) = hub.diag_report {
                                    report.push_str(&format!(
                                        "DNS: {} ({} ms)\nAPI: {} ({} ms)\nCloudFront CDN: {} ({} ms)\nWebsite: {} ({} ms)\nWebAssets (client_id): {} ({} ms)\nOverall: {}\n",
                                        if rep.doh_ok { "OK" } else { "FAIL" },
                                        rep.doh_latency_ms,
                                        if rep.api_ok { "OK" } else { "FAIL" },
                                        rep.api_latency_ms,
                                        if rep.audio_cdn_ok { "OK" } else { "FAIL" },
                                        rep.cdn_latency_ms,
                                        if rep.website_ok { "OK" } else { "FAIL" },
                                        rep.website_latency_ms,
                                        if rep.assets_ok { "OK" } else { "FAIL" },
                                        rep.assets_latency_ms,
                                        rep.overall_ok
                                    ));
                                    for st in &rep.steps {
                                        let cat = st
                                            .error_category
                                            .as_deref()
                                            .map(|c| format!(" [{c}]"))
                                            .unwrap_or_default();
                                        report.push_str(&format!(
                                            "- [{}] {} | route={} | attempts={} | {} ms{}: {}\n",
                                            if st.ok { "OK" } else { "FAIL" },
                                            st.name,
                                            st.route,
                                            st.attempts,
                                            st.latency_ms,
                                            cat,
                                            st.detail
                                        ));
                                    }
                                }
                                ui.ctx().copy_text(report);
                                hub.push_toast(loc(
                                    "Network Doctor report copied (no tokens)",
                                    "Отчёт Network Doctor скопирован (без токенов)",
                                ));
                            }
                        });
                    });

                    ui.add_space(8.0);
                    let (doh_st, api_st, cdn_st, web_st) = if let Some(ref rep) = hub.diag_report {
                        (
                            (Some(rep.doh_ok), format!("{} ms", rep.doh_latency_ms)),
                            (Some(rep.api_ok), format!("{} ms", rep.api_latency_ms)),
                            (Some(rep.audio_cdn_ok), format!("{} ms", rep.cdn_latency_ms)),
                            (Some(rep.website_ok), format!("{} ms", rep.website_latency_ms)),
                        )
                    } else {
                        (
                            (None, telem.doh_provider.clone()),
                            (
                                Some(telem.connected_ok),
                                format!("{} ms", telem.edge_latency_ms),
                            ),
                            (
                                None,
                                telem
                                    .active_edge_ip
                                    .clone()
                                    .unwrap_or_else(|| "—".to_string()),
                            ),
                            (None, loc("Not tested", "Не проверено").to_string()),
                        )
                    };

                    ui.columns(4, |cols| {
                        for (idx, (title, (ok_opt, sub))) in [
                            ("DoH", doh_st),
                            ("API", api_st),
                            ("CloudFront CDN", cdn_st),
                            ("Website", web_st),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let (badge_txt, badge_col) = match ok_opt {
                                Some(true) => ("OK", ok_green),
                                Some(false) => ("FAIL", bad_red),
                                None => ("IDLE", warn_amber),
                            };
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                                .stroke(Stroke::new(
                                    1.0,
                                    Color32::from_rgba_unmultiplied(
                                        badge_col.r(),
                                        badge_col.g(),
                                        badge_col.b(),
                                        90,
                                    ),
                                ))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(&mut cols[idx], |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(txt_semi(title, 11.5, text_primary));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(txt_bold(badge_txt, 10.5, badge_col));
                                        });
                                    });
                                    let short_sub: String = sub.chars().take(20).collect();
                                    ui.label(txt_reg(short_sub, 10.5, text_secondary));
                                });
                        }
                    });

                    if hub.diag_running {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(txt_reg(tr("net.diag_running"), 12.0, text_secondary));
                        });
                    } else if let Some(ref rep) = hub.diag_report {
                        ui.add_space(8.0);
                        for st in &rep.steps {
                            let s_col = if st.ok { ok_green } else { bad_red };
                            let cat = st
                                .error_category
                                .as_deref()
                                .map(|c| format!(" · {c}"))
                                .unwrap_or_default();
                            ui.label(txt_reg(
                                format!(
                                    "[{}] {} ({} ms, {}x, {}{}) — {}",
                                    if st.ok { "OK" } else { "FAIL" },
                                    st.name,
                                    st.latency_ms,
                                    st.attempts,
                                    st.route,
                                    cat,
                                    st.detail
                                ),
                                11.2,
                                s_col,
                            ));
                        }
                        ui.add_space(4.0);
                        ui.label(txt_med(&rep.recommendation, 11.8, text_primary));
                    }
                });

            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(
                        &mut hub.net_draft.data_saver_mode,
                        loc(
                            "Data Saver (64–128 kbps Opus for mobile hotspots)",
                            "Экономия трафика (64–128 kbps Opus для мобильного интернета)",
                        ),
                    )
                    .changed()
                {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
                if pill_btn(
                    ui,
                    "net_quick_selftest",
                    if hub.selftest_running {
                        "Проверка..."
                    } else {
                        "Авто-самотест + пинг"
                    },
                    Some(Icon::Refresh),
                    Vec2::new(168.0, 28.0),
                    seg_bg,
                    seg_act,
                    text_primary,
                    None,
                    8.0,
                )
                .clicked()
                {
                    hub.run_quick_selftest();
                }
                if let Some(ref st_msg) = hub.selftest_status {
                    ui.label(txt_med(st_msg, 12.0, accent));
                }
            });

            ui.add_space(12.0);
            let mut commit_net_draft = false;
            ui.columns(2, |cols| {
                cols[0].label(txt_reg(
                    if hub.net_draft.mode == NetMode::UpstreamProxy {
                        "SOCKS5 / HTTP(S) прокси (обязательно для режима «Прокси»)"
                    } else {
                        "Резервный SOCKS5 / HTTP(S) прокси (работает и в Авто)"
                    },
                    11.5,
                    text_secondary,
                ));
                cols[0].add_space(4.0);
                Frame::new()
                    .fill(seg_bg)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(&mut cols[0], |ui| {
                        let r = ui.add(
                            TextEdit::singleline(&mut hub.net_draft.upstream_proxy)
                                .char_limit(4096)
                                .frame(Frame::NONE)
                                .font(font_regular(12.5))
                                .hint_text("socks5://127.0.0.1:1080 | https://proxy:8443")
                                .desired_width(ui.available_width()),
                        );
                        if r.changed() {
                            hub.net_draft.mark_dirty();
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            commit_net_draft = true;
                        }
                    });

                cols[1].label(txt_reg(
                    "Публичный API-релей HTTPS (только поиск/каталог без токена)",
                    11.5,
                    text_secondary,
                ));
                cols[1].add_space(4.0);
                Frame::new()
                    .fill(seg_bg)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(&mut cols[1], |ui| {
                        let r = ui.add(
                            TextEdit::singleline(&mut hub.net_draft.api_relay_base)
                                .char_limit(4096)
                                .frame(Frame::NONE)
                                .font(font_regular(12.5))
                                .hint_text("https://worker.workers.dev")
                                .desired_width(ui.available_width()),
                        );
                        if r.changed() {
                            hub.net_draft.mark_dirty();
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            commit_net_draft = true;
                        }
                    });
            });

            ui.add_space(8.0);
            ui.columns(2, |cols| {
                cols[0].label(txt_reg(
                    "MTProto работает только с Telegram. Для SoundCloud используй HTTP/SOCKS5 или совместимый WS-прокси.",
                    11.5, text_secondary,
                ));
                // WS proxy field
                cols[1].label(txt_reg(
                    if hub.net_draft.mode == NetMode::WsProxy {
                        "WebSocket прокси (обязательно для режима «WS Proxy»)"
                    } else {
                        "WebSocket прокси (wss:// туннель через CDN)"
                    },
                    11.5,
                    text_secondary,
                ));
                cols[1].add_space(4.0);
                Frame::new()
                    .fill(seg_bg)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(&mut cols[1], |ui| {
                        let r = ui.add(
                            TextEdit::singleline(&mut hub.net_draft.ws_proxy)
                                .char_limit(4096)
                                .frame(Frame::NONE)
                                .font(font_regular(12.5))
                                .hint_text("wss://tunnel.example.com/proxy")
                                .desired_width(ui.available_width()),
                        );
                        if r.changed() {
                            hub.net_draft.mark_dirty();
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            commit_net_draft = true;
                        }
                    });
            });

            ui.add_space(8.0);
            ui.label(txt_reg(
                loc(
                    "Custom DoH URL (optional, HTTPS dns-json endpoint)",
                    "Свой DoH URL (необязательно, HTTPS dns-json)",
                ),
                11.5,
                text_secondary,
            ));
            ui.add_space(4.0);
            Frame::new()
                .fill(seg_bg)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    let r = ui.add(
                        TextEdit::singleline(&mut hub.net_draft.custom_doh_url)
                            .char_limit(1024)
                            .frame(Frame::NONE)
                            .font(font_regular(12.5))
                            .hint_text("https://unfiltered.adguard-dns.com/resolve")
                            .desired_width(ui.available_width()),
                    );
                    if r.changed() {
                        hub.net_draft.mark_dirty();
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        commit_net_draft = true;
                    }
                });

            ui.add_space(6.0);
            let can_apply = hub.net_draft.can_apply(&saved_cfg, hub.net_config_saving);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled_ui(can_apply, |ui| {
                        pill_btn(
                            ui,
                            "apply_net_proxy_relay",
                            loc("Apply Proxy / Relay", "Применить прокси / релей"),
                            None,
                            Vec2::new(178.0, 26.0),
                            if can_apply { accent } else { seg_bg },
                            seg_act,
                            if can_apply {
                                contrast_fg(accent)
                            } else {
                                text_secondary
                            },
                            None,
                            7.0,
                        )
                    })
                    .inner
                    .clicked()
                {
                    commit_net_draft = true;
                }
                if ui
                    .add_enabled_ui(!hub.net_draft.probe_testing && !hub.net_config_saving, |ui| {
                        pill_btn(
                            ui,
                            "test_net_draft_btn",
                            if hub.net_draft.probe_testing {
                                loc("Testing…", "Проверка…")
                            } else {
                                loc("Test before save", "Проверить соединение")
                            },
                            Some(Icon::Shield),
                            Vec2::new(168.0, 26.0),
                            seg_bg,
                            seg_act,
                            text_primary,
                            None,
                            7.0,
                        )
                    })
                    .inner
                    .clicked()
                {
                    should_test_draft = true;
                }
                if hub.net_config_saving {
                    ui.spinner();
                    ui.label(txt_reg(
                        loc("Saving…", "Сохранение…"),
                        11.5,
                        text_secondary,
                    ));
                }
            });
            if let Some(ref probe_res) = hub.net_draft.probe_result {
                ui.add_space(4.0);
                match probe_res {
                    Ok(ok_msg) => {
                        ui.label(txt_med(ok_msg, 11.5, ok_green));
                    }
                    Err(err_msg) => {
                        ui.label(txt_reg(err_msg, 11.5, warn_amber));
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
                ui.label(txt_reg(err, 11.5, Color32::from_rgb(248, 113, 113)));
            }
            if commit_net_draft {
                should_apply = true;
                apply_toast = Some(loc(
                    "Proxy / relay settings saved",
                    "Настройки прокси / релея сохранены",
                ));
            }

            // Optional elevated packet-level zapret2 helper card (main app stays non-elevated).
            ui.add_space(12.0);
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 8))
                .stroke(Stroke::new(1.0, card_stroke))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let helper_running = ui.ctx().data(|d| {
                        let key = egui::Id::unique("z2_helper_poll");
                        d.get_temp::<(std::time::Instant, bool)>(key)
                    });
                    let is_running = match helper_running {
                        Some((ts, val)) if ts.elapsed() < std::time::Duration::from_secs(3) => val,
                        _ => {
                            let val = rc_net::zapret_helper::is_helper_running();
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::unique("z2_helper_poll"),
                                    (std::time::Instant::now(), val),
                                );
                            });
                            val
                        }
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(txt_bold(
                            loc(
                                "Advanced DPI bypass (zapret 2.0 / winws2)",
                                "Продвинутый обход (zapret 2.0 / winws2)",
                            ),
                            13.5,
                            text_primary,
                        ));
                        let st_color = if is_running { ok_green } else { text_secondary };
                        ui.label(txt_med(
                            if is_running {
                                loc("· Active", "· Запущен")
                            } else {
                                loc("· Off (user-space active)", "· Выключен (работает user-space)")
                            },
                            11.5,
                            st_color,
                        ));
                    });
                    ui.add_space(4.0);
                    ui.label(txt_reg(
                        loc(
                            "Rustsound itself never runs as Administrator. This optional helper uses a user-supplied winws2.exe / nfqws2 binary (WinDivert / NFQUEUE) scoped strictly to SoundCloud domains, with UAC requested only for the helper.",
                            "Сам Rustsound не запускается от имени администратора. Этот опциональный помощник использует твой winws2.exe / nfqws2 (WinDivert / NFQUEUE) только для доменов SoundCloud; права UAC запрашиваются только для помощника.",
                        ),
                        11.5,
                        text_secondary,
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let bin_resp = ui.add(
                            TextEdit::singleline(&mut hub.net_draft.zapret2_binary_path)
                                .hint_text(loc(
                                    "Path to winws2.exe / nfqws2",
                                    "Путь к winws2.exe / nfqws2",
                                ))
                                .desired_width((ui.available_width() - 120.0).max(160.0)),
                        );
                        if bin_resp.changed() {
                            hub.net_draft.mark_dirty();
                        }
                        if ui
                            .button(loc("Browse…", "Выбрать…"))
                            .clicked()
                            && let Some(path) = rfd::FileDialog::new().pick_file()
                        {
                            hub.net_draft.zapret2_binary_path = path.to_string_lossy().to_string();
                            hub.net_draft.mark_dirty();
                        }
                    });
                    ui.add_space(6.0);
                    let sha_resp = ui.add(
                        TextEdit::singleline(&mut hub.net_draft.zapret2_pinned_sha256)
                            .hint_text(loc(
                                "Optional expected SHA-256 (64 hex chars)",
                                "Необязательный SHA-256 для проверки файла (64 hex)",
                            ))
                            .desired_width(ui.available_width()),
                    );
                    if sha_resp.changed() {
                        hub.net_draft.mark_dirty();
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for preset in rc_net::Zapret2Preset::ALL {
                            let sel = hub.net_draft.zapret2_preset == *preset;
                            if ui.selectable_label(sel, preset.title()).clicked() && !sel {
                                hub.net_draft.zapret2_preset = *preset;
                                hub.net_draft.mark_dirty();
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if pill_btn(
                            ui,
                            "z2_start_btn",
                            loc("Start helper (UAC)", "Запустить (UAC)"),
                            Some(Icon::Shield),
                            Vec2::new(152.0, 28.0),
                            accent,
                            accent,
                            contrast_fg(accent),
                            None,
                            7.0,
                        )
                        .clicked()
                        {
                            let helper_cfg = rc_net::Zapret2HelperConfig {
                                enabled: true,
                                binary_path: Some(hub.net_draft.zapret2_binary_path.trim().to_string())
                                    .filter(|s| !s.is_empty()),
                                preset: hub.net_draft.zapret2_preset,
                                autostart_task: hub.net_draft.zapret2_autostart_task,
                                pinned_sha256: Some(hub.net_draft.zapret2_pinned_sha256.trim().to_string())
                                    .filter(|s| !s.is_empty()),
                            };
                            let state_dir = hub.api.storage().paths().root.clone();
                            let include_oauth = hub.net_draft.auth_proxy_oauth_providers;
                            hub.net_draft.zapret2_status = Some(
                                rc_net::zapret_helper::launch_helper_elevated(
                                    &helper_cfg,
                                    &state_dir,
                                    include_oauth,
                                )
                                .map(|()| {
                                    loc(
                                        "Helper launched with SoundCloud hostlist",
                                        "Помощник запущен с hostlist только для SoundCloud",
                                    )
                                    .to_string()
                                })
                                .map_err(|e| {
                                    format!(
                                        "{e:#} — {}",
                                        loc(
                                            "continuing in user-space AutoAntiBlock",
                                            "продолжаем в user-space AutoAntiBlock"
                                        )
                                    )
                                }),
                            );
                            ui.ctx().data_mut(|d| {
                                d.remove::<(std::time::Instant, bool)>(egui::Id::unique("z2_helper_poll"));
                            });
                            should_apply = true;
                        }
                        if pill_btn(
                            ui,
                            "z2_stop_btn",
                            loc("Stop helper", "Остановить"),
                            None,
                            Vec2::new(112.0, 28.0),
                            seg_bg,
                            seg_act,
                            text_primary,
                            None,
                            7.0,
                        )
                        .clicked()
                        {
                            hub.net_draft.zapret2_status = Some(
                                rc_net::zapret_helper::stop_helper()
                                    .map(|()| loc("Helper stopped", "Помощник остановлен").to_string())
                                    .map_err(|e| format!("{e:#}")),
                            );
                            ui.ctx().data_mut(|d| {
                                d.remove::<(std::time::Instant, bool)>(egui::Id::unique("z2_helper_poll"));
                            });
                        }
                        if toggle_row(
                            ui,
                            "z2_schtask_sw",
                            loc(
                                "Windows Task Scheduler autostart (no repeat UAC)",
                                "Автозапуск через Планировщик Windows (без повторных UAC)",
                            ),
                            &mut hub.net_draft.zapret2_autostart_task,
                            accent,
                            text_primary,
                        ) {
                            let helper_cfg = rc_net::Zapret2HelperConfig {
                                enabled: hub.net_draft.zapret2_autostart_task,
                                binary_path: Some(hub.net_draft.zapret2_binary_path.trim().to_string())
                                    .filter(|s| !s.is_empty()),
                                preset: hub.net_draft.zapret2_preset,
                                autostart_task: hub.net_draft.zapret2_autostart_task,
                                pinned_sha256: Some(hub.net_draft.zapret2_pinned_sha256.trim().to_string())
                                    .filter(|s| !s.is_empty()),
                            };
                            let state_dir = hub.api.storage().paths().root.clone();
                            let include_oauth = hub.net_draft.auth_proxy_oauth_providers;
                            if let Err(err) = rc_net::zapret_helper::set_autostart_task(
                                hub.net_draft.zapret2_autostart_task,
                                &helper_cfg,
                                &state_dir,
                                include_oauth,
                            ) {
                                hub.net_draft.zapret2_autostart_task = false;
                                hub.net_draft.zapret2_status = Some(Err(format!("{err:#}")));
                            } else {
                                hub.net_draft.zapret2_status = Some(Ok(
                                    if hub.net_draft.zapret2_autostart_task {
                                        loc("Scheduled task created", "Задача автозапуска создана")
                                    } else {
                                        loc("Scheduled task removed", "Задача автозапуска удалена")
                                    }
                                    .to_string(),
                                ));
                                hub.net_draft.mark_dirty();
                                should_apply = true;
                            }
                        }
                    });
                    if let Some(ref z_res) = hub.net_draft.zapret2_status {
                        ui.add_space(4.0);
                        match z_res {
                            Ok(m) => {
                                ui.label(txt_reg(m, 11.5, ok_green));
                            }
                            Err(e) => {
                                ui.label(txt_reg(e, 11.5, warn_amber));
                            }
                        }
                    }
                });
        });

    if should_test_draft {
        hub.test_net_draft_connectivity();
    }
    if should_apply {
        hub.apply_net_draft(apply_toast, false);
    }
}
