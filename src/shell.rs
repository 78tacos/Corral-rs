//! Thin wrappers over the shell and system APIs the app needs: names, opening things, pickers, the registry
//! run key, special folders, and monitor geometry.

use crate::util::{from_wide, wide, Rect};
use std::collections::HashSet;
use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::core::{w, BOOL, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// ---- names ---------------------------------------------------------------------------------------------------

/// The name Explorer shows (respects "hide file extensions"); falls back to the file name.
pub fn display_name(path: &str) -> String {
    let w = wide(path);
    let mut info = SHFILEINFOW::default();
    let r = unsafe {
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME,
        )
    };
    if r != 0 && info.szDisplayName[0] != 0 {
        return from_wide(&info.szDisplayName);
    }
    let trimmed = path.trim_end_matches(['\\', '/']);
    Path::new(trimmed)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| trimmed.to_string())
}

// ---- opening things ------------------------------------------------------------------------------------------

/// Opens `path` with its default program (or `verb`, e.g. "runas"). A cancelled UAC prompt is not an error.
pub fn open(path: &str, verb: Option<&str>, owner: HWND) -> std::result::Result<(), String> {
    let file = wide(path);
    let verb_w = verb.map(wide);
    let dir = Path::new(path)
        .parent()
        .filter(|d| !d.as_os_str().is_empty() && d.is_dir() && !Path::new(path).is_dir())
        .map(|d| wide(&d.to_string_lossy()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        hwnd: owner,
        lpVerb: verb_w.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(()),
        Err(e) => Err(e.message()),
    }
}

pub fn show_properties(path: &str, owner: HWND) {
    let file = wide(path);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd: owner,
        lpVerb: w!("properties"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOW.0,
        ..Default::default()
    };
    let _ = unsafe { ShellExecuteExW(&mut info) };
}

/// Opens Explorer with `path` highlighted.
pub fn reveal_in_explorer(path: &str) {
    let w = wide(path);
    unsafe {
        let mut pidl = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).is_ok() && !pidl.is_null() {
            let _ = SHOpenFolderAndSelectItems(pidl, None, 0);
            CoTaskMemFree(Some(pidl as *const c_void));
        }
    }
}

pub fn open_folder(path: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
}

// ---- pickers -------------------------------------------------------------------------------------------------

pub fn pick_folder(owner: HWND, title: &str) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let t = wide(title);
        let _ = dialog.SetTitle(PCWSTR(t.as_ptr()));
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let name: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const c_void));
        s
    }
}

/// The system colour dialog. `current` and the result are `#RRGGBB`.
pub fn pick_color(owner: HWND, current: &str) -> Option<String> {
    let (r, g, b) = crate::util::parse_hex_color(current).unwrap_or((0x12, 0x14, 0x1A));
    let mut custom = [COLORREF(0x00FF_FFFF); 16];
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    if unsafe { ChooseColorW(&mut cc) }.as_bool() {
        let c = cc.rgbResult.0;
        Some(crate::util::hex_color((c & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, ((c >> 16) & 0xFF) as u8))
    } else {
        None
    }
}

// ---- start with Windows --------------------------------------------------------------------------------------

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Corral");

pub fn start_with_windows() -> bool {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_READ, &mut key).is_err() {
            return false;
        }
        let found = RegQueryValueExW(key, RUN_VALUE, None, None, None, None).is_ok();
        let _ = RegCloseKey(key);
        found
    }
}

pub fn set_start_with_windows(on: bool) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, KEY_SET_VALUE, &mut key).is_err() {
            return;
        }
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let value: Vec<u16> = wide(&format!("\"{}\"", exe.display()));
                let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
                let _ = RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(key, RUN_VALUE);
        }
        let _ = RegCloseKey(key);
    }
}

// ---- folders and the desktop ---------------------------------------------------------------------------------

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.map(PathBuf::from)
    }
}

/// The user's desktop folder first, then the shared (all users) one.
pub fn desktop_folders() -> Vec<PathBuf> {
    [known_folder(&FOLDERID_Desktop), known_folder(&FOLDERID_PublicDesktop)].into_iter().flatten().collect()
}

/// `%LOCALAPPDATA%` (machine-local, never roamed or synced), falling back to the roaming folder.
pub fn local_app_data() -> PathBuf {
    known_folder(&FOLDERID_LocalAppData)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Everything on the user's and the shared desktop, as (path, is_folder). Skips hidden and system entries,
/// `desktop.ini`, and anything whose lower-cased path is in `skip`.
pub fn desktop_entries(skip: &HashSet<String>) -> Vec<(String, bool)> {
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    let mut out = Vec::new();
    for folder in desktop_folders() {
        let Ok(rd) = std::fs::read_dir(&folder) else { continue };
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_attributes() & HIDDEN_OR_SYSTEM != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name == "desktop.ini" {
                continue;
            }
            let path = entry.path().to_string_lossy().into_owned();
            if skip.contains(&path.to_lowercase()) {
                continue;
            }
            out.push((path, meta.is_dir()));
        }
    }
    out
}

// ---- monitors and DPI ----------------------------------------------------------------------------------------

/// Metadata for a connected physical display, used to remember and restore fence positions per monitor.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo {
    /// Stable hardware monitor identifier (device interface path from `EnumDisplayDevicesW`),
    /// falling back to `device_name` when unavailable.
    pub id: String,
    /// GDI display name, e.g. `\\.\DISPLAY1`.
    pub device_name: String,
    /// Full monitor rectangle in virtual-desktop physical pixels.
    pub bounds: Rect,
    /// Work area (excluding taskbar) in virtual-desktop physical pixels.
    pub work: Rect,
    /// DPI scale factor (1.0 = 96 dpi).
    pub scale: f32,
    pub is_primary: bool,
}

fn monitor_hardware_id(device_name: &[u16]) -> Option<String> {
    unsafe {
        let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // EDD_GET_DEVICE_INTERFACE_NAME = 1 returns the stable PnP/EDID device path for the physical monitor.
        if EnumDisplayDevicesW(PCWSTR(device_name.as_ptr()), 0, &mut dd, 1).as_bool() {
            let id = from_wide(&dd.DeviceID);
            if !id.trim().is_empty() {
                return Some(id);
            }
        }
        // Fallback without EDD_GET_DEVICE_INTERFACE_NAME
        let mut dd2 = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if EnumDisplayDevicesW(PCWSTR(device_name.as_ptr()), 0, &mut dd2, 0).as_bool() {
            let id = from_wide(&dd2.DeviceID);
            if !id.trim().is_empty() {
                return Some(id);
            }
        }
    }
    None
}

fn monitor_info_from_handle(mon: HMONITOR) -> Option<MonitorInfo> {
    unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(mon, &mut info.monitorInfo as *mut MONITORINFO).as_bool() {
            return None;
        }
        let device_name = from_wide(&info.szDevice);
        let id = monitor_hardware_id(&info.szDevice).unwrap_or_else(|| device_name.clone());
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let scale = if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
            dpi_x as f32 / 96.0
        } else {
            system_scale()
        };
        Some(MonitorInfo {
            id,
            device_name,
            bounds: info.monitorInfo.rcMonitor.into(),
            work: info.monitorInfo.rcWork.into(),
            scale,
            is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
        })
    }
}

pub fn all_monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn collect(mon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<MonitorInfo>);
        if let Some(info) = monitor_info_from_handle(mon) {
            list.push(info);
        }
        TRUE
    }
    let mut list: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// Monitor nearest `rect` (or containing the largest portion of it).
pub fn monitor_for_rect(rect: Rect) -> Option<MonitorInfo> {
    unsafe {
        let r: RECT = rect.into();
        let mon = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
        monitor_info_from_handle(mon)
    }
}

/// Monitor containing or nearest screen point `(x, y)`.
pub fn monitor_for_point(x: i32, y: i32) -> Option<MonitorInfo> {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        monitor_info_from_handle(mon)
    }
}

pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

pub fn primary_work_area() -> Rect {
    let mut r = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    if r.right <= r.left {
        Rect::new(0, 0, 1920, 1040)
    } else {
        r.into()
    }
}

/// Work area (screen minus taskbar) of the monitor nearest `rect`.
pub fn work_area_for(rect: Rect) -> Rect {
    monitor_for_rect(rect).map(|m| m.work).unwrap_or_else(primary_work_area)
}

pub fn all_work_areas() -> Vec<Rect> {
    all_monitors().into_iter().map(|m| m.work).collect()
}

/// Scale factor (1.0 = 96 dpi) for a window.
pub fn scale_for_window(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

pub fn system_scale() -> f32 {
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}
