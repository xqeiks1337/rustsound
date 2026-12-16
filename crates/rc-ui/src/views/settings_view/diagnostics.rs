use super::*;
use rc_ui_core::perf::{PerfTelemetry, SupportReportContext};

pub fn build_support_context(
    ctx: &egui::Context,
    hub: &DataHub,
    audio: &AudioEngine,
    ui_mode_label: &str,
) -> SupportReportContext {
    let snap = audio.snapshot();
    let cfg = hub.api.net().config();
    let telem = hub.api.net().telemetry_snapshot();
    let screen = ctx.content_rect();
    let ppp = ctx.pixels_per_point();
    let hz = crate::win_dwm::monitor_refresh_hz(0);

    let audio_device = match (&snap.actual_output_device, snap.output_is_fallback, &snap.device_health) {
        (Some(dev), true, _) => format!("{dev} (fallback -> default)"),
        (Some(dev), false, _) => dev.clone(),
        (None, _, health) => format!("none ({health:?})"),
    };
    let auth_stage = match &hub.auth {
        crate::state::AuthPhase::Authenticated(_) => "Authenticated".to_string(),
        crate::state::AuthPhase::CheckingSaved => "CheckingSaved".to_string(),
        crate::state::AuthPhase::SigningIn => match &hub.browser_login_stage {
            Some(st) => format!("SigningIn({st:?})"),
            None => "SigningIn".to_string(),
        },
        crate::state::AuthPhase::Required { error } => {
            if error.is_some() {
                "Required(error)".to_string()
            } else {
                "Required".to_string()
            }
        }
    };
    let launch_mode = if std::env::args().any(|a| a == "--safe-warp") {
        "safe-warp"
    } else if std::env::args().any(|a| a == "--safe") {
        "safe"
    } else {
        "normal"
    };

    SupportReportContext {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        build_id: format!("{}-{}-egui", std::env::consts::OS, std::env::consts::ARCH),
        windows_version: crate::win_dwm::windows_version_string(),
        ui_engine: format!("egui/wgpu ({ui_mode_label})"),
        launch_mode: launch_mode.to_string(),
        gpu_info: if launch_mode == "safe-warp" {
            "Microsoft Basic Render Driver (WARP)".to_string()
        } else {
            "wgpu/DX12-GL Hardware".to_string()
        },
        display_info: format!(
            "{:.0}x{:.0} @ {}Hz (DPI {:.2}x)",
            screen.width() * ppp,
            screen.height() * ppp,
            hz,
            ppp
        ),
        performance_profile: format!(
            "{:?} | anim={} | fps_limit={}",
            hub.prefs.performance_profile,
            hub.prefs.animations_enabled,
            hub.prefs
                .fps_limit
                .map(|v| v.to_string())
                .unwrap_or_else(|| "auto".to_string())
        ),
        audio_device,
        audio_stage: format!("{:?} · {}", snap.state, snap.playback_stage.label_ru()),
        auth_stage,
        network_mode: format!(
            "{:?} | strategy={} | doh={}",
            cfg.mode, telem.active_strategy, telem.doh_provider
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_diagnostics_card(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    perf: &PerfTelemetry,
    ui_mode_label: &str,
    accent: Color32,
    card_bg: Color32,
    card_stroke: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    rounding: f32,
    seg_bg: Color32,
    seg_act: Color32,
) {
    let m = perf.metrics();
    let st = perf.startup_timings();
    let snap = audio.snapshot();

    settings_section(card_bg, card_stroke, rounding).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            draw_icon(ui.painter(), ir, Icon::Shield, accent);
            ui.add_space(4.0);
            ui.label(txt_semi(
                loc("Diagnostics & Support Report", "Диагностика и отчёт для поддержки"),
                14.5,
                text_primary,
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(txt_reg(
                    loc("No tokens · No auto-send", "Без токенов · Без автоотправки"),
                    11.5,
                    Color32::from_rgb(52, 211, 153),
                ));
            });
        });
        ui.add_space(6.0);
        ui.label(txt_reg(
            loc(
                "View live frame/audio/cache telemetry or export a sanitized plain-text report without tokens, cookies, passwords, signed URLs, or personal paths.",
                "Просмотр телеметрии кадров/аудио/кэша и экспорт безопасного текстового отчёта (без токенов, cookie, паролей, подписанных ссылок и личных путей).",
            ),
            12.0,
            text_secondary,
        ));
        ui.add_space(10.0);

        // Key metrics strip
        ui.columns(4, |cols| {
            let tiles = [
                (
                    "FPS / Frame",
                    format!("{:.0} fps · p95 {:.1}ms", m.fps, m.p95_frame_ms),
                    if m.p95_frame_ms > 33.0 {
                        Color32::from_rgb(245, 180, 65)
                    } else {
                        Color32::from_rgb(52, 211, 153)
                    },
                ),
                (
                    "Hitches",
                    format!(
                        "50:{} 100:{} 250:{} 500:{}",
                        m.hitch_50_count, m.hitch_100_count, m.hitch_250_count, m.hitch_500_count
                    ),
                    if m.hitch_250_count + m.hitch_500_count > 0 {
                        Color32::from_rgb(248, 113, 113)
                    } else {
                        text_primary
                    },
                ),
                (
                    "Audio / PCM",
                    format!(
                        "{:.1}s buf · ur:{} miss:{}",
                        m.audio_buffered_secs, m.pcm_underruns, m.pcm_lock_misses
                    ),
                    if m.pcm_underruns > 0 {
                        Color32::from_rgb(245, 180, 65)
                    } else {
                        Color32::from_rgb(52, 211, 153)
                    },
                ),
                (
                    "Memory / Cache",
                    format!(
                        "{} MiB · tex:{} ({}h)",
                        m.ram_mib.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                        m.cached_textures,
                        m.texture_cache_hits
                    ),
                    text_primary,
                ),
            ];
            for (idx, (title, val, col)) in tiles.into_iter().enumerate() {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 56))
                    .stroke(Stroke::new(1.0, card_stroke))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(&mut cols[idx], |ui| {
                        ui.label(txt_reg(title, 10.5, text_secondary));
                        ui.label(txt_med(val, 11.2, col));
                    });
            }
        });

        ui.add_space(8.0);
        ui.label(txt_reg(
            format!(
                "Startup: DB {}ms · Fonts {}ms · 1stFrame {}ms · Interactive {}ms  |  SQLite max: {:.1}ms  |  Inbox: {}  |  Stage: {}",
                st.storage_open_ms.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                st.fonts_load_ms.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                st.first_frame_ms.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                st.interactive_ready_ms.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into()),
                m.sqlite_max_ms,
                m.inbox_queue_depth,
                snap.playback_stage.label_ru(),
            ),
            11.3,
            text_secondary,
        ));

        ui.add_space(10.0);
        let report_ctx = build_support_context(ui.ctx(), hub, audio, ui_mode_label);
        let report_text = perf.build_support_report(&report_ctx);

        ui.horizontal_wrapped(|ui| {
            if pill_btn(
                ui,
                "diag_copy_support_report",
                loc("Copy Support Report", "Скопировать отчёт"),
                None,
                Vec2::new(158.0, 28.0),
                accent,
                accent,
                contrast_fg(accent),
                None,
                8.0,
            )
            .clicked()
            {
                ui.ctx().copy_text(report_text.clone());
                hub.push_toast(loc(
                    "Support report copied to clipboard (no secrets)",
                    "Отчёт поддержки скопирован в буфер (без секретов)",
                ));
            }
            if pill_btn(
                ui,
                "diag_save_support_txt",
                loc("Save TXT…", "Сохранить TXT…"),
                Some(Icon::Download),
                Vec2::new(136.0, 28.0),
                seg_bg,
                seg_act,
                text_primary,
                None,
                8.0,
            )
            .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("rustsound-diagnostics-report.txt")
                    .add_filter("Text Report", &["txt"])
                    .save_file()
            {
                match std::fs::write(&path, &report_text) {
                    Ok(()) => hub.push_toast(loc(
                        "Diagnostics report saved to TXT",
                        "Отчёт диагностики сохранён в TXT",
                    )),
                    Err(e) => hub.push_toast(format!("Не удалось сохранить отчёт: {e}")),
                }
            }
            if pill_btn(
                ui,
                "diag_toggle_perf_hud",
                if hub.prefs.perf_hud_open {
                    loc("Hide Perf HUD (Ctrl+Shift+P)", "Скрыть Perf HUD (Ctrl+Shift+P)")
                } else {
                    loc("Show Perf HUD (Ctrl+Shift+P)", "Показать Perf HUD (Ctrl+Shift+P)")
                },
                None,
                Vec2::new(205.0, 28.0),
                if hub.prefs.perf_hud_open { accent } else { seg_bg },
                seg_act,
                if hub.prefs.perf_hud_open {
                    contrast_fg(accent)
                } else {
                    text_primary
                },
                None,
                8.0,
            )
            .clicked()
            {
                hub.prefs.perf_hud_open = !hub.prefs.perf_hud_open;
                hub.save_prefs();
            }
            if pill_btn(
                ui,
                "diag_reset_peaks",
                loc("Reset Peaks", "Сбросить пики"),
                Some(Icon::Refresh),
                Vec2::new(124.0, 28.0),
                seg_bg,
                seg_act,
                text_primary,
                None,
                8.0,
            )
            .clicked()
            {
                perf.reset_frame_peaks();
                hub.push_toast(loc("Frame peaks reset", "Пики кадров сброшены"));
            }
        });

        ui.add_space(10.0);
        ui.label(txt_med(
            loc("Preview of report text before copy/save:", "Предпросмотр текста отчёта перед копированием:"),
            11.5,
            text_secondary,
        ));
        ui.add_space(4.0);
        Frame::new()
            .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 72))
            .stroke(Stroke::new(1.0, card_stroke))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("support_report_preview_scroll")
                    .max_height(190.0)
                    .show(ui, |ui| {
                        let mut ro = report_text.as_str();
                        ui.add(
                            TextEdit::multiline(&mut ro)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .frame(Frame::NONE),
                        );
                    });
            });
    });
}
