use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;

const DWMWCP_ROUND: i32 = 2;

const GWL_STYLE: i32 = -16;
const GWLP_WNDPROC: i32 = -4;
const WS_MAXIMIZEBOX: isize = 0x0001_0000;
const WS_THICKFRAME: isize = 0x0004_0000;
const WS_CAPTION: isize = 0x00C0_0000;
/// Styles that make Windows reserve room for its own frame around the window.
const FRAME_STYLES: isize = WS_THICKFRAME | WS_MAXIMIZEBOX | WS_CAPTION;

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

static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);

/// Returns a centered screen position for a fixed-size installer window.
pub fn centered_window_pos(width: f32, height: f32) -> Option<[f32; 2]> {
    unsafe {
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        if sw > 0 && sh > 0 {
            let x = ((sw as f32 - width) * 0.5).max(0.0);
            let y = ((sh as f32 - height) * 0.45).max(0.0);
            return Some([x, y]);
        }
    }
    None
}

/// Applies real Windows 10/11 Acrylic frosted glass blur, rounded corners,
/// strips thick resize borders, and locks the window against resizing/maximizing.
pub fn init_locked_glass_window(cc: &eframe::CreationContext<'_>) {
    let hwnd = if let Ok(handle) = cc.window_handle() {
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            win32.hwnd.get()
        } else {
            return;
        }
    } else {
        return;
    };
    if hwnd == 0 {
        return;
    }

    unsafe { lock_window(hwnd as *mut c_void) };
}

unsafe fn lock_window(h: *mut c_void) {
    unsafe {
        // 1. Dark theme + Windows 11 rounded corners
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let round: i32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );

        // 2. Strip resize border & maximize capability at Win32 style level
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        let locked_style = style & !FRAME_STYLES;
        if locked_style != style {
            let _ = SetWindowLongPtrW(h, GWL_STYLE, locked_style);
        }

        suppress_native_nonclient_caption(h);
        if ORIG_WNDPROC.load(Ordering::Relaxed) == 0 {
            let prev =
                SetWindowLongPtrW(h, GWLP_WNDPROC, locked_glass_wndproc as *const () as isize);
            if prev != 0 {
                ORIG_WNDPROC.store(prev, Ordering::Relaxed);
            }
        }

        let _ = SetWindowPos(
            h,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
    }
}

unsafe fn suppress_native_nonclient_caption(hwnd: *mut c_void) {
    #[repr(C)]
    struct WtaOptions {
        dw_flags: u32,
        dw_mask: u32,
    }
    const WTA_NONCLIENT: u32 = 1;
    const WTNCA_NODRAWCAPTION: u32 = 0x0000_0001;
    const WTNCA_NODRAWICON: u32 = 0x0000_0002;
    const WTNCA_NOSYSMENU: u32 = 0x0000_0004;
    const WTNCA_VALIDBITS: u32 = 0x0000_000F;

    let dll: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
    let hmod = unsafe { LoadLibraryW(dll.as_ptr()) };
    if hmod.is_null() {
        return;
    }
    let Some(proc) = (unsafe { GetProcAddress(hmod, c"SetWindowThemeAttribute".as_ptr().cast()) })
    else {
        return;
    };
    type SetWindowThemeAttrFn =
        unsafe extern "system" fn(*mut c_void, u32, *const WtaOptions, u32) -> i32;
    let set_wta: SetWindowThemeAttrFn = unsafe { std::mem::transmute(proc) };
    let opts = WtaOptions {
        dw_flags: WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON | WTNCA_NOSYSMENU,
        dw_mask: WTNCA_VALIDBITS,
    };
    let _ = unsafe {
        set_wta(
            hwnd,
            WTA_NONCLIENT,
            &opts,
            std::mem::size_of::<WtaOptions>() as u32,
        )
    };
}

unsafe extern "system" fn locked_glass_wndproc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    const WM_STYLECHANGING: u32 = 0x007C;
    const WM_NCCALCSIZE: u32 = 0x0083;
    const WM_NCHITTEST: u32 = 0x0084;
    const WM_NCPAINT: u32 = 0x0085;
    const WM_NCACTIVATE: u32 = 0x0086;
    const WM_NCLBUTTONDOWN: u32 = 0x00A1;
    const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
    const WM_NCUAHDRAWFRAME: u32 = 0x00AF;
    const WM_SYSCOMMAND: u32 = 0x0112;
    const HTCLIENT: isize = 1;
    const HTCAPTION: usize = 2;
    const SC_MOVE_CAPTION: usize = 0xF012;

    match msg {
        // winit puts the caption back when it shows or restores the window. The picture is then
        // drawn below that caption, while the mouse is still measured from the top of the window.
        WM_STYLECHANGING if wparam as i32 == GWL_STYLE && lparam != 0 => {
            let change = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
            change.styleNew &= !(FRAME_STYLES as u32);
        }
        // Client area = entire window rect (no invisible border offset)
        WM_NCCALCSIZE if wparam == 1 => return 0,
        // Force client hit-test everywhere so edge-drag resize is impossible
        WM_NCHITTEST => return HTCLIENT,
        WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => return 0,
        WM_NCLBUTTONDOWN if wparam == HTCAPTION => {
            unsafe {
                ReleaseCapture();
                return DefWindowProcW(hwnd, WM_SYSCOMMAND, SC_MOVE_CAPTION, lparam);
            }
        }
        _ => {}
    }

    let prev = ORIG_WNDPROC.load(Ordering::Relaxed);
    if prev != 0 {
        let forwarded_lparam = if msg == WM_NCACTIVATE { -1 } else { lparam };
        return unsafe {
            CallWindowProcW(prev as *const c_void, hwnd, msg, wparam, forwarded_lparam)
        };
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetClientRect, GetWindowRect,
    };

    #[test]
    fn caption_put_back_by_the_window_library_does_not_shift_the_picture() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let framed = WS_CAPTION | WS_THICKFRAME;
        unsafe {
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                framed as u32,
                0,
                0,
                500,
                410,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!window.is_null());
            lock_window(window);
            SetWindowLongPtrW(window, GWL_STYLE, framed);
            assert_eq!(GetWindowLongPtrW(window, GWL_STYLE) & FRAME_STYLES, 0);

            let (mut outer, mut inner) = (RECT::default(), RECT::default());
            GetWindowRect(window, &mut outer);
            GetClientRect(window, &mut inner);
            assert_eq!(inner.right, outer.right - outer.left);
            assert_eq!(inner.bottom, outer.bottom - outer.top);
            DestroyWindow(window);
        }
    }
}
