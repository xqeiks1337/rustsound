use parking_lot::Mutex;
use rc_ui_core::{TrayCommand, TrayMenuSnapshot, UiWakeSlot, wake_ui};
use std::ffi::c_void;
use std::sync::{OnceLock, mpsc::Sender};

#[cfg(not(has_tray_fonts))]
const ONEST_REGULAR_TTF: &[u8] = &[];
#[cfg(has_tray_fonts)]
const ONEST_REGULAR_TTF: &[u8] = include_bytes!("../../rc-ui/assets/fonts/Onest-Regular.ttf");
#[cfg(not(has_tray_fonts))]
const ONEST_SEMIBOLD_TTF: &[u8] = &[];
#[cfg(has_tray_fonts)]
const ONEST_SEMIBOLD_TTF: &[u8] = include_bytes!("../../rc-ui/assets/fonts/Onest-SemiBold.ttf");
const LOGO_HD_PNG: &[u8] = include_bytes!("../../rc-ui/assets/logo_hd.png");

static ONEST_REGISTERED: OnceLock<bool> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Prev,
    PlayPause,
    Next,
    Open,
    Like,
    Mini,
    Quit,
}

#[derive(Clone)]
struct MenuItem {
    kind: ItemKind,
    cmd: TrayCommand,
    rect: [i32; 4], // [left, top, right, bottom] inside layered bitmap
    label: String,
    is_danger: bool,
}

struct PopupState {
    scale: f32,
    win_w: i32,
    win_h: i32,
    pad_shadow: i32,
    card_rect: [i32; 4],
    header_rect: [i32; 4],
    now_playing_rect: [i32; 4],
    sep_ys: Vec<i32>,
    items: Vec<MenuItem>,
    snapshot: TrayMenuSnapshot,
    hovered: Option<usize>,
    chosen: Option<TrayCommand>,
    closed: bool,
    opened_at: Option<std::time::Instant>,
    pixels: Option<std::sync::Arc<[u8]>>,
}

static POPUP_STATE: Mutex<Option<PopupState>> = Mutex::new(None);

/// Enables Windows 10/11 dark mode for system menus via uxtheme.dll ordinals 135 & 136 (cached once).
pub fn enable_win_dark_menus() {
    static APPLIED: OnceLock<()> = OnceLock::new();
    APPLIED.get_or_init(|| {
        use windows_sys::Win32::Foundation::FreeLibrary;
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        unsafe {
            let dll: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
            let hmod = LoadLibraryW(dll.as_ptr());
            if hmod.is_null() {
                return;
            }
            if let Some(f) = GetProcAddress(hmod, 135usize as *const u8) {
                let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                let _ = set_mode(1);
            }
            if let Some(f) = GetProcAddress(hmod, 136usize as *const u8) {
                let flush: unsafe extern "system" fn() = std::mem::transmute(f);
                flush();
            }
            let _ = FreeLibrary(hmod);
        }
    });
}

fn ensure_onest_loaded() -> bool {
    *ONEST_REGISTERED.get_or_init(|| {
        if !cfg!(has_tray_fonts) { return false; }
        #[link(name = "gdi32")]
        unsafe extern "system" {
            fn AddFontMemResourceEx(
                pfileview: *const c_void,
                cjsize: u32,
                pvresrved: *mut c_void,
                pnumfonts: *mut u32,
            ) -> *mut c_void;
        }
        let mut c1 = 0u32;
        let mut c2 = 0u32;
        unsafe {
            let h1 = AddFontMemResourceEx(
                ONEST_REGULAR_TTF.as_ptr().cast(),
                ONEST_REGULAR_TTF.len() as u32,
                std::ptr::null_mut(),
                &mut c1,
            );
            let h2 = AddFontMemResourceEx(
                ONEST_SEMIBOLD_TTF.as_ptr().cast(),
                ONEST_SEMIBOLD_TTF.len() as u32,
                std::ptr::null_mut(),
                &mut c2,
            );
            !h1.is_null() && !h2.is_null()
        }
    })
}

fn hit_item(items: &[MenuItem], lparam: isize) -> Option<usize> {
    let x = lparam as i16 as i32;
    let y = (lparam >> 16) as i16 as i32;
    items.iter().position(|it| {
        x >= it.rect[0] && x < it.rect[2] && y >= it.rect[1] && y < it.rect[3]
    })
}

/// Shows a crisp per-pixel anti-aliased dark-glass tray popup (`WS_EX_LAYERED` + `UpdateLayeredWindow`)
/// using embedded `Onest` typography, soft drop shadow, live track status, and supersampled icons.
pub fn show_dark_tray_menu(
    tx: &Sender<TrayCommand>,
    wake_slot: &UiWakeSlot,
    snapshot: TrayMenuSnapshot,
) {
    use windows_sys::Win32::Foundation::{HWND, POINT};
    use windows_sys::Win32::Graphics::Gdi::{
        GetDC, GetDeviceCaps, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
        MonitorFromPoint, ReleaseDC,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
        GetSystemMetrics, IDC_ARROW, LoadCursorW, MSG, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN,
        SW_SHOW, SetForegroundWindow, ShowWindow, TranslateMessage, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    let _ = ensure_onest_loaded();

    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut pt);
        let handle = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let dpi = monitor_dpi(handle).unwrap_or_else(|| {
            let screen_dc = GetDC(std::ptr::null_mut());
            let dpi = GetDeviceCaps(screen_dc, 90).max(96) as u32;
            let _ = ReleaseDC(std::ptr::null_mut(), screen_dc);
            dpi
        }) as f32;
        let scale = dpi / 96.0;
        let px = |v: f32| (v * scale).round() as i32;

        let pad_shadow = px(8.0);
        let card_w = px(304.0);
        let inner_pad = px(12.0);
        let cx0 = pad_shadow;
        let cx1 = cx0 + card_w;

        let mut y = pad_shadow + px(10.0);
        let header_h = px(32.0);
        let header_rect = [cx0 + inner_pad, y, cx1 - inner_pad, y + header_h];
        y += header_h + px(6.0);

        let now_h = if snapshot.track_title.is_some() {
            px(46.0)
        } else {
            px(24.0)
        };
        let now_playing_rect = [cx0 + inner_pad, y, cx1 - inner_pad, y + now_h];
        y += now_h + px(8.0);

        // 3 crisp icon-only transport buttons (Prev / Play-Pause / Next)
        let trans_h = px(36.0);
        let gap = px(8.0);
        let trans_total_w = card_w - 2 * inner_pad;
        let side_w = (trans_total_w - 2 * gap) * 30 / 100;
        let mid_w = trans_total_w - 2 * gap - 2 * side_w;
        let tx0 = cx0 + inner_pad;
        let mut items = Vec::with_capacity(7);
        items.push(MenuItem {
            kind: ItemKind::Prev,
            cmd: TrayCommand::PrevTrack,
            rect: [tx0, y, tx0 + side_w, y + trans_h],
            label: String::new(),
            is_danger: false,
        });
        items.push(MenuItem {
            kind: ItemKind::PlayPause,
            cmd: TrayCommand::TogglePlayPause,
            rect: [tx0 + side_w + gap, y, tx0 + side_w + gap + mid_w, y + trans_h],
            label: String::new(),
            is_danger: false,
        });
        items.push(MenuItem {
            kind: ItemKind::Next,
            cmd: TrayCommand::NextTrack,
            rect: [tx0 + side_w + gap + mid_w + gap, y, cx1 - inner_pad, y + trans_h],
            label: String::new(),
            is_danger: false,
        });
        y += trans_h + px(10.0);

        let mut sep_ys = Vec::new();
        sep_ys.push(y);
        y += px(8.0);

        let ru = snapshot.is_russian;
        let row_h = px(34.0);
        let row_gap = px(2.0);
        let row_x0 = cx0 + px(8.0);
        let row_x1 = cx1 - px(8.0);

        let like_label = if snapshot.is_liked {
            if ru { "Убрать лайк" } else { "Remove like" }
        } else if ru {
            "Лайк треку"
        } else {
            "Like track"
        };
        let action_rows = [
            (
                ItemKind::Open,
                TrayCommand::ShowWindow,
                if ru { "Открыть приложение" } else { "Open Rustsound" },
                false,
            ),
            (ItemKind::Like, TrayCommand::LikeCurrentTrack, like_label, false),
            (
                ItemKind::Mini,
                TrayCommand::ToggleMiniPlayer,
                if ru {
                    "Мини-плеер поверх окон"
                } else {
                    "Mini-player always on top"
                },
                false,
            ),
        ];
        for (kind, cmd, label, is_danger) in action_rows {
            items.push(MenuItem {
                kind,
                cmd,
                rect: [row_x0, y, row_x1, y + row_h],
                label: label.to_string(),
                is_danger,
            });
            y += row_h + row_gap;
        }

        y += px(4.0);
        sep_ys.push(y);
        y += px(7.0);

        items.push(MenuItem {
            kind: ItemKind::Quit,
            cmd: TrayCommand::Quit,
            rect: [row_x0, y, row_x1, y + row_h],
            label: if ru { "Выход" } else { "Quit" }.to_string(),
            is_danger: true,
        });
        y += row_h + px(10.0);

        let card_rect = [cx0, pad_shadow, cx1, y];
        let win_w = card_w + 2 * pad_shadow;
        let win_h = y + pad_shadow;

        let mut monitor: MONITORINFO = std::mem::zeroed();
        monitor.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let work = if !handle.is_null() && GetMonitorInfoW(handle, &mut monitor) != 0 {
            monitor.rcWork
        } else {
            windows_sys::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        };
        let margin = px(8.0);
        let card_h = card_rect[3] - card_rect[1];
        let min_x = work.left + margin - pad_shadow;
        let max_x = (work.right - card_w - margin - pad_shadow).max(min_x);
        let min_y = work.top + margin - pad_shadow;
        let max_y = (work.bottom - card_h - margin - pad_shadow).max(min_y);
        let wx = (pt.x - card_w / 2 - pad_shadow).clamp(min_x, max_x);
        let above = pt.y - card_h - margin - pad_shadow;
        let wy = (if above >= min_y {
            above
        } else {
            pt.y + margin - pad_shadow
        })
        .clamp(min_y, max_y);

        *POPUP_STATE.lock() = Some(PopupState {
            scale,
            win_w,
            win_h,
            pad_shadow,
            card_rect,
            header_rect,
            now_playing_rect,
            sep_ys,
            items,
            snapshot,
            hovered: None,
            chosen: None,
            closed: false,
            opened_at: window_animations_enabled().then(std::time::Instant::now),
            pixels: None,
        });

        let hinst = GetModuleHandleW(std::ptr::null());
        let cls_name: Vec<u16> = "RustsoundLayeredTrayPopupV3\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(tray_popup_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_name.as_ptr(),
        };
        let _ = RegisterClassW(&wc);

        let hwnd: HWND = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            cls_name.as_ptr(),
            cls_name.as_ptr(),
            WS_POPUP,
            wx,
            wy,
            win_w,
            win_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            *POPUP_STATE.lock() = None;
            return;
        }

        render_and_present_layered(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if POPUP_STATE.lock().as_ref().is_some_and(|s| s.opened_at.is_some()) {
            windows_sys::Win32::UI::WindowsAndMessaging::SetTimer(hwnd, 1, 15, None);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        windows_sys::Win32::UI::WindowsAndMessaging::KillTimer(hwnd, 1);
        let _ = DestroyWindow(hwnd);
        let chosen = POPUP_STATE.lock().take().and_then(|s| s.chosen);
        if let Some(cmd) = chosen {
            let _ = tx.send(cmd);
            wake_ui(wake_slot);
        }
    }
}

unsafe extern "system" fn tray_popup_wnd_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostQuitMessage, WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
        WM_MOUSEMOVE, WM_RBUTTONUP,
    };

    const WA_INACTIVE: usize = 0;
    const VK_ESCAPE: usize = 0x1B;
    const WM_MOUSELEAVE: u32 = 0x02A3;

    unsafe {
        match msg {
            0x0113 if wparam == 1 => { // WM_TIMER
                let frame = POPUP_STATE.lock().as_mut().and_then(|state| {
                    let alpha = tray_alpha(state.opened_at);
                    if alpha == 255 {
                        state.opened_at = None;
                        windows_sys::Win32::UI::WindowsAndMessaging::KillTimer(hwnd, 1);
                    }
                    Some((state.win_w, state.win_h, state.pixels.clone()?, alpha))
                });
                if let Some((w, h, pixels, alpha)) = frame {
                    present_layered(hwnd, w, h, &pixels, alpha);
                }
                0
            }
            WM_ERASEBKGND => 1,
            WM_ACTIVATE => {
                if (wparam & 0xFFFF) == WA_INACTIVE
                    && let Some(ref mut st) = *POPUP_STATE.lock()
                    && !st.closed
                {
                    st.closed = true;
                    PostQuitMessage(0);
                }
                0
            }
            WM_KEYDOWN => {
                let mut repaint = false;
                if let Some(ref mut st) = *POPUP_STATE.lock()
                    && !st.closed
                {
                    let total = st.items.len();
                    match wparam {
                        VK_ESCAPE => st.closed = true,
                        0x0D => {
                            if let Some(i) = st.hovered {
                                st.chosen = Some(st.items[i].cmd);
                                st.closed = true;
                            }
                        }
                        0x25..=0x28 if total > 0 => {
                            let next = match (st.hovered, wparam) {
                                (Some(i), 0x25 | 0x26) => (i + total - 1) % total,
                                (Some(i), _) => (i + 1) % total,
                                (None, 0x25 | 0x26) => total - 1,
                                _ => 0,
                            };
                            st.hovered = Some(next);
                            repaint = true;
                        }
                        _ => {}
                    }
                    if st.closed {
                        PostQuitMessage(0);
                    }
                }
                if repaint {
                    render_and_present_layered(hwnd);
                }
                0
            }
            WM_MOUSEMOVE => {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TRACKMOUSEEVENT, TME_LEAVE, TrackMouseEvent};
                let mut event = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut event);
                let mut changed = false;
                if let Some(ref mut st) = *POPUP_STATE.lock() {
                    let hit = hit_item(&st.items, lparam);
                    if st.hovered != hit {
                        st.hovered = hit;
                        changed = true;
                    }
                }
                if changed {
                    render_and_present_layered(hwnd);
                }
                0
            }
            WM_MOUSELEAVE => {
                let mut changed = false;
                if let Some(ref mut st) = *POPUP_STATE.lock()
                    && st.hovered.is_some()
                {
                    st.hovered = None;
                    changed = true;
                }
                if changed {
                    render_and_present_layered(hwnd);
                }
                0
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                if let Some(ref mut st) = *POPUP_STATE.lock()
                    && !st.closed
                {
                    st.chosen = hit_item(&st.items, lparam).map(|i| st.items[i].cmd);
                    st.closed = true;
                    PostQuitMessage(0);
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[repr(C)]
struct BlendFunction {
    blend_op: u8,
    blend_flags: u8,
    source_constant_alpha: u8,
    alpha_format: u8,
}

#[repr(C)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_xpels_per_meter: i32,
    bi_ypels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct WinSize {
    cx: i32,
    cy: i32,
}

struct Canvas {
    w: usize,
    h: usize,
    /// Premultiplied BGRA pixels
    data: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            data: vec![0u8; w * h * 4],
        }
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, r: u8, g: u8, b: u8, a: f32) {
        if x < 0 || y < 0 {
            return;
        }
        let (ux, uy) = (x as usize, y as usize);
        if ux >= self.w || uy >= self.h || a <= 0.001 {
            return;
        }
        let sa = a.clamp(0.0, 1.0);
        let inv = 1.0 - sa;
        let idx = (uy * self.w + ux) * 4;
        let dst_b = self.data[idx] as f32;
        let dst_g = self.data[idx + 1] as f32;
        let dst_r = self.data[idx + 2] as f32;
        let dst_a = self.data[idx + 3] as f32;

        self.data[idx] = (b as f32 * sa + dst_b * inv).round().clamp(0.0, 255.0) as u8;
        self.data[idx + 1] = (g as f32 * sa + dst_g * inv).round().clamp(0.0, 255.0) as u8;
        self.data[idx + 2] = (r as f32 * sa + dst_r * inv).round().clamp(0.0, 255.0) as u8;
        self.data[idx + 3] = (255.0 * sa + dst_a * inv).round().clamp(0.0, 255.0) as u8;
    }

    fn fill_round_rect(&mut self, rect: [i32; 4], radius: f32, rgba: [u8; 4]) {
        let [l, t, r, b] = rect;
        if r <= l || b <= t || rgba[3] == 0 {
            return;
        }
        let cx = (l + r) as f32 * 0.5;
        let cy = (t + b) as f32 * 0.5;
        let hw = (r - l) as f32 * 0.5;
        let hh = (b - t) as f32 * 0.5;
        let rad = radius.min(hw).min(hh).max(0.5);
        let alpha_base = rgba[3] as f32 / 255.0;

        for y in (t - 1).max(0)..=(b + 1).min(self.h as i32 - 1) {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - (hh - rad);
            for x in (l - 1).max(0)..=(r + 1).min(self.w as i32 - 1) {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - (hw - rad);
                let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.min(0.0).max(qy.min(0.0)) - rad;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_px(x, y, rgba[0], rgba[1], rgba[2], cov * alpha_base);
                }
            }
        }
    }

    fn stroke_round_rect_inside(&mut self, rect: [i32; 4], radius: f32, width: f32, rgba: [u8; 4]) {
        let [l, t, r, b] = rect;
        if r <= l || b <= t || rgba[3] == 0 {
            return;
        }
        let cx = (l + r) as f32 * 0.5;
        let cy = (t + b) as f32 * 0.5;
        let hw = (r - l) as f32 * 0.5;
        let hh = (b - t) as f32 * 0.5;
        let rad = radius.min(hw).min(hh).max(0.5);
        let alpha_base = rgba[3] as f32 / 255.0;

        for y in (t - 1).max(0)..=(b + 1).min(self.h as i32 - 1) {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - (hh - rad);
            for x in (l - 1).max(0)..=(r + 1).min(self.w as i32 - 1) {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - (hw - rad);
                let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.min(0.0).max(qy.min(0.0)) - rad;
                let outer = (0.5 - dist).clamp(0.0, 1.0);
                let inner = (0.5 - (dist + width)).clamp(0.0, 1.0);
                let ring = (outer - inner).clamp(0.0, 1.0);
                if ring > 0.0 {
                    self.blend_px(x, y, rgba[0], rgba[1], rgba[2], ring * alpha_base);
                }
            }
        }
    }

    fn draw_soft_shadow(&mut self, rect: [i32; 4], radius: f32, spread: f32, max_alpha: f32) {
        let [l, t, r, b] = rect;
        let cx = (l + r) as f32 * 0.5;
        let cy = (t + b) as f32 * 0.5 + 3.0;
        let hw = (r - l) as f32 * 0.5;
        let hh = (b - t) as f32 * 0.5;
        let rad = radius.min(hw).min(hh).max(0.5);

        for y in 0..self.h as i32 {
            let py = y as f32 + 0.5;
            let qy = (py - cy).abs() - (hh - rad);
            for x in 0..self.w as i32 {
                let px = x as f32 + 0.5;
                let qx = (px - cx).abs() - (hw - rad);
                let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.min(0.0).max(qy.min(0.0)) - rad;
                if dist > -2.0 && dist < spread {
                    let norm = (dist.max(0.0) / spread).clamp(0.0, 1.0);
                    let falloff = (1.0 - norm).powf(2.3) * max_alpha;
                    self.blend_px(x, y, 0, 0, 0, falloff);
                }
            }
        }
    }

    fn draw_hline(&mut self, x0: i32, x1: i32, y: i32, rgba: [u8; 4]) {
        let a = rgba[3] as f32 / 255.0;
        for x in x0..x1 {
            self.blend_px(x, y, rgba[0], rgba[1], rgba[2], a);
        }
    }

    fn draw_logo_white(&mut self, rect: [i32; 4], alpha: f32) {
        let w = (rect[2] - rect[0]).max(4) as u32;
        let h = (rect[3] - rect[1]).max(4) as u32;
        let Ok(img) = image::load_from_memory(LOGO_HD_PNG) else {
            return;
        };
        let (sw, sh) = (img.width().max(1), img.height().max(1));
        let sc = (w as f32 / sw as f32).min(h as f32 / sh as f32);
        let tw = ((sw as f32 * sc).round() as u32).max(4);
        let th = ((sh as f32 * sc).round() as u32).max(4);
        let resized = img
            .resize_exact(tw, th, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        let ox = rect[0] + ((w - tw) / 2) as i32;
        let oy = rect[1] + ((h - th) / 2) as i32;
        for py in 0..th {
            for px in 0..tw {
                let sp = resized.get_pixel(px, py);
                let fa = (sp[3] as f32 / 255.0) * alpha;
                if fa > 0.004 {
                    self.blend_px(ox + px as i32, oy + py as i32, 255, 255, 255, fa);
                }
            }
        }
    }

    fn draw_sdf_icon(
        &mut self,
        cx: f32,
        cy: f32,
        scale: f32,
        rgb: [u8; 3],
        kind: TrayIconShape,
    ) {
        let half = (9.0 * scale).ceil() as i32;
        let ix0 = (cx.floor() as i32 - half).max(0);
        let iy0 = (cy.floor() as i32 - half).max(0);
        let ix1 = (cx.ceil() as i32 + half).min(self.w as i32 - 1);
        let iy1 = (cy.ceil() as i32 + half).min(self.h as i32 - 1);

        // 4x4 stratified supersampling for crisp anti-aliased vector geometry at any DPI
        const OFF: [f32; 4] = [0.125, 0.375, 0.625, 0.875];
        for y in iy0..=iy1 {
            for x in ix0..=ix1 {
                let mut hits = 0u32;
                for &oy in &OFF {
                    let ly = ((y as f32 + oy) - cy) / scale;
                    for &ox in &OFF {
                        let lx = ((x as f32 + ox) - cx) / scale;
                        if sample_icon_shape(lx, ly, kind) {
                            hits += 1;
                        }
                    }
                }
                if hits > 0 {
                    let cov = hits as f32 / 16.0;
                    self.blend_px(x, y, rgb[0], rgb[1], rgb[2], cov);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum TrayIconShape {
    Prev,
    Play,
    Pause,
    Next,
    Open,
    HeartOutline,
    HeartFilled,
    Mini,
    Quit,
}

#[inline]
fn dist_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay).max(1e-6)).clamp(0.0, 1.0);
    (pax - bax * h).hypot(pay - bay * h)
}

#[inline]
fn point_in_triangle(px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let s1 = (b.0 - a.0) * (py - a.1) - (b.1 - a.1) * (px - a.0);
    let s2 = (c.0 - b.0) * (py - b.1) - (c.1 - b.1) * (px - b.0);
    let s3 = (a.0 - c.0) * (py - c.1) - (a.1 - c.1) * (px - c.0);
    (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0)
}

#[inline]
fn heart_sdf(x: f32, y: f32) -> f32 {
    // Classic smooth heart implicit equation scaled to ~11x10 logical box
    let nx = x / 4.8;
    let ny = -(y - 0.5) / 4.8;
    let v = nx * nx + ny * ny - 1.0;
    v * v * v - nx * nx * ny * ny * ny
}

#[inline]
fn sample_icon_shape(x: f32, y: f32, kind: TrayIconShape) -> bool {
    match kind {
        TrayIconShape::Prev => {
            let bar = (-5.6..=-3.8).contains(&x) && (-4.6..=4.6).contains(&y);
            let tri = point_in_triangle(x, y, (-2.6, 0.0), (5.0, -4.6), (5.0, 4.6));
            bar || tri
        }
        TrayIconShape::Next => {
            let bar = (3.8..=5.6).contains(&x) && (-4.6..=4.6).contains(&y);
            let tri = point_in_triangle(x, y, (2.6, 0.0), (-5.0, -4.6), (-5.0, 4.6));
            bar || tri
        }
        TrayIconShape::Play => point_in_triangle(x, y, (-3.6, -5.2), (5.2, 0.0), (-3.6, 5.2)),
        TrayIconShape::Pause => {
            let left = (-4.2..=-1.5).contains(&x) && (-4.8..=4.8).contains(&y);
            let right = (1.5..=4.2).contains(&x) && (-4.8..=4.8).contains(&y);
            left || right
        }
        TrayIconShape::Open => {
            let r = 0.85;
            dist_segment(x, y, -4.2, 4.2, 4.0, -4.0) <= r
                || dist_segment(x, y, -0.5, -4.0, 4.0, -4.0) <= r
                || dist_segment(x, y, 4.0, -4.0, 4.0, 0.5) <= r
        }
        TrayIconShape::HeartFilled => heart_sdf(x, y) <= 0.0,
        TrayIconShape::HeartOutline => {
            let d = heart_sdf(x, y);
            (-0.38..=0.06).contains(&d)
        }
        TrayIconShape::Mini => {
            let r = 0.72;
            let frame = dist_segment(x, y, -5.8, -4.2, 5.8, -4.2) <= r
                || dist_segment(x, y, 5.8, -4.2, 5.8, 4.2) <= r
                || dist_segment(x, y, 5.8, 4.2, -5.8, 4.2) <= r
                || dist_segment(x, y, -5.8, 4.2, -5.8, -4.2) <= r;
            let pip = (0.2..=4.6).contains(&x) && (0.0..=3.2).contains(&y);
            frame || pip
        }
        TrayIconShape::Quit => {
            let r = 0.85;
            dist_segment(x, y, -4.0, -4.0, 4.0, 4.0) <= r
                || dist_segment(x, y, 4.0, -4.0, -4.0, 4.0) <= r
        }
    }
}

unsafe fn draw_antialiased_text(
    canvas: &mut Canvas,
    rect: [i32; 4],
    text: &str,
    size_px: f32,
    semibold: bool,
    rgb: [u8; 3],
    right_align: bool,
) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateFontW, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
        DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FW_NORMAL, FW_SEMIBOLD,
        SelectObject, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
    };

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateDIBSection(
            hdc: *mut c_void,
            lpbmi: *const BitmapInfo,
            usage: u32,
            ppvbits: *mut *mut c_void,
            hsection: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
    }

    let tw = rect[2] - rect[0];
    let th = rect[3] - rect[1];
    if tw <= 2 || th <= 2 || text.is_empty() {
        return;
    }

    unsafe {
        let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
        if mem_dc.is_null() {
            return;
        }
        let bmi = BitmapInfo {
            header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: tw,
                bi_height: -th, // top-down
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0, // BI_RGB
                bi_size_image: 0,
                bi_xpels_per_meter: 0,
                bi_ypels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            colors: [0],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(
            mem_dc,
            &bmi,
            0,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if dib.is_null() || bits.is_null() {
            let _ = DeleteDC(mem_dc);
            return;
        }
        let old_bmp = SelectObject(mem_dc, dib);
        let slice = std::slice::from_raw_parts_mut(bits as *mut u8, (tw * th * 4) as usize);
        slice.fill(0);

        let face_name = if *ONEST_REGISTERED.get().unwrap_or(&false) {
            "Onest\0"
        } else {
            "Segoe UI\0"
        };
        let face: Vec<u16> = face_name.encode_utf16().collect();
        let hfont = CreateFontW(
            -(size_px.round() as i32),
            0,
            0,
            0,
            if semibold {
                FW_SEMIBOLD as i32
            } else {
                FW_NORMAL as i32
            },
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            4, // ANTIALIASED_QUALITY (clean grayscale AA without ClearType fringe!)
            0,
            face.as_ptr(),
        );
        let old_font = SelectObject(mem_dc, hfont as _);
        let _ = SetBkMode(mem_dc, TRANSPARENT as i32);
        let _ = SetBkColor(mem_dc, 0x0000_0000);
        let _ = SetTextColor(mem_dc, 0x00FF_FFFF);

        let mut local_rc = RECT {
            left: 0,
            top: 0,
            right: tw,
            bottom: th,
        };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let align = if right_align { DT_RIGHT } else { DT_LEFT };
        let _ = DrawTextW(
            mem_dc,
            wide.as_mut_ptr(),
            wide.len() as i32,
            &mut local_rc,
            align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );

        let src = std::slice::from_raw_parts(bits as *const u8, (tw * th * 4) as usize);
        for ly in 0..th {
            for lx in 0..tw {
                let si = ((ly * tw + lx) * 4) as usize;
                let cov_u8 = src[si].max(src[si + 1]).max(src[si + 2]);
                if cov_u8 > 0 {
                    // Slight gamma boost keeps light text on dark obsidian razor-sharp
                    let cov = (cov_u8 as f32 / 255.0).powf(0.86);
                    canvas.blend_px(rect[0] + lx, rect[1] + ly, rgb[0], rgb[1], rgb[2], cov);
                }
            }
        }

        let _ = SelectObject(mem_dc, old_font);
        let _ = DeleteObject(hfont as _);
        let _ = SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(dib);
        let _ = DeleteDC(mem_dc);
    }
}

unsafe fn render_and_present_layered(hwnd: windows_sys::Win32::Foundation::HWND) {
    let snap_opt = POPUP_STATE.lock().as_ref().map(|s| {
        (
            s.scale,
            s.win_w,
            s.win_h,
            s.pad_shadow,
            s.card_rect,
            s.header_rect,
            s.now_playing_rect,
            s.sep_ys.clone(),
            s.items.clone(),
            s.snapshot.clone(),
            s.hovered,
        )
    });
    let Some((
        scale,
        win_w,
        win_h,
        pad_shadow,
        card_rect,
        header_rect,
        now_rect,
        sep_ys,
        items,
        snap,
        hovered,
    )) = snap_opt
    else {
        return;
    };

    let px = |v: f32| (v * scale).round() as i32;
    let mut canvas = Canvas::new(win_w as usize, win_h as usize);

    // 1. Soft outer drop shadow + obsidian surface (#121318) + crisp 1px inner border
    canvas.draw_soft_shadow(card_rect, 14.0 * scale, pad_shadow as f32, 0.24);
    canvas.fill_round_rect(card_rect, 14.0 * scale, [22, 23, 28, 255]);
    canvas.stroke_round_rect_inside(card_rect, 14.0 * scale, 1.0 * scale.max(1.0), [255, 255, 255, 26]);

    // 2. Header: crisp Rustsound logo + title + current-version pill
    let logo_rc = [
        header_rect[0],
        header_rect[1] + px(6.0),
        header_rect[0] + px(26.0),
        header_rect[3] - px(6.0),
    ];
    canvas.draw_logo_white(logo_rc, 0.96);

    unsafe {
        draw_antialiased_text(
            &mut canvas,
            [
                header_rect[0] + px(32.0),
                header_rect[1],
                header_rect[2] - px(58.0),
                header_rect[3],
            ],
            "Rustsound",
            14.5 * scale,
            true,
            [242, 244, 248],
            false,
        );
    }

    let ver_pill = [
        header_rect[2] - px(52.0),
        header_rect[1] + px(6.0),
        header_rect[2],
        header_rect[3] - px(6.0),
    ];
    canvas.fill_round_rect(ver_pill, 6.0 * scale, [255, 255, 255, 16]);
    unsafe {
        draw_antialiased_text(
            &mut canvas,
            [ver_pill[0] + px(4.0), ver_pill[1], ver_pill[2] - px(4.0), ver_pill[3]],
            concat!("v", env!("CARGO_PKG_VERSION")),
            11.0 * scale,
            false,
            [174, 182, 199],
            true,
        );
    }

    // 3. Now Playing info block
    if let Some(ref title) = snap.track_title {
        let mid_y = now_rect[1] + px(21.0);
        unsafe {
            draw_antialiased_text(
                &mut canvas,
                [now_rect[0], now_rect[1], now_rect[2], mid_y],
                title,
                13.0 * scale,
                true,
                [242, 244, 248],
                false,
            );
            let artist = snap.track_artist.as_deref().unwrap_or("SoundCloud");
            draw_antialiased_text(
                &mut canvas,
                [now_rect[0], mid_y, now_rect[2], now_rect[3]],
                artist,
                11.5 * scale,
                false,
                [174, 182, 199],
                false,
            );
        }
    } else {
        let idle = if snap.is_russian {
            "Ничего не играет"
        } else {
            "Nothing playing"
        };
        unsafe {
            draw_antialiased_text(
                &mut canvas,
                now_rect,
                idle,
                12.0 * scale,
                false,
                [150, 158, 174],
                false,
            );
        }
    }

    // 4. Subtle dividers
    for &sy in &sep_ys {
        canvas.draw_hline(
            card_rect[0] + px(12.0),
            card_rect[2] - px(12.0),
            sy,
            [255, 255, 255, 20],
        );
    }

    // 5. Accent color & APCA-safe contrast foreground for Play/Pause pill
    let acc = snap.accent_rgb;
    let acc_luma = 0.299 * acc[0] as f32 + 0.587 * acc[1] as f32 + 0.114 * acc[2] as f32;
    let acc_fg = if acc_luma > 135.0 {
        [14, 15, 20]
    } else {
        [255, 255, 255]
    };

    // 6. Render transport buttons and action rows
    for (idx, item) in items.iter().enumerate() {
        let is_hov = hovered == Some(idx);
        let is_transport = matches!(
            item.kind,
            ItemKind::Prev | ItemKind::PlayPause | ItemKind::Next
        );
        if is_transport {
            let (fill, icon_rgb) = if item.kind == ItemKind::PlayPause {
                let bg = if is_hov {
                    [
                        acc[0].saturating_add(18),
                        acc[1].saturating_add(18),
                        acc[2].saturating_add(18),
                        255,
                    ]
                } else {
                    [acc[0], acc[1], acc[2], 245]
                };
                (bg, acc_fg)
            } else {
                let bg = if is_hov {
                    [42, 45, 56, 255]
                } else {
                    [22, 23, 28, 255]
                };
                (bg, [242, 244, 248])
            };
            canvas.fill_round_rect(item.rect, 10.0 * scale, fill);
            let cx = (item.rect[0] + item.rect[2]) as f32 * 0.5;
            let cy = (item.rect[1] + item.rect[3]) as f32 * 0.5;
            let shape = match item.kind {
                ItemKind::Prev => TrayIconShape::Prev,
                ItemKind::Next => TrayIconShape::Next,
                ItemKind::PlayPause => {
                    if snap.is_playing {
                        TrayIconShape::Pause
                    } else {
                        TrayIconShape::Play
                    }
                }
                _ => TrayIconShape::Play,
            };
            canvas.draw_sdf_icon(cx, cy, scale, icon_rgb, shape);
        } else {
            if is_hov {
                let hover_fill = if item.is_danger {
                    [255, 92, 92, 34]
                } else {
                    [255, 255, 255, 22]
                };
                canvas.fill_round_rect(item.rect, 9.0 * scale, hover_fill);
            }
            let (text_rgb, icon_rgb, shape) = match item.kind {
                ItemKind::Open => ([242, 244, 248], [210, 216, 228], TrayIconShape::Open),
                ItemKind::Like => (
                    [242, 244, 248],
                    if snap.is_liked { acc } else { [210, 216, 228] },
                    if snap.is_liked {
                        TrayIconShape::HeartFilled
                    } else {
                        TrayIconShape::HeartOutline
                    },
                ),
                ItemKind::Mini => ([242, 244, 248], [210, 216, 228], TrayIconShape::Mini),
                ItemKind::Quit => ([255, 151, 147], [255, 151, 147], TrayIconShape::Quit),
                _ => ([242, 244, 248], [242, 244, 248], TrayIconShape::Open),
            };
            let ic_cx = item.rect[0] as f32 + 18.0 * scale;
            let ic_cy = (item.rect[1] + item.rect[3]) as f32 * 0.5;
            canvas.draw_sdf_icon(ic_cx, ic_cy, scale * 0.92, icon_rgb, shape);

            unsafe {
                draw_antialiased_text(
                    &mut canvas,
                    [
                        item.rect[0] + px(36.0),
                        item.rect[1],
                        item.rect[2] - px(10.0),
                        item.rect[3],
                    ],
                    &item.label,
                    13.0 * scale,
                    false,
                    text_rgb,
                    false,
                );
            }
        }
    }

    let pixels: std::sync::Arc<[u8]> = canvas.data.into();
    let alpha = {
        let mut state = POPUP_STATE.lock();
        let Some(state) = state.as_mut() else { return };
        state.pixels = Some(pixels.clone());
        tray_alpha(state.opened_at)
    };
    unsafe { present_layered(hwnd, win_w, win_h, &pixels, alpha) };
}

fn tray_alpha(opened_at: Option<std::time::Instant>) -> u8 {
    let Some(opened_at) = opened_at else { return 255 };
    let t = (opened_at.elapsed().as_secs_f32() / 0.14).clamp(0.0, 1.0);
    (255.0 * (1.0 - (1.0 - t).powi(2))).round() as u8
}

unsafe fn window_animations_enabled() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;
    let mut enabled = 1i32;
    unsafe {
        SystemParametersInfoW(0x1042, 0, (&mut enabled as *mut i32).cast(), 0);
    }
    enabled != 0
}

unsafe fn monitor_dpi(monitor: windows_sys::Win32::Graphics::Gdi::HMONITOR) -> Option<u32> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::Graphics::Gdi::HMONITOR;
    let name: Vec<_> = "shcore.dll".encode_utf16().chain([0]).collect();
    let lib = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if lib.is_null() {
        return None;
    }
    let dpi = unsafe { GetProcAddress(lib, c"GetDpiForMonitor".as_ptr().cast()) }.and_then(|address| {
        let get: unsafe extern "system" fn(HMONITOR, i32, *mut u32, *mut u32) -> i32 =
            unsafe { std::mem::transmute(address) };
        let (mut x, mut y) = (0, 0);
        (unsafe { get(monitor, 0, &mut x, &mut y) } == 0 && x > 0).then_some(x)
    });
    unsafe { FreeLibrary(lib) };
    dpi
}

unsafe fn present_layered(
    hwnd: windows_sys::Win32::Foundation::HWND,
    win_w: i32,
    win_h: i32,
    pixels: &[u8],
    alpha: u8,
) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    };

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateDIBSection(
            hdc: *mut c_void,
            lpbmi: *const BitmapInfo,
            usage: u32,
            ppvbits: *mut *mut c_void,
            hsection: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn UpdateLayeredWindow(
            hwnd: windows_sys::Win32::Foundation::HWND,
            hdcdst: *mut c_void,
            pptdst: *const POINT,
            psize: *const WinSize,
            hdcsrc: *mut c_void,
            pptsrc: *const POINT,
            crkey: u32,
            pblend: *const BlendFunction,
            dwflags: u32,
        ) -> i32;
    }

    // 7. Present premultiplied BGRA buffer to layered HWND via UpdateLayeredWindow
    unsafe {
        let screen_dc = GetDC(std::ptr::null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmi = BitmapInfo {
            header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: win_w,
                bi_height: -win_h,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0,
                bi_size_image: 0,
                bi_xpels_per_meter: 0,
                bi_ypels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            colors: [0],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem_dc, &bmi, 0, &mut bits, std::ptr::null_mut(), 0);
        if !dib.is_null() && !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
            let old_bmp = SelectObject(mem_dc, dib);
            let src_pt = POINT { x: 0, y: 0 };
            let sz = WinSize {
                cx: win_w,
                cy: win_h,
            };
            let blend = BlendFunction {
                blend_op: 0, // AC_SRC_OVER
                blend_flags: 0,
                source_constant_alpha: alpha,
                alpha_format: 1, // AC_SRC_ALPHA
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                screen_dc,
                std::ptr::null(),
                &sz,
                mem_dc,
                &src_pt,
                0,
                &blend,
                2, // ULW_ALPHA
            );
            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(dib);
        }
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(std::ptr::null_mut(), screen_dc);
    }
}
