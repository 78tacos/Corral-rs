//! Drag and drop (OLE). Fences accept files dropped from Explorer and items dragged from other fences, and can
//! drag their own items out. Dragging out offers Copy and Link only, never Move, so a stray drop can never
//! move the user's real files.

use crate::app::{app, DragPayload};
use crate::fence::Fence;
use crate::util::{from_wide, wide};
use std::cell::Cell;
use std::ffi::c_void;
use windows::core::{implement, Ref, Result, BOOL, HRESULT, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;

// ---- target ---------------------------------------------------------------------------------------------------

#[implement(IDropTarget)]
struct DropTarget {
    hwnd: isize,
    accept: Cell<bool>,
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

    fn decide(&self, data: Option<&IDataObject>) -> bool {
        let Some(fence) = self.fence() else { return false };
        if fence.is_portal() {
            return false; // a portal never changes its folder
        }
        app().current_drag.borrow().is_some() || data.map_or(false, has_files)
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, pdataobj: Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let accept = self.decide(pdataobj.as_ref());
        self.accept.set(accept);
        unsafe { *effect = if accept { DROPEFFECT_LINK } else { DROPEFFECT_NONE } };
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe { *effect = if self.accept.get() { DROPEFFECT_LINK } else { DROPEFFECT_NONE } };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.accept.set(false);
        Ok(())
    }

    fn Drop(&self, pdataobj: Ref<'_, IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe { *effect = DROPEFFECT_NONE };
        let Some(fence) = self.fence() else { return Ok(()) };
        if !self.decide(pdataobj.as_ref()) {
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
            fence.add_paths(&paths_in(data), Some(index));
        }
        unsafe { *effect = DROPEFFECT_LINK };
        Ok(())
    }
}

pub fn register_drop_target(hwnd: HWND) -> Option<IDropTarget> {
    let target: IDropTarget = DropTarget { hwnd: hwnd.0 as isize, accept: Cell::new(false) }.into();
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
    *app.current_drag.borrow_mut() = Some(fence.drag_payload(paths));
    let mut effect = DROPEFFECT_NONE;
    unsafe {
        // Copy|Link only: dragging out to Explorer must never *move* the user's real files.
        let hr = DoDragDrop(&data, &source, DROPEFFECT_COPY | DROPEFFECT_LINK, &mut effect);
        if hr.is_err() {
            crate::config::log(&format!("drag failed: {hr:?}"));
        }
    }
    *app.current_drag.borrow_mut() = None;
}
