use super::*;
use rc_ui_core::perf::{PerfTelemetry, SupportReportContext};

#[cfg(target_os = "linux")]
mod linux_probes {
    use std::process::Command;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ProbeStatus {
        Ok,
        Warn,
        Missing,
    }

    #[derive(Debug, Clone)]
    pub struct ProbeItem {
        pub name: &'static str,
        pub status: ProbeStatus,
        pub detail: String,
    }

    #[derive(Default)]
    struct ProbeCache {
        items: Vec<ProbeItem>,
        updated: Option<Instant>,
        pending: bool,
    }

    pub fn cached_or_spawn(ctx: &egui::Context, force_refresh: bool) -> (Vec<ProbeItem>, bool) {
        let id = egui::Id::unique("linux_env_diag_probes");
        let shared = ctx.data_mut(|d| {
            d.get_temp_mut_or_insert_with(id, || Arc::new(Mutex::new(ProbeCache::default())))
                .clone()
        });
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let stale = guard
            .updated
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60));
        if !guard.pending && (force_refresh || stale) {
            guard.pending = true;
            let shared_bg = shared.clone();
            let ctx_bg = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("rc-linux-diag-probe".into())
                .spawn(move || {
                    let items = run_all_probes();
                    let mut g = shared_bg.lock().unwrap_or_else(|e| e.into_inner());
                    g.items = items;
                    g.updated = Some(Instant::now());
                    g.pending = false;
                    ctx_bg.request_repaint();
                });
        }
        (guard.items.clone(), guard.pending)
    }

    pub fn format_for_report(items: &[ProbeItem]) -> String {
        let mut out = String::from("\n--- Linux Environment Probes ---\n");
        if items.is_empty() {
            out.push_str("(probing...)\n");
            return out;
        }
        for item in items {
            let tag = match item.status {
                ProbeStatus::Ok => "OK",
                ProbeStatus::Warn => "WARN",
                ProbeStatus::Missing => "MISSING",
            };
            out.push_str(&format!("[{tag}] {}: {}\n", item.name, item.detail));
        }
        out
    }

    fn run_all_probes() -> Vec<ProbeItem> {
        let (secret_svc, sni_watcher, portal_gs) = probe_dbus_services();
        vec![
            probe_ffmpeg_pair(),
            secret_svc,
            sni_watcher,
            portal_gs,
            probe_audio_server(),
            probe_display_and_gpu(),
        ]
    }

    fn probe_cmd_version(bin: &str) -> Option<String> {
        let out = Command::new(bin).arg("-version").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let first = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        let ver = first
            .split_whitespace()
            .nth(2)
            .unwrap_or("ok")
            .chars()
            .take(24)
            .collect::<String>();
        Some(ver)
    }

    fn probe_ffmpeg_pair() -> ProbeItem {
        let ffmpeg = probe_cmd_version("ffmpeg");
        let ffprobe = probe_cmd_version("ffprobe");
        match (ffmpeg, ffprobe) {
            (Some(fv), Some(pv)) => ProbeItem {
                name: "ffmpeg / ffprobe",
                status: ProbeStatus::Ok,
                detail: format!("ffmpeg {fv}, ffprobe {pv}"),
            },
            (Some(fv), None) => ProbeItem {
                name: "ffmpeg / ffprobe",
                status: ProbeStatus::Warn,
                detail: format!("ffmpeg {fv}, ffprobe missing"),
            },
            (None, Some(pv)) => ProbeItem {
                name: "ffmpeg / ffprobe",
                status: ProbeStatus::Warn,
                detail: format!("ffmpeg missing, ffprobe {pv}"),
            },
            (None, None) => ProbeItem {
                name: "ffmpeg / ffprobe",
                status: ProbeStatus::Missing,
                detail: "missing (live video wallpapers disabled)".into(),
            },
        }
    }

    fn probe_dbus_services() -> (ProbeItem, ProbeItem, ProbeItem) {
        let fallback = (
            ProbeItem {
                name: "Secret Service",
                status: ProbeStatus::Missing,
                detail: "session D-Bus unavailable (using 0600 keyfile)".into(),
            },
            ProbeItem {
                name: "StatusNotifierWatcher",
                status: ProbeStatus::Missing,
                detail: "session D-Bus unavailable".into(),
            },
            ProbeItem {
                name: "GlobalShortcuts Portal",
                status: ProbeStatus::Missing,
                detail: "session D-Bus unavailable".into(),
            },
        );
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return fallback;
        };
        rt.block_on(async move {
            let Ok(Ok(conn)) =
                tokio::time::timeout(Duration::from_millis(1200), zbus::Connection::session()).await
            else {
                return fallback;
            };
            let has_owner = |name: &'static str| {
                let c = conn.clone();
                async move {
                    tokio::time::timeout(
                        Duration::from_millis(800),
                        c.call_method(
                            Some("org.freedesktop.DBus"),
                            "/org/freedesktop/DBus",
                            Some("org.freedesktop.DBus"),
                            "NameHasOwner",
                            &(name,),
                        ),
                    )
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .and_then(|m| m.body().deserialize::<bool>().ok())
                    .unwrap_or(false)
                }
            };

            let activatable: Vec<String> = tokio::time::timeout(
                Duration::from_millis(800),
                conn.call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "ListActivatableNames",
                    &(),
                ),
            )
            .await
            .ok()
            .and_then(|r| r.ok())
            .and_then(|m| m.body().deserialize::<Vec<String>>().ok())
            .unwrap_or_default();
            let is_activatable = |name: &str| activatable.iter().any(|n| n == name);

            let secrets = if has_owner("org.freedesktop.secrets").await {
                ProbeItem {
                    name: "Secret Service",
                    status: ProbeStatus::Ok,
                    detail: "org.freedesktop.secrets active".into(),
                }
            } else if is_activatable("org.freedesktop.secrets") {
                ProbeItem {
                    name: "Secret Service",
                    status: ProbeStatus::Warn,
                    detail: "activatable (not running yet)".into(),
                }
            } else {
                ProbeItem {
                    name: "Secret Service",
                    status: ProbeStatus::Warn,
                    detail: "absent (using 0600 local keyfile)".into(),
                }
            };

            let sni = if has_owner("org.kde.StatusNotifierWatcher").await {
                ProbeItem {
                    name: "StatusNotifierWatcher",
                    status: ProbeStatus::Ok,
                    detail: "tray watcher active".into(),
                }
            } else {
                ProbeItem {
                    name: "StatusNotifierWatcher",
                    status: ProbeStatus::Warn,
                    detail: "absent (hide-to-tray disabled)".into(),
                }
            };

            let portal_running = has_owner("org.freedesktop.portal.Desktop").await;
            let portal_item = if !portal_running && !is_activatable("org.freedesktop.portal.Desktop") {
                ProbeItem {
                    name: "GlobalShortcuts Portal",
                    status: ProbeStatus::Missing,
                    detail: "xdg-desktop-portal absent".into(),
                }
            } else {
                let ver_opt = tokio::time::timeout(
                    Duration::from_millis(1200),
                    conn.call_method(
                        Some("org.freedesktop.portal.Desktop"),
                        "/org/freedesktop/portal/desktop",
                        Some("org.freedesktop.DBus.Properties"),
                        "Get",
                        &("org.freedesktop.portal.GlobalShortcuts", "version"),
                    ),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
                .and_then(|m| m.body().deserialize::<zbus::zvariant::OwnedValue>().ok())
                .and_then(|v| u32::try_from(v).ok());
                match ver_opt {
                    Some(v) => ProbeItem {
                        name: "GlobalShortcuts Portal",
                        status: ProbeStatus::Ok,
                        detail: format!("available (v{v})"),
                    },
                    None => ProbeItem {
                        name: "GlobalShortcuts Portal",
                        status: ProbeStatus::Warn,
                        detail: "portal present without GlobalShortcuts".into(),
                    },
                }
            };

            (secrets, sni, portal_item)
        })
    }

    fn probe_audio_server() -> ProbeItem {
        let mut servers: Vec<&str> = Vec::new();
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
        let pipewire_sock = runtime_dir
            .as_ref()
            .is_some_and(|d| d.join("pipewire-0").exists())
            || std::env::var_os("PIPEWIRE_REMOTE").is_some();
        let pactl_server = Command::new("pactl")
            .arg("info")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .find_map(|l| l.strip_prefix("Server Name:").map(|s| s.trim().to_string()))
            });

        if pipewire_sock
            || pactl_server
                .as_deref()
                .is_some_and(|s| s.to_ascii_lowercase().contains("pipewire"))
        {
            servers.push("PipeWire");
        }
        if runtime_dir
            .as_ref()
            .is_some_and(|d| d.join("pulse").join("native").exists())
            || pactl_server
                .as_deref()
                .is_some_and(|s| s.to_ascii_lowercase().contains("pulseaudio"))
        {
            servers.push("PulseAudio");
        }
        let has_alsa_cards = std::fs::read_to_string("/proc/asound/cards")
            .is_ok_and(|s| !s.trim().is_empty() && !s.contains("no soundcards"));
        if has_alsa_cards {
            servers.push("ALSA");
        }

        if servers.is_empty() {
            ProbeItem {
                name: "Audio Server",
                status: ProbeStatus::Missing,
                detail: "no PipeWire / PulseAudio / ALSA device found".into(),
            }
        } else {
            let status = if servers.contains(&"PipeWire") || servers.contains(&"PulseAudio") {
                ProbeStatus::Ok
            } else {
                ProbeStatus::Warn
            };
            ProbeItem {
                name: "Audio Server",
                status,
                detail: servers.join(" + "),
            }
        }
    }

    fn probe_display_and_gpu() -> ProbeItem {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        let proto = match (wayland, x11) {
            (true, true) => "Wayland (XWayland)",
            (true, false) => "Wayland",
            (false, true) => "X11",
            (false, false) => "Headless",
        };
        let safe_warp = std::env::args().any(|a| a == "--safe-warp")
            || std::env::var("LIBGL_ALWAYS_SOFTWARE").is_ok_and(|v| v == "1");
        if safe_warp {
            return ProbeItem {
                name: "Display / GPU",
                status: ProbeStatus::Warn,
                detail: format!("{proto} · llvmpipe (software)"),
            };
        }

        let vulkan_line = Command::new("vulkaninfo")
            .arg("--summary")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                let txt = String::from_utf8_lossy(&o.stdout);
                txt.lines().find_map(|l| {
                    let t = l.trim();
                    t.strip_prefix("deviceName")
                        .map(|r| {
                            r.trim_start_matches(|c: char| c.is_whitespace() || c == '=' || c == ':')
                                .to_string()
                        })
                })
            });
        if let Some(dev) = vulkan_line {
            let is_sw = dev.to_ascii_lowercase().contains("llvmpipe")
                || dev.to_ascii_lowercase().contains("lavapipe");
            return ProbeItem {
                name: "Display / GPU",
                status: if is_sw {
                    ProbeStatus::Warn
                } else {
                    ProbeStatus::Ok
                },
                detail: format!(
                    "{proto} · {} ({dev})",
                    if is_sw { "llvmpipe" } else { "Vulkan" }
                ),
            };
        }

        let has_libvulkan = [
            "/usr/lib/x86_64-linux-gnu/libvulkan.so.1",
            "/usr/lib/aarch64-linux-gnu/libvulkan.so.1",
            "/usr/lib64/libvulkan.so.1",
            "/usr/lib/libvulkan.so.1",
        ]
        .iter()
        .any(|p| std::path::Path::new(p).exists());

        if let Some(gl_renderer) = Command::new("glxinfo")
            .arg("-B")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout).lines().find_map(|l| {
                    let t = l.trim();
                    t.strip_prefix("OpenGL renderer string:")
                        .map(|r| r.trim().to_string())
                })
            })
        {
            let is_sw = gl_renderer.to_ascii_lowercase().contains("llvmpipe")
                || gl_renderer.to_ascii_lowercase().contains("softpipe");
            let backend = if is_sw {
                "llvmpipe"
            } else if has_libvulkan {
                "Vulkan/GL"
            } else {
                "GL"
            };
            return ProbeItem {
                name: "Display / GPU",
                status: if is_sw {
                    ProbeStatus::Warn
                } else {
                    ProbeStatus::Ok
                },
                detail: format!("{proto} · {backend} ({gl_renderer})"),
            };
        }

        let backend = if has_libvulkan { "Vulkan/GL" } else { "GL" };
        ProbeItem {
            name: "Display / GPU",
            status: ProbeStatus::Ok,
            detail: format!("{proto} · {backend}"),
        }
    }
}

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
    } else if std::env::args().any(|a| a == "--safe" || a == "--safe-mode") {
        "safe-mode"
    } else if std::env::args().any(|a| a == "--gl")
        || std::env::var("RUSTSOUND_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("gl"))
    {
        "gl"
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
            if cfg!(target_os = "linux") {
                "Software GL (llvmpipe)".to_string()
            } else {
                "Microsoft Basic Render Driver (WARP)".to_string()
            }
        } else if cfg!(target_os = "linux") {
            if launch_mode == "gl" || launch_mode == "safe-mode" {
                "wgpu/GL".to_string()
            } else {
                "wgpu/Vulkan-GL Hardware".to_string()
            }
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

        ui.horizontal_wrapped(|ui| {
            ui.label(loc("Renderer on next start", "Рендерер при следующем запуске"));
            let label = |backend: &str| match backend {
                "gl" => "OpenGL",
                "vulkan" => "Vulkan",
                _ => loc("Automatic", "Автоматически"),
            };
            let mut selected = hub.graphics_backend.as_str();
            egui::ComboBox::from_id_salt("graphics_backend")
                .selected_text(label(selected))
                .show_ui(ui, |ui| {
                    for backend in ["auto", "gl", "vulkan"] {
                        ui.selectable_value(&mut selected, backend, label(backend));
                    }
                });
            if selected != hub.graphics_backend {
                let selected = selected.to_owned();
                match hub.api.storage().set_json("graphics_backend_v1", &selected) {
                    Ok(()) => {
                        hub.graphics_backend = selected;
                        hub.push_toast(loc("Renderer saved for the next start", "Рендерер сохранён для следующего запуска"));
                    }
                    Err(_) => hub.push_toast(loc("Could not save renderer", "Не удалось сохранить рендерер")),
                }
            }
        });
        ui.add_space(8.0);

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
        #[cfg(target_os = "linux")]
        let linux_probe_items = {
            let force_recheck = ui.data(|d| d.get_temp::<bool>(egui::Id::unique("linux_diag_force_refresh"))).unwrap_or(false);
            if force_recheck {
                ui.data_mut(|d| d.remove::<bool>(egui::Id::unique("linux_diag_force_refresh")));
            }
            let (items, pending) = linux_probes::cached_or_spawn(ui.ctx(), force_recheck);
            ui.horizontal(|ui| {
                ui.label(txt_med(
                    loc("Linux Environment Probes", "Проверки окружения Linux"),
                    12.0,
                    text_primary,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill_btn(
                        ui,
                        "diag_recheck_linux_probes",
                        if pending {
                            loc("Probing…", "Проверка…")
                        } else {
                            loc("Re-check", "Перепроверить")
                        },
                        Some(Icon::Refresh),
                        Vec2::new(118.0, 24.0),
                        seg_bg,
                        seg_act,
                        text_primary,
                        None,
                        6.0,
                    )
                    .clicked()
                        && !pending
                    {
                        ui.data_mut(|d| {
                            d.insert_temp(egui::Id::unique("linux_diag_force_refresh"), true);
                        });
                    }
                });
            });
            ui.add_space(4.0);
            if items.is_empty() {
                ui.label(txt_reg(
                    loc("Probing Linux subsystems…", "Опрос подсистем Linux…"),
                    11.0,
                    text_secondary,
                ));
            } else {
                for row in items.chunks(3) {
                    ui.columns(3, |cols| {
                        for (idx, item) in row.iter().enumerate() {
                            let col = match item.status {
                                linux_probes::ProbeStatus::Ok => Color32::from_rgb(52, 211, 153),
                                linux_probes::ProbeStatus::Warn => Color32::from_rgb(245, 180, 65),
                                linux_probes::ProbeStatus::Missing => Color32::from_rgb(248, 113, 113),
                            };
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(0, 0, 0, 56))
                                .stroke(Stroke::new(1.0, card_stroke))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(&mut cols[idx], |ui| {
                                    ui.label(txt_reg(item.name, 10.5, text_secondary));
                                    ui.label(txt_med(&item.detail, 10.8, col));
                                });
                        }
                    });
                    ui.add_space(4.0);
                }
            }
            ui.add_space(6.0);
            items
        };

        let report_ctx = build_support_context(ui.ctx(), hub, audio, ui_mode_label);
        #[cfg(not(target_os = "linux"))]
        let report_text = perf.build_support_report(&report_ctx);
        #[cfg(target_os = "linux")]
        let report_text = {
            let mut txt = perf.build_support_report(&report_ctx);
            txt.push_str(&linux_probes::format_for_report(&linux_probe_items));
            txt
        };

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
                "diag_copy_last_crash",
                loc("Copy last crash", "Скопировать последний краш"),
                Some(Icon::Copy),
                Vec2::new(178.0, 28.0),
                seg_bg,
                seg_act,
                text_primary,
                None,
                8.0,
            )
            .clicked()
            {
                let crash_dir = hub.api.storage().paths().root.join("crashes");
                let latest = std::fs::read_dir(&crash_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .filter(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .starts_with("crash_")
                    })
                    .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
                let startup_log = std::env::temp_dir().join("Rustsound-Startup.log");
                let text = if let Some(entry) = latest {
                    std::fs::read_to_string(entry.path()).unwrap_or_default()
                } else if let Ok(s) = std::fs::read_to_string(&startup_log) {
                    format!("--- Rustsound-Startup.log ---\n{s}")
                } else {
                    String::new()
                };
                if text.is_empty() {
                    hub.push_toast(loc(
                        "No crash logs found",
                        "Файлы краш-логов не найдены",
                    ));
                } else {
                    ui.ctx().copy_text(text);
                    hub.push_toast(loc(
                        "Latest sanitized crash log copied",
                        "Последний очищенный краш-лог скопирован",
                    ));
                }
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
