mod app;
mod images;
mod text_input;
mod theme;
mod views;

use crate::app::RustsoundGpuiApp;
use crate::images::GpuiImageStore;
use crate::theme::backdrop_appearance;
use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use gpui_platform_windows::WindowsPlatform;
use parking_lot::Mutex;
use rc_audio::{AudioEngine, DspConfig};
use rc_core::{SoundCloudApi, Storage};
use rc_net::{NetClient, NetConfig};
use rc_ui_core::hub::CoreHub;
use rc_ui_core::i18n::{LanguageSetting, init_language};
use rc_ui_core::perf::PerfTelemetry;
use rc_ui_core::prefs::AppPrefs;
use rc_ui_core::theme::UiThemeState;
use rc_ui_core::{TrayCommand, TrayMenuSnapshot, UiWakeSlot};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

pub struct GpuiLaunchOptions {
    pub start_minimized: bool,
    pub safe_mode: bool,
    pub warp_mode: bool,
    pub tray_rx: Option<Receiver<TrayCommand>>,
    pub tray_snapshot: Arc<Mutex<TrayMenuSnapshot>>,
    pub wake_slot: UiWakeSlot,
}

pub fn run_gpui_app(opts: GpuiLaunchOptions) -> anyhow::Result<()> {
    // Configure GPUI Windows graphics flags BEFORE platform initialization.
    if opts.safe_mode || opts.warp_mode {
        // SAFETY: Called once on the main thread before any GPUI threads spawn.
        unsafe {
            std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "1");
        }
    }
    if opts.warp_mode {
        // SAFETY: Called once on the main thread before any GPUI threads spawn.
        unsafe {
            std::env::set_var("RUSTSOUND_GPUI_WARP", "1");
        }
    }

    let perf = PerfTelemetry::new();
    let t_db = std::time::Instant::now();
    let storage = Storage::open()?;
    perf.mark_storage_open_ms(t_db.elapsed().as_secs_f32() * 1000.0);

    let saved_win_size: [f32; 2] = storage
        .get_json::<[f32; 2]>("main_window_size_v1")
        .unwrap_or([1320.0, 820.0]);
    let saved_prefs: AppPrefs = storage.get_json("app_prefs_v1").unwrap_or_default();
    let saved_theme: UiThemeState = storage.get_json("ui_theme_state_v2").unwrap_or_default();
    let saved_lang: LanguageSetting = storage.get_json("app_language_v1").unwrap_or_default();
    init_language(saved_lang.clone(), None);

    let net_cfg: NetConfig = storage.get_json("net_config").unwrap_or_default();
    let dsp_cfg: DspConfig = storage.get_json("dsp_config").unwrap_or_default();
    let discord_enabled: bool = storage.get_json("discord_rpc_enabled").unwrap_or(true);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;

    let net = NetClient::new(net_cfg);
    let api = SoundCloudApi::new(net.clone(), storage.clone());
    let audio = AudioEngine::new(rt.handle().clone(), api.clone(), dsp_cfg, discord_enabled);
    audio.set_auto_skip_errors(saved_prefs.auto_skip_errors);
    audio.set_pause_on_device_disconnect(saved_prefs.pause_on_device_disconnect);
    audio.set_low_memory_mode(saved_prefs.performance_profile.is_lite());

    let wake_slot = opts.wake_slot.clone();
    let mut images = GpuiImageStore::new(rt.handle().clone(), net, &storage, wake_slot.clone());
    images.set_max_entries(saved_prefs.performance_profile.max_cached_textures());
    let hub = CoreHub::new(rt.handle().clone(), api, wake_slot.clone());

    let safe_mode = opts.safe_mode;
    let warp_mode = opts.warp_mode;
    let start_minimized = opts.start_minimized;
    let tray_rx = opts.tray_rx;
    let tray_snapshot = opts.tray_snapshot;

    let open_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let open_err_run = open_err.clone();
    let initial_bg = backdrop_appearance(&saved_theme, saved_prefs.transparent_window, safe_mode);

    let init_bundle = Mutex::new(Some((
        hub,
        audio.clone(),
        images,
        saved_theme,
        saved_lang,
        perf,
        tray_rx,
        tray_snapshot,
    )));

    let platform = Rc::new(WindowsPlatform::new(false)?);
    Application::with_platform(platform).run(move |cx: &mut App| {
        let win_w = saved_win_size[0].clamp(680.0, 1920.0);
        let win_h = saved_win_size[1].clamp(500.0, 1200.0);
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Rustsound".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_background: initial_bg,
            window_min_size: Some(size(px(360.0), px(128.0))),
            show: !start_minimized,
            focus: !start_minimized,
            ..Default::default()
        };

        let open_err_task = open_err_run.clone();
        let wake_for_window = wake_slot.clone();
        let open_task = cx.open_window(options, move |window, cx| {
            let gpu_info = window
                .gpu_specs()
                .map(|s| format!("{} ({})", s.device_name, s.driver_name))
                .unwrap_or_else(|| "D3D11 Hardware".to_string());
            let (hub, audio, images, theme, language, perf, tray_rx, tray_snapshot) = init_bundle
                .lock()
                .take()
                .expect("GPUI root window created once");
            let focus_handle = cx.focus_handle();
            window.focus(&focus_handle, cx);
            cx.new(|_| {
                RustsoundGpuiApp::new(
                    hub,
                    audio,
                    images,
                    theme,
                    language,
                    perf,
                    focus_handle,
                    safe_mode,
                    warp_mode,
                    gpu_info,
                    discord_enabled,
                    tray_rx,
                    tray_snapshot,
                )
            })
        });

        cx.spawn(async move |cx: &mut gpui::AsyncApp| {
            match open_task.await {
                Ok(handle) => {
                    let wake_notify = Arc::new(tokio::sync::Notify::new());
                    let notify_tx = wake_notify.clone();
                    *wake_for_window.lock() = Some(Arc::new(move || {
                        notify_tx.notify_one();
                    }));
                    if !start_minimized {
                        cx.update(|cx| cx.activate(true));
                    }
                    loop {
                        wake_notify.notified().await;
                        if cx
                            .update_window(handle.into(), |_, window, _| {
                                window.refresh();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                Err(err) => {
                    tracing::error!("GPUI open_window failed: {err:#}");
                    *open_err_task.lock() = Some(format!("{err:#}"));
                    cx.update(|cx| cx.quit());
                }
            }
        })
        .detach();
    });

    audio.flush_playback_storage();
    drop(rt);

    if let Some(err) = open_err.lock().take() {
        anyhow::bail!("GPUI window initialization failed: {err}");
    }
    Ok(())
}
