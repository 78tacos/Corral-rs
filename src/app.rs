//! The application core: every fence, the settings, saving, snapping, desktop import, and the desktop
//! icon/fence visibility rules. (The C# build's `FenceManager`.)

use crate::config::{log, AppConfig, ConfigStore, DoubleClickMode, FenceData};
use crate::desktop_model::DesktopModel;
use crate::fence::Fence;
use crate::file_store::FileStore;
use crate::icons::IconService;
use crate::layout::{self, DragMode};
use crate::link_store::LinkStore;
use crate::render::Gfx;
use crate::shell;
use crate::util::Rect;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Colour choices offered in the menus. All are dark enough for white text over the acrylic blur.
pub const COLOR_PRESETS: [(&str, &str); 10] = [
    ("Graphite", "#12141A"),
    ("Slate", "#3A4660"),
    ("Blue", "#1B4FB8"),
    ("Teal", "#0E7C86"),
    ("Green", "#1F7A3E"),
    ("Gold", "#9A7B14"),
    ("Orange", "#C26A12"),
    ("Red", "#B02A2A"),
    ("Pink", "#B83D8A"),
    ("Purple", "#6A3DB8"),
];

pub const OPACITY_LEVELS: [(&str, i32); 5] = [
    ("Glass (25%)", 25),
    ("Light (40%)", 40),
    ("Medium (55%)", 55),
    ("Heavy (75%)", 75),
    ("Solid (95%)", 95),
];

pub const TIMER_SAVE: usize = 1;
pub const TIMER_DISPLAY_CHANGE: usize = 2;

/// What to do with things that arrive in a fence from outside it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Intake {
    /// They are already where they belong (moved between fences, restored from the saved file).
    AsIs,
    /// Desktop items are moved into Corral's folder.
    Move,
    /// Desktop items are copied into Corral's folder and the originals stay (Ctrl held).
    Copy,
}

/// A drag that started inside one of our own fences.
pub struct DragPayload {
    /// Window handle (as an integer) of the fence the items came from.
    pub source: isize,
    pub paths: Vec<String>,
}

pub struct App {
    pub store: ConfigStore,
    pub config: RefCell<AppConfig>,
    pub links: LinkStore,
    pub files: FileStore,
    pub gfx: Gfx,
    pub icons: IconService,
    pub fences: RefCell<Vec<Rc<Fence>>>,
    pub model: Cell<DesktopModel>,
    pub msg_hwnd: HWND,
    pub current_drag: RefCell<Option<DragPayload>>,
    pub menu_open: Cell<bool>,
    hook: RefCell<Option<crate::desktop::Hook>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

pub fn set_app(app: Rc<App>) {
    APP.with(|a| *a.borrow_mut() = Some(app));
}

/// Drops the application object (and with it the icon thread) before the process exits.
pub fn clear_app() {
    APP.with(|a| *a.borrow_mut() = None);
}

pub fn try_app() -> Option<Rc<App>> {
    APP.with(|a| a.borrow().as_ref().cloned())
}

pub fn app() -> Rc<App> {
    try_app().expect("application not initialised")
}

impl App {
    pub fn new(store: ConfigStore, msg_hwnd: HWND) -> Option<Rc<App>> {
        let config = store.load();
        let links = LinkStore::new(store.directory().join("Links"));
        let files_root = match config.files_folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
            Some(custom) => PathBuf::from(custom),
            // With --config (tests, a second profile) keep the files beside that config so nothing is shared.
            None if store.is_custom() => store.directory().join("Files"),
            None => shell::local_app_data().join("Corral").join("Files"),
        };
        let files = FileStore::new(files_root, shell::desktop_folders());
        let gfx = match Gfx::new() {
            Ok(g) => g,
            Err(e) => {
                log(&format!("Direct2D could not start: {e}"));
                return None;
            }
        };
        Some(Rc::new(App {
            store,
            config: RefCell::new(config),
            links,
            files,
            gfx,
            icons: IconService::new(msg_hwnd),
            fences: RefCell::new(Vec::new()),
            model: Cell::new(DesktopModel::default()),
            msg_hwnd,
            current_drag: RefCell::new(None),
            menu_open: Cell::new(false),
            hook: RefCell::new(None),
        }))
    }

    // ==========================================================================================================
    // Lifecycle

    pub fn start(&self) {
        self.adopt_existing_shortcuts();

        let saved = self.config.borrow().fences.clone();
        let monitors = Self::monitor_slots();
        let mut park_index = 0usize;
        let mut backfilled = false;
        for mut data in saved {
            let eff_h = if data.rolled_up { layout::px(layout::ROLLED_H, shell::system_scale()) } else { data.height };
            let resolved = layout::resolve_fence_position(
                data.x,
                data.y,
                data.width,
                eff_h,
                data.monitor_id.as_deref(),
                data.monitor_name.as_deref(),
                data.monitor_x,
                data.monitor_y,
                &monitors,
                park_index,
                shell::system_scale(),
            );
            if resolved.parked {
                park_index += 1;
            }
            if let Some((mid, mname, mx, my)) = resolved.backfill_monitor {
                data.monitor_id = Some(mid);
                data.monitor_name = Some(mname);
                data.monitor_x = Some(mx);
                data.monitor_y = Some(my);
                backfilled = true;
            }
            self.open_fence_at(data, resolved.x, resolved.y, resolved.parked);
        }
        if self.fences.borrow().is_empty() {
            self.create_fence("My Corral module", None);
        } else if backfilled {
            self.request_save();
        }

        self.apply_desktop_icons();
        self.preload_fence_icons();
        *self.hook.borrow_mut() = crate::desktop::install_hook(self.msg_hwnd);
    }

    pub fn shutdown(&self) {
        *self.hook.borrow_mut() = None;
        self.save_now();
        let fences: Vec<Rc<Fence>> = std::mem::take(&mut *self.fences.borrow_mut());
        for f in fences {
            f.destroy();
        }
        // Never leave the user's desktop icons hidden once we are not around to show fences.
        if !crate::desktop::icons_visible() {
            crate::desktop::set_icons_visible(true);
        }
    }

    pub fn request_save(&self) {
        unsafe {
            SetTimer(Some(self.msg_hwnd), TIMER_SAVE, 500, None);
        }
    }

    pub fn save_now(&self) {
        unsafe {
            let _ = KillTimer(Some(self.msg_hwnd), TIMER_SAVE);
        }
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in &fences {
            f.capture_bounds();
        }
        let data: Vec<FenceData> = fences.iter().map(|f| f.data.borrow().clone()).collect();
        let mut cfg = self.config.borrow_mut();
        cfg.fences = data;
        self.store.save(&cfg);
    }

    fn monitor_slots() -> Vec<layout::MonitorSlot> {
        shell::all_monitors()
            .into_iter()
            .map(|m| layout::MonitorSlot {
                id: m.id,
                device_name: m.device_name,
                work: m.work,
                is_primary: m.is_primary,
            })
            .collect()
    }

    fn open_fence(&self, data: FenceData) -> Option<Rc<Fence>> {
        let (x, y) = (data.x, data.y);
        self.open_fence_at(data, x, y, false)
    }

    fn open_fence_at(&self, data: FenceData, screen_x: i32, screen_y: i32, parked: bool) -> Option<Rc<Fence>> {
        let fence = Fence::create(data, screen_x, screen_y, parked)?;
        let visible = self.model.get().fences_visible;
        if !visible {
            fence.set_visible(false);
        }
        self.fences.borrow_mut().push(fence.clone());
        Some(fence)
    }

    /// Raises `active` above overlapping sibling fences while keeping EVERY fence at `HWND_BOTTOM`
    /// behind all normal application windows.
    pub fn raise_above_siblings(&self, active: &Fence) {
        let active_hwnd = active.hwnd();
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in fences {
            if f.hwnd() != active_hwnd && unsafe { IsWindowVisible(f.hwnd()) }.as_bool() {
                unsafe {
                    let _ = SetWindowPos(
                        f.hwnd(),
                        Some(HWND_BOTTOM),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    pub fn refresh_icons(&self) {
        self.icons.clear_cache();
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        let mut pruned = false;
        for f in &fences {
            pruned |= f.forget_missing_stored();
        }
        for f in &fences {
            f.render();
        }
        if pruned {
            self.save_now();
        }
        self.preload_fence_icons();
    }

    /// Retries only previously failed icon loads without clearing valid cached icons (used on drive arrival).
    pub fn retry_failed_icons(&self) {
        if self.icons.retry_failed() {
            let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
            for f in &fences {
                f.render();
            }
            self.preload_fence_icons();
        }
    }

    /// Queues low-priority background icon loads for all fences (including rolled-up ones) so icons are ready
    /// immediately when the user hovers or scrolls.
    pub fn preload_fence_icons(&self) {
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in fences {
            let px = f.icon_request_px();
            for p in f.current_paths() {
                self.icons.preload(&p, px);
            }
        }
    }

    /// Reloads `config.json` from disk (triggered by `corral-cli` via the `Corral.Reload` event) and
    /// reconciles every open fence window in place without needing a restart.
    pub fn reload_from_disk(&self) {
        unsafe {
            let _ = KillTimer(Some(self.msg_hwnd), TIMER_SAVE);
        }
        let new_cfg = self.store.load();
        let new_fences = new_cfg.fences.clone();
        *self.config.borrow_mut() = new_cfg;

        let new_ids: HashSet<String> = new_fences.iter().map(|f| f.id.clone()).collect();
        // Close fences that were deleted in the new config
        let removed: Vec<Rc<Fence>> = {
            let mut list = self.fences.borrow_mut();
            let mut gone = Vec::new();
            list.retain(|f| {
                let keep = new_ids.contains(&f.data.borrow().id);
                if !keep {
                    gone.push(f.clone());
                }
                keep
            });
            gone
        };
        for f in removed {
            f.destroy();
        }

        // Update existing fences in place or open newly created ones
        let monitors = Self::monitor_slots();
        let mut park_index = 0usize;
        for data in new_fences {
            let existing = self.fences.borrow().iter().find(|f| f.data.borrow().id == data.id).cloned();
            let eff_h = if data.rolled_up { layout::px(layout::ROLLED_H, shell::system_scale()) } else { data.height };
            let resolved = layout::resolve_fence_position(
                data.x,
                data.y,
                data.width,
                eff_h,
                data.monitor_id.as_deref(),
                data.monitor_name.as_deref(),
                data.monitor_x,
                data.monitor_y,
                &monitors,
                park_index,
                shell::system_scale(),
            );
            if resolved.parked {
                park_index += 1;
            }
            if let Some(fence) = existing {
                fence.apply_external_data(data, resolved.x, resolved.y, resolved.parked);
            } else {
                self.open_fence_at(data, resolved.x, resolved.y, resolved.parked);
            }
        }

        self.apply_desktop_icons();
        self.refresh_backdrops();
        self.preload_fence_icons();
    }

    pub fn fence_by_hwnd(&self, hwnd: HWND) -> Option<Rc<Fence>> {
        self.fences.borrow().iter().find(|f| f.hwnd() == hwnd).cloned()
    }

    pub fn on_icons_ready(&self) {
        let loaded = self.icons.pump();
        if loaded.is_empty() {
            return;
        }
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in fences {
            if f.shows_any_path(&loaded) {
                f.render();
            }
        }
    }

    // ==========================================================================================================
    // Creating and removing fences

    pub fn create_fence(&self, title: &str, portal: Option<String>) -> Option<Rc<Fence>> {
        let mon = shell::cursor_pos()
            .and_then(|(cx, cy)| shell::monitor_for_point(cx, cy))
            .or_else(|| shell::all_monitors().into_iter().find(|m| m.is_primary));
        let (area, s, monitor_id, monitor_name) = match mon {
            Some(m) => (m.work, m.scale, Some(m.id), Some(m.device_name)),
            None => (shell::primary_work_area(), shell::system_scale(), None, None),
        };
        let offset = layout::px(34, s) * (self.fences.borrow().len() as i32 % 8);
        let width = layout::px(320, s);
        let height = layout::px(240, s);
        let (x, y) = layout::clamp_to_work_area(
            area.left + layout::px(80, s) + offset,
            area.top + layout::px(80, s) + offset,
            width,
            height,
            area,
        );
        let data = FenceData {
            title: title.to_string(),
            portal_path: portal,
            x,
            y,
            width,
            height,
            monitor_id,
            monitor_name,
            monitor_x: Some(x - area.left),
            monitor_y: Some(y - area.top),
            ..FenceData::default()
        };
        let fence = self.open_fence(data);
        self.save_now();
        fence
    }

    pub fn create_portal(&self) {
        let Some(folder) = shell::pick_folder(self.msg_hwnd, "Choose a folder to show in a portal Corral module") else { return };
        let name = std::path::Path::new(&folder)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| folder.clone());
        self.create_fence(&name, Some(folder));
    }

    pub fn remove_fence(&self, fence: &Rc<Fence>) {
        let held: Vec<String> = if fence.is_portal() { Vec::new() } else { fence.data.borrow().items.clone() };
        self.fences.borrow_mut().retain(|f| !Rc::ptr_eq(f, fence));
        fence.destroy();
        let mut stuck: Vec<String> = Vec::new();
        for path in held {
            if !self.release_if_unused(&path) {
                stuck.push(path);
            }
        }
        self.save_now();
        if !stuck.is_empty() {
            self.warn_stuck(&stuck);
        }
    }

    /// Moves items between fences. The shortcut copies travel with them, so they are not discarded.
    pub fn transfer_items(&self, source: isize, target: &Rc<Fence>, paths: Vec<String>, index: usize) {
        if target.is_portal() || paths.is_empty() {
            return;
        }
        target.add_paths(&paths, Some(index), Intake::AsIs);
        let src = self.fences.borrow().iter().find(|f| f.hwnd().0 as isize == source).cloned();
        if let Some(src) = src {
            if !src.is_portal() {
                src.remove_paths(&paths, false);
            }
        }
        self.save_now();
    }

    /// Other non-portal fences (hwnd as isize, title) for the "Move to fence" submenu.
    pub fn other_regular_fences(&self, exclude_hwnd: HWND) -> Vec<(isize, String)> {
        self.fences
            .borrow()
            .iter()
            .filter(|f| f.hwnd() != exclude_hwnd && !f.is_portal())
            .map(|f| (f.hwnd().0 as isize, f.data.borrow().title.clone()))
            .collect()
    }

    /// Sends `paths` to the Windows Recycle Bin (recoverable) and removes every recycled or already-missing
    /// item from all non-portal fences. Returns any paths that could not be recycled.
    pub fn delete_items(&self, paths: &[String]) -> Vec<String> {
        let mut deleted: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        for p in paths {
            let path = Path::new(p);
            if !path.exists() || crate::link_store::recycle_to_bin(path) {
                deleted.push(p.clone());
            } else {
                failed.push(p.clone());
            }
        }
        if !deleted.is_empty() {
            let set: HashSet<String> = deleted.iter().map(|p| p.to_lowercase()).collect();
            let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
            for f in fences {
                if f.is_portal() {
                    f.reload_items();
                } else {
                    let changed = {
                        let mut d = f.data.borrow_mut();
                        let before = d.items.len();
                        d.items.retain(|p| !set.contains(&p.to_lowercase()));
                        d.items.len() != before
                    };
                    if changed {
                        f.reload_items();
                    }
                }
            }
            for p in &deleted {
                self.icons.invalidate_path(p);
            }
            self.save_now();
        }
        failed
    }

    /// Renames a single file or folder on disk and updates every fence/portal referencing it.
    pub fn rename_item(&self, old_path: &str, new_name: &str) -> Result<String, String> {
        let dest = shell::plan_item_rename(old_path, new_name)?;
        std::fs::rename(old_path, &dest).map_err(|e| format!("Could not rename item: {e}"))?;
        let new_path = dest.to_string_lossy().into_owned();
        self.replace_path_everywhere(old_path, &new_path);
        self.retarget_portals(old_path, &new_path);
        self.icons.invalidate_path(old_path);
        self.icons.invalidate_path(&new_path);
        self.save_now();
        Ok(new_path)
    }

    /// Moves `paths` into `dest_dir`. Stored Corral files leave their fence (they now live in `dest_dir`);
    /// external references update to their new path; portals reload. Returns any `(path, error)` failures.
    pub fn move_items_to_folder(&self, source_fence: &Fence, paths: &[String], dest_dir: &Path) -> Vec<(String, String)> {
        let mut failures = Vec::new();
        let mut removed_from_fences: Vec<String> = Vec::new();
        for p in paths {
            let src = Path::new(p);
            match crate::file_store::move_path_into_folder(src, dest_dir) {
                Ok(dest) => {
                    let dest_s = dest.to_string_lossy().into_owned();
                    self.retarget_portals(p, &dest_s);
                    self.icons.invalidate_path(p);
                    self.icons.invalidate_path(&dest_s);
                    if self.files.is_stored(p) || self.links.is_stored(p) {
                        removed_from_fences.push(p.clone());
                    } else if !source_fence.is_portal() {
                        self.replace_path_everywhere(p, &dest_s);
                    }
                }
                Err(e) => failures.push((p.clone(), e.to_string())),
            }
        }
        if !removed_from_fences.is_empty() {
            let set: HashSet<String> = removed_from_fences.iter().map(|p| p.to_lowercase()).collect();
            let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
            for f in fences {
                if !f.is_portal() {
                    let changed = {
                        let mut d = f.data.borrow_mut();
                        let before = d.items.len();
                        d.items.retain(|p| !set.contains(&p.to_lowercase()));
                        d.items.len() != before
                    };
                    if changed {
                        f.reload_items();
                    }
                }
            }
        }
        if source_fence.is_portal() {
            source_fence.reload_items();
        }
        self.save_now();
        failures
    }

    /// Copies `paths` into `dest_dir` under free names. Returns any `(path, error)` failures.
    pub fn copy_items_to_folder(&self, paths: &[String], dest_dir: &Path) -> Vec<(String, String)> {
        let mut failures = Vec::new();
        for p in paths {
            if let Err(e) = crate::file_store::copy_path_into_folder(Path::new(p), dest_dir) {
                failures.push((p.clone(), e.to_string()));
            }
        }
        failures
    }

    /// Pastes files currently on the Windows clipboard into `target` (regular fence or portal folder).
    pub fn paste_into_fence(&self, target: &Rc<Fence>) {
        let Some((paths, is_cut)) = shell::clipboard_get_files(self.msg_hwnd) else { return };
        if let Some(portal_dir) = target.data.borrow().portal_path.clone() {
            let dest = Path::new(&portal_dir);
            let failures = if is_cut {
                self.move_items_to_folder(target, &paths, dest)
            } else {
                self.copy_items_to_folder(&paths, dest)
            };
            target.reload_items();
            if !failures.is_empty() {
                let msg = failures.iter().take(6).map(|(p, e)| format!("{}: {e}", shell::display_name(p))).collect::<Vec<_>>().join("\n");
                let w = crate::util::wide(&format!("Some items could not be pasted:\n\n{msg}"));
                unsafe { MessageBoxW(Some(self.msg_hwnd), windows::core::PCWSTR(w.as_ptr()), windows::core::w!("Corral"), MB_OK | MB_ICONWARNING) };
            }
            return;
        }
        // Regular fence: if cut from another Corral fence, transfer those items cleanly without duplicating.
        let mut external = Vec::new();
        if is_cut {
            let target_hwnd = target.hwnd();
            let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
            for p in paths {
                let lower = p.to_lowercase();
                let owner = fences
                    .iter()
                    .find(|f| f.hwnd() != target_hwnd && !f.is_portal() && f.data.borrow().items.iter().any(|x| x.to_lowercase() == lower))
                    .cloned();
                if let Some(src) = owner {
                    self.transfer_items(src.hwnd().0 as isize, target, vec![p], target.data.borrow().items.len());
                } else {
                    external.push(p);
                }
            }
        } else {
            external = paths;
        }
        if !external.is_empty() {
            let intake = if is_cut { Intake::Move } else { Intake::Copy };
            target.add_paths(&external, None, intake);
        }
    }

    fn replace_path_everywhere(&self, old_path: &str, new_path: &str) {
        let old_lower = old_path.to_lowercase();
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in fences {
            if f.is_portal() {
                f.reload_items();
            } else {
                let changed = {
                    let mut d = f.data.borrow_mut();
                    let mut hit = false;
                    for it in &mut d.items {
                        if it.to_lowercase() == old_lower {
                            *it = new_path.to_string();
                            hit = true;
                        }
                    }
                    hit
                };
                if changed {
                    f.reload_items();
                }
            }
        }
    }

    /// True when some fence (other than a portal) holds this exact path.
    pub fn is_held(&self, path: &str) -> bool {
        let lower = path.to_lowercase();
        self.fences.borrow().iter().any(|f| {
            let d = f.data.borrow();
            d.portal_path.is_none() && d.items.iter().any(|p| p.to_lowercase() == lower)
        })
    }

    /// An item has left its fence for good, and no fence holds it any more. A file Corral moved in goes back to
    /// the desktop; a private shortcut copy goes to the Recycle Bin; a plain reference is left alone.
    /// Returns false only when a stored file could not be put back (it stays safe in Corral's folder).
    pub fn release_if_unused(&self, path: &str) -> bool {
        if self.is_held(path) {
            return true;
        }
        if self.files.is_stored(path) {
            if !Path::new(path).exists() {
                return true; // already gone (moved out by Explorer)
            }
            let Some(desktop) = self.files.home_desktop() else { return false };
            return match self.files.give_back(path, desktop) {
                Ok(dest) => {
                    self.retarget_portals(path, &dest.to_string_lossy());
                    true
                }
                Err(e) => {
                    log(&format!("Could not move {path} back to the desktop: {e}"));
                    false
                }
            };
        }
        self.links.discard(path);
        true
    }

    /// Tells the user about stored files that could not be put back on the desktop.
    pub fn warn_stuck(&self, paths: &[String]) {
        let names: Vec<String> = paths.iter().take(8).map(|p| shell::display_name(p)).collect();
        let more = if paths.len() > names.len() { format!("\n...and {} more", paths.len() - names.len()) } else { String::new() };
        let text = crate::util::wide(&format!(
            "These could not be moved back to the desktop:\n\n{}{}\n\nThey are safe in {}",
            names.join("\n"),
            more,
            self.files.root().display()
        ));
        unsafe {
            MessageBoxW(Some(self.msg_hwnd), windows::core::PCWSTR(text.as_ptr()), windows::core::w!("Corral"), MB_OK | MB_ICONWARNING);
        }
    }

    /// True when dropping `path` into a fence would move it into Corral's folder.
    pub fn will_move_in(&self, path: &str) -> bool {
        self.files.is_desktop_item(path) && !self.is_held(path) && !self.files.is_stored(path)
    }

    /// The path a fence should keep for something that arrived from `source`.
    ///
    /// * Items already inside Corral's folders stay as they are.
    /// * Things on the desktop (not already referenced by a fence) are moved into Corral's folder, or copied
    ///   when `intake` is [`Intake::Copy`]. If that is not possible the fall-back is the older behaviour.
    /// * Shortcuts from anywhere else are copied into the link store; other files and folders are referenced.
    pub fn take(&self, source: &str, existing: &[String], intake: Intake) -> String {
        if intake == Intake::AsIs || self.files.is_stored(source) || self.links.is_stored(source) {
            return source.to_string();
        }
        // Moving a file another fence still points at would break that fence.
        if self.will_move_in(source) && Path::new(source).exists() {
            let copy_only = intake == Intake::Copy;
            match self.files.take_in(source, copy_only) {
                Ok(dest) => {
                    let dest_s = dest.to_string_lossy().into_owned();
                    if !copy_only {
                        self.retarget_portals(source, &dest_s);
                    }
                    return dest_s;
                }
                Err(e) => log(&format!("Could not move {source} into Corral: {e}")),
            }
        }
        self.links.adopt(source, existing)
    }

    /// If a folder that a portal fence mirrors (or an ancestor of it) was moved from `from` to `to`,
    /// update the portal fence so it continues showing the folder instead of going blank.
    fn retarget_portals(&self, from: &str, to: &str) {
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in fences {
            let updated = f
                .data
                .borrow()
                .portal_path
                .as_deref()
                .and_then(|p| layout::retarget_portal_path(p, from, to));
            if let Some(new_path) = updated {
                f.change_portal(&new_path);
            }
        }
    }

    /// One-time upgrade for fences saved before shortcuts were copied: any shortcut a fence still points at
    /// outside Corral's store is copied in now, while the original exists. Safe to run on every start.
    fn adopt_existing_shortcuts(&self) {
        let mut changed = false;
        let mut cfg = self.config.borrow_mut();
        for fence in cfg.fences.iter_mut().filter(|f| f.portal_path.is_none()) {
            let mut adopted: Vec<String> = Vec::new();
            let mut fence_changed = false;
            for item in &fence.items {
                let kept = if self.files.is_stored(item) {
                    item.clone()
                } else {
                    self.links.adopt(item, &adopted)
                };
                if !kept.eq_ignore_ascii_case(item) {
                    fence_changed = true;
                }
                if adopted.iter().any(|a| a.eq_ignore_ascii_case(&kept)) {
                    fence_changed = true; // collapsed a duplicate
                } else {
                    adopted.push(kept);
                }
            }
            if fence_changed {
                fence.items = adopted;
                changed = true;
            }
        }
        drop(cfg);
        if changed {
            self.request_save();
        }
    }

    // ==========================================================================================================
    // Settings

    pub fn set_locked(&self, v: bool) {
        self.config.borrow_mut().locked = v;
        self.request_save();
    }

    pub fn set_snap(&self, v: bool) {
        self.config.borrow_mut().snap_to_edges = v;
        self.request_save();
    }

    pub fn set_peek(&self, v: bool) {
        self.config.borrow_mut().peek_on_hover = v;
        self.request_save();
    }

    pub fn set_opacity(&self, percent: i32) {
        self.config.borrow_mut().opacity = percent;
        self.refresh_backdrops();
        self.request_save();
    }

    pub fn set_blur(&self, mode: crate::config::BlurMode) {
        self.config.borrow_mut().blur = mode;
        self.refresh_backdrops();
        self.request_save();
    }

    pub fn set_default_tint(&self, hex: &str) {
        self.config.borrow_mut().tint = hex.to_string();
        self.refresh_backdrops();
        self.request_save();
    }

    pub fn set_fence_tint(&self, fence: &Fence, hex: Option<String>) {
        fence.data.borrow_mut().tint = hex;
        fence.apply_backdrop();
        fence.render();
        self.request_save();
    }

    pub fn set_fence_opacity(&self, fence: &Fence, opacity: Option<i32>) {
        fence.data.borrow_mut().opacity = opacity.map(|v| v.clamp(0, 100));
        fence.apply_backdrop();
        fence.render();
        self.request_save();
    }

    pub fn set_fence_blur(&self, fence: &Fence, blur: Option<crate::config::BlurMode>) {
        fence.data.borrow_mut().blur = blur;
        fence.apply_backdrop();
        fence.render();
        self.request_save();
    }

    pub fn set_fence_title_tint(&self, fence: &Fence, hex: Option<String>) {
        fence.data.borrow_mut().title_tint = hex;
        fence.render();
        self.request_save();
    }

    fn refresh_backdrops(&self) {
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in fences {
            f.apply_backdrop();
            f.render();
        }
    }

    pub fn set_double_click_mode(&self, mode: DoubleClickMode) {
        self.config.borrow_mut().double_click_action = Some(mode);
        self.request_save();
    }

    // ==========================================================================================================
    // Desktop icons and fence visibility

    fn apply_desktop_icons(&self) {
        let hide_setting = self.config.borrow().hide_desktop_icons;
        crate::desktop::set_icons_visible(!self.model.get().icons_hidden(hide_setting));
    }

    pub fn set_hide_icons(&self, hidden: bool) {
        self.config.borrow_mut().hide_desktop_icons = hidden;
        self.apply_desktop_icons();
        self.request_save();
    }

    fn show_fences(&self, visible: bool) {
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        for f in fences {
            f.set_visible(visible);
        }
    }

    /// Hide or show every fence (the tray commands). They never hide the real icons themselves.
    pub fn toggle_fences_visible(&self) {
        let mut m = self.model.get();
        m.toggle_fences(false);
        self.model.set(m);
        self.show_fences(m.fences_visible);
        self.apply_desktop_icons();
    }

    /// A double-click landed on empty desktop. Shift always means "icons only".
    pub fn on_desktop_double_click(&self, shift: bool) {
        let mode = self.config.borrow().double_click_mode();
        let mut hide = self.config.borrow().hide_desktop_icons;
        let mut m = self.model.get();
        let was_visible = m.fences_visible;
        let changed = m.on_double_click(shift, mode, &mut hide);
        self.model.set(m);
        if changed {
            self.config.borrow_mut().hide_desktop_icons = hide;
            self.request_save();
        }
        if m.fences_visible != was_visible {
            self.show_fences(m.fences_visible);
        }
        self.apply_desktop_icons();
    }

    // ==========================================================================================================
    // Layout helpers

    /// Snaps a proposed rectangle to the screen edges and neighbouring fences.
    pub fn snap_rect(&self, hwnd: HWND, r: Rect, mode: DragMode, scale: f32) -> Rect {
        let others: Vec<Rect> = self
            .fences
            .borrow()
            .iter()
            .filter(|f| f.hwnd() != hwnd && unsafe { IsWindowVisible(f.hwnd()) }.as_bool())
            .map(|f| f.rect())
            .collect();
        layout::snap(r, mode, &others, shell::work_area_for(r), scale)
    }

    /// Reconciles every fence's on-screen position against the currently connected monitors.
    /// Fences whose home monitor reconnected move back onto that exact monitor; fences whose home
    /// monitor is temporarily absent are parked on the primary monitor without losing their saved home position.
    pub fn keep_on_screen(&self) {
        let monitors = Self::monitor_slots();
        if monitors.is_empty() {
            return;
        }
        let s = shell::system_scale();
        let fences: Vec<Rc<Fence>> = self.fences.borrow().clone();
        let mut park_index = 0usize;
        let mut backfilled = false;
        for f in fences {
            let (x, y, w, h, mid, mname, mx, my) = {
                let d = f.data.borrow();
                let r = f.rect();
                (d.x, d.y, d.width, r.height(), d.monitor_id.clone(), d.monitor_name.clone(), d.monitor_x, d.monitor_y)
            };
            let resolved = layout::resolve_fence_position(
                x,
                y,
                w,
                h,
                mid.as_deref(),
                mname.as_deref(),
                mx,
                my,
                &monitors,
                park_index,
                s,
            );
            if resolved.parked {
                park_index += 1;
                f.park_at(resolved.x, resolved.y);
            } else {
                if let Some((id, name, rx, ry)) = resolved.backfill_monitor {
                    let mut d = f.data.borrow_mut();
                    d.monitor_id = Some(id);
                    d.monitor_name = Some(name);
                    d.monitor_x = Some(rx);
                    d.monitor_y = Some(ry);
                    backfilled = true;
                }
                f.restore_to(resolved.x, resolved.y);
            }
        }
        if backfilled {
            self.request_save();
        }
    }

    /// Schedules a debounced monitor reconciliation (display topology changes often arrive in bursts).
    pub fn schedule_display_reconcile(&self) {
        unsafe {
            SetTimer(Some(self.msg_hwnd), TIMER_DISPLAY_CHANGE, 600, None);
        }
    }

    // ==========================================================================================================
    // Organize desktop

    /// Items on the desktop that are not already in a fence (and not mirrored by a portal fence).
    pub fn desktop_entries(&self) -> Vec<(String, bool)> {
        let fences = self.fences.borrow();
        let held: HashSet<String> = fences
            .iter()
            .filter(|f| !f.is_portal())
            .flat_map(|f| f.data.borrow().items.clone())
            .map(|p| p.to_lowercase())
            .collect();
        let portals: Vec<String> = fences
            .iter()
            .filter_map(|f| f.data.borrow().portal_path.clone())
            .collect();
        drop(fences);
        shell::desktop_entries(&held)
            .into_iter()
            .filter(|(p, _)| !portals.iter().any(|portal| layout::path_is_same_or_ancestor(p, portal)))
            .collect()
    }

    /// Creates category fences from the desktop contents. Everything is moved off the desktop into Corral's
    /// folder (what could not be moved is referenced, shortcuts copied). Returns how many items were placed.
    pub fn organize_desktop(&self, entries: Vec<(String, bool)>) -> usize {
        let total = entries.len();
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for title in layout::CATEGORY_ORDER {
            let mut originals: Vec<String> = entries
                .iter()
                .filter(|(p, is_dir)| layout::categorise(p, *is_dir) == title)
                .map(|(p, _)| p.clone())
                .collect();
            originals.sort_by_key(|p| shell::display_name(p).to_lowercase());
            let mut kept: Vec<String> = Vec::new();
            for src in originals {
                let adopted = self.take(&src, &kept, Intake::Move);
                if !kept.iter().any(|k| k.eq_ignore_ascii_case(&adopted)) {
                    kept.push(adopted);
                }
            }
            groups.push((title.to_string(), kept));
        }

        let mon = shell::cursor_pos()
            .and_then(|(cx, cy)| shell::monitor_for_point(cx, cy))
            .or_else(|| shell::all_monitors().into_iter().find(|m| m.is_primary));
        let (area, s, monitor_id, monitor_name) = match mon {
            Some(m) => (m.work, m.scale, Some(m.id), Some(m.device_name)),
            None => (shell::primary_work_area(), shell::system_scale(), None, None),
        };
        let plan = layout::plan_organize(groups, s, area);
        for p in plan {
            self.open_fence(FenceData {
                title: p.title,
                x: p.x,
                y: p.y,
                width: p.w,
                height: p.h,
                monitor_id: monitor_id.clone(),
                monitor_name: monitor_name.clone(),
                monitor_x: Some(p.x - area.left),
                monitor_y: Some(p.y - area.top),
                items: p.items,
                ..FenceData::default()
            });
        }
        self.save_now();
        total
    }
}
