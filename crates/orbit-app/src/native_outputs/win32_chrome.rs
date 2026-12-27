//! The title bar of a windowed output: an owned window that Windows draws over the top of the picture while the
//! pointer is on the output, so the output itself never moves or resizes.
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{Dwm::*, Gdi::ClientToScreen},
        UI::{
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi},
            Input::KeyboardAndMouse::ReleaseCapture,
            WindowsAndMessaging::*,
        },
    },
};

pub(super) const TIMER_ID: usize = 0x4f52;
pub(super) const CLASS: PCWSTR = w!("PresenterOrbitOutputBar");
const STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0);
// The dialog frame style keeps the default application icon out of the bar.
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_NOACTIVATE.0 | WS_EX_DLGMODALFRAME.0);

pub(super) unsafe fn create(
    owner: HWND,
    title: PCWSTR,
    instance: HINSTANCE,
) -> windows::core::Result<HWND> {
    let bar = CreateWindowExW(
        EX_STYLE,
        CLASS,
        title,
        STYLE,
        0,
        0,
        0,
        0,
        Some(owner),
        None,
        Some(instance),
        None,
    )?;
    let dark: i32 = 1;
    DwmSetWindowAttribute(
        bar,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        (&raw const dark).cast(),
        size_of_val(&dark) as u32,
    )?;
    // Square corners keep the bar flush with the picture. Windows 10 has no rounded corners and rejects this.
    let corners = DWMWCP_DONOTROUND;
    for window in [owner, bar] {
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corners).cast(),
            size_of_val(&corners) as u32,
        );
    }
    Ok(bar)
}

/// Shows the bar while the pointer is on the output or on the bar itself, and hides it otherwise.
pub(super) fn refresh(owner: HWND, bar: HWND) {
    let result = unsafe {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor).and_then(|()| {
            let hovered = GetAncestor(WindowFromPoint(cursor), GA_ROOT);
            if hovered != owner && hovered != bar {
                let _ = ShowWindow(bar, SW_HIDE);
                return Ok(());
            }
            let appearing = !IsWindowVisible(bar).as_bool();
            place(owner, bar, SWP_SHOWWINDOW)?;
            if appearing {
                // The bar never takes focus; draw its title and buttons at full contrast anyway.
                DefWindowProcW(bar, WM_NCACTIVATE, WPARAM(1), LPARAM(0));
            }
            Ok(())
        })
    };
    if let Err(error) = result {
        eprintln!("[output-window-chrome] {error}");
    }
}

/// Keeps a visible bar on the output while the output moves or resizes.
pub(super) fn follow(owner: HWND, bar: HWND) {
    if unsafe { IsWindowVisible(bar) }.as_bool() {
        if let Err(error) = unsafe { place(owner, bar, SET_WINDOW_POS_FLAGS(0)) } {
            eprintln!("[output-window-chrome] {error}");
        }
    }
}

unsafe fn place(owner: HWND, bar: HWND, flags: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
    let mut client = RECT::default();
    GetClientRect(owner, &mut client)?;
    let mut origin = POINT::default();
    if !ClientToScreen(owner, &mut origin).as_bool() {
        return Err(windows::core::Error::from_win32());
    }
    let mut frame = RECT::default();
    AdjustWindowRectExForDpi(&mut frame, STYLE, false, EX_STYLE, GetDpiForWindow(owner))?;
    // Windows leaves the side and bottom frame invisible, so the visible bar needs that much extra width.
    SetWindowPos(
        bar,
        None,
        origin.x + frame.left,
        origin.y,
        client.right + frame.right - frame.left,
        frame.bottom - frame.top,
        SWP_NOZORDER | SWP_NOACTIVATE | flags,
    )
}

/// The outer rectangle of an output for a client rectangle, matching `calculate_client`.
pub(super) unsafe fn outer_rect(
    client: RECT,
    style: WINDOW_STYLE,
    ex: WINDOW_EX_STYLE,
    dpi: u32,
) -> windows::core::Result<RECT> {
    let mut outer = client;
    AdjustWindowRectExForDpi(&mut outer, style, false, ex, dpi)?;
    outer.top = client.top;
    Ok(outer)
}

/// Gives the area of the native title bar to the picture.
pub(super) unsafe fn calculate_client(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Both forms of the message start with the window rectangle.
    let rect = lparam.0 as *mut RECT;
    let RECT { left, top, .. } = *rect;
    let result = DefWindowProcW(hwnd, WM_NCCALCSIZE, wparam, lparam);
    (*rect).top = top;
    // A maximized window extends past the monitor by its frame on every side.
    if IsZoomed(hwnd).as_bool() {
        (*rect).top += (*rect).left - left;
    }
    result
}

/// Windows draws the bar and tracks its buttons; every action goes to the output that owns it.
pub(super) unsafe extern "system" fn bar_proc(
    bar: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Ok(owner) = GetWindow(bar, GW_OWNER) else {
        return DefWindowProcW(bar, message, wparam, lparam);
    };
    let hit = wparam.0 as u32;
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => {
            let result = DefWindowProcW(bar, message, wparam, lparam);
            let mut bounds = RECT::default();
            // The bar covers the top edge of the output, so it also offers that edge for resizing.
            if result.0 == HTCAPTION as isize
                && !IsZoomed(owner).as_bool()
                && GetWindowRect(bar, &mut bounds).is_ok()
            {
                let y = (lparam.0 >> 16) as i16 as i32;
                if y < bounds.top + GetSystemMetricsForDpi(SM_CYSIZEFRAME, GetDpiForWindow(bar)) {
                    return LRESULT(HTTOP as isize);
                }
            }
            return result;
        }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if hit == HTCAPTION || hit == HTTOP => {
            let _ = ReleaseCapture();
            let _ = SetForegroundWindow(owner);
            let _ = if message == WM_NCLBUTTONDBLCLK && hit == HTCAPTION {
                PostMessageW(
                    Some(bar),
                    WM_SYSCOMMAND,
                    WPARAM(SC_MAXIMIZE as usize),
                    lparam,
                )
            } else {
                PostMessageW(Some(owner), WM_NCLBUTTONDOWN, wparam, lparam)
            };
            return LRESULT(0);
        }
        WM_SYSCOMMAND => {
            let restore = hit & 0xfff0 == SC_MAXIMIZE && IsZoomed(owner).as_bool();
            let command = if restore {
                WPARAM(SC_RESTORE as usize)
            } else {
                wparam
            };
            let _ = PostMessageW(Some(owner), message, command, lparam);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(bar, message, wparam, lparam)
}
