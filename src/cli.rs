//! Command-line interface for Corral (`corral-cli`), designed for AI agents and scripts to inspect
//! the desktop & fences, organize items, apply custom sorting plans, and live-reload the running GUI.

use crate::config::{AppConfig, BlurMode, ConfigStore, FenceData};
use crate::file_store::FileStore;
use crate::layout;
use crate::link_store::{self, LinkStore};
use crate::shell::{self, MonitorInfo};
use crate::util::Rect;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use windows::core::w;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{OpenEventW, OpenMutexW, SetEvent, EVENT_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE};

/// Signals a running Corral GUI to exit cleanly. Returns true if an instance was signaled.
pub fn signal_quit() -> bool {
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, w!("Corral.Quit")) {
            let ok = SetEvent(ev).is_ok();
            let _ = CloseHandle(ev);
            return ok;
        }
    }
    false
}

/// Signals a running Corral GUI to reload `config.json` live. Returns true if an instance was signaled.
pub fn signal_reload() -> bool {
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, w!("Corral.Reload")) {
            let ok = SetEvent(ev).is_ok();
            let _ = CloseHandle(ev);
            return ok;
        }
    }
    false
}

/// True if a Corral GUI instance is currently running in this session.
pub fn is_gui_running() -> bool {
    unsafe {
        if let Ok(m) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Corral.SingleInstance")) {
            let _ = CloseHandle(m);
            return true;
        }
    }
    false
}

/// Runs `corral-cli` against `std::env::args()`, stdin, stdout, and stderr. Returns the process exit code.
pub fn run_cli() -> i32 {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let code = execute(&args, &mut stdin, &mut stdout, &mut stderr);
    unsafe {
        CoUninitialize();
    }
    code
}

struct GlobalOpts {
    config_path: Option<PathBuf>,
    desktop_override: Option<PathBuf>,
    json: bool,
    no_reload: bool,
}

/// Testable entry point for `corral-cli`.
pub fn execute<R: Read, W1: Write, W2: Write>(
    raw_args: &[String],
    stdin: &mut R,
    out: &mut W1,
    err: &mut W2,
) -> i32 {
    let mut opts = GlobalOpts {
        config_path: None,
        desktop_override: None,
        json: false,
        no_reload: false,
    };
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--json" => {
                opts.json = true;
                i += 1;
            }
            "--no-reload" => {
                opts.no_reload = true;
                i += 1;
            }
            "--config" => {
                if i + 1 >= raw_args.len() {
                    let _ = writeln!(err, "error: --config requires a file path");
                    return 2;
                }
                opts.config_path = Some(PathBuf::from(&raw_args[i + 1]));
                i += 2;
            }
            "--desktop" => {
                if i + 1 >= raw_args.len() {
                    let _ = writeln!(err, "error: --desktop requires a folder path");
                    return 2;
                }
                opts.desktop_override = Some(PathBuf::from(&raw_args[i + 1]));
                i += 2;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }

    if rest.is_empty() || matches!(rest[0].as_str(), "help" | "--help" | "-h") {
        print_help(out);
        return 0;
    }

    let cmd = rest[0].as_str();
    let args = &rest[1..];
    match dispatch(cmd, args, &opts, stdin, out) {
        Ok(()) => 0,
        Err(msg) => {
            if opts.json {
                let _ = writeln!(out, "{}", serde_json::json!({ "ok": false, "error": msg }));
            } else {
                let _ = writeln!(err, "error: {msg}");
            }
            1
        }
    }
}

struct Ctx {
    store: ConfigStore,
    config: AppConfig,
    links: LinkStore,
    files: FileStore,
    desktops: Vec<PathBuf>,
    json: bool,
    no_reload: bool,
}

impl Ctx {
    fn open(opts: &GlobalOpts) -> Self {
        let store = ConfigStore::new(opts.config_path.clone());
        let config = store.load();
        let links = LinkStore::new(store.directory().join("Links"));
        let files_root = match config.files_folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
            Some(custom) => PathBuf::from(custom),
            None if store.is_custom() => store.directory().join("Files"),
            None => shell::local_app_data().join("Corral").join("Files"),
        };
        let desktops = match &opts.desktop_override {
            Some(d) => vec![d.clone()],
            None => shell::desktop_folders(),
        };
        let files = FileStore::new(files_root, desktops.clone());
        Ctx { store, config, links, files, desktops, json: opts.json, no_reload: opts.no_reload }
    }

    fn save_and_notify(&self) -> bool {
        self.store.save(&self.config);
        if !self.no_reload && !self.store.is_custom() {
            signal_reload()
        } else {
            false
        }
    }

    fn is_held(&self, path: &str) -> bool {
        let lower = path.to_lowercase();
        self.config.fences.iter().any(|f| {
            f.portal_path.is_none() && f.items.iter().any(|p| p.to_lowercase() == lower)
        })
    }

    fn take(&mut self, source: &str, existing: &[String], mode: IntakeMode) -> String {
        if mode == IntakeMode::AsIs || self.files.is_stored(source) || self.links.is_stored(source) {
            return source.to_string();
        }
        if self.files.is_desktop_item(source) && !self.is_held(source) && Path::new(source).exists() {
            let copy_only = mode == IntakeMode::Copy;
            if let Ok(dest) = self.files.take_in(source, copy_only) {
                let dest_s = dest.to_string_lossy().into_owned();
                if !copy_only {
                    self.retarget_portals(source, &dest_s);
                }
                return dest_s;
            }
        }
        self.links.adopt(source, existing)
    }

    fn retarget_portals(&mut self, from: &str, to: &str) {
        for f in &mut self.config.fences {
            if let Some(new_path) = f.portal_path.as_deref().and_then(|p| layout::retarget_portal_path(p, from, to)) {
                f.portal_path = Some(new_path);
            }
        }
    }

    fn release_if_unused(&mut self, path: &str) -> bool {
        if self.is_held(path) {
            return true;
        }
        if self.files.is_stored(path) {
            if !Path::new(path).exists() {
                return true;
            }
            let Some(desktop) = self.files.home_desktop().map(Path::to_path_buf) else { return false };
            return match self.files.give_back(path, &desktop) {
                Ok(dest) => {
                    self.retarget_portals(path, &dest.to_string_lossy());
                    true
                }
                Err(_) => false,
            };
        }
        self.links.discard(path);
        true
    }

    fn desktop_items_unorganized(&self) -> Vec<DesktopItemInfo> {
        let held: HashSet<String> = self
            .config
            .fences
            .iter()
            .filter(|f| f.portal_path.is_none())
            .flat_map(|f| f.items.iter())
            .map(|p| p.to_lowercase())
            .collect();
        let portals: Vec<String> = self
            .config
            .fences
            .iter()
            .filter_map(|f| f.portal_path.clone())
            .collect();
        let raw = collect_desktop_entries(&self.desktops, &held);
        raw.into_iter()
            .filter(|(path, _)| !portals.iter().any(|portal| layout::path_is_same_or_ancestor(path, portal)))
            .map(|(path, is_dir)| inspect_item(&path, is_dir))
            .collect()
    }

    fn find_fence_index(&self, selector: &str) -> Result<usize, String> {
        let q = selector.trim();
        if q.is_empty() {
            return Err("empty Corral module selector".to_string());
        }
        // 1. Exact ID match
        if let Some(idx) = self.config.fences.iter().position(|f| f.id.eq_ignore_ascii_case(q)) {
            return Ok(idx);
        }
        // 2. Exact case-insensitive title match
        let title_matches: Vec<usize> = self
            .config
            .fences
            .iter()
            .enumerate()
            .filter(|(_, f)| f.title.eq_ignore_ascii_case(q))
            .map(|(i, _)| i)
            .collect();
        if title_matches.len() == 1 {
            return Ok(title_matches[0]);
        }
        if title_matches.len() > 1 {
            return Err(format!("multiple Corral modules share title \"{q}\"; specify the Corral module ID instead"));
        }
        // 3. Unique ID prefix match
        let prefix_matches: Vec<usize> = self
            .config
            .fences
            .iter()
            .enumerate()
            .filter(|(_, f)| f.id.to_lowercase().starts_with(&q.to_lowercase()))
            .map(|(i, _)| i)
            .collect();
        if prefix_matches.len() == 1 {
            return Ok(prefix_matches[0]);
        }
        Err(format!("no Corral module matching \"{q}\""))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IntakeMode {
    Move,
    Copy,
    AsIs,
}

#[derive(Serialize)]
struct MonitorOut {
    index: usize,
    id: String,
    device_name: String,
    is_primary: bool,
    bounds: [i32; 4],
    work_area: [i32; 4],
    scale: f32,
}

impl MonitorOut {
    fn from_info(index: usize, m: &MonitorInfo) -> Self {
        MonitorOut {
            index,
            id: m.id.clone(),
            device_name: m.device_name.clone(),
            is_primary: m.is_primary,
            bounds: [m.bounds.left, m.bounds.top, m.bounds.right, m.bounds.bottom],
            work_area: [m.work.left, m.work.top, m.work.right, m.work.bottom],
            scale: m.scale,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
struct DesktopItemInfo {
    path: String,
    name: String,
    file_name: String,
    is_dir: bool,
    extension: String,
    category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

fn inspect_item(path: &str, is_dir: bool) -> DesktopItemInfo {
    let p = Path::new(path);
    let file_name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = shell::display_name(path);
    let category = layout::categorise(path, is_dir).to_string();
    let target = if ext == "lnk" { link_store::resolve_target(path) } else { None };
    let url = if ext == "url" { parse_url_target(path) } else { None };
    DesktopItemInfo { path: path.to_string(), name, file_name, is_dir, extension: ext, category, target, url }
}

fn parse_url_target(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("URL") && !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn collect_desktop_entries(folders: &[PathBuf], skip_lower: &HashSet<String>) -> Vec<(String, bool)> {
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    use std::os::windows::fs::MetadataExt;
    let mut out = Vec::new();
    for folder in folders {
        let Ok(rd) = std::fs::read_dir(folder) else { continue };
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_attributes() & HIDDEN_OR_SYSTEM != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name == "desktop.ini" {
                continue;
            }
            let path = entry.path().to_string_lossy().into_owned();
            if skip_lower.contains(&path.to_lowercase()) {
                continue;
            }
            out.push((path, meta.is_dir()));
        }
    }
    out.sort_by_key(|(p, _)| p.to_lowercase());
    out
}

#[derive(Serialize)]
struct FenceSummary {
    id: String,
    title: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    rolled_up: bool,
    icon_size: i32,
    tint: Option<String>,
    opacity: Option<i32>,
    blur: Option<BlurMode>,
    title_tint: Option<String>,
    monitor_id: Option<String>,
    monitor_name: Option<String>,
    portal_path: Option<String>,
    item_count: usize,
    items: Vec<ItemSummary>,
}

#[derive(Serialize)]
struct ItemSummary {
    path: String,
    name: String,
    exists: bool,
}

fn summarize_fence(f: &FenceData) -> FenceSummary {
    let items: Vec<ItemSummary> = f
        .items
        .iter()
        .map(|p| ItemSummary { path: p.clone(), name: shell::display_name(p), exists: Path::new(p).exists() })
        .collect();
    FenceSummary {
        id: f.id.clone(),
        title: f.title.clone(),
        x: f.x,
        y: f.y,
        width: f.width,
        height: f.height,
        rolled_up: f.rolled_up,
        icon_size: f.icon_size,
        tint: f.tint.clone(),
        opacity: f.opacity,
        blur: f.blur,
        title_tint: f.title_tint.clone(),
        monitor_id: f.monitor_id.clone(),
        monitor_name: f.monitor_name.clone(),
        portal_path: f.portal_path.clone(),
        item_count: items.len(),
        items,
    }
}

fn resolve_monitor(spec: Option<&str>, monitors: &[MonitorInfo]) -> Result<MonitorInfo, String> {
    if monitors.is_empty() {
        return Ok(MonitorInfo {
            id: "primary".to_string(),
            device_name: "\\\\.\\DISPLAY1".to_string(),
            bounds: Rect::new(0, 0, 1920, 1080),
            work: shell::primary_work_area(),
            scale: shell::system_scale(),
            is_primary: true,
        });
    }
    let Some(spec) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(monitors.iter().find(|m| m.is_primary).unwrap_or(&monitors[0]).clone());
    };
    if spec.eq_ignore_ascii_case("primary") {
        return Ok(monitors.iter().find(|m| m.is_primary).unwrap_or(&monitors[0]).clone());
    }
    if let Ok(idx) = spec.parse::<usize>() {
        return monitors.get(idx).cloned().ok_or_else(|| format!("monitor index {idx} out of range (0..{})", monitors.len()));
    }
    if let Some(m) = monitors.iter().find(|m| m.id.eq_ignore_ascii_case(spec) || m.device_name.eq_ignore_ascii_case(spec)) {
        return Ok(m.clone());
    }
    if let Some(m) = monitors.iter().find(|m| m.id.to_lowercase().contains(&spec.to_lowercase()) || m.device_name.to_lowercase().contains(&spec.to_lowercase())) {
        return Ok(m.clone());
    }
    Err(format!("no monitor matching \"{spec}\""))
}

fn parse_blur(s: &str) -> Result<BlurMode, String> {
    match s.trim().to_lowercase().as_str() {
        "off" | "none" | "clear" => Ok(BlurMode::Off),
        "soft" | "blur" => Ok(BlurMode::Soft),
        "frosted" | "acrylic" => Ok(BlurMode::Frosted),
        other => Err(format!("invalid blur mode \"{other}\" (expected: off, soft, frosted)")),
    }
}

fn parse_bool(s: &str) -> Result<bool, String> {
    match s.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => Err(format!("invalid boolean \"{other}\" (expected: true or false)")),
    }
}

fn validate_hex(s: &str) -> Result<String, String> {
    let (r, g, b) = crate::util::parse_hex_color(s).ok_or_else(|| format!("invalid color \"{s}\" (expected #RRGGBB)"))?;
    Ok(crate::util::hex_color(r, g, b))
}

fn dispatch<R: Read, W: Write>(cmd: &str, args: &[String], opts: &GlobalOpts, stdin: &mut R, out: &mut W) -> Result<(), String> {
    match cmd {
        "reload" => {
            let signaled = signal_reload();
            if opts.json {
                let _ = writeln!(out, "{}", serde_json::json!({ "ok": true, "reloaded": signaled }));
            } else if signaled {
                let _ = writeln!(out, "Signaled running Corral to reload configuration.");
            } else {
                let _ = writeln!(out, "No running Corral instance found.");
            }
            return Ok(());
        }
        "quit" => {
            let signaled = signal_quit();
            if opts.json {
                let _ = writeln!(out, "{}", serde_json::json!({ "ok": true, "signaled": signaled }));
            } else if signaled {
                let _ = writeln!(out, "Signaled running Corral to exit.");
            } else {
                let _ = writeln!(out, "No running Corral instance found.");
            }
            return Ok(());
        }
        _ => {}
    }

    let mut ctx = Ctx::open(opts);
    match cmd {
        "status" => cmd_status(&ctx, out),
        "monitors" => cmd_monitors(&ctx, out),
        "desktop" => cmd_desktop(&ctx, out),
        "list" | "ls" => cmd_list(&ctx, out),
        "show" => cmd_show(&ctx, args, out),
        "create" => cmd_create(&mut ctx, args, out),
        "update" => cmd_update(&mut ctx, args, out),
        "delete" | "rm" => cmd_delete(&mut ctx, args, out),
        "add" => cmd_add(&mut ctx, args, out),
        "remove" => cmd_remove(&mut ctx, args, out),
        "move-item" | "mv" => cmd_move_item(&mut ctx, args, out),
        "sort" => cmd_sort(&mut ctx, args, out),
        "auto-sort" => cmd_auto_sort(&mut ctx, args, out),
        "apply-plan" => cmd_apply_plan(&mut ctx, args, stdin, out),
        "arrange" => cmd_arrange(&mut ctx, args, out),
        other => Err(format!("unknown command \"{other}\" (run `corral-cli help` for usage)")),
    }
}

fn cmd_status<W: Write>(ctx: &Ctx, out: &mut W) -> Result<(), String> {
    let monitors: Vec<MonitorOut> = shell::all_monitors().iter().enumerate().map(|(i, m)| MonitorOut::from_info(i, m)).collect();
    let desktop = ctx.desktop_items_unorganized();
    let fenced_items: usize = ctx.config.fences.iter().map(|f| f.items.len()).sum();
    let running = is_gui_running();
    if ctx.json {
        let payload = serde_json::json!({
            "ok": true,
            "running": running,
            "config_path": ctx.store.path(),
            "files_folder": ctx.files.root(),
            "links_folder": ctx.store.directory().join("Links"),
            "fence_count": ctx.config.fences.len(),
            "fenced_item_count": fenced_items,
            "desktop_unorganized_count": desktop.len(),
            "settings": {
                "locked": ctx.config.locked,
                "hide_desktop_icons": ctx.config.hide_desktop_icons,
                "snap_to_edges": ctx.config.snap_to_edges,
                "peek_on_hover": ctx.config.peek_on_hover,
                "blur": ctx.config.blur,
                "opacity": ctx.config.opacity,
                "tint": ctx.config.tint,
            },
            "monitors": monitors,
        });
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&payload).unwrap());
    } else {
        let _ = writeln!(out, "Corral running: {}", if running { "yes" } else { "no" });
        let _ = writeln!(out, "Config:         {}", ctx.store.path().display());
        let _ = writeln!(out, "Files folder:   {}", ctx.files.root().display());
        let _ = writeln!(out, "Corral modules: {} ({} items)", ctx.config.fences.len(), fenced_items);
        let _ = writeln!(out, "Desktop items:  {} unorganized", desktop.len());
        let _ = writeln!(out, "Monitors:       {}", monitors.len());
        let _ = writeln!(out, "Default style:  blur={:?} opacity={}% tint={}", ctx.config.blur, ctx.config.opacity, ctx.config.tint);
    }
    Ok(())
}

fn cmd_monitors<W: Write>(ctx: &Ctx, out: &mut W) -> Result<(), String> {
    let monitors: Vec<MonitorOut> = shell::all_monitors().iter().enumerate().map(|(i, m)| MonitorOut::from_info(i, m)).collect();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "monitors": monitors })).unwrap());
    } else {
        for m in &monitors {
            let tag = if m.is_primary { " [primary]" } else { "" };
            let _ = writeln!(
                out,
                "[{}] {}{}  work=({},{})..({},{})  scale={:.0}%  id={}",
                m.index,
                m.device_name,
                tag,
                m.work_area[0],
                m.work_area[1],
                m.work_area[2],
                m.work_area[3],
                m.scale * 100.0,
                m.id
            );
        }
    }
    Ok(())
}

fn cmd_desktop<W: Write>(ctx: &Ctx, out: &mut W) -> Result<(), String> {
    let items = ctx.desktop_items_unorganized();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "count": items.len(), "items": items })).unwrap());
    } else if items.is_empty() {
        let _ = writeln!(out, "No unorganized items on the desktop.");
    } else {
        for it in &items {
            let extra = it.target.as_deref().or(it.url.as_deref()).map(|s| format!(" -> {s}")).unwrap_or_default();
            let _ = writeln!(out, "[{}] {} ({}){}", it.category, it.name, it.path, extra);
        }
    }
    Ok(())
}

fn cmd_list<W: Write>(ctx: &Ctx, out: &mut W) -> Result<(), String> {
    let list: Vec<FenceSummary> = ctx.config.fences.iter().map(summarize_fence).collect();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "fences": list })).unwrap());
    } else if list.is_empty() {
        let _ = writeln!(out, "No Corral modules.");
    } else {
        for f in &list {
            let kind = f.portal_path.as_deref().map(|p| format!(" [portal: {p}]")).unwrap_or_else(|| format!(" ({} items)", f.item_count));
            let rolled = if f.rolled_up { " [rolled]" } else { "" };
            let _ = writeln!(
                out,
                "{}  \"{}\"{}{}  pos=({},{}) size={}x{} mon={}",
                &f.id[..f.id.len().min(8)],
                f.title,
                kind,
                rolled,
                f.x,
                f.y,
                f.width,
                f.height,
                f.monitor_name.as_deref().unwrap_or("-")
            );
        }
    }
    Ok(())
}

fn cmd_show<W: Write>(ctx: &Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    let selector = args.first().ok_or("usage: corral-cli show <module>")?;
    let idx = ctx.find_fence_index(selector)?;
    let summary = summarize_fence(&ctx.config.fences[idx]);
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "fence": summary })).unwrap());
    } else {
        let _ = writeln!(out, "Title:    {}", summary.title);
        let _ = writeln!(out, "ID:       {}", summary.id);
        let _ = writeln!(out, "Rect:     ({},{}) {}x{}", summary.x, summary.y, summary.width, summary.height);
        let _ = writeln!(out, "Rolled:   {}", summary.rolled_up);
        let _ = writeln!(out, "Style:    tint={:?} opacity={:?} blur={:?} title_tint={:?}", summary.tint, summary.opacity, summary.blur, summary.title_tint);
        let _ = writeln!(out, "Monitor:  {:?} ({:?})", summary.monitor_name, summary.monitor_id);
        if let Some(p) = &summary.portal_path {
            let _ = writeln!(out, "Portal:   {p}");
        } else {
            let _ = writeln!(out, "Items ({}):", summary.items.len());
            for it in &summary.items {
                let mark = if it.exists { "" } else { " [missing]" };
                let _ = writeln!(out, "  - {} ({}){}", it.name, it.path, mark);
            }
        }
    }
    Ok(())
}

fn cmd_create<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    if args.is_empty() {
        return Err("usage: corral-cli create <title> [--x N --y N --width N --height N --monitor M --tint #RRGGBB --opacity N --blur off|soft|frosted --title-tint #RRGGBB --icon-size N --rolled-up --portal DIR]".into());
    }
    let title = args[0].clone();
    let mut x: Option<i32> = None;
    let mut y: Option<i32> = None;
    let mut width: Option<i32> = None;
    let mut height: Option<i32> = None;
    let mut monitor_spec: Option<String> = None;
    let mut tint: Option<String> = None;
    let mut title_tint: Option<String> = None;
    let mut opacity: Option<i32> = None;
    let mut blur: Option<BlurMode> = None;
    let mut icon_size: Option<i32> = None;
    let mut rolled_up = false;
    let mut portal: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |idx: usize| args.get(idx + 1).ok_or_else(|| format!("{flag} requires a value"));
        match flag {
            "--x" => { x = Some(next(i)?.parse().map_err(|_| "invalid --x")?); i += 2; }
            "--y" => { y = Some(next(i)?.parse().map_err(|_| "invalid --y")?); i += 2; }
            "--width" => { width = Some(next(i)?.parse().map_err(|_| "invalid --width")?); i += 2; }
            "--height" => { height = Some(next(i)?.parse().map_err(|_| "invalid --height")?); i += 2; }
            "--monitor" => { monitor_spec = Some(next(i)?.clone()); i += 2; }
            "--tint" | "--color" => { tint = Some(validate_hex(next(i)?)?); i += 2; }
            "--title-tint" | "--title-color" => { title_tint = Some(validate_hex(next(i)?)?); i += 2; }
            "--opacity" => {
                let v: i32 = next(i)?.parse().map_err(|_| "invalid --opacity")?;
                opacity = Some(v.clamp(0, 100));
                i += 2;
            }
            "--blur" => { blur = Some(parse_blur(next(i)?)?); i += 2; }
            "--icon-size" => {
                let v: i32 = next(i)?.parse().map_err(|_| "invalid --icon-size")?;
                icon_size = Some(v.clamp(16, 128));
                i += 2;
            }
            "--rolled-up" => { rolled_up = true; i += 1; }
            "--portal" => { portal = Some(next(i)?.clone()); i += 2; }
            other => return Err(format!("unknown flag for create: {other}")),
        }
    }

    let monitors = shell::all_monitors();
    let mon = resolve_monitor(monitor_spec.as_deref(), &monitors)?;
    let s = mon.scale;
    let w = width.unwrap_or_else(|| layout::px(320, s)).max(layout::MIN_W);
    let h = height.unwrap_or_else(|| layout::px(240, s)).max(layout::MIN_EXPANDED_H);
    let offset = layout::px(34, s) * (ctx.config.fences.len() as i32 % 8);
    let (fx, fy) = match (x, y) {
        (Some(gx), Some(gy)) => (gx, gy),
        (ox, oy) => {
            let (dx, dy) = layout::clamp_to_work_area(
                mon.work.left + layout::px(80, s) + offset,
                mon.work.top + layout::px(80, s) + offset,
                w,
                h,
                mon.work,
            );
            (ox.unwrap_or(dx), oy.unwrap_or(dy))
        }
    };

    let fence = FenceData {
        title,
        x: fx,
        y: fy,
        width: w,
        height: h,
        rolled_up,
        icon_size: icon_size.unwrap_or(48),
        tint,
        opacity,
        blur,
        title_tint,
        monitor_id: Some(mon.id),
        monitor_name: Some(mon.device_name),
        monitor_x: Some(fx - mon.work.left),
        monitor_y: Some(fy - mon.work.top),
        portal_path: portal,
        ..FenceData::default()
    };
    let summary = summarize_fence(&fence);
    ctx.config.fences.push(fence);
    let reloaded = ctx.save_and_notify();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "fence": summary })).unwrap());
    } else {
        let _ = writeln!(out, "Created Corral module \"{}\" ({})", summary.title, summary.id);
    }
    Ok(())
}

fn cmd_update<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    if args.is_empty() {
        return Err("usage: corral-cli update <module> [--title T --x N --y N --width N --height N --monitor M --tint #RRGGBB|default --opacity N|default --blur off|soft|frosted|default --title-tint #RRGGBB|default --icon-size N --rolled-up true|false]".into());
    }
    let idx = ctx.find_fence_index(&args[0])?;
    let monitors = shell::all_monitors();
    let mut i = 1;
    let mut target_mon: Option<MonitorInfo> = None;
    let mut new_x: Option<i32> = None;
    let mut new_y: Option<i32> = None;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |k: usize| args.get(k + 1).ok_or_else(|| format!("{flag} requires a value"));
        match flag {
            "--title" => { ctx.config.fences[idx].title = next(i)?.clone(); i += 2; }
            "--x" => { new_x = Some(next(i)?.parse().map_err(|_| "invalid --x")?); i += 2; }
            "--y" => { new_y = Some(next(i)?.parse().map_err(|_| "invalid --y")?); i += 2; }
            "--width" => {
                let w: i32 = next(i)?.parse().map_err(|_| "invalid --width")?;
                ctx.config.fences[idx].width = w.max(layout::MIN_W);
                i += 2;
            }
            "--height" => {
                let h: i32 = next(i)?.parse().map_err(|_| "invalid --height")?;
                ctx.config.fences[idx].height = h.max(layout::MIN_EXPANDED_H);
                i += 2;
            }
            "--monitor" => {
                target_mon = Some(resolve_monitor(Some(next(i)?), &monitors)?);
                i += 2;
            }
            "--tint" | "--color" => {
                let v = next(i)?;
                ctx.config.fences[idx].tint = if v.eq_ignore_ascii_case("default") || v.eq_ignore_ascii_case("none") { None } else { Some(validate_hex(v)?) };
                i += 2;
            }
            "--title-tint" | "--title-color" => {
                let v = next(i)?;
                ctx.config.fences[idx].title_tint = if v.eq_ignore_ascii_case("default") || v.eq_ignore_ascii_case("none") { None } else { Some(validate_hex(v)?) };
                i += 2;
            }
            "--opacity" => {
                let v = next(i)?;
                ctx.config.fences[idx].opacity = if v.eq_ignore_ascii_case("default") || v.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(v.parse::<i32>().map_err(|_| "invalid --opacity")?.clamp(0, 100))
                };
                i += 2;
            }
            "--blur" => {
                let v = next(i)?;
                ctx.config.fences[idx].blur = if v.eq_ignore_ascii_case("default") { None } else { Some(parse_blur(v)?) };
                i += 2;
            }
            "--icon-size" => {
                let v: i32 = next(i)?.parse().map_err(|_| "invalid --icon-size")?;
                ctx.config.fences[idx].icon_size = v.clamp(16, 128);
                i += 2;
            }
            "--rolled-up" => {
                ctx.config.fences[idx].rolled_up = parse_bool(next(i)?)?;
                i += 2;
            }
            other => return Err(format!("unknown flag for update: {other}")),
        }
    }

    let f = &mut ctx.config.fences[idx];
    if let Some(mon) = target_mon {
        let rel_x = new_x.map(|v| v - mon.work.left).or(f.monitor_x).unwrap_or(60);
        let rel_y = new_y.map(|v| v - mon.work.top).or(f.monitor_y).unwrap_or(60);
        let (cx, cy) = layout::clamp_to_work_area(mon.work.left + rel_x, mon.work.top + rel_y, f.width, f.height, mon.work);
        f.x = cx;
        f.y = cy;
        f.monitor_id = Some(mon.id);
        f.monitor_name = Some(mon.device_name);
        f.monitor_x = Some(cx - mon.work.left);
        f.monitor_y = Some(cy - mon.work.top);
    } else if new_x.is_some() || new_y.is_some() {
        if let Some(nx) = new_x { f.x = nx; }
        if let Some(ny) = new_y { f.y = ny; }
        let r = Rect::new(f.x, f.y, f.x + f.width, f.y + f.height);
        if let Some(mon) = shell::monitor_for_rect(r) {
            f.monitor_id = Some(mon.id);
            f.monitor_name = Some(mon.device_name);
            f.monitor_x = Some(f.x - mon.work.left);
            f.monitor_y = Some(f.y - mon.work.top);
        }
    }

    let summary = summarize_fence(&ctx.config.fences[idx]);
    let reloaded = ctx.save_and_notify();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "fence": summary })).unwrap());
    } else {
        let _ = writeln!(out, "Updated Corral module \"{}\" ({})", summary.title, summary.id);
    }
    Ok(())
}

fn cmd_delete<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    if args.is_empty() {
        return Err("usage: corral-cli delete <module> [--keep-files]".into());
    }
    let keep_files = args.iter().any(|a| a == "--keep-files");
    let selector = args.iter().find(|a| !a.starts_with("--")).ok_or("missing Corral module selector")?;
    let idx = ctx.find_fence_index(selector)?;
    let removed = ctx.config.fences.remove(idx);
    let mut returned = 0usize;
    let mut stuck: Vec<String> = Vec::new();
    if !keep_files && removed.portal_path.is_none() {
        for p in &removed.items {
            if ctx.release_if_unused(p) {
                returned += 1;
            } else {
                stuck.push(p.clone());
            }
        }
    }
    let reloaded = ctx.save_and_notify();
    if ctx.json {
        let _ = writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "reloaded": reloaded,
                "deleted_id": removed.id,
                "deleted_title": removed.title,
                "released_items": returned,
                "stuck_items": stuck,
            }))
            .unwrap()
        );
    } else {
        let _ = writeln!(out, "Deleted Corral module \"{}\" ({})", removed.title, removed.id);
    }
    Ok(())
}

fn cmd_add<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    let mut mode = IntakeMode::Move;
    let mut pos: Vec<String> = Vec::new();
    for a in args {
        match a.as_str() {
            "--copy" => mode = IntakeMode::Copy,
            "--move" => mode = IntakeMode::Move,
            "--as-is" => mode = IntakeMode::AsIs,
            other if other.starts_with("--") => return Err(format!("unknown flag for add: {other}")),
            other => pos.push(other.to_string()),
        }
    }
    if pos.len() < 2 {
        return Err("usage: corral-cli add <module> <path>... [--move|--copy|--as-is]".into());
    }
    let idx = ctx.find_fence_index(&pos[0])?;
    if ctx.config.fences[idx].portal_path.is_some() {
        return Err("cannot add items to a folder portal Corral module".into());
    }
    let held = ctx.config.fences[idx].items.clone();
    let held_lower: HashSet<String> = held.iter().map(|p| p.to_lowercase()).collect();
    let mut fresh: Vec<String> = Vec::new();
    for src in &pos[1..] {
        if held_lower.contains(&src.to_lowercase()) {
            continue;
        }
        let mut existing = held.clone();
        existing.extend(fresh.iter().cloned());
        fresh.push(ctx.take(src, &existing, mode));
    }
    let added = layout::insert_new(&mut ctx.config.fences[idx].items, &fresh, None);
    let reloaded = ctx.save_and_notify();
    let title = ctx.config.fences[idx].title.clone();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "fence": title, "added": added, "paths": fresh })).unwrap());
    } else {
        let _ = writeln!(out, "Added {added} item(s) to \"{title}\".");
    }
    Ok(())
}

fn match_item_in_list(items: &[String], query: &str) -> Option<String> {
    let q = query.trim().to_lowercase();
    // Exact path match
    if let Some(p) = items.iter().find(|p| p.to_lowercase() == q) {
        return Some(p.clone());
    }
    // File name match
    if let Some(p) = items.iter().find(|p| {
        Path::new(p)
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase() == q)
            .unwrap_or(false)
    }) {
        return Some(p.clone());
    }
    // Display name or file stem match
    items
        .iter()
        .find(|p| {
            shell::display_name(p).to_lowercase() == q
                || Path::new(p).file_stem().map(|s| s.to_string_lossy().to_lowercase() == q).unwrap_or(false)
        })
        .cloned()
}

fn cmd_remove<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    let mut keep_files = false;
    let mut pos: Vec<String> = Vec::new();
    for a in args {
        if a == "--keep-files" {
            keep_files = true;
        } else if a.starts_with("--") {
            return Err(format!("unknown flag for remove: {a}"));
        } else {
            pos.push(a.clone());
        }
    }
    if pos.len() < 2 {
        return Err("usage: corral-cli remove <module> <item>... [--keep-files]".into());
    }
    let idx = ctx.find_fence_index(&pos[0])?;
    if ctx.config.fences[idx].portal_path.is_some() {
        return Err("cannot remove items from a folder portal Corral module".into());
    }
    let mut matched: Vec<String> = Vec::new();
    for q in &pos[1..] {
        if let Some(p) = match_item_in_list(&ctx.config.fences[idx].items, q) {
            matched.push(p);
        }
    }
    let set: HashSet<String> = matched.iter().map(|p| p.to_lowercase()).collect();
    ctx.config.fences[idx].items.retain(|p| !set.contains(&p.to_lowercase()));
    if !keep_files {
        for p in &matched {
            let _ = ctx.release_if_unused(p);
        }
    }
    let reloaded = ctx.save_and_notify();
    let title = ctx.config.fences[idx].title.clone();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "fence": title, "removed": matched })).unwrap());
    } else {
        let _ = writeln!(out, "Removed {} item(s) from \"{title}\".", matched.len());
    }
    Ok(())
}

fn cmd_move_item<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    if args.len() < 3 {
        return Err("usage: corral-cli move-item <from-module> <to-module> <item>...".into());
    }
    let from_idx = ctx.find_fence_index(&args[0])?;
    let to_idx = ctx.find_fence_index(&args[1])?;
    if ctx.config.fences[from_idx].portal_path.is_some() || ctx.config.fences[to_idx].portal_path.is_some() {
        return Err("cannot move items to or from a folder portal Corral module".into());
    }
    let mut moved: Vec<String> = Vec::new();
    for q in &args[2..] {
        if let Some(p) = match_item_in_list(&ctx.config.fences[from_idx].items, q) {
            moved.push(p);
        }
    }
    if from_idx != to_idx && !moved.is_empty() {
        let _ = layout::insert_new(&mut ctx.config.fences[to_idx].items, &moved, None);
        let set: HashSet<String> = moved.iter().map(|p| p.to_lowercase()).collect();
        ctx.config.fences[from_idx].items.retain(|p| !set.contains(&p.to_lowercase()));
    }
    let reloaded = ctx.save_and_notify();
    let from_title = ctx.config.fences[from_idx].title.clone();
    let to_title = ctx.config.fences[to_idx].title.clone();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "from": from_title, "to": to_title, "moved": moved })).unwrap());
    } else {
        let _ = writeln!(out, "Moved {} item(s) from \"{from_title}\" to \"{to_title}\".", moved.len());
    }
    Ok(())
}

fn cmd_sort<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    let mut all = false;
    let mut by = "name".to_string();
    let mut reverse = false;
    let mut selector: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--all" => { all = true; i += 1; }
            "--reverse" | "-r" => { reverse = true; i += 1; }
            "--by" => {
                by = args.get(i + 1).ok_or("--by requires name, ext, or type")?.to_lowercase();
                i += 2;
            }
            other if other.starts_with("--") => return Err(format!("unknown flag for sort: {other}")),
            other => { selector = Some(other.to_string()); i += 1; }
        }
    }
    if !matches!(by.as_str(), "name" | "ext" | "type") {
        return Err(format!("invalid --by \"{by}\" (expected: name, ext, type)"));
    }
    let indices: Vec<usize> = if all {
        ctx.config.fences.iter().enumerate().filter(|(_, f)| f.portal_path.is_none()).map(|(i, _)| i).collect()
    } else {
        let sel = selector.as_deref().ok_or("usage: corral-cli sort <module> | --all [--by name|ext|type] [--reverse]")?;
        vec![ctx.find_fence_index(sel)?]
    };

    let mut sorted_titles = Vec::new();
    for idx in indices {
        let f = &mut ctx.config.fences[idx];
        if f.portal_path.is_some() {
            continue;
        }
        f.items.sort_by(|a, b| {
            let ka = sort_key(a, &by);
            let kb = sort_key(b, &by);
            if reverse { kb.cmp(&ka) } else { ka.cmp(&kb) }
        });
        sorted_titles.push(f.title.clone());
    }
    let reloaded = ctx.save_and_notify();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "sorted": sorted_titles, "by": by, "reverse": reverse })).unwrap());
    } else {
        let _ = writeln!(out, "Sorted {} Corral module(s) by {by}.", sorted_titles.len());
    }
    Ok(())
}

fn sort_key(path: &str, by: &str) -> (String, String) {
    let name = shell::display_name(path).to_lowercase();
    let is_dir = Path::new(path).is_dir();
    match by {
        "ext" => {
            let ext = if is_dir { String::new() } else { Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() };
            (ext, name)
        }
        "type" => (layout::categorise(path, is_dir).to_lowercase(), name),
        _ => (name, String::new()),
    }
}

fn cmd_auto_sort<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    let mut monitor_spec: Option<String> = None;
    let mut dry_run = false;
    let mut merge = false;
    let mut include_all = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--monitor" => { monitor_spec = Some(args.get(i + 1).ok_or("--monitor requires a value")?.clone()); i += 2; }
            "--dry-run" => { dry_run = true; i += 1; }
            "--merge" => { merge = true; i += 1; }
            "--all" => { include_all = true; i += 1; }
            other => return Err(format!("unknown flag for auto-sort: {other}")),
        }
    }

    let monitors = shell::all_monitors();
    let mon = resolve_monitor(monitor_spec.as_deref(), &monitors)?;
    let mut entries: Vec<(String, bool)> = ctx
        .desktop_items_unorganized()
        .into_iter()
        .map(|it| (it.path, it.is_dir))
        .collect();

    if include_all {
        for f in ctx.config.fences.iter().filter(|f| f.portal_path.is_none()) {
            for p in &f.items {
                entries.push((p.clone(), Path::new(p).is_dir()));
            }
        }
    }

    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for title in layout::CATEGORY_ORDER {
        let mut items: Vec<String> = entries
            .iter()
            .filter(|(p, is_dir)| layout::categorise(p, *is_dir) == title)
            .map(|(p, _)| p.clone())
            .collect();
        items.sort_by_key(|p| shell::display_name(p).to_lowercase());
        // Deduplicate case-insensitively
        let mut seen = HashSet::new();
        items.retain(|p| seen.insert(p.to_lowercase()));
        if !items.is_empty() {
            groups.push((title.to_string(), items));
        }
    }

    if dry_run {
        let preview = layout::plan_organize(groups.clone(), mon.scale, mon.work);
        if ctx.json {
            let fences: Vec<_> = preview
                .iter()
                .map(|p| serde_json::json!({ "title": p.title, "x": p.x, "y": p.y, "width": p.w, "height": p.h, "items": p.items }))
                .collect();
            let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "dry_run": true, "monitor": mon.device_name, "fences": fences })).unwrap());
        } else {
            let _ = writeln!(out, "Dry run (monitor {}):", mon.device_name);
            for p in &preview {
                let _ = writeln!(out, "  [{}] ({} items) at ({},{}) {}x{}", p.title, p.items.len(), p.x, p.y, p.w, p.h);
            }
        }
        return Ok(());
    }

    if include_all {
        // Keep only portal fences; non-portal items are being re-grouped cleanly.
        ctx.config.fences.retain(|f| f.portal_path.is_some());
    }

    let mut placed_groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut merged_count = 0usize;
    for (title, originals) in groups {
        let mut kept: Vec<String> = Vec::new();
        for src in originals {
            let adopted = ctx.take(&src, &kept, IntakeMode::Move);
            if !kept.iter().any(|k| k.eq_ignore_ascii_case(&adopted)) {
                kept.push(adopted);
            }
        }
        if merge && !include_all {
            if let Some(existing) = ctx.config.fences.iter_mut().find(|f| f.portal_path.is_none() && f.title.eq_ignore_ascii_case(&title)) {
                merged_count += layout::insert_new(&mut existing.items, &kept, None);
                continue;
            }
        }
        placed_groups.push((title, kept));
    }

    let plan = layout::plan_organize(placed_groups, mon.scale, mon.work);
    let created_count = plan.len();
    for p in plan {
        ctx.config.fences.push(FenceData {
            title: p.title,
            x: p.x,
            y: p.y,
            width: p.w,
            height: p.h,
            monitor_id: Some(mon.id.clone()),
            monitor_name: Some(mon.device_name.clone()),
            monitor_x: Some(p.x - mon.work.left),
            monitor_y: Some(p.y - mon.work.top),
            items: p.items,
            ..FenceData::default()
        });
    }

    let reloaded = ctx.save_and_notify();
    if ctx.json {
        let _ = writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "reloaded": reloaded,
                "created_fences": created_count,
                "merged_items": merged_count,
                "total_items": entries.len(),
            }))
            .unwrap()
        );
    } else {
        let _ = writeln!(out, "Auto-sorted {} item(s): created {} Corral module(s), merged {} item(s).", entries.len(), created_count, merged_count);
    }
    Ok(())
}

#[derive(Deserialize, Debug)]
struct PlanInput {
    #[serde(default)]
    replace: Option<bool>,
    #[serde(default)]
    layout: Option<bool>,
    #[serde(default)]
    monitor: Option<String>,
    fences: Vec<PlanFence>,
}

#[derive(Deserialize, Debug)]
struct PlanFence {
    title: String,
    #[serde(default)]
    x: Option<i32>,
    #[serde(default)]
    y: Option<i32>,
    #[serde(default)]
    width: Option<i32>,
    #[serde(default)]
    height: Option<i32>,
    #[serde(default)]
    rolled_up: Option<bool>,
    #[serde(default)]
    icon_size: Option<i32>,
    #[serde(default)]
    tint: Option<String>,
    #[serde(default)]
    opacity: Option<i32>,
    #[serde(default)]
    blur: Option<BlurMode>,
    #[serde(default)]
    title_tint: Option<String>,
    #[serde(default)]
    portal_path: Option<String>,
    #[serde(default)]
    items: Vec<String>,
}

fn cmd_apply_plan<R: Read, W: Write>(ctx: &mut Ctx, args: &[String], stdin: &mut R, out: &mut W) -> Result<(), String> {
    let mut source: Option<String> = None;
    let mut dry_run = false;
    let mut replace_flag: Option<bool> = None;
    let mut layout_flag: Option<bool> = None;
    let mut monitor_flag: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => { dry_run = true; i += 1; }
            "--replace" => { replace_flag = Some(true); i += 1; }
            "--layout" => { layout_flag = Some(true); i += 1; }
            "--monitor" => { monitor_flag = Some(args.get(i + 1).ok_or("--monitor requires a value")?.clone()); i += 2; }
            other if other.starts_with("--") => return Err(format!("unknown flag for apply-plan: {other}")),
            other => { source = Some(other.to_string()); i += 1; }
        }
    }

    let source = source.ok_or("usage: corral-cli apply-plan <plan.json | -> [--dry-run] [--replace] [--layout] [--monitor M]")?;
    let raw_json = if source == "-" {
        let mut buf = String::new();
        stdin.read_to_string(&mut buf).map_err(|e| format!("failed to read stdin: {e}"))?;
        buf
    } else {
        std::fs::read_to_string(&source).map_err(|e| format!("failed to read {source}: {e}"))?
    };
    let plan: PlanInput = serde_json::from_str(raw_json.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("invalid plan JSON: {e}"))?;

    let replace = replace_flag.or(plan.replace).unwrap_or(false);
    let do_layout = layout_flag.or(plan.layout).unwrap_or(true);
    let mon_spec = monitor_flag.or(plan.monitor);
    let monitors = shell::all_monitors();
    let mon = resolve_monitor(mon_spec.as_deref(), &monitors)?;

    // Build lookup table of known items (currently fenced + unorganized desktop) so agents can refer to
    // items by full path, file name, or display name.
    let mut known_paths: Vec<String> = Vec::new();
    for f in ctx.config.fences.iter().filter(|f| f.portal_path.is_none()) {
        known_paths.extend(f.items.iter().cloned());
    }
    for d in ctx.desktop_items_unorganized() {
        known_paths.push(d.path);
    }

    // Resolve all planned item references first (and validate colors) before touching any files!
    let mut resolved_fences: Vec<(PlanFence, Vec<String>)> = Vec::new();
    let mut all_claimed_lower: HashSet<String> = HashSet::new();
    for mut pf in plan.fences {
        if let Some(t) = &pf.tint {
            pf.tint = Some(validate_hex(t)?);
        }
        if let Some(tt) = &pf.title_tint {
            pf.title_tint = Some(validate_hex(tt)?);
        }
        let mut items = Vec::new();
        for raw_item in &pf.items {
            let resolved = if Path::new(raw_item).exists() {
                raw_item.clone()
            } else if let Some(found) = match_item_in_list(&known_paths, raw_item) {
                found
            } else {
                raw_item.clone()
            };
            if all_claimed_lower.insert(resolved.to_lowercase()) {
                items.push(resolved);
            }
        }
        resolved_fences.push((pf, items));
    }

    if dry_run {
        let summary: Vec<_> = resolved_fences
            .iter()
            .map(|(pf, items)| serde_json::json!({ "title": pf.title, "tint": pf.tint, "blur": pf.blur, "opacity": pf.opacity, "items": items }))
            .collect();
        if ctx.json {
            let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "dry_run": true, "replace": replace, "layout": do_layout, "monitor": mon.device_name, "fences": summary })).unwrap());
        } else {
            let _ = writeln!(out, "Dry run plan (replace={replace}, layout={do_layout}, monitor={}):", mon.device_name);
            for (pf, items) in &resolved_fences {
                let _ = writeln!(out, "  [{}] {} item(s)", pf.title, items.len());
            }
        }
        return Ok(());
    }

    // Collect previously held items so if `replace` leaves any stored files unreferenced, we return them safely.
    let previously_held: Vec<String> = ctx
        .config
        .fences
        .iter()
        .filter(|f| f.portal_path.is_none())
        .flat_map(|f| f.items.iter().cloned())
        .collect();

    // Remove claimed items from any existing non-portal fences so moving items between fences never duplicates them.
    for f in ctx.config.fences.iter_mut().filter(|f| f.portal_path.is_none()) {
        f.items.retain(|p| !all_claimed_lower.contains(&p.to_lowercase()));
    }
    if replace {
        ctx.config.fences.retain(|f| f.portal_path.is_some());
    }

    // Intake each planned fence's items
    let mut final_fences: Vec<(PlanFence, Vec<String>)> = Vec::new();
    for (pf, raw_items) in resolved_fences {
        let mut kept: Vec<String> = Vec::new();
        for src in raw_items {
            let taken = ctx.take(&src, &kept, IntakeMode::Move);
            if !kept.iter().any(|k| k.eq_ignore_ascii_case(&taken)) {
                kept.push(taken);
            }
        }
        final_fences.push((pf, kept));
    }

    // Compute auto-layout boxes when requested
    let auto_boxes: HashMap<usize, (i32, i32, i32, i32)> = if do_layout {
        let groups: Vec<(String, Vec<String>)> = final_fences
            .iter()
            .enumerate()
            .map(|(i, (_, items))| {
                // Ensure even empty planned fences get a layout slot
                let placeholder = if items.is_empty() { vec!["__empty__".to_string()] } else { items.clone() };
                (i.to_string(), placeholder)
            })
            .collect();
        layout::plan_organize(groups, mon.scale, mon.work)
            .into_iter()
            .filter_map(|p| p.title.parse::<usize>().ok().map(|i| (i, (p.x, p.y, p.w, p.h))))
            .collect()
    } else {
        HashMap::new()
    };

    let mut created = 0usize;
    let mut updated = 0usize;
    for (i, (pf, items)) in final_fences.into_iter().enumerate() {
        let (ax, ay, aw, ah) = auto_boxes.get(&i).copied().unwrap_or((
            mon.work.left + layout::px(80, mon.scale) + layout::px(34, mon.scale) * (i as i32 % 8),
            mon.work.top + layout::px(80, mon.scale) + layout::px(34, mon.scale) * (i as i32 % 8),
            layout::px(320, mon.scale),
            layout::px(240, mon.scale),
        ));
        let fx = pf.x.unwrap_or(ax);
        let fy = pf.y.unwrap_or(ay);
        let fw = pf.width.unwrap_or(aw).max(layout::MIN_W);
        let fh = pf.height.unwrap_or(ah).max(layout::MIN_EXPANDED_H);

        if !replace {
            if let Some(existing) = ctx.config.fences.iter_mut().find(|f| f.portal_path.is_none() && f.title.eq_ignore_ascii_case(&pf.title)) {
                let _ = layout::insert_new(&mut existing.items, &items, None);
                if let Some(t) = pf.tint { existing.tint = Some(t); }
                if let Some(tt) = pf.title_tint { existing.title_tint = Some(tt); }
                if let Some(op) = pf.opacity { existing.opacity = Some(op.clamp(0, 100)); }
                if let Some(b) = pf.blur { existing.blur = Some(b); }
                if let Some(r) = pf.rolled_up { existing.rolled_up = r; }
                if let Some(sz) = pf.icon_size { existing.icon_size = sz.clamp(16, 128); }
                if pf.x.is_some() || do_layout {
                    existing.x = fx;
                    existing.y = fy;
                    existing.width = fw;
                    existing.height = fh;
                    existing.monitor_id = Some(mon.id.clone());
                    existing.monitor_name = Some(mon.device_name.clone());
                    existing.monitor_x = Some(fx - mon.work.left);
                    existing.monitor_y = Some(fy - mon.work.top);
                }
                updated += 1;
                continue;
            }
        }

        ctx.config.fences.push(FenceData {
            title: pf.title,
            x: fx,
            y: fy,
            width: fw,
            height: fh,
            rolled_up: pf.rolled_up.unwrap_or(false),
            icon_size: pf.icon_size.unwrap_or(48).clamp(16, 128),
            tint: pf.tint,
            opacity: pf.opacity.map(|v| v.clamp(0, 100)),
            blur: pf.blur,
            title_tint: pf.title_tint,
            monitor_id: Some(mon.id.clone()),
            monitor_name: Some(mon.device_name.clone()),
            monitor_x: Some(fx - mon.work.left),
            monitor_y: Some(fy - mon.work.top),
            portal_path: pf.portal_path,
            items,
            ..FenceData::default()
        });
        created += 1;
    }

    if replace {
        for old in previously_held {
            let _ = ctx.release_if_unused(&old);
        }
    }

    let reloaded = ctx.save_and_notify();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "created": created, "updated": updated, "fence_count": ctx.config.fences.len() })).unwrap());
    } else {
        let _ = writeln!(out, "Applied plan: created {created} Corral module(s), updated {updated} Corral module(s).");
    }
    Ok(())
}

fn cmd_arrange<W: Write>(ctx: &mut Ctx, args: &[String], out: &mut W) -> Result<(), String> {
    let mut monitor_spec: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--monitor" => { monitor_spec = Some(args.get(i + 1).ok_or("--monitor requires a value")?.clone()); i += 2; }
            other => return Err(format!("unknown flag for arrange: {other}")),
        }
    }
    let monitors = shell::all_monitors();
    let mon = resolve_monitor(monitor_spec.as_deref(), &monitors)?;
    let groups: Vec<(String, Vec<String>)> = ctx
        .config
        .fences
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let items = if f.items.is_empty() { vec!["__empty__".to_string()] } else { f.items.clone() };
            (i.to_string(), items)
        })
        .collect();
    let plan = layout::plan_organize(groups, mon.scale, mon.work);
    for p in plan {
        if let Ok(idx) = p.title.parse::<usize>() {
            if let Some(f) = ctx.config.fences.get_mut(idx) {
                f.x = p.x;
                f.y = p.y;
                f.width = p.w;
                f.height = p.h;
                f.monitor_id = Some(mon.id.clone());
                f.monitor_name = Some(mon.device_name.clone());
                f.monitor_x = Some(p.x - mon.work.left);
                f.monitor_y = Some(p.y - mon.work.top);
            }
        }
    }
    let reloaded = ctx.save_and_notify();
    if ctx.json {
        let _ = writeln!(out, "{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": true, "reloaded": reloaded, "arranged": ctx.config.fences.len(), "monitor": mon.device_name })).unwrap());
    } else {
        let _ = writeln!(out, "Arranged {} Corral module(s) on {}.", ctx.config.fences.len(), mon.device_name);
    }
    Ok(())
}

fn print_help<W: Write>(out: &mut W) {
    let _ = write!(
        out,
        "\
corral-cli - Inspect, organize, and auto-sort Corral modules on the desktop

GLOBAL FLAGS:
  --json                 Machine-readable JSON output (ideal for agents)
  --config <path>        Use a specific config.json instead of %APPDATA%\\Corral\\config.json
  --desktop <dir>        Override desktop folder path (useful for testing)
  --no-reload            Do not signal the running Corral GUI to live-reload

COMMANDS:
  status                 Show Corral status, paths, settings, and counts
  monitors               List connected displays, work areas, and DPI scales
  desktop                List unorganized desktop items (with shortcut targets & URLs)
  list | ls              List all Corral modules and their items
  show <module>          Show details for one Corral module (by title or ID prefix)
  create <title> [...]   Create a Corral module (--x --y --width --height --monitor --tint
                           --title-tint --opacity --blur --icon-size --rolled-up --portal)
  update <module> [...]   Update Corral module properties/style/position (use 'default' to reset style)
  delete <module>        Delete a Corral module and return stored files to desktop (--keep-files to skip)
  add <module> <path>...  Add items to a Corral module (--move [default] | --copy | --as-is)
  remove <module> <item>  Remove item(s) from a Corral module (--keep-files to skip returning files)
  move-item <from> <to> <item>...
                         Move item(s) between two Corral modules
  sort <module> | --all   Sort items inside Corral module(s) (--by name|ext|type --reverse)
  auto-sort [...]        Categorize and organize desktop items automatically
                           (--monitor M --merge --all --dry-run)
  apply-plan <file|->    Apply a JSON organization plan from a file or stdin
                           (--dry-run --replace --layout --monitor M)
  arrange [--monitor M]  Arrange all Corral modules in a tidy non-overlapping grid
  reload                 Signal the running Corral GUI to reload config.json
  quit                   Signal the running Corral GUI to exit cleanly
"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link_store::tests::{com, make_lnk, temp_dir};

    fn run_args(args: &[&str], stdin_text: &str) -> (i32, String, String) {
        let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut input = stdin_text.as_bytes();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute(&owned, &mut input, &mut out, &mut err);
        (code, String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned())
    }

    #[test]
    fn cli_create_update_add_sort_move_delete_and_json() {
        com();
        let work = temp_dir("cli_crud");
        let cfg = work.join("config.json");
        let desktop = work.join("desktop");
        std::fs::create_dir_all(&desktop).unwrap();
        let notepad = format!("{}\\notepad.exe", std::env::var("WINDIR").unwrap());
        let lnk_b = make_lnk(&desktop, "Zeta.lnk", &notepad);
        let lnk_a = make_lnk(&desktop, "Alpha.lnk", &notepad);
        let doc = desktop.join("notes.txt");
        std::fs::write(&doc, "hello").unwrap();

        let cfg_s = cfg.to_string_lossy().into_owned();
        let desk_s = desktop.to_string_lossy().into_owned();

        // Create two fences with per-fence appearance settings
        let (code, out, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "--json", "create", "Apps", "--tint", "#1B4FB8", "--opacity", "40", "--blur", "soft", "--title-tint", "#0E7C86"],
            "",
        );
        assert_eq!(code, 0, "stderr={err} out={out}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["fence"]["tint"], "#1B4FB8");
        assert_eq!(v["fence"]["opacity"], 40);
        assert_eq!(v["fence"]["blur"], "Soft");
        assert_eq!(v["fence"]["title_tint"], "#0E7C86");

        let (code, _, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "create", "Docs"],
            "",
        );
        assert_eq!(code, 0, "{err}");

        // Inspect desktop items via JSON
        let (code, out, _) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--json", "desktop"], "");
        assert_eq!(code, 0);
        let desk_json: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(desk_json["count"], 3);

        // Add items to Apps (moves them off the temp desktop into Files/)
        let (code, _, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "add", "Apps", &lnk_b, &lnk_a, &doc.to_string_lossy()],
            "",
        );
        assert_eq!(code, 0, "{err}");
        assert!(!Path::new(&lnk_a).exists(), "desktop item should be moved into Corral Files/");
        assert!(!Path::new(&doc).exists());

        // Sort Apps by name
        let (code, _, err) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "sort", "Apps", "--by", "name"], "");
        assert_eq!(code, 0, "{err}");

        // Move notes.txt from Apps to Docs by display name / filename
        let (code, _, err) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "move-item", "Apps", "Docs", "notes.txt"], "");
        assert_eq!(code, 0, "{err}");

        // Verify Apps has 2 items in sorted order (Alpha before Zeta) and Docs has 1
        let (code, out, _) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--json", "show", "Apps"], "");
        assert_eq!(code, 0);
        let apps_v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(apps_v["fence"]["item_count"], 2);
        assert!(apps_v["fence"]["items"][0]["path"].as_str().unwrap().contains("Alpha"));
        assert!(apps_v["fence"]["items"][1]["path"].as_str().unwrap().contains("Zeta"));

        let (code, out, _) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--json", "show", "Docs"], "");
        assert_eq!(code, 0);
        let docs_v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(docs_v["fence"]["item_count"], 1);

        // Update fence appearance back to default
        let (code, out, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "--json", "update", "Apps", "--tint", "default", "--opacity", "default", "--blur", "default"],
            "",
        );
        assert_eq!(code, 0, "{err}");
        let upd_v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(upd_v["fence"]["tint"].is_null());
        assert!(upd_v["fence"]["opacity"].is_null());
        assert!(upd_v["fence"]["blur"].is_null());

        // Delete Docs -> notes.txt returns safely to temp desktop!
        let (code, _, err) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "delete", "Docs"], "");
        assert_eq!(code, 0, "{err}");
        assert!(desktop.join("notes.txt").exists(), "deleting fence must restore stored file to desktop");
    }

    #[test]
    fn cli_auto_sort_and_apply_plan_for_agents() {
        com();
        let work = temp_dir("cli_plan");
        let cfg = work.join("config.json");
        let desktop = work.join("desktop");
        std::fs::create_dir_all(&desktop).unwrap();
        let notepad = format!("{}\\notepad.exe", std::env::var("WINDIR").unwrap());
        let _a = make_lnk(&desktop, "Cursor.lnk", &notepad);
        let _b = make_lnk(&desktop, "ChatGPT.lnk", &notepad);
        std::fs::write(desktop.join("report.pdf"), "pdf").unwrap();
        std::fs::write(desktop.join("photo.png"), "png").unwrap();

        let cfg_s = cfg.to_string_lossy().into_owned();
        let desk_s = desktop.to_string_lossy().into_owned();

        // Dry run auto-sort leaves files untouched
        let (code, out, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "--json", "auto-sort", "--dry-run"],
            "",
        );
        assert_eq!(code, 0, "{err}");
        let dry: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["fences"].as_array().unwrap().len(), 3);
        assert!(desktop.join("report.pdf").exists());

        // Apply custom AI-agent semantic plan via stdin!
        let plan = r##"{
            "layout": true,
            "fences": [
                {
                    "title": "AI Tools",
                    "tint": "#6A3DB8",
                    "blur": "Frosted",
                    "opacity": 45,
                    "items": ["Cursor.lnk", "ChatGPT.lnk"]
                },
                {
                    "title": "Work & Media",
                    "tint": "#0E7C86",
                    "items": ["report.pdf", "photo.png"]
                }
            ]
        }"##;
        let (code, out, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "--json", "apply-plan", "-"],
            plan,
        );
        assert_eq!(code, 0, "stderr={err} out={out}");
        let res: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(res["created"], 2);

        // Verify all 4 items are neatly organized and no unorganized items remain on temp desktop
        let (code, out, _) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--json", "desktop"], "");
        assert_eq!(code, 0);
        let desk: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(desk["count"], 0);

        let (code, out, _) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--json", "list"], "");
        assert_eq!(code, 0);
        let list: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(list["fences"].as_array().unwrap().len(), 2);
        assert_eq!(list["fences"][0]["title"], "AI Tools");
        assert_eq!(list["fences"][0]["item_count"], 2);
        assert_eq!(list["fences"][0]["tint"], "#6A3DB8");
        assert_eq!(list["fences"][1]["title"], "Work & Media");
        assert_eq!(list["fences"][1]["item_count"], 2);

        // Apply a --replace plan that only keeps Cursor.lnk and report.pdf; unreferenced stored files
        // (ChatGPT.lnk and photo.png) must be safely returned to desktop, never lost!
        let plan2 = r##"{
            "replace": true,
            "layout": true,
            "fences": [
                { "title": "Essentials", "items": ["Cursor.lnk", "report.pdf"] }
            ]
        }"##;
        let (code, _, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "--json", "apply-plan", "-"],
            plan2,
        );
        assert_eq!(code, 0, "{err}");
        assert!(desktop.join("photo.png").exists(), "unreferenced stored file must return to desktop");
        assert!(desktop.join("ChatGPT.lnk").exists(), "unreferenced stored shortcut must return to desktop");

        // Now auto-sort --merge puts the returned items into category fences
        let (code, out, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "--json", "auto-sort", "--merge"],
            "",
        );
        assert_eq!(code, 0, "{err}");
        let auto: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(auto["created_fences"], 2);

        // Arrange + status + monitors + remove
        let (code, _, err) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "--json", "arrange"], "");
        assert_eq!(code, 0, "{err}");
        let (code, out, err) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--json", "status"], "");
        assert_eq!(code, 0, "{err}");
        let st: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(st["fence_count"], 3);
        let (code, _, err) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "remove", "Essentials", "report.pdf"], "");
        assert_eq!(code, 0, "{err}");
        assert!(desktop.join("report.pdf").exists());
    }

    #[test]
    fn cli_auto_sort_protects_portal_folders_and_explicit_move_retargets_portal() {
        com();
        let work = temp_dir("cli_portal_protect");
        let cfg = work.join("config.json");
        let desktop = work.join("desktop");
        let portal_dir = desktop.join("text files");
        let other_dir = desktop.join("other folder");
        std::fs::create_dir_all(&portal_dir).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();
        std::fs::write(portal_dir.join("todo.txt"), "buy milk").unwrap();
        std::fs::write(other_dir.join("a.txt"), "hi").unwrap();

        let cfg_s = cfg.to_string_lossy().into_owned();
        let desk_s = desktop.to_string_lossy().into_owned();
        let portal_s = portal_dir.to_string_lossy().into_owned();

        // Create a portal fence pointing to desktop\text files
        let (code, _, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "create", "text files", "--portal", &portal_s],
            "",
        );
        assert_eq!(code, 0, "{err}");

        // auto-sort must NOT move desktop\text files (only other folder)
        let (code, _, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "auto-sort"],
            "",
        );
        assert_eq!(code, 0, "{err}");
        assert!(portal_dir.join("todo.txt").exists(), "portal folder must stay untouched by auto-sort");
        assert!(!other_dir.exists(), "non-portal folder should be moved into Folders fence");

        // If user explicitly adds desktop\text files into Folders, the portal fence must automatically retarget!
        let (code, _, err) = run_args(
            &["--config", &cfg_s, "--desktop", &desk_s, "--no-reload", "add", "Folders", &portal_s],
            "",
        );
        assert_eq!(code, 0, "{err}");
        let (code, out, _) = run_args(&["--config", &cfg_s, "--desktop", &desk_s, "--json", "show", "text files"], "");
        assert_eq!(code, 0);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let new_portal = v["fence"]["portal_path"].as_str().unwrap();
        assert!(Path::new(new_portal).join("todo.txt").exists(), "retargeted portal must still point to moved folder: {new_portal}");
    }
}
