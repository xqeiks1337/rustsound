use crate::theme::DwmBackdrop;
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;
use windows_sys::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HTCAPTION, MINMAXINFO, PostMessageW, WM_GETMINMAXINFO, WM_LBUTTONUP, WM_NCDESTROY,
    WM_NCLBUTTONDOWN,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOW, SWP_FRAMECHANGED,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;

const DWMWCP_DONOTROUND: i32 = 1;
const DWMWCP_ROUND: i32 = 2;
const DWMSBT_DISABLE: i32 = 1;
const DWMSBT_MAINWINDOW: i32 = 2; // Mica
const DWMSBT_TRANSIENTWINDOW: i32 = 3; // Acrylic

#[repr(C)]
struct AccentPolicy {
    accent_state: i32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

/// Извлекает нативный `HWND` окна из `eframe::CreationContext`.
pub fn extract_hwnd(cc: &eframe::CreationContext<'_>) -> isize {
    if let Ok(handle) = cc.window_handle()
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        return win32.hwnd.get();
    }
    0
}

/// Возвращает `true`, если окно скрыто в трей или свёрнуто в панель задач (позволяет остановить 60 FPS рендер).
pub fn is_window_hidden_or_minimized(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe {
        let h = hwnd as *mut c_void;
        IsWindowVisible(h) == 0 || IsIconic(h) != 0
    }
}

/// Returns the combined virtual desktop bounds `(left, top, width, height)` in logical pixels
/// (spanning all connected monitors), used to keep desktop widgets from drifting off-screen.
pub fn virtual_screen_bounds_logical(ppp: f32) -> [f32; 4] {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    let scale = ppp.max(0.5);
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw > 200 && vh > 200 {
            return [
                vx as f32 / scale,
                vy as f32 / scale,
                vw as f32 / scale,
                vh as f32 / scale,
            ];
        }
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

fn shell_execute_open(url: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut c_void,
                lpoperation: *const u16,
                lpfile: *const u16,
                lpparameters: *const u16,
                lpdirectory: *const u16,
                nshowcmd: i32,
            ) -> isize;
        }
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        rc > 32
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
        false
    }
}

/// Opens the developer's YooMoney support page in the default Windows browser via `ShellExecuteW`.
pub fn open_support_url(url: &str) -> bool {
    is_allowed_support_url(url) && shell_execute_open(url)
}

/// Opens the Rustsound Telegram community channel in the default Windows browser via `ShellExecuteW`.
pub fn open_community_url(url: &str) -> bool {
    is_allowed_community_url(url) && shell_execute_open(url)
}

/// Returns the logical work area `(left, top, width, height)` of the monitor hosting `hwnd`
/// (or the primary monitor if `hwnd == 0`), divided by `ppp` (pixels_per_point).
pub fn monitor_work_area_logical(hwnd: isize, ppp: f32) -> Option<[f32; 4]> {
    let info = monitor_info(hwnd as *mut c_void)?;
    let scale = ppp.max(0.5);
    let r = info.rcWork;
    let w = ((r.right - r.left) as f32 / scale).max(320.0);
    let h = ((r.bottom - r.top) as f32 / scale).max(320.0);
    Some([r.left as f32 / scale, r.top as f32 / scale, w, h])
}

/// Returns the physical work area `[left, top, width, height]` in screen pixels.
pub fn monitor_work_area_physical(hwnd: isize) -> Option<[i32; 4]> {
    let info = monitor_info(hwnd as *mut c_void)?;
    let r = info.rcWork;
    Some([r.left, r.top, (r.right - r.left).max(320), (r.bottom - r.top).max(320)])
}

/// Returns the current physical window rect `[left, top, width, height]`.
pub fn window_rect_physical(hwnd: isize) -> Option<[i32; 4]> {
    if hwnd == 0 {
        return None;
    }
    let mut rc = windows_sys::Win32::Foundation::RECT::default();
    let ok = unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as *mut c_void, &mut rc)
    };
    (ok != 0).then_some([
        rc.left,
        rc.top,
        (rc.right - rc.left).max(1),
        (rc.bottom - rc.top).max(1),
    ])
}

/// Repositions & resizes the HWND directly in physical screen coordinates without flicker.
pub fn set_window_rect_physical(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    if hwnd == 0 {
        return;
    }
    const SWP_NOACTIVATE: u32 = 0x0010;
    unsafe {
        let _ = SetWindowPos(
            hwnd as *mut c_void,
            std::ptr::null_mut(),
            x,
            y,
            w.max(200),
            h.max(200),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Centers the HWND on its monitor work area at logical size `(w, h)`.
pub fn center_window_logical(hwnd: isize, w: f32, h: f32, ppp: f32) {
    if let Some([wl, wt, ww, wh]) = monitor_work_area_physical(hwnd) {
        let scale = ppp.max(0.5);
        let pw = (w * scale).round() as i32;
        let ph = (h * scale).round() as i32;
        let x = wl + (ww - pw) / 2;
        let y = wt + (wh - ph) / 2;
        set_window_rect_physical(hwnd, x, y, pw, ph);
    }
}

fn monitor_info(hwnd: *mut c_void) -> Option<windows_sys::Win32::Graphics::Gdi::MONITORINFO> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
    };
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        if monitor.is_null() {
            return None;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        Some(info)
    }
}

pub fn start_window_drag(hwnd: isize, ctx: &egui::Context) {
    if hwnd == 0 {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        return;
    }
    let mut point = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        if GetCursorPos(&mut point) != 0 {
            let coords = u32::from(point.x as u16) | (u32::from(point.y as u16) << 16);
            PostMessageW(hwnd as *mut c_void, WM_NCLBUTTONDOWN, HTCAPTION as usize, coords as isize);
        }
    }
}

/// Computes an adaptive minimum window size `[min_w, min_h]` that always fits the active monitor's
/// logical work area (e.g., 864 logical px wide on a 1080px vertical monitor at 125% DPI).
pub fn adaptive_min_window_size(hwnd: isize, ppp: f32) -> [f32; 2] {
    if let Some([_, _, work_w, work_h]) = monitor_work_area_logical(hwnd, ppp) {
        let min_w = (work_w - 24.0).clamp(560.0, 960.0);
        let min_h = (work_h - 32.0).clamp(460.0, 640.0);
        [min_w, min_h]
    } else {
        [680.0, 540.0]
    }
}

/// Включает тёмную системную тему окна, скруглённые углы DWM и полностью отключает
/// системную отрисовку нативных кнопок заголовка (`— □ ×`) в безрамочном окне Windows 10/11.
pub fn init_window_dwm(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        // Windows 11 can otherwise draw a light border around the frameless window.
        let border_none: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(
            hwnd as *mut c_void,
            DWMWA_BORDER_COLOR,
            &border_none as *const _ as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd as *mut c_void,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let round: i32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd as *mut c_void,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        const GWL_STYLE: i32 = -16;
        const WS_CAPTION: isize = 0x00C0_0000;
        const WS_THICKFRAME: isize = 0x0004_0000;
        let handle = hwnd as *mut c_void;
        let style = GetWindowLongPtrW(handle, GWL_STYLE);
        // Remove the legacy non-client resize frame too. Older Windows versions keep
        // painting its blue/gray edge even when the caption itself is gone.
        let style_changed = (style & (WS_CAPTION | WS_THICKFRAME)) != 0;
        if style_changed {
            SetWindowLongPtrW(handle, GWL_STYLE, style & !(WS_CAPTION | WS_THICKFRAME));
        }
        suppress_native_nonclient_caption(hwnd);
        let subclass_installed = install_frameless_nc_subclass(hwnd);
        if style_changed || subclass_installed {
            let _ = SetWindowPos(
                hwnd as *mut c_void,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
        }
    }
}

/// Native maximize/restore avoids a stale viewport state on borderless Windows windows.
pub fn set_window_maximized(hwnd: isize, maximized: bool) {
    if hwnd == 0 {
        return;
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_MAXIMIZE, SW_RESTORE, ShowWindow};
        ShowWindow(
            hwnd as *mut c_void,
            if maximized { SW_MAXIMIZE } else { SW_RESTORE },
        );
        let _ = SetForegroundWindow(hwnd as *mut c_void);
    }
}

pub fn minimize_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, ShowWindow};
        ShowWindow(hwnd as *mut c_void, SW_MINIMIZE);
    }
}

#[repr(C)]
struct WtaOptions {
    dw_flags: u32,
    dw_mask: u32,
}

type SetWindowThemeAttrFn =
    unsafe extern "system" fn(*mut c_void, u32, *const WtaOptions, u32) -> i32;

/// Resolves `uxtheme.dll!SetWindowThemeAttribute` once per process (zero repeated `LoadLibraryW` leaks).
fn cached_set_window_theme_attribute() -> Option<SetWindowThemeAttrFn> {
    static PROC: OnceLock<Option<SetWindowThemeAttrFn>> = OnceLock::new();
    *PROC.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        let dll: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
        // Loaded once for process lifetime so the resolved function pointer stays valid.
        let hmod = unsafe { LoadLibraryW(dll.as_ptr()) };
        if hmod.is_null() {
            return None;
        }
        let proc = unsafe { GetProcAddress(hmod, c"SetWindowThemeAttribute".as_ptr().cast()) }?;
        Some(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, SetWindowThemeAttrFn>(proc)
        })
    })
}

unsafe fn suppress_native_nonclient_caption(hwnd: isize) {
    const WTA_NONCLIENT: u32 = 1;
    const WTNCA_NODRAWCAPTION: u32 = 0x0000_0001;
    const WTNCA_NODRAWICON: u32 = 0x0000_0002;
    const WTNCA_NOSYSMENU: u32 = 0x0000_0004;
    const WTNCA_VALIDBITS: u32 = 0x0000_000F;

    let Some(set_wta) = cached_set_window_theme_attribute() else {
        return;
    };
    let opts = WtaOptions {
        dw_flags: WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON | WTNCA_NOSYSMENU,
        dw_mask: WTNCA_VALIDBITS,
    };
    let _ = unsafe {
        set_wta(
            hwnd as *mut c_void,
            WTA_NONCLIENT,
            &opts,
            std::mem::size_of::<WtaOptions>() as u32,
        )
    };
}

static ORIG_WNDPROCS: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();
static STYLED_TRANSPARENT_HWNDS: OnceLock<Mutex<std::collections::HashSet<isize>>> = OnceLock::new();
static TOOL_HWNDS: OnceLock<Mutex<std::collections::HashSet<isize>>> = OnceLock::new();
static GHOST_WIDGET_HWNDS: OnceLock<Mutex<std::collections::HashSet<isize>>> = OnceLock::new();
static ROUNDED_HITTEST_HWNDS: OnceLock<Mutex<HashMap<isize, RoundedHitShape>>> = OnceLock::new();
static TASKBAR_ACTIONS: OnceLock<Mutex<Vec<TaskbarButtonAction>>> = OnceLock::new();

#[derive(Clone, Copy, PartialEq)]
struct RoundedHitShape {
    width_px: i32,
    height_px: i32,
    inset_px: f32,
    radius_px: f32,
    rgn_applied: bool,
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

    /// Registers the rounded hit-test contour for transparent corners (`WM_NCHITTEST -> HTTRANSPARENT`)
/// and applies a rounded `SetWindowRgn` so transparent corner clicks also pass through to other
/// applications / the Windows desktop.
///
/// When `tight_rgn` is `false` (DX12 `DirectComposition` per-pixel alpha), the Win32 region sits
/// ~1 physical pixel outside the drawn pill so anti-aliased alpha edges remain untouched while
/// transparent corners still clip out of hit-testing. When `tight_rgn` is `true` (non-DX12
/// fallback), the region clips tightly to the drawn pill contour.
pub fn set_linked_capsule_shape(
    hwnd: isize,
    width_px: i32,
    height_px: i32,
    inset_px: f32,
    radius_px: f32,
    tight_rgn: bool,
) {
    use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
    if hwnd == 0 || width_px <= 0 || height_px <= 0 {
        return;
    }
    let desired = RoundedHitShape {
        width_px,
        height_px,
        inset_px: inset_px.max(0.0),
        radius_px: radius_px.max(0.0),
        rgn_applied: tight_rgn,
    };
    let map = ROUNDED_HITTEST_HWNDS.get_or_init(|| Mutex::new(HashMap::new()));
    let prev = map.lock().insert(hwnd, desired);
    if prev == Some(desired) {
        return;
    }
    let h = hwnd as *mut c_void;
    let (x1, y1, x2, y2, diam) = if tight_rgn {
        let inset = inset_px.round().max(0.0) as i32;
        let x2 = (width_px - inset + 1).max(inset + 1);
        let y2 = (height_px - inset + 1).max(inset + 1);
        let diam = (radius_px * 2.0).round().max(1.0) as i32;
        (inset, inset, x2, y2, diam)
    } else {
        // Leave a 1px cushion outside the drawn pill so DX12 DirectComposition anti-aliased
        // edge pixels are never shaved, while outer transparent corners pass clicks through
        // across processes (desktop / underlying apps).
        let outer_inset = (inset_px - 1.0).max(0.0).floor() as i32;
        let extra_r = (inset_px - outer_inset as f32).max(0.0);
        let x2 = (width_px - outer_inset + 1).max(outer_inset + 1);
        let y2 = (height_px - outer_inset + 1).max(outer_inset + 1);
        let diam = ((radius_px + extra_r) * 2.0).round().max(1.0) as i32;
        (outer_inset, outer_inset, x2, y2, diam)
    };
    unsafe {
        let rgn = CreateRoundRectRgn(x1, y1, x2, y2, diam, diam);
        if !rgn.is_null() && SetWindowRgn(h, rgn, 1) == 0 {
            DeleteObject(rgn);
        }
    }
}

/// Explicitly deletes `hwnd` from the Windows Shell taskbar / thumbnail preview list via `ITaskbarList::DeleteTab`.
pub fn remove_from_taskbar_com(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let com_inited = hr.is_ok();
        if let Ok(list) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            && list.HrInit().is_ok()
        {
            let _ = list.DeleteTab(HWND(hwnd as *mut c_void));
        }
        if com_inited {
            CoUninitialize();
        }
    }
}

/// Configures a secondary floating window (`Rustsound Player`, detached capsule, desktop widgets)
/// so it NEVER appears in Windows Taskbar, taskbar hover previews, or Alt+Tab, while keeping
/// Z-order ownership linked to `owner` when provided.
pub fn configure_tool_window_no_taskbar(hwnd: isize, owner: Option<isize>) {
    if hwnd == 0 {
        return;
    }
    const GWLP_HWNDPARENT: i32 = -8;
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_APPWINDOW: isize = 0x0004_0000;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;

    TOOL_HWNDS
        .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
        .lock()
        .insert(hwnd);

    unsafe {
        let h = hwnd as *mut c_void;
        let _ = install_frameless_nc_subclass(hwnd);

        if let Some(owner_hwnd) = owner
            && owner_hwnd != 0
            && owner_hwnd != hwnd
            && GetWindowLongPtrW(h, GWLP_HWNDPARENT) != owner_hwnd
        {
            let _ = SetWindowLongPtrW(h, GWLP_HWNDPARENT, owner_hwnd);
        }

        let orig_ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let desired_ex = (orig_ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        if desired_ex != orig_ex {
            let was_visible = IsWindowVisible(h) != 0;
            if was_visible {
                let _ = ShowWindow(h, SW_HIDE);
            }
            let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, desired_ex);
            let _ = SetWindowPos(
                h,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            if was_visible {
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        }
    }
    remove_from_taskbar_com(hwnd);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarButtonAction {
    Prev,
    PlayPause,
    Next,
}

pub fn drain_taskbar_actions() -> Vec<TaskbarButtonAction> {
    let q = TASKBAR_ACTIONS.get_or_init(|| Mutex::new(Vec::new()));
    let mut g = q.lock();
    if g.is_empty() {
        return Vec::new();
    }
    std::mem::take(&mut *g)
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowLongPtrW(hwnd: *mut c_void, nindex: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: *mut c_void, nindex: i32, dwnewlong: isize) -> isize;
    fn ReleaseCapture() -> i32;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn CallWindowProcW(
        lpprevwndfunc: *const c_void,
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
}

unsafe fn install_frameless_nc_subclass(hwnd: isize) -> bool {
    const GWLP_WNDPROC: i32 = -4;
    let map = ORIG_WNDPROCS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    if guard.contains_key(&hwnd) {
        return false;
    }
    let prev = unsafe {
        SetWindowLongPtrW(
            hwnd as *mut c_void,
            GWLP_WNDPROC,
            frameless_nc_wndproc as *const () as isize,
        )
    };
    if prev != 0 {
        guard.insert(hwnd, prev);
        return true;
    }
    false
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
    let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some([p.x as f32, p.y as f32])
}

impl LinkedPlayerWindow {
    /// Computes the physical screen position `[x, y]` for any of the 4 sides around `parent_rect`,
    /// automatically tucking 10px inside the edge when maximized or touching the monitor work area.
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

static LINKED_PLAYER: parking_lot::Mutex<Option<(isize, LinkedPlayerWindow)>> =
    parking_lot::Mutex::new(None);
static LINKED_PLAYER_MOVE_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static LINKED_PLAYER_SYNCING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
const WM_SYNC_LINKED_PLAYER: u32 = 0x8061;

struct SyncGuard;
impl Drop for SyncGuard {
    fn drop(&mut self) {
        LINKED_PLAYER_SYNCING.store(false, std::sync::atomic::Ordering::Release);
    }
}

fn linked_player_snapshot() -> Option<(isize, LinkedPlayerWindow)> {
    *LINKED_PLAYER.lock()
}

fn sync_linked_player_now(parent: isize) {
    use std::sync::atomic::Ordering;
    if LINKED_PLAYER_SYNCING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _guard = SyncGuard;
    position_linked_player(parent);
}

pub fn bind_linked_player(parent: isize, player: LinkedPlayerWindow) {
    if player.child == 0 {
        return;
    }
    let previous = LINKED_PLAYER.lock().replace((parent, player));
    if previous.map(|(_, p)| p.child) != Some(player.child) {
        enable_transparent_rounded_viewport_with_owner(player.child, Some(parent));
    }
    if previous != Some((parent, player)) {
        sync_linked_player_now(parent);
    }
}

pub fn unbind_linked_player(parent: isize) {
    let mut binding = LINKED_PLAYER.lock();
    if binding.as_ref().is_some_and(|(owner, _)| *owner == parent) {
        *binding = None;
    }
}

fn position_linked_player(parent: isize) {
    let Some((owner, player)) = linked_player_snapshot() else {
        return;
    };
    if owner != parent {
        return;
    }
    if is_window_hidden_or_minimized(parent) {
        hide_window_no_destroy(player.child);
        return;
    }
    let Some(parent_rect) = window_rect_physical(parent) else {
        return;
    };
    // Guard against Win32 transitional minimized off-screen coordinates (-32000, -32000).
    if parent_rect[0] <= -30_000 || parent_rect[1] <= -30_000 {
        return;
    }
    let Some(work_area) = monitor_work_area_physical(parent) else {
        return;
    };
    let [x, y] = player.compute_screen_position(parent_rect, work_area);
    let child = player.child as *mut c_void;
    let scale = player.pixels_per_point.max(0.5);
    let w = (player.size[0] * scale).round() as i32;
    let h = (player.size[1] * scale).round() as i32;
    if window_rect_physical(player.child)
        .is_some_and(|rect| rect[0] != x || rect[1] != y || rect[2] != w || rect[3] != h)
    {
        unsafe {
            SetWindowPos(
                child,
                std::ptr::null_mut(),
                x,
                y,
                w,
                h,
                SWP_NOZORDER | 0x0010, // SWP_NOACTIVATE
            );
        }
    }
    show_window_no_activate(player.child);
}

unsafe extern "system" fn frameless_nc_wndproc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    const WM_STYLECHANGING: u32 = 0x007C;
    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    const WM_SIZE: u32 = 0x0005;
    const WM_SHOWWINDOW: u32 = 0x0018;
    const WM_WINDOWPOSCHANGED: u32 = 0x0047;
    const WM_NCCALCSIZE: u32 = 0x0083;
    const WM_NCHITTEST: u32 = 0x0084;
    const WM_NCPAINT: u32 = 0x0085;
    const WM_NCACTIVATE: u32 = 0x0086;
    const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
    const WM_NCUAHDRAWFRAME: u32 = 0x00AF;
    const WM_COMMAND: u32 = 0x0111;
    const WM_SYSCOMMAND: u32 = 0x0112;
    const SC_MOVE_CAPTION: usize = 0xF012;
    const THBN_CLICKED: usize = 0x1800;
    const SIZE_RESTORED: usize = 0;
    const SIZE_MINIMIZED: usize = 1;
    const SIZE_MAXIMIZED: usize = 2;

    match msg {
        // Winit rebuilds the native style when showing or restoring a window.
        // Filter the proposed style before Windows repaints the non-client area.
        WM_STYLECHANGING if lparam != 0 => {
            #[repr(C)]
            struct StyleChange { _old: u32, new: u32 }
            // WM_STYLECHANGING provides a writable STYLESTRUCT for this call only.
            let change = unsafe { &mut *(lparam as *mut StyleChange) };
            match wparam as i32 {
                GWL_STYLE => change.new &= !(0x00C0_0000 | 0x0004_0000),
                GWL_EXSTYLE => {
                    change.new &= !(0x0000_0100 | 0x0000_0200);
                    if TOOL_HWNDS
                        .get()
                        .is_some_and(|set| set.lock().contains(&(hwnd as isize)))
                    {
                        // Keep floating tool/capsule/widget windows permanently off taskbar & Alt+Tab.
                        change.new |= 0x0000_0080; // WS_EX_TOOLWINDOW
                        change.new &= !0x0004_0000; // !WS_EX_APPWINDOW
                    }
                }
                _ => {}
            }
        }
        WM_NCHITTEST => {
            if GHOST_WIDGET_HWNDS
                .get()
                .is_some_and(|set| set.lock().contains(&(hwnd as isize)))
            {
                return -1; // HTTRANSPARENT (Ghost mode click-through without WS_EX_LAYERED artifacts)
            }
            if let Some(shape) = ROUNDED_HITTEST_HWNDS
                .get()
                .and_then(|map| map.lock().get(&(hwnd as isize)).copied())
                && let Some([wx, wy, ww, wh]) = window_rect_physical(hwnd as isize)
            {
                let sx = (lparam & 0xFFFF) as i16 as i32;
                let sy = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let lx = (sx - wx) as f32;
                let ly = (sy - wy) as f32;
                let w = (if ww > 0 { ww } else { shape.width_px }) as f32;
                let h = (if wh > 0 { wh } else { shape.height_px }) as f32;
                if !point_inside_rounded_rect(
                    lx,
                    ly,
                    shape.inset_px,
                    shape.inset_px,
                    (w - shape.inset_px).max(shape.inset_px),
                    (h - shape.inset_px).max(shape.inset_px),
                    shape.radius_px,
                ) {
                    return -1; // HTTRANSPARENT
                }
            }
        }
        WM_WINDOWPOSCHANGED => sync_linked_player_now(hwnd as isize),
        WM_SHOWWINDOW => {
            let parent = hwnd as isize;
            if let Some((owner, player)) = linked_player_snapshot()
                && owner == parent
            {
                if wparam == 0 {
                    hide_window_no_destroy(player.child);
                } else if unsafe { IsIconic(hwnd) } == 0
                    && !LINKED_PLAYER_MOVE_PENDING
                        .swap(true, std::sync::atomic::Ordering::AcqRel)
                {
                    // Defer until ShowWindow finishes setting WS_VISIBLE on the parent.
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_SYNC_LINKED_PLAYER, 0, 0);
                    }
                }
            }
        }
        WM_SIZE => {
            let parent = hwnd as isize;
            if let Some((owner, player)) = linked_player_snapshot()
                && owner == parent
            {
                if wparam == SIZE_MINIMIZED {
                    hide_window_no_destroy(player.child);
                } else if wparam == SIZE_RESTORED || wparam == SIZE_MAXIMIZED {
                    if !is_window_hidden_or_minimized(parent) {
                        sync_linked_player_now(parent);
                    }
                    // Also post a deferred sync so if restore is still clearing WS_MINIMIZE
                    // or updating off-screen coordinates, the capsule re-shows immediately after.
                    if !LINKED_PLAYER_MOVE_PENDING
                        .swap(true, std::sync::atomic::Ordering::AcqRel)
                    {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_SYNC_LINKED_PLAYER, 0, 0);
                        }
                    }
                }
            }
        }
        WM_SYNC_LINKED_PLAYER => {
            LINKED_PLAYER_MOVE_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
            sync_linked_player_now(hwnd as isize);
            return 0;
        }
        WM_NCDESTROY => {
            let id = hwnd as isize;
            unbind_linked_player(id);
            LINKED_PLAYER_MOVE_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
            if let Some(styled) = STYLED_TRANSPARENT_HWNDS.get() {
                styled.lock().remove(&id);
            }
            if let Some(tools) = TOOL_HWNDS.get() {
                tools.lock().remove(&id);
            }
            if let Some(ghosts) = GHOST_WIDGET_HWNDS.get() {
                ghosts.lock().remove(&id);
            }
            if let Some(shapes) = ROUNDED_HITTEST_HWNDS.get() {
                shapes.lock().remove(&id);
            }
        }
        _ => {}
    }
    match msg {
        // Block Windows/DWM from painting native non-client frame or `— □ ×` caption buttons
        WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => return 0,
        // Because WS_CAPTION is stripped, DefWindowProc ignores WM_NCLBUTTONDOWN(HTCAPTION).
        // Route it directly to SC_MOVE | HTCAPTION so ViewportCommand::StartDrag always works!
        // Preserve the resize grips when WS_THICKFRAME is absent. HTLEFT..HTBOTTOMRIGHT
        // map in order to WMSZ_LEFT..WMSZ_BOTTOMRIGHT.
        WM_NCLBUTTONDOWN if (10..=17).contains(&wparam) => unsafe {
            ReleaseCapture();
            return DefWindowProcW(hwnd, WM_SYSCOMMAND, 0xF000 | (wparam - 9), lparam);
        },
        WM_NCLBUTTONDOWN if wparam == HTCAPTION as usize => {
            unsafe {
                ReleaseCapture();
                let result = DefWindowProcW(hwnd, WM_SYSCOMMAND, SC_MOVE_CAPTION, lparam);
                // The system move loop consumes the mouse release. End egui's
                // drag too, so another press can move the window again.
                let mut point = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
                if GetCursorPos(&mut point) != 0 {
                    windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point);
                    let coords = u32::from(point.x as u16) | (u32::from(point.y as u16) << 16);
                    PostMessageW(hwnd, WM_LBUTTONUP, 0, coords as isize);
                }
                return result;
            }
        }
        // Make the entire normal window client area. Keep the system's maximized
        // calculation to avoid covering the taskbar or clipping at monitor edges.
        WM_NCCALCSIZE
            if wparam != 0
                && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd) } == 0 =>
        {
            return 0;
        }
        WM_COMMAND if ((wparam >> 16) & 0xFFFF) == THBN_CLICKED => {
            let btn_id = wparam & 0xFFFF;
            let act = match btn_id {
                101 => Some(TaskbarButtonAction::Prev),
                102 => Some(TaskbarButtonAction::PlayPause),
                103 => Some(TaskbarButtonAction::Next),
                _ => None,
            };
            if let Some(a) = act {
                TASKBAR_ACTIONS
                    .get_or_init(|| Mutex::new(Vec::new()))
                    .lock()
                    .push(a);
                return 0;
            }
        }
        _ => {}
    }

    let prev = ORIG_WNDPROCS
        .get()
        .and_then(|m| {
            let mut procs = m.lock();
            if msg == WM_NCDESTROY {
                procs.remove(&(hwnd as isize))
            } else {
                procs.get(&(hwnd as isize)).copied()
            }
        })
        .unwrap_or(0);
    if prev != 0 {
        // Passing `-1` as lParam to WM_NCACTIVATE suppresses non-client caption redraw in DefWindowProc
        let forwarded_lparam = if msg == WM_NCACTIVATE { -1 } else { lparam };
        let result = unsafe {
            CallWindowProcW(prev as *const c_void, hwnd, msg, wparam, forwarded_lparam)
        };
        if msg == WM_GETMINMAXINFO && lparam != 0
            && let Some(monitor) = monitor_info(hwnd)
        {
            let limits = unsafe { &mut *(lparam as *mut MINMAXINFO) };
            let work = monitor.rcWork;
            limits.ptMaxPosition.x = work.left - monitor.rcMonitor.left;
            limits.ptMaxPosition.y = work.top - monitor.rcMonitor.top;
            limits.ptMaxSize.x = work.right - work.left;
            limits.ptMaxSize.y = work.bottom - work.top;
        }
        return result;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Restrict the main window to the body and its bottom player capsule.
/// Unlike alpha blending, a window region also removes the invisible hit-test
/// surface, so the desktop is visible and clickable around the attached player.
pub fn set_floating_player_region(
    hwnd: isize,
    body: egui::Rect,
    player: egui::Rect,
    rounding: f32,
    pixels_per_point: f32,
    previous: &mut Option<[i32; 9]>,
) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject,
        RGN_OR, SetWindowRgn,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
    if hwnd == 0 || !pixels_per_point.is_finite() || pixels_per_point <= 0.0 {
        return;
    }
    let h = hwnd as *mut c_void;
    let mut origin = POINT { x: 0, y: 0 };
    let mut window = RECT::default();
    if unsafe { ClientToScreen(h, &mut origin) } == 0
        || unsafe { GetWindowRect(h, &mut window) } == 0
    {
        return;
    }
    let offset_x = origin.x - window.left;
    let offset_y = origin.y - window.top;
    let px = |value: f32| (value * pixels_per_point).round() as i32;
    let key = [
        offset_x + px(body.left()), offset_y + px(body.top()),
        offset_x + px(body.right()), offset_y + px(body.bottom()),
        offset_x + px(player.left()), offset_y + px(player.top()),
        offset_x + px(player.right()), offset_y + px(player.bottom()),
        px(rounding * 2.0).max(1),
    ];
    if *previous == Some(key) {
        return;
    }
    unsafe {
        let main_region = CreateRectRgn(key[0], key[1], key[2], key[3]);
        let player_region = CreateRoundRectRgn(key[4], key[5], key[6] + 1, key[7] + 1, key[8], key[8]);
        if main_region.is_null() || player_region.is_null() {
            if !main_region.is_null() { DeleteObject(main_region); }
            if !player_region.is_null() { DeleteObject(player_region); }
            return;
        }
        let combined = CombineRgn(main_region, main_region, player_region, RGN_OR);
        DeleteObject(player_region);
        if combined == 0 || SetWindowRgn(h, main_region, 1) == 0 {
            DeleteObject(main_region);
        } else {
            // Windows owns main_region after a successful SetWindowRgn.
            *previous = Some(key);
        }
    }
}

pub fn clear_floating_player_region(hwnd: isize, previous: &mut Option<[i32; 9]>) {
    if hwnd != 0 && previous.is_some() {
        use windows_sys::Win32::Graphics::Gdi::SetWindowRgn;
        if unsafe { SetWindowRgn(hwnd as *mut c_void, std::ptr::null_mut(), 1) } != 0 {
            *previous = None;
        }
    }
}

/// Переключает эффект системного стекла DWM (Acrylic / Mica / Transparent / Solid) на лету.
pub fn apply_dwm_backdrop(hwnd: isize, backdrop: DwmBackdrop) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        // Extend glass frame for Transparent, Acrylic, and Mica so alpha=0 pixels composite
        // genuinely transparent on Windows 10/11 DX12 instead of turning solid black!
        let margins = match backdrop {
            DwmBackdrop::Solid => MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            },
            DwmBackdrop::Transparent | DwmBackdrop::Mica | DwmBackdrop::Acrylic => MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            },
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd as *mut c_void, &margins);

        let sbt: i32 = match backdrop {
            DwmBackdrop::Mica => DWMSBT_MAINWINDOW,
            DwmBackdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
            DwmBackdrop::Transparent | DwmBackdrop::Solid => DWMSBT_DISABLE,
        };
        let hr = DwmSetWindowAttribute(
            hwnd as *mut c_void,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &sbt as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );

        if hr != 0 {
            apply_win10_composition_accent(hwnd, backdrop);
        }
    }
}

type SetWindowCompAttrFn =
    unsafe extern "system" fn(*mut c_void, *mut WindowCompositionAttribData) -> i32;

fn cached_set_window_composition_attribute() -> Option<SetWindowCompAttrFn> {
    static PROC: OnceLock<Option<SetWindowCompAttrFn>> = OnceLock::new();
    *PROC.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        let user32_name: Vec<u16> = "user32.dll\0".encode_utf16().collect();
        let hmod = unsafe { GetModuleHandleW(user32_name.as_ptr()) };
        if hmod.is_null() {
            return None;
        }
        let proc = unsafe { GetProcAddress(hmod, c"SetWindowCompositionAttribute".as_ptr().cast()) }?;
        Some(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, SetWindowCompAttrFn>(proc)
        })
    })
}

unsafe fn apply_win10_composition_accent(hwnd: isize, backdrop: DwmBackdrop) {
    let Some(set_wca) = cached_set_window_composition_attribute() else {
        return;
    };

    let (accent_state, grad_color) = match backdrop {
        DwmBackdrop::Acrylic => (4, 0x4D10121A_u32),
        DwmBackdrop::Mica => (4, 0x6E10121A_u32),
        DwmBackdrop::Transparent => (2, 0x01000000_u32),
        DwmBackdrop::Solid => (0, 0),
    };

    let mut policy = AccentPolicy {
        accent_state,
        accent_flags: 2,
        gradient_color: grad_color,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttribData {
        attrib: 19,
        pv_data: &mut policy as *mut _ as *mut c_void,
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };
    let _ = unsafe { set_wca(hwnd as *mut c_void, &mut data) };
}

pub fn set_always_on_top(hwnd: isize, topmost: bool) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let insert_after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            hwnd as *mut c_void,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
    }
}

pub fn restore_and_focus(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = ShowWindow(hwnd as *mut c_void, SW_SHOW);
        let _ = ShowWindow(hwnd as *mut c_void, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd as *mut c_void);
    }
}

pub fn hide_window_no_destroy(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    const SW_HIDE: i32 = 0;
    unsafe {
        if IsWindowVisible(hwnd as *mut c_void) != 0 {
            let _ = ShowWindow(hwnd as *mut c_void, SW_HIDE);
        }
    }
}

pub fn show_window_no_activate(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    const SW_SHOWNOACTIVATE: i32 = 4;
    unsafe {
        if IsWindowVisible(hwnd as *mut c_void) == 0 {
            let _ = ShowWindow(hwnd as *mut c_void, SW_SHOWNOACTIVATE);
        }
    }
}

/// Detects the current refresh rate (Hz) of the monitor hosting `hwnd` (falls back to 60 Hz).
pub fn monitor_refresh_hz(hwnd: isize) -> u32 {
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
        MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromWindow,
    };
    unsafe {
        let mon = MonitorFromWindow(hwnd as *mut c_void, MONITOR_DEFAULTTOPRIMARY);
        let mut device_ptr: *const u16 = std::ptr::null();
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        if !mon.is_null() {
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(mon, &mut info.monitorInfo) != 0 {
                device_ptr = info.szDevice.as_ptr();
            }
        }
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(device_ptr, ENUM_CURRENT_SETTINGS, &mut dm) != 0
            && dm.dmDisplayFrequency >= 30
            && dm.dmDisplayFrequency <= 480
        {
            return dm.dmDisplayFrequency;
        }
    }
    60
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        hkey: isize,
        lpsubkey: *const u16,
        uloptions: u32,
        samdesired: u32,
        phkresult: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        hkey: isize,
        lpvaluename: *const u16,
        lpreserved: *mut u32,
        lptype: *mut u32,
        lpdata: *mut u8,
        lpcbdata: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        hkey: isize,
        lpvaluename: *const u16,
        reserved: u32,
        dwtype: u32,
        lpdata: *const u8,
        cbdata: u32,
    ) -> i32;
    fn RegDeleteValueW(hkey: isize, lpvaluename: *const u16) -> i32;
    fn RegCloseKey(hkey: isize) -> i32;
}

const HKEY_CURRENT_USER: isize = -2147483647_i32 as isize;
const HKEY_LOCAL_MACHINE: isize = -2147483646_i32 as isize;
const KEY_READ_REG: u32 = 0x20019;
const KEY_SET_VALUE_REG: u32 = 0x0002;
const REG_SZ_TYPE: u32 = 1;

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_reg_sz(root: isize, subkey: &str, value_name: &str) -> Option<String> {
    let subkey_w = to_wide_z(subkey);
    let value_w = to_wide_z(value_name);
    let mut hkey: isize = 0;
    if unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ_REG, &mut hkey) } != 0 {
        return None;
    }
    let mut ty: u32 = 0;
    let mut bytes: u32 = 0;
    let st = unsafe {
        RegQueryValueExW(
            hkey,
            value_w.as_ptr(),
            std::ptr::null_mut(),
            &mut ty,
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    let result = if st == 0 && (2..=8192).contains(&bytes) && ty == REG_SZ_TYPE {
        let mut buf = vec![0u8; bytes as usize];
        if unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null_mut(),
                &mut ty,
                buf.as_mut_ptr(),
                &mut bytes,
            )
        } == 0
        {
            let u16s: Vec<u16> = buf[..bytes as usize]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&w| w != 0)
                .collect();
            Some(String::from_utf16_lossy(&u16s))
        } else {
            None
        }
    } else {
        None
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

/// Returns a clean Windows version string (e.g. `Windows 11 Build 26100 (24H2)`) via Registry without spawning processes.
pub fn windows_version_string() -> String {
    let subkey = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let product = read_reg_sz(HKEY_LOCAL_MACHINE, subkey, "ProductName")
        .unwrap_or_else(|| "Windows".to_string());
    let build = read_reg_sz(HKEY_LOCAL_MACHINE, subkey, "CurrentBuildNumber").unwrap_or_default();
    let display = read_reg_sz(HKEY_LOCAL_MACHINE, subkey, "DisplayVersion").unwrap_or_default();
    let build_num: u32 = build.parse().unwrap_or(0);
    let fixed_product = if build_num >= 22000 && product.contains("Windows 10") {
        product.replace("Windows 10", "Windows 11")
    } else {
        product
    };
    if !build.is_empty() && !display.is_empty() {
        format!("{fixed_product} {display} (Build {build})")
    } else if !build.is_empty() {
        format!("{fixed_product} (Build {build})")
    } else {
        fixed_product
    }
}

/// Checks whether Rustsound is configured to autostart with Windows (`HKCU\...\Run`) via native Win32 Registry API (zero `reg.exe` spawn!).
pub fn is_windows_autostart_enabled() -> bool {
    read_reg_sz(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        "Rustsound",
    )
    .is_some()
}

/// Enables or disables autostart with Windows (optionally starting minimized to tray) via native Win32 Registry API.
pub fn set_windows_autostart(enabled: bool, start_minimized: bool) -> anyhow::Result<()> {
    let subkey_w = to_wide_z(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_w = to_wide_z("Rustsound");
    let mut hkey: isize = 0;
    let open_rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_SET_VALUE_REG,
            &mut hkey,
        )
    };
    if open_rc != 0 {
        anyhow::bail!("RegOpenKeyExW failed with code {open_rc}");
    }
    let res = if enabled {
        let exe = std::env::current_exe()?;
        let cmd = if start_minimized {
            format!("\"{}\" --minimized", exe.display())
        } else {
            format!("\"{}\"", exe.display())
        };
        let wide = to_wide_z(&cmd);
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                value_w.as_ptr(),
                0,
                REG_SZ_TYPE,
                wide.as_ptr().cast(),
                (wide.len() * 2) as u32,
            )
        };
        if rc != 0 {
            Err(anyhow::anyhow!("RegSetValueExW failed with code {rc}"))
        } else {
            Ok(())
        }
    } else {
        let _ = unsafe { RegDeleteValueW(hkey, value_w.as_ptr()) };
        Ok(())
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    res
}

#[repr(C)]
struct ITaskbarList3Vtbl {
    _qi: *const c_void,
    _add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    hr_init: unsafe extern "system" fn(*mut c_void) -> i32,
    // AddTab (4), DeleteTab (5), ActivateTab (6), SetActiveAlt (7), MarkFullscreenWindow (8)
    _pad_list: [*const c_void; 5],
    set_progress_value: unsafe extern "system" fn(*mut c_void, *mut c_void, u64, u64) -> i32,
    set_progress_state: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> i32,
    // RegisterTab (11), UnregisterTab (12), SetTabOrder (13), SetTabActive (14)
    _pad2: [*const c_void; 4],
    thumb_bar_add_buttons:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *const ThumbButton) -> i32,
    thumb_bar_update_buttons:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *const ThumbButton) -> i32,
}

#[repr(C)]
struct ITaskbarList3Raw {
    vtbl: *const ITaskbarList3Vtbl,
}

/// Updates Windows Taskbar progress bar AND thumbnail media buttons (`ITaskbarList3`).
/// Caches the COM `ITaskbarList3` interface and balances `CoInitializeEx`/`CoUninitialize`.
pub struct TaskbarProgress {
    hwnd: isize,
    last_bucket: i32,
    last_playing: Option<bool>,
    buttons_added: bool,
    init_attempted: bool,
    com_inited: bool,
    taskbar_ptr: *mut c_void,
}

impl TaskbarProgress {
    pub fn new(hwnd: isize) -> Self {
        Self {
            hwnd,
            last_bucket: -1,
            last_playing: None,
            buttons_added: false,
            init_attempted: false,
            com_inited: false,
            taskbar_ptr: std::ptr::null_mut(),
        }
    }

    fn ensure_taskbar_interface(&mut self) -> *mut c_void {
        if self.init_attempted {
            return self.taskbar_ptr;
        }
        self.init_attempted = true;

        use windows::Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        };
        use windows::core::GUID;

        const CLSID_TASKBAR_LIST: GUID = GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
        const IID_ITASKBAR_LIST3: GUID = GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if hr.is_ok() {
                self.com_inited = true;
            }
            let obj: windows::core::Result<windows::core::IUnknown> =
                CoCreateInstance(&CLSID_TASKBAR_LIST, None, CLSCTX_INPROC_SERVER);
            let Ok(unk) = obj else {
                return std::ptr::null_mut();
            };
            let mut raw_ptr: *mut c_void = std::ptr::null_mut();
            let qi_hr = (windows::core::Interface::vtable(&unk).QueryInterface)(
                windows::core::Interface::as_raw(&unk),
                &IID_ITASKBAR_LIST3,
                &mut raw_ptr,
            );
            if qi_hr.is_err() || raw_ptr.is_null() {
                return std::ptr::null_mut();
            }
            let tbl = raw_ptr as *mut ITaskbarList3Raw;
            let vtbl = &*(*tbl).vtbl;
            if (vtbl.hr_init)(raw_ptr) < 0 {
                let _ = (vtbl.release)(raw_ptr);
                return std::ptr::null_mut();
            }
            self.taskbar_ptr = raw_ptr;
            raw_ptr
        }
    }

    pub fn update(&mut self, playing: bool, progress_0_to_1: f32, active_track: bool) {
        if self.hwnd == 0 {
            return;
        }
        let bucket = if !active_track {
            -2
        } else {
            (progress_0_to_1.clamp(0.0, 1.0) * 100.0).round() as i32
        };
        let state_changed = self.last_playing != Some(playing);
        if bucket == self.last_bucket && !state_changed && self.buttons_added {
            return;
        }
        let raw_ptr = self.ensure_taskbar_interface();
        if raw_ptr.is_null() {
            return;
        }
        self.last_bucket = bucket;
        self.last_playing = Some(playing);
        let init_btns = !self.buttons_added;
        if init_btns {
            self.buttons_added = true;
        }
        update_win32_taskbar_progress(
            raw_ptr,
            self.hwnd,
            active_track,
            playing,
            bucket.max(0) as u64,
            init_btns,
            state_changed,
        );
    }
}

impl Drop for TaskbarProgress {
    fn drop(&mut self) {
        unsafe {
            if !self.taskbar_ptr.is_null() {
                let tbl = self.taskbar_ptr as *mut ITaskbarList3Raw;
                let vtbl = &*(*tbl).vtbl;
                let _ = (vtbl.release)(self.taskbar_ptr);
                self.taskbar_ptr = std::ptr::null_mut();
            }
            if self.com_inited {
                windows::Win32::System::Com::CoUninitialize();
                self.com_inited = false;
            }
        }
    }
}

#[repr(C)]
struct ThumbButton {
    dw_mask: u32,
    i_id: u32,
    i_bitmap: u32,
    h_icon: *mut c_void,
    sz_tip: [u16; 260],
    dw_flags: u32,
}

fn make_thumb_btn(id: u32, tip: &str) -> ThumbButton {
    const THB_TOOLTIP: u32 = 0x0000_0004;
    const THB_FLAGS: u32 = 0x0000_0008;
    const THBF_ENABLED: u32 = 0x0000_0000;
    let mut sz_tip = [0u16; 260];
    for (dst, ch) in sz_tip.iter_mut().zip(tip.encode_utf16().take(259)) {
        *dst = ch;
    }
    ThumbButton {
        dw_mask: THB_TOOLTIP | THB_FLAGS,
        i_id: id,
        i_bitmap: 0,
        h_icon: std::ptr::null_mut(),
        sz_tip,
        dw_flags: THBF_ENABLED,
    }
}

fn update_win32_taskbar_progress(
    raw_ptr: *mut c_void,
    hwnd: isize,
    active: bool,
    playing: bool,
    pct: u64,
    add_buttons: bool,
    update_buttons: bool,
) {
    unsafe {
        let tbl = raw_ptr as *mut ITaskbarList3Raw;
        let vtbl = &*(*tbl).vtbl;
        let hw = hwnd as *mut c_void;
        if !active {
            let _ = (vtbl.set_progress_state)(raw_ptr, hw, 0);
        } else {
            let state = if playing { 2 } else { 8 };
            let _ = (vtbl.set_progress_state)(raw_ptr, hw, state);
            let _ = (vtbl.set_progress_value)(raw_ptr, hw, pct, 100);
        }
        if add_buttons || update_buttons {
            let btns = [
                make_thumb_btn(101, "⏮ Предыдущий трек"),
                make_thumb_btn(
                    102,
                    if playing {
                        "⏸ Пауза"
                    } else {
                        "▶ Воспроизвести"
                    },
                ),
                make_thumb_btn(103, "⏭ Следующий трек"),
            ];
            if add_buttons {
                let _ = (vtbl.thumb_bar_add_buttons)(raw_ptr, hw, btns.len() as u32, btns.as_ptr());
            } else {
                let _ =
                    (vtbl.thumb_bar_update_buttons)(raw_ptr, hw, btns.len() as u32, btns.as_ptr());
            }
        }
    }
}

/// Copies an RGBA image (`image::RgbaImage`) straight to the Windows Clipboard (`CF_DIB`)
/// so users can immediately press `Ctrl+V` in Telegram / Discord!
pub fn copy_rgba_image_to_clipboard(img: &image::RgbaImage) -> anyhow::Result<()> {
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(uformat: u32, hmem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }

    const CF_DIB: u32 = 8;
    let (w, h) = img.dimensions();
    let row_bytes = (w as usize) * 4;
    let header_size = 40usize; // BITMAPINFOHEADER
    let total_size = header_size + row_bytes * (h as usize);

    let mut dib = Vec::with_capacity(total_size);
    dib.extend_from_slice(&(header_size as u32).to_le_bytes()); // biSize
    dib.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(h as i32).to_le_bytes()); // biHeight (bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount (BGRA)
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&((row_bytes * h as usize) as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    // Bottom-up BGRA scanlines
    for y in (0..h).rev() {
        for x in 0..w {
            let p = img.get_pixel(x, y);
            dib.push(p[2]); // B
            dib.push(p[1]); // G
            dib.push(p[0]); // R
            dib.push(p[3]); // A
        }
    }

    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            anyhow::bail!("Не удалось открыть буфер обмена Windows");
        }
        let _ = EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, dib.len());
        if hmem.is_null() {
            let _ = CloseClipboard();
            anyhow::bail!("GlobalAlloc failed");
        }
        let dst = GlobalLock(hmem) as *mut u8;
        if !dst.is_null() {
            std::ptr::copy_nonoverlapping(dib.as_ptr(), dst, dib.len());
            let _ = GlobalUnlock(hmem);
        }
        let res = SetClipboardData(CF_DIB, hmem);
        let _ = CloseClipboard();
        if res.is_null() {
            anyhow::bail!("SetClipboardData failed");
        }
    }
    Ok(())
}

/// Finds a top-level Win32 window handle by exact window title.
pub fn find_hwnd_by_title(title: &str) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
    let mut pid = 0;
    if !hwnd.is_null() {
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    }
    if pid == std::process::id() { hwnd as isize } else { 0 }
}

/// Applies true Desktop Widget Win32 window styles:
/// - `pin_to_desktop`: keeps widget behind normal windows (`HWND_BOTTOM` + `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`)
///   so it sits on the wallpaper instead of floating over browsers/games.
/// - `click_through`: Ghost mode (`WS_EX_TRANSPARENT | WS_EX_LAYERED` applied AFTER
///   `enable_transparent_rounded_viewport` + `WM_NCHITTEST -> HTTRANSPARENT`) so cross-process
///   clicks pass straight through (`WindowFromPoint` skips the widget) while keeping crisp
///   DX12 DirectComposition rounded corners (unlike winit's `with_mouse_passthrough(true)` at creation).
pub fn apply_desktop_widget_style(
    hwnd: isize,
    pin_to_desktop: bool,
    always_on_top: bool,
    click_through: bool,
) {
    if hwnd == 0 {
        return;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowLongPtrW(hwnd: *mut c_void, nindex: i32) -> isize;
    }
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TRANSPARENT: isize = 0x0000_0020;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_APPWINDOW: isize = 0x0004_0000;
    const WS_EX_LAYERED: isize = 0x0008_0000;
    const WS_EX_NOACTIVATE: isize = 0x0800_0000;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const HWND_BOTTOM: *mut c_void = std::ptr::dangling_mut::<c_void>();

    TOOL_HWNDS
        .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
        .lock()
        .insert(hwnd);
    {
        let ghosts = GHOST_WIDGET_HWNDS.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
        let mut g = ghosts.lock();
        if click_through {
            g.insert(hwnd);
        } else {
            g.remove(&hwnd);
        }
    }

    unsafe {
        let h = hwnd as *mut c_void;
        let _ = install_frameless_nc_subclass(hwnd);
        let orig_ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let mut ex = orig_ex;
        ex |= WS_EX_TOOLWINDOW;
        ex &= !WS_EX_APPWINDOW;
        if pin_to_desktop {
            ex |= WS_EX_NOACTIVATE;
        } else {
            ex &= !WS_EX_NOACTIVATE;
        }
        if click_through {
            // Applied strictly AFTER `enable_transparent_rounded_viewport` so DX12 DirectComposition
            // keeps transparent rounded corners while Windows skips the widget in cross-process
            // WindowFromPoint / mouse hit-testing.
            ex |= WS_EX_TRANSPARENT | WS_EX_LAYERED;
        } else {
            // Strip WS_EX_LAYERED too when Ghost Mode is turned off so DX12 DirectComposition
            // surfaces never stall invisible/black on drivers that dislike stale layered flags.
            ex &= !(WS_EX_TRANSPARENT | WS_EX_LAYERED);
        }
        let style_changed = ex != orig_ex;
        let z_order = if pin_to_desktop {
            HWND_BOTTOM
        } else if always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        if style_changed {
            // Windows only updates taskbar & taskbar-preview membership when toggling
            // WS_EX_TOOLWINDOW / WS_EX_APPWINDOW on a hidden window and applying SWP_FRAMECHANGED
            // before showing the window again.
            let taskbar_style_changed =
                (orig_ex & WS_EX_TOOLWINDOW) == 0 || (orig_ex & WS_EX_APPWINDOW) != 0;
            let was_visible = IsWindowVisible(h) != 0;
            if taskbar_style_changed && was_visible {
                ShowWindow(h, SW_HIDE);
            }
            let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, ex);
            let _ = SetWindowPos(
                h,
                z_order,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            if taskbar_style_changed && was_visible {
                ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        } else {
            let _ = SetWindowPos(
                h,
                z_order,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    remove_from_taskbar_com(hwnd);
}

/// Ensures secondary transparent egui viewports (Detached Capsule / Desktop Widgets) have true
/// per-pixel alpha transparency and rounded corners on Windows 10/11 DX12 (eliminates black/white corners
/// and native non-client close button artifacts!).
pub fn enable_transparent_rounded_viewport(hwnd: isize) {
    enable_transparent_rounded_viewport_with_owner(hwnd, None);
}

/// Same as [`enable_transparent_rounded_viewport`], while also setting `owner` in a single
/// `configure_tool_window_no_taskbar` pass (avoiding redundant COM `ITaskbarList` calls).
pub fn enable_transparent_rounded_viewport_with_owner(hwnd: isize, owner: Option<isize>) {
    if hwnd == 0 {
        return;
    }
    let styled_set =
        STYLED_TRANSPARENT_HWNDS.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
    let already_styled = styled_set.lock().contains(&hwnd);
    if already_styled {
        if owner.is_some() {
            configure_tool_window_no_taskbar(hwnd, owner);
        }
        return;
    }
    const GWL_STYLE: i32 = -16;
    const WS_CAPTION: isize = 0x00C0_0000;
    const WS_THICKFRAME: isize = 0x0004_0000;
    const WS_SYSMENU: isize = 0x0008_0000;
    const SWP_NOACTIVATE: u32 = 0x0010;
    unsafe {
        let h = hwnd as *mut c_void;
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        let clean = style & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU);
        let style_changed = clean != style;
        if style_changed {
            let _ = SetWindowLongPtrW(h, GWL_STYLE, clean);
        }
        suppress_native_nonclient_caption(hwnd);
        let subclass_installed = install_frameless_nc_subclass(hwnd);

        let border_none: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_BORDER_COLOR,
            &border_none as *const _ as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let no_round: i32 = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &no_round as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(h, &margins);
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const c_void,
            4,
        );
        let sbt: i32 = DWMSBT_DISABLE;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &sbt as *const _ as *const c_void,
            4,
        );
        if style_changed || subclass_installed {
            let _ = SetWindowPos(
                h,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
    configure_tool_window_no_taskbar(hwnd, owner);
    styled_set.lock().insert(hwnd);
}

/// Returns current process working-set memory usage in megabytes (for live Performance HUD).
pub fn has_memory_pressure() -> bool {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut status) != 0 })
        && (status.dwMemoryLoad >= 90 || status.ullAvailPhys < 512 * 1024 * 1024)
}

#[derive(Clone, Copy)]
pub struct ProcessMemory {
    pub mib: f64,
    pub private: bool,
}

pub fn get_process_memory(pid: Option<u32>) -> Option<ProcessMemory> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    };

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
        private_working_set_size: usize,
        shared_commit_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32QueryWorkingSet(process: *mut c_void, buffer: *mut c_void, bytes: u32) -> i32;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            size: u32,
        ) -> i32;
    }
    let handle = unsafe {
        match pid {
            Some(pid) => OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid),
            None => GetCurrentProcess(),
        }
    };
    if handle.is_null() {
        return None;
    }
    let mut counters = ProcessMemoryCounters::default();
    let size = std::mem::size_of_val(&counters) as u32;
    counters.cb = size;
    let as_mib = |bytes| bytes as f64 / (1024.0 * 1024.0);
    let result = if unsafe { K32GetProcessMemoryInfo(handle, &mut counters, size) != 0 }
        && counters.private_working_set_size != 0
    {
        Some(ProcessMemory { mib: as_mib(counters.private_working_set_size), private: true })
    } else {
        let base_size = std::mem::offset_of!(ProcessMemoryCounters, private_usage) as u32;
        counters.cb = base_size;
        if unsafe { K32GetProcessMemoryInfo(handle, &mut counters, base_size) } == 0 {
            None
        } else {
            // Older Windows expose the private pages through PSAPI_WORKING_SET_BLOCK.
            use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
            let mut info = SYSTEM_INFO::default();
            unsafe { GetSystemInfo(&mut info) };
            let page_size = info.dwPageSize.max(1) as usize;
            let pages = counters.working_set_size / page_size;
            let mut entries = vec![0usize; pages.saturating_add(1024).min(1_048_576)];
            let byte_len = (entries.len() * std::mem::size_of::<usize>()) as u32;
            if unsafe { K32QueryWorkingSet(handle, entries.as_mut_ptr().cast(), byte_len) } != 0
                && entries[0] < entries.len()
            {
                const SHAREABLE_PAGE: usize = 1 << 8;
                let private_pages = entries[1..1 + entries[0]].iter()
                    .filter(|&&page| page & SHAREABLE_PAGE == 0).count();
                Some(ProcessMemory { mib: as_mib(private_pages * page_size), private: true })
            } else {
                Some(ProcessMemory { mib: as_mib(counters.working_set_size), private: false })
            }
        }
    };
    if pid.is_some() {
        unsafe { CloseHandle(handle) };
    }
    result
}

/// Returns `true` when running on laptop battery power (AC disconnected).
pub fn is_on_battery() -> bool {
    #[repr(C)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(lp_status: *mut SystemPowerStatus) -> i32;
    }
    let mut sps: SystemPowerStatus = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut sps) } != 0 {
        sps.ac_line_status == 0 && sps.battery_flag != 255 && sps.battery_flag & 128 == 0
    } else {
        false
    }
}

/// Whether Windows allows client-area animations.
pub fn window_animations_enabled() -> bool {
    let mut enabled: i32 = 1;
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
            0x1042, 0, (&mut enabled as *mut i32).cast(), 0,
        );
    }
    enabled != 0
}

/// Returns `true` when the OS foreground window belongs to this Rustsound process
/// (either the main window or an attached secondary viewport like `Rustsound Player`).
pub fn is_foreground_process_window() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let mut fg_pid: u32 = 0;
        let _ = GetWindowThreadProcessId(fg, &mut fg_pid);
        fg_pid != 0 && fg_pid == GetCurrentProcessId()
    }
}

/// Asks Windows once to reclaim cold resident pages after releasing a heavy transient decoder
/// (e.g. Media Foundation video shutdown or huge wallpaper switch).
pub fn trim_working_set_once() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::{LinkedPlayerWindow, point_inside_rounded_rect};
    use crate::layout::LinkedCapsuleSide;

    #[test]
    fn linked_player_positions_outside_all_four_sides_in_windowed_mode() {
        let work_area = [0, 0, 1920, 1040]; // 40px taskbar at bottom
        let parent = [460, 200, 1000, 640]; // centered with room on all 4 sides

        let bottom = LinkedPlayerWindow {
            child: 0,
            side: LinkedCapsuleSide::Bottom,
            size: [900.0, 62.0],
            offset: [0.0, 0.0],
            pixels_per_point: 1.0,
        };
        assert_eq!(
            bottom.compute_screen_position(parent, work_area),
            [510, 848] // 200 + 640 + 8
        );

        let top = LinkedPlayerWindow {
            side: LinkedCapsuleSide::Top,
            ..bottom
        };
        assert_eq!(
            top.compute_screen_position(parent, work_area),
            [510, 130] // 200 - 62 - 8
        );

        let left = LinkedPlayerWindow {
            side: LinkedCapsuleSide::Left,
            size: [196.0, 480.0],
            ..bottom
        };
        assert_eq!(
            left.compute_screen_position(parent, work_area),
            [256, 280] // 460 - 196 - 8, 200 + (640 - 480)/2
        );

        let right = LinkedPlayerWindow {
            side: LinkedCapsuleSide::Right,
            ..left
        };
        assert_eq!(
            right.compute_screen_position(parent, work_area),
            [1468, 280] // 460 + 1000 + 8
        );
    }

    #[test]
    fn linked_player_tucks_inside_edges_when_maximized_without_overlapping_taskbar() {
        let work_area = [0, 0, 1920, 1040];
        let maximized_parent = [0, 0, 1920, 1040];

        let bottom = LinkedPlayerWindow {
            child: 0,
            side: LinkedCapsuleSide::Bottom,
            size: [1100.0, 62.0],
            offset: [0.0, 0.0],
            pixels_per_point: 1.0,
        };
        let [bx, by] = bottom.compute_screen_position(maximized_parent, work_area);
        assert_eq!(bx, 410);
        assert_eq!(by, 1040 - 62 - 10); // tucked 10px inside bottom, above taskbar!
        assert!(by + 62 <= work_area[3]);

        let top = LinkedPlayerWindow {
            side: LinkedCapsuleSide::Top,
            ..bottom
        };
        let [tx, ty] = top.compute_screen_position(maximized_parent, work_area);
        assert_eq!(tx, 410);
        assert_eq!(ty, 42); // tucked below 42px custom titlebar

        let left = LinkedPlayerWindow {
            side: LinkedCapsuleSide::Left,
            size: [196.0, 520.0],
            ..bottom
        };
        let [lx, ly] = left.compute_screen_position(maximized_parent, work_area);
        assert_eq!(lx, 10);
        assert_eq!(ly, 260);

        let right = LinkedPlayerWindow {
            side: LinkedCapsuleSide::Right,
            ..left
        };
        let [rx, ry] = right.compute_screen_position(maximized_parent, work_area);
        assert_eq!(rx, 1920 - 196 - 10);
        assert_eq!(ry, 260);
    }

    #[test]
    fn linked_capsule_hit_test_passes_through_transparent_corners() {
        // Horizontal pill capsule: 800x62, inset 1.5, radius 29.0
        let (l, t, r, b, rad) = (1.5_f32, 1.5_f32, 798.5_f32, 60.5_f32, 29.0_f32);
        // Outer corners are transparent -> outside rounded rect -> HTTRANSPARENT
        assert!(!point_inside_rounded_rect(0.0, 0.0, l, t, r, b, rad));
        assert!(!point_inside_rounded_rect(5.0, 5.0, l, t, r, b, rad));
        assert!(!point_inside_rounded_rect(796.0, 4.0, l, t, r, b, rad));
        assert!(!point_inside_rounded_rect(4.0, 58.0, l, t, r, b, rad));
        assert!(!point_inside_rounded_rect(796.0, 58.0, l, t, r, b, rad));
        // Center and inner rounded edges are interactive -> inside rounded rect
        assert!(point_inside_rounded_rect(400.0, 31.0, l, t, r, b, rad));
        assert!(point_inside_rounded_rect(30.5, 31.0, l, t, r, b, rad));
        assert!(point_inside_rounded_rect(20.0, 20.0, l, t, r, b, rad));

        // Vertical capsule: 196x480, inset 1.5, radius 22.0
        let (vl, vt, vr, vb, vrad) = (1.5_f32, 1.5_f32, 194.5_f32, 478.5_f32, 22.0_f32);
        assert!(!point_inside_rounded_rect(2.0, 2.0, vl, vt, vr, vb, vrad));
        assert!(!point_inside_rounded_rect(193.0, 477.0, vl, vt, vr, vb, vrad));
        assert!(point_inside_rounded_rect(98.0, 240.0, vl, vt, vr, vb, vrad));
        assert!(point_inside_rounded_rect(24.0, 24.0, vl, vt, vr, vb, vrad));
    }

    #[test]
    fn linked_player_snapshot_drops_mutex_before_nested_wndproc_sync() {
        let player = LinkedPlayerWindow {
            child: 0x2002,
            side: LinkedCapsuleSide::Bottom,
            size: [800.0, 62.0],
            offset: [0.0, 0.0],
            pixels_per_point: 1.0,
        };
        *super::LINKED_PLAYER.lock() = Some((0x1001, player));
        if let Some((owner, _)) = super::linked_player_snapshot()
            && owner == 0x1001
        {
            // Must NOT deadlock when nested Win32 callbacks (WM_SIZE -> sync_linked_player_now)
            // re-acquire LINKED_PLAYER on the same thread.
            assert!(super::LINKED_PLAYER.try_lock().is_some());
        } else {
            panic!("expected bound linked player");
        }
        super::unbind_linked_player(0x1001);
        assert!(super::linked_player_snapshot().is_none());
    }

    #[test]
    fn support_url_allowlist_accepts_only_clean_yoomoney_recipient() {
        assert!(super::is_allowed_support_url(
            "https://yoomoney.ru/to/4100119625191730"
        ));
        assert!(!super::is_allowed_support_url(
            "http://yoomoney.ru/to/4100119625191730"
        ));
        assert!(!super::is_allowed_support_url("https://yoomoney.ru/to/"));
        assert!(!super::is_allowed_support_url(
            "https://yoomoney.ru/to/4100119625191730?x=1"
        ));
        assert!(!super::is_allowed_support_url(
            "https://evil.example/to/4100119625191730"
        ));
        assert!(!super::is_allowed_support_url(
            "https://yoomoney.ru.evil/to/4100119625191730"
        ));
    }

    #[test]
    fn community_url_allowlist_accepts_only_rustsound_telegram() {
        assert!(super::is_allowed_community_url("https://t.me/rustsound"));
        assert!(!super::is_allowed_community_url("http://t.me/rustsound"));
        assert!(!super::is_allowed_community_url("https://t.me/rustsound/1"));
        assert!(!super::is_allowed_community_url("https://t.me/other"));
        assert!(!super::is_allowed_community_url(
            "https://t.me/rustsound?start=evil"
        ));
        assert!(!super::is_allowed_community_url("https://t.me.evil/rustsound"));
    }

    #[test]
    fn clean_background_reset_and_widget_reset_clear_stuck_state() {
        let mut layout = crate::layout::GlassLayoutState::default();
        let mut studio = crate::theme::CustomStudioConfig::preset_liquid_quartz();
        studio.custom_wallpaper = Some("C:\\tmp\\stuck.gif".into());
        studio.widgets.show_ambient_glow = true;
        layout.sync_background_mode_for_backdrop(studio.dwm_backdrop);
        assert_eq!(
            layout.background_mode,
            crate::layout::GlassBackgroundMode::AcrylicGlass
        );

        layout.reset_to_clean_background(&mut studio);
        assert!(studio.custom_wallpaper.is_none());
        assert!(!studio.widgets.show_ambient_glow);
        assert_eq!(studio.dwm_backdrop, crate::theme::DwmBackdrop::Solid);
        assert_eq!(
            layout.background_mode,
            crate::layout::GlassBackgroundMode::Wallpaper
        );

        let mut widgets = crate::widgets_desktop::DesktopWidgetsState::default();
        widgets.now_playing.enabled = true;
        widgets.now_playing.pos = [-32000.0, 9999.0];
        widgets.lyrics.enabled = true;
        widgets.disable_all();
        assert!(!widgets.any_enabled());
        widgets.reset_positions();
        assert_eq!(widgets.now_playing.pos, [40.0, 40.0]);
    }
}
