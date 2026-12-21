//! The real desktop: showing/hiding its icons, and noticing a double-click on empty desktop space.
//!
//! The double-click detector is a low-level mouse hook. The hook callback does only cheap checks; the question
//! "is that an icon?" is answered on a short-lived thread with UI Automation and the result is posted back.

use std::cell::Cell;
use std::ffi::c_void;
use windows::core::{w, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetDoubleClickTime, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_DESKTOP_CLICK: u32 = WM_APP + 4;

// ---- the icon layer --------------------------------------------------------------------------------------------

fn find_listview() -> HWND {
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).unwrap_or_default();
        let mut defview = FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), None).unwrap_or_default();
        if defview.is_invalid() {
            unsafe extern "system" fn find(top: HWND, data: LPARAM) -> BOOL {
                let found = &mut *(data.0 as *mut HWND);
                if let Ok(d) = FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), None) {
                    *found = d;
                    return BOOL(0); // stop
                }
                BOOL(1)
            }
            let mut found = HWND::default();
            let _ = EnumWindows(Some(find), LPARAM(&mut found as *mut HWND as isize));
            defview = found;
        }
        if defview.is_invalid() {
            return HWND::default();
        }
        FindWindowExW(Some(defview), None, w!("SysListView32"), None).unwrap_or_default()
    }
}

pub fn icons_visible() -> bool {
    let lv = find_listview();
    lv.is_invalid() || unsafe { IsWindowVisible(lv) }.as_bool()
}

pub fn set_icons_visible(visible: bool) {
    let lv = find_listview();
    if !lv.is_invalid() {
        unsafe {
            let _ = ShowWindow(lv, if visible { SW_SHOW } else { SW_HIDE });
        }
    }
}

// ---- is this point bare desktop? ---------------------------------------------------------------------------------

fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// True over the wallpaper or the desktop icon list (not another window).
pub fn is_desktop_surface(pt: POINT) -> bool {
    let h = unsafe { WindowFromPoint(pt) };
    if h.is_invalid() {
        return false;
    }
    let lv = find_listview();
    if lv.is_invalid() {
        return class_of(h) == "Progman";
    }
    let defview = unsafe { GetParent(lv) }.unwrap_or_default();
    let host = if defview.is_invalid() { HWND::default() } else { unsafe { GetParent(defview) }.unwrap_or_default() };
    h == lv || h == defview || (!host.is_invalid() && h == host) || class_of(h) == "Progman"
}

/// Asks UI Automation what is under the cursor. Any failure counts as "an icon", so the feature fails safe.
fn is_over_icon(pt: POINT) -> bool {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = (|| -> windows::core::Result<bool> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let element = uia.ElementFromPoint(pt)?;
            Ok(element.CurrentControlType()? == UIA_ListItemControlTypeId)
        })();
        CoUninitialize();
        result.unwrap_or(true)
    }
}

// ---- the hook --------------------------------------------------------------------------------------------------

thread_local! {
    /// (time, x, y) of the previous click that landed on the desktop.
    static LAST: Cell<Option<(u32, i32, i32)>> = const { Cell::new(None) };
    static MSG_WINDOW: Cell<isize> = const { Cell::new(0) };
}

pub struct Hook(HHOOK);

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

/// Installs the hook on the calling (UI) thread. `msg_window` receives `WM_APP_DESKTOP_CLICK`
/// (wParam = 1 if Shift was held).
pub fn install_hook(msg_window: HWND) -> Option<Hook> {
    MSG_WINDOW.with(|m| m.set(msg_window.0 as isize));
    unsafe {
        let hinst: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?.into();
        SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), Some(hinst), 0).ok().map(Hook)
    }
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && wp.0 as u32 == WM_LBUTTONDOWN {
        let info = &*(lp.0 as *const MSLLHOOKSTRUCT);
        on_left_down(info);
    }
    CallNextHookEx(None, code, wp, lp)
}

fn on_left_down(info: &MSLLHOOKSTRUCT) {
    // is the feature on at all?
    let enabled = crate::app::try_app()
        .and_then(|a| a.config.try_borrow().ok().map(|c| c.double_click_mode() != crate::config::DoubleClickMode::Off))
        .unwrap_or(false);
    if !enabled {
        LAST.with(|l| l.set(None));
        return;
    }
    if !is_desktop_surface(info.pt) {
        LAST.with(|l| l.set(None));
        return;
    }

    let (slop_x, slop_y) = unsafe { ((GetSystemMetrics(SM_CXDOUBLECLK) / 2).max(2), (GetSystemMetrics(SM_CYDOUBLECLK) / 2).max(2)) };
    let max_ms = unsafe { GetDoubleClickTime() };
    let is_double = LAST.with(|l| match l.get() {
        Some((t, x, y)) => {
            info.time.wrapping_sub(t) <= max_ms && (info.pt.x - x).abs() <= slop_x && (info.pt.y - y).abs() <= slop_y
        }
        None => false,
    });

    if !is_double {
        LAST.with(|l| l.set(Some((info.time, info.pt.x, info.pt.y))));
        return;
    }
    LAST.with(|l| l.set(None));

    let pt = info.pt;
    // read Shift now, inside the hook, while it still reflects this click
    let shift = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000 != 0;
    let target = MSG_WINDOW.with(|m| m.get());
    std::thread::spawn(move || {
        if !is_over_icon(pt) {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(target as *mut c_void)),
                    WM_APP_DESKTOP_CLICK,
                    WPARAM(shift as usize),
                    LPARAM(0),
                );
            }
        }
    });
}
