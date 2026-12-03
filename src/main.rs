//! Corral: desktop fences for Windows.
//!
//! Command line: `--config <file>` uses a different settings file; `--quit` asks the running Corral to exit
//! cleanly (used by the installer). Both are compatible with the earlier .NET build, including the single-instance
//! mutex and quit event names, so either build can replace the other.
#![windows_subsystem = "windows"]

mod app;
mod config;
mod desktop;
mod desktop_model;
mod dialogs;
mod dnd;
mod fence;
mod file_store;
mod icons;
mod layout;
mod link_store;
mod menu;
mod native;
mod render;
mod shell;
mod tray;
mod util;

use std::ffi::c_void;
use std::path::PathBuf;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let quit_requested = args.iter().any(|a| a == "--quit");
    let config_path = args.windows(2).find(|w| w[0] == "--config").map(|w| PathBuf::from(&w[1]));

    unsafe {
        // one Corral per Windows session
        let _mutex = CreateMutexW(None, true, w!("Corral.SingleInstance"));
        let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
        if already_running {
            if quit_requested {
                if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, w!("Corral.Quit")) {
                    let _ = SetEvent(ev);
                    let _ = CloseHandle(ev);
                }
            }
            return;
        }
        if quit_requested {
            return; // nothing is running, nothing to quit
        }

        let _ = OleInitialize(None);
        run(config_path);
        OleUninitialize();
    }
}

fn run(config_path: Option<PathBuf>) {
    let store = config::ConfigStore::new(config_path);
    config::init_log(store.directory().join("corral.log"));

    // If anything goes badly wrong, never leave the user's desktop icons hidden.
    std::panic::set_hook(Box::new(|info| {
        config::log(&format!("panic: {info}"));
        desktop::set_icons_visible(true);
    }));

    let Some(msg_hwnd) = tray::create_message_window() else {
        config::log("could not create the message window");
        return;
    };
    let Some(app) = app::App::new(store, msg_hwnd) else { return };
    app::set_app(app.clone());

    tray::add_tray_icon(msg_hwnd);
    start_quit_listener(msg_hwnd);
    app.start();

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(app);
    app::clear_app();
}

/// `Corral.exe --quit` signals a named event; this thread turns that into a message for the UI thread.
fn start_quit_listener(msg_hwnd: HWND) {
    unsafe {
        let Ok(event) = CreateEventW(None, false, false, w!("Corral.Quit")) else { return };
        let (ev, hwnd) = (event.0 as isize, msg_hwnd.0 as isize);
        std::thread::spawn(move || {
            let event = HANDLE(ev as *mut c_void);
            if WaitForSingleObject(event, INFINITE) == WAIT_OBJECT_0 {
                let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), tray::WM_APP_QUIT, WPARAM(0), LPARAM(0));
            }
        });
    }
}
