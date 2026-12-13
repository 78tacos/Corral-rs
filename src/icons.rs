//! Shell icons and thumbnails. Loaded on one background STA thread (shell COM objects need it, and slow paths
//! must never block the UI), cached by (path, pixel size), and handed back to the UI thread as pixels.

use crate::config::log;
use crate::util::wide;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_ICON: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

/// Pictures and video get real thumbnails (like the desktop does); everything else gets its icon.
const THUMBNAIL_EXT: [&str; 14] =
    ["png", "jpg", "jpeg", "gif", "bmp", "webp", "heic", "tif", "tiff", "ico", "mp4", "mkv", "mov", "avi"];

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
    cache: RefCell<HashMap<(String, i32), Option<Rc<IconImage>>>>,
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
                    let image = load(&req.path, req.px);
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
        IconService { tx, thread: Some(thread), rx, cache: RefCell::new(HashMap::new()), pending: RefCell::new(HashSet::new()) }
    }

    /// The icon if it is ready; otherwise starts loading it and returns None (a redraw follows when it arrives).
    pub fn get(&self, path: &str, px: i32) -> Option<Rc<IconImage>> {
        let k = key(path, px);
        if let Some(hit) = self.cache.borrow().get(&k) {
            return hit.clone();
        }
        if self.pending.borrow_mut().insert(k) {
            let _ = self.tx.send(Request { path: path.to_string(), px });
        }
        None
    }

    /// Moves finished icons into the cache. True if anything arrived.
    pub fn pump(&self) -> bool {
        let mut any = false;
        while let Ok(done) = self.rx.try_recv() {
            let k = key(&done.path, done.px);
            self.pending.borrow_mut().remove(&k);
            let img = done.image.map(|(w, h, bgra)| Rc::new(IconImage { w, h, bgra, bitmap: RefCell::new(None) }));
            self.cache.borrow_mut().insert(k, img);
            any = true;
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

fn load(path: &str, px: i32) -> Option<(i32, i32, Vec<u8>)> {
    unsafe {
        let w = wide(path);
        let factory: IShellItemImageFactory = match SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) {
            Ok(f) => f,
            Err(_) => return None,
        };
        let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let flags = if THUMBNAIL_EXT.contains(&ext.as_str()) { SIIGBF(0) } else { SIIGBF_ICONONLY };
        let hbm = match factory.GetImage(SIZE { cx: px, cy: px }, flags) {
            Ok(h) => h,
            Err(e) => {
                log(&format!("icon failed for {path}: {e}"));
                return None;
            }
        };
        let pixels = read_pixels(hbm);
        let _ = DeleteObject(hbm.into());
        pixels
    }
}

/// HBITMAP -> top-down 32-bit BGRA (premultiplied, as the shell supplies it).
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
    // Some thumbnail handlers return 32-bit bitmaps with no alpha at all; treat those as opaque.
    if pixels.chunks_exact(4).all(|p| p[3] == 0) {
        for p in pixels.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
    Some((w, h, pixels))
}
