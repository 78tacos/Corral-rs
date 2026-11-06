//! Popup menus: a small builder over the Win32 menu API, with colour swatches.

use crate::util::wide;
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Menu {
    hmenu: HMENU,
    bitmaps: Vec<HBITMAP>,
}

impl Menu {
    pub fn new() -> Menu {
        Menu { hmenu: unsafe { CreatePopupMenu() }.expect("CreatePopupMenu"), bitmaps: Vec::new() }
    }

    fn flags(checked: bool, enabled: bool) -> MENU_ITEM_FLAGS {
        let mut f = MF_STRING;
        if checked {
            f |= MF_CHECKED;
        }
        if !enabled {
            f |= MF_GRAYED;
        }
        f
    }

    pub fn item(&mut self, id: u32, text: &str, checked: bool, enabled: bool) -> &mut Self {
        let t = wide(text);
        unsafe {
            let _ = AppendMenuW(self.hmenu, Self::flags(checked, enabled), id as usize, PCWSTR(t.as_ptr()));
        }
        self
    }

    pub fn separator(&mut self) -> &mut Self {
        unsafe {
            let _ = AppendMenuW(self.hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        self
    }

    /// An item with a small square of `rgb` beside the text.
    pub fn swatch(&mut self, id: u32, text: &str, rgb: (u8, u8, u8), checked: bool) -> &mut Self {
        let bitmap = swatch_bitmap(rgb);
        let mut t = wide(text);
        let info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID | MIIM_STRING | MIIM_STATE | MIIM_BITMAP,
            fState: if checked { MFS_CHECKED } else { MFS_UNCHECKED },
            wID: id,
            dwTypeData: windows::core::PWSTR(t.as_mut_ptr()),
            hbmpItem: bitmap,
            ..Default::default()
        };
        unsafe {
            let count = GetMenuItemCount(Some(self.hmenu)).max(0) as u32;
            let _ = InsertMenuItemW(self.hmenu, count, true, &info);
        }
        if !bitmap.is_invalid() {
            self.bitmaps.push(bitmap);
        }
        self
    }

    /// Adds `sub` as a submenu. Its resources now belong to this menu.
    pub fn submenu(&mut self, text: &str, mut sub: Menu) -> &mut Self {
        let t = wide(text);
        unsafe {
            let _ = AppendMenuW(self.hmenu, MF_POPUP | MF_STRING, sub.hmenu.0 as usize, PCWSTR(t.as_ptr()));
        }
        self.bitmaps.append(&mut sub.bitmaps);
        sub.hmenu = HMENU::default(); // ownership moved: do not destroy it when `sub` drops
        self
    }

    /// Shows the menu at screen position (x, y) and returns the chosen id, if any.
    /// `owner` should be a normal (not tool/no-activate) window so the menu dismisses properly.
    pub fn track(self, owner: HWND, x: i32, y: i32, bottom_align: bool) -> Option<u32> {
        unsafe {
            let _ = SetForegroundWindow(owner);
            let mut flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY;
            if bottom_align {
                flags |= TPM_BOTTOMALIGN;
            }
            let chosen = TrackPopupMenu(self.hmenu, flags, x, y, None, owner, None);
            let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
            (chosen.0 > 0).then_some(chosen.0 as u32)
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            if !self.hmenu.is_invalid() {
                let _ = DestroyMenu(self.hmenu); // also destroys submenus
            }
            for b in self.bitmaps.drain(..) {
                let _ = DeleteObject(b.into());
            }
        }
    }
}

fn swatch_bitmap((r, g, b): (u8, u8, u8)) -> HBITMAP {
    let size = (16.0 * crate::shell::system_scale()).round() as i32;
    unsafe {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return HBITMAP::default();
        };
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        let fill = 0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
        let edge = 0xFF80_8080u32;
        for y in 0..size {
            for x in 0..size {
                let border = x == 0 || y == 0 || x == size - 1 || y == size - 1;
                px[(y * size + x) as usize] = if border { edge } else { fill };
            }
        }
        bmp
    }
}
