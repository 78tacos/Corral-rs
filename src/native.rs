//! Raw Win32 pieces that have no safe wrapper: the acrylic backdrop (an undocumented user32 export) and a few
//! window-style helpers.

use std::ffi::c_void;
use windows::core::{s, w, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Controls::MARGINS;

#[repr(C)]
struct AccentPolicy {
    state: i32,
    flags: i32,
    /// 0xAABBGGRR
    gradient: i32,
    animation: i32,
}

#[repr(C)]
struct WindowCompositionAttributeData {
    attribute: i32,
    data: *mut c_void,
    size: usize,
}

type SetWindowCompositionAttributeFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttributeData) -> BOOL;

/// Gives the window rounded corners, no DWM border, and an acrylic (blurred, tinted) backdrop.
/// `alpha` is how strongly the tint covers the blur. Quietly does less on Windows builds that lack a piece.
pub fn apply_glass(hwnd: HWND, r: u8, g: u8, b: u8, alpha: u8, blur: crate::config::BlurMode) {
    unsafe {
        let round: i32 = 2; // DWMWCP_ROUND
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(33), &round as *const _ as *const c_void, 4);
        let no_border: i32 = -2; // DWMWA_COLOR_NONE (0xFFFFFFFE)
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(34), &no_border as *const _ as *const c_void, 4);
        let margins = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else { return };
        let Some(proc) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else { return };
        let set: SetWindowCompositionAttributeFn = std::mem::transmute(proc);
        let mut policy = AccentPolicy {
            state: match blur {
                crate::config::BlurMode::Off => 0,    // ACCENT_DISABLED: the fence paints its own tint
                crate::config::BlurMode::Soft => 3,   // ACCENT_ENABLE_BLURBEHIND
                crate::config::BlurMode::Frosted => 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
            },
            flags: 0,
            gradient: ((alpha as i32) << 24) | ((b as i32) << 16) | ((g as i32) << 8) | r as i32,
            animation: 0,
        };
        let mut data = WindowCompositionAttributeData {
            attribute: 19, // WCA_ACCENT_POLICY
            data: &mut policy as *mut _ as *mut c_void,
            size: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = set(hwnd, &mut data);
    }
}
