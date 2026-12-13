//! One fence: a layered, no-activate, bottom-of-z-order window that draws itself and handles its own mouse input.

use crate::app::{app, DragPayload, Intake, COLOR_PRESETS};
use crate::config::{log, FenceData};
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
const CMD_RUNAS: u32 = 2;
const CMD_LOCATION: u32 = 3;
const CMD_PROPERTIES: u32 = 4;
const CMD_REMOVE_ITEMS: u32 = 5;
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
const CMD_COLOR_DEFAULT: u32 = 30;
const CMD_COLOR_CUSTOM: u32 = 31;
const CMD_COLOR_BASE: u32 = 40; // + preset index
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

struct FenceUi {
    items: Vec<ItemView>,
    hover: Option<usize>,
    scroll: i32,
    peeking: bool,
    scale: f32,
    drag: Option<DragState>,
    press: Option<Press>,
    thumb_drag: Option<(i32, i32)>, // (start mouse y, start scroll)
    tracking_leave: bool,
    anchor: Option<usize>,
    surface: Option<Surface>,
    watcher: Option<PortalWatcher>,
    drop_target: Option<IDropTarget>,
}

pub struct Fence {
    hwnd: Cell<HWND>,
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
    pub fn create(data: FenceData) -> Option<Rc<Fence>> {
        register_class();
        let rect = Rect::new(data.x, data.y, data.x + data.width, data.y + data.height);
        let fence = Rc::new(Fence {
            hwnd: Cell::new(HWND::default()),
            data: RefCell::new(data.clone()),
            rect: Cell::new(rect),
            ui: RefCell::new(FenceUi {
                items: Vec::new(),
                hover: None,
                scroll: 0,
                peeking: false,
                scale: 1.0,
                drag: None,
                press: None,
                thumb_drag: None,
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
                log(&format!("could not create fence window: {e}"));
                return None;
            }
        };
        fence.hwnd.set(hwnd);
        fence.ui.borrow_mut().scale = shell::scale_for_window(hwnd);

        // the saved height is the expanded one; a rolled-up fence starts collapsed
        let scale = fence.ui.borrow().scale;
        let h = if data.rolled_up { layout::px(layout::ROLLED_H, scale) } else { data.height };
        let r = Rect::new(data.x, data.y, data.x + data.width, data.y + h);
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
        let hex = self.data.borrow().tint.clone().unwrap_or_else(|| cfg.tint.clone());
        let (r, g, b) = crate::util::parse_hex_color(&hex).unwrap_or((0x12, 0x14, 0x1A));
        let alpha = (cfg.opacity.clamp(0, 100) * 255 / 100) as u8;
        crate::native::apply_glass(self.hwnd.get(), r, g, b, alpha, cfg.blur);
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
        let surface = {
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
        for _attempt in 0..2 {
            match app.gfx.begin(surface.dc, w, h) {
                Ok(p) => {
                    self.paint(&p, w, h, &app);
                    if p.finish() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        render::present(hwnd, &surface, rect.left, rect.top);
        self.ui.borrow_mut().surface = Some(surface);
    }

    fn paint(&self, p: &Painter, w: i32, h: i32, app: &crate::app::App) {
        let ui = self.ui.borrow();
        let data = self.data.borrow();
        let s = ui.scale;
        let (wf, hf) = (w as f32, h as f32);

        // With the system blur off there is no backdrop to tint, so paint the tint ourselves.
        if app.config.borrow().blur == crate::config::BlurMode::Off {
            let cfg = app.config.borrow();
            let hex = data.tint.clone().unwrap_or_else(|| cfg.tint.clone());
            let (r, g, b) = crate::util::parse_hex_color(&hex).unwrap_or((0x12, 0x14, 0x1A));
            p.fill_round(rf(0.5, 0.5, wf - 0.5, hf - 0.5), 8.0 * s, Color::rgba(r, g, b, cfg.opacity.clamp(0, 100) as f32 / 100.0));
        }

        // frame and title strip
        p.stroke_round(rf(0.5, 0.5, wf - 0.5, hf - 0.5), 8.0 * s, 1.0, Color::white(0.18));
        let title_h = layout::px(layout::BORDER + layout::TITLE_H, s) as f32;
        p.push_clip(rf(1.0, 1.0, wf - 1.0, title_h));
        p.fill_round(rf(1.0, 1.0, wf - 1.0, title_h + 10.0 * s), 7.0 * s, Color::black(0.19));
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
        // vertical centring for the single-line title
        // (DirectWrite top-aligns; nudge the box so the text sits in the middle of the strip)
        if data.rolled_up && !ui.peeking {
            return;
        }

        let lay = ListLayout::new(w, h, s, data.icon_size, ui.items.len(), ui.scroll);
        if lay.area.height() <= 0 {
            return;
        }

        if ui.items.is_empty() {
            let msg = if data.portal_path.is_some() { "This folder is empty" } else { "Drop files, folders or shortcuts here" };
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
        p.pop_clip();

        if let Some(thumb) = lay.scrollbar_thumb(s) {
            p.fill_round(rect_f(thumb), 2.0 * s, Color::white(0.45));
        }
    }

    // ==========================================================================================================
    // Size, position, roll-up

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
            data.height
        }
    }

    fn apply_height(&self) {
        let r = self.rect.get();
        let h = self.effective_height();
        self.set_rect(Rect::new(r.left, r.top, r.right, r.top + h));
    }

    /// Copies the on-screen position into the saved data (height only while expanded).
    pub fn capture_bounds(&self) {
        let r = self.rect.get();
        let peeking = self.ui.borrow().peeking;
        let mut d = self.data.borrow_mut();
        d.x = r.left;
        d.y = r.top;
        d.width = r.width();
        if !d.rolled_up && !peeking {
            d.height = r.height();
        }
    }

    pub fn toggle_roll_up(&self) {
        if !self.is_rolled_up() {
            self.capture_bounds();
        }
        {
            let mut d = self.data.borrow_mut();
            d.rolled_up = !d.rolled_up;
        }
        self.ui.borrow_mut().peeking = false;
        self.apply_height();
        app().request_save();
    }

    fn set_peeking(&self, peeking: bool) {
        {
            let mut ui = self.ui.borrow_mut();
            if ui.peeking == peeking {
                return;
            }
            ui.peeking = peeking;
        }
        self.apply_height();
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
        let mut fresh: Vec<String> = Vec::new();
        for src in paths.iter().filter(|p| !p.trim().is_empty()) {
            let mut existing = held.clone();
            existing.extend(fresh.iter().cloned());
            // Desktop items are moved into Corral's folder and shortcuts copied into its store, so deleting or
            // moving the original can't break this fence.
            fresh.push(app.take(src, &existing, intake));
        }
        let added = layout::insert_new(&mut self.data.borrow_mut().items, &fresh, index);
        if added > 0 {
            self.reload_items();
            app.request_save();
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
        app.request_save();
        if !stuck.is_empty() {
            // the file stays safe in Corral's folder, so keep showing it here rather than losing track of it
            let _ = layout::insert_new(&mut self.data.borrow_mut().items, &stuck, None);
            self.reload_items();
            app.warn_stuck(&stuck);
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
        app.request_save();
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

    fn change_portal(&self, path: &str) {
        self.data.borrow_mut().portal_path = Some(path.to_string());
        self.restart_watcher();
        self.reload_items();
        app().request_save();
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
                self.ui.borrow_mut().scale = shell::scale_for_window(hwnd);
                self.rect.set((*r).into());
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
            WM_CAPTURECHANGED => {
                self.ui.borrow_mut().drag = None;
                self.ui.borrow_mut().thumb_drag = None;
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
                }
                if self.ui.borrow().peeking {
                    unsafe { SetTimer(Some(hwnd), TIMER_UNPEEK, 350, None) };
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
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_UNPEEK);
                        }
                        let app = app();
                        let over = self.cursor_inside();
                        if !over && app.current_drag.borrow().is_none() && !app.menu_open.get() {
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

    fn cursor_inside(&self) -> bool {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        self.rect.get().contains(pt.x, pt.y)
    }

    fn zone(&self, x: i32, y: i32) -> Zone {
        let r = self.rect.get();
        let (s, peeking) = {
            let ui = self.ui.borrow();
            (ui.scale, ui.peeking)
        };
        let rolled = self.is_rolled_up() && !peeking;
        let z = layout::zone_at(x, y, r.width(), r.height(), s, rolled);
        match z {
            // no resizing while locked or rolled up; the grips just act like the title/body
            Zone::Grip(_) if app().config.borrow().locked || rolled => {
                if y < layout::px(layout::BORDER + layout::TITLE_H, s) {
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
                        if !ctrl && !shift {
                            self.select_only(None);
                        }
                        self.ui.borrow_mut().press = None;
                    }
                }
                self.render();
            }
        }
    }

    fn on_left_up(&self) {
        let (was_dragging, press, thumb) = {
            let mut ui = self.ui.borrow_mut();
            (ui.drag.take().is_some(), ui.press.take(), ui.thumb_drag.take().is_some())
        };
        if was_dragging || thumb {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        if was_dragging {
            self.capture_bounds();
            app().request_save();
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

        // a rolled-up fence opens while you hover it
        if self.is_rolled_up() && app().config.borrow().peek_on_hover && !self.ui.borrow().peeking {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_UNPEEK);
            }
            self.set_peeking(true);
        }
        if self.ui.borrow().peeking {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_UNPEEK);
            }
        }

        let left_down = keys & 0x0001 != 0;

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
            if !(resizing_width && r.width() < min_w) {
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

    fn track(&self, menu: Menu) -> Option<u32> {
        let app = app();
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        app.menu_open.set(true);
        let chosen = menu.track(app.msg_hwnd, pt.x, pt.y, false);
        app.menu_open.set(false);
        chosen
    }

    fn show_item_menu(self: &Rc<Self>) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let single = paths.len() == 1;
        let mut m = Menu::new();
        m.item(CMD_OPEN, "Open", false, true);
        m.item(CMD_RUNAS, "Run as administrator", false, single);
        m.item(CMD_LOCATION, "Open file location", false, true);
        m.item(CMD_PROPERTIES, "Properties", false, single);
        if !self.is_portal() {
            m.separator();
            let app = app();
            let stored = paths.iter().filter(|p| app.files.is_stored(p)).count();
            let label = if stored == paths.len() {
                // everything here is a file Corral moved in: removing it puts it back on the desktop
                if single { "Move back to desktop".to_string() } else { format!("Move {} items back to desktop", paths.len()) }
            } else if single {
                "Remove from fence".to_string()
            } else {
                format!("Remove {} items from fence", paths.len())
            };
            m.item(CMD_REMOVE_ITEMS, &label, false, true);
        }
        let Some(cmd) = self.track(m) else { return };
        match cmd {
            CMD_OPEN => paths.iter().for_each(|p| launch(p, None)),
            CMD_RUNAS => launch(&paths[0], Some("runas")),
            CMD_LOCATION => {
                for p in &paths {
                    // for a shortcut Explorer shows where it points, not the shortcut file itself
                    let target = crate::link_store::resolve_target(p).filter(|t| std::path::Path::new(t).exists());
                    shell::reveal_in_explorer(target.as_deref().unwrap_or(p));
                }
            }
            CMD_PROPERTIES => shell::show_properties(&paths[0], HWND::default()),
            CMD_REMOVE_ITEMS => self.remove_paths(&paths, true),
            _ => {}
        }
    }

    fn show_fence_menu(self: &Rc<Self>) {
        let app = app();
        let (title, rolled, icon_size, tint, portal) = {
            let d = self.data.borrow();
            (d.title.clone(), d.rolled_up, d.icon_size, d.tint.clone(), d.portal_path.clone())
        };
        let (locked, hide_icons, default_tint) = {
            let c = app.config.borrow();
            (c.locked, c.hide_desktop_icons, c.tint.clone())
        };

        let mut m = Menu::new();
        m.item(CMD_RENAME, "Rename…", false, true);
        m.item(CMD_ROLL, if rolled { "Unroll" } else { "Roll up" }, false, true);

        let mut sizes = Menu::new();
        for (i, (label, size)) in ICON_SIZES.iter().enumerate() {
            sizes.item(CMD_ICON_BASE + i as u32, label, icon_size == *size, true);
        }
        m.submenu("Icon size", sizes);

        let mut colors = Menu::new();
        let rgb = |hex: &str| crate::util::parse_hex_color(hex).unwrap_or((0x12, 0x14, 0x1A));
        colors.swatch(CMD_COLOR_DEFAULT, "Default", rgb(&default_tint), tint.is_none());
        colors.separator();
        for (i, (name, hex)) in COLOR_PRESETS.iter().enumerate() {
            let checked = tint.as_deref().map_or(false, |t| t.eq_ignore_ascii_case(hex));
            colors.swatch(CMD_COLOR_BASE + i as u32, name, rgb(hex), checked);
        }
        colors.separator();
        let custom = tint.as_deref().map_or(false, |t| !COLOR_PRESETS.iter().any(|(_, h)| h.eq_ignore_ascii_case(t)));
        colors.item(CMD_COLOR_CUSTOM, "Custom…", custom, true);
        m.submenu("Color", colors);

        if portal.is_some() {
            m.item(CMD_OPEN_PORTAL, "Open folder", false, true);
            m.item(CMD_CHANGE_PORTAL, "Change folder…", false, true);
        } else {
            m.item(CMD_SORT, "Sort by name", false, true);
        }
        m.separator();
        m.item(CMD_NEW_FENCE, "New fence", false, true);
        m.item(CMD_NEW_PORTAL, "New folder portal…", false, true);
        m.item(CMD_REMOVE_FENCE, "Remove this fence", false, true);
        m.separator();
        m.item(CMD_LOCK, "Lock layout", locked, true);
        m.item(CMD_HIDE_ICONS, "Hide desktop icons", hide_icons, true);

        let Some(cmd) = self.track(m) else { return };
        match cmd {
            CMD_RENAME => {
                if let Some(name) = crate::dialogs::input_dialog(None, "Rename fence", "Fence name:", &title) {
                    let name = name.trim().to_string();
                    if !name.is_empty() {
                        self.set_title(&name);
                    }
                }
            }
            CMD_ROLL => self.toggle_roll_up(),
            c if (CMD_ICON_BASE..CMD_ICON_BASE + 3).contains(&c) => self.set_icon_size(ICON_SIZES[(c - CMD_ICON_BASE) as usize].1),
            CMD_COLOR_DEFAULT => app.set_fence_tint(self, None),
            CMD_COLOR_CUSTOM => {
                if let Some(hex) = shell::pick_color(app.msg_hwnd, tint.as_deref().unwrap_or(&default_tint)) {
                    app.set_fence_tint(self, Some(hex));
                }
            }
            c if (CMD_COLOR_BASE..CMD_COLOR_BASE + COLOR_PRESETS.len() as u32).contains(&c) => {
                app.set_fence_tint(self, Some(COLOR_PRESETS[(c - CMD_COLOR_BASE) as usize].1.to_string()));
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
            CMD_NEW_FENCE => {
                app.create_fence("New Fence", None);
            }
            CMD_NEW_PORTAL => app.create_portal(),
            CMD_REMOVE_FENCE => {
                let text = crate::util::wide(&format!(
                    "Remove the fence \"{title}\"?\n\nFiles Corral moved into it go back to your desktop. Shortcut copies it stores go to the Recycle Bin. Files and folders it only points to are not touched."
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
    let result = fence.handle(hwnd, msg, wp, lp);
    drop(fence);
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        Rc::decrement_strong_count(ptr); // the reference acquired in WM_NCCREATE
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
        let r = self.rect.get();
        self.set_rect(Rect::new(x, y, x + r.width(), y + r.height()));
        self.capture_bounds();
        app().request_save();
    }
}
