#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod crash;
mod tray_menu;

#[cfg(all(feature = "egui-ui", not(feature = "gpui-ui")))]
use eframe::egui_wgpu::{self, wgpu};
use parking_lot::Mutex;
#[cfg(all(feature = "egui-ui", not(feature = "gpui-ui")))]
use rc_ui::RustsoundApp;
use rc_ui_core::{TrayCommand, TrayMenuSnapshot, UiWakeSlot, new_wake_slot, wake_ui};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// High-resolution master logo (preserves exact aspect ratio when rendered to icons & taskbar)
const LOGO_HD_PNG: &[u8] = include_bytes!("../../rc-ui/assets/logo_hd.png");

// A minimized winit window may stop receiving frames altogether.
// Ask Windows to reclaim cold resident pages once per idle period,
// never during active playback or on every background tick.
#[cfg(all(feature = "egui-ui", not(feature = "gpui-ui")))]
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
    let warp_mode = args.iter().any(|arg| arg == "--safe-warp");
    let safe_mode = warp_mode || args.iter().any(|arg| arg == "--safe");
    let stage = if warp_mode { "WARP" } else if safe_mode { "safe" } else { "normal" };
    startup_log(stage, "Starting UI");
    let urls: Vec<&String> = args
        .iter()
        .filter(|arg| rc_core::ipc::is_soundcloud_url(arg))
        .collect();

    let _instance_guard = match acquire_single_instance(&urls) {
        Some(guard) => guard,
        None => return,
    };
    if !args.iter().any(|arg| arg == "--startup-retry") {
        for url in urls {
            if rc_core::ipc::queue_soundcloud_url(url).is_err() {
                show_startup_error("Не удалось передать ссылку SoundCloud.");
            }
        }
    }

    tray_menu::enable_win_dark_menus();

    let wake_slot = new_wake_slot();
    let tray_snapshot: Arc<Mutex<TrayMenuSnapshot>> =
        Arc::new(Mutex::new(TrayMenuSnapshot::default()));
    let (_tray_guard, tray_rx) = setup_system_tray(wake_slot.clone(), tray_snapshot.clone());

    let app_init_error = Arc::new(Mutex::new(None::<String>));

    #[cfg(feature = "gpui-ui")]
    let run_result: Result<Result<(), String>, Box<dyn std::any::Any + Send>> = {
        let _ = &app_init_error;
        let opts = rc_gpui::GpuiLaunchOptions {
            start_minimized: start_minimized && _tray_guard.is_some(),
            safe_mode,
            warp_mode,
            tray_rx,
            tray_snapshot: tray_snapshot.clone(),
            wake_slot: wake_slot.clone(),
        };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rc_gpui::run_gpui_app(opts).map_err(|e| format!("{e:#}"))
        }))
    };

    #[cfg(all(feature = "egui-ui", not(feature = "gpui-ui")))]
    let run_result: Result<Result<(), String>, Box<dyn std::any::Any + Send>> = {
        let window_icon = build_window_icon();
        let preopened_storage = rc_core::Storage::open().ok();
        let saved_win_size: [f32; 2] = preopened_storage
            .as_ref()
            .and_then(|st| st.get_json::<[f32; 2]>("main_window_size_v1"))
            .unwrap_or([1360.0, 840.0]);
        let (initial_size, initial_pos) = initial_window_geometry(saved_win_size);

        // DX12 primary for crisp DWM Acrylic/Mica on Win10/11 with safe fallback to Vulkan/GL + LowPower GPU!
        let mut wgpu_config = egui_wgpu::WgpuConfiguration::default();
        if let egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = wgpu_config.wgpu_setup {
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
            } else if safe_mode {
                wgpu::Backends::VULKAN | wgpu::Backends::GL
            } else {
                wgpu::Backends::DX12 | wgpu::Backends::GL
            };
            setup.power_preference = wgpu::PowerPreference::LowPower;
        }

        let mut viewport = egui::ViewportBuilder::default()
            .with_title("Rustsound")
            .with_inner_size(initial_size)
            .with_min_inner_size([560.0, 460.0])
            .with_decorations(false)
            .with_transparent(!safe_mode)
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
                    let hwnd = rc_ui::win_dwm::extract_hwnd(cc);
                    let idle_snapshot = tray_snap_for_app.clone();
                    let egui_ctx = cc.egui_ctx.clone();
                    *wake_for_app.lock() = Some(Arc::new(move || egui_ctx.request_repaint()));
                    let app = RustsoundApp::launch(
                        cc,
                        tray_rx,
                        tray_snap_for_app,
                        safe_mode,
                        preopened_storage.take(),
                    )
                    .map_err(|error| {
                        *init_error.lock() = Some(format!("{error:#}"));
                        Box::<dyn std::error::Error + Send + Sync>::from(error)
                    })?;
                    if hwnd != 0 {
                        watch_idle_window(hwnd, idle_snapshot);
                    }
                    Ok(app)
                }),
            )
            .map_err(|e| format!("{e}"))
        }))
    };

    #[cfg(not(any(feature = "egui-ui", feature = "gpui-ui")))]
    compile_error!("Enable either the `egui-ui` or `gpui-ui` feature on `rc-app`.");

    match run_result {
        Ok(Ok(())) => {}
        other => {
            let reason = match &other {
                Ok(Err(e)) => e.clone(),
                _ => "Сбой инициализации графики (GPU)".to_string(),
            };
            let init_error = app_init_error.lock().take();
            startup_log(stage, init_error.as_deref().unwrap_or(&reason));
            if let Some(error) = init_error {
                show_startup_error(&format!(
                    "Не удалось открыть Rustsound.\n\n{error}\n\nЖурнал: %TEMP%\\Rustsound-Startup.log"
                ));
            } else if !warp_mode {
                let next_stage = if safe_mode { "--safe-warp" } else { "--safe" };
                // Event loop permits one instance per process.
                drop(_tray_guard);
                drop(_instance_guard);
                match std::env::current_exe().and_then(|exe| {
                    std::process::Command::new(exe)
                        .args(args.iter().filter(|arg| {
                            !matches!(arg.as_str(), "--safe" | "--safe-warp" | "--startup-retry")
                        }))
                        .arg(next_stage)
                        .arg("--startup-retry")
                        .spawn()
                }) {
                    Ok(_) => return,
                    Err(error) => show_startup_error(&format!(
                        "Не удалось запустить режим совместимости: {error}\n\nЖурнал: %TEMP%\\Rustsound-Startup.log"
                    )),
                }
            } else {
                show_startup_error(&format!(
                    "Не удалось открыть окно Rustsound через программный рендерер.\n\n{reason}\n\nЖурнал: %TEMP%\\Rustsound-Startup.log"
                ));
            }
            std::process::exit(1);
        }
    }
}

#[cfg(all(feature = "egui-ui", not(feature = "gpui-ui")))]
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

struct SingleInstanceGuard(isize);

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

/// Ensures only one Rustsound instance runs at a time; focuses the existing window and forwards URLs if already open.
fn acquire_single_instance(urls: &[&String]) -> Option<SingleInstanceGuard> {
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

/// Builds a razor-sharp, aspect-ratio-preserving icon inside a rounded dark obsidian badge (zero horizontal squashing!).
fn render_crisp_badge_rgba(target_sz: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory(LOGO_HD_PNG).ok()?;
    let (src_w, src_h) = (img.width().max(1), img.height().max(1));
    let pad = ((target_sz as f32) * 0.13).round() as u32;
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

    // 2. Alpha-composite centered aspect-preserved crisp white logo on top
    let ox = (target_sz - draw_w) / 2;
    let oy = (target_sz - draw_h) / 2;
    for y in 0..draw_h {
        for x in 0..draw_w {
            let sp = logo_scaled.get_pixel(x, y);
            let fa = sp[3] as f32 / 255.0;
            if fa <= 0.001 {
                continue;
            }
            let idx = (((oy + y) * target_sz + (ox + x)) * 4) as usize;
            out[idx] = (255.0 * fa + out[idx] as f32 * (1.0 - fa)).round() as u8;
            out[idx + 1] = (255.0 * fa + out[idx + 1] as f32 * (1.0 - fa)).round() as u8;
            out[idx + 2] = (255.0 * fa + out[idx + 2] as f32 * (1.0 - fa)).round() as u8;
        }
    }
    Some(out)
}

#[cfg(all(feature = "egui-ui", not(feature = "gpui-ui")))]
fn build_window_icon() -> Option<egui::IconData> {
    let rgba = render_crisp_badge_rgba(256)?;
    Some(egui::IconData {
        rgba,
        width: 256,
        height: 256,
    })
}

fn setup_system_tray(
    wake_slot: UiWakeSlot,
    tray_snapshot: Arc<Mutex<TrayMenuSnapshot>>,
) -> (Option<TrayIcon>, Option<Receiver<TrayCommand>>) {
    let icon = render_crisp_badge_rgba(64).and_then(|rgba| Icon::from_rgba(rgba, 64, 64).ok());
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

    // Event-driven TrayIconEvent listener:
    // - Left click / double click: open Rustsound window
    // - Right click: open custom obsidian-dark + orange owner-drawn Rustsound tray menu!
    let _ = std::thread::Builder::new()
        .name("rc-tray-click".to_string())
        .spawn(move || {
            let tray_ev_rx = TrayIconEvent::receiver();
            while let Ok(ev) = tray_ev_rx.recv() {
                match ev {
                    TrayIconEvent::DoubleClick { .. }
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
                        tray_menu::show_dark_tray_menu(&tx, &wake_slot, snap);
                    }
                    _ => {}
                }
            }
        });

    (Some(tray), Some(rx))
}
