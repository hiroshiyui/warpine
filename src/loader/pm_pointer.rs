// SPDX-License-Identifier: GPL-3.0-or-later
//
// PM pointers: WinQuerySysPointer, WinSetPointer / WinQueryPointer,
// WinShowPointer, WinLoadPointer / WinDestroyPointer, and the RT_POINTER
// resource format.
//
// From IBM's PM Reference (EDM2 pages of the same names):
//
// * WinQuerySysPointer(hwndDesktop, iptr, fCopy): "TRUE: Create a copy of
//   the default system pointer and return its handle" (to be destroyed with
//   WinDestroyPointer); "FALSE: Return the handle of the current system
//   pointer". Errors PMERR_INVALID_HWND, PMERR_PARAMETER_OUT_OF_RANGE.
// * WinSetPointer(hwndDesktop, hptrNew): NULLHANDLE = "Remove pointer from
//   the screen". Errors PMERR_INVALID_HWND, PMERR_INVALID_HPTR.
// * WinQueryPointer(hwndDesktop): the pointer handle; NULLHANDLE on error.
// * WinShowPointer(hwndDesktop, fShow): TRUE decrements the pointer display
//   level ("not decremented to a negative value"), FALSE increments it; the
//   pointer is visible at level zero. "If a pointing device exists, the
//   initial setting of the pointer display level is zero". SV_POINTERLEVEL
//   reports the level.
// * WinLoadPointer(hwndDesktop, hmod, idPointer): "A new copy of the
//   pointer is created each time this function is called"; NULLHANDLE and
//   PMERR_RESOURCE_NOT_FOUND when the resource is missing.
// * WinDestroyPointer(hptr): "A pointer can only be destroyed by the thread
//   that created it"; "The system pointers and icons must not be
//   destroyed"; PMERR_INVALID_HPTR.
// * WM_MOUSEMOVE: "The default window procedure sets the pointer shape
//   using the WinSetPointer function" — the arrow, per the PM Guide ("If
//   you want the standard arrow pointer, pass this message on to
//   WinDefWindowProc").
//
// The pointer / icon format (OS/2 Warp 4 Toolkit <pmgpi.h>; Toolkit
// "Bitmap File Format"; PM Guide "Mouse Pointers and Icons"):
//
// * BITMAPFILEHEADER(2): USHORT usType ("PT" pointer, "IC" icon, "CP" colour
//   pointer, "CI" colour icon), ULONG cbSize, SHORT xHotspot, yHotspot,
//   ULONG offBits (from the start of the file), then a BITMAPINFOHEADER(2)
//   and its colour table.
// * The 1-bit bitmap is twice as high as the image: "The first bitmap
//   definition is the XOR mask … The second is the AND mask" — rows are
//   bottom-up, so the lower half is the XOR mask and the upper half the AND
//   mask. AND 0 / XOR 0 black, 0 / 1 white, 1 / 0 transparent (the
//   screen), 1 / 1 inverted screen.
// * Colour pointers / icons: a second BITMAPFILEHEADER(2) right after the
//   first's colour table describes the colour bitmap (same cx, real cy);
//   where AND is 0 the colour pel is shown.
// * A bitmap array ("BA"): BITMAPARRAYFILEHEADER(2) entries (usType, cbSize,
//   offNext — 0 for the last —, cxDisplay, cyDisplay) each followed by a
//   pointer's file header(s); "the preferred version is one that matches
//   the device size of the icon or pointer", else the first,
//   device-independent one.
//
// Host side: the effective pointer is sent to the GUI thread
// (`GUIMessage::SetPointer`), which shows it as the SDL cursor
// (`gui::pointer`). Inverted-screen pels cannot be shown by a colour
// cursor and are drawn black (what SDL shows for them where inversion is
// unsupported).

use std::collections::HashMap;
use std::sync::Arc;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::ApiResult;
use crate::gui::pointer::{PointerImage, PointerShape, SystemPointer};
use crate::gui::GUIMessage;

// The RT_POINTER decoder lives in pointer_codec.rs (pure, fuzzed).
pub use super::pointer_codec::decode_pointer_resource;

/// The icon library's pictures `WinLoadFileIcon` gives a folder, a
/// program and a data file without icons of their own (the Workplace
/// classes' names, ADR-0164; Warpine's own choice, unverified).
const FOLDER_ICON: &str = "folder";
const PROGRAM_ICON: &str = "application-x-executable";
const DATA_FILE_ICON: &str = "text-x-generic";

/// `EAT_ICON` (`<bsedos.h>`): an extended attribute holding an icon file.
pub const EAT_ICON: u32 = 0xFFF9;
/// The largest `.ICO` file `WinLoadFileIcon` reads (Warpine's own bound).
const MAX_FILE_ICON_BYTES: usize = 1 << 20;
/// `ICONINFO`: `cb`, `fFormat`, `pszFileName`, `hmod`, `resid`,
/// `cbIconData`, `pIconData`.
const ICONINFO_SIZE: usize = 28;
/// `ICONINFO.fFormat`'s values (the PM Reference's names, Open Watcom's
/// values).
pub const ICON_FILE: u32 = 1;
pub const ICON_RESOURCE: u32 = 2;
pub const ICON_DATA: u32 = 3;
pub const ICON_CLEAR: u32 = 4;
/// The most icon bytes an `.ICON` EA holds: an EA's value is at most
/// 65535 bytes, the type and length words before the data.
const MAX_ICON_EA_DATA: usize = 65535 - 4;

/// A file's own icon (round seven K7; `WinSetFileIcon`, REXXUTIL's
/// `SysSetIcon`): `Some` the bytes of an icon or pointer file, which must
/// decode as `WinLoadFileIcon` reads them, written as its `.ICON` EA
/// (`EAT_ICON`); `None` the EA removed. Through the drives, as the guest
/// may change them (`check_guest_change_at`). An OS/2 error:
/// `ERROR_INVALID_DATA` for bytes that are no icon or too many.
pub(crate) fn set_file_icon(shared: &super::SharedState, name: &str, icon: Option<&[u8]>) -> Result<(), u32> {
    if let Some(data) = icon && (data.len() > MAX_ICON_EA_DATA || pointer_from_resource(data).is_none()) {
        return Err(ERROR_INVALID_DATA);
    }
    // No name is no file: it would resolve to the current directory
    // (code review 2026-12-16).
    if name.trim().is_empty() { return Err(ERROR_INVALID_NAME); }
    // Checked under the drive lock, written after it (round eight R1).
    let plan = {
        let dm = shared.drive_mgr.lock_or_recover();
        let (drive, rel) = dm.resolve_path(name).map_err(|e| e.0)?;
        dm.ea_plan(drive, &rel).map_err(|e| e.0)?
    };
    plan.query_path_info(1).map_err(|e| e.0)?;
    let value = match icon {
        Some(data) => {
            let mut v = Vec::with_capacity(data.len() + 4);
            v.extend_from_slice(&(EAT_ICON as u16).to_le_bytes());
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        }
        // An empty value removes the EA.
        None => Vec::new(),
    };
    plan.set_ea(&super::vfs::EaEntry { name: ".ICON".to_string(), value, flags: 0 }).map_err(|e| e.0)
}
/// The largest program `WinLoadFileIcon` reads for its icon (Warpine's
/// own bound).
const MAX_PROGRAM_ICON_SOURCE: usize = 16 << 20;
/// `WrpLoadModuleIcon`'s `idIcon` asking for a module's first icon
/// resource (resource ids count from 1).
const FIRST_ICON_RESOURCE: u16 = 0;
/// The longest module path `WrpLoadModuleIcon` takes (`CCHMAXPATH`).
const MAX_MODULE_PATH: usize = 260;

/// Whether file `name` is a program by its extension (`.EXE`, `.COM`,
/// `.CMD`, `.BAT`).
fn is_program_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [".EXE", ".COM", ".CMD", ".BAT"].iter().any(|e| upper.ends_with(e))
}

/// An RT_POINTER resource as the picture to show, carrying its bitmap
/// array's larger entry for the session's scale (`hi`, HiDPI step 5), and
/// the array's mini entry; `None` when it is no pointer.
pub fn pointer_from_resource(res: &[u8]) -> Option<(PointerImage, Option<PointerImage>)> {
    let set = super::pointer_codec::decode_pointer_set(res)?;
    let mut image = set.image;
    image.hi = larger_render(image.width, &set.larger, crate::gui::scale::active_dp());
    Some((image, set.mini))
}

/// Of `larger` (a picture's larger entries, smallest first), the one to
/// draw a `width`-pel picture from at scale `dp`: the smallest at least
/// `width · dp` wide, else the largest; none at scale 1.
pub fn larger_render(width: u32, larger: &[PointerImage], dp: f32) -> Option<Arc<crate::gui::surface::HostImage>> {
    if (dp - 1.0).abs() < 1e-3 { return None; }
    let want = (width as f32 * dp).round() as u32;
    let pick = larger.iter().find(|l| l.width >= want).or(larger.last())?;
    Some(Arc::new(crate::gui::surface::HostImage {
        w: pick.width, h: pick.height, argb: crate::gui::assets::rgba_to_argb(&pick.rgba),
    }))
}

/// The system pointer a built-in control shows over itself: the I-beam
/// over text it edits (entry fields, MLEs), else the arrow; `None` for a
/// window that is not a control (frames, menus, title bars, clients).
pub fn control_sptr(class: &str) -> Option<u32> {
    use super::{pm_combo, pm_container, pm_controls, pm_notebook, pm_scrollbar, pm_slider, pm_spin, pm_valueset};
    match class {
        pm_controls::CLASS_ENTRYFIELD | pm_controls::CLASS_MLE => Some(SPTR_TEXT),
        pm_controls::CLASS_LISTBOX | pm_combo::CLASS_COMBOBOX | pm_scrollbar::CLASS_SCROLLBAR
        | pm_slider::CLASS_SLIDER | pm_spin::CLASS_SPINBUTTON | pm_valueset::CLASS_VALUESET
        | super::pm_circslider::CLASS_CIRCSLIDER
        | pm_notebook::CLASS_NOTEBOOK | pm_container::CLASS_CONTAINER | "WC_BUTTON" | "WC_STATIC" => Some(SPTR_ARROW),
        _ => None,
    }
}

/// The most pointers a process creates and holds (Warpine's bound).
pub const MAX_CREATED_POINTERS: usize = 16384;

/// The most parents walked from a window up to its frame.
const MAX_PARENT_WALK: usize = 64;

/// The sizing pointer over point `(x, y)` of a frame `cx` × `cy` with
/// frame flags `fcf`: the arrow along the edge or corner a drag there would
/// size (the renderer's own hit test), `None` off a sizing border.
pub fn sizing_sptr(fcf: u32, (cx, cy): (i32, i32), (x, y): (i32, i32)) -> Option<u32> {
    use crate::gui::sdl_renderer::{resize_hit_test, ResizeEdge::*};
    Some(match resize_hit_test(0, 0, cx, cy, fcf, x, y)? {
        N | S => SPTR_SIZENS,
        E | W => SPTR_SIZEWE,
        NE | SW => SPTR_SIZENESW,
        NW | SE => SPTR_SIZENWSE,
    })
}

/// The host shape of system pointer `sptr`.
pub fn system_shape(sptr: u32) -> PointerShape {
    let sys = match sptr {
        SPTR_TEXT => SystemPointer::Text,
        SPTR_WAIT => SystemPointer::Wait,
        SPTR_SIZE | SPTR_MOVE => SystemPointer::Move,
        SPTR_SIZENWSE => SystemPointer::SizeNwse,
        SPTR_SIZENESW => SystemPointer::SizeNesw,
        SPTR_SIZEWE => SystemPointer::SizeWe,
        SPTR_SIZENS => SystemPointer::SizeNs,
        SPTR_ILLEGAL => SystemPointer::Illegal,
        // The icons with a picture; the arrow, and what Warpine has no
        // picture of (the pen's pointers).
        _ => match icon_image(sptr) {
            Some(img) => return PointerShape::Image(Arc::new(img)),
            None => SystemPointer::Arrow,
        },
    };
    PointerShape::System(sys)
}

/// A system icon of the assets pack (`SPTR_ICON*`, and the object icons
/// `SPTR_FILE`, `SPTR_FOLDER`, `SPTR_PROGRAM` …) as a pointer image, hot
/// spot in the middle.
pub(super) fn icon_image(sptr: u32) -> Option<PointerImage> {
    let n = super::pm_msgbox::MSGBOX_ICON_SIZE as u32;
    let pels = super::pm_msgbox::icon_pels(sptr)?;
    let rgba = pels.iter().flat_map(|p| match p {
        Some(c) => [(c >> 16) as u8, (c >> 8) as u8, *c as u8, 0xFF],
        None => [0; 4],
    }).collect();
    // With its 64-pel render for a display scale (HiDPI step 5).
    Some(PointerImage { width: n, height: n, hot_x: n as i32 / 2, hot_y: n as i32 / 2, rgba,
                        hi: crate::gui::assets::icon_host_image(sptr) })
}

/// Whether `iptr` is a system pointer index of `<pmwin.h>`.
pub fn valid_sptr(iptr: u32) -> bool {
    (SPTR_ARROW..=SPTR_ICONWARNING).contains(&iptr) || (SPTR_ILLEGAL..=SPTR_CPTR).contains(&iptr)
}

/// A pointer made by WinLoadPointer or copied by WinQuerySysPointer.
#[derive(Debug)]
struct Created {
    shape: PointerShape,
    /// Thread that created it: only it may destroy it.
    owner: u32,
    /// Made as an icon, not as a pointer (`POINTERINFO.fPointer`).
    icon: bool,
}

/// The process's pointers and the one PM shows.
///
/// Lock order: taken before the window manager (whose GUI sender passes the
/// shape on), never while holding it.
#[derive(Debug)]
pub struct PointerManager {
    created: HashMap<u32, Created>,
    /// The bitmaps `WinQueryPointerInfo` gave out for a pointer: its masks,
    /// its colours, and the mini icon's.
    bitmaps: HashMap<u32, [u32; 4]>,
    /// Such bitmaps of pointers that are gone, to be deleted.
    orphans: Vec<u32>,
    /// The mini icons of pointers that have one (a bitmap array's mini
    /// entry, or `WinCreatePointerIndirect`'s mini bitmaps): what
    /// `WinDrawPointer`'s `DP_MINI` draws.
    minis: HashMap<u32, Arc<PointerImage>>,
    next: u32,
    /// The pointer set by WinSetPointer (0 = none).
    current: u32,
    /// The pointer display level (WinShowPointer); visible at 0.
    level: u32,
    /// The handle the host cursor shows (`None` = hidden).
    shown: Option<u32>,
}

impl Default for PointerManager {
    fn default() -> Self {
        let arrow = SYS_HPOINTER_BASE + SPTR_ARROW;
        PointerManager { created: HashMap::new(), bitmaps: HashMap::new(), orphans: Vec::new(), minis: HashMap::new(), next: FIRST_CREATED_HPOINTER,
                         current: arrow, level: 0, shown: Some(arrow) }
    }
}

/// The owner of a created pointer whose thread ended: no thread's id
/// (owners are vCPU ids, and the main thread's is 0, so 0 made its
/// pointers any thread's to destroy; code review 2026-12-12).
pub(super) const PROCESS_OWNER: u32 = u32::MAX;

impl PointerManager {
    /// The handle of system pointer `sptr` (shared, never destroyed).
    pub fn system_handle(sptr: u32) -> u32 { SYS_HPOINTER_BASE + sptr }

    /// The shape of `hptr` for a control that draws it, if it is a pointer.
    pub fn shape(&self, hptr: u32) -> Option<PointerShape> {
        // The controls draw those icons themselves, with soft edges.
        let own = hptr.checked_sub(SYS_HPOINTER_BASE).is_some_and(|s| icon_image(s).is_some())
            && !(SPTR_ICONINFORMATION..=SPTR_ICONWARNING).contains(&hptr.wrapping_sub(SYS_HPOINTER_BASE))
            && !self.created.contains_key(&hptr);
        if own { Some(PointerShape::System(SystemPointer::Arrow)) } else { self.drawn_shape(hptr) }
    }

    /// The shape of `hptr` as it is shown, drawn and queried: a system
    /// icon's is its picture.
    pub fn drawn_shape(&self, hptr: u32) -> Option<PointerShape> {
        if let Some(c) = self.created.get(&hptr) {
            return Some(c.shape.clone());
        }
        let sptr = hptr.checked_sub(SYS_HPOINTER_BASE)?;
        valid_sptr(sptr).then(|| system_shape(sptr))
    }

    /// Register a new pointer of `shape` made by thread `owner`; `None`
    /// when the process holds `MAX_CREATED_POINTERS` already. Handles
    /// count up from `FIRST_CREATED_HPOINTER`, wrap, and skip the ones in
    /// use (code review 2026-12-04: the count was unbounded and the handle
    /// overflowed).
    pub fn create(&mut self, shape: PointerShape, owner: u32) -> Option<u32> {
        if self.created.len() >= MAX_CREATED_POINTERS { return None; }
        let created = &self.created;
        let h = super::pm_types::next_free_handle(&mut self.next, FIRST_CREATED_HPOINTER, |h| created.contains_key(&h));
        self.created.insert(h, Created { shape, owner, icon: false });
        Some(h)
    }

    /// [`Self::create`], with the mini icon `mini` when there is one.
    pub fn create_with_mini(&mut self, shape: PointerShape, mini: Option<PointerImage>, owner: u32) -> Option<u32> {
        let h = self.create(shape, owner)?;
        if let Some(mini) = mini { self.set_mini(h, mini); }
        Some(h)
    }

    /// Thread `tid` ended: its pointers are the process's, for any thread
    /// to destroy (ADR-0191 addendum; they could never be destroyed).
    pub fn forget_thread(&mut self, tid: u32) {
        for c in self.created.values_mut().filter(|c| c.owner == tid) { c.owner = PROCESS_OWNER; }
    }

    /// Destroy `hptr` for thread `tid`: only a created pointer, by its own
    /// thread, or by any once that thread ended. The current pointer
    /// becomes the arrow.
    pub fn destroy(&mut self, hptr: u32, tid: u32) -> bool {
        if self.created.get(&hptr).is_none_or(|c| c.owner != tid && c.owner != PROCESS_OWNER) { return false; }
        self.created.remove(&hptr);
        self.orphans.extend(self.bitmaps.remove(&hptr).into_iter().flatten().filter(|&b| b != 0));
        self.minis.remove(&hptr);
        if self.current == hptr {
            self.current = Self::system_handle(SPTR_ARROW);
        }
        true
    }

    /// Created pointer `hptr` is an icon.
    pub fn mark_icon(&mut self, hptr: u32) {
        if let Some(c) = self.created.get_mut(&hptr) { c.icon = true; }
    }

    /// Whether `hptr` is an icon: marked as one, or the system's.
    pub fn is_icon(&self, hptr: u32) -> bool {
        match self.created.get(&hptr) {
            Some(c) => c.icon,
            None => hptr.checked_sub(SYS_HPOINTER_BASE).is_some_and(|s| icon_image(s).is_some()),
        }
    }

    /// The bitmaps given out for pointer `hptr`.
    pub fn bitmaps(&self, hptr: u32) -> Option<[u32; 4]> { self.bitmaps.get(&hptr).copied() }

    pub fn set_bitmaps(&mut self, hptr: u32, bitmaps: [u32; 4]) { self.bitmaps.insert(hptr, bitmaps); }

    /// The bitmaps of the pointers destroyed since the last call.
    pub fn take_orphans(&mut self) -> Vec<u32> { std::mem::take(&mut self.orphans) }

    /// Record the mini icon of created pointer `hptr`.
    pub fn set_mini(&mut self, hptr: u32, mini: PointerImage) {
        if self.created.contains_key(&hptr) { self.minis.insert(hptr, Arc::new(mini)); }
    }

    /// The mini icon of `hptr`, if it has one.
    pub fn mini(&self, hptr: u32) -> Option<Arc<PointerImage>> { self.minis.get(&hptr).cloned() }

    /// WinSetPointer: `hptr` (0 hides the pointer); false for no pointer.
    pub fn set(&mut self, hptr: u32) -> bool {
        if hptr != 0 && self.shape(hptr).is_none() { return false; }
        self.current = hptr;
        true
    }

    pub fn current(&self) -> u32 { self.current }

    pub fn level(&self) -> u32 { self.level }

    /// WinShowPointer: TRUE lowers the display level (not below 0), FALSE
    /// raises it.
    pub fn show(&mut self, show: bool) {
        self.level = if show { self.level.saturating_sub(1) } else { self.level.saturating_add(1) };
    }

    /// The handle the host cursor should show (`None` = hidden).
    fn visible(&self) -> Option<u32> {
        (self.level == 0 && self.current != 0).then_some(self.current)
    }

    /// The host cursor's new shape, if it changed since the last call
    /// (`Some(None)` = hide it).
    pub fn take_update(&mut self) -> Option<Option<PointerShape>> {
        let visible = self.visible();
        if visible == self.shown { return None; }
        self.shown = visible;
        Some(visible.and_then(|h| self.drawn_shape(h)))
    }
}

/// The system values about the pointer: its size, display level, and
/// that a mouse is present.
pub fn pointer_sys_value(mgr: &PointerManager, index: i32) -> Option<i32> {
    match index {
        SV_CXPOINTER | SV_CYPOINTER => Some(POINTER_SIZE as i32),
        SV_POINTERLEVEL => Some(mgr.level() as i32),
        SV_MOUSEPRESENT => Some(1),
        _ => None,
    }
}

impl super::Loader {
    /// Pass a change of the shown pointer on to the GUI thread. Sent while
    /// the pointer lock is held, so updates arrive in order.
    fn update_host_pointer(&self, mgr: &mut PointerManager) {
        let Some(shape) = mgr.take_update() else { return };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // A lazy drag keeps its own pointer while it runs (ADR-0045
        // addendum).
        let shape = if shape.is_some() && wm.drag.lazy.is_some() {
            // Shown again when the drag ends (pm_lazydrag.rs).
            wm.drag.lazy_restore = shape;
            Some(super::pm_lazydrag::lazy_pointer())
        } else { shape };
        if let Some(tx) = &wm.gui_tx {
            let _ = tx.send(GUIMessage::SetPointer(shape));
        }
    }

    /// Whether `hwnd` may name the desktop in a pointer call. NULLHANDLE is
    /// accepted too (unverified: programs pass it).
    fn pointer_desktop_ok(&self, tid: u32, hwnd: u32) -> bool {
        // check only: the argument only names the desktop; no window of it is used.
        self.pm_check_hwnd(tid, hwnd, true)
    }

    /// WinQuerySysPointer(hwndDesktop, iptr, fCopy).
    pub(super) fn win_query_sys_pointer(&self, tid: u32, hwnd: u32, iptr: u32, copy: bool) -> ApiResult {
        if !self.pointer_desktop_ok(tid, hwnd) { return ApiResult::Normal(0); }
        if !valid_sptr(iptr) { return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE); }
        let h = PointerManager::system_handle(iptr);
        if !copy { return ApiResult::Normal(h); }
        let h = {
            let mut mgr = self.shared.pointers.lock_or_recover();
            let icon = mgr.is_icon(PointerManager::system_handle(iptr));
            let h = mgr.create(system_shape(iptr), tid);
            if let Some(h) = h && icon { mgr.mark_icon(h); }
            h
        };
        match h {
            Some(h) => ApiResult::Normal(h),
            None => self.pm_fail(tid, PMERR_HEAP_OUT_OF_MEMORY),
        }
    }

    /// WinSetPointer(hwndDesktop, hptrNew).
    pub(super) fn win_set_pointer(&self, tid: u32, hwnd: u32, hptr: u32) -> ApiResult {
        if !self.pointer_desktop_ok(tid, hwnd) { return ApiResult::Normal(0); }
        let mut mgr = self.shared.pointers.lock_or_recover();
        if !mgr.set(hptr) {
            drop(mgr);
            return self.pm_fail(tid, PMERR_INVALID_HPTR);
        }
        self.update_host_pointer(&mut mgr);
        ApiResult::Normal(1)
    }

    /// WinQueryPointer(hwndDesktop).
    pub(super) fn win_query_pointer(&self, tid: u32, hwnd: u32) -> ApiResult {
        if !self.pointer_desktop_ok(tid, hwnd) { return ApiResult::Normal(0); }
        ApiResult::Normal(self.shared.pointers.lock_or_recover().current())
    }

    /// WinShowPointer(hwndDesktop, fShow).
    pub(super) fn win_show_pointer(&self, tid: u32, hwnd: u32, show: bool) -> ApiResult {
        if !self.pointer_desktop_ok(tid, hwnd) { return ApiResult::Normal(0); }
        let mut mgr = self.shared.pointers.lock_or_recover();
        mgr.show(show);
        self.update_host_pointer(&mut mgr);
        ApiResult::Normal(1)
    }

    /// WinLoadPointer(hwndDesktop, hmod, idPointer): a new pointer from the
    /// RT_POINTER resource of module `hmod` (0 = the executable).
    pub(super) fn win_load_pointer(&self, tid: u32, hwnd: u32, hmod: u32, id: u32) -> ApiResult {
        if !self.pointer_desktop_ok(tid, hwnd) { return ApiResult::Normal(0); }
        let Ok(id) = u16::try_from(id) else { return self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND) };
        match self.load_named_pointer(tid, hmod, id) {
            Ok(h) => ApiResult::Normal(h),
            Err(e) => self.pm_fail(tid, e),
        }
    }

    /// A new pointer of thread `tid` from the `RT_POINTER` resource `id` of
    /// module `hmod`, or the error of it.
    pub(super) fn load_named_pointer(&self, tid: u32, hmod: u32, id: u16) -> Result<u32, u32> {
        let res = self.shared.resource_mgr.lock_or_recover().find(hmod, crate::lx::header::RT_POINTER, id);
        let bytes = res.and_then(|(addr, size)| self.guest_read_bytes(addr, size as usize));
        let icon = bytes.as_deref().is_some_and(super::pointer_codec::is_icon_resource);
        let decoded = bytes.and_then(|bytes| pointer_from_resource(&bytes));
        // A resource that is not a pointer counts as missing (unverified).
        let (image, mini) = decoded.ok_or(PMERR_RESOURCE_NOT_FOUND)?;
        let mut mgr = self.shared.pointers.lock_or_recover();
        let h = mgr.create_with_mini(PointerShape::Image(Arc::new(image)), mini, tid).ok_or(PMERR_HEAP_OUT_OF_MEMORY)?;
        if icon { mgr.mark_icon(h); }
        Ok(h)
    }

    /// `WinLoadFileIcon(PSZ pszFileName, BOOL fPrivate)` (PMWP.209) -> HPOINTER:
    /// the icon of file `psz`, looked for in the PM Reference's order as far
    /// as Warpine has them: its `.ICON` extended attribute, the `.ICO` file
    /// of the same name in its folder (an `.ICO` file's own), a program's
    /// own icon (its first `RT_POINTER` resource), then the system's folder,
    /// program or data file icon. A file inside a `.WAP` is read through
    /// the package's file (ADR-0170 addendum 2026-12-13). A new pointer
    /// either way (`fPrivate` asks for a private copy; Warpine's are all
    /// private, unverified), freed by `WinFreeFileIcon`. NULLHANDLE with
    /// `PMERR_RESOURCE_NOT_FOUND` for a file that is not there.
    pub(super) fn win_load_file_icon(&self, tid: u32, psz: u32, _private: u32) -> ApiResult {
        let name = self.read_guest_string(psz);
        // A file inside a `.WAP`: the package read with the lock let go.
        super::vfs::ready_package(&self.shared.drive_mgr, &name);
        let status = self.shared.drive_mgr.lock_or_recover().query_path_info(&name, 1);
        let Ok(status) = status else { return self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND) };
        let image = self.file_icon_ea(&name)
            .or_else(|| self.same_name_ico(&name))
            .or_else(|| self.program_icon(&name));
        // Else the system's icon of its kind: the icon library's picture
        // (as the Workplace classes show them, ADR-0164), else the pointer.
        let (library, sptr) = if status.attributes.contains(super::vfs::FileAttribute::DIRECTORY) {
            (FOLDER_ICON, SPTR_FOLDER)
        } else if is_program_name(&name) {
            (PROGRAM_ICON, SPTR_PROGRAM)
        } else {
            (DATA_FILE_ICON, SPTR_FILE)
        };
        let (shape, mini) = match image {
            Some((image, mini)) => (PointerShape::Image(Arc::new(image)), mini),
            None => (crate::gui::icon_library::icon(library, POINTER_SIZE)
                .map(|i| PointerShape::Image(Arc::new(crate::gui::icon_library::pointer_image(library, i))))
                .unwrap_or_else(|| system_shape(sptr)), None),
        };
        self.new_icon(tid, shape, mini)
    }

    /// A new icon for thread `tid`, 0 when there is no room.
    fn new_icon(&self, tid: u32, shape: PointerShape, mini: Option<PointerImage>) -> ApiResult {
        let mut mgr = self.shared.pointers.lock_or_recover();
        let h = mgr.create_with_mini(shape, mini, tid);
        if let Some(h) = h { mgr.mark_icon(h); }
        drop(mgr);
        match h {
            Some(h) => ApiResult::Normal(h),
            None => self.pm_fail(tid, PMERR_HEAP_OUT_OF_MEMORY),
        }
    }

    /// WinSetFileIcon(pszFileName, pIcnInfo) -> BOOL (round seven K7): the
    /// file's own icon, its `.ICON` EA, from the `ICONINFO` (the PM
    /// Reference's; Open Watcom's layout): an icon or pointer file
    /// (`ICON_FILE`, read through the drives), the bytes given
    /// (`ICON_DATA`), or none (`ICON_CLEAR`, the EA removed). FALSE with
    /// `PMERR_INVALID_PARAMETERS` for a short structure, `ICON_RESOURCE`
    /// (TODO(unverified): not built) or another format, data that is not an
    /// icon (it must decode as `WinLoadFileIcon` reads it) or more than an
    /// EA holds; `PMERR_RESOURCE_NOT_FOUND` when the file or the icon file
    /// is not there or cannot be changed.
    pub(super) fn win_set_file_icon(&self, tid: u32, psz: u32, p_info: u32) -> ApiResult {
        let bad = |l: &Self| l.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        let Some(info) = self.guest_read_bytes(p_info, ICONINFO_SIZE) else { return bad(self) };
        let word = |i: usize| u32::from_le_bytes(info[i * 4..i * 4 + 4].try_into().unwrap_or_default());
        if (word(0) as usize) < ICONINFO_SIZE { return bad(self); }
        let name = self.read_guest_string(psz);
        let icon = match word(1) {
            ICON_FILE => {
                let file = self.read_guest_string(word(2));
                match super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, &file, MAX_FILE_ICON_BYTES) {
                    Ok(bytes) => Some(bytes),
                    Err(_) => return self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND),
                }
            }
            ICON_DATA => {
                let len = word(5) as usize;
                if len == 0 || len > MAX_ICON_EA_DATA { return bad(self); }
                let Some(bytes) = self.guest_read_bytes(word(6), len) else { return bad(self) };
                Some(bytes)
            }
            ICON_CLEAR => None,
            _ => return bad(self),
        };
        match set_file_icon(&self.shared, &name, icon.as_deref()) {
            Ok(()) => ApiResult::Normal(1),
            Err(e) if e == ERROR_INVALID_DATA => bad(self),
            Err(_) => self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND),
        }
    }

    /// `WrpLoadModuleIcon(PCSZ pszModule, ULONG idIcon)` (WARPINE.40,
    /// round six; the Workplace Shell's `ICONRESOURCE=id,module`): icon
    /// resource `idIcon` of module `pszModule` as a new pointer, read from
    /// the module's file without loading it (no code of it runs: the
    /// unconfined Shell reads packages' modules too). A plain module name
    /// is searched for as `DosLoadModule` searches (`find_dll_path`); a
    /// path is read through the drives, inside a `.WAP` too (ADR-0170
    /// addendum). `idIcon` 0 asks for the module's first icon resource,
    /// the one a program file shows (the Workplace classes' program
    /// objects and program files, 2026-12-14; resource ids count from 1).
    /// NULLHANDLE with `PMERR_RESOURCE_NOT_FOUND` for a module or resource
    /// that is not there (a built-in module has no file); freed by
    /// `WinDestroyPointer`.
    pub(crate) fn wrp_load_module_icon(&self, tid: u32, psz: u32, id: u32) -> ApiResult {
        let name = self.read_guest_string(psz);
        let image = u16::try_from(id).ok().and_then(|id| self.module_icon(&name, id));
        let Some((image, mini)) = image else { return self.pm_fail(tid, PMERR_RESOURCE_NOT_FOUND) };
        self.new_icon(tid, PointerShape::Image(Arc::new(image)), mini)
    }

    /// Icon resource `id` of module `name`, its first for 0 (see
    /// [`Self::wrp_load_module_icon`]).
    fn module_icon(&self, name: &str, id: u16) -> Option<(PointerImage, Option<PointerImage>)> {
        use std::io::Read;
        let bytes = if super::lx_loader::is_plain_module_name(name) {
            let file = self.find_dll_path(name)?;
            let mut data = Vec::new();
            file.open(&self.shared).ok()?.take(MAX_PROGRAM_ICON_SOURCE as u64 + 1).read_to_end(&mut data).ok()?;
            if data.len() > MAX_PROGRAM_ICON_SOURCE { return None; }
            data
        } else {
            if name.len() > MAX_MODULE_PATH || name.chars().any(char::is_control) { return None; }
            // A module inside a `.WAP`: the package read with the lock let go.
            super::vfs::ready_package(&self.shared.drive_mgr, name);
            super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, name, MAX_PROGRAM_ICON_SOURCE).ok()?
        };
        let lx = crate::lx::LxFile::parse_any(std::io::Cursor::new(&bytes)).ok()?;
        let res = if id == FIRST_ICON_RESOURCE {
            lx.first_resource(crate::lx::header::RT_POINTER)?
        } else {
            lx.resource(crate::lx::header::RT_POINTER, id)?
        };
        pointer_from_resource(&lx.resource_bytes(&bytes, res)?)
    }

    /// `WinFreeFileIcon(HPOINTER hptr)` (PMWP.216) -> BOOL: a pointer
    /// `WinLoadFileIcon` gave, freed as `WinDestroyPointer` frees it.
    pub(super) fn win_free_file_icon(&self, tid: u32, hptr: u32) -> ApiResult {
        self.win_destroy_pointer(tid, hptr)
    }

    /// File `name`'s `.ICON` extended attribute (`EAT_ICON`, its length,
    /// an icon file's bytes) as a picture.
    fn file_icon_ea(&self, name: &str) -> Option<(PointerImage, Option<PointerImage>)> {
        let ea = {
            let dm = self.shared.drive_mgr.lock_or_recover();
            let (drive, rel) = dm.resolve_path(name).ok()?;
            dm.backend(drive).ok()?.get_ea(&rel, ".ICON").ok()?
        };
        let v = &ea.value;
        let kind = u16::from_le_bytes([*v.first()?, *v.get(1)?]);
        let len = u16::from_le_bytes([*v.get(2)?, *v.get(3)?]) as usize;
        if u32::from(kind) != EAT_ICON { return None; }
        pointer_from_resource(v.get(4..4usize.checked_add(len)?)?)
    }

    /// `WinStartApp`'s `pszIcon` (`name`, in the thread's codepage): the
    /// `.ICO` file it names as a new pointer of thread `tid`, for the
    /// started program's first frame (round seven P6); `None` when it
    /// cannot be read as an icon.
    pub(super) fn start_icon(&self, tid: u32, name: &[u8]) -> Option<u32> {
        let name = super::codepage::cp_decode(name, self.thread_codepage(tid));
        let bytes = super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, &name, MAX_FILE_ICON_BYTES).ok()?;
        let (image, mini) = pointer_from_resource(&bytes)?;
        self.shared.pointers.lock_or_recover().create_with_mini(PointerShape::Image(Arc::new(image)), mini, tid)
    }

    /// The `.ICO` file of the same name as `name` in its folder (`name`
    /// itself for an `.ICO` file) as a picture.
    fn same_name_ico(&self, name: &str) -> Option<(PointerImage, Option<PointerImage>)> {
        let stem_end = name.rfind('.').filter(|&d| !name[d..].contains(['\\', '/'])).unwrap_or(name.len());
        let ico = format!("{}.ICO", &name[..stem_end]);
        let bytes = super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, &ico, MAX_FILE_ICON_BYTES).ok()?;
        pointer_from_resource(&bytes)
    }

    /// A program's own icon: its first `RT_POINTER` resource.
    fn program_icon(&self, name: &str) -> Option<(PointerImage, Option<PointerImage>)> {
        if !is_program_name(name) { return None; }
        let bytes = super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, name, MAX_PROGRAM_ICON_SOURCE).ok()?;
        let lx = crate::lx::LxFile::parse_any(std::io::Cursor::new(&bytes)).ok()?;
        let res = lx.first_resource(crate::lx::header::RT_POINTER)?;
        pointer_from_resource(&lx.resource_bytes(&bytes, res)?)
    }

    /// WinDestroyPointer(hptr).
    pub(super) fn win_destroy_pointer(&self, tid: u32, hptr: u32) -> ApiResult {
        let mut mgr = self.shared.pointers.lock_or_recover();
        if !mgr.destroy(hptr, tid) {
            drop(mgr);
            return self.pm_fail(tid, PMERR_INVALID_HPTR);
        }
        self.update_host_pointer(&mut mgr);
        let orphans = mgr.take_orphans();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        for hbm in orphans { wm.delete_bitmap(hbm); }
        ApiResult::Normal(1)
    }

    /// WM_MOUSEMOVE on built-in control `hwnd` of class `class`: show the
    /// control's pointer ([`control_sptr`]) and ask its owner with
    /// `WM_CONTROLPOINTER` whether it wants another (pm_owner.rs). No-op for
    /// windows that are not controls.
    pub(super) fn control_mouse_pointer(&self, hwnd: u32, class: &str) {
        let Some(sptr) = self.container_pointer(hwnd).or_else(|| control_sptr(class)) else { return };
        let hptr = PointerManager::system_handle(sptr);
        {
            let mut mgr = self.shared.pointers.lock_or_recover();
            if mgr.current() != hptr && mgr.set(hptr) {
                self.update_host_pointer(&mut mgr);
            }
        }
        self.shared.window_mgr.lock_or_recover().queue_owner_call(super::pm_owner::OwnerCall {
            control: hwnd, kind: super::pm_owner::OwnerCallKind::ControlPointer { hptr },
        });
    }

    /// The owner answered `WM_CONTROLPOINTER` for pointer `asked` with
    /// `answer`: show it, unless it is no pointer Warpine knows.
    pub(super) fn control_pointer_answered(&self, asked: u32, answer: u32) {
        if answer == asked || answer == 0 {
            return;
        }
        let mut mgr = self.shared.pointers.lock_or_recover();
        if mgr.set(answer) {
            self.update_host_pointer(&mut mgr);
        }
    }

    /// WinDefWindowProc's WM_MOUSEMOVE at `mp1` (relative to `hwnd`): the
    /// sizing arrow of the edge or corner over its frame's sizing border
    /// ([`sizing_sptr`]), else the arrow. A frame's mouse messages over its
    /// border reach its client, so the point is taken into the frame's
    /// coordinates (each window's place in its parent added up to the
    /// frame) and tested against the frame's flags and size, not the
    /// client's own, which have no border.
    pub(super) fn default_mouse_pointer(&self, hwnd: u32, mp1: u32) {
        let sptr = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let frame = wm.find_frame_for_hwnd(hwnd);
            let (mut x, mut y) = (mp1 as u16 as i16 as i32, (mp1 >> 16) as u16 as i16 as i32);
            let mut at = hwnd;
            for _ in 0..MAX_PARENT_WALK {
                if at == frame { break; }
                let Some(w) = wm.get_window(at) else { break };
                (x, y) = (x + w.x, y + w.y);
                at = w.parent;
            }
            wm.get_window(frame).filter(|_| at == frame && wm.is_frame(frame))
                .and_then(|f| sizing_sptr(f.frame_flags, (f.cx, f.cy), (x, y)))
        }.unwrap_or(SPTR_ARROW);
        let mut mgr = self.shared.pointers.lock_or_recover();
        if mgr.set(PointerManager::system_handle(sptr)) {
            self.update_host_pointer(&mut mgr);
        }
    }

    /// WinQuerySysValue for the pointer values ([`pointer_sys_value`]).
    pub(super) fn pointer_sys_value(&self, index: i32) -> Option<i32> {
        pointer_sys_value(&self.shared.pointers.lock_or_recover(), index)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use super::super::pointer_codec::*;
    use super::super::managers::EXE_RESOURCE_MODULE;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::Loader;
    use super::super::pm_msgbox::MSGBOX_ICON_SIZE;
    use crate::gui::{create_gui_channel, GUIReceiver};

    const ORD_WIN_DESTROY_POINTER: u32 = 727;
    const ORD_WIN_GET_LAST_ERROR: u32 = 753;
    const ORD_WIN_LOAD_POINTER: u32 = 780;
    const ORD_WIN_QUERY_POINTER: u32 = 821;
    const ORD_WIN_QUERY_SYS_POINTER: u32 = 828;
    const ORD_WIN_QUERY_SYS_VALUE: u32 = 829;
    const ORD_WIN_SET_POINTER: u32 = 866;
    const ORD_WIN_SHOW_POINTER: u32 = 881;
    const ORD_WIN_DEF_WINDOW_PROC: u32 = 911;
    /// Guest address of resources written by the tests.
    const RES: u32 = 0x0030_0000;

    /// ADR-0191 addendum: a pointer's thread ended, any thread of the
    /// process may destroy it (it could never be destroyed).
    #[test]
    fn an_ended_threads_pointer_is_the_processs() {
        let mut pm = PointerManager::default();
        let h = pm.create(PointerShape::System(SystemPointer::Arrow), 5).expect("a pointer");
        assert!(!pm.destroy(h, 6), "another thread's while it runs");
        pm.forget_thread(5);
        assert!(pm.destroy(h, 6), "the process's once it ended");
        // The main thread's (vCPU 0) are its own while it runs.
        let main = pm.create(PointerShape::System(SystemPointer::Arrow), 0).expect("a pointer");
        assert!(!pm.destroy(main, 6), "the main thread's, by another thread");
        assert!(pm.destroy(main, 0), "by the main thread");
    }

    fn call(l: &Loader, tid: u32, ordinal: u32, args: &[u32]) -> u32 {
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        for (i, &a) in args.iter().enumerate() {
            l.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
        match l.handle_pmwin_call(&mut vcpu, tid, ordinal) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {ordinal} returned {other:?}"),
        }
    }

    fn last_error(l: &Loader, tid: u32) -> u32 {
        call(l, tid, ORD_WIN_GET_LAST_ERROR, &[0]) & 0xFFFF
    }

    fn with_gui(l: &Loader) -> GUIReceiver {
        let (tx, rx) = create_gui_channel();
        l.shared.window_mgr.lock_or_recover().gui_tx = Some(tx);
        rx
    }

    fn pointer_messages(rx: &GUIReceiver) -> Vec<Option<PointerShape>> {
        rx.try_iter().filter_map(|m| match m {
            GUIMessage::SetPointer(s) => Some(s),
            _ => None,
        }).collect()
    }

    // ── A writer of the documented format ───────────────────────────────

    /// A BITMAPFILEHEADER of `ty` with a 12-byte BITMAPINFOHEADER.
    fn file_header(ty: u16, hot: (i16, i16), off_bits: u32, cx: u16, cy: u16, bits: u16) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend(ty.to_le_bytes());
        f.extend(26u32.to_le_bytes());
        f.extend(hot.0.to_le_bytes());
        f.extend(hot.1.to_le_bytes());
        f.extend(off_bits.to_le_bytes());
        f.extend(12u32.to_le_bytes());
        f.extend(cx.to_le_bytes());
        f.extend(cy.to_le_bytes());
        f.extend(1u16.to_le_bytes());
        f.extend(bits.to_le_bytes());
        f
    }

    /// 1-bit rows (bottom-up) of width `w` from strings of '0' / '1'.
    fn mask_bits(rows: &[&str], w: usize) -> Vec<u8> {
        let rb = w.div_ceil(32) * 4;
        let mut out = Vec::new();
        for r in rows {
            let mut row = vec![0u8; rb];
            for (x, c) in r.bytes().enumerate() {
                if c == b'1' { row[x / 8] |= 0x80 >> (x % 8); }
            }
            out.extend(row);
        }
        out
    }

    /// A black-and-white 4×2 pointer (`ty` PT or IC) with hot spot `hot`:
    /// bottom row (XOR 1100, AND 0011): white, white, transparent,
    /// transparent; top row (XOR 0101, AND 0001): black, white, black,
    /// inverted.
    pub(crate) fn mono_pointer(ty: u16, hot: (i16, i16)) -> Vec<u8> {
        let mut f = file_header(ty, hot, 0, 4, 4, 1);
        f.extend([0, 0, 0, 0xFF, 0xFF, 0xFF]); // colour table: black, white
        let off = f.len() as u32;
        f[FH_OFF_BITS..FH_OFF_BITS + 4].copy_from_slice(&off.to_le_bytes());
        f.extend(mask_bits(&["1100", "0101", "0011", "0001"], 4));
        f
    }

    /// A colour 2×1 pointer: AND 01, XOR 00, colours red, green (24 bits).
    fn color_pointer() -> Vec<u8> {
        let mut f = file_header(BFT_COLORPOINTER, (1, 0), 0, 2, 2, 1);
        f.extend([0, 0, 0, 0xFF, 0xFF, 0xFF]);
        let second = f.len();
        f.extend(file_header(BFT_COLORPOINTER, (1, 0), 0, 2, 1, 24));
        let mask_off = f.len() as u32;
        f.extend(mask_bits(&["00", "01"], 2));
        let color_off = f.len() as u32;
        f.extend([0, 0, 0xFF, 0, 0xFF, 0, 0, 0]); // red, green (BGR), padding
        f[FH_OFF_BITS..FH_OFF_BITS + 4].copy_from_slice(&mask_off.to_le_bytes());
        f[second + FH_OFF_BITS..second + FH_OFF_BITS + 4].copy_from_slice(&color_off.to_le_bytes());
        f
    }

    /// `pointers` as a bitmap array; offBits inside each are relative to
    /// the pointer and are rebased here.
    fn array(pointers: &[Vec<u8>]) -> Vec<u8> {
        let mut f = Vec::new();
        for (i, p) in pointers.iter().enumerate() {
            let at = f.len();
            f.extend(BFT_BITMAPARRAY.to_le_bytes());
            f.extend(40u32.to_le_bytes());
            f.extend(0u32.to_le_bytes()); // offNext, patched below
            f.extend(0u16.to_le_bytes());
            f.extend(0u16.to_le_bytes());
            let base = f.len();
            let mut p = p.clone();
            // Rebase every offBits (one or two file headers).
            let mut fh = 0;
            loop {
                let off = u32_at(&p, fh + FH_OFF_BITS).unwrap() + base as u32;
                p[fh + FH_OFF_BITS..fh + FH_OFF_BITS + 4].copy_from_slice(&off.to_le_bytes());
                let color = u16_at(&p, fh) == Some(BFT_COLORPOINTER) && fh == 0;
                if !color { break; }
                fh = FH_INFO + 12 + 6;
            }
            f.extend(p);
            if i + 1 < pointers.len() {
                let next = f.len() as u32;
                f[at + AH_OFF_NEXT..at + AH_OFF_NEXT + 4].copy_from_slice(&next.to_le_bytes());
            }
        }
        f
    }

    fn px(img: &PointerImage, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.width + x) * 4) as usize;
        img.rgba[i..i + 4].try_into().unwrap()
    }

    const BLACK: [u8; 4] = [0, 0, 0, 0xFF];
    const WHITE: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    /// Code review 2026-12-04: created pointers were never bounded and
    /// their handle counter overflowed. A process now holds at most
    /// MAX_CREATED_POINTERS (WinQuerySysPointer copies fail beyond with
    /// PMERR_HEAP_OUT_OF_MEMORY); handles wrap and skip those in use.
    #[test]
    fn created_pointers_are_bounded_and_handles_wrap_past_those_in_use() {
        let l = Loader::new_mock();
        let copy = |l: &Loader| call(l, 0, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, SPTR_ARROW, 1]);
        let first = copy(&l);
        assert_eq!(first, FIRST_CREATED_HPOINTER);
        for _ in 1..MAX_CREATED_POINTERS { assert_ne!(copy(&l), 0); }
        assert_eq!(copy(&l), 0, "full");
        assert_eq!(call(&l, 0, ORD_WIN_GET_LAST_ERROR, &[0]) & 0xFFFF, PMERR_HEAP_OUT_OF_MEMORY);
        assert_eq!(call(&l, 0, ORD_WIN_DESTROY_POINTER, &[first + 1]), 1);
        l.shared.pointers.lock_or_recover().next = u32::MAX;
        assert_eq!(copy(&l), u32::MAX);
        assert_eq!(call(&l, 0, ORD_WIN_DESTROY_POINTER, &[first + 2]), 1);
        assert_eq!(copy(&l), first + 1, "wrapped, past `first` still in use");
    }

    #[test]
    fn black_and_white_pointer_combines_and_and_xor_masks() {
        let img = decode_pointer_resource(&mono_pointer(BFT_POINTER, (1, 0))).unwrap();
        assert_eq!((img.width, img.height), (4, 2));
        // Image rows are top first: the PM top row (y = 1) is row 0.
        assert_eq!([px(&img, 0, 0), px(&img, 1, 0), px(&img, 2, 0), px(&img, 3, 0)],
                   [BLACK, WHITE, BLACK, BLACK], "AND 1 / XOR 1 (inverted) is drawn black");
        assert_eq!([px(&img, 0, 1), px(&img, 1, 1), px(&img, 2, 1), px(&img, 3, 1)],
                   [WHITE, WHITE, CLEAR, CLEAR]);
        // Hot spot (1, 0) from the bottom-left is (1, 1) from the top-left.
        assert_eq!((img.hot_x, img.hot_y), (1, 1));
        assert!(decode_pointer_resource(&mono_pointer(BFT_ICON, (0, 0))).is_some(), "icons too");
    }

    #[test]
    fn color_pointer_shows_the_color_bitmap_where_and_is_zero() {
        let img = decode_pointer_resource(&color_pointer()).unwrap();
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(px(&img, 0, 0), [0xFF, 0, 0, 0xFF], "red");
        assert_eq!(px(&img, 1, 0), CLEAR, "AND 1 / XOR 0");
        assert_eq!((img.hot_x, img.hot_y), (1, 0));
    }

    #[test]
    fn bitmap_array_prefers_the_device_size_and_colour() {
        // Neither is 32×32: the colour one wins over the black-and-white.
        let img = decode_pointer_resource(&array(&[mono_pointer(BFT_POINTER, (0, 0)), color_pointer()])).unwrap();
        assert_eq!((img.width, img.height), (2, 1));
        // A single entry is used whatever it is.
        let img = decode_pointer_resource(&array(&[mono_pointer(BFT_POINTER, (0, 0))])).unwrap();
        assert_eq!((img.width, img.height), (4, 2));
    }

    #[test]
    fn bitmap_array_takes_the_32_pel_pointer() {
        let big = {
            let mut f = file_header(BFT_POINTER, (0, 0), 0, 32, 64, 1);
            f.extend([0, 0, 0, 0xFF, 0xFF, 0xFF]);
            let off = f.len() as u32;
            f[FH_OFF_BITS..FH_OFF_BITS + 4].copy_from_slice(&off.to_le_bytes());
            f.extend(vec![0u8; 4 * 64]);
            f
        };
        let img = decode_pointer_resource(&array(&[color_pointer(), big])).unwrap();
        assert_eq!((img.width, img.height), (32, 32));
    }

    /// WinLoadFileIcon (PMWP.209, round five): an .ICO file's own icon, one
    /// inside a .WAP of the drive read through the package (ADR-0170
    /// addendum 2026-12-13), the system's icons for a program without its
    /// own, a folder and a data file; NULLHANDLE for a file not there;
    /// WinFreeFileIcon frees what it gave.
    #[test]
    fn file_icons_come_from_icon_files_inside_packages_too() {
        use super::super::constants::DYNAMIC_ALLOC_BASE as AT;
        let dir = tempfile::tempdir().unwrap();
        let icon = mono_rect(32, 32);
        std::fs::write(dir.path().join("PIC.ICO"), &icon).unwrap();
        std::fs::write(dir.path().join("TOOL.EXE"), b"MZ no icon").unwrap();
        std::fs::write(dir.path().join("NOTE.TXT"), b"note").unwrap();
        std::fs::create_dir(dir.path().join("SUB")).unwrap();
        let files: Vec<(String, Vec<u8>)> = vec![("WAP.TOML".into(), b"[package]\n".to_vec()), ("ART/APP.ICO".into(), icon.clone())];
        std::fs::write(dir.path().join("X.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let load = |name: &str| -> u32 {
            l.guest_write_bytes(AT, format!("{name}\0").as_bytes()).unwrap();
            match l.win_load_file_icon(0, AT, 0) { ApiResult::Normal(h) => h, other => panic!("{other:?}") }
        };
        let shape = |h: u32| l.shared.pointers.lock_or_recover().shape(h);
        for name in ["C:\\PIC.ICO", "C:\\X.WAP\\ART\\APP.ICO"] {
            let h = load(name);
            assert!(matches!(shape(h), Some(PointerShape::Image(ref i)) if i.width == 32), "{name}: its own icon");
            assert!(matches!(l.win_free_file_icon(0, h), ApiResult::Normal(1)), "{name}: freed");
        }
        // The library's pictures of a program, a folder and a data file,
        // each its own.
        let kinds: Vec<Vec<u8>> = ["C:\\TOOL.EXE", "C:\\SUB", "C:\\NOTE.TXT"].iter().map(|n| match shape(load(n)) {
            Some(PointerShape::Image(i)) => i.rgba.clone(),
            other => panic!("{n}: {other:?}"),
        }).collect();
        assert!(kinds[0] != kinds[1] && kinds[1] != kinds[2] && kinds[0] != kinds[2], "three different pictures");
        assert_eq!(load("C:\\NONE.TXT"), 0, "not there");
        assert_eq!(load("C:\\X.WAP\\ART\\NONE.ICO"), 0, "not in the package");
    }

    /// A WE program's ICONINFO (round twenty-nine): the structure, its
    /// icon file's name and its icon's bytes are taken in the reservation
    /// area, the structure's length as the 64-bit layout's.
    #[test]
    fn win_set_file_icon_takes_a_we_programs_iconinfo_anywhere() {
        use super::super::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        use super::super::guest_ptr::{GuestPtr, NO_MEMORY};
        use super::super::we_structs::ICONINFO;
        let dir = tempfile::tempdir().unwrap();
        let icon = mono_rect(16, 16);
        std::fs::write(dir.path().join("PIC.ICO"), &icon).unwrap();
        std::fs::write(dir.path().join("NOTE.TXT"), b"note").unwrap();
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        // The file's name below 4 GB, in memory of its own (the copies
        // are allocated there too).
        let name = l.shared.mem_mgr.lock_or_recover().alloc_kept(32).unwrap();
        let name_low = name;
        l.guest_write_bytes(name, b"C:\\NOTE.TXT\0").unwrap();
        l.write_bytes_at(GuestPtr::wide(far + 0x1000), b"C:\\PIC.ICO\0").unwrap();
        l.write_bytes_at(GuestPtr::wide(far + 0x2000), &icon).unwrap();
        let structs = super::super::we_convert::struct_args("PMWP", "WinSetFileIcon");
        let set = |cb: u32, format: u32, len: u32| {
            let mut b = Vec::new();
            b.extend(cb.to_le_bytes());
            b.extend(format.to_le_bytes());
            b.extend((far + 0x1000).to_le_bytes());
            b.extend([0u8; 8]);
            b.extend(len.to_le_bytes());
            b.extend((far + 0x2000).to_le_bytes());
            assert_eq!(b.len(), ICONINFO.size64 as usize);
            l.write_bytes_at(GuestPtr::wide(far), &b).unwrap();
            let mut args = [0u32; super::super::we_args::MAX_ARGS];
            (args[0], args[1]) = (name, NO_MEMORY);
            match l.we_struct_call(&mut |a| l.win_set_file_icon(0, a[0], a[1]), structs, args, &[(1, far)]) {
                Ok(ApiResult::Normal(v)) => v,
                other => panic!("{:?}", other.is_ok()),
            }
        };
        assert_eq!(set(ICONINFO.size64, ICON_FILE, 0), 1, "the file's name read in the area");
        assert!(l.file_icon_ea("C:\\NOTE.TXT").is_some());
        assert_eq!(set(ICONINFO.size64, ICON_CLEAR, 0), 1);
        assert!(l.file_icon_ea("C:\\NOTE.TXT").is_none());
        assert_eq!(set(ICONINFO.size64, ICON_DATA, icon.len() as u32), 1, "the icon's bytes read in the area");
        assert!(l.file_icon_ea("C:\\NOTE.TXT").is_some());
        assert_eq!(set(ICONINFO.size64 - 1, ICON_CLEAR, 0), 0, "a short structure, as below 4 GB");
        assert_eq!(set(ICONINFO.size64, ICON_DATA, 0), 0, "no bytes");
        // Garbage in the field the format does not use is not read, as
        // in a 32-bit program's call (code review): a length of
        // gigabytes with ICON_FILE, and pointers that are no address.
        assert_eq!(set(ICONINFO.size64, ICON_FILE, 0xBFFF_F000), 1, "the data's length is not ICON_FILE's");
        let garbage = |format: u32, name: u64, data: u64, len: u32| {
            let mut b = Vec::new();
            b.extend(ICONINFO.size64.to_le_bytes());
            b.extend(format.to_le_bytes());
            b.extend(name.to_le_bytes());
            b.extend([0u8; 8]);
            b.extend(len.to_le_bytes());
            b.extend(data.to_le_bytes());
            l.write_bytes_at(GuestPtr::wide(far), &b).unwrap();
            let mut args = [0u32; super::super::we_args::MAX_ARGS];
            (args[0], args[1]) = (name_low, NO_MEMORY);
            matches!(l.we_struct_call(&mut |a| l.win_set_file_icon(0, a[0], a[1]), structs, args, &[(1, far)]), Ok(ApiResult::Normal(1)))
        };
        assert!(garbage(ICON_FILE, far + 0x1000, 0x7000_0000_0000, 5), "ICON_FILE with a data pointer that is none");
        assert!(garbage(ICON_CLEAR, 0x7000_0000_0000, 0x7000_0000_0008, 0xFFFF_FFFF), "ICON_CLEAR reads neither");
        assert!(!garbage(ICON_FILE, 0x7000_0000_0000, far + 0x2000, 0), "the name ICON_FILE uses is no memory");
    }

    /// WinSetFileIcon (PMWP.210, round seven K7): an icon file's icon or
    /// the bytes given become the file's `.ICON` EA, which WinLoadFileIcon
    /// then shows; ICON_CLEAR removes it; bytes that are no icon, a short
    /// structure, ICON_RESOURCE, a file not there are refused.
    #[test]
    fn win_set_file_icon_writes_the_icon_ea() {
        use super::super::constants::DYNAMIC_ALLOC_BASE as AT;
        let dir = tempfile::tempdir().unwrap();
        let icon = mono_rect(16, 16);
        std::fs::write(dir.path().join("PIC.ICO"), &icon).unwrap();
        std::fs::write(dir.path().join("BAD.ICO"), b"not an icon").unwrap();
        std::fs::write(dir.path().join("NOTE.TXT"), b"note").unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let (name, file, data, info) = (AT, AT + 0x100, AT + 0x200, AT + 0x1000);
        l.guest_write_bytes(name, b"C:\\NOTE.TXT\0").unwrap();
        l.guest_write_bytes(data, &icon).unwrap();
        let set = |format: u32, icon_file: &str, cb: u32, len: u32| -> u32 {
            l.guest_write_bytes(file, format!("{icon_file}\0").as_bytes()).unwrap();
            for (i, w) in [cb, format, file, 0, 0, len, data].iter().enumerate() {
                l.guest_write::<u32>(info + 4 * i as u32, *w).unwrap();
            }
            match l.win_set_file_icon(0, name, info) { ApiResult::Normal(v) => v, other => panic!("{other:?}") }
        };
        let ea = || {
            let dm = l.shared.drive_mgr.lock_or_recover();
            let (drive, rel) = dm.resolve_path("C:\\NOTE.TXT").unwrap();
            dm.backend(drive).unwrap().get_ea(&rel, ".ICON").ok().map(|e| e.value)
        };
        assert_eq!(set(ICON_FILE, "C:\\PIC.ICO", ICONINFO_SIZE as u32, 0), 1);
        let value = ea().expect("the EA is written");
        assert_eq!(&value[..4], &[0xF9, 0xFF, icon.len() as u8, (icon.len() >> 8) as u8], "EAT_ICON and the length");
        assert_eq!(&value[4..], &icon[..]);
        assert!(l.file_icon_ea("C:\\NOTE.TXT").is_some(), "WinLoadFileIcon reads it");
        assert_eq!(set(ICON_CLEAR, "", ICONINFO_SIZE as u32, 0), 1);
        assert_eq!(ea(), None, "cleared");
        assert_eq!(set(ICON_DATA, "", ICONINFO_SIZE as u32, icon.len() as u32), 1);
        assert!(ea().is_some_and(|v| v[4..] == icon[..]), "from the bytes given");
        assert_eq!(set(ICON_FILE, "C:\\BAD.ICO", ICONINFO_SIZE as u32, 0), 0, "not an icon");
        assert_eq!(set(ICON_FILE, "C:\\NONE.ICO", ICONINFO_SIZE as u32, 0), 0, "no icon file");
        assert_eq!(set(ICON_FILE, "C:\\PIC.ICO", 8, 0), 0, "a short structure");
        assert_eq!(set(ICON_RESOURCE, "", ICONINFO_SIZE as u32, 0), 0, "not built");
        assert_eq!(set(ICON_DATA, "", ICONINFO_SIZE as u32, 0), 0, "no bytes");
        l.guest_write_bytes(name, b"C:\\NONE.TXT\0").unwrap();
        assert_eq!(set(ICON_FILE, "C:\\PIC.ICO", ICONINFO_SIZE as u32, 0), 0, "no such file");
        assert!(ea().is_some_and(|v| v[4..] == icon[..]), "the earlier icon kept");
        // No name (NULL or empty) is no file, not the current directory.
        l.guest_write_bytes(name, b"\0").unwrap();
        assert_eq!(set(ICON_FILE, "C:\\PIC.ICO", ICONINFO_SIZE as u32, 0), 0, "an empty name");
        assert_eq!(super::set_file_icon(&l.shared, "", Some(&icon)), Err(ERROR_INVALID_NAME));
    }

    /// Round six S1: WrpLoadModuleIcon reads icon resource `id` of a
    /// module from its file, inside a `.WAP` too, without loading it; a
    /// missing resource, module or package entry gives NULLHANDLE.
    /// `pm_hidpi_test.exe` (icon 1, a bitmap array) is the module; skipped
    /// when it is not built.
    #[test]
    fn module_icons_are_read_from_modules_inside_packages() {
        use super::super::constants::DYNAMIC_ALLOC_BASE as AT;
        let Ok(module) = std::fs::read("samples/pm_hidpi_test/pm_hidpi_test.exe") else {
            eprintln!("skipping: samples/pm_hidpi_test/pm_hidpi_test.exe not built");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("TOOL.EXE"), &module).unwrap();
        let files: Vec<(String, Vec<u8>)> = vec![("WAP.TOML".into(), b"[package]\n".to_vec()), ("BIN/APP.EXE".into(), module)];
        std::fs::write(dir.path().join("X.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let load = |name: &str, id: u32| -> u32 {
            l.guest_write_bytes(AT, format!("{name}\0").as_bytes()).unwrap();
            match l.wrp_load_module_icon(0, AT, id) { ApiResult::Normal(h) => h, other => panic!("{other:?}") }
        };
        for name in ["C:\\TOOL.EXE", "C:\\X.WAP\\BIN\\APP.EXE"] {
            let h = load(name, 1);
            let shape = l.shared.pointers.lock_or_recover().shape(h);
            assert!(matches!(shape, Some(PointerShape::Image(ref i)) if i.width == 32), "{name}: its icon 1");
            assert!(l.shared.pointers.lock_or_recover().mini(h).is_some(), "{name}: with its mini entry");
            assert!(matches!(l.win_destroy_pointer(0, h), ApiResult::Normal(1)));
        }
        // Id 0: the module's first icon, the one a program file shows.
        let h = load("C:\\TOOL.EXE", 0);
        assert!(matches!(l.shared.pointers.lock_or_recover().shape(h), Some(PointerShape::Image(ref i)) if i.width == 32),
                "id 0: its first icon");
        assert!(matches!(l.win_destroy_pointer(0, h), ApiResult::Normal(1)));
        assert_eq!(load("C:\\TOOL.EXE", 2), 0, "no icon 2");
        assert_eq!(load("C:\\TOOL.EXE", 0x1_0001), 0, "an id past 16 bits");
        assert_eq!(load("C:\\X.WAP\\BIN\\NONE.EXE", 1), 0, "not in the package");
        assert_eq!(load("NOSUCHMOD", 1), 0, "a module that is nowhere");
        // A program without icons has no first one either.
        if let Ok(plain) = std::fs::read("samples/hello/hello.exe") {
            std::fs::write(dir.path().join("PLAIN.EXE"), plain).unwrap();
            assert_eq!(load("C:\\PLAIN.EXE", 0), 0, "a program without icons");
        }
    }

    /// Round six's final review: a WE module's icon is read too (its
    /// resource table is LX's), by WrpLoadModuleIcon and as a program's
    /// own icon by WinLoadFileIcon. `we_pm_controls.exe` (icon 7, a
    /// bitmap array) is the module; skipped when it is not built.
    #[test]
    fn a_we_modules_icons_are_read() {
        use super::super::constants::DYNAMIC_ALLOC_BASE as AT;
        let Ok(module) = std::fs::read("samples/we_pm_controls/we_pm_controls.exe") else {
            eprintln!("skipping: samples/we_pm_controls/we_pm_controls.exe not built");
            return;
        };
        assert!(crate::lx::LxFile::parse_any(std::io::Cursor::new(&module)).expect("a module").we.is_some(), "a WE file");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("WETOOL.EXE"), &module).unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        l.guest_write_bytes(AT, b"C:\\WETOOL.EXE\0").unwrap();
        let h = match l.wrp_load_module_icon(0, AT, 7) { ApiResult::Normal(h) => h, other => panic!("{other:?}") };
        assert!(matches!(l.shared.pointers.lock_or_recover().shape(h), Some(PointerShape::Image(ref i)) if i.width == 32),
                "its icon 7");
        assert!(matches!(l.win_destroy_pointer(0, h), ApiResult::Normal(1)));
        assert!(l.program_icon("C:\\WETOOL.EXE").is_some(), "the program's own icon");
    }

    /// A black-and-white n × m pointer, all black (`m` its height).
    fn mono_rect(n: u32, m: u32) -> Vec<u8> {
        let mut f = file_header(BFT_POINTER, (0, 0), 0, n as u16, 2 * m as u16, 1);
        f.extend([0, 0, 0, 0xFF, 0xFF, 0xFF]);
        let off = f.len() as u32;
        f[FH_OFF_BITS..FH_OFF_BITS + 4].copy_from_slice(&off.to_le_bytes());
        f.extend(vec![0u8; (n.div_ceil(32) * 4 * 2 * m) as usize]);
        f
    }

    /// HiDPI step 5: a bitmap array's larger entries of the same shape and
    /// kind travel with the picture shown, smallest first, and its mini
    /// entry (16 pels) is kept for DP_MINI.
    #[test]
    fn bitmap_arrays_give_larger_and_mini_entries() {
        let res = array(&[mono_rect(64, 64), mono_rect(16, 16), mono_rect(32, 32), mono_rect(40, 40),
                          mono_rect(64, 32), color_pointer(), mono_rect(64, 64)]);
        let set = super::super::pointer_codec::decode_pointer_set(&res).unwrap();
        assert_eq!((set.image.width, set.image.height), (32, 32));
        assert_eq!(set.larger.iter().map(|l| (l.width, l.height)).collect::<Vec<_>>(), vec![(40, 40), (64, 64)],
                   "one per width, not the 64 × 32 one nor the colour one");
        assert_eq!(set.mini.map(|m| m.width), Some(16));
        // A picture of the mini size has no mini entry.
        let set = super::super::pointer_codec::decode_pointer_set(&array(&[mono_rect(16, 16)])).unwrap();
        assert!(set.mini.is_none() && set.larger.is_empty());
        // The entry drawn at a scale: the smallest wide enough, else the
        // largest; none at 1.
        let set = super::super::pointer_codec::decode_pointer_set(&res).unwrap();
        assert_eq!(larger_render(32, &set.larger, 1.25).map(|h| h.w), Some(40));
        assert_eq!(larger_render(32, &set.larger, 1.5).map(|h| h.w), Some(64));
        assert_eq!(larger_render(32, &set.larger, 3.0).map(|h| h.w), Some(64));
        assert!(larger_render(32, &set.larger, 1.0).is_none());
        assert!(larger_render(32, &[], 2.0).is_none());
    }

    /// The icon assets/src/os2_icon.py writes (the Text Editor's, from
    /// Breeze): a colour icon of 32 pels with its 16-pel mini entry and its
    /// 64-pel render, transparent in its corners and drawn in its middle.
    #[test]
    fn the_converters_icons_decode_with_their_sizes_and_mask() {
        let res = include_bytes!("../../apps/textedit/textedit.ico");
        let set = super::super::pointer_codec::decode_pointer_set(res).expect("an icon");
        assert_eq!((set.image.width, set.image.height), (32, 32));
        assert_eq!(set.mini.as_ref().map(|m| (m.width, m.height)), Some((16, 16)));
        assert_eq!(set.larger.iter().map(|l| l.width).collect::<Vec<_>>(), vec![64]);
        let alpha = |img: &PointerImage, x: u32, y: u32| img.rgba[((y * img.width + x) * 4 + 3) as usize];
        for img in [&set.image, &set.larger[0]] {
            let n = img.width;
            assert_eq!(alpha(img, 0, 0), 0, "a corner shows through ({n} pels)");
            assert_eq!(alpha(img, n / 2, n / 2), 0xFF, "the middle is drawn ({n} pels)");
            let drawn = (0..n * n).filter(|&i| img.rgba[(i * 4 + 3) as usize] == 0xFF).count();
            let colours: std::collections::HashSet<_> = img.rgba.chunks(4).filter(|p| p[3] == 0xFF).map(|p| (p[0], p[1], p[2])).collect();
            assert!(drawn > (n * n / 4) as usize && colours.len() > 8, "a picture in colour ({n} pels)");
        }
    }

    #[test]
    fn malformed_pointers_are_rejected_without_panicking() {
        let good = mono_pointer(BFT_POINTER, (0, 0));
        // Every truncation fails cleanly.
        for n in 0..good.len() {
            assert!(decode_pointer_resource(&good[..n]).is_none(), "truncated to {n}");
        }
        // Not a pointer type.
        let mut bm = good.clone();
        bm[0..2].copy_from_slice(&0x4D42u16.to_le_bytes());
        assert!(decode_pointer_resource(&bm).is_none());
        // Odd mask height, 4-bit masks, too large.
        let odd = file_header(BFT_POINTER, (0, 0), 32, 4, 3, 1);
        assert!(decode_pointer_resource(&odd).is_none());
        let four = file_header(BFT_POINTER, (0, 0), 32, 4, 4, 4);
        assert!(decode_pointer_resource(&four).is_none());
        let huge = file_header(BFT_POINTER, (0, 0), 32, 4096, 8192, 1);
        assert!(decode_pointer_resource(&huge).is_none());
        // offBits past the end.
        let mut far = good.clone();
        far[FH_OFF_BITS..FH_OFF_BITS + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_pointer_resource(&far).is_none());
        // A colour pointer whose colour bitmap has another size.
        let mut c = color_pointer();
        let second = FH_INFO + 12 + 6;
        c[second + FH_INFO + 4..second + FH_INFO + 6].copy_from_slice(&3u16.to_le_bytes());
        assert!(decode_pointer_resource(&c).is_none());
        // A bitmap array whose last entry points back to itself or to the
        // first entry ends there.
        let mut looped = array(&[good.clone(), good.clone()]);
        let second_at = u32_at(&looped, AH_OFF_NEXT).unwrap() as usize;
        for back in [second_at as u32, 0] {
            looped[second_at + AH_OFF_NEXT..second_at + AH_OFF_NEXT + 4].copy_from_slice(&back.to_le_bytes());
            assert!(decode_pointer_resource(&looped).is_some());
        }
        // offNext past the end, or an entry that is not a pointer.
        let mut dangling = array(std::slice::from_ref(&good));
        dangling[AH_OFF_NEXT..AH_OFF_NEXT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_pointer_resource(&dangling).is_some(), "the entries read so far");
        let mut junk = array(&[good]);
        junk[AH_FILE_HEADER] = b'X';
        assert!(decode_pointer_resource(&junk).is_none());
    }

    /// The files of samples/pm_pointer_test (make_ptr.py): the bitmap
    /// array yields its 32×32 colour pointer, red inside a green border,
    /// hot spot at the bottom-left; the cross is black and white.
    #[test]
    fn sample_pointer_files_decode() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/pm_pointer_test");
        let (Ok(array), Ok(cross)) = (std::fs::read(dir.join("array.ptr")), std::fs::read(dir.join("cross.ptr"))) else {
            eprintln!("skipped: run make_ptr.py in {}", dir.display());
            return;
        };
        let img = decode_pointer_resource(&array).unwrap();
        assert_eq!((img.width, img.height, img.hot_x, img.hot_y), (32, 32, 0, 31));
        assert_eq!(px(&img, 0, 0), [0, 0xFF, 0, 0xFF], "green border");
        assert_eq!(px(&img, 5, 5), [0xFF, 0, 0, 0xFF], "red inside");
        let img = decode_pointer_resource(&cross).unwrap();
        assert_eq!((img.width, img.height, img.hot_x, img.hot_y), (32, 32, 16, 15));
        assert_eq!(px(&img, 16, 15), WHITE, "the middle line");
        assert_eq!(px(&img, 15, 5), BLACK, "its outline");
        assert_eq!(px(&img, 0, 0), CLEAR);
    }

    #[test]
    fn hot_spot_is_clamped_into_the_image() {
        let img = decode_pointer_resource(&mono_pointer(BFT_POINTER, (-5, 100))).unwrap();
        assert_eq!((img.hot_x, img.hot_y), (0, 0));
    }

    #[test]
    fn system_pointers_have_stable_handles() {
        let l = Loader::new_mock();
        let arrow = call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, SPTR_ARROW, 0]);
        assert_ne!(arrow, 0);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, SPTR_ARROW, 0]), arrow);
        let text = call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, SPTR_TEXT, 0]);
        assert!(text != 0 && text != arrow);
        for bad in [0, 15, 16, 17, SPTR_CPTR + 1] {
            assert_eq!(call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, bad, 0]), 0, "iptr {bad}");
            assert_eq!(last_error(&l, 1), PMERR_PARAMETER_OUT_OF_RANGE);
        }
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[0xDEAD, SPTR_ARROW, 0]), 0);
        assert_eq!(last_error(&l, 1), PMERR_INVALID_HWND);
        // System pointers cannot be destroyed.
        assert_eq!(call(&l, 1, ORD_WIN_DESTROY_POINTER, &[arrow]), 0);
        assert_eq!(last_error(&l, 1), PMERR_INVALID_HPTR);
        // A copy is a new pointer of the same shape, destroyed once.
        let copy = call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, SPTR_WAIT, 1]);
        assert!(copy != 0 && copy != PointerManager::system_handle(SPTR_WAIT));
        assert_eq!(l.shared.pointers.lock_or_recover().shape(copy),
                   Some(PointerShape::System(SystemPointer::Wait)));
        assert_eq!(call(&l, 2, ORD_WIN_DESTROY_POINTER, &[copy]), 0, "another thread's pointer");
        assert_eq!(call(&l, 1, ORD_WIN_DESTROY_POINTER, &[copy]), 1);
        assert_eq!(call(&l, 1, ORD_WIN_DESTROY_POINTER, &[copy]), 0);
    }

    #[test]
    fn set_pointer_is_queried_back_and_reaches_the_host_cursor() {
        let l = Loader::new_mock();
        let rx = with_gui(&l);
        let arrow = PointerManager::system_handle(SPTR_ARROW);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_POINTER, &[HWND_DESKTOP]), arrow, "the arrow at first");
        let wait = call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, SPTR_WAIT, 0]);
        assert_eq!(call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, wait]), 1);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_POINTER, &[HWND_DESKTOP]), wait);
        // Setting it again changes nothing on the host.
        assert_eq!(call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, wait]), 1);
        assert_eq!(pointer_messages(&rx), vec![Some(PointerShape::System(SystemPointer::Wait))]);
        // Bad handles fail and keep the pointer.
        assert_eq!(call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, 0x1234]), 0);
        assert_eq!(last_error(&l, 1), PMERR_INVALID_HPTR);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_POINTER, &[HWND_DESKTOP]), wait);
        // NULLHANDLE removes the pointer from the screen.
        assert_eq!(call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, 0]), 1);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_POINTER, &[HWND_DESKTOP]), 0);
        assert_eq!(pointer_messages(&rx), vec![None]);
        // An icon pointer shows its picture.
        let info = call(&l, 1, ORD_WIN_QUERY_SYS_POINTER, &[HWND_DESKTOP, SPTR_ICONINFORMATION, 0]);
        call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, info]);
        let msgs = pointer_messages(&rx);
        assert!(matches!(msgs.as_slice(), [Some(PointerShape::Image(img))]
                         if img.width == MSGBOX_ICON_SIZE as u32), "{msgs:?}");
    }

    #[test]
    fn show_pointer_counts_the_display_level() {
        let l = Loader::new_mock();
        let rx = with_gui(&l);
        let level = || call(&l, 1, ORD_WIN_QUERY_SYS_VALUE, &[HWND_DESKTOP, SV_POINTERLEVEL as u32]);
        assert_eq!(level(), 0);
        assert_eq!(call(&l, 1, ORD_WIN_SHOW_POINTER, &[HWND_DESKTOP, 0]), 1);
        assert_eq!(call(&l, 1, ORD_WIN_SHOW_POINTER, &[HWND_DESKTOP, 0]), 1);
        assert_eq!(level(), 2);
        assert_eq!(pointer_messages(&rx), vec![None], "hidden once");
        call(&l, 1, ORD_WIN_SHOW_POINTER, &[HWND_DESKTOP, 1]);
        assert_eq!(pointer_messages(&rx), vec![], "still hidden at level 1");
        call(&l, 1, ORD_WIN_SHOW_POINTER, &[HWND_DESKTOP, 1]);
        assert_eq!(pointer_messages(&rx), vec![Some(PointerShape::System(SystemPointer::Arrow))]);
        call(&l, 1, ORD_WIN_SHOW_POINTER, &[HWND_DESKTOP, 1]);
        assert_eq!(level(), 0, "not below zero");
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_SYS_VALUE, &[HWND_DESKTOP, SV_CXPOINTER as u32]), POINTER_SIZE);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_SYS_VALUE, &[HWND_DESKTOP, SV_MOUSEPRESENT as u32]), 1);
    }

    #[test]
    fn load_pointer_from_a_resource_and_destroy_it() {
        let l = Loader::new_mock();
        let rx = with_gui(&l);
        let data = mono_pointer(BFT_POINTER, (1, 0));
        l.guest_write_bytes(RES, &data).unwrap();
        l.shared.resource_mgr.lock_or_recover()
            .add(EXE_RESOURCE_MODULE, crate::lx::header::RT_POINTER, 5, RES, data.len() as u32);
        let a = call(&l, 1, ORD_WIN_LOAD_POINTER, &[HWND_DESKTOP, 0, 5]);
        let b = call(&l, 1, ORD_WIN_LOAD_POINTER, &[HWND_DESKTOP, 0, 5]);
        assert!(a != 0 && b != 0 && a != b, "a new copy each time");
        assert_eq!(call(&l, 1, ORD_WIN_LOAD_POINTER, &[HWND_DESKTOP, 0, 6]), 0);
        assert_eq!(last_error(&l, 1), PMERR_RESOURCE_NOT_FOUND);
        assert_eq!(call(&l, 1, ORD_WIN_LOAD_POINTER, &[HWND_DESKTOP, 0, 0x1_0005]), 0);
        assert_eq!(call(&l, 1, ORD_WIN_LOAD_POINTER, &[HWND_DESKTOP, 7, 5]), 0, "another module");
        assert_eq!(call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, a]), 1);
        let msgs = pointer_messages(&rx);
        assert!(matches!(msgs.as_slice(), [Some(PointerShape::Image(img))]
                         if (img.width, img.height, img.hot_x, img.hot_y) == (4, 2, 1, 1)), "{msgs:?}");
        // Destroying the current pointer shows the arrow again.
        assert_eq!(call(&l, 1, ORD_WIN_DESTROY_POINTER, &[a]), 1);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_POINTER, &[HWND_DESKTOP]), PointerManager::system_handle(SPTR_ARROW));
        assert_eq!(pointer_messages(&rx), vec![Some(PointerShape::System(SystemPointer::Arrow))]);
        assert_eq!(call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, a]), 0, "destroyed");
        assert_eq!(call(&l, 1, ORD_WIN_DESTROY_POINTER, &[b]), 1);
    }

    #[test]
    fn default_window_procedure_sets_the_arrow_on_mouse_moves() {
        let l = Loader::new_mock();
        let rx = with_gui(&l);
        let wait = PointerManager::system_handle(SPTR_WAIT);
        call(&l, 1, ORD_WIN_SET_POINTER, &[HWND_DESKTOP, wait]);
        let _ = pointer_messages(&rx);
        assert_eq!(call(&l, 1, ORD_WIN_DEF_WINDOW_PROC, &[HWND_DESKTOP, WM_MOUSEMOVE, 0, 0]), 0);
        assert_eq!(call(&l, 1, ORD_WIN_QUERY_POINTER, &[HWND_DESKTOP]), PointerManager::system_handle(SPTR_ARROW));
        assert_eq!(pointer_messages(&rx), vec![Some(PointerShape::System(SystemPointer::Arrow))]);
    }

    #[test]
    fn every_system_pointer_has_a_shape() {
        for sptr in 0..=SPTR_CPTR + 1 {
            let shape = PointerManager::default().shape(PointerManager::system_handle(sptr));
            assert_eq!(shape.is_some(), valid_sptr(sptr), "SPTR {sptr}");
        }
        assert_eq!(system_shape(SPTR_SIZEWE), PointerShape::System(SystemPointer::SizeWe));
        assert_eq!(system_shape(SPTR_ILLEGAL), PointerShape::System(SystemPointer::Illegal));
        assert!(matches!(system_shape(SPTR_FILE), PointerShape::Image(_)), "an icon is its picture");
        assert_eq!(system_shape(SPTR_CPTR), PointerShape::System(SystemPointer::Arrow));
    }

    #[test]
    fn controls_show_their_pointer_and_ask_their_owner() {
        use super::super::pm_owner::{OwnerCall, OwnerCallKind};
        let l = Loader::new_mock();
        let (entry, button, client) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let client = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let mut control = |class: &str| {
                let h = wm.create_window(class.into(), client, hmq);
                wm.get_window_mut(h).unwrap().owner = client;
                h
            };
            (control("WC_ENTRYFIELD"), control("WC_BUTTON"), client)
        };
        let text = PointerManager::system_handle(SPTR_TEXT);
        let arrow = PointerManager::system_handle(SPTR_ARROW);
        l.dispatch_builtin_control(entry, WM_MOUSEMOVE, 0, 0);
        assert_eq!(l.shared.pointers.lock_or_recover().current(), text, "the I-beam over an entry field");
        assert_eq!(l.shared.window_mgr.lock_or_recover().owner_calls,
                   vec![OwnerCall { control: entry, kind: OwnerCallKind::ControlPointer { hptr: text } }]);
        // Moving on asks once; the owner keeps the proposal or picks another.
        l.dispatch_builtin_control(entry, WM_MOUSEMOVE, 0, 0);
        assert_eq!(l.shared.window_mgr.lock_or_recover().owner_calls.len(), 1);
        l.control_pointer_answered(text, PointerManager::system_handle(SPTR_WAIT));
        assert_eq!(l.shared.pointers.lock_or_recover().current(), PointerManager::system_handle(SPTR_WAIT));
        l.control_pointer_answered(text, 0xDEAD);
        assert_eq!(l.shared.pointers.lock_or_recover().current(), PointerManager::system_handle(SPTR_WAIT),
                   "an unknown pointer changes nothing");
        l.dispatch_builtin_control(button, WM_MOUSEMOVE, 0, 0);
        assert_eq!(l.shared.pointers.lock_or_recover().current(), arrow, "the arrow over a button");
        // Not a control: no question.
        l.shared.window_mgr.lock_or_recover().owner_calls.clear();
        assert_eq!(control_sptr("App"), None);
        assert_eq!(control_sptr("WC_MLE"), Some(SPTR_TEXT));
        // WinDefWindowProc keeps the proposal.
        assert!(matches!(l.def_window_proc(1, client, WM_CONTROLPOINTER, 7, text), ApiResult::Normal(h) if h == text));
    }

    #[test]
    fn frame_borders_show_sizing_arrows() {
        let fcf = FCF_SIZEBORDER;
        let size = (200, 100);
        assert_eq!(sizing_sptr(fcf, size, (1, 50)), Some(SPTR_SIZEWE));
        assert_eq!(sizing_sptr(fcf, size, (198, 50)), Some(SPTR_SIZEWE));
        assert_eq!(sizing_sptr(fcf, size, (100, 1)), Some(SPTR_SIZENS));
        assert_eq!(sizing_sptr(fcf, size, (100, 98)), Some(SPTR_SIZENS));
        assert_eq!(sizing_sptr(fcf, size, (1, 1)), Some(SPTR_SIZENESW), "bottom left");
        assert_eq!(sizing_sptr(fcf, size, (198, 98)), Some(SPTR_SIZENESW), "top right");
        assert_eq!(sizing_sptr(fcf, size, (1, 98)), Some(SPTR_SIZENWSE), "top left");
        assert_eq!(sizing_sptr(fcf, size, (198, 1)), Some(SPTR_SIZENWSE), "bottom right");
        assert_eq!(sizing_sptr(fcf, size, (100, 50)), None, "inside");
        assert_eq!(sizing_sptr(FCF_DLGBORDER, size, (1, 50)), None, "no sizing border");

        // WinDefWindowProc's WM_MOUSEMOVE: the frame's border at the
        // pointer's desktop place, for the frame and for its client (a
        // frame's mouse messages over its border reach its client).
        let l = Loader::new_mock();
        let (frame, client) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            let f = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let w = wm.get_window_mut(f).unwrap();
            (w.x, w.y, w.cx, w.cy, w.frame_flags) = (300, 200, 200, 100, fcf);
            let c = wm.create_window("App".into(), f, hmq);
            wm.frame_to_client.insert(f, c);
            (f, c)
        };
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let c = wm.get_window_mut(client).unwrap();
            (c.x, c.y, c.cx, c.cy) = (4, 4, 192, 72);
        }
        let mp = |x: i32, y: i32| (x as u16 as u32) | ((y as u16 as u32) << 16);
        let current = || l.shared.pointers.lock_or_recover().current();
        l.def_window_proc(1, frame, WM_MOUSEMOVE, mp(1, 50), 0);
        assert_eq!(current(), PointerManager::system_handle(SPTR_SIZEWE));
        // The client's point (194, -3) is the frame's (198, 1): its corner.
        l.def_window_proc(1, client, WM_MOUSEMOVE, mp(194, -3), 0);
        assert_eq!(current(), PointerManager::system_handle(SPTR_SIZENWSE), "the client over its frame's corner");
        l.def_window_proc(1, client, WM_MOUSEMOVE, mp(96, 46), 0);
        assert_eq!(current(), PointerManager::system_handle(SPTR_ARROW), "inside");
    }
}
