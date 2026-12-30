//! The hidden message window (owns the tray icon, the save timer, and receives notifications posted from
//! background threads) and the tray menu.

use crate::app::{app, try_app, COLOR_PRESETS, OPACITY_LEVELS, TIMER_DISPLAY_CHANGE, TIMER_SAVE};
use crate::config::{BlurMode, DoubleClickMode};
use crate::desktop::WM_APP_DESKTOP_CLICK;
use crate::icons::WM_APP_ICON;
use crate::menu::Menu;
use crate::shell;
use crate::util::wide;
use std::cell::Cell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_QUIT: u32 = WM_APP + 3;
pub const WM_APP_RELOAD: u32 = WM_APP + 6;
const TRAY_ID: u32 = 1;

thread_local! {
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

// tray menu command ids
const T_NEW: u32 = 101;
const T_PORTAL: u32 = 102;
const T_ORGANIZE: u32 = 103;
const T_TOGGLE_FENCES: u32 = 104;
const T_HIDE_ICONS: u32 = 105;
const T_LOCK: u32 = 106;
const T_SNAP: u32 = 107;
const T_PEEK: u32 = 108;
const T_DBL_OFF: u32 = 110;
const T_DBL_FENCES: u32 = 111;
const T_DBL_ICONS: u32 = 112;
const T_DBL_BOTH: u32 = 113;
const T_OPACITY_BASE: u32 = 120; // + index
const T_BLUR_OFF: u32 = 130;
const T_BLUR_SOFT: u32 = 131;
const T_BLUR_FROSTED: u32 = 132;
const T_COLOR_BASE: u32 = 140; // + preset index
const T_COLOR_CUSTOM: u32 = 151;
const T_STARTUP: u32 = 160;
const T_SETTINGS: u32 = 161;
const T_FILES: u32 = 163;
const T_REFRESH_ICONS: u32 = 164;
const T_EXIT: u32 = 162;

pub fn create_message_window() -> Option<HWND> {
    unsafe {
        let hinst: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?.into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(msg_proc),
            hInstance: hinst,
            lpszClassName: w!("CorralMessageWindow"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        TASKBAR_CREATED.with(|t| t.set(RegisterWindowMessageW(w!("TaskbarCreated"))));
        // A normal (hidden) top-level window, not message-only: the tray needs it to receive broadcasts and
        // menus need a foreground window that is not one of the no-activate fences.
        CreateWindowExW(WS_EX_TOOLWINDOW, wc.lpszClassName, w!("Corral"), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst), None).ok()
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        ..Default::default()
    };
    for (i, c) in "Corral".encode_utf16().enumerate() {
        nid.szTip[i] = c;
    }
    unsafe {
        let hinst: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default().into();
        let size = GetSystemMetrics(SM_CXSMICON);
        // resource id 1 is the application icon (see resources/corral.rc); the loader picks the closest size
        if let Ok(h) = windows::Win32::UI::WindowsAndMessaging::LoadImageW(
            Some(hinst),
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR | LR_SHARED,
        ) {
            nid.hIcon = HICON(h.0);
        }
    }
    nid
}

pub fn add_tray_icon(hwnd: HWND) {
    let nid = tray_data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        if !nid.hIcon.is_invalid() {
            let _ = DestroyIcon(nid.hIcon);
        }
    }
}

pub fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

unsafe extern "system" fn msg_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_TRAY => {
            match (lp.0 & 0xFFFF) as u32 {
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                WM_LBUTTONDBLCLK => {
                    if let Some(a) = try_app() {
                        a.toggle_fences_visible();
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_ICON => {
            if let Some(a) = try_app() {
                a.on_icons_ready();
            }
            LRESULT(0)
        }
        WM_APP_DESKTOP_CLICK => {
            if let Some(a) = try_app() {
                a.on_desktop_double_click(wp.0 != 0);
            }
            LRESULT(0)
        }
        WM_APP_QUIT => {
            quit(hwnd);
            LRESULT(0)
        }
        WM_APP_RELOAD => {
            if let Some(a) = try_app() {
                a.reload_from_disk();
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_SAVE => {
            if let Some(a) = try_app() {
                a.save_now();
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_DISPLAY_CHANGE => {
            let _ = KillTimer(Some(hwnd), TIMER_DISPLAY_CHANGE);
            if let Some(a) = try_app() {
                a.keep_on_screen();
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Some(a) = try_app() {
                a.schedule_display_reconcile();
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE if wp.0 == SPI_SETWORKAREA.0 as usize => {
            if let Some(a) = try_app() {
                a.schedule_display_reconcile();
            }
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            // Only retry previously failed icons when a new volume/device arrives (DBT_DEVICEARRIVAL = 0x8000).
            // Never wipe already-loaded icons on routine DBT_DEVNODES_CHANGED broadcasts!
            const DBT_DEVICEARRIVAL: usize = 0x8000;
            if wp.0 == DBT_DEVICEARRIVAL {
                if let Some(a) = try_app() {
                    a.retry_failed_icons();
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        m if m == TASKBAR_CREATED.with(|t| t.get()) && m != 0 => {
            add_tray_icon(hwnd); // Explorer restarted
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Saves, puts the desktop icons back, removes the tray icon and ends the message loop.
pub fn quit(hwnd: HWND) {
    if let Some(a) = try_app() {
        a.shutdown();
    }
    remove_tray_icon(hwnd);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn show_menu(hwnd: HWND) {
    let app = app();
    let (hide_icons, locked, snap, peek, mode, opacity, tint, blur) = {
        let c = app.config.borrow();
        (c.hide_desktop_icons, c.locked, c.snap_to_edges, c.peek_on_hover, c.double_click_mode(), c.opacity, c.tint.clone(), c.blur)
    };
    let fences_visible = app.model.get().fences_visible;

    let mut m = Menu::new();
    m.item(T_NEW, "New Corral module", false, true);
    m.item(T_PORTAL, "New folder portal…", false, true);
    m.item(T_ORGANIZE, "Organize desktop into Corral modules…", false, true);
    m.separator();
    m.item(T_TOGGLE_FENCES, if fences_visible { "Hide Corral modules" } else { "Show Corral modules" }, false, true);
    m.item(T_HIDE_ICONS, "Hide desktop icons", hide_icons, true);
    m.item(T_LOCK, "Lock layout", locked, true);
    m.item(T_SNAP, "Snap to edges", snap, true);

    let mut dbl = Menu::new();
    dbl.item(T_DBL_OFF, "Do nothing", mode == DoubleClickMode::Off, true);
    dbl.item(T_DBL_FENCES, "Hide / show Corral modules", mode == DoubleClickMode::Fences, true);
    dbl.item(T_DBL_ICONS, "Hide / show desktop icons", mode == DoubleClickMode::Icons, true);
    dbl.item(T_DBL_BOTH, "Hide / show both", mode == DoubleClickMode::Both, true);
    dbl.separator();
    dbl.item(0, "Shift + double-click: desktop icons only", false, false);
    m.submenu("Double-click on the desktop", dbl);

    m.item(T_PEEK, "Peek when rolled up", peek, true);

    let mut bg = Menu::new();
    bg.item(0, "Blur behind the icons", false, false);
    bg.item(T_BLUR_OFF, "None (clear glass)", blur == BlurMode::Off, true);
    bg.item(T_BLUR_SOFT, "Soft blur", blur == BlurMode::Soft, true);
    bg.item(T_BLUR_FROSTED, "Frosted (acrylic)", blur == BlurMode::Frosted, true);
    bg.separator();
    bg.item(0, "How much color covers it", false, false);
    for (i, (label, value)) in OPACITY_LEVELS.iter().enumerate() {
        bg.item(T_OPACITY_BASE + i as u32, label, (opacity - value).abs() < 8, true);
    }
    m.submenu("Background", bg);

    let mut colors = Menu::new();
    for (i, (name, hex)) in COLOR_PRESETS.iter().enumerate() {
        let rgb = crate::util::parse_hex_color(hex).unwrap_or((0x12, 0x14, 0x1A));
        colors.swatch(T_COLOR_BASE + i as u32, name, rgb, tint.eq_ignore_ascii_case(hex));
    }
    colors.separator();
    colors.item(T_COLOR_CUSTOM, "Custom…", false, true);
    m.submenu("Default color", colors);

    m.item(T_STARTUP, "Start with Windows", shell::start_with_windows(), true);
    m.item(T_REFRESH_ICONS, "Refresh icons", false, true);
    m.separator();
    m.item(T_FILES, "Open folder of moved files", false, true);
    m.item(T_SETTINGS, "Open settings folder", false, true);
    m.item(T_EXIT, "Exit", false, true);

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    app.menu_open.set(true);
    let chosen = m.track(hwnd, pt.x, pt.y, true);
    app.menu_open.set(false);
    if let Some(id) = chosen {
        handle_command(hwnd, id);
    }
}

fn handle_command(hwnd: HWND, id: u32) {
    let app = app();
    match id {
        T_NEW => {
            app.create_fence("New Corral module", None);
        }
        T_PORTAL => app.create_portal(),
        T_ORGANIZE => organize(hwnd),
        T_TOGGLE_FENCES => app.toggle_fences_visible(),
        T_HIDE_ICONS => {
            let now = app.config.borrow().hide_desktop_icons;
            app.set_hide_icons(!now);
        }
        T_LOCK => {
            let now = app.config.borrow().locked;
            app.set_locked(!now);
        }
        T_SNAP => {
            let now = app.config.borrow().snap_to_edges;
            app.set_snap(!now);
        }
        T_PEEK => {
            let now = app.config.borrow().peek_on_hover;
            app.set_peek(!now);
        }
        T_DBL_OFF => app.set_double_click_mode(DoubleClickMode::Off),
        T_DBL_FENCES => app.set_double_click_mode(DoubleClickMode::Fences),
        T_DBL_ICONS => app.set_double_click_mode(DoubleClickMode::Icons),
        T_DBL_BOTH => app.set_double_click_mode(DoubleClickMode::Both),
        T_BLUR_OFF => app.set_blur(BlurMode::Off),
        T_BLUR_SOFT => app.set_blur(BlurMode::Soft),
        T_BLUR_FROSTED => app.set_blur(BlurMode::Frosted),
        i if (T_OPACITY_BASE..T_OPACITY_BASE + OPACITY_LEVELS.len() as u32).contains(&i) => {
            app.set_opacity(OPACITY_LEVELS[(i - T_OPACITY_BASE) as usize].1);
        }
        i if (T_COLOR_BASE..T_COLOR_BASE + COLOR_PRESETS.len() as u32).contains(&i) => {
            app.set_default_tint(COLOR_PRESETS[(i - T_COLOR_BASE) as usize].1);
        }
        T_COLOR_CUSTOM => {
            let current = app.config.borrow().tint.clone();
            if let Some(hex) = shell::pick_color(hwnd, &current) {
                app.set_default_tint(&hex);
            }
        }
        T_STARTUP => shell::set_start_with_windows(!shell::start_with_windows()),
        T_REFRESH_ICONS => app.refresh_icons(),
        T_SETTINGS => shell::open_folder(&app.store.directory()),
        T_FILES => {
            let root = app.files.root().to_path_buf();
            let _ = std::fs::create_dir_all(&root);
            shell::open_folder(&root);
        }
        T_EXIT => quit(hwnd),
        _ => {}
    }
}

fn organize(hwnd: HWND) {
    let app = app();
    let entries = app.desktop_entries();
    if entries.is_empty() {
        let t = wide("There is nothing on the desktop that isn't already in a Corral module.");
        unsafe { MessageBoxW(Some(hwnd), PCWSTR(t.as_ptr()), w!("Corral"), MB_OK) };
        return;
    }
    let text = wide(&format!(
        "Create Corral modules for the {} items on your desktop, grouped by type?\n\n\
         The items are moved off the desktop into Corral's own folder ({}), so the desktop ends up empty. \
         Drag any of them back out onto the desktop or into another Corral module at any time, or use \
         \"Move back to desktop\" from an item's menu. Anything that cannot be moved (for example a shared \
         desktop item) is left where it is and the Corral module points to it. Desktop icons will be hidden so the \
         Corral modules take their place (you can turn that off from this menu).",
        entries.len(),
        app.files.root().display()
    ));
    let answer = unsafe { MessageBoxW(Some(hwnd), PCWSTR(text.as_ptr()), w!("Organize desktop"), MB_OKCANCEL | MB_ICONQUESTION) };
    if answer == IDOK {
        app.organize_desktop(entries);
        app.set_hide_icons(true);
    }
}
