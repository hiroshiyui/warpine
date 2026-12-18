// SPDX-License-Identifier: GPL-3.0-or-later

//! Metafiles, first as recorded pictures (ADR-0212).
//!
//! A metafile device context (`DevOpenDC(OD_METAFILE)`) is a page surface
//! as the PDF printer's is (ADR-0202): a presentation space associated
//! with it draws there as on any other. `DevCloseDC` ends the recording
//! and gives an `HMF` holding the picture and the description the device
//! context was opened with.
//!
//! The picture is one of the process's bitmaps, so it counts against the
//! process's bitmap pels ([`super::pm_types::MAX_PROCESS_BITMAP_PELS`]);
//! a program cannot select, delete or tag it (`is_own_page`). Handles
//! belong to their process and end with it.
//!
//! Nothing here is IBM's stored form (MO:DCA fields of GOCA orders): the
//! picture's own pels are all a metafile holds, until drawing orders are
//! recorded too (ADR-0212 decision 5). Unverified: the page's size, the
//! handles' values, the bounds, and which `DEVOPENSTRUC` field is the
//! description.

use std::collections::HashMap;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::{DeviceContext, WindowManager};

/// `OD_METAFILE` and `OD_METAFILE_NOQUERY` (`pmdev.h`): metafile device
/// contexts. Warpine opens both alike: a picture is recorded, and what a
/// program queries of the presentation space while recording is answered
/// as on any device.
pub const OD_METAFILE: u32 = 7;
pub const OD_METAFILE_NOQUERY: u32 = 9;

/// The metafile calls' errors (`pmerr.h`).
pub const PMERR_INV_HMF: u32 = 0x207E;
pub const PMERR_TOO_MANY_METAFILES_IN_USE: u32 = 0x2106;
pub const PMERR_INV_PLAY_METAFILE_OPTION: u32 = 0x20B8;

/// `GpiPlayMetaFile`'s options by their place in its array (`pmgpi.h`).
/// A picture has no segments, fonts or colour tables, so only the two
/// below are acted on; the others are taken and ignored.
const PMF_RESET: usize = 4;
const PMF_SUPPRESS: usize = 5;
/// `PMF_RESET`: the presentation space is reset before the metafile is
/// played (`RES_RESET`), or not (`RES_DEFAULT` 0, `RES_NORESET` 1).
const RES_RESET: u32 = 2;
/// `PMF_SUPPRESS`: the metafile is not drawn (`SUP_SUPPRESS`), or is
/// (`SUP_DEFAULT` 0, `SUP_NOSUPPRESS` 1).
const SUP_SUPPRESS: u32 = 2;
/// The most options taken: `PMF_PERPAGEINFOPTR` (12) is the last the
/// header names.
const MAX_PLAY_OPTIONS: u32 = 13;

/// A metafile's page in pels: the PDF printer's page (ADR-0202), A4 at 96
/// dots an inch.
pub const PAGE_CX: u32 = super::pmspl::PAGE_CX;
pub const PAGE_CY: u32 = super::pmspl::PAGE_CY;

/// The colour a recording starts as: white, as paper.
const PAGE_WHITE: u32 = 0x00FF_FFFF;

/// Most metafiles a process holds at once, recordings among them
/// (Warpine's own bound: each is a page of 3.5 MB of pels).
pub const MAX_METAFILES: usize = 64;

/// The first `HMF`: apart from `DevCloseDC`'s other answers (`DEV_ERROR`
/// 0, `DEV_OK` 1) and from the process's other handles.
const FIRST_HMF: u32 = 0x4D46_0001;

/// The longest description kept, in characters (the *PM Reference* gives
/// `GpiPlayMetaFile` a buffer of the program's length; 253 is the most
/// IBM's descriptor record holds).
pub const MAX_DESCRIPTION: usize = 253;

/// The index of `pszComment` in `DEVOPENSTRUC`, a metafile's description.
const DOP_COMMENT: u32 = 4;

/// A metafile: its picture, one of the process's bitmaps, and its
/// description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metafile {
    pub bitmap: u32,
    pub description: String,
}

/// A process's metafiles and the recordings still open.
#[derive(Debug, Default)]
pub struct Metafiles {
    /// Metafiles by `HMF`.
    files: HashMap<u32, Metafile>,
    /// The descriptions of open metafile device contexts, by `HDC`.
    recording: HashMap<u32, String>,
    next: u32,
}

impl Metafiles {
    /// Whether one more metafile or recording fits ([`MAX_METAFILES`]).
    pub fn room(&self) -> bool {
        self.files.len() + self.recording.len() < MAX_METAFILES
    }

    /// Note that device context `hdc` records, with `description`.
    pub fn begin(&mut self, hdc: u32, description: String) {
        self.recording.insert(hdc, description);
    }

    /// The description of recording `hdc`, which ends.
    pub fn end(&mut self, hdc: u32) -> String {
        self.recording.remove(&hdc).unwrap_or_default()
    }

    /// A handle for `file`.
    pub fn add(&mut self, file: Metafile) -> u32 {
        loop {
            let h = FIRST_HMF.wrapping_add(self.next);
            self.next = self.next.wrapping_add(1);
            if h >= FIRST_HMF && !self.files.contains_key(&h) {
                self.files.insert(h, file);
                return h;
            }
        }
    }

    pub fn get(&self, hmf: u32) -> Option<&Metafile> { self.files.get(&hmf) }

    pub fn remove(&mut self, hmf: u32) -> Option<Metafile> { self.files.remove(&hmf) }

    /// Whether bitmap `hbm` is a metafile's picture.
    pub fn holds_bitmap(&self, hbm: u32) -> bool {
        self.files.values().any(|f| f.bitmap == hbm)
    }

    pub fn len(&self) -> usize { self.files.len() }

    pub fn is_empty(&self) -> bool { self.files.is_empty() }
}

/// A white page bitmap for a metafile in `wm`; `None` past the process's
/// bitmap pels.
fn new_page(wm: &mut WindowManager) -> Option<u32> {
    use crate::gui::surface::{DrawOp, Mix, Surface};
    if !wm.bitmap_room(PAGE_CX, PAGE_CY) { return None; }
    let page = wm.create_bitmap(Surface::new(PAGE_CX, PAGE_CY), 24, 1);
    if let Some(b) = wm.bitmaps.get(&page) {
        b.surface.lock_or_recover().draw(DrawOp::Box { x1: 0, y1: 0, x2: PAGE_CX as i32 - 1, y2: PAGE_CY as i32 - 1,
                                                        color: PAGE_WHITE, fill: true, mix: Mix::Overpaint });
    }
    Some(page)
}

/// A surface with `source`'s pels.
fn copy_of(source: &crate::gui::surface::Surface) -> crate::gui::surface::Surface {
    let mut copy = crate::gui::surface::Surface::new(source.width, source.height);
    for y in 0..source.height as i32 {
        if let Some(row) = source.row_pels(y) { copy.put_row(y, &row); }
    }
    copy
}

impl super::Loader {
    /// DevCloseDC for a metafile device context whose page is `page`: the
    /// recording ends as a metafile, whose handle is the answer. Called
    /// with the device context already removed.
    pub(super) fn close_metafile_dc(wm: &mut WindowManager, hdc: u32, page: u32) -> u32 {
        let description = wm.metafiles.end(hdc);
        wm.metafiles.add(Metafile { bitmap: page, description })
    }

    /// DevOpenDC for a metafile: a white page to record on, and the
    /// description from the `DEVOPENSTRUC`'s `pszComment` (`count` fields
    /// at `pdop`) when it has one.
    pub(super) fn open_metafile_dc(&self, tid: u32, count: u32, pdop: u32) -> u32 {
        let description = if count > DOP_COMMENT && pdop != 0 {
            match self.guest_read::<u32>(pdop.wrapping_add(DOP_COMMENT * 4)) {
                Some(0) => String::new(),
                Some(psz) => self.read_guest_string(psz).chars().take(MAX_DESCRIPTION).collect(),
                None => { self.pm_error(tid, PMERR_INVALID_PARAMETERS); return DEV_ERROR; }
            }
        } else { String::new() };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.metafiles.room() { drop(wm); self.pm_error(tid, PMERR_TOO_MANY_METAFILES_IN_USE); return DEV_ERROR; }
        let Some(page) = new_page(&mut wm) else { drop(wm); self.pm_error(tid, PMERR_INSUFFICIENT_MEMORY); return DEV_ERROR; };
        let hdc = wm.open_dc(DeviceContext::Metafile(page));
        wm.metafiles.begin(hdc, description);
        hdc
    }

    /// GpiPlayMetaFile: the metafile's picture drawn into `hps`
    /// (`pm_bitmap::play_picture`). Of the `count` options at `options`,
    /// `PMF_RESET` resets the presentation space first and `PMF_SUPPRESS`
    /// leaves the picture out; a value neither knows fails. No segment is
    /// played (`*seg_count` 0), and the description goes into the
    /// `desc_len` bytes at `desc`, cut to fit and ended.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn gpi_play_metafile(&self, tid: u32, hps: u32, hmf: u32, count: u32, options: u32, seg_count: u32,
                                    desc_len: u32, desc: u32) -> u32 {
        let fail = |error: u32| { self.pm_error(tid, error); GPI_ERROR };
        if count > MAX_PLAY_OPTIONS || (count != 0 && options == 0) || desc_len > i32::MAX as u32 {
            return fail(PMERR_INV_LENGTH_OR_COUNT);
        }
        let mut given = [0u32; MAX_PLAY_OPTIONS as usize];
        for (i, slot) in given.iter_mut().take(count as usize).enumerate() {
            let Some(value) = self.guest_read::<u32>(options.wrapping_add(4 * i as u32)) else {
                return fail(PMERR_INV_LENGTH_OR_COUNT);
            };
            *slot = value;
        }
        if given[PMF_RESET] > RES_RESET || given[PMF_SUPPRESS] > SUP_SUPPRESS {
            return fail(PMERR_INV_PLAY_METAFILE_OPTION);
        }
        let (picture, text) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(codepage) = wm.ps_map.get(&hps).map(|ps| ps.codepage) else { drop(wm); return fail(PMERR_INV_HPS) };
            let Some(file) = wm.metafiles.get(hmf) else { drop(wm); return fail(PMERR_INV_HMF) };
            let found = (file.bitmap, super::codepage::cp_encode(&file.description, codepage));
            if given[PMF_RESET] == RES_RESET { super::pm_psstate::reset_ps(&mut wm, hps, GRES_ALL); }
            found
        };
        if desc != 0 && desc_len != 0 {
            let mut bytes = text;
            bytes.truncate(desc_len as usize - 1);
            bytes.push(0);
            if self.guest_write_bytes(desc, &bytes).is_none() { return fail(PMERR_INV_LENGTH_OR_COUNT); }
        }
        if seg_count != 0 && self.guest_write::<u32>(seg_count, 0).is_none() { return fail(PMERR_INV_LENGTH_OR_COUNT); }
        if given[PMF_SUPPRESS] == SUP_SUPPRESS { return GPI_OK; }
        self.play_picture(hps, picture, PAGE_WHITE)
    }

    /// A metafile call not built yet (ADR-0212 step 3): it fails.
    pub(super) fn metafile_stub(&self, tid: u32, ordinal: u32) -> u32 {
        log::warn!("[STUB] PMGPI.{ordinal}: metafiles are not stored yet");
        self.pm_error(tid, PMERR_INV_HMF);
        GPI_ERROR
    }

    /// GpiCopyMetaFile: a second metafile with the same picture and
    /// description; `GPI_ERROR` (0) for a handle that is none
    /// (`PMERR_INV_HMF`) or past the process's bounds.
    pub(super) fn gpi_copy_metafile(&self, tid: u32, hmf: u32) -> u32 {
        // The picture is copied after the window manager's lock.
        let (source, description) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(file) = wm.metafiles.get(hmf) else { drop(wm); self.pm_error(tid, PMERR_INV_HMF); return 0; };
            let Some(bitmap) = wm.bitmaps.get(&file.bitmap) else { drop(wm); self.pm_error(tid, PMERR_INV_HMF); return 0; };
            (bitmap.surface.clone(), file.description.clone())
        };
        let copy = copy_of(&source.lock_or_recover());
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.metafiles.room() { drop(wm); self.pm_error(tid, PMERR_TOO_MANY_METAFILES_IN_USE); return 0; }
        if !wm.bitmap_room(copy.width, copy.height) { drop(wm); self.pm_error(tid, PMERR_INSUFFICIENT_MEMORY); return 0; }
        let bitmap = wm.create_bitmap(copy, 24, 1);
        wm.metafiles.add(Metafile { bitmap, description })
    }

    /// GpiDeleteMetaFile: the metafile and its picture go; `FALSE` for a
    /// handle that is none (`PMERR_INV_HMF`).
    pub(super) fn gpi_delete_metafile(&self, tid: u32, hmf: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        match wm.metafiles.remove(hmf) {
            Some(file) => { wm.remove_bitmap(file.bitmap); GPI_OK }
            None => { drop(wm); self.pm_error(tid, PMERR_INV_HMF); GPI_ERROR }
        }
    }
}
