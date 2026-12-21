//! Shell icons and thumbnails. Loaded on one background STA thread (shell COM objects need it, and slow paths
//! must never block the UI), cached by (path, pixel size), and handed back to the UI thread as pixels.

use crate::config::log;
use crate::util::{from_wide, wide};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, WIN32_FIND_DATAW};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    ExtractIconExW, IShellItemImageFactory, IShellLinkW, SHCreateItemFromIDList, SHCreateItemFromParsingName,
    SHGetFileInfoW, SHGetImageList, SHGetNameFromIDList, ShellLink, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
    SHGFI_SYSICONINDEX, SHIL_EXTRALARGE, SHIL_JUMBO, SIGDN_DESKTOPABSOLUTEPARSING, SIIGBF, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, LoadImageW, PostMessageW, DI_NORMAL, HICON, IMAGE_ICON, LR_DEFAULTSIZE, LR_LOADFROMFILE,
};

pub const WM_APP_ICON: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

/// Pictures and video get real thumbnails (like the desktop does); everything else gets its icon.
const THUMBNAIL_EXT: [&str; 14] =
    ["png", "jpg", "jpeg", "gif", "bmp", "webp", "heic", "tif", "tiff", "ico", "mp4", "mkv", "mov", "avi"];

/// How long to wait before retrying an icon that failed to load (e.g. a drive waking up).
const RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// Premultiplied BGRA pixels plus the Direct2D bitmap made from them (created lazily on the UI thread).
pub struct IconImage {
    pub w: i32,
    pub h: i32,
    pub bgra: Vec<u8>,
    pub bitmap: RefCell<Option<(u32, ID2D1Bitmap)>>,
}

struct Request {
    path: String,
    px: i32,
}

struct Loaded {
    path: String,
    px: i32,
    image: Option<(i32, i32, Vec<u8>)>,
}

pub struct IconService {
    tx: Sender<Request>,
    thread: Option<std::thread::JoinHandle<()>>,
    rx: Receiver<Loaded>,
    cache: RefCell<HashMap<(String, i32), Rc<IconImage>>>,
    failed: RefCell<HashMap<(String, i32), Instant>>,
    pending: RefCell<HashSet<(String, i32)>>,
}

fn key(path: &str, px: i32) -> (String, i32) {
    (path.to_lowercase(), px)
}

impl IconService {
    /// `notify` is posted `WM_APP_ICON` whenever something new has been loaded.
    pub fn new(notify: HWND) -> IconService {
        let (tx, req_rx) = channel::<Request>();
        let (done_tx, rx) = channel::<Loaded>();
        let notify = notify.0 as isize;
        let thread = std::thread::Builder::new()
            .name("icons".into())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                }
                for req in req_rx {
                    let image = load_icon_pixels(&req.path, req.px);
                    if done_tx.send(Loaded { path: req.path, px: req.px, image }).is_err() {
                        break;
                    }
                    unsafe {
                        let _ = PostMessageW(Some(HWND(notify as *mut c_void)), WM_APP_ICON, WPARAM(0), LPARAM(0));
                    }
                }
                unsafe { CoUninitialize() };
            })
            .expect("icon thread");
        IconService {
            tx,
            thread: Some(thread),
            rx,
            cache: RefCell::new(HashMap::new()),
            failed: RefCell::new(HashMap::new()),
            pending: RefCell::new(HashSet::new()),
        }
    }

    /// The icon if it is ready; otherwise starts loading it and returns None (a redraw follows when it arrives).
    /// Failed icons are never cached permanently: they retry after `RETRY_BACKOFF` or after `clear_cache`.
    pub fn get(&self, path: &str, px: i32) -> Option<Rc<IconImage>> {
        let k = key(path, px);
        if let Some(hit) = self.cache.borrow().get(&k) {
            return Some(hit.clone());
        }
        if let Some(&when) = self.failed.borrow().get(&k) {
            if when.elapsed() < RETRY_BACKOFF {
                return None;
            }
        }
        if self.pending.borrow_mut().insert(k) {
            let _ = self.tx.send(Request { path: path.to_string(), px });
        }
        None
    }

    /// Clears all cached and failed icon entries so everything reloads fresh (e.g. after a drive connects or
    /// when the user asks to refresh icons).
    pub fn clear_cache(&self) {
        self.cache.borrow_mut().clear();
        self.failed.borrow_mut().clear();
    }

    /// Clears cached entries for a specific path across all sizes.
    pub fn invalidate_path(&self, path: &str) {
        let lower = path.to_lowercase();
        self.cache.borrow_mut().retain(|(p, _), _| p != &lower);
        self.failed.borrow_mut().retain(|(p, _), _| p != &lower);
    }

    /// Moves finished icons into the cache. True if anything arrived.
    pub fn pump(&self) -> bool {
        let mut any = false;
        while let Ok(done) = self.rx.try_recv() {
            let k = key(&done.path, done.px);
            self.pending.borrow_mut().remove(&k);
            if let Some((w, h, bgra)) = done.image {
                let img = Rc::new(IconImage { w, h, bgra, bitmap: RefCell::new(None) });
                self.failed.borrow_mut().remove(&k);
                self.cache.borrow_mut().insert(k, img);
                any = true;
            } else {
                self.failed.borrow_mut().insert(k, Instant::now());
            }
        }
        any
    }

    /// Stops the loader thread and waits (briefly) for it, so the process never exits while a shell call is
    /// still running on it.
    pub fn stop(&mut self) {
        // dropping the sender ends the thread's receive loop
        let (dummy, _) = channel::<Request>();
        drop(std::mem::replace(&mut self.tx, dummy));
        if let Some(t) = self.thread.take() {
            for _ in 0..40 {
                if t.is_finished() {
                    let _ = t.join();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

impl Drop for IconService {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Parses `IconFile=` and `IconIndex=` from a `.url` Internet Shortcut file.
pub fn parse_url_icon(content: &str) -> Option<(String, i32)> {
    let mut icon_file: Option<String> = None;
    let mut icon_index: i32 = 0;
    for raw in content.lines() {
        let line = raw.trim();
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("IconFile") && !v.is_empty() {
                icon_file = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("IconIndex") {
                if let Ok(idx) = v.parse::<i32>() {
                    icon_index = idx;
                }
            }
        }
    }
    icon_file.map(|f| (f, icon_index))
}

fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let w = wide(s);
    unsafe {
        let needed = ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), None);
        if needed == 0 {
            return s.to_string();
        }
        let mut buf = vec![0u16; needed as usize + 1];
        let written = ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buf));
        if written == 0 {
            s.to_string()
        } else {
            from_wide(&buf)
        }
    }
}

/// Loads icon pixels for `path` at `px x px` using shortcut-aware resolution and multiple fallbacks.
/// Must be called on a COM-initialized STA thread.
pub fn load_icon_pixels(path: &str, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    let px = px.clamp(16, 256);
    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();

    // 1. `.url` shortcuts (Steam, Epic, browser links): prefer reading IconFile directly when it exists,
    //    because Windows's .url shell icon handler frequently returns a blank page icon for moved/copied .url files.
    if ext == "url" {
        if let Some(img) = load_url_shortcut_icon(path, px) {
            return Some(img);
        }
    }

    // 2. `.lnk` shortcuts: handle UWP / Store / AppX shortcuts (whose direct IShellItemImageFactory call returns
    //    a blank white page!) and shortcuts whose explicit IconLocation points to a missing file.
    if ext == "lnk" {
        if let Some(img) = load_lnk_smart_icon(path, px) {
            return Some(img);
        }
    }

    // 3. Standard IShellItemImageFactory on the path itself (thumbnails for images/video, icon for everything else).
    let flags = if THUMBNAIL_EXT.contains(&ext.as_str()) { SIIGBF(0) } else { SIIGBF_ICONONLY };
    if let Some(img) = load_via_image_factory_path(path, px, flags) {
        return Some(img);
    }
    if flags != SIIGBF(0) {
        if let Some(img) = load_via_image_factory_path(path, px, SIIGBF(0)) {
            return Some(img);
        }
    }
    if let Some(img) = load_via_image_factory_path(path, px, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK) {
        return Some(img);
    }

    // 4. Fallback to system image list / SHGetFileInfoW so an item never loses its icon entirely.
    if let Some(img) = load_via_shgetfileinfo(path, px) {
        return Some(img);
    }

    log(&format!("icon failed for {path}"));
    None
}

fn load_url_shortcut_icon(path: &str, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let (raw_file, icon_index) = parse_url_icon(&text)?;
    let expanded = expand_env(&raw_file);
    let icon_path = Path::new(&expanded);
    if !icon_path.exists() {
        return None;
    }
    let icon_ext = icon_path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if icon_ext == "ico" {
        if let Some(img) = load_ico_file(&expanded, px) {
            return Some(img);
        }
        return load_via_image_factory_path(&expanded, px, SIIGBF(0));
    }
    if let Some(img) = load_extracted_icon(&expanded, icon_index, px) {
        return Some(img);
    }
    load_via_image_factory_path(&expanded, px, SIIGBF_ICONONLY)
}

fn load_lnk_smart_icon(path: &str, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w = wide(path);
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;

        // Check if this is a UWP / Microsoft Store / AppX shortcut via its target IDList.
        // Calling IShellItemImageFactory directly on such a .lnk returns a blank white page;
        // opening `shell:AppsFolder\<AUMID>` returns the real Store app icon.
        if let Ok(pidl) = link.GetIDList() {
            if !pidl.is_null() {
                if let Ok(name_pwstr) = SHGetNameFromIDList(pidl, SIGDN_DESKTOPABSOLUTEPARSING) {
                    let parsed = name_pwstr.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(name_pwstr.0 as *const c_void));
                    if looks_like_aumid(&parsed) {
                        let apps_uri = format!("shell:AppsFolder\\{parsed}");
                        let img = load_via_image_factory_path(&apps_uri, px, SIIGBF_ICONONLY)
                            .or_else(|| load_via_image_factory_path(&apps_uri, px, SIIGBF(0)));
                        CoTaskMemFree(Some(pidl as *const c_void));
                        if img.is_some() {
                            return img;
                        }
                        return None;
                    }
                }
                CoTaskMemFree(Some(pidl as *const c_void));
            }
        }

        // Check the shortcut's explicit IconLocation.
        let mut icon_buf = [0u16; 1024];
        let mut icon_idx = 0i32;
        if link.GetIconLocation(&mut icon_buf, &mut icon_idx).is_ok() {
            let raw_loc = from_wide(&icon_buf);
            let trimmed = raw_loc.trim();
            if !trimmed.is_empty() {
                let expanded = expand_env(trimmed);
                if Path::new(&expanded).exists() {
                    // Explicit icon file exists: let normal shell handling load it (preserving overlays/tweaks),
                    // or extract directly if needed later.
                    if let Some(img) = load_via_image_factory_path(path, px, SIIGBF_ICONONLY) {
                        return Some(img);
                    }
                    if let Some(img) = load_extracted_icon(&expanded, icon_idx, px) {
                        return Some(img);
                    }
                } else {
                    // Broken IconLocation (e.g. moved/deleted .ico file): direct GetImage on the .lnk would
                    // return a blank white page. Fall back to the shortcut's target instead!
                    if let Ok(pidl) = link.GetIDList() {
                        if !pidl.is_null() {
                            let img = load_via_image_factory_pidl(pidl, px, SIIGBF_ICONONLY)
                                .or_else(|| load_via_image_factory_pidl(pidl, px, SIIGBF(0)));
                            CoTaskMemFree(Some(pidl as *const c_void));
                            if img.is_some() {
                                return img;
                            }
                        }
                    }
                    let mut target_buf = [0u16; 1024];
                    let mut find_data = WIN32_FIND_DATAW::default();
                    if link.GetPath(&mut target_buf, &mut find_data, 0).is_ok() {
                        let target = from_wide(&target_buf);
                        if !target.trim().is_empty() && Path::new(&target).exists() {
                            if let Some(img) = load_via_image_factory_path(&target, px, SIIGBF_ICONONLY) {
                                return Some(img);
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

/// True for Windows Store / AppX Application User Model IDs like `Facebook.Muse_8xx8rvfyw5nnt!App`.
pub fn looks_like_aumid(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.contains('\\') || s.contains('/') || s.contains(':') {
        return false;
    }
    matches!(s.split_once('!'), Some((pkg, app)) if !pkg.is_empty() && !app.is_empty())
}

fn load_via_image_factory_path(path: &str, px: i32, flags: SIIGBF) -> Option<(i32, i32, Vec<u8>)> {
    unsafe {
        let w = wide(path);
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let hbm = factory.GetImage(SIZE { cx: px, cy: px }, flags).ok()?;
        let pixels = read_pixels(hbm);
        let _ = DeleteObject(hbm.into());
        pixels
    }
}

unsafe fn load_via_image_factory_pidl(
    pidl: *const windows::Win32::UI::Shell::Common::ITEMIDLIST,
    px: i32,
    flags: SIIGBF,
) -> Option<(i32, i32, Vec<u8>)> {
    let factory: IShellItemImageFactory = SHCreateItemFromIDList(pidl).ok()?;
    let hbm = factory.GetImage(SIZE { cx: px, cy: px }, flags).ok()?;
    let pixels = read_pixels(hbm);
    let _ = DeleteObject(hbm.into());
    pixels
}

fn load_ico_file(path: &str, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    unsafe {
        let w = wide(path);
        let h = LoadImageW(None, PCWSTR(w.as_ptr()), IMAGE_ICON, px, px, LR_LOADFROMFILE | LR_DEFAULTSIZE).ok()?;
        let hicon = HICON(h.0);
        let pixels = render_hicon(hicon, px);
        let _ = DestroyIcon(hicon);
        pixels
    }
}

fn load_extracted_icon(path: &str, index: i32, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    unsafe {
        let w = wide(path);
        let mut large = HICON::default();
        let count = ExtractIconExW(PCWSTR(w.as_ptr()), index, Some(&mut large), None, 1);
        if count == 0 || large.is_invalid() {
            return None;
        }
        let pixels = render_hicon(large, px);
        let _ = DestroyIcon(large);
        pixels
    }
}

fn load_via_shgetfileinfo(path: &str, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    unsafe {
        let w = wide(path);
        let mut sfi = SHFILEINFOW::default();
        let r = SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        );
        if r != 0 {
            let list_id = if px > 48 { SHIL_JUMBO } else { SHIL_EXTRALARGE };
            if let Ok(list) = SHGetImageList::<IImageList>(list_id as i32) {
                if let Ok(hicon) = list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) {
                    if !hicon.is_invalid() {
                        let pixels = render_hicon(hicon, px);
                        let _ = DestroyIcon(hicon);
                        if pixels.is_some() {
                            return pixels;
                        }
                    }
                }
            }
        }
        // Final fallback: SHGFI_ICON | SHGFI_LARGEICON
        let mut sfi2 = SHFILEINFOW::default();
        let r2 = SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi2),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if r2 != 0 && !sfi2.hIcon.is_invalid() {
            let pixels = render_hicon(sfi2.hIcon, px);
            let _ = DestroyIcon(sfi2.hIcon);
            return pixels;
        }
    }
    None
}

/// Renders an HICON onto a clean 32-bit top-down BGRA DIB and converts it to premultiplied BGRA.
unsafe fn render_hicon(hicon: HICON, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    let px = px.clamp(16, 256);
    let screen = GetDC(None);
    let dc = CreateCompatibleDC(Some(screen));
    ReleaseDC(None, screen);
    if dc.is_invalid() {
        return None;
    }
    let bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: px,
            biHeight: -px,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(dc);
        return None;
    };
    let old = SelectObject(dc, bmp.into());
    let byte_len = (px * px * 4) as usize;
    std::ptr::write_bytes(bits as *mut u8, 0, byte_len);

    let ok = DrawIconEx(dc, 0, 0, hicon, px, px, 0, None, DI_NORMAL).is_ok();
    let mut pixels = vec![0u8; byte_len];
    if ok {
        std::ptr::copy_nonoverlapping(bits as *const u8, pixels.as_mut_ptr(), byte_len);
    }

    SelectObject(dc, old);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(dc);
    if !ok {
        return None;
    }
    normalize_bgra(&mut pixels);
    if pixels.chunks_exact(4).all(|p| p[3] == 0) {
        return None;
    }
    Some((px, px, pixels))
}

/// Ensures BGRA pixels are valid premultiplied alpha for Direct2D (`r,g,b <= a`).
/// Handles opaque bitmaps whose alpha channel is all zero and straight-alpha bitmaps from DrawIconEx/Shell.
pub fn normalize_bgra(pixels: &mut [u8]) {
    if pixels.is_empty() {
        return;
    }
    let any_alpha = pixels.chunks_exact(4).any(|p| p[3] != 0);
    if !any_alpha {
        // Legacy 32-bit bitmap with no alpha channel at all: treat non-black or all pixels as opaque.
        for p in pixels.chunks_exact_mut(4) {
            p[3] = 255;
        }
        return;
    }
    // Check if the buffer looks like straight (non-premultiplied) alpha vs already premultiplied.
    let mut semi_count = 0usize;
    let mut viol_count = 0usize;
    for p in pixels.chunks_exact(4) {
        let a = p[3];
        if a > 0 && a < 255 {
            semi_count += 1;
            if p[0] > a || p[1] > a || p[2] > a {
                viol_count += 1;
            }
        }
    }
    if semi_count > 0 && viol_count * 4 > semi_count {
        // Straight alpha: premultiply every channel.
        for p in pixels.chunks_exact_mut(4) {
            let a = p[3] as u32;
            p[0] = ((p[0] as u32 * a + 127) / 255) as u8;
            p[1] = ((p[1] as u32 * a + 127) / 255) as u8;
            p[2] = ((p[2] as u32 * a + 127) / 255) as u8;
        }
    } else {
        // Already premultiplied: clamp any minor rounding overshoots so Direct2D never gets invalid values.
        for p in pixels.chunks_exact_mut(4) {
            let a = p[3];
            if p[0] > a {
                p[0] = a;
            }
            if p[1] > a {
                p[1] = a;
            }
            if p[2] > a {
                p[2] = a;
            }
        }
    }
}

/// HBITMAP -> top-down 32-bit BGRA (premultiplied).
unsafe fn read_pixels(hbm: HBITMAP) -> Option<(i32, i32, Vec<u8>)> {
    let mut bm = BITMAP::default();
    if GetObjectW(hbm.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight);
    if w <= 0 || h <= 0 {
        return None;
    }
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let mut pixels = vec![0u8; len];
    let dc = GetDC(None);
    let lines = GetDIBits(dc, hbm, 0, h as u32, Some(pixels.as_mut_ptr() as *mut c_void), &mut bmi, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    if lines == 0 {
        return None;
    }
    normalize_bgra(&mut pixels);
    Some((w, h, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link_store::tests::{com, make_lnk, temp_dir};

    #[test]
    fn parses_url_icon_entries() {
        let ini = "[InternetShortcut]\r\nURL=steam://rungameid/123\r\nIconFile=C:\\Games\\a.ico\r\nIconIndex=2\r\n";
        assert_eq!(parse_url_icon(ini), Some(("C:\\Games\\a.ico".to_string(), 2)));
        assert_eq!(parse_url_icon("[InternetShortcut]\r\nURL=https://example.com\r\n"), None);
    }

    #[test]
    fn recognizes_aumid_strings() {
        assert!(looks_like_aumid("Facebook.Muse_8xx8rvfyw5nnt!App"));
        assert!(looks_like_aumid("Microsoft.MinecraftUWP_8wekyb3d8bbwe!App"));
        assert!(!looks_like_aumid("C:\\Windows\\notepad.exe"));
        assert!(!looks_like_aumid("notepad.exe"));
        assert!(!looks_like_aumid("!App"));
        assert!(!looks_like_aumid("Pkg!"));
    }

    #[test]
    fn normalize_bgra_handles_opaque_straight_and_premul() {
        // All-zero alpha -> treated as opaque
        let mut opaque = vec![10, 20, 30, 0, 40, 50, 60, 0];
        normalize_bgra(&mut opaque);
        assert_eq!(opaque, vec![10, 20, 30, 255, 40, 50, 60, 255]);

        // Straight alpha -> premultiplied
        let mut straight = vec![255, 255, 255, 128, 200, 100, 50, 128];
        normalize_bgra(&mut straight);
        assert!(straight[0] <= straight[3] && straight[1] <= straight[3] && straight[2] <= straight[3]);
        assert!((straight[0] as i32 - 128).abs() <= 1);

        // Premultiplied with 1-off rounding -> clamped cleanly
        let mut premul = vec![10, 20, 30, 100, 101, 20, 30, 100, 50, 50, 50, 100, 50, 50, 50, 100, 50, 50, 50, 100];
        normalize_bgra(&mut premul);
        assert_eq!(premul[4], 100);
    }

    #[test]
    fn loads_real_icon_for_lnk_and_url() {
        com();
        let dir = temp_dir("iconload");
        let notepad = format!("{}\\notepad.exe", std::env::var("WINDIR").unwrap());
        let lnk = make_lnk(&dir, "Note.lnk", &notepad);
        let (w, h, px) = load_icon_pixels(&lnk, 48).expect("lnk icon should load");
        assert!(w > 0 && h > 0 && px.len() == (w * h * 4) as usize);
        assert!(px.chunks_exact(4).any(|p| p[3] > 0));

        // .url pointing IconFile to notepad.exe
        let url_path = dir.join("Test.url");
        std::fs::write(&url_path, format!("[InternetShortcut]\r\nURL=https://example.com\r\nIconFile={notepad}\r\nIconIndex=0\r\n")).unwrap();
        let (w2, h2, px2) = load_icon_pixels(&url_path.to_string_lossy(), 48).expect("url icon should load");
        assert!(w2 > 0 && h2 > 0 && px2.len() == (w2 * h2 * 4) as usize);
        assert!(px2.chunks_exact(4).any(|p| p[3] > 0));
    }

    #[test]
    fn lnk_with_missing_icon_location_falls_back_to_target() {
        com();
        let dir = temp_dir("iconbrokenloc");
        let notepad = format!("{}\\notepad.exe", std::env::var("WINDIR").unwrap());
        let lnk_path = dir.join("BrokenIcon.lnk");
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let t = wide(&notepad);
            link.SetPath(PCWSTR(t.as_ptr())).unwrap();
            let bad_ico = wide("C:\\nonexistent_folder_xyz\\missing.ico");
            link.SetIconLocation(PCWSTR(bad_ico.as_ptr()), 0).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            let p = crate::util::wide_path(&lnk_path);
            file.Save(PCWSTR(p.as_ptr()), true).unwrap();
        }
        let (w, h, px) = load_icon_pixels(&lnk_path.to_string_lossy(), 48).expect("fallback icon should load");
        assert!(w > 0 && h > 0);
        // Notepad icon has way more unique colors than the 10-color blank document icon
        let unique: HashSet<u32> = px.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        assert!(unique.len() > 20, "expected real target icon, got only {} unique colors", unique.len());
    }
}
