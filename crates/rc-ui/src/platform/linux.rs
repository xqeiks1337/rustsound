//! Linux windowing, X11 (`x11rb`), Wayland (`egui::ViewportCommand`), clipboard (`arboard`),
//! system metrics (`/proc`, `/sys`), and XDG autostart implementation matching `platform/windows.rs`.

use crate::theme::DwmBackdrop;
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::borrow::Cow;
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use x11rb::connection::Connection;
use x11rb::protocol::randr;
use x11rb::protocol::shape;
use x11rb::protocol::xproto::{
    AtomEnum, ClipOrdering, ConfigureWindowAux, ConnectionExt, ImageFormat, Rectangle, Window,
};
use x11rb::rust_connection::RustConnection;

static MAIN_CTX: OnceLock<Mutex<Option<egui::Context>>> = OnceLock::new();
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static MAIN_HIDDEN: AtomicBool = AtomicBool::new(false);
static WINDOW_TITLES: OnceLock<Mutex<HashMap<String, isize>>> = OnceLock::new();
static X11_CONN: OnceLock<Option<(RustConnection, usize)>> = OnceLock::new();
static LINKED_PLAYER: Mutex<Option<(isize, LinkedPlayerWindow)>> = Mutex::new(None);

fn main_ctx() -> Option<egui::Context> {
    MAIN_CTX.get().and_then(|m| m.lock().clone())
}

fn is_main_window(hwnd: isize) -> bool {
    let main = MAIN_HWND.load(Ordering::Acquire);
    hwnd == 0 || (main != 0 && hwnd == main)
}

fn x11_conn() -> Option<(&'static RustConnection, usize)> {
    X11_CONN
        .get_or_init(|| RustConnection::connect(None).ok())
        .as_ref()
        .map(|(conn, screen)| (conn, *screen))
}

fn x11_window(hwnd: isize) -> Option<Window> {
    (hwnd > 0 && hwnd <= u32::MAX as isize).then_some(hwnd as Window)
}

fn intern_atom(conn: &RustConnection, name: &str) -> Option<u32> {
    conn.intern_atom(false, name.as_bytes())
        .ok()?
        .reply()
        .ok()
        .map(|r| r.atom)
}

/// Returns `true` if an X11 compositing manager currently owns `_NET_WM_CM_S0`.
pub fn has_x11_compositor() -> bool {
    let Some((conn, screen_num)) = x11_conn() else {
        return false;
    };
    let atom_name = format!("_NET_WM_CM_S{screen_num}");
    let Some(atom) = intern_atom(conn, &atom_name) else {
        return false;
    };
    conn.get_selection_owner(atom)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some_and(|r| r.owner != 0)
}

/// True when running under Wayland without X11 fallback for this window.
pub fn is_wayland_window(hwnd: isize) -> bool {
    hwnd < 0 || (hwnd == 0 && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()))
}

/// Captures the screen pixel directly under the cursor on X11 via `x11rb`.
pub fn screen_pixel_x11() -> Option<[u8; 4]> {
    let (conn, screen_num) = x11_conn()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let ptr = conn.query_pointer(root).ok()?.reply().ok()?;
    let img = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            root,
            ptr.root_x,
            ptr.root_y,
            1,
            1,
            !0,
        )
        .ok()?
        .reply()
        .ok()?;
    if img.depth >= 24 && img.data.len() >= 3 {
        // ZPixmap 24/32bpp on little-endian Linux is BGR(A).
        return Some([img.data[2], img.data[1], img.data[0], 255]);
    }
    None
}

/// Extracts an X11 Window ID (>0) or Wayland sentinel (-1) from `eframe::CreationContext`.
pub fn extract_hwnd(cc: &eframe::CreationContext<'_>) -> isize {
    MAIN_CTX
        .get_or_init(|| Mutex::new(None))
        .lock()
        .replace(cc.egui_ctx.clone());
    if let Ok(handle) = cc.window_handle() {
        match handle.as_raw() {
            RawWindowHandle::Xlib(x) => {
                if x.window != 0 {
                    let id = x.window as isize;
                    MAIN_HWND.store(id, Ordering::Release);
                    WINDOW_TITLES
                        .get_or_init(|| Mutex::new(HashMap::new()))
                        .lock()
                        .insert("Rustsound".to_string(), id);
                    return id;
                }
            }
            RawWindowHandle::Xcb(x) => {
                let id = x.window.get() as isize;
                MAIN_HWND.store(id, Ordering::Release);
                WINDOW_TITLES
                    .get_or_init(|| Mutex::new(HashMap::new()))
                    .lock()
                    .insert("Rustsound".to_string(), id);
                return id;
            }
            RawWindowHandle::Wayland(_) => {
                MAIN_HWND.store(-1, Ordering::Release);
                return -1;
            }
            _ => {}
        }
    }
    MAIN_HWND.store(-1, Ordering::Release);
    -1
}

/// Returns `true` when the main window is hidden or minimized according to `egui` viewport info.
pub fn is_window_hidden_or_minimized(_hwnd: isize) -> bool {
    if MAIN_HIDDEN.load(Ordering::Acquire) {
        return true;
    }
    let Some(ctx) = main_ctx() else {
        return false;
    };
    ctx.input(|i| {
        let vp = i.viewport();
        vp.minimized.unwrap_or(false)
    })
}

pub fn virtual_screen_bounds_logical(ppp: f32) -> [f32; 4] {
    let scale = ppp.max(0.5);
    if let Some((conn, screen_num)) = x11_conn()
        && let Some(screen) = conn.setup().roots.get(screen_num)
    {
        return [
            0.0,
            0.0,
            (screen.width_in_pixels as f32 / scale).max(320.0),
            (screen.height_in_pixels as f32 / scale).max(240.0),
        ];
    }
    monitor_work_area_logical(0, scale).unwrap_or([0.0, 0.0, 1920.0, 1080.0])
}

fn is_allowed_support_url(url: &str) -> bool {
    const PREFIX: &str = "https://yoomoney.ru/to/";
    url.starts_with(PREFIX)
        && url.len() > PREFIX.len()
        && url[PREFIX.len()..].bytes().all(|b| b.is_ascii_digit())
}

fn is_allowed_community_url(url: &str) -> bool {
    url == "https://t.me/rustsound"
}

fn xdg_open(url: &str) -> bool {
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

pub fn open_support_url(url: &str) -> bool {
    is_allowed_support_url(url) && xdg_open(url)
}

pub fn open_community_url(url: &str) -> bool {
    is_allowed_community_url(url) && xdg_open(url)
}

pub fn monitor_work_area_logical(hwnd: isize, ppp: f32) -> Option<[f32; 4]> {
    let [x, y, w, h] = monitor_work_area_physical(hwnd)?;
    let scale = ppp.max(0.5);
    Some([
        x as f32 / scale,
        y as f32 / scale,
        (w as f32 / scale).max(320.0),
        (h as f32 / scale).max(240.0),
    ])
}

pub fn monitor_work_area_physical(_hwnd: isize) -> Option<[i32; 4]> {
    if let Some((conn, screen_num)) = x11_conn()
        && let Some(screen) = conn.setup().roots.get(screen_num)
    {
        if let Some(atom) = intern_atom(conn, "_NET_WORKAREA")
            && let Ok(cookie) = conn.get_property(false, screen.root, atom, AtomEnum::CARDINAL, 0, 4)
            && let Ok(reply) = cookie.reply()
            && let Some(mut vals) = reply.value32()
            && let (Some(x), Some(y), Some(w), Some(h)) =
                (vals.next(), vals.next(), vals.next(), vals.next())
            && w >= 320
            && h >= 240
        {
            return Some([x as i32, y as i32, w as i32, h as i32]);
        }
        return Some([
            0,
            0,
            (screen.width_in_pixels as i32).max(320),
            (screen.height_in_pixels as i32).max(240),
        ]);
    }
    if let Some(ctx) = main_ctx()
        && let Some(sz) = ctx.input(|i| i.viewport().monitor_size)
    {
        let ppp = ctx.pixels_per_point().max(0.5);
        return Some([
            0,
            0,
            ((sz.x * ppp).round() as i32).max(320),
            ((sz.y * ppp).round() as i32).max(240),
        ]);
    }
    Some([0, 0, 1920, 1080])
}

pub fn window_rect_physical(hwnd: isize) -> Option<[i32; 4]> {
    if let Some(win) = x11_window(hwnd)
        && let Some((conn, screen_num)) = x11_conn()
        && let Some(screen) = conn.setup().roots.get(screen_num)
        && let Ok(geom_c) = conn.get_geometry(win)
        && let Ok(geom) = geom_c.reply()
        && let Ok(tr_c) = conn.translate_coordinates(win, screen.root, 0, 0)
        && let Ok(tr) = tr_c.reply()
    {
        return Some([
            tr.dst_x as i32,
            tr.dst_y as i32,
            (geom.width as i32).max(1),
            (geom.height as i32).max(1),
        ]);
    }
    None
}

pub fn set_window_rect_physical(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    // Wayland forbids clients from setting absolute window coordinates.
    if let Some(win) = x11_window(hwnd)
        && let Some((conn, _)) = x11_conn()
    {
        let aux = ConfigureWindowAux::new()
            .x(x)
            .y(y)
            .width(w.max(1) as u32)
            .height(h.max(1) as u32);
        let _ = conn.configure_window(win, &aux);
        let _ = conn.flush();
    } else if let Some(ctx) = main_ctx() {
        let ppp = ctx.pixels_per_point().max(0.5);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::Vec2::new(
            w.max(1) as f32 / ppp,
            h.max(1) as f32 / ppp,
        )));
    }
}

pub fn center_window_logical(hwnd: isize, w: f32, h: f32, ppp: f32) {
    if let Some([wl, wt, ww, wh]) = monitor_work_area_logical(hwnd, ppp) {
        let x = wl + (ww - w) * 0.5;
        let y = wt + (wh - h) * 0.5;
        let scale = ppp.max(0.5);
        set_window_rect_physical(
            hwnd,
            (x * scale).round() as i32,
            (y * scale).round() as i32,
            (w * scale).round() as i32,
            (h * scale).round() as i32,
        );
    }
}

pub fn start_window_drag(_hwnd: isize, ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
}

pub fn adaptive_min_window_size(hwnd: isize, ppp: f32) -> [f32; 2] {
    if let Some([_, _, ww, wh]) = monitor_work_area_logical(hwnd, ppp) {
        [(ww - 24.0).clamp(560.0, 960.0), (wh - 32.0).clamp(460.0, 640.0)]
    } else {
        [960.0, 640.0]
    }
}

pub fn init_window_dwm(_hwnd: isize) {}

pub fn set_window_maximized(hwnd: isize, maximized: bool) {
    if !is_main_window(hwnd) {
        return;
    }
    if let Some(ctx) = main_ctx() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(maximized));
    }
}

pub fn minimize_window(hwnd: isize) {
    if !is_main_window(hwnd) {
        return;
    }
    if let Some(ctx) = main_ctx() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
}

/// Pure geometric hit-test for a rounded capsule rectangle (all coordinates in physical pixels).
pub fn point_inside_rounded_rect(
    x: f32,
    y: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> bool {
    if x < left || x > right || y < top || y > bottom {
        return false;
    }
    let w = (right - left).max(0.0);
    let h = (bottom - top).max(0.0);
    let r = radius.clamp(0.0, (w * 0.5).min(h * 0.5));
    if r <= 0.0 {
        return true;
    }
    let dx = if x < left + r {
        (left + r) - x
    } else if x > right - r {
        x - (right - r)
    } else {
        0.0
    };
    let dy = if y < top + r {
        (top + r) - y
    } else if y > bottom - r {
        y - (bottom - r)
    } else {
        0.0
    };
    dx * dx + dy * dy <= r * r
}

pub fn set_linked_capsule_shape(
    _hwnd: isize,
    _width_px: i32,
    _height_px: i32,
    _inset_px: f32,
    _radius_px: f32,
    _tight_rgn: bool,
) {
}

pub fn remove_from_taskbar_com(_hwnd: isize) {}
pub fn configure_tool_window_no_taskbar(_hwnd: isize, _owner: Option<isize>) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarButtonAction {
    Prev,
    PlayPause,
    Next,
}

pub fn drain_taskbar_actions() -> Vec<TaskbarButtonAction> {
    Vec::new()
}

#[derive(Clone, Copy, PartialEq)]
pub struct LinkedPlayerWindow {
    pub child: isize,
    pub side: crate::layout::LinkedCapsuleSide,
    pub size: [f32; 2],
    pub offset: [f32; 2],
    pub pixels_per_point: f32,
}

pub fn cursor_screen() -> Option<[f32; 2]> {
    let (conn, screen_num) = x11_conn()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let ptr = conn.query_pointer(root).ok()?.reply().ok()?;
    Some([ptr.root_x as f32, ptr.root_y as f32])
}

impl LinkedPlayerWindow {
    pub fn compute_screen_position(&self, parent_rect: [i32; 4], work_area: [i32; 4]) -> [i32; 2] {
        use crate::layout::LinkedCapsuleSide;
        let [px, py, pw, ph] = parent_rect;
        let [wl, wt, ww, wh] = work_area;
        let wr = wl + ww;
        let wb = wt + wh;
        let scale = self.pixels_per_point.max(0.5);
        let w = (self.size[0] * scale).round() as i32;
        let h = (self.size[1] * scale).round() as i32;
        let gap = (8.0 * scale).round() as i32;
        let tuck = (10.0 * scale).round() as i32;
        let top_tuck = (42.0 * scale).round() as i32;
        let ox = (self.offset[0] * scale).round() as i32;
        let oy = (self.offset[1] * scale).round() as i32;

        let (aimed_x, aimed_y) = match self.side {
            LinkedCapsuleSide::Bottom => {
                let x = px + (pw - w) / 2 + ox;
                let outside_y = py + ph + gap + oy;
                let y = if outside_y + h > wb {
                    py + ph - h - tuck
                } else {
                    outside_y
                };
                (x, y)
            }
            LinkedCapsuleSide::Top => {
                let x = px + (pw - w) / 2 + ox;
                let outside_y = py - h - gap + oy;
                let y = if outside_y < wt {
                    py + top_tuck
                } else {
                    outside_y
                };
                (x, y)
            }
            LinkedCapsuleSide::Left => {
                let y = py + (ph - h) / 2 + oy;
                let outside_x = px - w - gap + ox;
                let x = if outside_x < wl {
                    px + tuck
                } else {
                    outside_x
                };
                (x, y)
            }
            LinkedCapsuleSide::Right => {
                let y = py + (ph - h) / 2 + oy;
                let outside_x = px + pw + gap + ox;
                let x = if outside_x + w > wr {
                    px + pw - w - tuck
                } else {
                    outside_x
                };
                (x, y)
            }
        };
        [
            aimed_x.clamp(wl, (wr - w).max(wl)),
            aimed_y.clamp(wt, (wb - h).max(wt)),
        ]
    }

    pub fn screen_position(&self, parent: isize) -> Option<[i32; 2]> {
        let parent_rect = window_rect_physical(parent)?;
        let work_area = monitor_work_area_physical(parent)?;
        Some(self.compute_screen_position(parent_rect, work_area))
    }
}

pub fn bind_linked_player(parent: isize, player: LinkedPlayerWindow) {
    if player.child == 0 {
        return;
    }
    *LINKED_PLAYER.lock() = Some((parent, player));
}

pub fn unbind_linked_player(parent: isize) {
    let mut g = LINKED_PLAYER.lock();
    if g.as_ref().is_some_and(|(owner, _)| *owner == parent) {
        *g = None;
    }
}

pub fn set_floating_player_region(
    _hwnd: isize,
    _body: egui::Rect,
    _player: egui::Rect,
    _rounding: f32,
    _pixels_per_point: f32,
    _previous: &mut Option<[i32; 9]>,
) {
}

pub fn clear_floating_player_region(_hwnd: isize, previous: &mut Option<[i32; 9]>) {
    *previous = None;
}

pub fn apply_dwm_backdrop(_hwnd: isize, _backdrop: DwmBackdrop) {}

pub fn set_always_on_top(hwnd: isize, topmost: bool) {
    if !is_main_window(hwnd) {
        return;
    }
    if let Some(ctx) = main_ctx() {
        let level = if topmost {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
    }
}

pub fn restore_and_focus(hwnd: isize) {
    if !is_main_window(hwnd) {
        return;
    }
    MAIN_HIDDEN.store(false, Ordering::Release);
    if let Some(ctx) = main_ctx() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }
}

pub fn hide_window_no_destroy(hwnd: isize) {
    if !is_main_window(hwnd) {
        return;
    }
    MAIN_HIDDEN.store(true, Ordering::Release);
    if let Some(ctx) = main_ctx() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }
}

pub fn show_window_no_activate(hwnd: isize) {
    if !is_main_window(hwnd) {
        return;
    }
    MAIN_HIDDEN.store(false, Ordering::Release);
    if let Some(ctx) = main_ctx() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    }
}

pub fn monitor_refresh_hz(_hwnd: isize) -> u32 {
    if let Some((conn, screen_num)) = x11_conn()
        && let Some(screen) = conn.setup().roots.get(screen_num)
        && let Ok(res_c) = randr::get_screen_resources_current(conn, screen.root)
        && let Ok(res) = res_c.reply()
    {
        let mut best_hz: u32 = 0;
        for &crtc in &res.crtcs {
            if let Ok(info_c) = randr::get_crtc_info(conn, crtc, res.config_timestamp)
                && let Ok(info) = info_c.reply()
                && info.mode != 0
                && let Some(mode) = res.modes.iter().find(|m| m.id == info.mode)
            {
                let denom = (mode.htotal as u64) * (mode.vtotal as u64);
                if denom > 0 {
                    let hz = ((mode.dot_clock as f64) / (denom as f64)).round() as u32;
                    if (30..=360).contains(&hz) {
                        best_hz = best_hz.max(hz);
                    }
                }
            }
        }
        if best_hz >= 30 {
            return best_hz;
        }
    }
    60
}

pub fn windows_version_string() -> String {
    rc_ui_core::win_sys::windows_version_string()
}

pub fn is_windows_autostart_enabled() -> bool {
    rc_ui_core::win_sys::is_windows_autostart_enabled()
}

pub fn set_windows_autostart(enabled: bool, start_minimized: bool) -> anyhow::Result<()> {
    if rc_ui_core::win_sys::set_windows_autostart(enabled, start_minimized) {
        Ok(())
    } else {
        anyhow::bail!("Не удалось обновить файл автозапуска XDG (~/.config/autostart/rustsound.desktop)")
    }
}

pub struct TaskbarProgress {
    last_bucket: i32,
    last_visible: Option<bool>,
    tx: Option<tokio::sync::mpsc::UnboundedSender<(f64, bool)>>,
    worker: Option<std::thread::JoinHandle<()>>,
    unavailable: bool,
}

fn taskbar_progress_state(playing: bool, progress_0_to_1: f32, active_track: bool) -> (i32, f64, bool) {
    let clamped = if progress_0_to_1.is_finite() {
        progress_0_to_1.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let visible = active_track && playing;
    let bucket = if !visible {
        -1
    } else {
        (clamped * 100.0).round() as i32
    };
    (bucket, clamped as f64, visible)
}

impl TaskbarProgress {
    pub fn new(_hwnd: isize) -> Self {
        Self {
            last_bucket: -2,
            last_visible: None,
            tx: None,
            worker: None,
            unavailable: false,
        }
    }

    fn ensure_worker(&mut self) -> Option<&tokio::sync::mpsc::UnboundedSender<(f64, bool)>> {
        if self.unavailable {
            return None;
        }
        if self.tx.is_none() {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(f64, bool)>();
            let spawned = std::thread::Builder::new()
                .name("rc-unity-launcher".into())
                .spawn(move || {
                    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return;
                    };
                    rt.block_on(async move {
                        let Ok(Ok(conn)) = tokio::time::timeout(
                            std::time::Duration::from_millis(1500),
                            zbus::Connection::session(),
                        )
                        .await
                        else {
                            tracing::debug!("Unity LauncherEntry disabled: no session D-Bus");
                            return;
                        };
                        while let Some((mut progress, mut visible)) = rx.recv().await {
                            // Coalesce bursts (e.g. rapid scrubbing or Drop hide) so only the latest state hits D-Bus.
                            while let Ok(newer) = rx.try_recv() {
                                progress = newer.0;
                                visible = newer.1;
                            }
                            let mut props: HashMap<&str, zbus::zvariant::Value<'_>> =
                                HashMap::new();
                            props.insert("progress", zbus::zvariant::Value::from(progress));
                            props.insert("progress-visible", zbus::zvariant::Value::from(visible));
                            match tokio::time::timeout(
                                std::time::Duration::from_millis(1000),
                                conn.emit_signal(
                                    Option::<zbus::names::BusName<'_>>::None,
                                    "/com/canonical/Unity/LauncherEntry/rustsound",
                                    "com.canonical.Unity.LauncherEntry",
                                    "Update",
                                    &("application://rustsound.desktop", props),
                                ),
                            )
                            .await
                            {
                                Ok(Ok(())) => {}
                                Ok(Err(err)) => {
                                    tracing::debug!("Unity LauncherEntry signal failed: {err}");
                                    break;
                                }
                                Err(_) => {
                                    tracing::debug!("Unity LauncherEntry signal timed out");
                                    break;
                                }
                            }
                        }
                    });
                });
            match spawned {
                Ok(handle) => {
                    self.worker = Some(handle);
                    self.tx = Some(tx);
                }
                Err(_) => {
                    self.unavailable = true;
                    return None;
                }
            }
        }
        self.tx.as_ref()
    }

    pub fn update(&mut self, playing: bool, progress_0_to_1: f32, active_track: bool) {
        let (bucket, progress, visible) =
            taskbar_progress_state(playing, progress_0_to_1, active_track);
        if bucket == self.last_bucket && self.last_visible == Some(visible) {
            return;
        }
        // Do not spawn the D-Bus worker until progress actually needs to be displayed.
        if !visible && self.tx.is_none() {
            self.last_bucket = bucket;
            self.last_visible = Some(visible);
            return;
        }
        self.last_bucket = bucket;
        self.last_visible = Some(visible);
        if let Some(tx) = self.ensure_worker()
            && tx.send((progress, visible)).is_err()
        {
            self.tx = None;
            self.worker = None;
            self.unavailable = true;
        }
    }
}

impl Drop for TaskbarProgress {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send((0.0, false));
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

pub fn copy_rgba_image_to_clipboard(img: &image::RgbaImage) -> anyhow::Result<()> {
    let mut cb = arboard::Clipboard::new()?;
    cb.set_image(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: Cow::Borrowed(img.as_raw()),
    })?;
    Ok(())
}

pub fn find_hwnd_by_title(title: &str) -> isize {
    WINDOW_TITLES
        .get()
        .and_then(|m| m.lock().get(title).copied())
        .unwrap_or(0)
}

/// Applies X11 `SHAPE` empty input mask for click-through Ghost Mode widgets when running on X11.
pub fn apply_desktop_widget_style(
    hwnd: isize,
    pin_to_desktop: bool,
    always_on_top: bool,
    click_through: bool,
) {
    if let Some(win) = x11_window(hwnd)
        && let Some((conn, _)) = x11_conn()
    {
        if click_through {
            let empty: [Rectangle; 0] = [];
            let _ = shape::rectangles(
                conn,
                shape::SO::SET,
                shape::SK::INPUT,
                ClipOrdering::UNSORTED,
                win,
                0,
                0,
                &empty,
            );
        } else if let Ok(geom_c) = conn.get_geometry(win)
            && let Ok(geom) = geom_c.reply()
        {
            let full = [Rectangle {
                x: 0,
                y: 0,
                width: geom.width,
                height: geom.height,
            }];
            let _ = shape::rectangles(
                conn,
                shape::SO::SET,
                shape::SK::INPUT,
                ClipOrdering::UNSORTED,
                win,
                0,
                0,
                &full,
            );
        }
        let _ = conn.flush();
    }
    let _ = pin_to_desktop;
    if is_main_window(hwnd) {
        set_always_on_top(hwnd, always_on_top);
    }
}

pub fn enable_transparent_rounded_viewport(_hwnd: isize) {}
pub fn enable_transparent_rounded_viewport_with_owner(_hwnd: isize, _owner: Option<isize>) {}

pub fn has_memory_pressure() -> bool {
    let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") else {
        return false;
    };
    let mut total_kb: u64 = 0;
    let mut avail_kb: u64 = 0;
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        }
    }
    if total_kb == 0 {
        return false;
    }
    avail_kb < 512 * 1024 || (avail_kb * 10) < total_kb
}

#[derive(Clone, Copy)]
pub struct ProcessMemory {
    pub mib: f64,
    pub private: bool,
}

pub fn get_process_memory(pid: Option<u32>) -> Option<ProcessMemory> {
    let path = match pid {
        Some(p) => format!("/proc/{p}/status"),
        None => "/proc/self/status".to_string(),
    };
    let text = std::fs::read_to_string(path).ok()?;
    let mut rss_anon_kb: Option<u64> = None;
    let mut vm_rss_kb: Option<u64> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("RssAnon:") {
            rss_anon_kb = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            vm_rss_kb = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        }
    }
    if let Some(kb) = rss_anon_kb {
        Some(ProcessMemory {
            mib: kb as f64 / 1024.0,
            private: true,
        })
    } else {
        vm_rss_kb.map(|kb| ProcessMemory {
            mib: kb as f64 / 1024.0,
            private: false,
        })
    }
}

pub fn is_on_battery() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut saw_mains = false;
    let mut mains_online = false;
    for entry in entries.flatten() {
        let p = entry.path();
        if std::fs::read_to_string(p.join("type"))
            .is_ok_and(|t| t.trim().eq_ignore_ascii_case("Mains"))
        {
            saw_mains = true;
            if std::fs::read_to_string(p.join("online")).is_ok_and(|v| v.trim() == "1") {
                mains_online = true;
            }
        }
    }
    saw_mains && !mains_online
}

pub fn window_animations_enabled() -> bool {
    true
}

pub fn is_foreground_process_window() -> bool {
    let Some((conn, screen_num)) = x11_conn() else {
        return true;
    };
    let Some(screen) = conn.setup().roots.get(screen_num) else {
        return true;
    };
    let (Some(active_atom), Some(pid_atom)) = (
        intern_atom(conn, "_NET_ACTIVE_WINDOW"),
        intern_atom(conn, "_NET_WM_PID"),
    ) else {
        return true;
    };
    let Some(active_win) = conn
        .get_property(false, screen.root, active_atom, AtomEnum::WINDOW, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().and_then(|mut it| it.next()))
    else {
        return true;
    };
    if active_win == 0 {
        // Under XWayland, native Wayland focus yields `_NET_ACTIVE_WINDOW == 0`.
        return is_wayland_window(MAIN_HWND.load(Ordering::Acquire));
    }
    conn.get_property(false, active_win, pid_atom, AtomEnum::CARDINAL, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().and_then(|mut it| it.next()))
        .is_some_and(|pid| pid == std::process::id())
}

pub fn trim_working_set_once() {
    #[cfg(target_env = "gnu")]
    unsafe {
        let _ = libc::malloc_trim(0);
    }
}
