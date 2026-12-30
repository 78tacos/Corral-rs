//! Pure geometry and list logic: the item grid, hit-testing, snapping, resizing, reordering and the
//! "Organize desktop" plan. Nothing here touches Windows, so all of it is unit-tested.

use crate::util::Rect;
use std::collections::HashSet;

// ---- sizes in device-independent pixels (1 dip = 1 px at 100% scaling) -----------------------------------------
pub const TITLE_H: i32 = 26;
pub const ROLLED_H: i32 = 28; // title row + the 1px border above and below
pub const MIN_W: i32 = 110;
pub const MIN_EXPANDED_H: i32 = 80;
pub const BORDER: i32 = 1;
const LIST_PAD: i32 = 4;

pub fn px(dip: i32, scale: f32) -> i32 {
    (dip as f32 * scale).round() as i32
}

/// Width of one item cell (icon plus room for the label and its margins).
pub fn cell_w_dip(icon_size: i32) -> i32 {
    icon_size + 38
}

pub fn cell_h_dip(icon_size: i32) -> i32 {
    icon_size + 46
}

// ---------------------------------------------------------------------------------------------------------
// The item grid

#[derive(Clone, Copy, Debug)]
pub struct ListLayout {
    /// The scrolling area, in window coordinates.
    pub area: Rect,
    pub cell_w: i32,
    pub cell_h: i32,
    pub cols: i32,
    pub count: usize,
    pub scroll: i32,
}

impl ListLayout {
    pub fn new(win_w: i32, win_h: i32, scale: f32, icon_size: i32, count: usize, scroll: i32) -> Self {
        let area = Rect::new(
            px(BORDER + LIST_PAD, scale),
            px(BORDER + TITLE_H + LIST_PAD, scale),
            win_w - px(BORDER + LIST_PAD, scale),
            win_h - px(BORDER + LIST_PAD, scale),
        );
        let cell_w = px(cell_w_dip(icon_size), scale).max(1);
        let cell_h = px(cell_h_dip(icon_size), scale).max(1);
        let cols = (area.width() / cell_w).max(1);
        ListLayout { area, cell_w, cell_h, cols, count, scroll }
    }

    pub fn rows(&self) -> i32 {
        (self.count as i32 + self.cols - 1) / self.cols
    }

    pub fn content_height(&self) -> i32 {
        self.rows() * self.cell_h
    }

    pub fn max_scroll(&self) -> i32 {
        (self.content_height() - self.area.height()).max(0)
    }

    /// Rectangle of item `i` in window coordinates, with the current scroll applied.
    pub fn item_rect(&self, i: usize) -> Rect {
        let col = i as i32 % self.cols;
        let row = i as i32 / self.cols;
        let left = self.area.left + col * self.cell_w;
        let top = self.area.top + row * self.cell_h - self.scroll;
        Rect::new(left, top, left + self.cell_w, top + self.cell_h)
    }

    pub fn hit_item(&self, x: i32, y: i32) -> Option<usize> {
        if !self.area.contains(x, y) {
            return None;
        }
        let col = (x - self.area.left) / self.cell_w.max(1);
        let row = (y - self.area.top + self.scroll) / self.cell_h.max(1);
        if col >= self.cols {
            return None;
        }
        let idx = (row * self.cols + col) as usize;
        (idx < self.count).then_some(idx)
    }

    /// Where a drop at (x, y) inserts: before the item under the cursor, or after it when the cursor is in its
    /// right half; at the end when over empty space.
    pub fn drop_index(&self, x: i32, y: i32) -> usize {
        match self.hit_item(x, y) {
            Some(i) => {
                let r = self.item_rect(i);
                if x > r.left + self.cell_w / 2 {
                    i + 1
                } else {
                    i
                }
            }
            None => self.count,
        }
    }

    /// All items whose cell intersects `sel` (in window coordinates).
    pub fn items_in_rect(&self, sel: Rect) -> Vec<usize> {
        if sel.width() <= 0 || sel.height() <= 0 {
            return Vec::new();
        }
        (0..self.count).filter(|&i| self.item_rect(i).intersects(&sel)).collect()
    }

    /// Scroll offset needed so item `i` is visible inside `self.area`, or `self.scroll` if already visible.
    pub fn scroll_to_item(&self, i: usize) -> i32 {
        if i >= self.count || self.area.height() <= 0 {
            return self.scroll;
        }
        let row = i as i32 / self.cols;
        let item_top = row * self.cell_h;
        let item_bottom = item_top + self.cell_h;
        let view_h = self.area.height();
        let next = if item_top < self.scroll {
            item_top
        } else if item_bottom > self.scroll + view_h {
            item_bottom - view_h
        } else {
            self.scroll
        };
        next.clamp(0, self.max_scroll())
    }

    /// The first and last items that can be on screen (for drawing only what is visible).
    pub fn visible_range(&self) -> std::ops::Range<usize> {
        let first_row = (self.scroll / self.cell_h.max(1)).max(0);
        let last_row = (self.scroll + self.area.height()) / self.cell_h.max(1);
        let start = (first_row * self.cols) as usize;
        let end = (((last_row + 1) * self.cols) as usize).min(self.count);
        start.min(end)..end
    }

    /// The thin scroll thumb, or None when everything fits.
    pub fn scrollbar_thumb(&self, scale: f32) -> Option<Rect> {
        let content = self.content_height();
        let view = self.area.height();
        if content <= view || view <= 0 {
            return None;
        }
        let track_h = view;
        let thumb_h = ((view as f32 / content as f32) * track_h as f32).round().max(px(24, scale) as f32) as i32;
        let travel = (track_h - thumb_h).max(1);
        let top = self.area.top + (self.scroll as f32 / self.max_scroll().max(1) as f32 * travel as f32).round() as i32;
        let w = px(4, scale).max(3);
        let right = self.area.right + px(LIST_PAD - 1, scale);
        Some(Rect::new(right - w, top, right, top + thumb_h))
    }
}

pub fn normalized_rect(x1: i32, y1: i32, x2: i32, y2: i32) -> Rect {
    Rect::new(x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2))
}

fn norm_path(p: &str) -> String {
    p.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// True when `candidate` is the same path as `target` or an ancestor directory of `target` (case-insensitive).
pub fn path_is_same_or_ancestor(candidate: &str, target: &str) -> bool {
    let c = norm_path(candidate);
    let t = norm_path(target);
    if c.is_empty() || t.is_empty() {
        return false;
    }
    if c == t {
        return true;
    }
    t.starts_with(&c) && t.as_bytes().get(c.len()) == Some(&b'\\')
}

/// If a folder moved from `moved_from` to `moved_to` contains (or equals) `portal`, returns the updated
/// portal path so the portal fence transparently follows the moved folder instead of going blank.
pub fn retarget_portal_path(portal: &str, moved_from: &str, moved_to: &str) -> Option<String> {
    let p_norm = norm_path(portal);
    let f_norm = norm_path(moved_from);
    if p_norm.is_empty() || f_norm.is_empty() {
        return None;
    }
    let to_clean = moved_to.trim().trim_end_matches(['\\', '/']);
    if p_norm == f_norm {
        return Some(to_clean.to_string());
    }
    if p_norm.starts_with(&f_norm) && p_norm.as_bytes().get(f_norm.len()) == Some(&b'\\') {
        let p_clean = portal.trim().replace('/', "\\");
        let suffix = &p_clean[f_norm.len()..];
        return Some(format!("{to_clean}{suffix}"));
    }
    None
}

// ---------------------------------------------------------------------------------------------------------
// Monitor-aware fence placement

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorSlot {
    pub id: String,
    pub device_name: String,
    pub work: Rect,
    pub is_primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPlacement {
    pub x: i32,
    pub y: i32,
    /// True when the fence's home monitor is currently disconnected, so we temporarily parked it on a
    /// visible monitor. While parked, saving must NOT overwrite the fence's remembered home monitor/position.
    pub parked: bool,
    /// When a legacy config (no monitor_id yet) lands on a visible monitor, we can backfill its home monitor.
    pub backfill_monitor: Option<(String, String, i32, i32)>,
}

/// Clamps `(x, y)` so a fence of size `(w, h)` stays reachable inside `work` (at least its title bar and
/// meaningful width remain on-screen).
pub fn clamp_to_work_area(x: i32, y: i32, w: i32, h: i32, work: Rect) -> (i32, i32) {
    let max_x = (work.right - w.min(work.width())).max(work.left);
    let max_y = (work.bottom - h.min(work.height())).max(work.top);
    (x.clamp(work.left, max_x), y.clamp(work.top, max_y))
}

/// Resolves where a fence should be placed on screen given its saved data and the currently connected monitors.
///
/// * If the fence's remembered `monitor_id` is connected, restores it onto that exact monitor using its saved
///   monitor-relative offset `(monitor_x, monitor_y)` (clamped inside that monitor's work area).
/// * If the fence has a `monitor_id` that is NOT currently connected, parks it temporarily on the primary
///   monitor (staggered by `park_index`) with `parked = true` so its saved home monitor & position survive!
/// * For older configs with no `monitor_id`, checks `monitor_name` or whether `(x, y, w, h)` intersects any
///   connected monitor, and backfills the monitor identity when found.
pub fn resolve_fence_position(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    monitor_id: Option<&str>,
    monitor_name: Option<&str>,
    monitor_x: Option<i32>,
    monitor_y: Option<i32>,
    monitors: &[MonitorSlot],
    park_index: usize,
    scale: f32,
) -> ResolvedPlacement {
    if monitors.is_empty() {
        return ResolvedPlacement { x, y, parked: false, backfill_monitor: None };
    }
    let primary = monitors.iter().find(|m| m.is_primary).unwrap_or(&monitors[0]);
    let saved_rect = Rect::new(x, y, x + w.max(1), y + h.max(1));

    // 1. Exact hardware monitor ID match
    if let Some(want_id) = monitor_id.filter(|s| !s.trim().is_empty()) {
        if let Some(mon) = monitors.iter().find(|m| m.id.eq_ignore_ascii_case(want_id)) {
            let raw_x = monitor_x.map(|rx| mon.work.left + rx).unwrap_or(x);
            let raw_y = monitor_y.map(|ry| mon.work.top + ry).unwrap_or(y);
            let (cx, cy) = clamp_to_work_area(raw_x, raw_y, w, h, mon.work);
            return ResolvedPlacement { x: cx, y: cy, parked: false, backfill_monitor: None };
        }
        // Monitor ID was recorded, and that physical monitor is currently absent:
        // park temporarily on primary without losing the saved home position.
        let step = px(32, scale);
        let offset = step * (park_index as i32 % 8);
        let (cx, cy) = clamp_to_work_area(primary.work.left + px(60, scale) + offset, primary.work.top + px(60, scale) + offset, w, h, primary.work);
        return ResolvedPlacement { x: cx, y: cy, parked: true, backfill_monitor: None };
    }

    // 2. Legacy / CLI config without monitor_id: try monitor_name first if relative offsets exist
    if let Some(want_name) = monitor_name.filter(|s| !s.trim().is_empty()) {
        if let Some(mon) = monitors.iter().find(|m| m.device_name.eq_ignore_ascii_case(want_name)) {
            let raw_x = monitor_x.map(|rx| mon.work.left + rx).unwrap_or(x);
            let raw_y = monitor_y.map(|ry| mon.work.top + ry).unwrap_or(y);
            let (cx, cy) = clamp_to_work_area(raw_x, raw_y, w, h, mon.work);
            return ResolvedPlacement {
                x: cx,
                y: cy,
                parked: false,
                backfill_monitor: Some((mon.id.clone(), mon.device_name.clone(), cx - mon.work.left, cy - mon.work.top)),
            };
        }
    }

    // 3. Legacy config with raw virtual-desktop (x, y): check which connected monitor it overlaps most
    let best = monitors
        .iter()
        .filter_map(|m| {
            let ix0 = saved_rect.left.max(m.work.left);
            let iy0 = saved_rect.top.max(m.work.top);
            let ix1 = saved_rect.right.min(m.work.right);
            let iy1 = saved_rect.bottom.min(m.work.bottom);
            if ix1 > ix0 && iy1 > iy0 {
                Some(((ix1 - ix0) as i64 * (iy1 - iy0) as i64, m))
            } else {
                None
            }
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, m)| m);

    if let Some(mon) = best {
        return ResolvedPlacement {
            x,
            y,
            parked: false,
            backfill_monitor: Some((mon.id.clone(), mon.device_name.clone(), x - mon.work.left, y - mon.work.top)),
        };
    }

    // 4. Legacy config completely off-screen (e.g. saved while a secondary monitor was connected, now unplugged):
    // park temporarily on primary without erasing the saved (x, y) in case the monitor comes back.
    let step = px(32, scale);
    let offset = step * (park_index as i32 % 8);
    let (cx, cy) = clamp_to_work_area(primary.work.left + px(60, scale) + offset, primary.work.top + px(60, scale) + offset, w, h, primary.work);
    ResolvedPlacement { x: cx, y: cy, parked: true, backfill_monitor: None }
}

// ---------------------------------------------------------------------------------------------------------
// Moving, resizing and snapping

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragMode {
    Move,
    Resize { left: bool, top: bool, right: bool, bottom: bool },
}

impl DragMode {
    pub fn resize(l: bool, t: bool, r: bool, b: bool) -> Self {
        DragMode::Resize { left: l, top: t, right: r, bottom: b }
    }
}

/// Where a point in a fence's window is, for choosing a cursor and what a mouse-down starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Title,
    Grip(DragMode),
    Body,
}

/// Grips are 5px on the sides and bottom, 3px on top, 10px at corners (as in the C# build).
pub fn zone_at(x: i32, y: i32, w: i32, h: i32, scale: f32, rolled: bool) -> Zone {
    let side = px(5, scale);
    let top = px(3, scale);
    let corner = px(10, scale);
    let l = x < side;
    let r = x >= w - side;
    let t = y < top;
    let b = y >= h - side && !rolled;
    let cl = x < corner;
    let cr = x >= w - corner;
    let ct = y < corner;
    let cb = y >= h - corner && !rolled;

    if (cl && ct && (l || t)) || (cl && cb && (l || b)) || (cr && ct && (r || t)) || (cr && cb && (r || b)) {
        return Zone::Grip(DragMode::resize(cl, ct, cr, cb));
    }
    if l {
        return Zone::Grip(DragMode::resize(true, false, false, false));
    }
    if r {
        return Zone::Grip(DragMode::resize(false, false, true, false));
    }
    if b {
        return Zone::Grip(DragMode::resize(false, false, false, true));
    }
    if t {
        return Zone::Grip(DragMode::resize(false, true, false, false));
    }
    if y < px(BORDER + TITLE_H, scale) {
        Zone::Title
    } else {
        Zone::Body
    }
}

/// The rectangle a drag produces from where it started, before snapping.
pub fn apply_drag(start: Rect, mode: DragMode, dx: i32, dy: i32, min_w: i32, min_h: i32) -> Rect {
    let mut r = start;
    match mode {
        DragMode::Move => r.offset(dx, dy),
        DragMode::Resize { left, top, right, bottom } => {
            if left {
                r.left = (r.left + dx).min(r.right - min_w);
            }
            if right {
                r.right = (r.right + dx).max(r.left + min_w);
            }
            if top {
                r.top = (r.top + dy).min(r.bottom - min_h);
            }
            if bottom {
                r.bottom = (r.bottom + dy).max(r.top + min_h);
            }
        }
    }
    r
}

fn nearest(edge: i32, candidates: &[i32], threshold: i32) -> Option<i32> {
    let mut best: Option<i32> = None;
    for &c in candidates {
        let d = c - edge;
        if d.abs() <= threshold && best.map_or(true, |b| d.abs() < b.abs()) {
            best = Some(d);
        }
    }
    best
}

/// Snaps a proposed rectangle to the screen's work area and to neighbouring fences (leaving a small gap
/// against neighbours). For a move both edges compete; for a resize only the edges being dragged snap.
pub fn snap(mut r: Rect, mode: DragMode, others: &[Rect], work: Rect, scale: f32) -> Rect {
    let threshold = px(10, scale);
    let gap = px(8, scale);

    let mut lefts = vec![work.left];
    let mut rights = vec![work.right];
    let mut tops = vec![work.top];
    let mut bottoms = vec![work.bottom];
    for o in others {
        lefts.extend([o.left, o.right + gap]);
        rights.extend([o.right, o.left - gap]);
        tops.extend([o.top, o.bottom + gap]);
        bottoms.extend([o.bottom, o.top - gap]);
    }

    let (mv, l, rr, t, b) = match mode {
        DragMode::Move => (true, false, false, false, false),
        DragMode::Resize { left, top, right, bottom } => (false, left, right, top, bottom),
    };

    let pick = |near_start: Option<i32>, near_end: Option<i32>| match (near_start, near_end) {
        (Some(a), Some(b)) => Some(if a.abs() <= b.abs() { (a, true) } else { (b, false) }),
        (Some(a), None) => Some((a, true)),
        (None, Some(b)) => Some((b, false)),
        _ => None,
    };

    if mv || l || rr {
        let dl = (mv || l).then(|| nearest(r.left, &lefts, threshold)).flatten();
        let dr = (mv || rr).then(|| nearest(r.right, &rights, threshold)).flatten();
        if let Some((d, is_start)) = pick(dl, dr) {
            if mv {
                r.offset(d, 0);
            } else if is_start && l {
                r.left += d;
            } else if rr {
                r.right += d;
            }
        }
    }
    if mv || t || b {
        let dt = (mv || t).then(|| nearest(r.top, &tops, threshold)).flatten();
        let db = (mv || b).then(|| nearest(r.bottom, &bottoms, threshold)).flatten();
        if let Some((d, is_start)) = pick(dt, db) {
            if mv {
                r.offset(0, d);
            } else if is_start && t {
                r.top += d;
            } else if b {
                r.bottom += d;
            }
        }
    }
    r
}

// ---------------------------------------------------------------------------------------------------------
// Reordering

fn key(p: &str) -> String {
    p.to_lowercase()
}

/// Moves `moved` (kept in their existing relative order) so they sit at `index`, where `index` counts positions
/// in the list as it was before the move.
pub fn move_within(items: &mut Vec<String>, moved: &[String], index: usize) {
    let set: HashSet<String> = moved.iter().map(|p| key(p)).collect();
    let before = items.iter().take(index).filter(|p| set.contains(&key(p))).count();
    let ordered: Vec<String> = items.iter().filter(|p| set.contains(&key(p))).cloned().collect();
    items.retain(|p| !set.contains(&key(p)));
    let at = index.saturating_sub(before).min(items.len());
    items.splice(at..at, ordered);
}

/// Adds `fresh` paths at `index` (or the end), skipping any already present.
pub fn insert_new(items: &mut Vec<String>, fresh: &[String], index: Option<usize>) -> usize {
    let mut have: HashSet<String> = items.iter().map(|p| key(p)).collect();
    let add: Vec<String> = fresh.iter().filter(|p| have.insert(key(p))).cloned().collect();
    let n = add.len();
    let at = index.unwrap_or(items.len()).min(items.len());
    items.splice(at..at, add);
    n
}

// ---------------------------------------------------------------------------------------------------------
// Organize desktop

pub const CATEGORY_ORDER: [&str; 5] = ["Programs", "Folders", "Documents", "Pictures & Media", "Other"];

const PROGRAM_EXT: [&str; 8] = ["lnk", "exe", "url", "appref-ms", "bat", "cmd", "msi", "ps1"];
const DOCUMENT_EXT: [&str; 16] = [
    "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pdf", "txt", "rtf", "md", "csv", "odt", "ods", "one", "json", "xml",
];
const MEDIA_EXT: [&str; 16] = [
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "svg", "heic", "mp4", "mkv", "mov", "avi", "mp3", "wav", "flac", "m4a",
];

pub fn categorise(path: &str, is_dir: bool) -> &'static str {
    if is_dir {
        return "Folders";
    }
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if PROGRAM_EXT.contains(&ext.as_str()) {
        "Programs"
    } else if DOCUMENT_EXT.contains(&ext.as_str()) {
        "Documents"
    } else if MEDIA_EXT.contains(&ext.as_str()) {
        "Pictures & Media"
    } else {
        "Other"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedFence {
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub items: Vec<String>,
}

/// Lays out one fence per non-empty category, left to right, wrapping to a new row at the right edge.
/// `groups` are (category title, items) already in the order they should appear.
pub fn plan_organize(groups: Vec<(String, Vec<String>)>, scale: f32, area: Rect) -> Vec<PlannedFence> {
    let margin = px(20, scale);
    let gap = px(14, scale);
    let cell = px(cell_w_dip(48), scale);
    let cell_h = px(cell_h_dip(48), scale);
    let (mut x, mut y, mut row_h) = (area.left + margin, area.top + margin, 0);
    let mut out = Vec::new();

    for (title, items) in groups.into_iter().filter(|(_, i)| !i.is_empty()) {
        let n = items.len() as f64;
        let cols = ((n * 1.6).sqrt().ceil() as i32).clamp(3, 6);
        let rows = ((items.len() as i32 + cols - 1) / cols).min(5);
        let w = cols * cell + px(34, scale);
        let h = px(TITLE_H + 4, scale) + rows * cell_h + px(14, scale);

        if x + w > area.right - margin && x > area.left + margin {
            x = area.left + margin;
            y += row_h + gap;
            row_h = 0;
        }
        out.push(PlannedFence { title, x, y, w, h, items });
        x += w + gap;
        row_h = row_h.max(h);
    }
    out
}

// ---------------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    // ---- grid ----
    #[test]
    fn grid_fits_five_columns_in_a_440_wide_fence() {
        let l = ListLayout::new(440, 270, 1.0, 48, 7, 0);
        assert_eq!((l.cell_w, l.cell_h), (86, 94));
        assert_eq!(l.area, Rect::new(5, 31, 435, 265));
        assert_eq!(l.cols, 5);
        assert_eq!(l.rows(), 2);
        assert_eq!(l.content_height(), 188);
        assert_eq!(l.max_scroll(), 0);
        assert_eq!(l.item_rect(0), Rect::new(5, 31, 91, 125));
        assert_eq!(l.item_rect(5), Rect::new(5, 125, 91, 219)); // wraps to row 2
    }

    #[test]
    fn hit_testing_and_drop_index() {
        let l = ListLayout::new(440, 270, 1.0, 48, 7, 0);
        assert_eq!(l.hit_item(10, 40), Some(0));
        assert_eq!(l.hit_item(100, 40), Some(1));
        assert_eq!(l.hit_item(10, 130), Some(5));
        assert_eq!(l.hit_item(100, 130), Some(6));
        assert_eq!(l.hit_item(200, 130), None); // empty cell after the last item
        assert_eq!(l.hit_item(2, 40), None); // outside the list area
        // left half inserts before, right half after, empty space appends
        assert_eq!(l.drop_index(20, 40), 0);
        assert_eq!(l.drop_index(80, 40), 1);
        assert_eq!(l.drop_index(200, 130), 7);
    }

    #[test]
    fn scrolling_moves_items_and_limits() {
        let l = ListLayout::new(200, 200, 1.0, 48, 20, 0);
        assert!(l.max_scroll() > 0);
        let scrolled = ListLayout::new(200, 200, 1.0, 48, 20, 94);
        assert_eq!(scrolled.item_rect(0).top, l.item_rect(0).top - 94);
        assert_eq!(scrolled.hit_item(10, 40), Some(scrolled.cols as usize)); // second row is now at the top
        assert!(l.scrollbar_thumb(1.0).is_some());
        assert!(ListLayout::new(440, 270, 1.0, 48, 3, 0).scrollbar_thumb(1.0).is_none());
        let r = scrolled.visible_range();
        assert!(r.start >= 1 && r.end <= 20 && r.start < r.end);
    }

    #[test]
    fn grid_scales_with_dpi() {
        let l = ListLayout::new(660, 405, 1.5, 48, 4, 0);
        assert_eq!((l.cell_w, l.cell_h), (129, 141));
        assert_eq!(l.area.top, px(31, 1.5));
    }

    // ---- zones ----
    #[test]
    fn zones() {
        assert_eq!(zone_at(200, 10, 440, 270, 1.0, false), Zone::Title);
        assert_eq!(zone_at(200, 100, 440, 270, 1.0, false), Zone::Body);
        assert_eq!(zone_at(2, 100, 440, 270, 1.0, false), Zone::Grip(DragMode::resize(true, false, false, false)));
        assert_eq!(zone_at(437, 100, 440, 270, 1.0, false), Zone::Grip(DragMode::resize(false, false, true, false)));
        assert_eq!(zone_at(200, 268, 440, 270, 1.0, false), Zone::Grip(DragMode::resize(false, false, false, true)));
        assert_eq!(zone_at(200, 1, 440, 270, 1.0, false), Zone::Grip(DragMode::resize(false, true, false, false)));
        assert_eq!(zone_at(437, 267, 440, 270, 1.0, false), Zone::Grip(DragMode::resize(false, false, true, true)));
        assert_eq!(zone_at(2, 2, 440, 270, 1.0, false), Zone::Grip(DragMode::resize(true, true, false, false)));
        // a rolled-up fence has no bottom grip
        assert_eq!(zone_at(200, 26, 440, 28, 1.0, true), Zone::Title);
    }

    // ---- drag and snap ----
    #[test]
    fn resize_respects_minimums() {
        let start = Rect::new(100, 100, 400, 300);
        let r = apply_drag(start, DragMode::resize(true, false, false, false), 500, 0, 110, 80);
        assert_eq!(r.left, 400 - 110);
        let r = apply_drag(start, DragMode::resize(false, false, false, true), 0, -500, 110, 80);
        assert_eq!(r.bottom, 100 + 80);
        let r = apply_drag(start, DragMode::Move, 10, -5, 110, 80);
        assert_eq!(r, Rect::new(110, 95, 410, 295));
    }

    #[test]
    fn snap_to_screen_edges_and_neighbours() {
        let work = Rect::new(0, 0, 1920, 1080);
        // 6px from the left screen edge snaps flush
        let r = snap(Rect::new(6, 300, 306, 500), DragMode::Move, &[], work, 1.0);
        assert_eq!((r.left, r.right), (0, 300));
        // 40px away does not snap
        let r = snap(Rect::new(40, 300, 340, 500), DragMode::Move, &[], work, 1.0);
        assert_eq!(r.left, 40);
        // beside a neighbour it leaves an 8px gap
        let neighbour = Rect::new(500, 300, 800, 500);
        let r = snap(Rect::new(812, 300, 1112, 500), DragMode::Move, &[neighbour], work, 1.0);
        assert_eq!(r.left, 808);
        // aligns top edges with a neighbour
        let r = snap(Rect::new(900, 304, 1100, 404), DragMode::Move, &[neighbour], work, 1.0);
        assert_eq!(r.top, 300);
        // a resize only moves the dragged edge
        let r = snap(Rect::new(100, 100, 1915, 400), DragMode::resize(false, false, true, false), &[], work, 1.0);
        assert_eq!((r.left, r.right, r.top), (100, 1920, 100));
    }

    #[test]
    fn snap_threshold_scales_with_dpi() {
        let work = Rect::new(0, 0, 3000, 2000);
        // 12px away is outside 10px but inside 15px (150%)
        assert_eq!(snap(Rect::new(12, 50, 312, 250), DragMode::Move, &[], work, 1.0).left, 12);
        assert_eq!(snap(Rect::new(12, 50, 312, 250), DragMode::Move, &[], work, 1.5).left, 0);
    }

    // ---- reorder ----
    #[test]
    fn reorder_within_a_fence() {
        let mut v = s(&["a", "b", "c", "d", "e"]);
        move_within(&mut v, &s(&["d"]), 1); // drop d between a and b
        assert_eq!(v, s(&["a", "d", "b", "c", "e"]));

        let mut v = s(&["a", "b", "c", "d", "e"]);
        move_within(&mut v, &s(&["a"]), 4); // drop a before e
        assert_eq!(v, s(&["b", "c", "d", "a", "e"]));

        let mut v = s(&["a", "b", "c", "d", "e"]);
        move_within(&mut v, &s(&["b", "d"]), 5); // to the end, keeping relative order
        assert_eq!(v, s(&["a", "c", "e", "b", "d"]));

        let mut v = s(&["a", "b", "c"]);
        move_within(&mut v, &s(&["A"]), 3); // case-insensitive like paths
        assert_eq!(v, s(&["b", "c", "a"]));
    }

    #[test]
    fn insert_skips_duplicates_and_honours_index() {
        let mut v = s(&["a", "b"]);
        assert_eq!(insert_new(&mut v, &s(&["B", "c", "d"]), Some(1)), 2);
        assert_eq!(v, s(&["a", "c", "d", "b"]));
        assert_eq!(insert_new(&mut v, &s(&["e"]), None), 1);
        assert_eq!(v.last().unwrap(), "e");
        assert_eq!(insert_new(&mut v, &s(&["x"]), Some(99)), 1); // out-of-range index appends
    }

    // ---- organize ----
    #[test]
    fn categories() {
        assert_eq!(categorise("C:\\a\\Chrome.lnk", false), "Programs");
        assert_eq!(categorise("C:\\a\\setup.EXE", false), "Programs");
        assert_eq!(categorise("C:\\a\\Reports", true), "Folders");
        assert_eq!(categorise("C:\\a\\notes.TXT", false), "Documents");
        assert_eq!(categorise("C:\\a\\photo.JPG", false), "Pictures & Media");
        assert_eq!(categorise("C:\\a\\archive.zip", false), "Other");
        assert_eq!(categorise("C:\\a\\noextension", false), "Other");
    }

    #[test]
    fn organize_plan_wraps_rows_and_skips_empty_groups() {
        let area = Rect::new(0, 0, 1000, 700);
        let many: Vec<String> = (0..40).map(|i| format!("f{i}")).collect();
        let groups = vec![
            ("Programs".to_string(), many.clone()),
            ("Folders".to_string(), vec![]),
            ("Documents".to_string(), s(&["a", "b", "c"])),
            ("Other".to_string(), s(&["z"])),
        ];
        let plan = plan_organize(groups, 1.0, area);
        assert_eq!(plan.len(), 3, "empty group skipped");
        assert_eq!(plan[0].title, "Programs");
        assert_eq!((plan[0].x, plan[0].y), (20, 20));
        // 40 items: cols = ceil(sqrt(64)) = 8 -> clamped to 6, rows = min(7,5) = 5
        assert_eq!(plan[0].w, 6 * 86 + 34);
        assert_eq!(plan[0].h, 30 + 5 * 94 + 14);
        // fences never overlap and stay inside the area horizontally
        for (i, a) in plan.iter().enumerate() {
            assert!(a.x + a.w <= area.right || a.x == 20);
            for b in plan.iter().skip(i + 1) {
                let ra = Rect::new(a.x, a.y, a.x + a.w, a.y + a.h);
                let rb = Rect::new(b.x, b.y, b.x + b.w, b.y + b.h);
                assert!(!ra.intersects(&rb), "{a:?} overlaps {b:?}");
            }
        }
        // the second row starts below the tallest fence of the first
        let second_row = plan.iter().find(|p| p.y > 20);
        if let Some(p) = second_row {
            assert!(p.y >= plan[0].y + plan[0].h);
        }
    }

    #[test]
    fn degenerate_icon_size_never_divides_by_zero() {
        let l = ListLayout::new(300, 200, 1.0, -40, 3, 0);
        assert!(l.cell_w >= 1 && l.cell_h >= 1);
        let _ = l.hit_item(20, 50);
    }

    #[test]
    fn hit_item_never_panics_on_zero_cell_size() {
        let lay = ListLayout::new(300, 200, 1.0, -38, 1, 0);
        assert_eq!(lay.hit_item(lay.area.left, lay.area.top), Some(0));
    }

    // ---- marquee box selection & scroll-to-item ----
    #[test]
    fn marquee_selects_items_in_forward_and_reverse_boxes_and_when_scrolled() {
        let lay = ListLayout::new(440, 270, 1.0, 48, 10, 0);
        // Columns 0..4 on row 0 (y 31..125) and row 1 (y 125..219)
        let r = normalized_rect(10, 40, 180, 150);
        assert_eq!(lay.items_in_rect(r), vec![0, 1, 2, 5, 6, 7]);
        // Reverse drag produces identical normalized rectangle and selection
        let rev = normalized_rect(180, 150, 10, 40);
        assert_eq!(rev, r);
        assert_eq!(lay.items_in_rect(rev), vec![0, 1, 2, 5, 6, 7]);
        // Zero-area click selects nothing
        assert!(lay.items_in_rect(normalized_rect(50, 50, 50, 50)).is_empty());

        // Scrolled list: row 1 is now at the top
        let scrolled = ListLayout::new(200, 200, 1.0, 48, 12, 94);
        let hits = scrolled.items_in_rect(normalized_rect(10, 40, 180, 100));
        assert_eq!(hits, vec![2, 3]);
    }

    #[test]
    fn scroll_to_item_brings_offscreen_items_into_view() {
        let lay = ListLayout::new(200, 200, 1.0, 48, 20, 0);
        assert_eq!(lay.scroll_to_item(0), 0);
        let s_end = lay.scroll_to_item(19);
        assert!(s_end > 0 && s_end <= lay.max_scroll());
        let scrolled = ListLayout::new(200, 200, 1.0, 48, 20, s_end);
        assert_eq!(scrolled.scroll_to_item(0), 0);
    }

    // ---- monitor-aware placement ----
    #[test]
    fn monitor_placement_remembers_home_parks_when_unplugged_and_restores_on_reconnect() {
        let primary = MonitorSlot { id: "MON-A".into(), device_name: "\\\\.\\DISPLAY1".into(), work: Rect::new(0, 0, 1920, 1040), is_primary: true };
        let secondary_right = MonitorSlot { id: "MON-B".into(), device_name: "\\\\.\\DISPLAY2".into(), work: Rect::new(1920, 0, 3840, 1040), is_primary: false };
        let secondary_left = MonitorSlot { id: "MON-B".into(), device_name: "\\\\.\\DISPLAY3".into(), work: Rect::new(-1920, 0, 0, 1040), is_primary: false };

        // 1. Both monitors present: restores onto MON-B at its relative offset (200, 150)
        let r = resolve_fence_position(2120, 150, 320, 240, Some("MON-B"), Some("\\\\.\\DISPLAY2"), Some(200), Some(150), &[primary.clone(), secondary_right.clone()], 0, 1.0);
        assert_eq!((r.x, r.y, r.parked), (2120, 150, false));

        // 2. MON-B unplugged: parks temporarily on primary without losing MON-B identity; multiple fences stagger
        let p0 = resolve_fence_position(2120, 150, 320, 240, Some("MON-B"), Some("\\\\.\\DISPLAY2"), Some(200), Some(150), std::slice::from_ref(&primary), 0, 1.0);
        let p1 = resolve_fence_position(2500, 150, 320, 240, Some("MON-B"), Some("\\\\.\\DISPLAY2"), Some(580), Some(150), std::slice::from_ref(&primary), 1, 1.0);
        assert!(p0.parked && p1.parked);
        assert!(primary.work.contains(p0.x, p0.y));
        assert_ne!((p0.x, p0.y), (p1.x, p1.y), "parked fences should stagger instead of stacking identically");

        // 3. MON-B reconnects on the LEFT (negative coordinates!) and with a different \\.\DISPLAY name:
        //    hardware ID matches and restores the fence to (-1920 + 200, 150) = (-1720, 150)!
        let back = resolve_fence_position(2120, 150, 320, 240, Some("MON-B"), Some("\\\\.\\DISPLAY2"), Some(200), Some(150), &[primary.clone(), secondary_left.clone()], 0, 1.0);
        assert_eq!((back.x, back.y, back.parked), (-1720, 150, false));

        // 4. Legacy config with no monitor_id on secondary monitor backfills monitor_id & relative offsets
        let legacy = resolve_fence_position(2120, 150, 320, 240, None, None, None, None, &[primary.clone(), secondary_right.clone()], 0, 1.0);
        assert!(!legacy.parked);
        assert_eq!(legacy.backfill_monitor, Some(("MON-B".into(), "\\\\.\\DISPLAY2".into(), 200, 150)));
    }

    #[test]
    fn portal_path_matching_and_retargeting() {
        assert!(path_is_same_or_ancestor("C:\\Users\\Joe\\Desktop\\text files", "C:\\Users\\Joe\\Desktop\\text files"));
        assert!(path_is_same_or_ancestor("C:\\Users\\Joe\\Desktop\\text files\\", "c:/users/joe/desktop/text files/sub"));
        assert!(!path_is_same_or_ancestor("C:\\Users\\Joe\\Desktop\\text", "C:\\Users\\Joe\\Desktop\\text files"));

        assert_eq!(
            retarget_portal_path(
                "C:\\Users\\Joe\\Desktop\\text files",
                "C:\\Users\\Joe\\Desktop\\text files",
                "C:\\Users\\Joe\\AppData\\Local\\Corral\\Files\\text files",
            ),
            Some("C:\\Users\\Joe\\AppData\\Local\\Corral\\Files\\text files".to_string())
        );
        assert_eq!(
            retarget_portal_path(
                "C:\\Users\\Joe\\Desktop\\text files\\notes",
                "C:\\Users\\Joe\\Desktop\\text files",
                "C:\\Users\\Joe\\AppData\\Local\\Corral\\Files\\text files",
            ),
            Some("C:\\Users\\Joe\\AppData\\Local\\Corral\\Files\\text files\\notes".to_string())
        );
        assert_eq!(
            retarget_portal_path(
                "C:\\Users\\Joe\\Desktop\\text files 2",
                "C:\\Users\\Joe\\Desktop\\text files",
                "C:\\Users\\Joe\\AppData\\Local\\Corral\\Files\\text files",
            ),
            None
        );
    }
}
