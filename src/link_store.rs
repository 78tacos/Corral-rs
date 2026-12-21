//! Corral's own copies of shortcut files.
//!
//! When a shortcut (`.lnk`, `.url`, `.appref-ms`) is put into a fence it is copied into `root`, and the fence
//! refers to the copy. Deleting or moving the original (say, the desktop icon) then cannot break the fence.
//! Real files and folders are not copied: they can be large and a second copy would silently drift.

use crate::config::log;
use crate::util::{wide, wide_path};
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::UI::Shell::{
    IShellLinkW, SHFileOperationW, ShellLink, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FO_DELETE, SHFILEOPSTRUCTW,
};

const SHORTCUT_EXTENSIONS: [&str; 3] = ["lnk", "url", "appref-ms"];
const MAX_COMPARE_BYTES: u64 = 1024 * 1024;

pub struct LinkStore {
    root: PathBuf,
    recycler: Box<dyn Fn(&Path) -> bool>,
}

impl LinkStore {
    pub fn new(root: PathBuf) -> Self {
        LinkStore { root, recycler: Box::new(recycle_to_bin) }
    }

    /// Replaces how copies are discarded (tests use this so they never touch the real Recycle Bin).
    #[cfg(test)]
    pub fn with_recycler(root: PathBuf, recycler: Box<dyn Fn(&Path) -> bool>) -> Self {
        LinkStore { root, recycler }
    }

    #[cfg(test)]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// True for an existing shortcut file (not a folder, not a regular file).
    pub fn is_shortcut(path: &str) -> bool {
        let p = Path::new(path);
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        SHORTCUT_EXTENSIONS.contains(&ext.as_str()) && p.is_file()
    }

    /// True when the path is one of Corral's own copies.
    pub fn is_stored(&self, path: &str) -> bool {
        let (Ok(full), Ok(root)) = (std::path::absolute(path), std::path::absolute(&self.root)) else {
            return false;
        };
        let full = full.to_string_lossy().to_lowercase();
        let mut root = root.to_string_lossy().to_lowercase();
        if !root.ends_with('\\') {
            root.push('\\');
        }
        full.starts_with(&root)
    }

    /// The path a fence should keep for `source`: a private copy for shortcuts, the original for everything else
    /// (or if copying fails). `existing` are the paths the fence already holds, so adding the same shortcut twice
    /// reuses the copy instead of making another.
    pub fn adopt(&self, source: &str, existing: &[String]) -> String {
        if !Self::is_shortcut(source) || self.is_stored(source) {
            return source.to_string();
        }

        for held in existing {
            if self.is_stored(held) && Path::new(held).exists() && same_content(Path::new(held), Path::new(source)) {
                return held.clone();
            }
        }

        let attempt = (|| -> std::io::Result<PathBuf> {
            fs::create_dir_all(&self.root)?;
            let file_name = Path::new(source).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let dest = self.unique_path(&file_name);
            fs::copy(source, &dest)?;
            // A read-only original must not make the copy undeletable.
            let mut perms = fs::metadata(&dest)?.permissions();
            if perms.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                fs::set_permissions(&dest, perms)?;
            }
            Ok(dest)
        })();

        match attempt {
            Ok(dest) => dest.to_string_lossy().into_owned(),
            Err(e) => {
                log(&format!("Could not copy shortcut into the link store: {source}: {e}"));
                source.to_string() // better a reference than nothing
            }
        }
    }

    /// Removes one of Corral's copies. Anything that is not a stored copy is left alone.
    pub fn discard(&self, path: &str) {
        if !self.is_stored(path) || !Path::new(path).exists() {
            return;
        }
        if !(self.recycler)(Path::new(path)) {
            log(&format!("Could not discard stored shortcut: {path}"));
        }
    }

    fn unique_path(&self, file_name: &str) -> PathBuf {
        let p = Path::new(file_name);
        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let mut candidate = self.root.join(file_name);
        let mut n = 2;
        while candidate.exists() {
            candidate = self.root.join(format!("{stem} ({n}){ext}"));
            n += 1;
        }
        candidate
    }
}

fn same_content(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) else { return false };
    if ma.len() != mb.len() || ma.len() > MAX_COMPARE_BYTES {
        return false;
    }
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Sends a file to the Recycle Bin (restorable) without showing any UI.
pub fn recycle_to_bin(path: &Path) -> bool {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|cwd| cwd.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut from = wide_path(&abs);
    from.push(0); // SHFileOperation wants a double-NUL-terminated list
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0 | FOF_SILENT.0) as u16,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut op) };
    result == 0 && !op.fAnyOperationsAborted.as_bool() && !abs.exists()
}

/// Where a `.lnk` points, or None. Used so "Open file location" shows the target's folder, as Explorer does.
/// COM must already be initialized on the calling thread.
pub fn resolve_target(path: &str) -> Option<String> {
    if !path.to_lowercase().ends_with(".lnk") {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w = wide(path);
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        let mut data = WIN32_FIND_DATAW::default();
        link.GetPath(&mut buf, &mut data, 0).ok()?;
        let target = crate::util::from_wide(&buf);
        if target.trim().is_empty() {
            None
        } else {
            Some(target)
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    pub fn com() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
    }

    pub fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("corral-rs-{tag}-{}", std::process::id())).join(format!("{:?}", std::thread::current().id()).replace(['(', ')'], ""));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Creates a real .lnk with the same COM object Explorer uses.
    pub fn make_lnk(dir: &Path, name: &str, target: &str) -> String {
        com();
        let path = dir.join(name);
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let t = wide(target);
            link.SetPath(PCWSTR(t.as_ptr())).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            let p = wide_path(&path);
            file.Save(PCWSTR(p.as_ptr()), true).unwrap();
        }
        path.to_string_lossy().into_owned()
    }

    struct Fixture {
        desktop: PathBuf,
        store: LinkStore,
        recycled: Rc<RefCell<Vec<PathBuf>>>,
        notepad: String,
    }

    fn fixture(tag: &str) -> Fixture {
        let work = temp_dir(tag);
        let desktop = work.join("desktop");
        fs::create_dir_all(&desktop).unwrap();
        let recycled = Rc::new(RefCell::new(Vec::new()));
        let r2 = recycled.clone();
        let store = LinkStore::with_recycler(
            work.join("Links"),
            Box::new(move |p| {
                r2.borrow_mut().push(p.to_path_buf());
                fs::remove_file(p).is_ok()
            }),
        );
        let notepad = format!("{}\\notepad.exe", std::env::var("WINDIR").unwrap());
        Fixture { desktop, store, recycled, notepad }
    }

    #[test]
    fn copy_survives_deleting_the_original() {
        let f = fixture("survive");
        let original = make_lnk(&f.desktop, "Notepad.lnk", &f.notepad);
        let kept = f.store.adopt(&original, &[]);
        assert!(f.store.is_stored(&kept) && Path::new(&kept).exists(), "{kept}");
        assert_ne!(kept.to_lowercase(), original.to_lowercase());
        let before = fs::read(&kept).unwrap();

        fs::remove_file(&original).unwrap();
        assert!(!Path::new(&original).exists());
        assert!(Path::new(&kept).exists(), "copy must outlive the original");
        assert_eq!(fs::read(&kept).unwrap(), before);
        com();
        assert_eq!(resolve_target(&kept).map(|t| t.to_lowercase()), Some(f.notepad.to_lowercase()));
    }

    #[test]
    fn files_folders_and_missing_shortcuts_are_not_copied() {
        let f = fixture("notcopied");
        let txt = f.desktop.join("notes.txt");
        fs::write(&txt, "hello").unwrap();
        let txt = txt.to_string_lossy().into_owned();
        assert_eq!(f.store.adopt(&txt, &[]), txt);
        let dir = f.desktop.to_string_lossy().into_owned();
        assert_eq!(f.store.adopt(&dir, &[]), dir);
        let missing = f.desktop.join("gone.lnk").to_string_lossy().into_owned();
        assert_eq!(f.store.adopt(&missing, &[]), missing);
        assert!(!f.store.root().exists(), "nothing should have been created");
    }

    #[test]
    fn already_stored_paths_are_returned_unchanged() {
        let f = fixture("stored");
        let original = make_lnk(&f.desktop, "A.lnk", &f.notepad);
        let kept = f.store.adopt(&original, &[]);
        assert_eq!(f.store.adopt(&kept, &[]), kept);
    }

    #[test]
    fn same_original_dropped_again_reuses_the_copy() {
        let f = fixture("dedupe");
        let original = make_lnk(&f.desktop, "Notepad.lnk", &f.notepad);
        let kept = f.store.adopt(&original, &[]);
        fs::remove_file(&original).unwrap();
        fs::copy(&kept, &original).unwrap(); // the same original dropped again is byte-identical
        let again = f.store.adopt(&original, &[kept.clone()]);
        assert_eq!(again, kept);
        assert_eq!(fs::read_dir(f.store.root()).unwrap().count(), 1);
    }

    #[test]
    fn separately_created_shortcuts_stay_separate_and_collisions_get_numbers() {
        let f = fixture("collide");
        let a = make_lnk(&f.desktop, "Notepad.lnk", &f.notepad);
        let kept_a = f.store.adopt(&a, &[]);
        // created separately: Windows stamps each one, so it is a different file even with the same target
        let b = make_lnk(&f.desktop, "Other.lnk", &f.notepad);
        let kept_b = f.store.adopt(&b, &[kept_a.clone()]);
        assert_ne!(kept_a, kept_b);

        // same file name, different target -> numbered
        let calc = format!("{}\\System32\\calc.exe", std::env::var("WINDIR").unwrap());
        let c = make_lnk(&f.desktop, "Notepad.lnk", &calc);
        let kept_c = f.store.adopt(&c, &[kept_a.clone(), kept_b.clone()]);
        assert!(kept_c.ends_with("Notepad (2).lnk"), "{kept_c}");
        let d = make_lnk(&f.desktop, "Notepad.lnk", &format!("{}\\System32\\mspaint.exe", std::env::var("WINDIR").unwrap()));
        let kept_d = f.store.adopt(&d, &[kept_a, kept_b, kept_c]);
        assert!(kept_d.ends_with("Notepad (3).lnk"), "{kept_d}");
    }

    #[test]
    fn read_only_original_gives_a_deletable_copy() {
        let f = fixture("readonly");
        let ro = make_lnk(&f.desktop, "RO.lnk", &f.notepad);
        let mut perms = fs::metadata(&ro).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro, perms).unwrap();
        let kept = f.store.adopt(&ro, &[]);
        assert!(!fs::metadata(&kept).unwrap().permissions().readonly());
        let mut perms = fs::metadata(&ro).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&ro, perms).unwrap();
    }

    #[test]
    fn url_shortcuts_are_copied_and_have_no_target() {
        let f = fixture("url");
        let url = f.desktop.join("Site.url");
        fs::write(&url, "[InternetShortcut]\r\nURL=https://example.com\r\n").unwrap();
        let kept = f.store.adopt(&url.to_string_lossy(), &[]);
        assert!(f.store.is_stored(&kept) && Path::new(&kept).exists());
        com();
        assert_eq!(resolve_target(&kept), None);
    }

    #[test]
    fn is_stored_is_not_fooled_by_lookalike_paths() {
        let f = fixture("lookalike");
        let work = f.store.root().parent().unwrap().to_path_buf();
        let sibling = work.join("Links-other");
        fs::create_dir_all(&sibling).unwrap();
        let impostor = make_lnk(&sibling, "X.lnk", &f.notepad);
        assert!(!f.store.is_stored(&impostor));
        let escape = f.store.root().join("..").join("desktop").join("notes.txt");
        assert!(!f.store.is_stored(&escape.to_string_lossy()));
        // and case does not matter, as on the file system
        let upper = f.store.root().join("X.lnk").to_string_lossy().to_uppercase();
        assert!(f.store.is_stored(&upper));
    }

    #[test]
    fn discard_only_touches_stored_copies() {
        let f = fixture("discard");
        let original = make_lnk(&f.desktop, "A.lnk", &f.notepad);
        let kept = f.store.adopt(&original, &[]);
        f.store.discard(&kept);
        assert!(!Path::new(&kept).exists());
        assert_eq!(f.recycled.borrow().len(), 1);

        f.recycled.borrow_mut().clear();
        f.store.discard(&original); // outside the store: must be left alone
        assert!(Path::new(&original).exists());
        f.store.discard(&f.store.root().join("does-not-exist.lnk").to_string_lossy());
        assert!(f.recycled.borrow().is_empty());
    }

    #[test]
    fn unwritable_store_falls_back_to_the_original_path() {
        let f = fixture("fallback");
        let blocker = f.desktop.join("not-a-folder");
        fs::write(&blocker, "a file, so a store rooted here cannot be created").unwrap();
        let broken = LinkStore::new(blocker.clone());
        let src = make_lnk(&f.desktop, "F.lnk", &f.notepad);
        assert_eq!(broken.adopt(&src, &[]), src);
    }

    #[test]
    fn resolve_target_ignores_non_lnk() {
        com();
        assert_eq!(resolve_target("C:\\Windows\\notepad.exe"), None);
    }
}
