// Rendering spike (throwaway): can a plain Win32 window draw per-pixel-alpha content (Direct2D + DirectWrite)
// while the acrylic backdrop shows through the empty parts?
//
//   spike.exe buffered   -> normal window + DwmExtendFrameIntoClientArea + BeginBufferedPaint (32-bit DIB)
//   spike.exe layered    -> WS_EX_LAYERED + UpdateLayeredWindow(ULW_ALPHA)
//
// Run it for a few seconds, then capture with PrintWindow from outside.
#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::ffi::c_void;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Gfx {
    dw: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
}

thread_local! {
    static GFX: RefCell<Option<Gfx>> = const { RefCell::new(None) };
    static LAYERED: RefCell<bool> = const { RefCell::new(false) };
}

#[repr(C)]
struct AccentPolicy {
    state: i32,
    flags: i32,
    gradient: i32,
    animation: i32,
}
#[repr(C)]
struct WinCompAttrData {
    attr: i32,
    data: *mut c_void,
    size: usize,
}

fn apply_acrylic(hwnd: HWND, r: u8, g: u8, b: u8, a: u8) {
    unsafe {
        let round: i32 = 2;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const _ as *const c_void, 4);
        let none: i32 = -2; // DWMWA_COLOR_NONE 0xFFFFFFFE
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &none as *const _ as *const c_void, 4);
        let m = windows::Win32::UI::Controls::MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);

        let user32 = GetModuleHandleW(w!("user32.dll")).unwrap();
        if let Some(f) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) {
            let f: extern "system" fn(HWND, *mut WinCompAttrData) -> BOOL = std::mem::transmute(f);
            let mut p = AccentPolicy {
                state: 4,
                flags: 0,
                gradient: ((a as i32) << 24) | ((b as i32) << 16) | ((g as i32) << 8) | r as i32,
                animation: 0,
            };
            let mut d = WinCompAttrData { attr: 19, data: &mut p as *mut _ as *mut c_void, size: std::mem::size_of::<AccentPolicy>() };
            let _ = f(hwnd, &mut d);
        }
    }
}

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn draw(hdc: HDC, w: i32, h: i32) {
    GFX.with(|g| {
        let g = g.borrow();
        let gfx = g.as_ref().unwrap();
        unsafe {
            let rc = RECT { left: 0, top: 0, right: w, bottom: h };
            gfx.rt.BindDC(hdc, &rc).unwrap();
            gfx.rt.BeginDraw();
            gfx.rt.Clear(Some(&color(0.0, 0.0, 0.0, 0.0)));

            // 1px faint border and a darker title strip, like the real fence
            let white = gfx.rt.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 0.18), None).unwrap();
            gfx.rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.5, top: 0.5, right: w as f32 - 0.5, bottom: h as f32 - 0.5 }, radiusX: 8.0, radiusY: 8.0 },
                &white, 1.0, None);
            let dark = gfx.rt.CreateSolidColorBrush(&color(0.0, 0.0, 0.0, 0.19), None).unwrap();
            gfx.rt.FillRectangle(&D2D_RECT_F { left: 1.0, top: 1.0, right: w as f32 - 1.0, bottom: 39.0 }, &dark);

            // selected-item highlight (translucent white)
            let hl = gfx.rt.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 0.25), None).unwrap();
            gfx.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 20.0, top: 60.0, right: 140.0, bottom: 170.0 }, radiusX: 7.0, radiusY: 7.0 }, &hl);

            // an icon-like bitmap with real alpha: an orange disc with soft edge on transparent
            let (bw, bh) = (64u32, 64u32);
            let mut px = vec![0u8; (bw * bh * 4) as usize];
            for y in 0..bh {
                for x in 0..bw {
                    let dx = x as f32 - 31.5;
                    let dy = y as f32 - 31.5;
                    let d = (dx * dx + dy * dy).sqrt();
                    let a = (1.0 - ((d - 26.0) / 3.0).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                    let i = ((y * bw + x) * 4) as usize;
                    // premultiplied BGRA
                    px[i] = (60.0 * a) as u8;
                    px[i + 1] = (170.0 * a) as u8;
                    px[i + 2] = (255.0 * a) as u8;
                    px[i + 3] = (255.0 * a) as u8;
                }
            }
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bmp = gfx.rt.CreateBitmap(D2D_SIZE_U { width: bw, height: bh }, Some(px.as_ptr() as *const c_void), bw * 4, &props).unwrap();
            gfx.rt.DrawBitmap(&bmp, Some(&D2D_RECT_F { left: 48.0, top: 68.0, right: 112.0, bottom: 132.0 }), 1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);

            // text, grayscale AA (required for alpha targets)
            gfx.rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let fmt = gfx.dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL, 18.0, w!("en-us")).unwrap();
            fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER).unwrap();
            let title = gfx.dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL, 19.0, w!("en-us")).unwrap();
            title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER).unwrap();
            let shadow = gfx.rt.CreateSolidColorBrush(&color(0.0, 0.0, 0.0, 0.7), None).unwrap();
            let text = gfx.rt.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 1.0), None).unwrap();
            let t: Vec<u16> = "Programs".encode_utf16().collect();
            gfx.rt.DrawText(&t, &title, &D2D_RECT_F { left: 0.0, top: 8.0, right: w as f32, bottom: 38.0 }, &text,
                D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            let l: Vec<u16> = "notepad.exe".encode_utf16().collect();
            gfx.rt.DrawText(&l, &fmt, &D2D_RECT_F { left: 21.0, top: 141.0, right: 141.0, bottom: 170.0 }, &shadow,
                D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            gfx.rt.DrawText(&l, &fmt, &D2D_RECT_F { left: 20.0, top: 140.0, right: 140.0, bottom: 170.0 }, &text,
                D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);

            gfx.rt.EndDraw(None, None).unwrap();
        }
    });
}

fn present_layered(hwnd: HWND) {
    unsafe {
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc).unwrap();
        let (w, h) = (rc.right, rc.bottom);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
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
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(mem), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(mem, dib.into());
        draw(mem, w, h);
        // keep the whole surface hit-testable: alpha 0 pixels are click-through on layered windows
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        for p in px.iter_mut() {
            if (*p >> 24) == 0 {
                *p = 0x0100_0000;
            }
        }
        let mut wr = RECT::default();
        GetWindowRect(hwnd, &mut wr).unwrap();
        let pt = POINT { x: wr.left, y: wr.top };
        let size = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(hwnd, Some(screen), Some(&pt), Some(&size), Some(mem), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA).unwrap();
        SelectObject(mem, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(3), // MA_NOACTIVATE
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let layered = LAYERED.with(|l| *l.borrow());
            if layered {
                present_layered(hwnd);
            } else {
                let mut rc = RECT::default();
                GetClientRect(hwnd, &mut rc).unwrap();
                let mut buf = HDC::default();
                let params = BP_PAINTPARAMS {
                    cbSize: std::mem::size_of::<BP_PAINTPARAMS>() as u32,
                    dwFlags: BPPF_ERASE,
                    prcExclude: std::ptr::null(),
                    pBlendFunction: std::ptr::null(),
                };
                let hbp = BeginBufferedPaint(hdc, &rc, BPBF_TOPDOWNDIB, Some(&params), &mut buf);
                draw(buf, rc.right, rc.bottom);
                let _ = EndBufferedPaint(hbp, true);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // proof the surface is hit-testable: change the title via a message box would activate; just beep-less flag
            SetWindowTextW(hwnd, w!("clicked")).ok();
            LRESULT(0)
        }
        WM_TIMER => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let layered = std::env::args().nth(1).as_deref() == Some("layered");
        LAYERED.with(|l| *l.borrow_mut() = layered);
        let _ = BufferedPaintInit();

        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt = d2d.CreateDCRenderTarget(&props).unwrap();
        GFX.with(|g| *g.borrow_mut() = Some(Gfx { dw, rt }));

        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            lpszClassName: w!("CorralSpike"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if layered {
            ex |= WS_EX_LAYERED;
        }
        let hwnd = CreateWindowExW(ex, w!("CorralSpike"), w!("spike"), WS_POPUP, 560, 140, 440, 270, None, None, Some(hinst), None).unwrap();
        apply_acrylic(hwnd, 0x1B, 0x4F, 0xB8, 140);
        let top = std::env::args().any(|a| a == "top");
        let _ = SetWindowPos(hwnd, Some(if top { HWND_TOPMOST } else { HWND_BOTTOM }), 560, 140, 440, 270, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        if layered {
            present_layered(hwnd);
        }
        SetTimer(Some(hwnd), 1, 9000, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
