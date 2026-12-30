//! One fence: a layered, no-activate, bottom-of-z-order window that draws itself and handles its own mouse input.

use crate::app::{app, DragPayload, Intake, COLOR_PRESETS, OPACITY_LEVELS};
use crate::config::{log, BlurMode, FenceData};
use crate::dnd;
use crate::layout::{self, DragMode, ListLayout, Zone};
use crate::menu::Menu;
use crate::render::{self, rect_f, rf, Color, Painter, Surface, WEIGHT_NORMAL, WEIGHT_SEMIBOLD};
use crate::shell;
use crate::util::{x_of, y_of, Rect};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::c_void;
use std::rc::Rc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Ole::IDropTarget;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("CorralFence");
const TIMER_UNPEEK: usize = 1;
const TIMER_PORTAL: usize = 2;

pub const WM_APP_PORTAL: u32 = WM_APP + 5;

// context-menu command ids
const CMD_OPEN: u32 = 1;
const CMD_OPEN_WITH: u32 = 2;
const CMD_RUNAS: u32 = 3;
const CMD_LOCATION: u32 = 4;
const CMD_PROPERTIES: u32 = 5;
const CMD_REMOVE_ITEMS: u32 = 6;
const CMD_DELETE_ITEMS: u32 = 7;
const CMD_RENAME_ITEM: u32 = 8;
const CMD_CUT: u32 = 9;
const CMD_COPY: u32 = 109;
const CMD_COPY_PATH: u32 = 110;
const CMD_MOVE_TO_FOLDER: u32 = 111;
const CMD_COPY_TO_FOLDER: u32 = 112;
const CMD_PASTE: u32 = 113;
const CMD_MOVE_FENCE_BASE: u32 = 200; // + index into other regular fences
const CMD_RENAME: u32 = 10;
const CMD_ROLL: u32 = 11;
const CMD_ICON_BASE: u32 = 12; // + 0,1,2 for small/medium/large
const CMD_OPEN_PORTAL: u32 = 15;
const CMD_CHANGE_PORTAL: u32 = 16;
const CMD_SORT: u32 = 17;
const CMD_NEW_FENCE: u32 = 18;
const CMD_NEW_PORTAL: u32 = 19;
const CMD_REMOVE_FENCE: u32 = 20;
const CMD_LOCK: u32 = 21;
const CMD_HIDE_ICONS: u32 = 22;
const CMD_REFRESH_ICONS: u32 = 23;
const CMD_COLOR_DEFAULT: u32 = 30;
const CMD_COLOR_CUSTOM: u32 = 31;
const CMD_COLOR_BASE: u32 = 40; // + preset index
const CMD_TITLE_COLOR_DEFAULT: u32 = 60;
const CMD_TITLE_COLOR_CUSTOM: u32 = 61;
const CMD_TITLE_COLOR_BASE: u32 = 70; // + preset index
const CMD_BLUR_DEFAULT: u32 = 90;
const CMD_BLUR_OFF: u32 = 91;
const CMD_BLUR_SOFT: u32 = 92;
const CMD_BLUR_FROSTED: u32 = 93;
const CMD_OPACITY_DEFAULT: u32 = 95;
const CMD_OPACITY_BASE: u32 = 100; // + opacity preset index
const ICON_SIZES: [(&str, i32); 3] = [("Small", 32), ("Medium", 48), ("Large", 64)];

struct ItemView {
    path: String,
    name: String,
    selected: bool,
    /// (width the label was fitted to, fitted text)
    label: RefCell<(i32, String)>,
}

#[derive(Clone, Copy)]
struct DragState {
    mode: DragMode,
    start_cursor: POINT,
    start_rect: Rect,
}

#[derive(Clone, Copy)]
struct Press {
    index: usize,
    x: i32,
    y: i32,
    /// A plain press on an already-selected item: selection collapses to it on mouse-up unless it was a drag.
    collapse: bool,
}

#[derive(Clone)]
struct MarqueeState {
    start_x: i32,
    /// Content-space Y (`window_y + scroll`) so marquee stays accurate if scrolled.
    start_content_y: i32,
    cur_x: i32,
    cur_content_y: i32,
    /// Becomes true once pointer moves past a small threshold (4px).
    active: bool,
    ctrl: bool,
    shift: bool,
    initial_selection: Vec<bool>,
}

struct FenceUi {
    items: Vec<ItemView>,
    hover: Option<usize>,
    scroll: i32,
    peeking: bool,
    /// Set when manually rolled up so the still-hovering cursor does not immediately pop the fence back open.
    suppress_peek_until_leave: bool,
    /// True while an external or internal OLE drag is hovering over this fence.
    drag_over: bool,
    /// True when the fence's home monitor is disconnected and it is temporarily parked on a visible monitor.
    parked: bool,
    scale: f32,
    drag: Option<DragState>,
    press: Option<Press>,
    thumb_drag: Option<(i32, i32)>, // (start mouse y, start scroll)
    marquee: Option<MarqueeState>,
    tracking_leave: bool,
    anchor: Option<usize>,
    surface: Option<Surface>,
    watcher: Option<PortalWatcher>,
    drop_target: Option<IDropTarget>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RcHandoff {
    Pending,
    OwnedByWindow,
    ReleasedByWindow,
}

pub struct Fence {
    hwnd: Cell<HWND>,
    rc_state: Cell<RcHandoff>,
    pub data: RefCell<FenceData>,
    rect: Cell<Rect>,
    ui: RefCell<FenceUi>,
}

fn register_class() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let hinst: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(fence_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

impl Fence {
    pub fn create(data: FenceData, screen_x: i32, screen_y: i32, parked: bool) -> Option<Rc<Fence>> {
        register_class();
        let init_w = data.width.max(layout::MIN_W);
        let init_h = data.height.max(layout::MIN_EXPANDED_H);
        let rect = Rect::new(screen_x, screen_y, screen_x + init_w, screen_y + init_h);
        let fence = Rc::new(Fence {
            hwnd: Cell::new(HWND::default()),
            rc_state: Cell::new(RcHandoff::Pending),
            data: RefCell::new(data.clone()),
            rect: Cell::new(rect),
            ui: RefCell::new(FenceUi {
                items: Vec::new(),
                hover: None,
                scroll: 0,
                peeking: false,
                suppress_peek_until_leave: false,
                drag_over: false,
                parked,
                scale: 1.0,
                drag: None,
                press: None,
                thumb_drag: None,
                marquee: None,
                tracking_leave: false,
                anchor: None,
                surface: None,
                watcher: None,
                drop_target: None,
            }),
        });

        let hinst: HINSTANCE = unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok()?.into() };
        let raw = Rc::as_ptr(&fence);
        let title = crate::util::wide(&data.title);
        let created = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                CLASS,
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                rect.left,
                rect.top,
                rect.width().max(1),
                rect.height().max(1),
                None,
                None,
                Some(hinst),
                Some(raw as *const c_void),
            )
        };
        let hwnd = match created {
            Ok(h) => h,
            Err(e) => {
                log(&format!("could not create Corral module window: {e}"));
                return None;
            }
        };
        fence.hwnd.set(hwnd);
        fence.ui.borrow_mut().scale = shell::scale_for_window(hwnd);

        // the saved height is the expanded one; a rolled-up fence starts collapsed
        let scale = fence.ui.borrow().scale;
        let h = if data.rolled_up {
            layout::px(layout::ROLLED_H, scale)
        } else {
            data.height.max(layout::px(layout::MIN_EXPANDED_H, scale))
        };
        let r = Rect::new(screen_x, screen_y, screen_x + init_w, screen_y + h);
        fence.rect.set(r);
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE);
        }
        fence.apply_backdrop();
        let target = dnd::register_drop_target(hwnd);
        fence.ui.borrow_mut().drop_target = target;
        fence.reload_items();
        fence.restart_watcher();
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        fence.render();
        Some(fence)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    pub fn rect(&self) -> Rect {
        self.rect.get()
    }

    pub fn is_portal(&self) -> bool {
        self.data.borrow().portal_path.is_some()
    }

    pub fn is_rolled_up(&self) -> bool {
        self.data.borrow().rolled_up
    }

    fn scale(&self) -> f32 {
        self.ui.borrow().scale
    }

    pub fn destroy(&self) {
        let hwnd = self.hwnd.get();
        {
            let mut ui = self.ui.borrow_mut();
            ui.watcher = None;
            ui.drop_target = None;
        }
        dnd::revoke_drop_target(hwnd);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    // ==========================================================================================================
    // Appearance

    pub fn apply_backdrop(&self) {
        let app = app();
        let cfg = app.config.borrow();
        let data = self.data.borrow();
        let hex = data.effective_tint(&cfg);
        let (r, g, b) = crate::util::parse_hex_color(hex).unwrap_or((0x12, 0x14, 0x1A));
        let alpha = (data.effective_opacity(&cfg) * 255 / 100) as u8;
        let blur = data.effective_blur(&cfg);
        crate::native::apply_glass(self.hwnd.get(), r, g, b, alpha, blur);
    }

    pub fn set_visible(&self, visible: bool) {
        unsafe {
            let _ = ShowWindow(self.hwnd.get(), if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        if visible {
            self.render();
        }
    }

    pub fn render(&self) {
        let hwnd = self.hwnd.get();
        let rect = self.rect.get();
        let (w, h) = (rect.width(), rect.height());
        if hwnd.is_invalid() || w <= 0 || h <= 0 {
            return;
        }
        let mut surface = {
            let mut ui = self.ui.borrow_mut();
            match ui.surface.take() {
                Some(s) if s.w == w && s.h == h => s,
                _ => match Surface::new(w, h) {
                    Some(s) => s,
                    None => return,
                },
            }
        };
        let app = app();
        let mut painted = false;
        for _attempt in 0..2 {
            match app.gfx.begin(surface.dc, w, h) {
                Ok(p) => {
                    self.paint(&p, w, h, &app);
                    if p.finish() {
                        painted = true;
                        break;
                    }
                    app.gfx.recreate();
                }
                Err(_) => app.gfx.recreate(),
            }
        }
        if painted && !render::present(hwnd, &surface, rect.left, rect.top) {
            // If UpdateLayeredWindow ever fails, try once with a freshly allocated DIB surface.
            if let Some(fresh) = Surface::new(w, h) {
                surface = fresh;
                if let Ok(p) = app.gfx.begin(surface.dc, w, h) {
                    self.paint(&p, w, h, &app);
                    if p.finish() {
                        let _ = render::present(hwnd, &surface, rect.left, rect.top);
                    }
                }
            }
        }
        self.ui.borrow_mut().surface = Some(surface);
    }

    fn paint(&self, p: &Painter, w: i32, h: i32, app: &crate::app::App) {
        let ui = self.ui.borrow();
        let data = self.data.borrow();
        let s = ui.scale;
        let (wf, hf) = (w as f32, h as f32);

        // With the system blur off or soft blur (DWM ignores GradientColor for state 3), paint the tint ourselves.
        {
            let cfg = app.config.borrow();
            let blur = data.effective_blur(&cfg);
            if matches!(blur, BlurMode::Off | BlurMode::Soft) {
                let hex = data.effective_tint(&cfg);
                let (r, g, b) = crate::util::parse_hex_color(hex).unwrap_or((0x12, 0x14, 0x1A));
                let opacity = data.effective_opacity(&cfg) as f32 / 100.0;
                p.fill_round(rf(0.5, 0.5, wf - 0.5, hf - 0.5), 8.0 * s, Color::rgba(r, g, b, opacity));
            }
        }

        // frame and title strip
        p.stroke_round(rf(0.5, 0.5, wf - 0.5, hf - 0.5), 8.0 * s, 1.0, Color::white(0.18));
        let title_h = layout::px(layout::BORDER + layout::TITLE_H, s) as f32;
        let title_bg = data
            .title_tint
            .as_deref()
            .and_then(crate::util::parse_hex_color)
            .map(|(r, g, b)| Color::rgba(r, g, b, 0.72))
            .unwrap_or_else(|| Color::black(0.19));
        p.push_clip(rf(1.0, 1.0, wf - 1.0, title_h));
        let strip_bottom = if data.rolled_up && !ui.peeking { hf - 1.0 } else { title_h + 10.0 * s };
        p.fill_round(rf(1.0, 1.0, wf - 1.0, strip_bottom), 7.0 * s, title_bg);
        p.pop_clip();
        p.text(
            &data.title,
            rf(10.0 * s, 1.0, wf - 10.0 * s, title_h),
            12.5 * s,
            WEIGHT_SEMIBOLD,
            Color::white(0.95),
            true,
            false,
            true,
        );
        if data.rolled_up && !ui.peeking {
            return;
        }

        let lay = ListLayout::new(w, h, s, data.icon_size, ui.items.len(), ui.scroll);
        if lay.area.height() <= 0 {
            return;
        }

        if ui.items.is_empty() {
            let msg = match &data.portal_path {
                Some(folder) if !std::path::Path::new(folder).is_dir() => "Folder not found — right-click to change folder",
                Some(_) => "This folder is empty",
                None => "Drop files, folders or shortcuts here",
            };
            p.text(msg, rect_f(lay.area), 12.0 * s, WEIGHT_NORMAL, Color::white(0.6), true, true, true);
        }

        p.push_clip(rect_f(lay.area));
        let icon_px = (data.icon_size as f32 * s).round() as i32;
        let request_px = (data.icon_size as f32 * s).ceil() as i32;
        let text_w = (lay.cell_w - layout::px(6, s)) as f32;
        for i in lay.visible_range() {
            let item = &ui.items[i];
            let cell = lay.item_rect(i);
            let inner = rf(
                cell.left as f32 + s,
                cell.top as f32 + s,
                cell.right as f32 - s,
                cell.bottom as f32 - s,
            );
            if item.selected {
                p.fill_round(inner, 5.0 * s, Color::white(0.25));
                p.stroke_round(inner, 5.0 * s, 1.0, Color::white(0.4));
            } else if ui.hover == Some(i) {
                p.fill_round(inner, 5.0 * s, Color::white(0.15));
            }

            let icon_top = cell.top + layout::px(5, s);
            if let Some(img) = app.icons.get(&item.path, request_px) {
                let x = cell.left + (lay.cell_w - icon_px) / 2;
                p.bitmap(&img, rf(x as f32, icon_top as f32, (x + icon_px) as f32, (icon_top + icon_px) as f32));
            }

            let label_top = (icon_top + icon_px + layout::px(3, s)) as f32;
            let label = {
                let mut cached = item.label.borrow_mut();
                if cached.0 != text_w as i32 || cached.1.is_empty() {
                    *cached = (text_w as i32, p.fit_lines(&item.name, text_w, 12.0 * s, 2));
                }
                cached.1.clone()
            };
            let lx = cell.left as f32 + 3.0 * s;
            let box_h = 34.0 * s;
            p.text(&label, rf(lx + s, label_top + s, lx + text_w + s, label_top + box_h + s), 12.0 * s, WEIGHT_NORMAL, Color::black(0.8), true, true, false);
            p.text(&label, rf(lx, label_top, lx + text_w, label_top + box_h), 12.0 * s, WEIGHT_NORMAL, Color::white(1.0), true, true, false);
        }

        // Marquee rubber-band selection box
        if let Some(m) = ui.marquee.as_ref().filter(|m| m.active) {
            let sel = layout::normalized_rect(m.start_x, m.start_content_y - ui.scroll, m.cur_x, m.cur_content_y - ui.scroll);
            if sel.width() > 0 && sel.height() > 0 {
                let r = rf(sel.left as f32 + 0.5, sel.top as f32 + 0.5, sel.right as f32 - 0.5, sel.bottom as f32 - 0.5);
                p.fill_rect(r, Color::rgba(0x33, 0x99, 0xFF, 0.24));
                p.stroke_rect(r, 1.0, Color::rgba(0x55, 0xB5, 0xFF, 0.88));
            }
        }
        p.pop_clip();

        if let Some(thumb) = lay.scrollbar_thumb(s) {
            p.fill_round(rect_f(thumb), 2.0 * s, Color::white(0.45));
        }
    }

    // ==========================================================================================================
    // Size, position, roll-up, monitor parking

    /// Moves/resizes the window to `r` and redraws it.
    fn set_rect(&self, r: Rect) {
        self.rect.set(r);
        unsafe {
            let _ = SetWindowPos(self.hwnd.get(), None, r.left, r.top, r.width(), r.height(), SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW);
        }
        self.clamp_scroll();
        self.render();
    }

    fn effective_height(&self) -> i32 {
        let s = self.scale();
        let data = self.data.borrow();
        let peeking = self.ui.borrow().peeking;
        if data.rolled_up && !peeking {
            layout::px(layout::ROLLED_H, s)
        } else {
            data.height.max(layout::px(layout::MIN_EXPANDED_H, s))
        }
    }

    fn apply_height(&self) {
        let r = self.rect.get();
        let h = self.effective_height();
        self.set_rect(Rect::new(r.left, r.top, r.right, r.top + h));
    }

    /// Copies the on-screen position and home monitor into the saved data (height only while expanded).
    /// When the fence is temporarily parked because its home monitor is unplugged, its saved home monitor
    /// and coordinates are preserved untouched until the user explicitly drags it or the monitor returns.
    pub fn capture_bounds(&self) {
        let (peeking, parked, s) = {
            let ui = self.ui.borrow();
            (ui.peeking, ui.parked, ui.scale)
        };
        if parked {
            return;
        }
        let r = self.rect.get();
        let mut d = self.data.borrow_mut();
        d.x = r.left;
        d.y = r.top;
        d.width = r.width().max(layout::px(layout::MIN_W, s));
        if !d.rolled_up && !peeking {
            d.height = r.height().max(layout::px(layout::MIN_EXPANDED_H, s));
        }
        if let Some(mon) = shell::monitor_for_rect(r) {
            d.monitor_id = Some(mon.id);
            d.monitor_name = Some(mon.device_name);
            d.monitor_x = Some(r.left - mon.work.left);
            d.monitor_y = Some(r.top - mon.work.top);
        }
    }

    /// Temporarily parks this fence at `(x, y)` while its home monitor is disconnected, without overwriting
    /// its remembered home monitor or coordinates.
    pub fn park_at(&self, x: i32, y: i32) {
        self.ui.borrow_mut().parked = true;
        let r = self.rect.get();
        if r.left != x || r.top != y {
            self.set_rect(Rect::new(x, y, x + r.width(), y + r.height()));
        }
    }

    /// Restores this fence onto its home monitor at `(x, y)` (clearing any temporary parked state).
    pub fn restore_to(&self, x: i32, y: i32) {
        self.ui.borrow_mut().parked = false;
        let r = self.rect.get();
        if r.left != x || r.top != y {
            self.set_rect(Rect::new(x, y, x + r.width(), y + r.height()));
            self.ui.borrow_mut().scale = shell::scale_for_window(self.hwnd.get());
            self.apply_height();
        }
    }

    /// Applies updated configuration reloaded from disk (e.g. after `corral-cli` edited `config.json`).
    pub fn apply_external_data(&self, new_data: FenceData, screen_x: i32, screen_y: i32, parked: bool) {
        let old_portal = self.data.borrow().portal_path.clone();
        let title_changed = self.data.borrow().title != new_data.title;
        let new_title = new_data.title.clone();
        let new_w = new_data.width.max(layout::MIN_W);
        let new_portal = new_data.portal_path.clone();
        *self.data.borrow_mut() = new_data;
        {
            let mut ui = self.ui.borrow_mut();
            ui.parked = parked;
            ui.peeking = false;
            ui.suppress_peek_until_leave = false;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd.get()), TIMER_UNPEEK);
        }
        if title_changed {
            let t = crate::util::wide(&new_title);
            unsafe {
                let _ = SetWindowTextW(self.hwnd.get(), PCWSTR(t.as_ptr()));
            }
        }
        let h = self.effective_height();
        self.set_rect(Rect::new(screen_x, screen_y, screen_x + new_w, screen_y + h));
        if old_portal != new_portal {
            self.restart_watcher();
        }
        self.apply_backdrop();
        self.reload_items();
    }

    pub fn toggle_roll_up(&self) {
        if !self.is_rolled_up() {
            self.capture_bounds();
        }
        let now_rolled = {
            let mut d = self.data.borrow_mut();
            d.rolled_up = !d.rolled_up;
            d.rolled_up
        };
        {
            let mut ui = self.ui.borrow_mut();
            ui.peeking = false;
            ui.suppress_peek_until_leave = false;
        }
        let hwnd = self.hwnd.get();
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_UNPEEK);
        }
        if !now_rolled {
            app().raise_above_siblings(self);
        }
        self.apply_height();
        // After shrinking to ROLLED_H, only suppress auto-peek if the cursor is still over the title bar;
        // arm TrackMouseEvent so WM_MOUSELEAVE is guaranteed to clear the flag once the cursor moves away.
        if now_rolled && self.cursor_over_this_fence() {
            let mut ui = self.ui.borrow_mut();
            ui.suppress_peek_until_leave = true;
            if !ui.tracking_leave {
                ui.tracking_leave = true;
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
        }
        app().request_save();
    }

    fn set_peeking(&self, peeking: bool) {
        {
            let mut ui = self.ui.borrow_mut();
            if ui.peeking == peeking {
                return;
            }
            ui.peeking = peeking;
            if !peeking {
                ui.hover = None;
            }
        }
        let hwnd = self.hwnd.get();
        if peeking {
            app().raise_above_siblings(self);
            // Self-rearming watchdog timer guarantees a fence can never get stuck peeking open even if
            // WM_MOUSELEAVE is missed or another window covers the fence.
            unsafe {
                let _ = SetTimer(Some(hwnd), TIMER_UNPEEK, 250, None);
            }
        } else {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_UNPEEK);
            }
        }
        self.apply_height();
    }

    pub fn on_drag_enter(&self) {
        self.ui.borrow_mut().drag_over = true;
        if self.is_rolled_up() && app().config.borrow().peek_on_hover && !self.ui.borrow().peeking {
            self.set_peeking(true);
        }
    }

    pub fn on_drag_leave(&self) {
        self.ui.borrow_mut().drag_over = false;
        self.check_unpeek_after_drag();
    }

    fn clamp_scroll(&self) {
        let r = self.rect.get();
        let (s, count, icon, cur) = {
            let ui = self.ui.borrow();
            (ui.scale, ui.items.len(), self.data.borrow().icon_size, ui.scroll)
        };
        let max = ListLayout::new(r.width(), r.height(), s, icon, count, 0).max_scroll();
        self.ui.borrow_mut().scroll = cur.clamp(0, max);
    }

    fn layout(&self) -> ListLayout {
        let r = self.rect.get();
        let ui = self.ui.borrow();
        ListLayout::new(r.width(), r.height(), ui.scale, self.data.borrow().icon_size, ui.items.len(), ui.scroll)
    }

    /// Where a drop at screen point (x, y) would insert.
    pub fn drop_index_at_screen(&self, x: i32, y: i32) -> usize {
        let r = self.rect.get();
        self.layout().drop_index(x - r.left, y - r.top)
    }

    // ==========================================================================================================
    // Items

    pub fn current_paths(&self) -> Vec<String> {
        let data = self.data.borrow();
        let Some(folder) = &data.portal_path else { return data.items.clone() };
        const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
        use std::os::windows::fs::MetadataExt;
        let Ok(rd) = std::fs::read_dir(folder) else { return Vec::new() };
        let mut entries: Vec<(bool, String, String)> = rd
            .flatten()
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                if m.file_attributes() & HIDDEN_OR_SYSTEM != 0 {
                    return None;
                }
                Some((!m.is_dir(), e.file_name().to_string_lossy().to_lowercase(), e.path().to_string_lossy().into_owned()))
            })
            .collect();
        entries.sort();
        entries.into_iter().map(|(_, _, p)| p).collect()
    }

    pub fn reload_items(&self) {
        let items: Vec<ItemView> = self
            .current_paths()
            .into_iter()
            .map(|path| ItemView { name: shell::display_name(&path), path, selected: false, label: RefCell::new((0, String::new())) })
            .collect();
        {
            let mut ui = self.ui.borrow_mut();
            ui.items = items;
            ui.hover = None;
            ui.anchor = None;
            ui.marquee = None;
        }
        self.clamp_scroll();
        self.render();
    }

    pub fn add_paths(&self, paths: &[String], index: Option<usize>, intake: Intake) {
        if self.is_portal() {
            return;
        }
        let app = app();
        let held = self.data.borrow().items.clone();
        let held_lower: HashSet<String> = held.iter().map(|p| p.to_lowercase()).collect();
        let mut fresh: Vec<String> = Vec::new();
        for src in paths.iter().filter(|p| !p.trim().is_empty()) {
            // If this exact path is already in this fence, don't move or duplicate it.
            if held_lower.contains(&src.to_lowercase()) {
                continue;
            }
            let mut existing = held.clone();
            existing.extend(fresh.iter().cloned());
            // Desktop items are moved into Corral's folder and shortcuts copied into its store, so deleting or
            // moving the original can't break this fence.
            let taken = app.take(src, &existing, intake);
            app.icons.invalidate_path(&taken);
            fresh.push(taken);
        }
        let insert_at = index.unwrap_or(self.data.borrow().items.len()).min(self.data.borrow().items.len());
        let added = layout::insert_new(&mut self.data.borrow_mut().items, &fresh, Some(insert_at));
        if added > 0 {
            self.reload_items();
            // Select the newly added items and scroll them into view so the user immediately sees them land.
            let added_set: HashSet<String> = fresh.iter().map(|p| p.to_lowercase()).collect();
            let mut first_added: Option<usize> = None;
            {
                let mut ui = self.ui.borrow_mut();
                for (i, it) in ui.items.iter_mut().enumerate() {
                    if added_set.contains(&it.path.to_lowercase()) {
                        it.selected = true;
                        if first_added.is_none() {
                            first_added = Some(i);
                        }
                    }
                }
            }
            if let Some(first) = first_added {
                let next_scroll = self.layout().scroll_to_item(first);
                self.ui.borrow_mut().scroll = next_scroll;
            }
            self.render();
            // Save immediately whenever files may have been moved off the desktop, so config.json never lags
            // behind Files/ if Corral exits or crashes.
            app.save_now();
        }
    }

    /// `discard` is true when the items are leaving for good: files Corral moved in go back to the desktop and its
    /// private shortcut copies are recycled. False when they are only moving to another fence.
    pub fn remove_paths(&self, paths: &[String], discard: bool) {
        if self.is_portal() {
            return;
        }
        let set: HashSet<String> = paths.iter().map(|p| p.to_lowercase()).collect();
        self.data.borrow_mut().items.retain(|p| !set.contains(&p.to_lowercase()));
        self.reload_items();
        let app = app();
        let mut stuck: Vec<String> = Vec::new();
        if discard {
            for p in paths {
                if !app.release_if_unused(p) {
                    stuck.push(p.clone());
                }
            }
        }
        if !stuck.is_empty() {
            // the file stays safe in Corral's folder, so keep showing it here rather than losing track of it
            let _ = layout::insert_new(&mut self.data.borrow_mut().items, &stuck, None);
            self.reload_items();
            app.save_now();
            app.warn_stuck(&stuck);
        } else {
            app.save_now();
        }
    }

    /// After a drag out: stored files that Explorer (or another program) moved away no longer exist, so they
    /// no longer belong in this fence. Nothing is deleted here; the files are simply somewhere else now.
    pub fn forget_moved_away(&self, paths: &[String]) {
        if self.is_portal() {
            return;
        }
        let app = app();
        let gone: HashSet<String> =
            paths.iter().filter(|p| app.files.is_stored(p) && !std::path::Path::new(p).exists()).map(|p| p.to_lowercase()).collect();
        if gone.is_empty() {
            return;
        }
        self.data.borrow_mut().items.retain(|p| !gone.contains(&p.to_lowercase()));
        self.reload_items();
        app.save_now();
    }

    /// "Refresh icons": drops entries for files or shortcuts Corral stores that were moved or deleted behind its
    /// back (for example cut out of the Files folder in Explorer). Items that only point elsewhere are kept.
    /// Returns true when something was removed.
    pub fn forget_missing_stored(&self) -> bool {
        if self.is_portal() {
            return false;
        }
        let app = app();
        let gone: HashSet<String> = self
            .data
            .borrow()
            .items
            .iter()
            .filter(|p| (app.files.is_stored(p) || app.links.is_stored(p)) && !std::path::Path::new(p.as_str()).exists())
            .map(|p| p.to_lowercase())
            .collect();
        if gone.is_empty() {
            return false;
        }
        self.data.borrow_mut().items.retain(|p| !gone.contains(&p.to_lowercase()));
        self.reload_items();
        true
    }

    pub fn move_within(&self, paths: &[String], index: usize) {
        layout::move_within(&mut self.data.borrow_mut().items, paths, index);
        self.reload_items();
        app().request_save();
    }

    fn sort_by_name(&self) {
        if self.is_portal() {
            return;
        }
        self.data.borrow_mut().items.sort_by_key(|p| shell::display_name(p).to_lowercase());
        self.reload_items();
        app().request_save();
    }

    fn set_icon_size(&self, size: i32) {
        self.data.borrow_mut().icon_size = size;
        self.reload_items();
        app().request_save();
    }

    pub fn set_title(&self, title: &str) {
        self.data.borrow_mut().title = title.to_string();
        let t = crate::util::wide(title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd.get(), PCWSTR(t.as_ptr()));
        }
        self.render();
        app().request_save();
    }

    pub fn change_portal(&self, path: &str) {
        self.data.borrow_mut().portal_path = Some(path.to_string());
        self.restart_watcher();
        self.reload_items();
        app().request_save();
    }

    /// True when this fence is currently expanded (or peeking) and displays at least one path in `paths_lower`.
    pub fn shows_any_path(&self, paths_lower: &HashSet<String>) -> bool {
        let ui = self.ui.borrow();
        let rolled_closed = self.data.borrow().rolled_up && !ui.peeking;
        if rolled_closed {
            return false;
        }
        ui.items.iter().any(|it| paths_lower.contains(&it.path.to_lowercase()))
    }

    /// Pixel size at which this fence currently requests icons.
    pub fn icon_request_px(&self) -> i32 {
        let s = self.ui.borrow().scale;
        (self.data.borrow().icon_size as f32 * s).ceil() as i32
    }

    fn restart_watcher(&self) {
        let folder = self.data.borrow().portal_path.clone();
        let watcher = folder.filter(|f| std::path::Path::new(f).is_dir()).and_then(|f| PortalWatcher::start(self.hwnd.get(), &f));
        self.ui.borrow_mut().watcher = watcher;
    }

    fn selected_paths(&self) -> Vec<String> {
        self.ui.borrow().items.iter().filter(|i| i.selected).map(|i| i.path.clone()).collect()
    }

    fn select_only(&self, index: Option<usize>) {
        let mut ui = self.ui.borrow_mut();
        for (i, it) in ui.items.iter_mut().enumerate() {
            it.selected = Some(i) == index;
        }
    }

    fn cancel_interactions(&self) {
        let needs_render = {
            let mut ui = self.ui.borrow_mut();
            ui.drag = None;
            ui.thumb_drag = None;
            ui.press = None;
            ui.marquee.take().is_some_and(|m| m.active)
        };
        if needs_render {
            self.render();
        }
    }

    // ==========================================================================================================
    // Messages

    fn handle(self: &Rc<Self>, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_NCHITTEST => Some(LRESULT(HTCLIENT as isize)),
            WM_WINDOWPOSCHANGING => {
                // Fences live on the desktop: never let anything raise us above normal windows.
                let pos = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
                if pos.flags.0 & SWP_NOZORDER.0 == 0 {
                    pos.hwndInsertAfter = HWND_BOTTOM;
                    pos.flags |= SWP_NOACTIVATE;
                }
                Some(LRESULT(0))
            }
            WM_WINDOWPOSCHANGED => {
                let pos = unsafe { &*(lp.0 as *const WINDOWPOS) };
                if pos.flags.0 & SWP_NOMOVE.0 == 0 || pos.flags.0 & SWP_NOSIZE.0 == 0 {
                    let r = Rect::new(pos.x, pos.y, pos.x + pos.cx, pos.y + pos.cy);
                    if r != self.rect.get() && pos.cx > 0 && pos.cy > 0 {
                        self.rect.set(r);
                    }
                }
                None
            }
            WM_DPICHANGED => {
                let r = unsafe { &*(lp.0 as *const RECT) };
                let new_rect: Rect = (*r).into();
                let old_scale = self.ui.borrow().scale;
                let new_scale = shell::scale_for_window(hwnd);
                {
                    let mut ui = self.ui.borrow_mut();
                    ui.scale = new_scale;
                    if let Some(d) = ui.drag.as_mut() {
                        let mut cursor = POINT::default();
                        unsafe {
                            let _ = GetCursorPos(&mut cursor);
                        }
                        d.start_cursor = cursor;
                        d.start_rect = new_rect;
                    }
                }
                if self.data.borrow().rolled_up && old_scale > 0.0 && new_scale > 0.0 {
                    let mut data = self.data.borrow_mut();
                    let min_h = layout::px(layout::MIN_EXPANDED_H, new_scale);
                    data.height = (((data.height as f32) * (new_scale / old_scale)).round() as i32).max(min_h);
                }
                self.rect.set(new_rect);
                unsafe {
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.reload_items();
                Some(LRESULT(0))
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    self.update_cursor();
                    return Some(LRESULT(1));
                }
                None
            }
            WM_LBUTTONDOWN => {
                self.on_left_down(x_of(lp), y_of(lp), wp.0);
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK => {
                self.on_double_click(x_of(lp), y_of(lp));
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                self.on_left_up();
                Some(LRESULT(0))
            }
            WM_CANCELMODE => {
                self.cancel_interactions();
                unsafe {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                }
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                self.cancel_interactions();
                None
            }
            WM_MOUSEMOVE => {
                self.on_mouse_move(x_of(lp), y_of(lp), wp.0);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                {
                    let mut ui = self.ui.borrow_mut();
                    ui.tracking_leave = false;
                    ui.hover = None;
                    ui.suppress_peek_until_leave = false;
                }
                if self.ui.borrow().peeking {
                    unsafe { SetTimer(Some(hwnd), TIMER_UNPEEK, 250, None) };
                }
                self.render();
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as i16) as i32;
                let lay = self.layout();
                let step = lay.cell_h / 2;
                let new = (lay.scroll - delta * step / 120).clamp(0, lay.max_scroll());
                if new != lay.scroll {
                    self.ui.borrow_mut().scroll = new;
                    self.render();
                }
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                self.on_right_click(x_of(lp), y_of(lp));
                Some(LRESULT(0))
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_UNPEEK => {
                        if !self.ui.borrow().peeking {
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_UNPEEK);
                            }
                            return Some(LRESULT(0));
                        }
                        let app = app();
                        let busy = {
                            let ui = self.ui.borrow();
                            ui.drag_over
                                || ui.drag.is_some()
                                || ui.thumb_drag.is_some()
                                || ui.marquee.is_some()
                                || app.current_drag.borrow().is_some()
                                || app.menu_open.get()
                        };
                        if !busy && !self.cursor_over_this_fence() {
                            self.set_peeking(false);
                        }
                    }
                    TIMER_PORTAL => {
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_PORTAL);
                        }
                        self.reload_items();
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_APP_PORTAL => {
                unsafe { SetTimer(Some(hwnd), TIMER_PORTAL, 300, None) }; // coalesce bursts of changes
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    /// True only when the cursor is inside this fence's rectangle AND this fence is the actual window under the
    /// cursor (not covered by another app window).
    fn cursor_over_this_fence(&self) -> bool {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_err() {
                return false;
            }
            if !self.rect.get().contains(pt.x, pt.y) {
                return false;
            }
            WindowFromPoint(pt) == self.hwnd.get()
        }
    }

    fn zone(&self, x: i32, y: i32) -> Zone {
        let r = self.rect.get();
        let (s, peeking) = {
            let ui = self.ui.borrow();
            (ui.scale, ui.peeking)
        };
        let rolled_closed = self.is_rolled_up() && !peeking;
        let title_bottom = layout::px(layout::BORDER + layout::TITLE_H, s);
        let z = layout::zone_at(x, y, r.width(), r.height(), s, rolled_closed);
        match z {
            // No resizing while locked or rolled up (including while peeking on the title bar so
            // double-clicking or dragging the title strip always works reliably).
            Zone::Grip(_) if app().config.borrow().locked || self.is_rolled_up() => {
                if y < title_bottom {
                    Zone::Title
                } else {
                    Zone::Body
                }
            }
            other => other,
        }
    }

    fn update_cursor(&self) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let r = self.rect.get();
        let id = match self.zone(pt.x - r.left, pt.y - r.top) {
            Zone::Grip(DragMode::Resize { left, top, right, bottom }) => match (left, top, right, bottom) {
                (true, true, _, _) | (_, _, true, true) => IDC_SIZENWSE,
                (true, _, _, true) | (_, true, true, _) => IDC_SIZENESW,
                (true, ..) | (_, _, true, _) => IDC_SIZEWE,
                _ => IDC_SIZENS,
            },
            _ => IDC_ARROW,
        };
        unsafe {
            if let Ok(c) = LoadCursorW(None, id) {
                SetCursor(Some(c));
            }
        }
    }

    fn begin_drag(&self, mode: DragMode) {
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
            self.ui.borrow_mut().drag = Some(DragState { mode, start_cursor: cursor, start_rect: self.rect.get() });
            SetCapture(self.hwnd.get());
        }
    }

    fn on_left_down(self: &Rc<Self>, x: i32, y: i32, keys: usize) {
        app().raise_above_siblings(self);
        let locked = app().config.borrow().locked;
        match self.zone(x, y) {
            Zone::Grip(mode) => self.begin_drag(mode),
            Zone::Title => {
                if !locked {
                    self.begin_drag(DragMode::Move);
                }
            }
            Zone::Body => {
                let s = self.scale();
                let lay = self.layout();
                // scroll thumb (with a generous hit area)
                if let Some(thumb) = lay.scrollbar_thumb(s) {
                    let hit = Rect::new(thumb.left - layout::px(6, s), thumb.top, thumb.right + layout::px(3, s), thumb.bottom);
                    if hit.contains(x, y) {
                        let scroll = self.ui.borrow().scroll;
                        self.ui.borrow_mut().thumb_drag = Some((y, scroll));
                        unsafe { SetCapture(self.hwnd.get()) };
                        return;
                    }
                }
                let ctrl = keys & 0x0008 != 0;
                let shift = keys & 0x0004 != 0;
                match lay.hit_item(x, y) {
                    Some(i) => {
                        let was_selected = self.ui.borrow().items[i].selected;
                        if ctrl {
                            self.ui.borrow_mut().items[i].selected = !was_selected;
                            self.ui.borrow_mut().anchor = Some(i);
                        } else if shift {
                            let a = self.ui.borrow().anchor.unwrap_or(i);
                            let (lo, hi) = (a.min(i), a.max(i));
                            let mut ui = self.ui.borrow_mut();
                            for (k, it) in ui.items.iter_mut().enumerate() {
                                it.selected = k >= lo && k <= hi;
                            }
                        } else if !was_selected {
                            self.select_only(Some(i));
                            self.ui.borrow_mut().anchor = Some(i);
                        } else {
                            self.ui.borrow_mut().anchor = Some(i);
                        }
                        self.ui.borrow_mut().press = Some(Press { index: i, x, y, collapse: !ctrl && !shift && was_selected });
                    }
                    None => {
                        // Start a rubber-band marquee selection on empty body space.
                        let (scroll, initial_selection) = {
                            let ui = self.ui.borrow();
                            (ui.scroll, ui.items.iter().map(|it| it.selected).collect::<Vec<bool>>())
                        };
                        if !ctrl && !shift {
                            self.select_only(None);
                        }
                        {
                            let mut ui = self.ui.borrow_mut();
                            ui.press = None;
                            ui.marquee = Some(MarqueeState {
                                start_x: x,
                                start_content_y: y + scroll,
                                cur_x: x,
                                cur_content_y: y + scroll,
                                active: false,
                                ctrl,
                                shift,
                                initial_selection,
                            });
                        }
                        unsafe { SetCapture(self.hwnd.get()) };
                    }
                }
                self.render();
            }
        }
    }

    fn on_left_up(&self) {
        let (was_dragging, press, thumb, had_marquee) = {
            let mut ui = self.ui.borrow_mut();
            let drag = ui.drag.take().is_some();
            if drag {
                // An explicit user drag/resize commits the fence to its new monitor.
                ui.parked = false;
            }
            (
                drag,
                ui.press.take(),
                ui.thumb_drag.take().is_some(),
                ui.marquee.take().is_some(),
            )
        };
        if was_dragging || thumb || had_marquee {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        if was_dragging {
            self.capture_bounds();
            app().request_save();
        }
        if had_marquee {
            self.render();
        }
        if let Some(p) = press {
            if p.collapse {
                self.select_only(Some(p.index));
                self.render();
            }
        }
    }

    fn on_double_click(self: &Rc<Self>, x: i32, y: i32) {
        match self.zone(x, y) {
            Zone::Title => self.toggle_roll_up(),
            Zone::Body => {
                if let Some(i) = self.layout().hit_item(x, y) {
                    let path = self.ui.borrow().items[i].path.clone();
                    launch(&path, None);
                }
            }
            Zone::Grip(_) => {}
        }
    }

    fn on_mouse_move(self: &Rc<Self>, x: i32, y: i32, keys: usize) {
        let hwnd = self.hwnd.get();
        {
            let mut ui = self.ui.borrow_mut();
            if !ui.tracking_leave {
                ui.tracking_leave = true;
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
        }

        // a rolled-up fence opens while you hover it (unless we just rolled it up under the cursor)
        if self.is_rolled_up()
            && app().config.borrow().peek_on_hover
            && !self.ui.borrow().peeking
            && !self.ui.borrow().suppress_peek_until_leave
        {
            self.set_peeking(true);
        }

        let left_down = keys & 0x0001 != 0;
        if !left_down {
            let had_capture_state = {
                let ui = self.ui.borrow();
                ui.drag.is_some() || ui.thumb_drag.is_some() || ui.marquee.is_some() || ui.press.is_some()
            };
            if had_capture_state {
                self.cancel_interactions();
                unsafe {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                }
            }
        }

        // moving or resizing the window
        let drag = self.ui.borrow().drag;
        if let (Some(d), true) = (drag, left_down) {
            let mut cursor = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut cursor);
            }
            let s = self.scale();
            let min_w = layout::px(layout::MIN_W, s);
            let min_h = layout::px(layout::MIN_EXPANDED_H, s);
            let mut r = layout::apply_drag(d.start_rect, d.mode, cursor.x - d.start_cursor.x, cursor.y - d.start_cursor.y, min_w, min_h);
            if app().config.borrow().snap_to_edges {
                r = app().snap_rect(hwnd, r, d.mode, s);
            }
            let resizing_width = matches!(d.mode, DragMode::Resize { left, right, .. } if left || right);
            let resizing_height = matches!(d.mode, DragMode::Resize { top, bottom, .. } if top || bottom);
            if !(resizing_width && r.width() < min_w) && !(resizing_height && r.height() < min_h) {
                self.set_rect(r);
            }
            return;
        }

        // dragging the scroll thumb
        let thumb = self.ui.borrow().thumb_drag;
        if let (Some((start_y, start_scroll)), true) = (thumb, left_down) {
            let lay = self.layout();
            let s = self.scale();
            if let Some(t) = lay.scrollbar_thumb(s) {
                let travel = (lay.area.height() - t.height()).max(1);
                let new = (start_scroll + (y - start_y) * lay.max_scroll() / travel).clamp(0, lay.max_scroll());
                self.ui.borrow_mut().scroll = new;
                self.render();
            }
            return;
        }

        // rubber-band marquee box selection
        let has_marquee = self.ui.borrow().marquee.is_some();
        if has_marquee && left_down {
            let lay = self.layout();
            // Auto-scroll gently if dragging marquee past the top or bottom of the list area
            let mut scroll = self.ui.borrow().scroll;
            if y < lay.area.top && scroll > 0 {
                scroll = (scroll - (lay.area.top - y).min(24)).max(0);
                self.ui.borrow_mut().scroll = scroll;
            } else if y > lay.area.bottom && scroll < lay.max_scroll() {
                scroll = (scroll + (y - lay.area.bottom).min(24)).min(lay.max_scroll());
                self.ui.borrow_mut().scroll = scroll;
            }
            let lay = self.layout();
            let clamped_x = x.clamp(lay.area.left, lay.area.right);
            let clamped_y = y.clamp(lay.area.top, lay.area.bottom);
            let cur_content_y = clamped_y + scroll;
            let update = {
                let mut ui = self.ui.borrow_mut();
                if let Some(m) = ui.marquee.as_mut() {
                    m.cur_x = clamped_x;
                    m.cur_content_y = cur_content_y;
                    if !m.active && ((m.cur_x - m.start_x).abs() >= 4 || (m.cur_content_y - m.start_content_y).abs() >= 4) {
                        m.active = true;
                    }
                    if m.active {
                        let sel = layout::normalized_rect(m.start_x, m.start_content_y - scroll, m.cur_x, m.cur_content_y - scroll);
                        Some((sel, m.ctrl, m.shift, m.initial_selection.clone()))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some((sel, ctrl, shift, initial)) = update {
                let hits: HashSet<usize> = lay.items_in_rect(sel).into_iter().collect();
                {
                    let mut ui = self.ui.borrow_mut();
                    for (i, it) in ui.items.iter_mut().enumerate() {
                        let in_box = hits.contains(&i);
                        let was = initial.get(i).copied().unwrap_or(false);
                        it.selected = if ctrl {
                            was ^ in_box
                        } else if shift {
                            was || in_box
                        } else {
                            in_box
                        };
                    }
                }
                self.render();
            }
            return;
        }

        // starting a drag of items out of the fence
        let press = self.ui.borrow().press;
        if let (Some(p), true) = (press, left_down) {
            let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
            if (x - p.x).abs() >= dx || (y - p.y).abs() >= dy {
                self.ui.borrow_mut().press = None;
                let paths = self.selected_paths();
                if !paths.is_empty() {
                    dnd::start_drag(self, paths);
                    self.render();
                }
                return;
            }
        }

        // hover highlight
        let hover = self.layout().hit_item(x, y);
        if hover != self.ui.borrow().hover {
            self.ui.borrow_mut().hover = hover;
            self.render();
        }
    }

    fn on_right_click(self: &Rc<Self>, x: i32, y: i32) {
        let lay = self.layout();
        match lay.hit_item(x, y) {
            Some(i) if matches!(self.zone(x, y), Zone::Body) => {
                if !self.ui.borrow().items[i].selected {
                    self.select_only(Some(i));
                    self.render();
                }
                self.show_item_menu();
            }
            _ => self.show_fence_menu(),
        }
    }

    // ==========================================================================================================
    // Menus

    pub fn check_unpeek_after_drag(&self) {
        if self.ui.borrow().peeking {
            unsafe {
                let _ = SetTimer(Some(self.hwnd.get()), TIMER_UNPEEK, 250, None);
            }
        }
    }

    fn track(&self, menu: Menu) -> Option<u32> {
        let app = app();
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        app.menu_open.set(true);
        let chosen = menu.track(app.msg_hwnd, pt.x, pt.y, false);
        app.menu_open.set(false);
        if self.ui.borrow().peeking {
            unsafe {
                let _ = SetTimer(Some(self.hwnd.get()), TIMER_UNPEEK, 250, None);
            }
        }
        chosen
    }

    fn show_item_menu(self: &Rc<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let app = app();
        let single = paths.len() == 1;
        let single_exists = single && std::path::Path::new(&paths[0]).exists();
        let single_is_file = single_exists && std::path::Path::new(&paths[0]).is_file();
        let other_fences = if !self.is_portal() { app.other_regular_fences(self.hwnd.get()) } else { Vec::new() };

        let mut m = Menu::new();
        m.item(CMD_OPEN, "Open", false, true);
        m.item(CMD_OPEN_WITH, "Open with…", false, single_is_file);
        m.item(CMD_RUNAS, "Run as administrator", false, single);
        m.item(CMD_LOCATION, "Open file location", false, true);
        m.separator();
        m.item(CMD_CUT, "Cut", false, true);
        m.item(CMD_COPY, "Copy", false, true);
        m.item(CMD_COPY_PATH, if single { "Copy path" } else { "Copy paths" }, false, true);
        m.separator();
        m.item(CMD_RENAME_ITEM, "Rename…", false, single_exists);
        m.item(CMD_MOVE_TO_FOLDER, "Move to folder…", false, true);
        m.item(CMD_COPY_TO_FOLDER, "Copy to folder…", false, true);
        if !other_fences.is_empty() {
            let mut move_sub = Menu::new();
            for (i, (_, title)) in other_fences.iter().enumerate() {
                move_sub.item(CMD_MOVE_FENCE_BASE + i as u32, title, false, true);
            }
            m.submenu("Move to Corral module", move_sub);
        }
        m.separator();
        if !self.is_portal() {
            let stored = paths.iter().filter(|p| app.files.is_stored(p)).count();
            let label = if stored == paths.len() {
                // everything here is a file Corral moved in: removing it puts it back on the desktop
                if single { "Move back to desktop".to_string() } else { format!("Move {} items back to desktop", paths.len()) }
            } else if single {
                "Remove from Corral module".to_string()
            } else {
                format!("Remove {} items from Corral module", paths.len())
            };
            m.item(CMD_REMOVE_ITEMS, &label, false, true);
        }
        let del_label = if single {
            "Delete (Recycle Bin)…".to_string()
        } else {
            format!("Delete {} items (Recycle Bin)…", paths.len())
        };
        m.item(CMD_DELETE_ITEMS, &del_label, false, true);
        m.separator();
        m.item(CMD_PROPERTIES, "Properties", false, single);

        let Some(cmd) = self.track(m) else { return };
        match cmd {
            CMD_OPEN => paths.iter().for_each(|p| launch(p, None)),
            CMD_OPEN_WITH => shell::open_with(&paths[0], app.msg_hwnd),
            CMD_RUNAS => launch(&paths[0], Some("runas")),
            CMD_LOCATION => {
                for p in &paths {
                    // for a shortcut Explorer shows where it points, not the shortcut file itself
                    let target = crate::link_store::resolve_target(p).filter(|t| std::path::Path::new(t).exists());
                    shell::reveal_in_explorer(target.as_deref().unwrap_or(p));
                }
            }
            CMD_CUT => {
                shell::clipboard_copy_files(app.msg_hwnd, &paths, true);
            }
            CMD_COPY => {
                shell::clipboard_copy_files(app.msg_hwnd, &paths, false);
            }
            CMD_COPY_PATH => {
                let text = paths.join("\r\n");
                shell::clipboard_copy_text(app.msg_hwnd, &text);
            }
            CMD_RENAME_ITEM => {
                let initial = shell::rename_initial_text(&paths[0]);
                if let Some(new_name) = crate::dialogs::input_dialog(None, "Rename item", "New name:", &initial) {
                    if let Err(e) = app.rename_item(&paths[0], &new_name) {
                        if e != "Unchanged" {
                            let msg = crate::util::wide(&e);
                            unsafe { MessageBoxW(Some(app.msg_hwnd), PCWSTR(msg.as_ptr()), w!("Corral"), MB_OK | MB_ICONWARNING) };
                        }
                    }
                }
            }
            CMD_MOVE_TO_FOLDER => {
                if let Some(dest) = shell::pick_folder(app.msg_hwnd, "Move selected items to folder") {
                    let failures = app.move_items_to_folder(self, &paths, std::path::Path::new(&dest));
                    if !failures.is_empty() {
                        let detail = failures.iter().take(6).map(|(p, e)| format!("{}: {e}", shell::display_name(p))).collect::<Vec<_>>().join("\n");
                        let msg = crate::util::wide(&format!("Some items could not be moved:\n\n{detail}"));
                        unsafe { MessageBoxW(Some(app.msg_hwnd), PCWSTR(msg.as_ptr()), w!("Corral"), MB_OK | MB_ICONWARNING) };
                    }
                }
            }
            CMD_COPY_TO_FOLDER => {
                if let Some(dest) = shell::pick_folder(app.msg_hwnd, "Copy selected items to folder") {
                    let failures = app.copy_items_to_folder(&paths, std::path::Path::new(&dest));
                    if !failures.is_empty() {
                        let detail = failures.iter().take(6).map(|(p, e)| format!("{}: {e}", shell::display_name(p))).collect::<Vec<_>>().join("\n");
                        let msg = crate::util::wide(&format!("Some items could not be copied:\n\n{detail}"));
                        unsafe { MessageBoxW(Some(app.msg_hwnd), PCWSTR(msg.as_ptr()), w!("Corral"), MB_OK | MB_ICONWARNING) };
                    }
                }
            }
            c if c >= CMD_MOVE_FENCE_BASE && ((c - CMD_MOVE_FENCE_BASE) as usize) < other_fences.len() => {
                let target_hwnd = HWND(other_fences[(c - CMD_MOVE_FENCE_BASE) as usize].0 as *mut c_void);
                if let Some(target) = app.fence_by_hwnd(target_hwnd) {
                    let idx = target.data.borrow().items.len();
                    app.transfer_items(self.hwnd.get().0 as isize, &target, paths, idx);
                }
            }
            CMD_REMOVE_ITEMS => self.remove_paths(&paths, true),
            CMD_DELETE_ITEMS => {
                let prompt = if single {
                    format!("Send \"{}\" to the Recycle Bin?", shell::display_name(&paths[0]))
                } else {
                    let names: Vec<String> = paths.iter().take(6).map(|p| shell::display_name(p)).collect();
                    let more = if paths.len() > names.len() { format!("\n...and {} more", paths.len() - names.len()) } else { String::new() };
                    format!("Send these {} items to the Recycle Bin?\n\n{}{}", paths.len(), names.join("\n"), more)
                };
                let w_prompt = crate::util::wide(&prompt);
                let answer = unsafe { MessageBoxW(Some(app.msg_hwnd), PCWSTR(w_prompt.as_ptr()), w!("Delete"), MB_OKCANCEL | MB_ICONWARNING) };
                if answer == IDOK {
                    let failed = app.delete_items(&paths);
                    if !failed.is_empty() {
                        let names: Vec<String> = failed.iter().take(6).map(|p| shell::display_name(p)).collect();
                        let msg = crate::util::wide(&format!("Could not send to the Recycle Bin:\n\n{}", names.join("\n")));
                        unsafe { MessageBoxW(Some(app.msg_hwnd), PCWSTR(msg.as_ptr()), w!("Corral"), MB_OK | MB_ICONWARNING) };
                    }
                }
            }
            CMD_PROPERTIES => shell::show_properties(&paths[0], HWND::default()),
            _ => {}
        }
    }

    fn show_fence_menu(self: &Rc<Self>) {
        let app = app();
        let (title, rolled, icon_size, tint, opacity, blur, title_tint, portal) = {
            let d = self.data.borrow();
            (
                d.title.clone(),
                d.rolled_up,
                d.icon_size,
                d.tint.clone(),
                d.opacity,
                d.blur,
                d.title_tint.clone(),
                d.portal_path.clone(),
            )
        };
        let (locked, hide_icons, default_tint, default_opacity, default_blur) = {
            let c = app.config.borrow();
            (c.locked, c.hide_desktop_icons, c.tint.clone(), c.opacity, c.blur)
        };

        let mut m = Menu::new();
        m.item(CMD_RENAME, "Rename…", false, true);
        m.item(CMD_ROLL, if rolled { "Unroll" } else { "Roll up" }, false, true);

        let mut sizes = Menu::new();
        for (i, (label, size)) in ICON_SIZES.iter().enumerate() {
            sizes.item(CMD_ICON_BASE + i as u32, label, icon_size == *size, true);
        }
        m.submenu("Icon size", sizes);

        // Per-fence Background submenu (Blur + Opacity)
        let mut bg = Menu::new();
        bg.item(0, "Blur behind the icons", false, false);
        bg.item(CMD_BLUR_DEFAULT, &format!("Default ({})", default_blur.label()), blur.is_none(), true);
        bg.item(CMD_BLUR_OFF, "None (clear glass)", blur == Some(BlurMode::Off), true);
        bg.item(CMD_BLUR_SOFT, "Soft blur", blur == Some(BlurMode::Soft), true);
        bg.item(CMD_BLUR_FROSTED, "Frosted (acrylic)", blur == Some(BlurMode::Frosted), true);
        bg.separator();
        bg.item(0, "How much color covers it", false, false);
        bg.item(CMD_OPACITY_DEFAULT, &format!("Default ({default_opacity}%)"), opacity.is_none(), true);
        for (i, (label, value)) in OPACITY_LEVELS.iter().enumerate() {
            let checked = opacity.is_some_and(|o| (o - value).abs() < 8);
            bg.item(CMD_OPACITY_BASE + i as u32, label, checked, true);
        }
        m.submenu("Background", bg);

        // Per-fence Color submenu
        let rgb = |hex: &str| crate::util::parse_hex_color(hex).unwrap_or((0x12, 0x14, 0x1A));
        let mut colors = Menu::new();
        colors.swatch(CMD_COLOR_DEFAULT, "Default", rgb(&default_tint), tint.is_none());
        colors.separator();
        for (i, (name, hex)) in COLOR_PRESETS.iter().enumerate() {
            let checked = tint.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(hex));
            colors.swatch(CMD_COLOR_BASE + i as u32, name, rgb(hex), checked);
        }
        colors.separator();
        let custom = tint.as_deref().is_some_and(|t| !COLOR_PRESETS.iter().any(|(_, h)| h.eq_ignore_ascii_case(t)));
        colors.item(CMD_COLOR_CUSTOM, "Custom…", custom, true);
        m.submenu("Color", colors);

        // Per-fence Title bar color submenu
        let mut title_colors = Menu::new();
        title_colors.item(CMD_TITLE_COLOR_DEFAULT, "Default", title_tint.is_none(), true);
        title_colors.separator();
        for (i, (name, hex)) in COLOR_PRESETS.iter().enumerate() {
            let checked = title_tint.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(hex));
            title_colors.swatch(CMD_TITLE_COLOR_BASE + i as u32, name, rgb(hex), checked);
        }
        title_colors.separator();
        let custom_title = title_tint.as_deref().is_some_and(|t| !COLOR_PRESETS.iter().any(|(_, h)| h.eq_ignore_ascii_case(t)));
        title_colors.item(CMD_TITLE_COLOR_CUSTOM, "Custom…", custom_title, true);
        m.submenu("Title bar color", title_colors);

        if portal.is_some() {
            m.item(CMD_OPEN_PORTAL, "Open folder", false, true);
            m.item(CMD_CHANGE_PORTAL, "Change folder…", false, true);
        } else {
            m.item(CMD_SORT, "Sort by name", false, true);
        }
        if shell::clipboard_has_files() {
            m.item(CMD_PASTE, "Paste", false, true);
        }
        m.item(CMD_REFRESH_ICONS, "Refresh icons", false, true);
        m.separator();
        m.item(CMD_NEW_FENCE, "New Corral module", false, true);
        m.item(CMD_NEW_PORTAL, "New folder portal…", false, true);
        m.item(CMD_REMOVE_FENCE, "Remove this Corral module", false, true);
        m.separator();
        m.item(CMD_LOCK, "Lock layout", locked, true);
        m.item(CMD_HIDE_ICONS, "Hide desktop icons", hide_icons, true);

        let Some(cmd) = self.track(m) else { return };
        match cmd {
            CMD_RENAME => {
                if let Some(name) = crate::dialogs::input_dialog(None, "Rename Corral module", "Corral module name:", &title) {
                    let name = name.trim().to_string();
                    if !name.is_empty() {
                        self.set_title(&name);
                    }
                }
            }
            CMD_ROLL => self.toggle_roll_up(),
            c if (CMD_ICON_BASE..CMD_ICON_BASE + 3).contains(&c) => self.set_icon_size(ICON_SIZES[(c - CMD_ICON_BASE) as usize].1),
            CMD_BLUR_DEFAULT => app.set_fence_blur(self, None),
            CMD_BLUR_OFF => app.set_fence_blur(self, Some(BlurMode::Off)),
            CMD_BLUR_SOFT => app.set_fence_blur(self, Some(BlurMode::Soft)),
            CMD_BLUR_FROSTED => app.set_fence_blur(self, Some(BlurMode::Frosted)),
            CMD_OPACITY_DEFAULT => app.set_fence_opacity(self, None),
            c if (CMD_OPACITY_BASE..CMD_OPACITY_BASE + OPACITY_LEVELS.len() as u32).contains(&c) => {
                app.set_fence_opacity(self, Some(OPACITY_LEVELS[(c - CMD_OPACITY_BASE) as usize].1));
            }
            CMD_COLOR_DEFAULT => app.set_fence_tint(self, None),
            CMD_COLOR_CUSTOM => {
                if let Some(hex) = shell::pick_color(app.msg_hwnd, tint.as_deref().unwrap_or(&default_tint)) {
                    app.set_fence_tint(self, Some(hex));
                }
            }
            c if (CMD_COLOR_BASE..CMD_COLOR_BASE + COLOR_PRESETS.len() as u32).contains(&c) => {
                app.set_fence_tint(self, Some(COLOR_PRESETS[(c - CMD_COLOR_BASE) as usize].1.to_string()));
            }
            CMD_TITLE_COLOR_DEFAULT => app.set_fence_title_tint(self, None),
            CMD_TITLE_COLOR_CUSTOM => {
                let start = title_tint.as_deref().or(tint.as_deref()).unwrap_or(&default_tint);
                if let Some(hex) = shell::pick_color(app.msg_hwnd, start) {
                    app.set_fence_title_tint(self, Some(hex));
                }
            }
            c if (CMD_TITLE_COLOR_BASE..CMD_TITLE_COLOR_BASE + COLOR_PRESETS.len() as u32).contains(&c) => {
                app.set_fence_title_tint(self, Some(COLOR_PRESETS[(c - CMD_TITLE_COLOR_BASE) as usize].1.to_string()));
            }
            CMD_OPEN_PORTAL => {
                if let Some(p) = &portal {
                    launch(p, None);
                }
            }
            CMD_CHANGE_PORTAL => {
                if let Some(folder) = shell::pick_folder(app.msg_hwnd, "Choose a folder for this portal") {
                    self.change_portal(&folder);
                }
            }
            CMD_SORT => self.sort_by_name(),
            CMD_PASTE => app.paste_into_fence(self),
            CMD_REFRESH_ICONS => {
                let pruned = self.forget_missing_stored();
                for p in self.current_paths() {
                    app.icons.invalidate_path(&p);
                }
                self.render();
                if pruned {
                    app.save_now();
                }
            }
            CMD_NEW_FENCE => {
                app.create_fence("New Corral module", None);
            }
            CMD_NEW_PORTAL => app.create_portal(),
            CMD_REMOVE_FENCE => {
                let text = crate::util::wide(&format!(
                    "Remove the Corral module \"{title}\"?\n\nFiles Corral moved into it go back to your desktop. Shortcut copies it stores go to the Recycle Bin. Files and folders it only points to are not touched."
                ));
                let answer = unsafe { MessageBoxW(Some(app.msg_hwnd), PCWSTR(text.as_ptr()), w!("Corral"), MB_OKCANCEL | MB_ICONQUESTION) };
                if answer == IDOK {
                    app.remove_fence(self);
                }
            }
            CMD_LOCK => app.set_locked(!locked),
            CMD_HIDE_ICONS => app.set_hide_icons(!hide_icons),
            _ => {}
        }
    }
}

/// Opens an item, telling the user (once) if it could not be opened.
pub fn launch(path: &str, verb: Option<&str>) {
    if let Err(e) = shell::open(path, verb, HWND::default()) {
        let text = crate::util::wide(&format!("Couldn't open:\n{path}\n\n{e}"));
        unsafe {
            MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Corral"), MB_OK | MB_ICONWARNING);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------

unsafe extern "system" fn fence_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lp.0 as *const CREATESTRUCTW);
        let ptr = cs.lpCreateParams as *const Fence;
        if let Some(f) = ptr.as_ref() {
            Rc::increment_strong_count(ptr);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            f.hwnd.set(hwnd);
            f.rc_state.set(RcHandoff::OwnedByWindow);
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Fence;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    // borrow the Rc owned by the window without taking ownership of it
    Rc::increment_strong_count(ptr);
    let fence = Rc::from_raw(ptr);
    let result = if crate::app::try_app().is_some() {
        fence.handle(hwnd, msg, wp, lp)
    } else {
        None
    };
    if msg == WM_NCDESTROY {
        fence.rc_state.set(RcHandoff::ReleasedByWindow);
        drop(fence);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        Rc::decrement_strong_count(ptr); // the reference acquired in WM_NCCREATE
    } else {
        drop(fence);
    }
    match result {
        Some(r) => r,
        None => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------------------------------------
// Watching a portal folder for changes

struct PortalWatcher {
    stop: HANDLE,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PortalWatcher {
    fn start(hwnd: HWND, folder: &str) -> Option<PortalWatcher> {
        use windows::Win32::Storage::FileSystem::*;
        use windows::Win32::System::Threading::*;
        let stop = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_raw = stop.0 as isize;
        let hwnd_raw = hwnd.0 as isize;
        let folder = crate::util::wide(folder);
        let thread = std::thread::spawn(move || unsafe {
            let stop = HANDLE(stop_raw as *mut c_void);
            let Ok(change) = FindFirstChangeNotificationW(
                PCWSTR(folder.as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_ATTRIBUTES | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE,
            ) else {
                return;
            };
            loop {
                let r = WaitForMultipleObjects(&[change, stop], false, INFINITE);
                if r.0 == WAIT_OBJECT_0.0 {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut c_void)), WM_APP_PORTAL, WPARAM(0), LPARAM(0));
                    if FindNextChangeNotification(change).is_err() {
                        break;
                    }
                } else {
                    break;
                }
            }
            let _ = FindCloseChangeNotification(change);
        });
        Some(PortalWatcher { stop, thread: Some(thread) })
    }
}

impl Drop for PortalWatcher {
    fn drop(&mut self) {
        use windows::Win32::System::Threading::SetEvent;
        if !self.stop.is_invalid() {
            unsafe {
                let _ = SetEvent(self.stop);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if !self.stop.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.stop);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------

impl Fence {
    /// What an in-progress drag out of this fence carries.
    pub fn drag_payload(&self, paths: Vec<String>) -> DragPayload {
        DragPayload { source: self.hwnd.get().0 as isize, paths }
    }

    /// Moves the fence so its top-left is at (x, y) and remembers it.
    pub fn move_to(&self, x: i32, y: i32) {
        self.ui.borrow_mut().parked = false;
        let r = self.rect.get();
        self.set_rect(Rect::new(x, y, x + r.width(), y + r.height()));
        self.capture_bounds();
        app().request_save();
    }
}
