use rc_ui_core::{TrayCommand, TrayMenuSnapshot};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, SetFocus, VK_DOWN, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON, VK_RETURN,
            VK_UP,
        },
        WindowsAndMessaging::*,
    },
};

const CLASS: *const u16 = windows_sys::w!("RustSoundTrayPopup");
const WIDTH: i32 = 228;
const ROW_HEIGHT: i32 = 27;
const PADDING: i32 = 6;
const DISMISS_TIMER: usize = 1;

struct Menu {
    rows: Vec<(String, Option<TrayCommand>)>,
    scale: f32,
    selected: Option<usize>,
    command: Option<TrayCommand>,
}

impl Menu {
    fn px(&self, value: i32) -> i32 {
        (value as f32 * self.scale).round() as i32
    }

    fn row_top(&self, index: usize) -> i32 {
        self.px(PADDING + index as i32 * ROW_HEIGHT)
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if !(self.px(PADDING)..self.px(WIDTH - PADDING)).contains(&x) {
            return None;
        }
        (0..self.rows.len()).find(|&index| {
            self.rows[index].1.is_some()
                && (self.row_top(index)..self.row_top(index + 1)).contains(&y)
        })
    }

    fn step(&mut self, down: bool) {
        let count = self.rows.len();
        let start = self.selected.unwrap_or(if down { count - 1 } else { 0 });
        self.selected = (1..=count)
            .map(|distance| {
                if down {
                    (start + distance) % count
                } else {
                    (start + count - distance) % count
                }
            })
            .find(|&index| self.rows[index].1.is_some());
    }
}

fn menu_rows(snapshot: TrayMenuSnapshot) -> Vec<(String, Option<TrayCommand>)> {
    use TrayCommand as Cmd;

    let label = |en, ru| if snapshot.is_russian { ru } else { en };
    let has_track = snapshot.track_title.is_some();
    let mut rows = Vec::new();
    if let Some(title) = snapshot.track_title {
        let artist = snapshot.track_artist.unwrap_or_default();
        let caption = if artist.is_empty() {
            title
        } else {
            format!("{artist} — {title}")
        };
        rows.push((
            caption
                .chars()
                .filter(|ch| !ch.is_control())
                .take(96)
                .collect(),
            None,
        ));
    }
    rows.push((
        label("Open RustSound", "Открыть RustSound").into(),
        Some(Cmd::ShowWindow),
    ));
    rows.push((
        label("Previous track", "Предыдущий трек").into(),
        has_track.then_some(Cmd::PrevTrack),
    ));
    let playback = if snapshot.is_playing {
        label("Pause", "Пауза")
    } else {
        label("Play", "Воспроизвести")
    };
    rows.push((playback.into(), has_track.then_some(Cmd::TogglePlayPause)));
    rows.push((
        label("Next track", "Следующий трек").into(),
        has_track.then_some(Cmd::NextTrack),
    ));
    let like = if snapshot.is_liked {
        label("Unlike", "Снять лайк")
    } else {
        label("Like", "Поставить лайк")
    };
    rows.push((like.into(), snapshot.like_target.map(Cmd::LikeCurrentTrack)));
    rows.push((
        label("Mini player", "Мини-плеер").into(),
        Some(Cmd::ToggleMiniPlayer),
    ));
    rows.push((label("Quit", "Выход").into(), Some(Cmd::Quit)));
    rows
}

/// Runs on the tray event thread. The application message loop remains responsive.
pub fn show(snapshot: TrayMenuSnapshot) -> Option<TrayCommand> {
    let mut menu = Box::new(Menu {
        rows: menu_rows(snapshot),
        scale: 1.0,
        selected: None,
        command: None,
    });
    let state: *mut Menu = &mut *menu;
    // The box stays alive until the HWND has been destroyed and dispatch ends.
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(popup_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        RegisterClassW(&class);

        let mut cursor = POINT::default();
        if GetCursorPos(&mut cursor) == 0 {
            return None;
        }
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut monitor_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut monitor_info) == 0 {
            return None;
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            null(),
            WS_POPUP,
            cursor.x,
            cursor.y,
            1,
            1,
            null_mut(),
            null_mut(),
            instance,
            state.cast(),
        );
        if hwnd.is_null() {
            return None;
        }

        (*state).scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let width = (*state).px(WIDTH);
        let height = (*state).row_top((*state).rows.len()) + (*state).px(PADDING);
        let bounds = monitor_info.rcWork;
        let x = (cursor.x - width + (*state).px(8))
            .clamp(bounds.left, (bounds.right - width).max(bounds.left));
        let y = (cursor.y - height - (*state).px(4))
            .clamp(bounds.top, (bounds.bottom - height).max(bounds.top));
        let corner = (*state).px(14);
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, corner, corner);
        if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
            DeleteObject(region);
        }

        SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_SHOWWINDOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        // Allows dismissal even when Windows denies the foreground transfer.
        SetTimer(hwnd, DISMISS_TIMER, 80, None);
        let mut msg = MSG::default();
        while IsWindow(hwnd) != 0 && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
        menu.command
    }
}

unsafe extern "system" fn popup_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let creation = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, creation.lpCreateParams as isize);
        }
        let menu = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Menu;
        if menu.is_null() {
            return DefWindowProcW(hwnd, message, w, l);
        }
        let pointer_row = || (*menu).hit(l as i16 as i32, (l >> 16) as i16 as i32);
        match message {
            WM_PAINT => paint(hwnd, &*menu),
            WM_MOUSEMOVE => {
                let next = pointer_row();
                if next != (*menu).selected {
                    (*menu).selected = next;
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            WM_LBUTTONUP => {
                (*menu).command = pointer_row().and_then(|i| (&(*menu).rows)[i].1);
                if (*menu).command.is_some() {
                    DestroyWindow(hwnd);
                }
            }
            WM_KEYDOWN => match w as u16 {
                VK_UP | VK_DOWN => {
                    (*menu).step(w as u16 == VK_DOWN);
                    InvalidateRect(hwnd, null(), 0);
                }
                VK_RETURN => {
                    (*menu).command = (*menu).selected.and_then(|i| (&(*menu).rows)[i].1);
                    if (*menu).command.is_some() {
                        DestroyWindow(hwnd);
                    }
                }
                VK_ESCAPE => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            },
            WM_ACTIVATE if w as u16 == WA_INACTIVE as u16 => {
                DestroyWindow(hwnd);
            }
            WM_TIMER if w == DISMISS_TIMER => {
                let mouse_down = GetAsyncKeyState(VK_LBUTTON.into()) < 0
                    || GetAsyncKeyState(VK_RBUTTON.into()) < 0;
                let mut cursor = POINT::default();
                if GetAsyncKeyState(VK_ESCAPE.into()) < 0
                    || (mouse_down
                        && GetCursorPos(&mut cursor) != 0
                        && WindowFromPoint(cursor) != hwnd)
                {
                    DestroyWindow(hwnd);
                }
            }
            WM_ERASEBKGND => return 1,
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
        0
    }
}

fn paint(hwnd: HWND, menu: &Menu) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let background = CreateSolidBrush(0x121212);
        FillRect(dc, &area, background);
        DeleteObject(background);

        let hover = CreateSolidBrush(0x292929);
        let font = CreateFontW(
            -menu.px(13),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            windows_sys::w!("Segoe UI"),
        );
        let previous = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        for (index, (label, command)) in menu.rows.iter().enumerate() {
            let mut row = RECT {
                left: menu.px(PADDING),
                top: menu.row_top(index),
                right: area.right - menu.px(PADDING),
                bottom: menu.row_top(index + 1),
            };
            if menu.selected == Some(index) {
                FillRect(dc, &row, hover);
            }
            row.left += menu.px(9);
            row.right -= menu.px(8);
            SetTextColor(
                dc,
                if command.is_some() {
                    0xf4f4f4
                } else {
                    0x9a9a9a
                },
            );
            let wide: Vec<_> = label.encode_utf16().collect();
            DrawTextW(
                dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut row,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
        SelectObject(dc, previous);
        DeleteObject(font);
        DeleteObject(hover);
        EndPaint(hwnd, &ps);
    }
}

#[test]
fn keyboard_skips_disabled_rows_and_like_keeps_its_track() {
    let mut menu = Menu {
        rows: menu_rows(TrayMenuSnapshot {
            track_title: Some("Title".into()),
            like_target: Some(42),
            ..Default::default()
        }),
        scale: 1.5,
        selected: None,
        command: None,
    };
    menu.step(true);
    assert_eq!(menu.selected, Some(1));
    assert_eq!(menu.hit(24, menu.row_top(0) + 1), None);
    let like = menu.hit(24, menu.row_top(5) + 1).unwrap();
    assert_eq!(menu.rows[like].1, Some(TrayCommand::LikeCurrentTrack(42)));
}
