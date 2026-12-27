#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod crash;
#[cfg(target_os = "linux")]
mod linux_tray;
#[cfg(target_os = "windows")]
mod tray_menu;

#[cfg(feature = "egui-ui")]
use eframe::egui_wgpu::{self, wgpu};
use parking_lot::Mutex;
#[cfg(feature = "egui-ui")]
use rc_ui::RustsoundApp;
use rc_ui_core::{TrayCommand, TrayMenuSnapshot, UiWakeSlot, wake_ui, new_wake_slot};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
#[cfg(target_os = "windows")]
use std::sync::mpsc;
#[cfg(target_os = "windows")]
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// High-resolution master logo (preserves exact aspect ratio when rendered to icons & taskbar)
const LOGO_HD_PNG: &[u8] = include_bytes!("../../rc-ui/assets/logo_hd.png");

// A minimized winit window may stop receiving frames altogether.
// Ask Windows to reclaim cold resident pages once per idle period,
// never during active playback or on every background tick.
#[cfg(all(feature = "egui-ui", target_os = "windows"))]
fn watch_idle_window(hwnd: isize, snapshot: Arc<Mutex<TrayMenuSnapshot>>) {
    use std::time::Duration;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;

    let _ = std::thread::Builder::new().name("idle-memory".into()).spawn(move || {
        let mut idle_ticks = 0u8;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            if unsafe { IsWindow(hwnd as *mut _) } == 0 {
                break;
            }
            if !rc_ui::win_dwm::is_window_hidden_or_minimized(hwnd) || snapshot.lock().is_playing {
                idle_ticks = 0;
                continue;
            }
            idle_ticks = idle_ticks.saturating_add(1);
            if idle_ticks == 5 {
                // Both sentinel values trim the working set without setting a permanent cap.
                unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX); }
            }
        }
    });
}

#[cfg(all(feature = "egui-ui", target_os = "linux"))]
fn watch_idle_window(hwnd: isize, snapshot: Arc<Mutex<TrayMenuSnapshot>>) {
    use std::time::Duration;
    let _ = std::thread::Builder::new().name("idle-memory".into()).spawn(move || {
        let mut idle_ticks = 0u8;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            if !rc_ui::win_dwm::is_window_hidden_or_minimized(hwnd) || snapshot.lock().is_playing {
                idle_ticks = 0;
                continue;
            }
            idle_ticks = idle_ticks.saturating_add(1);
            if idle_ticks == 5 {
                rc_ui::win_dwm::trim_working_set_once();
            }
        }
    });
}

#[cfg(all(feature = "egui-ui", not(any(target_os = "windows", target_os = "linux"))))]
fn watch_idle_window(_hwnd: isize, _snapshot: Arc<Mutex<TrayMenuSnapshot>>) {}

fn main() {
    crash::install_crash_hook();
    let _ = tracing_subscriber::fmt()
        // A GUI launch can inherit closed console pipes. Logging must not panic
        // on a second write to stderr when the primary writer is gone.
        .log_internal_errors(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .try_init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let start_minimized = args.iter().any(|a| a == "--minimized");
    let smoke_exit = args.iter().any(|a| a == "--smoke-exit");
    let post_update = args.iter().any(|a| a == "--post-update");
    let backend_override = std::env::var("RUSTSOUND_BACKEND").ok();
    let urls: Vec<&String> = args
        .iter()
        .filter(|arg| rc_core::ipc::is_soundcloud_url(arg))
        .collect();

    let wake_slot = new_wake_slot();
    let _instance_guard = match acquire_single_instance(&urls, wake_slot.clone(), post_update) {
        Some(guard) => guard,
        None => return,
    };
    let preopened_storage = rc_core::Storage::open().ok();
    let reset_graphics = args.iter().any(|arg| arg == "--reset-graphics");
    if reset_graphics
        && let Some(storage) = preopened_storage.as_ref()
    {
        let _ = storage.set_json("graphics_backend_v1", &Option::<String>::None);
    }
    let saved_backend = if reset_graphics {
        None
    } else {
        preopened_storage
            .as_ref()
            .and_then(|storage| storage.get_json::<String>("graphics_backend_v1"))
    };
    let requested = backend_override.as_deref().or(saved_backend.as_deref());
    let startup_retry = args.iter().any(|arg| arg == "--startup-retry");
    let warp_mode = args.iter().any(|arg| arg == "--safe-warp")
        || requested.is_some_and(|value| value.eq_ignore_ascii_case("software") || value.eq_ignore_ascii_case("warp"));
    let dx12_opaque = args.iter().any(|arg| arg == "--dx12-opaque")
        || requested.is_some_and(|value| value.eq_ignore_ascii_case("dx12-opaque"));
    let force_gl = args.iter().any(|arg| arg == "--gl")
        || requested.is_some_and(|value| value.eq_ignore_ascii_case("gl"));
    let force_vulkan = args.iter().any(|arg| arg == "--vulkan")
        || requested.is_some_and(|value| value.eq_ignore_ascii_case("vulkan"));
    let safe_mode = warp_mode
        || dx12_opaque
        || force_gl
        || force_vulkan
        || args.iter().any(|arg| arg == "--safe" || arg == "--safe-mode");
    let stage = if warp_mode {
        "software"
    } else if force_gl {
        "gl"
    } else if force_vulkan {
        "vulkan"
    } else if dx12_opaque {
        "dx12-opaque"
    } else if args.iter().any(|arg| arg == "--safe" || arg == "--safe-mode") {
        "safe"
    } else {
        "normal"
    };
    crash::set_crash_graphics_context(stage, "initializing");
    startup_log(stage, "Starting UI");
    if !startup_retry {
        for url in urls {
            if rc_core::ipc::queue_soundcloud_url(url).is_err() {
                show_startup_error("Не удалось передать ссылку SoundCloud.");
            }
        }
    }

    let tray_snapshot: Arc<Mutex<TrayMenuSnapshot>> =
        Arc::new(Mutex::new(TrayMenuSnapshot::default()));
    let (_tray_guard, tray_rx) = setup_system_tray(wake_slot.clone(), tray_snapshot.clone());

    let app_init_error = Arc::new(Mutex::new(None::<String>));

    #[cfg(feature = "egui-ui")]
    let run_result: Result<Result<(), String>, Box<dyn std::any::Any + Send>> = {
        let window_icon = build_window_icon();
        let saved_win_size: [f32; 2] = preopened_storage
            .as_ref()
            .and_then(|st| st.get_json::<[f32; 2]>("main_window_size_v1"))
            .unwrap_or([1360.0, 840.0]);
        let use_ssd_decorations = cfg!(target_os = "linux")
            && preopened_storage
                .as_ref()
                .and_then(|st| st.get_json::<rc_ui_core::prefs::AppPrefs>("app_prefs_v1"))
                .is_some_and(|p| p.linux_ssd_decorations);
        let (initial_size, initial_min_size, initial_pos) = if start_minimized && _tray_guard.is_some() {
            let (sz, pos) = initial_window_geometry(saved_win_size);
            (sz, [560.0, 460.0], pos)
        } else {
            let (sz, pos) = initial_splash_geometry(460.0, 300.0);
            (sz, sz, pos)
        };

        // Initialize the selected renderer only, then retry with a different backend in a
        // new process if the platform cannot start it.
        let mut wgpu_config = egui_wgpu::WgpuConfiguration::default()
            .with_surface_config(egui_wgpu::SurfaceConfig::LOW_LATENCY);
        if let egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = wgpu_config.wgpu_setup {
            #[cfg(target_os = "windows")]
            {
                setup.instance_descriptor.backends = if warp_mode {
                    setup.native_adapter_selector = Some(Arc::new(|adapters, surface| {
                        adapters
                            .iter()
                            .find(|adapter| {
                                adapter.get_info().device_type == wgpu::DeviceType::Cpu
                                    && surface.is_none_or(|surface| adapter.is_surface_supported(surface))
                            })
                            .cloned()
                            .ok_or_else(|| "Microsoft WARP adapter unavailable".to_string())
                    }));
                    wgpu::Backends::DX12
                } else if force_gl {
                    wgpu::Backends::GL
                } else if force_vulkan {
                    wgpu::Backends::VULKAN
                } else if dx12_opaque {
                    wgpu::Backends::DX12
                } else if safe_mode {
                    wgpu::Backends::VULKAN | wgpu::Backends::GL
                } else {
                    wgpu::Backends::DX12
                };
                if stage == "normal" {
                    setup
                        .instance_descriptor
                        .backend_options
                        .dx12
                        .presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
                    startup_log(stage, "DX12 presentation_system = DxgiFromVisual");
                } else if dx12_opaque || warp_mode {
                    setup
                        .instance_descriptor
                        .backend_options
                        .dx12
                        .presentation_system = wgpu::Dx12BackendOptions::default().presentation_system;
                    startup_log(stage, &format!("DX12 presentation_system = default ({stage})"));
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                setup.instance_descriptor.backends = if force_gl || safe_mode {
                    wgpu::Backends::GL
                } else {
                    wgpu::Backends::VULKAN
                };
                startup_log(
                    stage,
                    &format!("Linux wgpu backends = {:?}", setup.instance_descriptor.backends),
                );
            }
            setup.power_preference = wgpu::PowerPreference::LowPower;
            setup.device_descriptor = Arc::new(|adapter| {
                let info = adapter.get_info();
                let base_limits = if info.backend == wgpu::Backend::Gl {
                    wgpu::Limits::downlevel_webgl2_defaults()
                } else if info.backend == wgpu::Backend::Vulkan || info.device_type == wgpu::DeviceType::Cpu {
                    wgpu::Limits::downlevel_defaults()
                } else {
                    wgpu::Limits::default()
                };
                let mut required_limits = base_limits.using_resolution(adapter.limits());
                required_limits.max_texture_dimension_2d =
                    adapter.limits().max_texture_dimension_2d.min(8192);
                wgpu::DeviceDescriptor {
                    label: Some("rustsound wgpu device"),
                    required_limits,
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    ..Default::default()
                }
            });
        }

        let _ = (force_gl, force_vulkan, dx12_opaque);
        let use_transparent = !safe_mode && !use_ssd_decorations;
        let mut viewport = egui::ViewportBuilder::default()
            .with_title("Rustsound")
            .with_app_id("rustsound")
            .with_inner_size(initial_size)
            .with_min_inner_size(initial_min_size)
            .with_decorations(use_ssd_decorations)
            .with_transparent(use_transparent)
            .with_visible(!start_minimized || _tray_guard.is_none());
        if let Some(pos) = initial_pos {
            viewport = viewport.with_position(pos);
        }
        if let Some(ico) = window_icon {
            viewport = viewport.with_icon(Arc::new(ico));
        }

        let native_options = eframe::NativeOptions {
            viewport,
            wgpu_options: wgpu_config,
            ..Default::default()
        };

        let wake_for_app = wake_slot.clone();
        let tray_snap_for_app = tray_snapshot.clone();
        let init_error = app_init_error.clone();
        let mut preopened_storage = preopened_storage;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            eframe::run_native(
                "Rustsound",
                native_options,
                Box::new(move |cc| {
                    let adapter_label = cc
                        .wgpu_render_state
                        .as_ref()
                        .map(|rs| {
                            let info = rs.adapter.get_info();
                            format!("{} ({:?}, {})", info.name, info.backend, info.driver_info)
                        })
                        .unwrap_or_else(|| "Software / Unknown".to_string());
                    crash::set_crash_graphics_context(stage, &adapter_label);
                    startup_log(stage, &format!("Adapter ready: {adapter_label}"));
                    let hwnd = rc_ui::win_dwm::extract_hwnd(cc);
                    let idle_snapshot = tray_snap_for_app.clone();
                    let egui_ctx = cc.egui_ctx.clone();
                    let egui_ctx_smoke = egui_ctx.clone();
                    *wake_for_app.lock() = Some(Arc::new(move || egui_ctx.request_repaint()));
                    let recovered_backend = (startup_retry && stage != "normal").then(|| stage.to_string());
                    let app = RustsoundApp::launch_with_recovery(
                        cc,
                        tray_rx,
                        tray_snap_for_app,
                        safe_mode,
                        preopened_storage.take(),
                        recovered_backend,
                    )
                    .map_err(|error| {
                        *init_error.lock() = Some(format!("{error:#}"));
                        Box::<dyn std::error::Error + Send + Sync>::from(error)
                    })?;
                    if hwnd != 0 {
                        watch_idle_window(hwnd, idle_snapshot);
                    }
                    if smoke_exit {
                        startup_log(stage, "smoke-ok");
                        let _ = std::thread::Builder::new()
                            .name("rc-smoke-exit".into())
                            .spawn(move || {
                                std::thread::sleep(std::time::Duration::from_millis(1200));
                                egui_ctx_smoke.send_viewport_cmd(egui::ViewportCommand::Close);
                                egui_ctx_smoke.request_repaint();
                                std::thread::sleep(std::time::Duration::from_millis(800));
                                std::process::exit(0);
                            });
                    }
                    Ok(app)
                }),
            )
            .map_err(|e| format!("{e}"))
        }))
    };

    #[cfg(not(feature = "egui-ui"))]
    compile_error!("Enable the egui-ui feature on rc-app.");

    match run_result {
        Ok(Ok(())) => {}
        other => {
            let panic_summary = crash::last_panic_summary();
            let reason = match (&other, panic_summary.as_deref()) {
                (Ok(Err(e)), _) => crash::sanitize_diagnostic_text(e),
                (_, Some(p)) => format!("Panic: {p}"),
                _ => "Сбой инициализации графики (GPU)".to_string(),
            };
            let init_error = app_init_error.lock().take().map(|e| crash::sanitize_diagnostic_text(&e));
            startup_log(stage, init_error.as_deref().unwrap_or(&reason));
            let log_hint = if cfg!(target_os = "windows") {
                "%TEMP%\\Rustsound-Startup.log"
            } else {
                "/tmp/Rustsound-Startup.log"
            };
            if let Some(error) = init_error {
                show_startup_error_with_copy(&format!(
                    "Не удалось открыть Rustsound.\n\n{error}\n\nЖурнал: {log_hint}"
                ), &reason);
            } else if panic_summary.as_deref().is_some_and(|p| !is_likely_gpu_panic(p)) {
                show_startup_error_with_copy(&format!(
                    "Внутренний сбой при запуске Rustsound.\n\n{reason}\n\nЖурнал: {log_hint}"
                ), &reason);
            } else if let Some(next_stage) = next_gpu_fallback_flag(stage, cfg!(target_os = "windows")) {
                startup_log(stage, &format!("Retrying with {next_stage}"));
                // Event loop permits one instance per process.
                drop(_tray_guard);
                drop(_instance_guard);
                match std::env::current_exe().and_then(|exe| {
                    let mut cmd = std::process::Command::new(exe);
                    cmd.args(args.iter().filter(|arg| {
                        !matches!(
                            arg.as_str(),
                            "--dx12-opaque"
                                | "--vulkan"
                                | "--gl"
                                | "--safe"
                                | "--safe-mode"
                                | "--safe-warp"
                                | "--startup-retry"
                                | "--post-update"
                                | "--reset-graphics"
                        )
                    }))
                    .arg(next_stage)
                    .arg("--startup-retry");
                    #[cfg(target_os = "linux")]
                    if next_stage == "--safe-warp" {
                        cmd.env("LIBGL_ALWAYS_SOFTWARE", "1");
                    }
                    cmd.spawn()
                }) {
                    Ok(_) => return,
                    Err(error) => show_startup_error_with_copy(&format!(
                        "Не удалось запустить режим совместимости: {error}\n\nЖурнал: {log_hint}"
                    ), &reason),
                }
            } else {
                show_startup_error_with_copy(&format!(
                    "Не удалось открыть окно Rustsound через программный рендерер.\n\n{reason}\n\nЖурнал: {log_hint}"
                ), &reason);
            }
            std::process::exit(1);
        }
    }
}

#[cfg(all(feature = "egui-ui", target_os = "windows"))]
fn initial_splash_geometry(splash_w: f32, splash_h: f32) -> ([f32; 2], Option<egui::Pos2>) {
    use windows_sys::Win32::Graphics::Gdi::{
        GetDC, GetDeviceCaps, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromPoint, ReleaseDC,
    };
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let dpi = GetDeviceCaps(dc, 90).max(96) as f32;
        let _ = ReleaseDC(std::ptr::null_mut(), dc);
        let scale = dpi / 96.0;
        let mon = MonitorFromPoint(
            windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        );
        if mon.is_null() {
            return ([splash_w, splash_h], None);
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut info) == 0 {
            return ([splash_w, splash_h], None);
        }
        let work_w = ((info.rcWork.right - info.rcWork.left) as f32 / scale).max(splash_w);
        let work_h = ((info.rcWork.bottom - info.rcWork.top) as f32 / scale).max(splash_h);
        let x = info.rcWork.left as f32 / scale + (work_w - splash_w) * 0.5;
        let y = info.rcWork.top as f32 / scale + (work_h - splash_h) * 0.5;
        ([splash_w, splash_h], Some(egui::Pos2::new(x, y)))
    }
}

#[cfg(all(feature = "egui-ui", target_os = "windows"))]
fn initial_window_geometry(saved_size: [f32; 2]) -> ([f32; 2], Option<egui::Pos2>) {
    use windows_sys::Win32::Graphics::Gdi::{
        GetDC, GetDeviceCaps, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromPoint, ReleaseDC,
    };
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let dpi = GetDeviceCaps(dc, 90).max(96) as f32;
        let _ = ReleaseDC(std::ptr::null_mut(), dc);
        let scale = dpi / 96.0;
        let mon = MonitorFromPoint(
            windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        );
        if mon.is_null() {
            return ([saved_size[0].clamp(680.0, 1920.0), saved_size[1].clamp(540.0, 1200.0)], None);
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut info) == 0 {
            return ([saved_size[0].clamp(680.0, 1920.0), saved_size[1].clamp(540.0, 1200.0)], None);
        }
        let work_w = ((info.rcWork.right - info.rcWork.left) as f32 / scale).max(600.0);
        let work_h = ((info.rcWork.bottom - info.rcWork.top) as f32 / scale).max(480.0);
        let min_w = (work_w - 24.0).clamp(560.0, 960.0);
        let min_h = (work_h - 32.0).clamp(460.0, 640.0);
        let logical_w = saved_size[0].clamp(min_w, (work_w - 16.0).max(min_w));
        let logical_h = saved_size[1].clamp(min_h, (work_h - 24.0).max(min_h));
        let x = info.rcWork.left as f32 / scale + (work_w - logical_w) * 0.5;
        let y = info.rcWork.top as f32 / scale + (work_h - logical_h) * 0.5;
        ([logical_w, logical_h], Some(egui::Pos2::new(x, y)))
    }
}

#[cfg(all(feature = "egui-ui", not(target_os = "windows")))]
fn initial_splash_geometry(splash_w: f32, splash_h: f32) -> ([f32; 2], Option<egui::Pos2>) {
    if let Some([wl, wt, ww, wh]) = rc_ui::win_dwm::monitor_work_area_logical(0, 1.0) {
        let x = wl + (ww - splash_w) * 0.5;
        let y = wt + (wh - splash_h) * 0.5;
        ([splash_w, splash_h], Some(egui::Pos2::new(x, y)))
    } else {
        ([splash_w, splash_h], None)
    }
}

#[cfg(all(feature = "egui-ui", not(target_os = "windows")))]
fn initial_window_geometry(saved_size: [f32; 2]) -> ([f32; 2], Option<egui::Pos2>) {
    if let Some([wl, wt, ww, wh]) = rc_ui::win_dwm::monitor_work_area_logical(0, 1.0) {
        let min_w = (ww - 24.0).clamp(560.0, 960.0);
        let min_h = (wh - 32.0).clamp(460.0, 640.0);
        let logical_w = saved_size[0].clamp(min_w, (ww - 16.0).max(min_w));
        let logical_h = saved_size[1].clamp(min_h, (wh - 24.0).max(min_h));
        let x = wl + (ww - logical_w) * 0.5;
        let y = wt + (wh - logical_h) * 0.5;
        ([logical_w, logical_h], Some(egui::Pos2::new(x, y)))
    } else {
        (
            [
                saved_size[0].clamp(680.0, 1920.0),
                saved_size[1].clamp(540.0, 1200.0),
            ],
            None,
        )
    }
}

fn startup_log(stage: &str, message: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("Rustsound-Startup.log");
    if std::fs::metadata(&path).is_ok_and(|info| info.len() > 256 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut log) = std::fs::OpenOptions::new().append(true).create(true).open(path) {
        let _ = writeln!(log, "[{stage}] {message}");
    }
}

fn is_likely_gpu_panic(summary: &str) -> bool {
    let lower = summary.to_ascii_lowercase();
    lower.contains("wgpu")
        || lower.contains("dx12")
        || lower.contains("d3d12")
        || lower.contains("vulkan")
        || lower.contains("opengl")
        || lower.contains("glow")
        || lower.contains("glutin")
        || lower.contains("swapchain")
        || lower.contains("surface")
        || lower.contains("adapter")
        || lower.contains("shader")
        || lower.contains("naga")
        || lower.contains("device lost")
        || lower.contains("out of memory")
}

fn next_gpu_fallback_flag(stage: &str, is_windows: bool) -> Option<&'static str> {
    if is_windows {
        match stage {
            "normal" => Some("--dx12-opaque"),
            "dx12-opaque" => Some("--vulkan"),
            "vulkan" | "safe" => Some("--gl"),
            "gl" => Some("--safe-warp"),
            _ => None,
        }
    } else {
        match stage {
            "normal" | "vulkan" => Some("--gl"),
            "gl" | "safe" => Some("--safe-warp"),
            _ => None,
        }
    }
}

#[cfg(target_os = "windows")]
fn copy_diagnostic_to_clipboard(text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new("clip")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        // UTF-16LE with BOM preserves Cyrillic in Windows clip.exe.
        let mut bytes = Vec::with_capacity(2 + text.len() * 2);
        bytes.extend_from_slice(&[0xFF, 0xFE]);
        for u in text.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let _ = stdin.write_all(&bytes);
    }
    child.wait().is_ok_and(|s| s.success())
}

#[cfg(target_os = "windows")]
fn show_startup_error_with_copy(message: &str, detail: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_ICONERROR, MB_YESNO, MessageBoxW,
    };
    let full = format!("{message}\n\nСкопировать диагностику в буфер обмена?");
    let text: Vec<u16> = full.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "Rustsound".encode_utf16().chain([0]).collect();
    let choice = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONERROR,
        )
    };
    if choice == IDYES {
        let log_path = std::env::temp_dir().join("Rustsound-Startup.log");
        let log_tail = std::fs::read_to_string(&log_path)
            .ok()
            .map(|s| {
                let lines: Vec<&str> = s.lines().collect();
                let start = lines.len().saturating_sub(40);
                lines[start..].join("\n")
            })
            .unwrap_or_default();
        let report = format!(
            "Rustsound {} Startup Diagnostic\nReason: {detail}\n\n--- Rustsound-Startup.log (tail) ---\n{log_tail}",
            env!("CARGO_PKG_VERSION")
        );
        let _ = copy_diagnostic_to_clipboard(&crash::sanitize_diagnostic_text(&report));
    }
}

#[cfg(not(target_os = "windows"))]
fn copy_diagnostic_linux(text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    for (bin, args) in [
        ("wl-copy", &[][..]),
        ("xclip", &["-selection", "clipboard"][..]),
        ("xsel", &["--clipboard", "--input"][..]),
    ] {
        let Ok(mut child) = Command::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|s| s.success()) {
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "windows"))]
fn show_startup_error_with_copy(message: &str, detail: &str) {
    let log_path = std::env::temp_dir().join("Rustsound-Startup.log");
    let log_tail = std::fs::read_to_string(&log_path)
        .ok()
        .map(|s| {
            let lines: Vec<&str> = s.lines().collect();
            let start = lines.len().saturating_sub(40);
            lines[start..].join("\n")
        })
        .unwrap_or_default();
    let report = crash::sanitize_diagnostic_text(&format!(
        "Rustsound {} Startup Diagnostic\nReason: {detail}\n\n--- Rustsound-Startup.log (tail) ---\n{log_tail}",
        env!("CARGO_PKG_VERSION")
    ));
    let diag_path = std::env::temp_dir().join("Rustsound-Startup-Diagnostic.txt");
    let _ = std::fs::write(&diag_path, &report);
    let copied = copy_diagnostic_linux(&report);
    let extra = if copied {
        format!("\n\nОчищенная диагностика скопирована в буфер и сохранена:\n{}", diag_path.display())
    } else {
        format!("\n\nОчищенная диагностика сохранена:\n{}", diag_path.display())
    };
    show_startup_error(&format!("{message}{extra}"));
}

#[cfg(target_os = "windows")]
fn show_startup_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "Rustsound".encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(target_os = "windows"))]
fn show_startup_error(message: &str) {
    eprintln!("Rustsound error: {message}");
    for (bin, args) in [
        ("zenity", vec!["--error", "--title=Rustsound", "--text", message]),
        ("kdialog", vec!["--title", "Rustsound", "--error", message]),
        ("notify-send", vec!["-u", "critical", "Rustsound", message]),
    ] {
        if std::process::Command::new(bin)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            break;
        }
    }
}

#[cfg(target_os = "windows")]
struct SingleInstanceGuard(isize);

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                let _ =
                    windows_sys::Win32::Foundation::CloseHandle(self.0 as *mut std::ffi::c_void);
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct SingleInstanceGuard {
    _lock_file: std::fs::File,
    sock_path: Option<std::path::PathBuf>,
}

#[cfg(target_os = "linux")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.sock_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
struct SingleInstanceGuard;

/// Ensures only one Rustsound instance runs at a time; focuses the existing window and forwards URLs if already open.
#[cfg(target_os = "windows")]
fn acquire_single_instance(
    urls: &[&String],
    _wake_slot: UiWakeSlot,
    _post_update: bool,
) -> Option<SingleInstanceGuard> {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };

    let mutex_name: Vec<u16> = "Local\\Rustsound_SingleInstance_Mutex_v1\0"
        .encode_utf16()
        .collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr());
        if handle.is_null() {
            show_startup_error(
                "Не удалось создать блокировку экземпляра Rustsound. Повтори запуск.",
            );
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            for url in urls {
                if rc_core::ipc::queue_soundcloud_url(url).is_err() {
                    show_startup_error("Не удалось передать ссылку SoundCloud.");
                }
            }
            let title: Vec<u16> = "Rustsound\0".encode_utf16().collect();
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            let _ = windows_sys::Win32::Foundation::CloseHandle(handle);
            return None;
        }
        Some(SingleInstanceGuard(handle as isize))
    }
}

#[cfg(target_os = "linux")]
fn acquire_single_instance(
    urls: &[&String],
    wake_slot: UiWakeSlot,
    post_update: bool,
) -> Option<SingleInstanceGuard> {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    let rt_dir = match rc_core::ipc::linux_runtime_dir() {
        Ok(d) => d,
        Err(err) => {
            startup_log("ipc", &format!("runtime dir unavailable: {err}"));
            show_startup_error(&format!(
                "Не удалось подготовить runtime-каталог IPC Rustsound: {err}"
            ));
            return None;
        }
    };
    let lock_path = rt_dir.join("instance.lock");
    let lock_file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
    {
        Ok(f) => f,
        Err(err) => {
            show_startup_error(&format!(
                "Не удалось создать блокировку экземпляра Rustsound: {err}"
            ));
            return None;
        }
    };
    let mut locked = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if locked != 0 && post_update {
        // Wait briefly for the previous process to flush storage and release the lock during self-update.
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            locked = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if locked == 0 {
                break;
            }
        }
    }
    if locked != 0 {
        for url in urls {
            let cmd = rc_core::ipc::IpcCommand::OpenUrl((*url).clone());
            if rc_core::ipc::send_linux_ipc_command(&cmd).is_err() {
                let _ = rc_core::ipc::queue_soundcloud_url(url);
            }
        }
        let _ = rc_core::ipc::send_linux_ipc_command(&rc_core::ipc::IpcCommand::Focus);
        return None;
    }

    let sock_path = rc_core::ipc::linux_ipc_socket_path().ok();
    if let Ok(listener) = rc_core::ipc::bind_linux_ipc_listener() {
        let _ = std::thread::Builder::new()
            .name("rc-linux-ipc".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let reader = BufReader::new(stream);
                    for line in reader.lines().take(16).flatten() {
                        match rc_core::ipc::parse_linux_ipc_line(&line) {
                            Some(rc_core::ipc::IpcCommand::Focus) => {
                                rc_ui::win_dwm::restore_and_focus(0);
                                wake_ui(&wake_slot);
                            }
                            Some(rc_core::ipc::IpcCommand::OpenUrl(url)) => {
                                let _ = rc_core::ipc::queue_soundcloud_url(&url);
                                rc_ui::win_dwm::restore_and_focus(0);
                                wake_ui(&wake_slot);
                            }
                            None => {}
                        }
                    }
                }
            });
    }
    Some(SingleInstanceGuard {
        _lock_file: lock_file,
        sock_path,
    })
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn acquire_single_instance(
    _urls: &[&String],
    _wake_slot: UiWakeSlot,
    _post_update: bool,
) -> Option<SingleInstanceGuard> {
    Some(SingleInstanceGuard)
}

/// Builds a razor-sharp, aspect-ratio-preserving icon inside a rounded dark obsidian badge (zero horizontal squashing!).
fn render_crisp_badge_rgba(target_sz: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory(LOGO_HD_PNG).ok()?;
    let (src_w, src_h) = (img.width().max(1), img.height().max(1));
    let pad_ratio = if target_sz <= 24 {
        0.06
    } else if target_sz <= 40 {
        0.09
    } else {
        0.12
    };
    let pad = ((target_sz as f32) * pad_ratio).round() as u32;
    let inner = target_sz.saturating_sub(pad * 2).max(8);

    let scale = (inner as f32 / src_w as f32).min(inner as f32 / src_h as f32);
    let draw_w = ((src_w as f32 * scale).round() as u32).clamp(1, inner);
    let draw_h = ((src_h as f32 * scale).round() as u32).clamp(1, inner);
    let logo_scaled = img
        .resize_exact(draw_w, draw_h, image::imageops::FilterType::Lanczos3)
        .to_rgba8();

    let mut out = vec![0u8; (target_sz * target_sz * 4) as usize];
    let fw = target_sz as f32;
    let r = fw * 0.23;

    // 1. Draw anti-aliased rounded obsidian square background
    for y in 0..target_sz {
        for x in 0..target_sz {
            let idx = ((y * target_sz + x) * 4) as usize;
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let qx = (px - fw * 0.5).abs() - (fw * 0.5 - r);
            let qy = (py - fw * 0.5).abs() - (fw * 0.5 - r);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.min(0.0).max(qy.min(0.0)) - r;
            let coverage = (0.5 - dist).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            out[idx] = 16;
            out[idx + 1] = 17;
            out[idx + 2] = 21;
            out[idx + 3] = (coverage * 255.0).round() as u8;
        }
    }

    // 2. Alpha-composite centered aspect-preserved crisp white logo on top with small-size contrast boost
    let alpha_gamma = if target_sz <= 24 {
        0.78_f32
    } else if target_sz <= 36 {
        0.85_f32
    } else if target_sz <= 52 {
        0.92_f32
    } else {
        1.0_f32
    };
    let ox = (target_sz - draw_w) / 2;
    let oy = (target_sz - draw_h) / 2;
    for y in 0..draw_h {
        for x in 0..draw_w {
            let sp = logo_scaled.get_pixel(x, y);
            let mut fa = sp[3] as f32 / 255.0;
            if fa <= 0.001 {
                continue;
            }
            if alpha_gamma < 0.999 {
                fa = fa.powf(alpha_gamma);
            }
            let idx = (((oy + y) * target_sz + (ox + x)) * 4) as usize;
            out[idx] = (255.0 * fa + out[idx] as f32 * (1.0 - fa)).round() as u8;
            out[idx + 1] = (255.0 * fa + out[idx + 1] as f32 * (1.0 - fa)).round() as u8;
            out[idx + 2] = (255.0 * fa + out[idx + 2] as f32 * (1.0 - fa)).round() as u8;
        }
    }
    Some(out)
}

#[cfg(feature = "egui-ui")]
fn build_window_icon() -> Option<egui::IconData> {
    let rgba = render_crisp_badge_rgba(256)?;
    Some(egui::IconData {
        rgba,
        width: 256,
        height: 256,
    })
}

#[cfg(target_os = "windows")]
fn setup_system_tray(
    wake_slot: UiWakeSlot,
    tray_snapshot: Arc<Mutex<TrayMenuSnapshot>>,
) -> (Option<TrayIcon>, Option<Receiver<TrayCommand>>) {
    let tray_sz = unsafe {
        let sm = windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows_sys::Win32::UI::WindowsAndMessaging::SM_CXSMICON,
        );
        if sm > 0 { (sm as u32).clamp(16, 64) } else { 32 }
    };
    let icon = render_crisp_badge_rgba(tray_sz)
        .and_then(|rgba| Icon::from_rgba(rgba, tray_sz, tray_sz).ok());
    let Some(icon) = icon else {
        return (None, None);
    };

    let Ok(tray) = TrayIconBuilder::new()
        .with_tooltip("Rustsound — Native SoundCloud Client")
        .with_icon(icon)
        .build()
    else {
        return (None, None);
    };

    let (tx, rx) = mpsc::channel();

    // Left click opens the player. Right click opens the compact menu.
    let _ = std::thread::Builder::new()
        .name("rc-tray-click".to_string())
        .spawn(move || {
            let tray_ev_rx = TrayIconEvent::receiver();
            while let Ok(ev) = tray_ev_rx.recv() {
                match ev {
                    TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
                    | TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } => {
                        let _ = tx.send(TrayCommand::ShowWindow);
                        wake_ui(&wake_slot);
                    }
                    TrayIconEvent::Click {
                        button: MouseButton::Right,
                        button_state: MouseButtonState::Up,
                        ..
                    } => {
                        let snap = tray_snapshot.lock().clone();
                        if let Some(cmd) = tray_menu::show(snap) {
                            let _ = tx.send(cmd);
                            wake_ui(&wake_slot);
                        }
                    }
                    _ => {}
                }
            }
        });

    (Some(tray), Some(rx))
}

#[cfg(target_os = "linux")]
fn setup_system_tray(
    wake_slot: UiWakeSlot,
    tray_snapshot: Arc<Mutex<TrayMenuSnapshot>>,
) -> (Option<linux_tray::LinuxTrayGuard>, Option<Receiver<TrayCommand>>) {
    let icon_rgba = render_crisp_badge_rgba(48);
    linux_tray::setup(wake_slot, tray_snapshot, icon_rgba, 48)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn setup_system_tray(
    _wake_slot: UiWakeSlot,
    _tray_snapshot: Arc<Mutex<TrayMenuSnapshot>>,
) -> (Option<()>, Option<Receiver<TrayCommand>>) {
    (None, None)
}

#[cfg(test)]
mod startup_tests {
    use super::next_gpu_fallback_flag;

    #[test]
    fn windows_gpu_fallback_chain_progresses_cleanly() {
        assert_eq!(next_gpu_fallback_flag("normal", true), Some("--dx12-opaque"));
        assert_eq!(next_gpu_fallback_flag("dx12-opaque", true), Some("--vulkan"));
        assert_eq!(next_gpu_fallback_flag("vulkan", true), Some("--gl"));
        assert_eq!(next_gpu_fallback_flag("gl", true), Some("--safe-warp"));
        assert_eq!(next_gpu_fallback_flag("software", true), None);
    }

    #[test]
    fn distinguishes_ui_panics_from_gpu_panics() {
        assert!(!super::is_likely_gpu_panic(
            "library/core/src/num/f32.rs:1665:9: min > max, or either was NaN"
        ));
        assert!(super::is_likely_gpu_panic(
            "wgpu_hal::dx12::instance: swapchain creation failed"
        ));
        assert!(super::is_likely_gpu_panic(
            "failed to find suitable GPU adapter"
        ));
    }

    #[test]
    fn linux_gpu_fallback_chain_progresses_cleanly() {
        assert_eq!(next_gpu_fallback_flag("normal", false), Some("--gl"));
        assert_eq!(next_gpu_fallback_flag("gl", false), Some("--safe-warp"));
        assert_eq!(next_gpu_fallback_flag("software", false), None);
    }
}
