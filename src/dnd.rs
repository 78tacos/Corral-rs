//! Drag and drop (OLE). Fences accept files dropped from Explorer and items dragged from other fences, and can
//! drag their own items out.
//!
//! * Dropping desktop items in *moves* them into Corral's folder (Ctrl copies instead). That move is done here,
//!   by Corral, so the drop always reports `DROPEFFECT_LINK` back to the source: the source then has nothing
//!   left to delete or move, and cannot remove the files a second time.
//! * Dragging out offers Move, Copy and Link only when every dragged item is a file Corral itself holds; items
//!   that are merely referenced are offered Copy and Link, so a stray drop can never move the user's own files.

use crate::app::{app, DragPayload, Intake};
use crate::fence::Fence;
use crate::util::{from_wide, wide};
use std::cell::Cell;
use std::ffi::c_void;
use windows::core::{implement, Interface, Ref, Result, BOOL, HRESULT, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;

// ---- target ---------------------------------------------------------------------------------------------------

/// What is being dragged over a fence.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Nothing we take.
    None,
    /// Items from one of our own fences.
    Internal,
    /// Files that sit on the desktop: they will be moved into Corral's folder.
    Desktop,
    /// Files from anywhere else: referenced (shortcuts are copied).
    Other,
}

#[implement(IDropTarget)]
struct DropTarget {
    hwnd: isize,
    kind: Cell<Kind>,
}

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has_files(data: &IDataObject) -> bool {
    unsafe { data.QueryGetData(&hdrop_format()).is_ok() }
}

fn paths_in(data: &IDataObject) -> Vec<String> {
    let mut paths = Vec::new();
    unsafe {
        let Ok(mut medium) = data.GetData(&hdrop_format()) else { return paths };
        let hdrop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None);
            let mut buf = vec![0u16; len as usize + 1];
            DragQueryFileW(hdrop, i, Some(&mut buf));
            paths.push(from_wide(&buf));
        }
        ReleaseStgMedium(&mut medium);
    }
    paths
}

impl DropTarget_Impl {
    fn fence(&self) -> Option<std::rc::Rc<Fence>> {
        app().fence_by_hwnd(HWND(self.hwnd as *mut c_void))
    }

    fn classify(&self, data: Option<&IDataObject>) -> Kind {
        let Some(fence) = self.fence() else { return Kind::None };
        if fence.is_portal() {
            return Kind::None; // a portal never changes its folder
        }
        if app().current_drag.borrow().is_some() {
            return Kind::Internal;
        }
        let Some(data) = data.filter(|d| has_files(d)) else { return Kind::None };
        let app = app();
        if paths_in(data).iter().any(|p| app.will_move_in(p)) {
            Kind::Desktop
        } else {
            Kind::Other
        }
    }

    /// The effect to show (and, for internal drags, to report). What the source allows is in `allowed`.
    fn pick(&self, keys: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> DROPEFFECT {
        let ctrl = keys.0 & MK_CONTROL.0 != 0;
        let want = match self.kind.get() {
            Kind::None => return DROPEFFECT_NONE,
            Kind::Internal => DROPEFFECT_MOVE,
            Kind::Desktop if ctrl => DROPEFFECT_COPY,
            Kind::Desktop => DROPEFFECT_MOVE,
            Kind::Other => DROPEFFECT_LINK,
        };
        if allowed.0 & want.0 != 0 {
            want
        } else if allowed.0 & DROPEFFECT_LINK.0 != 0 {
            DROPEFFECT_LINK
        } else if allowed.0 & DROPEFFECT_COPY.0 != 0 {
            DROPEFFECT_COPY
        } else if allowed.0 & DROPEFFECT_MOVE.0 != 0 {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_NONE
        }
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, pdataobj: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let kind = self.classify(pdataobj.as_ref());
        self.kind.set(kind);
        if kind != Kind::None {
            if let Some(fence) = self.fence() {
                fence.on_drag_enter();
            }
        }
        unsafe { *effect = self.pick(keys, *effect) };
        Ok(())
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe { *effect = self.pick(keys, *effect) };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.kind.set(Kind::None);
        if let Some(fence) = self.fence() {
            fence.on_drag_leave();
        }
        Ok(())
    }

    fn Drop(&self, pdataobj: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let allowed = unsafe { *effect };
        unsafe { *effect = DROPEFFECT_NONE };
        let Some(fence) = self.fence() else { return Ok(()) };
        let kind = self.classify(pdataobj.as_ref());
        self.kind.set(Kind::None);
        if kind == Kind::None {
            fence.on_drag_leave();
            return Ok(());
        }
        let index = fence.drop_index_at_screen(pt.x, pt.y);
        let internal: Option<DragPayload> = app().current_drag.borrow().as_ref().map(|d| DragPayload { source: d.source, paths: d.paths.clone() });
        if let Some(drag) = internal {
            if drag.source == self.hwnd {
                fence.move_within(&drag.paths, index);
            } else {
                app().transfer_items(drag.source, &fence, drag.paths, index);
            }
        } else if let Some(data) = pdataobj.as_ref() {
            let intake = if keys.0 & MK_CONTROL.0 != 0 { Intake::Copy } else { Intake::Move };
            fence.add_paths(&paths_in(data), Some(index), intake);
        }
        fence.on_drag_leave();
        // Whatever moving or copying there was has been done by us; NEVER report DROPEFFECT_MOVE back to an
        // external source, or the source could delete a file that we only referenced or already moved!
        let out = if kind == Kind::Internal {
            DROPEFFECT_MOVE
        } else if allowed.0 & DROPEFFECT_LINK.0 != 0 {
            DROPEFFECT_LINK
        } else if allowed.0 & DROPEFFECT_COPY.0 != 0 {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        };
        unsafe { *effect = out };
        Ok(())
    }
}

pub fn register_drop_target(hwnd: HWND) -> Option<IDropTarget> {
    let target: IDropTarget = DropTarget { hwnd: hwnd.0 as isize, kind: Cell::new(Kind::None) }.into();
    if let Err(e) = unsafe { RegisterDragDrop(hwnd, &target) } {
        crate::config::log(&format!("RegisterDragDrop failed: {e}"));
        return None;
    }
    Some(target)
}

pub fn revoke_drop_target(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

// ---- source ---------------------------------------------------------------------------------------------------

#[implement(IDropSource)]
struct DropSource;

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, escape_pressed: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape_pressed.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            DRAGDROP_S_DROP
        } else {
            HRESULT(0)
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// The shell's own data object for a list of files, so Explorer and other apps understand the drag.
fn file_data_object(paths: &[String]) -> Option<IDataObject> {
    unsafe {
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
        for p in paths {
            let w = wide(p);
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).is_ok() && !pidl.is_null() {
                pidls.push(pidl);
            }
        }
        if pidls.is_empty() {
            return None;
        }
        let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const ITEMIDLIST).collect();
        let data = SHCreateShellItemArrayFromIDLists(&consts)
            .ok()
            .and_then(|array| array.BindToHandler::<_, IDataObject>(None::<&IBindCtx>, &BHID_DataObject).ok());
        if let Some(d) = &data {
            if let Ok(async_cap) = d.cast::<IDataObjectAsyncCapability>() {
                let _ = async_cap.SetAsyncMode(false);
            }
        }
        for p in pidls {
            CoTaskMemFree(Some(p as *const c_void));
        }
        data
    }
}

/// Runs a drag of `paths` that started in `fence`. Returns when it is dropped or cancelled.
pub fn start_drag(fence: &Fence, paths: Vec<String>) {
    let Some(data) = file_data_object(&paths) else {
        crate::config::log(&format!("drag: could not build a data object for {paths:?}"));
        return;
    };
    let source: IDropSource = DropSource.into();
    let app = app();
    *app.current_drag.borrow_mut() = Some(fence.drag_payload(paths.clone()));
    let mut effect = DROPEFFECT_NONE;
    // Files Corral holds may be moved out (to the desktop, Explorer, another fence). Anything merely referenced
    // is offered Copy and Link only, so a stray drop can never move the user's own files.
    let all_stored = paths.iter().all(|p| app.files.is_stored(p));
    let allowed = if all_stored { DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK } else { DROPEFFECT_COPY | DROPEFFECT_LINK };
    unsafe {
        let hr = DoDragDrop(&data, &source, allowed, &mut effect);
        if hr.is_err() {
            crate::config::log(&format!("drag failed: {hr:?}"));
        }
    }
    *app.current_drag.borrow_mut() = None;
    fence.check_unpeek_after_drag();
    // If the target moved the files away (Explorer, the desktop, the Recycle Bin) they are no longer ours.
    fence.forget_moved_away(&paths);
}
