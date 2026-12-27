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
use super::guest_ptr::GuestPtr;
use super::metafile_codec::Picture;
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
pub const PMERR_DOSOPEN_FAILURE: u32 = 0x2024;
pub const PMERR_INV_METAFILE: u32 = 0x209D;
pub const PMERR_INV_METAFILE_LENGTH: u32 = 0x209E;
pub const PMERR_INV_METAFILE_OFFSET: u32 = 0x209F;
pub const PMERR_METAFILE_LIMIT_EXCEEDED: u32 = 0x20DA;
pub const PMERR_METAFILE_IN_USE: u32 = 0x20D9;

/// The longest stored form kept with its metafile between calls (a page
/// of drawing stores in far less); a longer one is encoded at each call.
const MAX_KEPT_STORED: usize = 256 * 1024;

/// The most pels of a clipboard metafile another program put there that
/// a reader builds: a page and a little more. The clipboard's bytes are
/// few, but a picture of one colour of any size fits in them, and every
/// program that opens the clipboard would build it (code review
/// 2026-12-19).
const MAX_CLIP_PELS: u64 = 1024 * 1024;

/// The most bytes of stored bits being set a process holds over all its
/// metafiles (`PMERR_METAFILE_LIMIT_EXCEEDED` past it).
const MAX_PENDING_BYTES: usize = 2 * super::metafile_codec::MAX_STORED_LEN;

/// `GpiSaveMetaFile`'s open: a new file, never replacing one (`DosOpen`'s
/// `OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS`).
const SAVE_OPEN_FLAGS: u32 = 0x10;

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

/// A metafile's page in pels: A4 at 96 dots an inch (ADR-0212), whatever
/// paper the PDF printer has.
pub const PAGE_CX: u32 = 794;
pub const PAGE_CY: u32 = 1123;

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
    /// The stored bits a program set (`GpiSetMetaFileBits`), kept as it
    /// wrote them so that a transfer in parts writes into its own bytes
    /// (code review 2026-12-19: written into the picture encoded anew,
    /// the parts of one stream met another's). While they are no whole
    /// metafile the picture stays as it was.
    pub pending: Option<Vec<u8>>,
    /// Whether `pending` is a whole metafile: the picture's.
    pub whole: bool,
    /// The picture's stored form, kept once it was encoded when it is
    /// short ([`MAX_KEPT_STORED`]): a metafile's picture never changes
    /// but as a whole, with this.
    pub stored: Option<Vec<u8>>,
}

impl Metafile {
    /// A metafile of picture `bitmap`.
    pub fn new(bitmap: u32, description: String) -> Self {
        Metafile { bitmap, description, pending: None, whole: false, stored: None }
    }
}

/// A process's metafiles and the recordings still open.
#[derive(Debug, Default)]
pub struct Metafiles {
    /// Metafiles by `HMF`.
    files: HashMap<u32, Metafile>,
    /// The descriptions of open metafile device contexts, by `HDC`.
    recording: HashMap<u32, String>,
    next: u32,
    /// The session's clipboard metafile in its stored form, as this
    /// process last gave or read it (empty: none): what a later read is
    /// compared with, to tell another program's change.
    pub clip_bits: Vec<u8>,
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

    pub fn get_mut(&mut self, hmf: u32) -> Option<&mut Metafile> { self.files.get_mut(&hmf) }

    /// The bytes of stored bits being set, over every metafile but `hmf`.
    pub fn pending_bytes_but(&self, hmf: u32) -> usize {
        self.files.iter().filter(|&(&h, _)| h != hmf).filter_map(|(_, f)| f.pending.as_ref()).map(Vec::len).sum()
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

/// `description` in code page `codepage` for a buffer of `room` bytes: cut
/// to whole characters with its ending zero, nothing for no room (code
/// review 2026-12-19: cut by bytes, a double-byte character was halved).
fn cut_description(description: &str, codepage: u32, room: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if room == 0 { return out; }
    let mut one = [0u8; 4];
    for c in description.chars() {
        let bytes = super::codepage::cp_encode(c.encode_utf8(&mut one), codepage);
        if out.len() + bytes.len() > room - 1 { break; }
        out.extend_from_slice(&bytes);
    }
    out.push(0);
    out
}

/// Metafile `hmf` of `wm` and its picture go, if it is one.
fn drop_metafile(wm: &mut WindowManager, hmf: u32) {
    if let Some(file) = wm.metafiles.remove(hmf) { wm.remove_bitmap(file.bitmap); }
}

/// A bitmap of `picture` in `wm`; `None` past the process's bitmap pels.
fn picture_bitmap(wm: &mut WindowManager, picture: &Picture) -> Option<u32> {
    use crate::gui::surface::Surface;
    if !wm.bitmap_room(picture.width, picture.height) { return None; }
    let mut surface = Surface::new(picture.width, picture.height);
    if (surface.width, surface.height) != (picture.width, picture.height) { return None; }
    // The picture's rows count from the top, PM's from the bottom.
    for (row, pels) in picture.pels.chunks_exact(picture.width as usize).enumerate() {
        surface.put_row(picture.height as i32 - 1 - row as i32, pels);
    }
    Some(wm.create_bitmap(surface, 24, 1))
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
        wm.metafiles.add(Metafile::new(page, description))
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
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(codepage) = wm.ps_map.get(&hps).map(|ps| ps.codepage) else { drop(wm); return fail(PMERR_INV_HPS) };
            let Some(file) = wm.metafiles.get(hmf) else { drop(wm); return fail(PMERR_INV_HMF) };
            let room = if desc == 0 { 0 } else { desc_len as usize };
            (file.bitmap, cut_description(&file.description, codepage, room))
        };
        // The outputs first: a call that fails on them has reset nothing.
        if !text.is_empty() && self.guest_write_bytes(desc, &text).is_none() { return fail(PMERR_INVALID_PARAMETERS); }
        if seg_count != 0 && self.guest_write::<u32>(seg_count, 0).is_none() { return fail(PMERR_INVALID_PARAMETERS); }
        if given[PMF_RESET] == RES_RESET {
            super::pm_psstate::reset_ps(&mut self.shared.window_mgr.lock_or_recover(), hps, GRES_ALL);
        }
        if given[PMF_SUPPRESS] == SUP_SUPPRESS { return GPI_OK; }
        self.play_picture(hps, picture, PAGE_WHITE)
    }

    /// Metafile `hmf` in its stored form (`metafile_codec`): the bits a
    /// program is setting while they are no whole metafile, else the
    /// picture encoded, after the window manager's lock.
    ///
    /// `whole`: bits being set are no metafile (`PMERR_INV_METAFILE`),
    /// asked in the same look at the table as the picture is taken (code
    /// review 2026-12-19: asked apart, another thread's bits came between).
    fn stored_metafile(&self, hmf: u32, whole: bool) -> Result<Vec<u8>, u32> {
        let (surface, description, bitmap) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let file = wm.metafiles.get(hmf).ok_or(PMERR_INV_HMF)?;
            match &file.pending {
                Some(_) if whole && !file.whole => return Err(PMERR_INV_METAFILE),
                Some(pending) => return Ok(pending.clone()),
                None => {}
            }
            if let Some(stored) = &file.stored { return Ok(stored.clone()); }
            (wm.bitmaps.get(&file.bitmap).ok_or(PMERR_INV_HMF)?.surface.clone(), file.description.clone(), file.bitmap)
        };
        let picture = {
            let s = surface.lock_or_recover();
            // Rows from the top: PM's rows count from the bottom.
            let pels = (0..s.height as i32).rev().filter_map(|y| s.row_pels(y)).flatten().collect();
            Picture { width: s.width, height: s.height, pels, description }
        };
        let stored = super::metafile_codec::encode(&picture).ok_or(PMERR_INV_METAFILE)?;
        if stored.len() <= MAX_KEPT_STORED {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // Still the picture that was encoded.
            if let Some(file) = wm.metafiles.get_mut(hmf).filter(|f| f.bitmap == bitmap && f.pending.is_none()) {
                file.stored = Some(stored.clone());
            }
        }
        Ok(stored)
    }

    /// GpiQueryMetaFileLength: the stored form's length in bytes;
    /// `GPI_ALTERROR` for a handle that is none.
    pub(super) fn gpi_query_metafile_length(&self, tid: u32, hmf: u32) -> u32 {
        match self.stored_metafile(hmf, false) {
            Ok(bytes) => bytes.len() as u32,
            Err(error) => { self.pm_error(tid, error); GPI_ALTERROR as u32 }
        }
    }

    /// GpiQueryMetaFileBits: `length` bytes of the stored form from
    /// `offset` into `buffer`; both must lie within it. The buffer is
    /// written where the program has it, however long (round thirty-six).
    pub(super) fn gpi_query_metafile_bits(&self, tid: u32, hmf: u32, offset: u32, length: u32, buffer: GuestPtr) -> u32 {
        let fail = |error: u32| { self.pm_error(tid, error); GPI_ERROR };
        let bytes = match self.stored_metafile(hmf, false) {
            Ok(bytes) => bytes,
            Err(error) => return fail(error),
        };
        let Some(rest) = bytes.get(offset as usize..) else { return fail(PMERR_INV_METAFILE_OFFSET) };
        let Some(part) = rest.get(..length as usize) else { return fail(PMERR_INV_METAFILE_LENGTH) };
        if self.write_bytes_at(buffer, part).is_none() { return fail(PMERR_INV_METAFILE_LENGTH); }
        GPI_OK
    }

    /// GpiSetMetaFileBits: `length` bytes at `buffer` written into the
    /// stored form at `offset`, which grows to hold them. The bits are
    /// kept as written from the first call on (a transfer in parts),
    /// bounded per metafile and per process; whenever they are a whole
    /// metafile from their start, they become the picture and the
    /// description, and until then the picture stays. The buffer is read
    /// where the program has it (round thirty-six).
    pub(super) fn gpi_set_metafile_bits(&self, tid: u32, hmf: u32, offset: u32, length: u32, buffer: GuestPtr) -> u32 {
        use super::metafile_codec::{decode, stored_len, MAX_STORED_LEN};
        let fail = |error: u32| { self.pm_error(tid, error); GPI_ERROR };
        if offset as usize > MAX_STORED_LEN { return fail(PMERR_INV_METAFILE_OFFSET); }
        let end = offset as usize + length.min(MAX_STORED_LEN as u32 + 1) as usize;
        if end > MAX_STORED_LEN { return fail(PMERR_INV_METAFILE_LENGTH); }
        // The handle first: no buffer is read for a metafile that is none.
        let mut bits = match self.stored_metafile(hmf, false) {
            Ok(bits) => bits,
            Err(error) => return fail(error),
        };
        let Some(given) = self.read_bytes_at(buffer, length as usize) else { return fail(PMERR_INV_METAFILE_LENGTH) };
        if bits.len() < end { bits.resize(end, 0); }
        bits[offset as usize..end].copy_from_slice(&given);
        // Decoded after the lock: a picture's inflate takes its time. What
        // lies past a whole metafile's length is dropped.
        let whole = stored_len(&bits).filter(|&len| len <= bits.len()).and_then(|len| decode(&bits[..len]).ok().map(|p| (len, p)));
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(old) = wm.metafiles.get(hmf).map(|f| f.bitmap) else { drop(wm); return fail(PMERR_INV_HMF) };
        if let Some((len, _)) = &whole { bits.truncate(*len); }
        if wm.metafiles.pending_bytes_but(hmf) + bits.len() > MAX_PENDING_BYTES {
            drop(wm);
            return fail(PMERR_METAFILE_LIMIT_EXCEEDED);
        }
        match whole {
            Some((_, picture)) => {
                // The new picture's room is asked while the old one is
                // still counted: never more than the bound, at times less.
                let Some(bitmap) = picture_bitmap(&mut wm, &picture) else { drop(wm); return fail(PMERR_METAFILE_LIMIT_EXCEEDED) };
                wm.remove_bitmap(old);
                if let Some(file) = wm.metafiles.get_mut(hmf) {
                    *file = Metafile { pending: Some(bits), whole: true, ..Metafile::new(bitmap, picture.description) };
                }
            }
            None => {
                if let Some(file) = wm.metafiles.get_mut(hmf) {
                    file.pending = Some(bits);
                    file.whole = false;
                    file.stored = None;
                }
            }
        }
        GPI_OK
    }

    /// GpiSaveMetaFile: the metafile written to the new file `name`, in
    /// Warpine's stored form; the handle is then deleted, as the *PM
    /// Reference* says. A file that exists is not replaced
    /// (`PMERR_DOSOPEN_FAILURE`), bits half set are no metafile to save
    /// (`PMERR_INV_METAFILE`), and the clipboard's metafile is the
    /// clipboard's (`PMERR_METAFILE_IN_USE`).
    pub(super) fn gpi_save_metafile(&self, tid: u32, hmf: u32, name: u32) -> u32 {
        use super::vfs::{FileAttribute, OpenFlags, OpenMode, SharingMode};
        let fail = |error: u32| { self.pm_error(tid, error); GPI_ERROR };
        if self.clipboard_holds(hmf) { return fail(PMERR_METAFILE_IN_USE); }
        let bytes = match self.stored_metafile(hmf, true) {
            Ok(bytes) => bytes,
            Err(error) => return fail(error),
        };
        if name == 0 { return fail(PMERR_DOSOPEN_FAILURE); }
        let name = self.read_guest_string(name);
        let (handle, target, name) = {
            // Resolved once: a write that fails removes the file it made,
            // not one of that name another thread's directory change
            // points to (code review 2026-12-19).
            let name = self.shared.drive_mgr.lock_or_recover().qualified_name(&name);
            let Ok(name) = name else { return fail(PMERR_DOSOPEN_FAILURE) };
            match super::vfs::open_file_then(&self.shared.drive_mgr, &name, OpenMode::WriteOnly, SharingMode::DenyReadWrite,
                                             OpenFlags::from_raw(SAVE_OPEN_FLAGS), FileAttribute::NORMAL,
                                             |dm, h| (h, dm.io_target(h))) {
                Ok(((h, target), _)) => (h, target, name),
                Err(e) => { log::debug!("  GpiSaveMetaFile: {name}: {e:?}"); return fail(PMERR_DOSOPEN_FAILURE); }
            }
        };
        // Every byte, or the file goes (a short write on a full disk).
        let written = target.is_ok_and(|t| {
            let mut at = 0;
            while at < bytes.len() {
                match t.write(&bytes[at..]) {
                    Ok(n) if n > 0 => at += n,
                    _ => return false,
                }
            }
            true
        });
        {
            let mut dm = self.shared.drive_mgr.lock_or_recover();
            let _ = dm.close_file(handle);
            if !written {
                let _ = dm.delete_file(&name);
                drop(dm);
                return fail(PMERR_DOSOPEN_FAILURE);
            }
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(file) = wm.metafiles.remove(hmf) { wm.remove_bitmap(file.bitmap); }
        GPI_OK
    }

    /// GpiLoadMetaFile: a metafile from file `name`, which holds
    /// Warpine's stored form (IBM's metafiles are `PMERR_INV_METAFILE`);
    /// 0 when it fails.
    pub(super) fn gpi_load_metafile(&self, tid: u32, name: u32) -> u32 {
        let fail = |error: u32| { self.pm_error(tid, error); 0 };
        if name == 0 { return fail(PMERR_DOSOPEN_FAILURE); }
        if !self.shared.window_mgr.lock_or_recover().metafiles.room() { return fail(PMERR_TOO_MANY_METAFILES_IN_USE); }
        let name = self.read_guest_string(name);
        let bytes = match super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, &name, super::metafile_codec::MAX_STORED_LEN) {
            Ok(bytes) => bytes,
            Err(e) => { log::debug!("  GpiLoadMetaFile: {name}: {e:?}"); return fail(PMERR_DOSOPEN_FAILURE); }
        };
        let picture = match super::metafile_codec::decode(&bytes) {
            Ok(picture) => picture,
            Err(refusal) => { log::debug!("  GpiLoadMetaFile: {name}: {refusal:?}"); return fail(PMERR_INV_METAFILE); }
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.metafiles.room() { drop(wm); return fail(PMERR_TOO_MANY_METAFILES_IN_USE); }
        let Some(bitmap) = picture_bitmap(&mut wm, &picture) else { drop(wm); return fail(PMERR_METAFILE_LIMIT_EXCEEDED) };
        wm.metafiles.add(Metafile::new(bitmap, picture.description))
    }

    /// `WinSetClipbrdData(CF_METAFILE)`: metafile `hmf` is the clipboard's
    /// now, here and, in its stored form, for the session's other
    /// programs (the desktop server keeps the bits; a metafile stored
    /// longer than the protocol carries stays with this program). The
    /// clipboard owns the handle from here on and frees the one it held.
    /// `false` for a handle that is none. Not under the window manager's
    /// lock.
    pub(super) fn clipboard_set_metafile(&self, tid: u32, hmf: u32) -> bool {
        use crate::desktop::proto::{WinCall, WinReply, MAX_CLIP_METAFILE, SERVER_ADDRESS};
        let bits = match self.stored_metafile(hmf, true) {
            Ok(bits) if bits.len() <= MAX_CLIP_METAFILE => bits,
            Ok(bits) => {
                log::debug!("  a clipboard metafile of {} bytes stays with its program", bits.len());
                Vec::new()
            }
            Err(error) => { self.pm_error(tid, error); return false; }
        };
        // A package's process that is not active is refused, and keeps
        // the metafile to itself, as its text: what the session holds is
        // then what it held, so the bits known of it stay (code review
        // 2026-12-19: recorded as sent, the next read took the session's
        // older metafile for a change and freed this one).
        let taken = match self.shared.desktop_link.get() {
            Some(link) => match link.call(SERVER_ADDRESS, WinCall::ClipboardSetMetafile { bits: bits.clone() }) {
                Some(WinReply::Value(serial)) => Some(Some(serial)),
                _ => None,
            },
            None => Some(None),
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(old) = wm.clipboard.insert(CF_METAFILE, hmf).filter(|&old| old != hmf) { drop_metafile(&mut wm, old); }
        if let Some(serial) = taken {
            wm.metafiles.clip_bits = bits;
            if let Some(s) = serial { (wm.clipboard_serials.1, wm.clipboard_own.1) = (s, s); }
        }
        true
    }

    /// Whether `hmf` is the metafile the clipboard owns.
    fn clipboard_holds(&self, hmf: u32) -> bool {
        hmf != 0 && self.shared.window_mgr.lock_or_recover().clipboard.get(&CF_METAFILE) == Some(&hmf)
    }

    /// `WinSetClipbrdData(CF_METAFILE)` with no handle: the clipboard's
    /// metafile goes, here (its handle freed) and for the session. Not
    /// under the window manager's lock.
    pub(super) fn clipboard_empty_metafile(&self) {
        use crate::desktop::proto::{WinCall, WinReply, SERVER_ADDRESS};
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if let Some(old) = wm.clipboard.remove(&CF_METAFILE) { drop_metafile(&mut wm, old); }
            wm.clipboard_info.remove(&CF_METAFILE);
            wm.metafiles.clip_bits.clear();
        }
        let reply = self.shared.desktop_link.get()
            .and_then(|link| link.call(SERVER_ADDRESS, WinCall::ClipboardSetMetafile { bits: Vec::new() }));
        if let Some(WinReply::Value(serial)) = reply {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            (wm.clipboard_serials.1, wm.clipboard_own.1) = (serial, serial);
        }
    }

    /// `WinEmptyClipbrd`: the clipboard's metafile freed, and the session's
    /// clipboard emptied, its text too (round ten K2: the text stayed for
    /// the other programs). Before the clipboard's own tables are
    /// cleared; not under the window manager's lock.
    pub(super) fn clipboard_empty(&self) {
        use crate::desktop::proto::{WinCall, WinReply, SERVER_ADDRESS};
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if let Some(old) = wm.clipboard.remove(&CF_METAFILE) { drop_metafile(&mut wm, old); }
            wm.clipboard_info.remove(&CF_METAFILE);
            wm.metafiles.clip_bits.clear();
        }
        let reply = self.shared.desktop_link.get().and_then(|link| link.call(SERVER_ADDRESS, WinCall::ClipboardEmpty));
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(WinReply::Serials { text, metafile }) = reply {
            (wm.clipboard_serials, wm.clipboard_own) = ((text, metafile), (text, metafile));
            wm.clipboard_text.clear();
            // The GUI thread remembers it as its own, as a text that is set.
            if let Some(tx) = &wm.gui_tx { let _ = tx.send(crate::gui::GUIMessage::SetClipboardText(String::new())); }
        }
    }

    /// `WinOpenClipbrd`, once the session's metafile serial moved: the
    /// session's clipboard metafile read from the desktop server, which
    /// replaces the clipboard's here, as a metafile of this process made
    /// from the bits (none when they are no metafile, or past the
    /// process's bounds; round ten K2: compared by bytes, an emptied
    /// clipboard and a metafile too long for the server's both read as
    /// none, and this process kept its own). Nothing without a server,
    /// or when it refuses. Whether it is settled: `false` when the
    /// metafile could not be read or made now, to be tried again at the
    /// next open. Not under the window manager's lock.
    pub(super) fn clipboard_fetch_metafile(&self) -> bool {
        use crate::desktop::proto::{WinCall, WinReply, SERVER_ADDRESS};
        let Some(link) = self.shared.desktop_link.get() else { return true };
        let Some(WinReply::Bytes(bits)) = link.call(SERVER_ADDRESS, WinCall::ClipboardGetMetafile) else { return false };
        // Decoded after the lock, and only a picture of a page's size or
        // so: every reader of the clipboard builds it.
        let small = super::metafile_codec::claimed_pels(&bits).is_some_and(|pels| pels <= MAX_CLIP_PELS);
        let picture = if small { super::metafile_codec::decode(&bits).ok() } else { None };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(old) = wm.clipboard.remove(&CF_METAFILE) { drop_metafile(&mut wm, old); }
        wm.clipboard_info.remove(&CF_METAFILE);
        // Without room now, the bits stay unknown: the next open tries
        // again.
        // Bits that are no metafile Warpine builds are settled as none;
        // without room now, the next open tries again.
        let Some(picture) = picture else { wm.metafiles.clip_bits = bits; return true };
        if !wm.metafiles.room() { return false; }
        let Some(bitmap) = picture_bitmap(&mut wm, &picture) else { return false };
        wm.metafiles.clip_bits = bits;
        let hmf = wm.metafiles.add(Metafile::new(bitmap, picture.description));
        wm.clipboard.insert(CF_METAFILE, hmf);
        wm.clipboard_info.insert(CF_METAFILE, CFI_HANDLE);
        true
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
        // Bits half set are not copied: a copy is the picture.
        let copy = copy_of(&source.lock_or_recover());
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.metafiles.room() { drop(wm); self.pm_error(tid, PMERR_TOO_MANY_METAFILES_IN_USE); return 0; }
        if !wm.bitmap_room(copy.width, copy.height) { drop(wm); self.pm_error(tid, PMERR_INSUFFICIENT_MEMORY); return 0; }
        let bitmap = wm.create_bitmap(copy, 24, 1);
        wm.metafiles.add(Metafile::new(bitmap, description))
    }

    /// GpiDeleteMetaFile: the metafile and its picture go; `FALSE` for a
    /// handle that is none (`PMERR_INV_HMF`).
    pub(super) fn gpi_delete_metafile(&self, tid: u32, hmf: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // The clipboard's metafile is the clipboard's to free (code
        // review 2026-12-19: deleted, it left a dead handle there).
        if hmf != 0 && wm.clipboard.get(&CF_METAFILE) == Some(&hmf) && wm.metafiles.get(hmf).is_some() {
            drop(wm);
            self.pm_error(tid, PMERR_METAFILE_IN_USE);
            return GPI_ERROR;
        }
        match wm.metafiles.remove(hmf) {
            Some(file) => { wm.remove_bitmap(file.bitmap); GPI_OK }
            None => { drop(wm); self.pm_error(tid, PMERR_INV_HMF); GPI_ERROR }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round thirty-six: a WE program's metafile bits go where it has
    /// them, past the 1 MB a copy below 4 GB may take: set and read back
    /// in 1.5 MB, both buffers in the reservation area.
    #[test]
    fn metafile_bits_longer_than_a_copy_lie_in_the_area() {
        use crate::loader::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE};
        const LEN: usize = 0x18_0000;
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(2 * LEN as u64, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let bits: Vec<u8> = (0..LEN).map(|i| (i % 251) as u8).collect();
        l.write_bytes_at(GuestPtr::wide(at), &bits).unwrap();
        let hmf = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let page = new_page(&mut wm).expect("a page");
            wm.metafiles.add(Metafile::new(page, String::new()))
        };
        assert!(LEN > super::super::guest_ptr::THROUGH_LOW_MAX as usize);
        assert_eq!(l.gpi_set_metafile_bits(1, hmf, 0, LEN as u32, GuestPtr::wide(at)), GPI_OK);
        let back = GuestPtr::wide(at + LEN as u64);
        assert_eq!(l.gpi_query_metafile_bits(1, hmf, 0, LEN as u32, back), GPI_OK);
        assert_eq!(l.read_bytes_at(back, LEN).unwrap(), bits);
        // Past the memory: the call fails, as for a buffer that is none.
        assert_eq!(l.gpi_query_metafile_bits(1, hmf, 0, LEN as u32, GuestPtr::wide(at + LEN as u64 + 0x1000)), GPI_ERROR);
    }

    /// Code review 2026-12-19: a description is cut between characters.
    #[test]
    fn a_description_is_cut_to_whole_characters() {
        const UTF8: u32 = 1208;
        assert_eq!(cut_description("Grö", UTF8, 16), b"Gr\xC3\xB6\0");
        assert_eq!(cut_description("Grö", UTF8, 5), b"Gr\xC3\xB6\0");
        assert_eq!(cut_description("Grö", UTF8, 4), b"Gr\0", "no half of the ö");
        assert_eq!(cut_description("Grö", UTF8, 1), b"\0");
        assert_eq!(cut_description("Grö", UTF8, 0), b"");
        assert_eq!(cut_description("日本", 932, 4), [0x93, 0xFA, 0], "one double-byte character and the zero");
        assert_eq!(cut_description("", 850, 8), b"\0");
    }
}
