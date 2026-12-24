//! The settings file. The JSON shape is deliberately identical to the C# version (PascalCase keys, string
//! enum, same defaults) so the two builds can share `%APPDATA%\Corral\config.json`.

use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// What a double-click on empty desktop does.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleClickMode {
    /// Nothing (also turns off Shift + double-click).
    Off,
    /// Hide / show the fences.
    Fences,
    /// Hide / show the real desktop icons only.
    Icons,
    /// Hide / show both.
    Both,
}

/// How the desktop shows through a fence.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BlurMode {
    /// Plain tinted glass, nothing blurred.
    Off,
    /// The lighter classic blur-behind.
    Soft,
    /// Windows acrylic (blur plus a little grain).
    #[default]
    Frosted,
}

impl BlurMode {
    pub fn label(self) -> &'static str {
        match self {
            BlurMode::Off => "None",
            BlurMode::Soft => "Soft blur",
            BlurMode::Frosted => "Frosted",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct FenceData {
    pub id: String,
    pub title: String,
    /// Physical screen pixels, virtual-desktop coordinates.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    /// The expanded height (rolling up never changes it).
    pub height: i32,
    pub rolled_up: bool,
    pub icon_size: i32,
    /// Per-fence `#RRGGBB`; `None` uses the app default.
    pub tint: Option<String>,
    /// Per-fence tint opacity 0-100; `None` uses the app default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<i32>,
    /// Per-fence blur mode; `None` uses the app default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blur: Option<BlurMode>,
    /// Per-fence title bar `#RRGGBB`; `None` uses the default dark translucent strip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_tint: Option<String>,
    /// Stable hardware monitor identifier (PnP device interface path) for restoring onto the right display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_id: Option<String>,
    /// Monitor display device name (e.g. `\\.\DISPLAY1`), used as fallback when `monitor_id` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_name: Option<String>,
    /// Offset from the home monitor's work-area left edge (physical pixels).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_x: Option<i32>,
    /// Offset from the home monitor's work-area top edge (physical pixels).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_y: Option<i32>,
    /// When set the fence mirrors this folder and `items` is ignored.
    pub portal_path: Option<String>,
    pub items: Vec<String>,
}

impl Default for FenceData {
    fn default() -> Self {
        FenceData {
            id: new_id(),
            title: "New Corral module".to_string(),
            x: 0,
            y: 0,
            width: 320,
            height: 240,
            rolled_up: false,
            icon_size: 48,
            tint: None,
            opacity: None,
            blur: None,
            title_tint: None,
            monitor_id: None,
            monitor_name: None,
            monitor_x: None,
            monitor_y: None,
            portal_path: None,
            items: Vec::new(),
        }
    }
}

impl FenceData {
    /// Effective tint hex for this fence, falling back to the app default.
    pub fn effective_tint<'a>(&'a self, cfg: &'a AppConfig) -> &'a str {
        self.tint.as_deref().unwrap_or(&cfg.tint)
    }

    /// Effective opacity (0-100) for this fence, falling back to the app default.
    pub fn effective_opacity(&self, cfg: &AppConfig) -> i32 {
        self.opacity.unwrap_or(cfg.opacity).clamp(0, 100)
    }

    /// Effective blur mode for this fence, falling back to the app default.
    pub fn effective_blur(&self, cfg: &AppConfig) -> BlurMode {
        self.blur.unwrap_or(cfg.blur)
    }
}

pub fn new_id() -> String {
    match windows::core::GUID::new() {
        Ok(g) => format!("{:032x}", g.to_u128()),
        Err(_) => "0".repeat(32),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppConfig {
    pub locked: bool,
    pub hide_desktop_icons: bool,
    pub snap_to_edges: bool,
    pub peek_on_hover: bool,
    /// `None` only while an older file is being read; see [`AppConfig::normalize`].
    pub double_click_action: Option<DoubleClickMode>,
    // Settings from versions 1.0 / 1.1: read so an old file upgrades, never written back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub double_click_desktop: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub double_click_hides_icons: Option<bool>,
    /// Tint strength over the blur, 0-100.
    pub opacity: i32,
    /// How the desktop behind a fence is blurred.
    pub blur: BlurMode,
    /// Where files moved into fences are kept. `None` means `%LOCALAPPDATA%\Corral\Files`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_folder: Option<String>,
    pub tint: String,
    pub fences: Vec<FenceData>,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            locked: false,
            hide_desktop_icons: false,
            snap_to_edges: true,
            peek_on_hover: true,
            double_click_action: None,
            double_click_desktop: None,
            double_click_hides_icons: None,
            opacity: 55,
            blur: BlurMode::Frosted,
            files_folder: None,
            tint: "#12141A".to_string(),
            fences: Vec::new(),
        }
    }
}

impl AppConfig {
    /// Fills in settings an older file did not have and converts the legacy double-click booleans.
    pub fn normalize(&mut self) {
        if self.double_click_action.is_none() {
            self.double_click_action = Some(if self.double_click_desktop == Some(false) {
                DoubleClickMode::Off
            } else if self.double_click_hides_icons == Some(true) {
                DoubleClickMode::Both
            } else {
                DoubleClickMode::Fences
            });
        }
        self.double_click_desktop = None;
        self.double_click_hides_icons = None;
        self.opacity = self.opacity.clamp(0, 100);
        for f in &mut self.fences {
            if f.id.trim().is_empty() {
                f.id = new_id();
            }
            f.icon_size = f.icon_size.clamp(16, 128);
            f.width = f.width.max(crate::layout::MIN_W);
            f.height = f.height.max(crate::layout::MIN_EXPANDED_H);
            if let Some(op) = f.opacity {
                f.opacity = Some(op.clamp(0, 100));
            }
        }
    }

    pub fn double_click_mode(&self) -> DoubleClickMode {
        self.double_click_action.unwrap_or(DoubleClickMode::Fences)
    }
}

pub struct ConfigStore {
    path: PathBuf,
    custom: bool,
    read_only: Cell<bool>,
}

impl ConfigStore {
    pub fn new(path: Option<PathBuf>) -> Self {
        let custom = path.is_some();
        let path = match path {
            Some(p) if p.is_absolute() => p,
            Some(p) => std::env::current_dir().map(|cwd| cwd.join(&p)).unwrap_or(p),
            None => {
                let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                base.join("Corral").join("config.json")
            }
        };
        ConfigStore { path, custom, read_only: Cell::new(false) }
    }

    /// True when a settings file was named on the command line instead of the normal `%APPDATA%` one.
    pub fn is_custom(&self) -> bool {
        self.custom
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn directory(&self) -> PathBuf {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn load(&self) -> AppConfig {
        let mut last_err = None;
        let mut text_opt = None;
        for attempt in 0..3 {
            match fs::read_to_string(&self.path) {
                Ok(text) => {
                    text_opt = Some(text);
                    last_err = None;
                    break;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    last_err = None;
                    break;
                }
                Err(e) if attempt < 2 && e.kind() != ErrorKind::InvalidData => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
                Err(e) => {
                    last_err = Some(e);
                    break;
                }
            }
        }

        let mut cfg = if let Some(text) = text_opt {
            // A UTF-8 BOM (Windows PowerShell's Set-Content -Encoding utf8) is harmless to accept.
            let text = text.trim_start_matches('\u{feff}');
            match serde_json::from_str::<AppConfig>(text) {
                Ok(c) => c,
                Err(e) => {
                    log(&format!("Could not read config, starting fresh: {e}"));
                    let mut bad = self.path.clone().into_os_string();
                    bad.push(".bad");
                    let _ = fs::copy(&self.path, PathBuf::from(bad));
                    AppConfig::default()
                }
            }
        } else if let Some(e) = last_err {
            log(&format!("Could not open config ({e}); keeping existing file untouched"));
            if e.kind() == ErrorKind::InvalidData {
                let mut bad = self.path.clone().into_os_string();
                bad.push(".bad");
                let _ = fs::copy(&self.path, PathBuf::from(bad));
                AppConfig::default()
            } else {
                self.read_only.set(true);
                AppConfig::default()
            }
        } else {
            AppConfig::default()
        };
        cfg.normalize();
        cfg
    }

    /// Writes to a temporary file and renames it over the real one, so a crash cannot leave half a file.
    pub fn save(&self, cfg: &AppConfig) {
        if self.read_only.get() {
            return;
        }
        let result = (|| -> std::io::Result<()> {
            fs::create_dir_all(self.directory())?;
            let mut tmp = self.path.clone().into_os_string();
            tmp.push(".tmp");
            let tmp = PathBuf::from(tmp);
            let json = serde_json::to_string_pretty(cfg).map_err(std::io::Error::other)?;
            fs::write(&tmp, json)?;
            fs::rename(&tmp, &self.path)
        })();
        if let Err(e) = result {
            log(&format!("Could not save config: {e}"));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// Log

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn init_log(path: PathBuf) {
    let _ = LOG_PATH.set(path);
}

/// Appends a line to `corral.log`. Logging must never fail the caller.
pub fn log(message: &str) {
    use std::io::Write;
    let Some(path) = LOG_PATH.get() else { return };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {}", timestamp(), message);
    }
}

fn timestamp() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("corral-rs-{tag}-{}", new_id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn load_from(json: &str) -> (AppConfig, PathBuf) {
        let dir = temp_dir("cfg");
        let file = dir.join("config.json");
        fs::write(&file, json).unwrap();
        (ConfigStore::new(Some(file.clone())).load(), file)
    }

    #[test]
    fn legacy_booleans_upgrade() {
        let (c, _) = load_from(r#"{"DoubleClickDesktop":true,"DoubleClickHidesIcons":false}"#);
        assert_eq!(c.double_click_action, Some(DoubleClickMode::Fences));
        let (c, _) = load_from(r#"{"DoubleClickDesktop":true,"DoubleClickHidesIcons":true}"#);
        assert_eq!(c.double_click_action, Some(DoubleClickMode::Both));
        let (c, _) = load_from(r#"{"DoubleClickDesktop":false,"DoubleClickHidesIcons":true}"#);
        assert_eq!(c.double_click_action, Some(DoubleClickMode::Off));
    }

    #[test]
    fn missing_settings_default_to_fences() {
        let (c, _) = load_from(r#"{"Opacity":40}"#);
        assert_eq!(c.double_click_action, Some(DoubleClickMode::Fences));
        assert_eq!(c.opacity, 40);
        let store = ConfigStore::new(Some(temp_dir("nofile").join("config.json")));
        assert_eq!(store.load().double_click_action, Some(DoubleClickMode::Fences));
    }

    #[test]
    fn blur_defaults_to_frosted_and_round_trips() {
        let (c, _) = load_from(r#"{"Opacity":40}"#);
        assert_eq!(c.blur, BlurMode::Frosted);
        let (c, _) = load_from(r#"{"Blur":"Off"}"#);
        assert_eq!(c.blur, BlurMode::Off);
        let json = serde_json::to_string(&AppConfig { blur: BlurMode::Soft, ..AppConfig::default() }).unwrap();
        assert!(json.contains(r#""Blur":"Soft""#));
    }

    #[test]
    fn new_setting_wins_and_other_settings_survive() {
        let (c, _) = load_from(
            r#"{"DoubleClickAction":"Icons","DoubleClickDesktop":false,"Opacity":40,"HideDesktopIcons":true}"#,
        );
        assert_eq!(c.double_click_action, Some(DoubleClickMode::Icons));
        assert!(c.hide_desktop_icons);
        assert_eq!(c.opacity, 40);
        assert!(c.double_click_desktop.is_none() && c.double_click_hides_icons.is_none());
    }

    /// A file exactly as the C# 1.1 build wrote it (indented, nulls, PascalCase).
    #[test]
    fn reads_a_real_csharp_file() {
        let (c, _) = load_from(
            r##"{
              "Locked": false, "HideDesktopIcons": true, "SnapToEdges": true, "PeekOnHover": true,
              "DoubleClickDesktop": true, "DoubleClickHidesIcons": true,
              "Opacity": 55, "Tint": "#12141A",
              "Fences": [ { "Id": "abc", "Title": "My Apps", "X": 10, "Y": 20, "Width": 300, "Height": 200,
                            "RolledUp": true, "IconSize": 48, "Tint": null, "PortalPath": null,
                            "Items": [ "C:\\a.lnk", "C:\\b.lnk" ] } ]
            }"##,
        );
        assert_eq!(c.double_click_action, Some(DoubleClickMode::Both));
        assert_eq!(c.fences.len(), 1);
        let f = &c.fences[0];
        assert_eq!((f.title.as_str(), f.x, f.y, f.width, f.height), ("My Apps", 10, 20, 300, 200));
        assert!(f.rolled_up && f.tint.is_none() && f.portal_path.is_none());
        assert_eq!(f.items, vec!["C:\\a.lnk".to_string(), "C:\\b.lnk".to_string()]);
    }

    #[test]
    fn saves_readable_names_without_legacy_keys() {
        let (mut c, file) = load_from(r#"{"DoubleClickDesktop":true,"DoubleClickHidesIcons":true}"#);
        let store = ConfigStore::new(Some(file.clone()));
        c.fences.push(FenceData { title: "T".into(), ..FenceData::default() });
        store.save(&c);
        let written = fs::read_to_string(&file).unwrap();
        assert!(written.contains("\"DoubleClickAction\": \"Both\""), "{written}");
        assert!(!written.contains("DoubleClickDesktop") && !written.contains("DoubleClickHidesIcons"));
        assert!(written.contains("\"Title\": \"T\"") && written.contains("\"RolledUp\": false"));
    }

    #[test]
    fn every_mode_round_trips() {
        let dir = temp_dir("rt");
        let store = ConfigStore::new(Some(dir.join("config.json")));
        for mode in [DoubleClickMode::Off, DoubleClickMode::Fences, DoubleClickMode::Icons, DoubleClickMode::Both] {
            let c = AppConfig { double_click_action: Some(mode), ..AppConfig::default() };
            store.save(&c);
            assert_eq!(store.load().double_click_action, Some(mode));
        }
    }

    #[test]
    fn unreadable_file_is_kept_as_bad_and_defaults_used() {
        let (c, file) = load_from(r#"{"DoubleClickAction":"Sideways"}"#);
        assert_eq!(c.double_click_action, Some(DoubleClickMode::Fences));
        let mut bad = file.into_os_string();
        bad.push(".bad");
        assert!(PathBuf::from(bad).exists());
    }

    #[test]
    fn accepts_a_utf8_bom() {
        let (c, _) = load_from("\u{feff}{\"Opacity\":33}");
        assert_eq!(c.opacity, 33);
    }

    #[test]
    fn ids_are_unique_32_hex_chars() {
        let a = new_id();
        let b = new_id();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn non_utf8_config_is_backed_up_and_bare_config_is_absolutized() {
        let dir = temp_dir("nonutf8");
        let file = dir.join("config.json");
        fs::write(&file, [0xffu8, 0xfe, 0x7b, 0x00]).unwrap();
        let store = ConfigStore::new(Some(file.clone()));
        let cfg = store.load();
        assert_eq!(cfg.double_click_action, Some(DoubleClickMode::Fences));
        let mut bad = file.into_os_string();
        bad.push(".bad");
        assert!(PathBuf::from(bad).exists());

        let bare = ConfigStore::new(Some(PathBuf::from("relative-corral-test.json")));
        assert!(bare.directory().is_absolute());
    }

    #[test]
    fn icon_size_is_clamped_on_normalize() {
        let (c, _) = load_from(r#"{"Fences":[{"IconSize":-38,"Width":10,"Height":10,"Opacity":150},{"IconSize":999,"Opacity":-5}]}"#);
        assert_eq!(c.fences[0].icon_size, 16);
        assert_eq!(c.fences[0].width, crate::layout::MIN_W);
        assert_eq!(c.fences[0].height, crate::layout::MIN_EXPANDED_H);
        assert_eq!(c.fences[0].opacity, Some(100));
        assert_eq!(c.fences[1].icon_size, 128);
        assert_eq!(c.fences[1].opacity, Some(0));
    }

    #[test]
    fn per_fence_appearance_and_monitor_fields_round_trip() {
        let dir = temp_dir("appearance");
        let store = ConfigStore::new(Some(dir.join("config.json")));
        let mut cfg = AppConfig::default();
        cfg.fences.push(FenceData {
            title: "Custom".into(),
            tint: Some("#1B4FB8".into()),
            opacity: Some(35),
            blur: Some(BlurMode::Off),
            title_tint: Some("#0E7C86".into()),
            monitor_id: Some("MON-2".into()),
            monitor_name: Some("\\\\.\\DISPLAY2".into()),
            monitor_x: Some(120),
            monitor_y: Some(80),
            ..FenceData::default()
        });
        cfg.fences.push(FenceData { title: "Defaulted".into(), ..FenceData::default() });
        store.save(&cfg);
        let loaded = store.load();
        assert_eq!(loaded.fences[0].effective_tint(&loaded), "#1B4FB8");
        assert_eq!(loaded.fences[0].effective_opacity(&loaded), 35);
        assert_eq!(loaded.fences[0].effective_blur(&loaded), BlurMode::Off);
        assert_eq!(loaded.fences[0].title_tint.as_deref(), Some("#0E7C86"));
        assert_eq!(loaded.fences[0].monitor_id.as_deref(), Some("MON-2"));
        assert_eq!((loaded.fences[0].monitor_x, loaded.fences[0].monitor_y), (Some(120), Some(80)));

        assert_eq!(loaded.fences[1].effective_tint(&loaded), loaded.tint);
        assert_eq!(loaded.fences[1].effective_opacity(&loaded), loaded.opacity);
        assert_eq!(loaded.fences[1].effective_blur(&loaded), loaded.blur);
    }
}
