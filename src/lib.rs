//! Corral library: shared core, GUI runtime, and CLI for agent/script auto-sorting.

pub mod app;
pub mod cli;
pub mod config;
pub mod desktop;
pub mod desktop_model;
pub mod dialogs;
pub mod dnd;
pub mod fence;
pub mod file_store;
pub mod icons;
pub mod layout;
pub mod link_store;
pub mod menu;
pub mod native;
pub mod render;
pub mod shell;
pub mod tray;
pub mod util;

use std::ffi::c_void;
use std::path::PathBuf;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Entry point for the GUI executable (`corral.exe`).
///
/// Command line:
/// - `--config <file>`: uses a different settings file
/// - `--quit`: asks the running Corral to exit cleanly
/// - `--reload`: asks the running Corral to reload `config.json` live
pub fn run_gui() {
    let args: Vec<String> = std::env::args().collect();
    let quit_requested = args.iter().any(|a| a == "--quit");
    let reload_requested = args.iter().any(|a| a == "--reload");
    let config_path = args.windows(2).find(|w| w[0] == "--config").map(|w| PathBuf::from(&w[1]));

    unsafe {
        // one Corral per Windows session
        let _mutex = CreateMutexW(None, true, w!("Corral.SingleInstance"));
        let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
        if already_running {
            if quit_requested {
                cli::signal_quit();
            } else if reload_requested {
                cli::signal_reload();
            }
            return;
        }
        if quit_requested || reload_requested {
            return; // nothing is running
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
    start_ipc_listener(msg_hwnd);
    app.start();

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(app);
    app::clear_app();
}

/// Listens for `Corral.Quit` (clean exit) and `Corral.Reload` (live config reload from `corral-cli`).
fn start_ipc_listener(msg_hwnd: HWND) {
    unsafe {
        let Ok(quit_ev) = CreateEventW(None, false, false, w!("Corral.Quit")) else { return };
        let reload_ev = CreateEventW(None, false, false, w!("Corral.Reload")).ok();
        let (q_raw, r_raw, hwnd) = (
            quit_ev.0 as isize,
            reload_ev.map(|h| h.0 as isize).unwrap_or(0),
            msg_hwnd.0 as isize,
        );
        std::thread::spawn(move || {
            let quit = HANDLE(q_raw as *mut c_void);
            if r_raw == 0 {
                if WaitForSingleObject(quit, INFINITE) == WAIT_OBJECT_0 {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), tray::WM_APP_QUIT, WPARAM(0), LPARAM(0));
                }
                let _ = CloseHandle(quit);
                return;
            }
            let reload = HANDLE(r_raw as *mut c_void);
            let handles = [quit, reload];
            loop {
                let r = WaitForMultipleObjects(&handles, false, INFINITE);
                if r.0 == WAIT_OBJECT_0.0 {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), tray::WM_APP_QUIT, WPARAM(0), LPARAM(0));
                    break;
                } else if r.0 == WAIT_OBJECT_0.0 + 1 {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut c_void)), tray::WM_APP_RELOAD, WPARAM(0), LPARAM(0));
                } else {
                    break;
                }
            }
            let _ = CloseHandle(quit);
            let _ = CloseHandle(reload);
        });
    }
}
