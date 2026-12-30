//! Where files live once they have been moved into a fence.
//!
//! Dragging something off the desktop into a fence *moves* it into `root` (by default
//! `%LOCALAPPDATA%\Corral\Files`), and the fence refers to it there. A move on the same drive is just a rename,
//! so it is instant and keeps the file's identity. Dragging it back out to the desktop, to Explorer or to another
//! fence moves it on again. Nothing is ever deleted: when a copy has to be made (another drive, or Ctrl held) the
//! original goes to the Recycle Bin, and anything that cannot be moved is simply referenced as before.

use crate::config::log;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// `ERROR_NOT_SAME_DEVICE`: rename cannot cross drives.
const NOT_SAME_DEVICE: i32 = 17;

pub struct FileStore {
    root: PathBuf,
    /// The folders whose direct children count as "on the desktop" (the user's and the shared desktop).
    desktops: Vec<PathBuf>,
    recycler: Box<dyn Fn(&Path) -> bool>,
}

impl FileStore {
    pub fn new(root: PathBuf, desktops: Vec<PathBuf>) -> Self {
        FileStore { root, desktops, recycler: Box::new(crate::link_store::recycle_to_bin) }
    }

    /// Replaces how originals are recycled (tests use this so they never touch the real Recycle Bin).
    #[cfg(test)]
    pub fn with_recycler(root: PathBuf, desktops: Vec<PathBuf>, recycler: Box<dyn Fn(&Path) -> bool>) -> Self {
        FileStore { root, desktops, recycler }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The user's own desktop folder (where things are put back), if it is known.
    pub fn home_desktop(&self) -> Option<&Path> {
        self.desktops.first().map(PathBuf::as_path)
    }

    /// True when the path is inside the store.
    pub fn is_stored(&self, path: &str) -> bool {
        is_inside(&self.root, Path::new(path))
    }

    /// True when the path is a direct child of the user's or the shared desktop folder.
    pub fn is_desktop_item(&self, path: &str) -> bool {
        let Some(parent) = Path::new(path).parent() else { return false };
        let Ok(parent) = std::path::absolute(parent) else { return false };
        let parent = normal(&parent);
        self.desktops.iter().any(|d| std::path::absolute(d).map(|d| normal(&d) == parent).unwrap_or(false))
            && Path::new(path).file_name().is_some()
    }

    /// Brings `source` into the store. `copy_only` leaves the original where it is. Returns the new path.
    /// An error means nothing was changed, so the caller can fall back to referencing the original.
    pub fn take_in(&self, source: &str, copy_only: bool) -> io::Result<PathBuf> {
        fs::create_dir_all(&self.root)?;
        let name = Path::new(source).file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy().into_owned();
        let dest = unique_path(&self.root, &name);
        if copy_only {
            copy_recursive(Path::new(source), &dest)?;
        } else {
            self.move_item(Path::new(source), &dest)?;
        }
        Ok(dest)
    }

    /// Moves a stored item out to `folder` (the desktop), picking a free name. Returns the new path.
    pub fn give_back(&self, path: &str, folder: &Path) -> io::Result<PathBuf> {
        if !self.is_stored(path) {
            return Err(io::Error::other("not a stored item"));
        }
        let name = Path::new(path).file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy().into_owned();
        let dest = unique_path(folder, &name);
        self.move_item(Path::new(path), &dest)?;
        Ok(dest)
    }

    /// Rename when possible; across drives, copy and then recycle the original (never a bare delete).
    fn move_item(&self, from: &Path, to: &Path) -> io::Result<()> {
        match fs::rename(from, to) {
            Ok(()) => Ok(()),
            Err(e) if e.raw_os_error() == Some(NOT_SAME_DEVICE) => self.copy_then_recycle(from, to),
            Err(e) => Err(e),
        }
    }

    fn copy_then_recycle(&self, from: &Path, to: &Path) -> io::Result<()> {
        if let Err(e) = copy_recursive(from, to) {
            let _ = remove_any(to); // do not leave half a copy behind
            return Err(e);
        }
        if !(self.recycler)(from) {
            // The copy is good, so the move has effectively happened; the original just stays too.
            log(&format!("Copied {} but could not recycle the original", from.display()));
        }
        Ok(())
    }

    #[cfg(test)]
    fn copy_then_recycle_for_test(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.copy_then_recycle(from, to)
    }
}

fn normal(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn is_inside(root: &Path, path: &Path) -> bool {
    let (Ok(full), Ok(root)) = (std::path::absolute(path), std::path::absolute(root)) else { return false };
    let mut root = normal(&root);
    root.push('\\');
    normal(&full).starts_with(&root)
}

fn same_or_inside(root: &Path, path: &Path) -> bool {
    let (Ok(full), Ok(root)) = (std::path::absolute(path), std::path::absolute(root)) else { return false };
    let full = normal(&full);
    let root = normal(&root);
    full == root || full.starts_with(&format!("{root}\\"))
}

/// True when `path` is a symlink or an NTFS directory junction/mount point (without falsely flagging
/// OneDrive cloud placeholders, which also carry `FILE_ATTRIBUTE_REPARSE_POINT`).
fn is_link_or_junction(path: &Path, meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    if meta.file_type().is_symlink() {
        return true;
    }
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return false;
    }
    let trimmed = path.to_string_lossy();
    let trimmed = trimmed.trim_end_matches(['\\', '/']);
    let w = crate::util::wide(trimmed);
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let Ok(handle) = FindFirstFileW(PCWSTR(w.as_ptr()), &mut data) else {
            return true; // fail closed if we cannot inspect the reparse tag
        };
        let _ = FindClose(handle);
    }
    matches!(data.dwReserved0, IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT)
}

/// `name` in `dir`, or `name (2)`, `name (3)`... when that is taken.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut candidate = dir.join(name);
    let mut n = 2;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

/// Copies a file or folder into `dest_dir` under a free name (never overwrites; safe against junctions/self-nesting).
pub fn copy_path_into_folder(source: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dest_dir)?;
    let name = source.file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy().into_owned();
    let dest = unique_path(dest_dir, &name);
    copy_recursive(source, &dest)?;
    Ok(dest)
}

/// Moves a file or folder into `dest_dir` under a free name. Uses instant rename on the same drive, or
/// safe recursive copy + Recycle Bin across drives (never overwrites or bare-deletes).
pub fn move_path_into_folder(source: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dest_dir)?;
    let name = source.file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy().into_owned();
    let dest = unique_path(dest_dir, &name);
    match fs::rename(source, &dest) {
        Ok(()) => Ok(dest),
        Err(e) if e.raw_os_error() == Some(NOT_SAME_DEVICE) => {
            if let Err(ce) = copy_recursive(source, &dest) {
                let _ = remove_any(&dest);
                return Err(ce);
            }
            if !crate::link_store::recycle_to_bin(source) {
                log(&format!("Copied {} to {} but could not recycle the original", source.display(), dest.display()));
            }
            Ok(dest)
        }
        Err(e) => Err(e),
    }
}

/// Copies a file or a whole folder. Links and junctions inside a folder are skipped rather than followed.
pub fn copy_recursive(from: &Path, to: &Path) -> io::Result<()> {
    if same_or_inside(from, to) {
        return Err(io::Error::other("destination is inside source"));
    }
    let meta = fs::symlink_metadata(from)?;
    if is_link_or_junction(from, &meta) {
        return Err(io::Error::other("refusing to copy a link"));
    }
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let child_path = entry.path();
            let child_meta = fs::symlink_metadata(&child_path)?;
            if is_link_or_junction(&child_path, &child_meta) {
                log(&format!("Skipped link while copying: {}", child_path.display()));
                continue;
            }
            copy_recursive(&child_path, &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(from, to)?;
        // A read-only original must not make the copy undeletable.
        let mut perms = fs::metadata(to)?.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            fs::set_permissions(to, perms)?;
        }
        Ok(())
    }
}

fn remove_any(p: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if is_link_or_junction(p, &meta) {
        if meta.is_dir() {
            fs::remove_dir(p)
        } else {
            fs::remove_file(p)
        }
    } else if meta.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link_store::tests::temp_dir;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Fixture {
        desktop: PathBuf,
        public: PathBuf,
        store: FileStore,
        recycled: Rc<RefCell<Vec<PathBuf>>>,
    }

    fn fixture(tag: &str) -> Fixture {
        let work = temp_dir(tag);
        let desktop = work.join("desktop");
        let public = work.join("public");
        fs::create_dir_all(&desktop).unwrap();
        fs::create_dir_all(&public).unwrap();
        let recycled = Rc::new(RefCell::new(Vec::new()));
        let r2 = recycled.clone();
        let store = FileStore::with_recycler(
            work.join("Files"),
            vec![desktop.clone(), public.clone()],
            Box::new(move |p| {
                r2.borrow_mut().push(p.to_path_buf());
                remove_any(p).is_ok()
            }),
        );
        Fixture { desktop, public, store, recycled }
    }

    fn write(p: &Path, text: &str) -> String {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn recognises_desktop_items_and_stored_items() {
        let f = fixture("recognise");
        let on_desktop = write(&f.desktop.join("a.txt"), "x");
        let on_public = write(&f.public.join("b.txt"), "x");
        let nested = write(&f.desktop.join("sub").join("c.txt"), "x");
        let elsewhere = write(&f.desktop.parent().unwrap().join("other").join("d.txt"), "x");
        assert!(f.store.is_desktop_item(&on_desktop));
        assert!(f.store.is_desktop_item(&on_public));
        assert!(!f.store.is_desktop_item(&nested), "only direct children of the desktop count");
        assert!(!f.store.is_desktop_item(&elsewhere));
        assert!(!f.store.is_desktop_item(f.desktop.to_str().unwrap()) || f.desktop.parent().is_none());
        let kept = f.store.take_in(&on_desktop, false).unwrap();
        assert!(f.store.is_stored(kept.to_str().unwrap()));
        assert!(!f.store.is_stored(&on_desktop));
        // a sibling folder that merely starts with the same name is not "inside"
        let lookalike = format!("{}-more\\x.txt", f.store.root().display());
        assert!(!f.store.is_stored(&lookalike));
    }

    #[test]
    fn moving_takes_the_file_off_the_desktop() {
        let f = fixture("move");
        let original = write(&f.desktop.join("notes.txt"), "hello");
        let kept = f.store.take_in(&original, false).unwrap();
        assert!(!Path::new(&original).exists(), "the original must be gone");
        assert_eq!(fs::read_to_string(&kept).unwrap(), "hello");
        assert!(f.recycled.borrow().is_empty(), "a same-drive move is a plain rename");
    }

    #[test]
    fn moving_a_folder_keeps_everything_in_it() {
        let f = fixture("folder");
        write(&f.desktop.join("Docs").join("a.txt"), "A");
        write(&f.desktop.join("Docs").join("deep").join("b.txt"), "B");
        let kept = f.store.take_in(f.desktop.join("Docs").to_str().unwrap(), false).unwrap();
        assert!(!f.desktop.join("Docs").exists());
        assert_eq!(fs::read_to_string(kept.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(kept.join("deep").join("b.txt")).unwrap(), "B");
    }

    #[test]
    fn copy_only_leaves_the_original() {
        let f = fixture("copyonly");
        write(&f.desktop.join("Docs").join("a.txt"), "A");
        let single = write(&f.desktop.join("one.txt"), "1");
        let kept_dir = f.store.take_in(f.desktop.join("Docs").to_str().unwrap(), true).unwrap();
        let kept_file = f.store.take_in(&single, true).unwrap();
        assert!(f.desktop.join("Docs").join("a.txt").exists() && Path::new(&single).exists());
        assert_eq!(fs::read_to_string(kept_dir.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(kept_file).unwrap(), "1");
    }

    #[test]
    fn name_clashes_get_a_number_instead_of_overwriting() {
        let f = fixture("clash");
        let a = write(&f.desktop.join("same.txt"), "first");
        let b = write(&f.public.join("same.txt"), "second");
        let one = f.store.take_in(&a, false).unwrap();
        let two = f.store.take_in(&b, false).unwrap();
        assert_ne!(one, two);
        assert_eq!(fs::read_to_string(&one).unwrap(), "first");
        assert_eq!(fs::read_to_string(&two).unwrap(), "second");
        assert_eq!(two.file_name().unwrap().to_string_lossy(), "same (2).txt");
    }

    #[test]
    fn giving_back_returns_it_to_the_desktop_under_a_free_name() {
        let f = fixture("giveback");
        let original = write(&f.desktop.join("report.docx"), "R");
        let kept = f.store.take_in(&original, false).unwrap();
        // the desktop gets a different "report.docx" in the meantime
        write(&f.desktop.join("report.docx"), "newer");
        let back = f.store.give_back(kept.to_str().unwrap(), &f.desktop).unwrap();
        assert!(!kept.exists());
        assert_eq!(fs::read_to_string(&back).unwrap(), "R");
        assert_eq!(fs::read_to_string(f.desktop.join("report.docx")).unwrap(), "newer", "never overwrite");
        assert_eq!(back.file_name().unwrap().to_string_lossy(), "report (2).docx");
    }

    #[test]
    fn only_stored_items_can_be_given_back() {
        let f = fixture("notstored");
        let loose = write(&f.desktop.join("loose.txt"), "x");
        assert!(f.store.give_back(&loose, &f.public).is_err());
        assert!(Path::new(&loose).exists(), "a refused give-back must not touch the file");
    }

    #[test]
    fn across_drives_the_original_is_recycled_not_deleted() {
        let f = fixture("crossdrive");
        write(&f.desktop.join("big").join("a.bin"), "AAAA");
        let from = f.desktop.join("big");
        let to = f.store.root().join("big");
        fs::create_dir_all(f.store.root()).unwrap();
        f.store.copy_then_recycle_for_test(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(to.join("a.bin")).unwrap(), "AAAA");
        assert_eq!(f.recycled.borrow().as_slice(), [from.clone()], "the original goes through the recycler");
    }

    #[test]
    fn a_failed_copy_leaves_no_partial_result() {
        let f = fixture("failcopy");
        let missing = f.desktop.join("ghost.txt");
        let to = f.store.root().join("ghost.txt");
        fs::create_dir_all(f.store.root()).unwrap();
        assert!(f.store.copy_then_recycle_for_test(&missing, &to).is_err());
        assert!(!to.exists());
        assert!(f.recycled.borrow().is_empty());
        assert!(f.store.take_in(missing.to_str().unwrap(), false).is_err());
    }

    #[test]
    fn copy_recursive_refuses_destination_inside_source() {
        let f = fixture("selfnest");
        let dir = f.desktop.join("Folder");
        write(&dir.join("a.txt"), "A");
        assert!(copy_recursive(&dir, &dir.join("nested")).is_err());
        assert!(copy_recursive(&dir, &dir).is_err());
    }

    #[test]
    fn copy_and_move_path_into_folder_avoid_overwrites() {
        let f = fixture("folder_ops");
        let src = f.desktop.join("doc.txt");
        write(&src, "v1");
        let dest_dir = f.desktop.parent().unwrap().join("dest");
        write(&dest_dir.join("doc.txt"), "existing");

        let copied = copy_path_into_folder(&src, &dest_dir).unwrap();
        assert!(src.exists(), "copy must leave original");
        assert_eq!(copied.file_name().unwrap().to_string_lossy(), "doc (2).txt");
        assert_eq!(fs::read_to_string(&copied).unwrap(), "v1");

        let moved = move_path_into_folder(&src, &dest_dir).unwrap();
        assert!(!src.exists(), "move must relocate original");
        assert_eq!(moved.file_name().unwrap().to_string_lossy(), "doc (3).txt");
        assert_eq!(fs::read_to_string(dest_dir.join("doc.txt")).unwrap(), "existing");
    }
}
