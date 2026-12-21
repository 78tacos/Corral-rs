//! The rename prompt: a small modal window made of native controls (there is no built-in "ask for a line of text").

use crate::shell;
use crate::util::{from_wide, wide};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{EM_LIMITTEXT, EM_SETSEL};
use windows::Win32::UI::HiDpi::SystemParametersInfoForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

const ID_OK: i32 = 1;
const ID_CANCEL: i32 = 2;
const ID_EDIT: i32 = 100;

struct State {
    edit: HWND,
    font: HFONT,
    done: bool,
    result: Option<String>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static IN_DIALOG: Cell<bool> = const { Cell::new(false) };
}

/// Asks for one line of text. None if cancelled.
pub fn input_dialog(owner: Option<HWND>, title: &str, prompt: &str, initial: &str) -> Option<String> {
    if IN_DIALOG.with(|d| d.get()) {
        return None;
    }
    IN_DIALOG.with(|d| d.set(true));
    let _reset = scopeguard_reset();
    unsafe {
        let hinst: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?.into();
        let class = w!("CorralInputDialog");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut c_void),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc); // fails harmlessly if already registered

        let scale = shell::system_scale();
        let px = |v: i32| (v as f32 * scale).round() as i32;
        let (cw, ch) = (px(380), px(150));
        let work = shell::cursor_pos()
            .and_then(|(cx, cy)| shell::monitor_for_point(cx, cy))
            .map(|m| m.work)
            .unwrap_or_else(shell::primary_work_area);
        let t = wide(title);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_DLGMODALFRAME,
            class,
            PCWSTR(t.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            work.left + (work.width() - cw) / 2,
            work.top + (work.height() - ch) / 3,
            cw,
            ch,
            owner,
            None,
            Some(hinst),
            None,
        )
        .ok()?;

        // Segoe UI at the system's message-font size
        let mut ncm = NONCLIENTMETRICSW { cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
        let dpi = (scale * 96.0) as u32;
        let _ = SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, ncm.cbSize, Some(&mut ncm as *mut _ as *mut c_void), 0, dpi);
        let font = CreateFontIndirectW(&ncm.lfMessageFont);

        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let (cw, ch) = (client.right, client.bottom);
        let pad = px(16);
        let child = |class: PCWSTR, text: &str, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, x, y, w, h, id: i32| -> HWND {
            let txt = wide(text);
            CreateWindowExW(
                ex,
                class,
                PCWSTR(txt.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                w,
                h,
                Some(hwnd),
                Some(HMENU(id as usize as *mut c_void)),
                Some(hinst),
                None,
            )
            .unwrap_or_default()
        };
        let label = child(w!("STATIC"), prompt, WINDOW_STYLE(0), WINDOW_EX_STYLE(0), pad, px(14), cw - 2 * pad, px(20), -1);
        let edit = child(
            w!("EDIT"),
            initial,
            WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            WS_EX_CLIENTEDGE,
            pad,
            px(40),
            cw - 2 * pad,
            px(26),
            ID_EDIT,
        );
        let (bw, bh) = (px(84), px(28));
        let ok = child(w!("BUTTON"), "OK", WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), WINDOW_EX_STYLE(0), cw - pad - 2 * bw - px(8), ch - pad - bh + px(4), bw, bh, ID_OK);
        let cancel = child(w!("BUTTON"), "Cancel", WS_TABSTOP, WINDOW_EX_STYLE(0), cw - pad - bw, ch - pad - bh + px(4), bw, bh, ID_CANCEL);
        for c in [label, edit, ok, cancel] {
            SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
        SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(60)), None);

        STATE.with(|s| *s.borrow_mut() = Some(State { edit, font, done: false, result: None }));

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));

        // our own loop: PostQuitMessage here would end the application's loop too
        let mut msg = MSG::default();
        while !STATE.with(|s| s.borrow().as_ref().map_or(true, |st| st.done)) {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 <= 0 {
                if r.0 == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                break;
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let _ = DestroyWindow(hwnd);
        let state = STATE.with(|s| s.borrow_mut().take());
        if let Some(st) = &state {
            let _ = DeleteObject(st.font.into());
        }
        state.and_then(|s| s.result)
    }
}

struct DialogGuard;
impl Drop for DialogGuard {
    fn drop(&mut self) {
        IN_DIALOG.with(|d| d.set(false));
    }
}
fn scopeguard_reset() -> DialogGuard {
    DialogGuard
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as i32;
            if id == ID_OK {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        let mut buf = [0u16; 128];
                        let n = GetWindowTextW(st.edit, &mut buf);
                        st.result = Some(from_wide(&buf[..n.max(0) as usize]));
                        st.done = true;
                    }
                });
                return LRESULT(0);
            }
            if id == ID_CANCEL {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.done = true;
                    }
                });
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CLOSE => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.done = true;
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
