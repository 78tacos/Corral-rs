//! Small helpers shared by every module: wide strings, rectangles, message-parameter unpacking.

use std::path::Path;
use windows::Win32::Foundation::{LPARAM, RECT};

/// UTF-16, NUL-terminated, for passing to Win32 as `PCWSTR(buf.as_ptr())`.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    wide(&p.to_string_lossy())
}

/// Text up to the first NUL.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Signed X from a mouse message's LPARAM (can be negative on multi-monitor setups).
pub fn x_of(lp: LPARAM) -> i32 {
    (lp.0 as i16) as i32
}

pub fn y_of(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) as i16) as i32
}

/// Integer rectangle in physical pixels. A plain value type so the maths using it can be unit-tested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Rect { left, top, right, bottom }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn offset(&mut self, dx: i32, dy: i32) {
        self.left += dx;
        self.right += dx;
        self.top += dy;
        self.bottom += dy;
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.left < o.right && o.left < self.right && self.top < o.bottom && o.top < self.bottom
    }
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

impl From<Rect> for RECT {
    fn from(r: Rect) -> Self {
        RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

/// `#RRGGBB` (or `RRGGBB`) to bytes. None when it is not a valid colour.
pub fn parse_hex_color(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((r, g, b))
}

pub fn hex_color(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_round_trip_and_nul() {
        let w = wide("héllo");
        assert_eq!(*w.last().unwrap(), 0);
        assert_eq!(from_wide(&w), "héllo");
        assert_eq!(from_wide(&[104, 105, 0, 120]), "hi");
    }

    #[test]
    fn mouse_coordinates_are_signed() {
        let lp = LPARAM(((20u32 << 16) | 0xFFF6) as isize); // x = -10, y = 20
        assert_eq!(x_of(lp), -10);
        assert_eq!(y_of(lp), 20);
    }

    #[test]
    fn colors_parse_and_format() {
        assert_eq!(parse_hex_color("#1B4FB8"), Some((0x1B, 0x4F, 0xB8)));
        assert_eq!(parse_hex_color("12141a"), Some((0x12, 0x14, 0x1A)));
        assert_eq!(parse_hex_color("#12"), None);
        assert_eq!(parse_hex_color("#GGGGGG"), None);
        assert_eq!(hex_color(0x1B, 0x4F, 0xB8), "#1B4FB8");
    }

    #[test]
    fn rect_basics() {
        let mut r = Rect::new(10, 20, 110, 70);
        assert_eq!((r.width(), r.height()), (100, 50));
        r.offset(5, -5);
        assert_eq!(r, Rect::new(15, 15, 115, 65));
        assert!(r.contains(15, 15) && !r.contains(115, 30));
        assert!(r.intersects(&Rect::new(100, 60, 200, 200)));
        assert!(!r.intersects(&Rect::new(115, 0, 200, 200)));
    }
}
