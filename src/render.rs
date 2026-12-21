//! Drawing. Each fence is rendered with Direct2D + DirectWrite into a 32-bit premultiplied DIB and shown with
//! `UpdateLayeredWindow` (the only approach that gave real per-pixel alpha *and* the acrylic backdrop; see
//! examples/spike.rs for the experiment).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::*;
use windows_numerics::Vector2;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::icons::IconImage;

#[derive(Clone, Copy, Debug)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
        Color { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
    }
    pub const fn white(a: f32) -> Color {
        Color::rgba(255, 255, 255, a)
    }
    pub const fn black(a: f32) -> Color {
        Color::rgba(0, 0, 0, a)
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.r, g: self.g, b: self.b, a: self.a }
    }
}

pub fn rf(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

pub fn rect_f(r: crate::util::Rect) -> D2D_RECT_F {
    rf(r.left as f32, r.top as f32, r.right as f32, r.bottom as f32)
}

pub const WEIGHT_NORMAL: i32 = 400;
pub const WEIGHT_SEMIBOLD: i32 = 600;

type FormatKey = (i32, i32, bool, bool, bool); // size*100, weight, centered, wraps, vertically centered

pub struct Gfx {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    rt: RefCell<ID2D1DCRenderTarget>,
    /// Bumped when the render target is recreated; cached bitmaps from an older generation are stale.
    pub generation: Cell<u32>,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
}

fn make_render_target(d2d: &ID2D1Factory) -> Result<ID2D1DCRenderTarget> {
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    unsafe { d2d.CreateDCRenderTarget(&props) }
}

impl Gfx {
    pub fn new() -> Result<Gfx> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let rt = make_render_target(&d2d)?;
            Ok(Gfx { d2d, dw, rt: RefCell::new(rt), generation: Cell::new(0), formats: RefCell::new(HashMap::new()) })
        }
    }

    fn format(&self, size_px: f32, weight: i32, center: bool, wrap: bool, vcenter: bool) -> IDWriteTextFormat {
        let key = ((size_px * 100.0) as i32, weight, center, wrap, vcenter);
        if let Some(f) = self.formats.borrow().get(&key) {
            return f.clone();
        }
        unsafe {
            let f = self
                .dw
                .CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size_px,
                    w!("en-us"),
                )
                .expect("CreateTextFormat");
            let _ = f.SetTextAlignment(if center { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING });
            let _ = f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            if vcenter {
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
            if !wrap {
                if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&f) {
                    let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                    let _ = f.SetTrimming(&trimming, &sign);
                }
            }
            self.formats.borrow_mut().insert(key, f.clone());
            f
        }
    }

    /// Starts a frame on `hdc` (a memory DC holding a top-down 32-bit DIB of size w x h).
    pub fn begin(&self, hdc: HDC, w: i32, h: i32) -> Result<Painter<'_>> {
        let rt = self.rt.borrow().clone();
        unsafe {
            rt.BindDC(hdc, &RECT { left: 0, top: 0, right: w, bottom: h })?;
            rt.BeginDraw();
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            // Alpha 2 (not 0): fully transparent pixels are click-through on a layered window; 2/255 avoids
            // any float->u8 truncation to 0 while remaining visually imperceptible.
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 2.0 / 255.0 }));
            match rt.CreateSolidColorBrush(&Color::white(1.0).d2d(), None) {
                Ok(brush) => Ok(Painter { gfx: self, rt, brush }),
                Err(e) => {
                    let _ = rt.EndDraw(None, None);
                    Err(e)
                }
            }
        }
    }

    pub(crate) fn recreate(&self) {
        if let Ok(rt) = make_render_target(&self.d2d) {
            *self.rt.borrow_mut() = rt;
            self.generation.set(self.generation.get() + 1);
        }
    }
}

pub struct Painter<'a> {
    gfx: &'a Gfx,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
}

impl Painter<'_> {
    fn color(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&c.d2d()) };
        &self.brush
    }

    pub fn fill_rect(&self, r: D2D_RECT_F, c: Color) {
        unsafe { self.rt.FillRectangle(&r, self.color(c)) };
    }

    pub fn stroke_rect(&self, r: D2D_RECT_F, width: f32, c: Color) {
        unsafe { self.rt.DrawRectangle(&r, self.color(c), width, None) };
    }

    pub fn fill_round(&self, r: D2D_RECT_F, radius: f32, c: Color) {
        unsafe { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, self.color(c)) };
    }

    pub fn stroke_round(&self, r: D2D_RECT_F, radius: f32, width: f32, c: Color) {
        unsafe {
            self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, self.color(c), width, None)
        };
    }

    pub fn push_clip(&self, r: D2D_RECT_F) {
        unsafe { self.rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    pub fn pop_clip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() };
    }

    /// Draws `text` inside `r`, clipped to it. `wrap` lets it flow onto several lines; otherwise it is one
    /// line cut off with an ellipsis.
    pub fn text(&self, text: &str, r: D2D_RECT_F, size_px: f32, weight: i32, c: Color, center: bool, wrap: bool, vcenter: bool) {
        let w: Vec<u16> = text.encode_utf16().collect();
        if w.is_empty() {
            return;
        }
        let fmt = self.gfx.format(size_px, weight, center, wrap, vcenter);
        unsafe {
            if let Ok(layout) = self.gfx.dw.CreateTextLayout(&w, &fmt, (r.right - r.left).max(1.0), (r.bottom - r.top).max(1.0)) {
                self.rt.DrawTextLayout(
                    Vector2 { X: r.left, Y: r.top },
                    &layout,
                    self.color(c),
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    }

    /// Shortens `text` with an ellipsis until it fits in `max_lines` lines of width `width`.
    pub fn fit_lines(&self, text: &str, width: f32, size_px: f32, max_lines: u32) -> String {
        let fmt = self.gfx.format(size_px, WEIGHT_NORMAL, true, true, false);
        let lines = |s: &str| -> u32 {
            let w: Vec<u16> = s.encode_utf16().collect();
            unsafe {
                self.gfx
                    .dw
                    .CreateTextLayout(&w, &fmt, width.max(1.0), 10_000.0)
                    .ok()
                    .and_then(|l| {
                        let mut m = DWRITE_TEXT_METRICS::default();
                        l.GetMetrics(&mut m).ok().map(|_| m.lineCount)
                    })
                    .unwrap_or(1)
            }
        };
        if lines(text) <= max_lines {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            let candidate: String = chars[..mid].iter().collect::<String>() + "…";
            if lines(&candidate) <= max_lines {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        chars[..lo].iter().collect::<String>() + "…"
    }

    pub fn bitmap(&self, img: &IconImage, dest: D2D_RECT_F) {
        let generation = self.gfx.generation.get();
        let mut slot = img.bitmap.borrow_mut();
        if slot.as_ref().map_or(true, |(g, _)| *g != generation) {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let made = unsafe {
                self.rt.CreateBitmap(
                    D2D_SIZE_U { width: img.w as u32, height: img.h as u32 },
                    Some(img.bgra.as_ptr() as *const c_void),
                    img.w as u32 * 4,
                    &props,
                )
            };
            *slot = made.ok().map(|b| (generation, b));
        }
        if let Some((_, bmp)) = slot.as_ref() {
            unsafe { self.rt.DrawBitmap(bmp, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
        }
    }

    /// Ends the frame. False means the device was lost and the frame should be drawn again.
    pub fn finish(self) -> bool {
        let r = unsafe { self.rt.EndDraw(None, None) };
        match r {
            Ok(()) => true,
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                self.gfx.recreate();
                false
            }
            Err(_) => true,
        }
    }
}

// ---------------------------------------------------------------------------------------------------------

/// A 32-bit top-down DIB selected into a memory DC: what a fence is drawn into before being shown.
pub struct Surface {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub w: i32,
    pub h: i32,
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Option<Surface> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            if dc.is_invalid() {
                return None;
            }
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
            let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bmp.into());
            Some(Surface { dc, bmp, old, w, h })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Shows the surface as the window's contents at (x, y). The window takes the surface's size.
/// Returns true if `UpdateLayeredWindow` succeeded.
pub fn present(hwnd: HWND, surface: &Surface, x: i32, y: i32) -> bool {
    unsafe {
        let screen = GetDC(None);
        let pos = POINT { x, y };
        let size = SIZE { cx: surface.w, cy: surface.h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let res = UpdateLayeredWindow(hwnd, Some(screen), Some(&pos), Some(&size), Some(surface.dc), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
        ReleaseDC(None, screen);
        if let Err(e) = res {
            crate::config::log(&format!("UpdateLayeredWindow failed ({}x{} at {},{}): {e}", surface.w, surface.h, x, y));
            false
        } else {
            true
        }
    }
}
