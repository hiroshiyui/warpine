// SPDX-License-Identifier: GPL-3.0-or-later

//! Printing: the PMSPL spooler and the printer side of PMGPI's device
//! contexts, with one printer: Warpine's PDF printer (ADR-0202, ADR-0238).
//!
//! * The enumerations (`SplEnumQueue`, `SplEnumPrinter`, `SplEnumDevice`,
//!   `SplEnumDriver`, `SplEnumPort`, `SplEnumQueueProcessor`) and queries
//!   (`SplQueryQueue`, `SplQueryDevice`) tell of it, its queue, port, driver
//!   and queue processor: the records are `spl_records.rs`'s. A computer
//!   name (a network spooler) is `NERR_InvalidComputer` (unverified:
//!   Warpine has no network spooler).
//! * `SplQmOpen` opens the queue for a job of raw data, which `SplQmWrite`
//!   adds to and `SplQmEndDoc` writes as it is, as `DEVESC_RAWDATA` does for
//!   a printer DC. Data in the spool format (`PM_Q_STD`) is refused: that
//!   format is not published. Another queue is `PMERR_SPL_QUEUE_NOT_FOUND`,
//!   a handle `SplQmOpen` did not give `PMERR_SPL_INV_HSPL`.
//! * `DevOpenDC(OD_QUEUED / OD_DIRECT)` opens the PDF printer (ADR-0202):
//!   a page bitmap its presentation spaces draw into, and a job of pages
//!   that `DevEscape`'s document escapes make and `DEVESC_ENDDOC` writes as
//!   a PDF file in `C:\SPOOL` (`print_pdf.rs`). The page's size is that of
//!   the paper its job properties name (`DEVOPENSTRUC.pdriv`, ADR-0238,
//!   `print_forms.rs`), which `DevQueryCaps` and `DevQueryHardcopyCaps`
//!   tell. `OD_INFO` naming the printer gives its values without a page.
//! * `DevEscape` with a code nothing implements is `DEVESC_NOTIMPLEMENTED`,
//!   with `PMERR_ESC_CODE_NOT_SUPPORTED` left; so is every one on Warpine's
//!   other device contexts (memory, information, window), but that the
//!   printer's information one tells which the printer has. A code outside
//!   the published ranges is `PMERR_INV_ESC_CODE`.
//! * `DevPostDeviceModes` (the driver's job properties and their dialog) is
//!   `pm_jobdlg.rs`'s.
//!
//! The error values come from `<pmerr.h>` / `<bseerr.h>`; which ones the
//! real spooler returns where the IBM references are silent is marked
//! unverified above.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::pm_types::DeviceContext;
use super::print_forms::{self, Given, JobProps};
use super::spl_records::{records, Records, SplObject, PDF_QUEUE};
use super::Loader;

// ── Return values and errors (<pmspl.h>, <pmerr.h>, <pmdev.h>) ──────────────

/// `SPL_ERROR`: a failed `SplQm*` call (FALSE / NULL handle).
pub const SPL_ERROR: u32 = 0;
/// `NERR_BASE + 50`: no such queue.
#[allow(non_upper_case_globals)]
pub const NERR_QNotFound: u32 = 2150;
/// `NERR_BASE + 52`: no such print device.
#[allow(non_upper_case_globals)]
pub const NERR_DestNotFound: u32 = 2152;
/// `NERR_BASE + 251`: the computer name is not valid (no network spooler).
#[allow(non_upper_case_globals)]
pub const NERR_InvalidComputer: u32 = 2351;
/// `PMERR_SPL_INV_HSPL`: not a spooler handle.
pub const PMERR_SPL_INV_HSPL: u32 = 0x4005;
/// `PMERR_SPL_QUEUE_NOT_FOUND`: the queue named does not exist.
pub const PMERR_SPL_QUEUE_NOT_FOUND: u32 = 0x4024;
/// `PMERR_SPL_NO_DATA`: a job of nothing.
const PMERR_SPL_NO_DATA: u32 = 0x400D;
/// `PMERR_SPL_INV_DATATYPE`: a data type the queue does not take.
const PMERR_SPL_INV_DATATYPE: u32 = 0x400F;
/// `PMERR_SPL_INV_LENGTH_OR_COUNT`: a count outside the call's bounds.
const PMERR_SPL_INV_LENGTH_OR_COUNT: u32 = 0x401A;
/// `PMERR_SPL_NO_DISK_SPACE`: the spool file could not be written, or the
/// job is past Warpine's bounds.
const PMERR_SPL_NO_DISK_SPACE: u32 = 0x4006;
/// `PMERR_STARTDOC_NOT_ISSUED`, `PMERR_ENDDOC_NOT_ISSUED`: a call before the
/// document began, or while one is open.
const PMERR_STARTDOC_NOT_ISSUED: u32 = 0x2104;
const PMERR_ENDDOC_NOT_ISSUED: u32 = 0x210B;
/// `PMERR_DRIVER_NOT_FOUND`: no such presentation driver.
pub const PMERR_DRIVER_NOT_FOUND: u32 = 0x2026;
/// `PMERR_INV_DC_TYPE`: a `DevOpenDC` type Warpine does not open.
pub const PMERR_INV_DC_TYPE: u32 = 0x2060;
/// `DPDM_ERROR`: `DevPostDeviceModes` failed.
pub const DPDM_ERROR: i32 = -1;
/// `OD_QUEUED` / `OD_DIRECT`: printer device contexts.
pub const OD_QUEUED: u32 = 2;
pub const OD_DIRECT: u32 = 5;
/// DevEscape results (IBM *Presentation Manager Programming Reference*;
/// the Open Watcom headers do not define them): the escape failed, or the
/// device does not implement it.
pub const DEVESC_ERROR: i32 = -1;
pub const DEVESC_NOTIMPLEMENTED: i32 = 0;

// ── The PDF printer (ADR-0202) ────────────────────────────────────────────────

/// The escapes the PDF printer serves (`<pmdev.h>`).
pub const DEVESC_QUERYESCSUPPORT: u32 = 0;
pub const DEVESC_STARTDOC: u32 = 8150;
pub const DEVESC_ENDDOC: u32 = 8151;
pub const DEVESC_ABORTDOC: u32 = 8153;
pub const DEVESC_NEWFRAME: u32 = 16300;
pub const DEVESC_RAWDATA: u32 = 16303;
/// The last code a driver may have an escape for (its own begin at 32768).
const LAST_ESCAPE: u32 = 65535;
/// The errors of `DevEscape` (`<pmerr.h>`).
const PMERR_ESC_CODE_NOT_SUPPORTED: u32 = 0x202B;
const PMERR_INV_ESC_CODE: u32 = 0x206D;
const PMERR_INV_ESCAPE_DATA: u32 = 0x206E;
/// `DEV_OK` (`<pmdev.h>`): an escape that worked.
pub const DEV_OK_ESC: i32 = 1;
/// Where its jobs go: OS/2's spool path.
pub const SPOOL_DIR: &str = "C:\\SPOOL";
/// The driver name of the display's own device contexts, which an
/// `OD_INFO` one may name (`<pmdev.h>`'s `DISPLAY`).
const DISPLAY_DRIVER: &str = "DISPLAY";
/// `PMERR_INV_DRIVER_NAME`: `DevOpenDC` with a driver Warpine lacks;
/// `PMERR_INV_DRIVER_DATA`: job properties of another driver.
pub const PMERR_INV_DRIVER_NAME: u32 = 0x2067;
pub const PMERR_INV_DRIVER_DATA: u32 = 0x2066;
/// `PMERR_INV_FORMS_CODE`: `DevQueryHardcopyCaps` from a form past the last.
pub const PMERR_INV_FORMS_CODE: u32 = 0x2076;
/// `DQHC_ERROR`: `DevQueryHardcopyCaps` failed.
pub const DQHC_ERROR: i32 = -1;
/// `HCINFO.flAttributes`: the form of the device context's own job
/// properties, or one a job may choose.
const HCAPS_CURRENT: u32 = 1;
const HCAPS_SELECTABLE: u32 = 2;
/// `HCINFO` (`<pmdev.h>`): the form's name, then nine `LONG`s.
const HCINFO_NAME: usize = 32;
pub const HCINFO_LEN: usize = HCINFO_NAME + 9 * 4;
/// Most pages, and bytes of their items, a job holds (Warpine's bounds).
pub const MAX_JOB_PAGES: usize = 1000;
pub const MAX_JOB_BYTES: usize = 64 << 20;
/// Most bytes the finished pages and raw data of a process's jobs hold
/// together, and most printer DCs it has open: the page each draws on holds
/// up to 8 MB of items beside its pels (`page_record.rs`), so these can
/// come to as much again.
pub const MAX_PROCESS_JOB_BYTES: usize = 256 << 20;
const MAX_PRINTER_DCS: usize = 32;
/// Most spool file numbers tried for a new file (job numbers are
/// `USHORT`s).
const MAX_SPOOL_TRIES: u32 = u16::MAX as u32;
/// The bytes one `SplQmWrite` gives (the reference's bounds).
const MAX_QM_WRITE: i32 = 65535;
/// The data type `SplQmOpen` refuses: OS/2's own spool format.
const STANDARD_DATA: &str = "PM_Q_STD";
/// `DEVOPENSTRUC.pszDataType`'s place among the fields.
const FIELD_DATA_TYPE: u32 = 3;
/// First handle `SplQmOpen` gives, and the most a process has open
/// (Warpine's own).
const FIRST_SPOOL_HANDLE: u32 = 0x0053_0001;
const MAX_SPOOL_HANDLES: usize = 256;
/// How a PDF file begins: raw data that does is one.
const PDF_MARK: &[u8] = b"%PDF-";
/// Longest document name kept.
const MAX_DOC_NAME: usize = 255;
/// White, a page's colour.
const PAGE_WHITE: u32 = 0x00FF_FFFF;

/// A PDF printer job: the document's name once it was started
/// (`DEVESC_STARTDOC`, `SplQmStartDoc`), and the pages finished so far, or
/// the raw data the program gave in their place.
#[derive(Default)]
pub struct PrintJob {
    pub doc: Option<String>,
    pub pages: Vec<super::print_pdf::Page>,
    pub raw: Vec<u8>,
    /// What both take.
    pub bytes: usize,
}

/// The queue as `SplQmOpen` opened it, by handle: the job of each.
#[derive(Default)]
pub struct SpoolHandles {
    given: u32,
    jobs: std::collections::HashMap<u32, PrintJob>,
}

impl PrintJob {
    /// Raw data after what the job has. A file of raw data has no place for
    /// pages: those there are go.
    /// The bytes of its pages that raw data leaves out.
    fn left_out(&self) -> usize { if self.pages.is_empty() { 0 } else { self.bytes } }

    fn add_raw(&mut self, data: &[u8]) {
        if !self.pages.is_empty() {
            log::warn!("  PDF printer: the job's {} pages are left out: it has raw data", self.pages.len());
            self.pages.clear();
            self.bytes = 0;
        }
        self.raw.extend_from_slice(data);
        self.bytes += data.len();
    }
}

impl SpoolHandles {
    /// A new handle with no document; `None` past Warpine's bound.
    fn open(&mut self) -> Option<u32> {
        if self.jobs.len() >= MAX_SPOOL_HANDLES { return None; }
        let handle = FIRST_SPOOL_HANDLE.checked_add(self.given)?;
        self.given += 1;
        self.jobs.insert(handle, PrintJob::default());
        Some(handle)
    }
}

/// Whether the process's jobs, `held` bytes together, and this one have
/// room for `more`.
fn job_room(held: usize, job: &PrintJob, more: usize) -> bool {
    held.saturating_add(more) <= MAX_PROCESS_JOB_BYTES && job.bytes.saturating_add(more) <= MAX_JOB_BYTES
}

/// The same for `more` bytes of raw data, which replace its pages.
fn raw_room(held: usize, job: &PrintJob, more: usize) -> bool {
    let left = job.left_out();
    held.saturating_sub(left).saturating_add(more) <= MAX_PROCESS_JOB_BYTES && (job.bytes - left).saturating_add(more) <= MAX_JOB_BYTES
}

/// The bytes all of the process's jobs hold: a job a DC, one a spooler
/// handle.
fn held_bytes(wm: &super::pm_types::WindowManager) -> usize {
    wm.print_jobs.values().chain(wm.spool_handles.jobs.values()).map(|j| j.bytes).sum()
}

/// The fields of a `DEVOPENSTRUC` that say which printer, and how: an
/// empty name where there is none.
struct OpenData {
    queue: String,
    driver: String,
    given: Given,
    data_type: String,
}

/// The `HCINFO` of the form of `props`, `current` when it is the device
/// context's own: printable to its edges.
fn hcinfo(props: &JobProps, current: bool) -> [u8; HCINFO_LEN] {
    let mut b = [0u8; HCINFO_LEN];
    b[..props.form.name.len()].copy_from_slice(props.form.name.as_bytes());
    let ((cx, cy), (x_pels, y_pels)) = (props.millimetres(), props.pels());
    let longs = [cx, cy, 0, 0, cx, cy, x_pels, y_pels, if current { HCAPS_CURRENT } else { HCAPS_SELECTABLE }];
    for (field, v) in b[HCINFO_NAME..].as_chunks_mut::<4>().0.iter_mut().zip(longs) { *field = v.to_le_bytes(); }
    b
}

/// The `CAPS_*` values of the PDF printer: a page as `props` say at 96
/// dpi, true colour, of family `OD_QUEUED`.
pub fn printer_cap(props: &JobProps, index: u32) -> u32 {
    let (page_cx, page_cy) = props.pels();
    let m = crate::gui::font::metrics(crate::gui::font::FontSpec::system());
    let (char_w, char_h) = (m.avg_char_width.max(1) as u32, m.line_height.max(1) as u32);
    match index {
        CAPS_FAMILY => OD_QUEUED,
        CAPS_WIDTH => page_cx,
        CAPS_HEIGHT => page_cy,
        CAPS_WIDTH_IN_CHARS => page_cx / char_w,
        CAPS_HEIGHT_IN_CHARS => page_cy / char_h,
        CAPS_HORIZONTAL_RESOLUTION | CAPS_VERTICAL_RESOLUTION => super::pm_bitmap::PELS_PER_METRE_96DPI,
        CAPS_CHAR_WIDTH => char_w,
        CAPS_CHAR_HEIGHT => char_h,
        CAPS_MARKER_WIDTH | CAPS_MARKER_HEIGHT => super::pm_marker::DEFAULT_MARKER_PELS,
        CAPS_COLOR_INDEX => super::pm_color::MAX_COLOR_INDEX,
        CAPS_RASTER_CAPS => super::pm_bitmap::DEVICE_RASTER_CAPS,
        CAPS_ADDITIONAL_GRAPHICS => CAPS_SCALED_DEFAULT_MARKERS,
        CAPS_COLORS | CAPS_PHYS_COLORS => 1 << 24,
        CAPS_COLOR_PLANES => 1,
        CAPS_COLOR_BITCOUNT => 24,
        _ => 0,
    }
}

/// A document name as a file name: letters, digits, `-` and `_`, at most
/// 32, else `JOB`.
fn spool_name(doc: &str) -> String {
    let name: String = doc.chars().filter_map(|c| match c {
        'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' => Some(c.to_ascii_uppercase()),
        ' ' | '.' => Some('_'),
        _ => None,
    }).take(32).collect();
    if name.trim_matches('_').is_empty() { "JOB".to_string() } else { name }
}

/// `OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS`: a spool file
/// never replaces one.
const SPOOL_OPEN_FLAGS: u32 = 0x10;

/// Paint printer page bitmap `page` white.
fn clear_page(wm: &mut super::pm_types::WindowManager, page: u32) {
    use crate::gui::surface::{DrawOp, Mix};
    if let Some(b) = wm.bitmaps.get(&page) {
        use super::mutex_ext::MutexExt;
        let mut surface = b.surface.lock_or_recover();
        let (x2, y2) = (surface.width as i32 - 1, surface.height as i32 - 1);
        surface.draw(DrawOp::Box { x1: 0, y1: 0, x2, y2, color: PAGE_WHITE, fill: true, mix: Mix::Overpaint });
    }
}

/// Printer page bitmap `page`'s surface; `None` when the bitmap is gone.
fn page_surface(wm: &super::mutex_ext::Ordered<super::pm_types::WindowManager>, page: u32) -> Option<crate::gui::surface::SharedSurface> {
    use super::mutex_ext::MutexExt;
    Some(wm.lock_or_recover().bitmaps.get(&page)?.surface.clone())
}

impl Loader {
    /// Whether a computer is named, whose spooler is asked: there is none
    /// but this one.
    fn other_computer(&self, computer: GuestPtr) -> bool {
        !computer.is_null() && self.read_at::<u8>(computer).is_none_or(|b| b != 0)
    }

    /// `SplEnumQueue` / `SplEnumPrinter` / `SplEnumDevice` / …: the records
    /// of `object` at `level`. The places are the call's computer name,
    /// buffer (of `room` bytes) and counts returned, there and needed.
    pub(crate) fn spl_enum(&self, object: SplObject, level: u32, room: u32, places: [GuestPtr; 5]) -> u32 {
        let [computer, buffer, returned, total, needed] = places;
        if self.other_computer(computer) { return NERR_InvalidComputer; }
        let Some(records) = records(object, level) else { return ERROR_INVALID_LEVEL };
        let count = records.count() as u32;
        self.spl_answer(&records, buffer, room, &[(returned, count), (total, count)], needed)
    }

    /// `SplQueryQueue` / `SplQueryDevice`: the record at `level` of the one
    /// there is, by its name. The places are the call's computer name, name
    /// asked for, buffer (of `room` bytes) and count needed.
    pub(crate) fn spl_query(&self, tid: u32, object: SplObject, level: u32, room: u32, places: [GuestPtr; 4]) -> u32 {
        let [computer, name, buffer, needed] = places;
        if self.other_computer(computer) { return NERR_InvalidComputer; }
        let asked = if name.is_null() { String::new() } else { self.string_cp_at(name, self.thread_codepage(tid)) };
        if !asked.eq_ignore_ascii_case(PDF_QUEUE) {
            // The call fails either way; the size is a courtesy.
            self.write_out_at::<u32>(needed, 0);
            return if object == SplObject::Queue { NERR_QNotFound } else { NERR_DestNotFound };
        }
        let Some(records) = records(object, level) else { return ERROR_INVALID_LEVEL };
        self.spl_answer(&records, buffer, room, &[], needed)
    }

    /// Write `records` into `buffer`, how many there are into `counts` (the
    /// first is those returned: none when they have no room) and the bytes
    /// they take into `needed`; nothing at all when a place cannot take its
    /// answer (ADR-0193 rule 6).
    fn spl_answer(&self, records: &Records, buffer: GuestPtr, room: u32, counts: &[(GuestPtr, u32)], needed: GuestPtr) -> u32 {
        let (base, wide) = match buffer { GuestPtr::Narrow(a) => (u64::from(a), false), GuestPtr::Wide(a) => (a, true) };
        let image = records.image(base, wide, &self.default_job_props().to_bytes());
        let too_large = image.too_large_for(if buffer.is_null() { 0 } else { room as usize });
        let places_ok = counts.iter().map(|c| c.0).chain([needed]).all(|p| p.is_null() || self.output_ok_at(p, 4));
        if !places_ok || (too_large.is_none() && !image.bytes.is_empty() && !self.output_ok_at(buffer, image.bytes.len())) {
            return ERROR_INVALID_PARAMETER;
        }
        for (i, &(place, count)) in counts.iter().enumerate() {
            self.write_out_at::<u32>(place, if i == 0 && too_large.is_some() { 0 } else { count });
        }
        self.write_out_at::<u32>(needed, image.bytes.len() as u32);
        if let Some(rc) = too_large { return rc; }
        if !image.bytes.is_empty() && self.write_bytes_at(buffer, &image.bytes).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// A failed `SplQm…` call.
    fn spl_fail(&self, tid: u32, error: u32) -> u32 {
        self.pm_error(tid, error);
        SPL_ERROR
    }

    /// `SplQmOpen(pszToken, lCount, pqmdopData)`: the queue opened for a
    /// job of raw data. The open data are a `DEVOPENSTRUC`'s first `lCount`
    /// fields.
    pub fn spl_qm_open(&self, tid: u32, count: u32, pqmdop: u32) -> u32 {
        use super::mutex_ext::MutexExt;
        if (count as i32) <= 0 { return self.spl_fail(tid, PMERR_SPL_INV_LENGTH_OR_COUNT); }
        let Some(data) = self.open_data(count, pqmdop).filter(|_| pqmdop != 0) else { return self.spl_fail(tid, PMERR_INVALID_PARM) };
        if !data.queue.is_empty() && !data.queue.eq_ignore_ascii_case(PDF_QUEUE) { return self.spl_fail(tid, PMERR_SPL_QUEUE_NOT_FOUND); }
        if !data.driver.is_empty() && !print_forms::is_driver(&data.driver) { return self.spl_fail(tid, PMERR_INV_DRIVER_NAME); }
        if matches!(data.given, Given::Foreign) { return self.spl_fail(tid, PMERR_INV_DRIVER_DATA); }
        if data.data_type.eq_ignore_ascii_case(STANDARD_DATA) { return self.spl_fail(tid, PMERR_SPL_INV_DATATYPE); }
        let handle = self.shared.window_mgr.lock_or_recover().spool_handles.open();
        handle.unwrap_or_else(|| self.spl_fail(tid, PMERR_INSUFFICIENT_MEMORY))
    }

    /// `f` on the job of spooler handle `hspl`: TRUE, or its error.
    fn with_spool_job(&self, tid: u32, hspl: u32, f: impl FnOnce(&mut PrintJob) -> Result<(), u32>) -> u32 {
        use super::mutex_ext::MutexExt;
        let result = match self.shared.window_mgr.lock_or_recover().spool_handles.jobs.get_mut(&hspl) {
            Some(job) => f(job),
            None => Err(PMERR_SPL_INV_HSPL),
        };
        result.map_or_else(|error| self.spl_fail(tid, error), |()| 1)
    }

    /// `SplQmStartDoc(hspl, pszDocName)`.
    pub fn spl_qm_start_doc(&self, tid: u32, hspl: u32, name: u32) -> u32 {
        if name != 0 && self.guest_read::<u8>(name).is_none() { return self.spl_fail(tid, PMERR_INVALID_PARM); }
        let doc: String = if name == 0 { String::new() } else { self.read_guest_string(name).chars().take(MAX_DOC_NAME).collect() };
        self.with_spool_job(tid, hspl, |job| {
            if job.doc.is_some() { return Err(PMERR_ENDDOC_NOT_ISSUED); }
            *job = PrintJob { doc: Some(doc), ..Default::default() };
            Ok(())
        })
    }

    /// `SplQmWrite(hspl, lCount, pData)`: 1 to 65535 bytes of the job.
    pub(crate) fn spl_qm_write(&self, tid: u32, hspl: u32, count: u32, data: GuestPtr) -> u32 {
        use super::mutex_ext::MutexExt;
        let started = self.with_spool_job(tid, hspl, |job| job.doc.as_ref().map(|_| ()).ok_or(PMERR_STARTDOC_NOT_ISSUED));
        if started == SPL_ERROR { return SPL_ERROR; }
        if !(1..=MAX_QM_WRITE).contains(&(count as i32)) { return self.spl_fail(tid, PMERR_SPL_INV_LENGTH_OR_COUNT); }
        let Some(bytes) = self.read_bytes_at(data, count as usize) else { return self.spl_fail(tid, PMERR_INVALID_PARM) };
        let written = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let held = held_bytes(&wm);
            match wm.spool_handles.jobs.get_mut(&hspl) {
                // Another thread may have closed the handle meanwhile, or
                // ended the document.
                None => Err(PMERR_SPL_INV_HSPL),
                Some(job) if job.doc.is_none() => Err(PMERR_STARTDOC_NOT_ISSUED),
                Some(job) if !raw_room(held, job, bytes.len()) => Err(PMERR_SPL_NO_DISK_SPACE),
                Some(job) => { job.add_raw(&bytes); Ok(1) }
            }
        };
        written.unwrap_or_else(|error| self.spl_fail(tid, error))
    }

    /// `SplQmEndDoc(hspl)`: the job written to its file; its number.
    pub fn spl_qm_end_doc(&self, tid: u32, hspl: u32) -> u32 {
        let mut ended = PrintJob::default();
        let taken = self.with_spool_job(tid, hspl, |job| {
            if job.doc.is_none() { return Err(PMERR_STARTDOC_NOT_ISSUED); }
            ended = std::mem::take(job);
            if ended.raw.is_empty() { Err(PMERR_SPL_NO_DATA) } else { Ok(()) }
        });
        if taken == SPL_ERROR { return SPL_ERROR; }
        self.write_spool_file(&ended).map_or_else(|| self.spl_fail(tid, PMERR_SPL_NO_DISK_SPACE), u32::from)
    }

    /// `SplQmAbortDoc(hspl)`: the job forgotten.
    pub fn spl_qm_abort_doc(&self, tid: u32, hspl: u32) -> u32 {
        self.with_spool_job(tid, hspl, |job| std::mem::take(job).doc.map(|_| ()).ok_or(PMERR_STARTDOC_NOT_ISSUED))
    }

    /// `SplQmClose(hspl)`, `SplQmAbort(hspl)` (`abort`): the handle given
    /// back; a document still open is the former's error, and goes with the
    /// latter.
    pub fn spl_qm_close(&self, tid: u32, hspl: u32, abort: bool) -> u32 {
        use super::mutex_ext::MutexExt;
        let closed = {
            let jobs = &mut self.shared.window_mgr.lock_or_recover().spool_handles.jobs;
            match jobs.get(&hspl) {
                None => Err(PMERR_SPL_INV_HSPL),
                Some(job) if job.doc.is_some() && !abort => Err(PMERR_ENDDOC_NOT_ISSUED),
                Some(_) => { jobs.remove(&hspl); Ok(1) }
            }
        };
        closed.unwrap_or_else(|error| self.spl_fail(tid, error))
    }

    /// PMGPI's printer calls; `None` for other ordinals.
    pub(super) fn handle_print_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        Some(match ordinal {
            605 => {
                // DevEscape(HDC hdc, LONG lCode, LONG lInCount, PBYTE pbInData,
                //           PLONG plOutCount, PBYTE pbOutData) → LONG
                self.dev_escape(tid, arg(4), arg(8), arg(12), super::we_exec::pointer(3, arg(16)), arg(20), arg(24)) as u32
            }
            608 => {
                // DevQueryHardcopyCaps(HDC hdc, LONG lStartForm, LONG lForms,
                //                      PHCINFO phciHcInfo) → LONG
                self.dev_query_hardcopy_caps(tid, arg(4), arg(8), arg(12), arg(16)) as u32
            }
            _ => return None,
        })
    }

    /// DevEscape on `hdc`: the PDF printer's document escapes (ADR-0202);
    /// Warpine's other device contexts implement none.
    #[allow(clippy::too_many_arguments)]
    fn dev_escape(&self, tid: u32, hdc: u32, code: u32, in_count: u32, in_data: GuestPtr, pout_count: u32, out_data: u32) -> i32 {
        use super::mutex_ext::MutexExt;
        let fail = |error: u32| { self.pm_error(tid, error); DEVESC_ERROR };
        let dc = self.shared.window_mgr.lock_or_recover().dcs.get(&hdc).copied();
        if dc.is_none() { return fail(PMERR_INV_HDC); }
        if code > LAST_ESCAPE { return fail(PMERR_INV_ESC_CODE); }
        let page = match dc {
            Some(DeviceContext::Printer(page, _)) => page,
            // What the printer can do may be asked without one.
            Some(DeviceContext::PrinterInfo(_)) if code == DEVESC_QUERYESCSUPPORT => 0,
            _ => { self.pm_error(tid, PMERR_ESC_CODE_NOT_SUPPORTED); return DEVESC_NOTIMPLEMENTED; }
        };
        match code {
            DEVESC_QUERYESCSUPPORT => {
                if (in_count as i32) < 4 { return fail(PMERR_INV_LENGTH_OR_COUNT); }
                match self.read_at::<u32>(in_data) {
                    None => fail(PMERR_INV_ESCAPE_DATA),
                    Some(DEVESC_QUERYESCSUPPORT | DEVESC_STARTDOC | DEVESC_ENDDOC | DEVESC_ABORTDOC | DEVESC_NEWFRAME | DEVESC_RAWDATA) => DEV_OK_ESC,
                    _ => DEVESC_NOTIMPLEMENTED,
                }
            }
            DEVESC_STARTDOC => {
                let Ok(n) = usize::try_from(in_count as i32) else { return fail(PMERR_INV_LENGTH_OR_COUNT) };
                let n = n.min(MAX_DOC_NAME);
                let bytes = if in_data.is_null() || n == 0 { Some(Vec::new()) } else { self.read_bytes_at(in_data, n) };
                let Some(bytes) = bytes else { return fail(PMERR_INV_ESCAPE_DATA) };
                let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                let doc = super::codepage::cp_decode(&bytes[..end], self.thread_codepage(tid));
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let job = wm.print_jobs.entry(hdc).or_default();
                *job = PrintJob { doc: Some(doc), ..Default::default() };
                clear_page(&mut wm, page);
                DEV_OK_ESC
            }
            DEVESC_NEWFRAME => if self.finish_page(hdc, page) { DEV_OK_ESC } else { fail(PMERR_SPL_NO_DISK_SPACE) },
            DEVESC_RAWDATA => {
                let len = in_count as usize;
                if in_count as i32 <= 0 || len > MAX_JOB_BYTES { return fail(PMERR_INV_LENGTH_OR_COUNT); }
                let Some(data) = self.read_bytes_at(in_data, len) else { return fail(PMERR_INV_ESCAPE_DATA) };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let held = held_bytes(&wm);
                match wm.print_jobs.get_mut(&hdc) {
                    Some(job) if raw_room(held, job, len) => { job.add_raw(&data); return DEV_OK_ESC; }
                    _ => {}
                }
                drop(wm);
                fail(PMERR_SPL_NO_DISK_SPACE)
            }
            DEVESC_ABORTDOC => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.print_jobs.insert(hdc, PrintJob::default());
                clear_page(&mut wm, page);
                DEV_OK_ESC
            }
            DEVESC_ENDDOC => {
                // The last page, unless it is blank after others, or the job
                // is raw data.
                let (some, raw) = self.shared.window_mgr.lock_or_recover().print_jobs.get(&hdc)
                    .map_or((false, false), |j| (!j.pages.is_empty(), !j.raw.is_empty()));
                let blank = some && page_surface(&self.shared.window_mgr, page)
                    .is_none_or(|s| s.lock_or_recover().buffer.iter().all(|p| p & PAGE_WHITE == PAGE_WHITE));
                if !raw && !blank && !self.finish_page(hdc, page) { return fail(PMERR_SPL_NO_DISK_SPACE); }
                let job = self.shared.window_mgr.lock_or_recover().print_jobs.insert(hdc, PrintJob::default()).unwrap_or_default();
                let Some(id) = self.write_spool_file(&job) else { return fail(PMERR_SPL_NO_DISK_SPACE) };
                // The job's number, a USHORT, when the program left room.
                if pout_count != 0 && self.guest_read::<i32>(pout_count).is_some_and(|n| n >= 2)
                    && out_data != 0 && self.guest_write::<u16>(out_data, id).is_some()
                {
                    // A best effort: the count was just read there, and the
                    // job is written whatever the program's memory holds.
                    let _ = self.guest_write::<i32>(pout_count, 2);
                }
                DEV_OK_ESC
            }
            _ => { self.pm_error(tid, PMERR_ESC_CODE_NOT_SUPPORTED); DEVESC_NOTIMPLEMENTED }
        }
    }

    /// The job properties of a job that gives none: the paper of the
    /// user's setting, else of the region, upright.
    pub(super) fn default_job_props(&self) -> JobProps {
        let setting = std::env::var(super::locale::PAPER_VAR).ok();
        let country = self.shared.locale().country;
        let territory = crate::settings::locale_names::Region::of_country(country).and_then(|r| r.territory);
        JobProps::upright(print_forms::default_form(setting.as_deref(), territory.is_none_or(crate::uls::locale::writes_on_a4)))
    }

    /// The first four fields of the `DEVOPENSTRUC` at `pdop`, as many as
    /// `count` says are there; `None` for one that cannot be read.
    fn open_data(&self, count: u32, pdop: u32) -> Option<OpenData> {
        let field = |i: u32| if i < count && pdop != 0 { self.guest_read::<u32>(pdop.checked_add(4 * i)?) } else { Some(0) };
        let text = |psz: u32| if psz == 0 { String::new() } else { self.read_guest_string(psz) };
        let (queue, driver, pdriv, data_type) = (text(field(0)?), text(field(1)?), field(2)?, text(field(FIELD_DATA_TYPE)?));
        let given = if pdriv == 0 { Given::Nothing } else { self.given_job_props(GuestPtr::narrow(pdriv))? };
        Some(OpenData { queue, driver, given, data_type })
    }

    /// The job properties in the `DRIVDATA` at `p`, no more of it read than
    /// its `cb` says there is; `None` when it cannot be read.
    pub(super) fn given_job_props(&self, p: GuestPtr) -> Option<Given> {
        let cb = self.read_at::<u32>(p)? as usize;
        Some(print_forms::given(&self.read_bytes_at(p, cb.clamp(4, print_forms::DRIVDATA_LEN))?))
    }

    /// DevOpenDC for information (`OD_INFO`): the PDF printer's when its
    /// driver is named, or its port with no driver (ADR-0238), else the
    /// display's. `None` (with the error recorded) for another driver.
    pub(super) fn info_dc(&self, tid: u32, count: u32, pdop: u32) -> Option<DeviceContext> {
        let fail = |error: u32| { self.pm_error(tid, error); None };
        let Some(data) = self.open_data(count, pdop) else { return fail(PMERR_INVALID_PARAMETERS) };
        let printer = if data.driver.is_empty() { data.queue.eq_ignore_ascii_case(PDF_QUEUE) } else { print_forms::is_driver(&data.driver) };
        if !printer {
            let display = data.driver.is_empty() || data.driver.eq_ignore_ascii_case(DISPLAY_DRIVER);
            return if display { Some(DeviceContext::Info) } else { fail(PMERR_INV_DRIVER_NAME) };
        }
        match data.given {
            Given::Nothing => Some(DeviceContext::PrinterInfo(self.default_job_props())),
            Given::Props(props) => Some(DeviceContext::PrinterInfo(props)),
            Given::Foreign => fail(PMERR_INV_DRIVER_DATA),
        }
    }

    /// DevQueryHardcopyCaps: the forms of printer device context `hdc`,
    /// `count` of them from `start` into the `HCINFO`s at `phci`, as they
    /// lie in its orientation; the number written, or with `count` 0 how
    /// many there are.
    fn dev_query_hardcopy_caps(&self, tid: u32, hdc: u32, start: u32, count: u32, phci: u32) -> i32 {
        use super::mutex_ext::MutexExt;
        let fail = |error: u32| { self.pm_error(tid, error); DQHC_ERROR };
        let dc = self.shared.window_mgr.lock_or_recover().dcs.get(&hdc).copied();
        let Some(DeviceContext::Printer(_, own) | DeviceContext::PrinterInfo(own)) = dc else { return fail(PMERR_INV_HDC) };
        if (count as i32) < 0 { return fail(PMERR_INV_LENGTH_OR_COUNT); }
        if count == 0 { return print_forms::FORMS.len() as i32; }
        let Some(forms) = print_forms::FORMS.get(start as usize..).filter(|f| !f.is_empty()) else { return fail(PMERR_INV_FORMS_CODE) };
        let infos: Vec<u8> = forms.iter().take(count as usize)
            .flat_map(|form| hcinfo(&JobProps { form, landscape: own.landscape }, *form == *own.form)).collect();
        if self.guest_write_bytes(phci, &infos).is_none() { return fail(PMERR_INVALID_PARAMETERS); }
        (infos.len() / HCINFO_LEN) as i32
    }

    /// DevOpenDC for a printer: the PDF printer's queue (none named, or
    /// `PDF`), a white page bitmap as its job properties say and an empty
    /// job; another queue is `PMERR_SPL_QUEUE_NOT_FOUND` (ADR-0202, 0238).
    pub(super) fn open_printer_dc(&self, tid: u32, count: u32, pdop: u32) -> u32 {
        use super::mutex_ext::MutexExt;
        let fail = |error: u32| { self.pm_error(tid, error); DEV_ERROR };
        let Some(data) = self.open_data(count, pdop) else { return fail(PMERR_INVALID_PARAMETERS) };
        if !data.queue.is_empty() && !data.queue.eq_ignore_ascii_case(PDF_QUEUE) { return fail(PMERR_SPL_QUEUE_NOT_FOUND); }
        if !data.driver.is_empty() && !print_forms::is_driver(&data.driver) { return fail(PMERR_INV_DRIVER_NAME); }
        let props = match data.given {
            Given::Nothing => self.default_job_props(),
            Given::Props(props) => props,
            Given::Foreign => return fail(PMERR_INV_DRIVER_DATA),
        };
        let (page_cx, page_cy) = props.pels();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let open = wm.dcs.values().filter(|dc| matches!(dc, DeviceContext::Printer(..))).count();
        if open >= MAX_PRINTER_DCS || !wm.bitmap_room(page_cx, page_cy) { drop(wm); return fail(PMERR_INSUFFICIENT_MEMORY); }
        let mut surface = crate::gui::surface::Surface::new(page_cx, page_cy);
        surface.record_page();
        let page = wm.create_bitmap(surface, 24, 1);
        clear_page(&mut wm, page);
        let hdc = wm.open_dc(DeviceContext::Printer(page, props));
        wm.print_jobs.insert(hdc, PrintJob::default());
        hdc
    }

    /// The page drawn so far added to `hdc`'s job, and a white one started;
    /// false past the job's bounds. A page the job has no room for is added
    /// as one picture, which takes less than many items. A job of raw data has no pages: their
    /// ends are its program's own affair.
    fn finish_page(&self, hdc: u32, page: u32) -> bool {
        use super::mutex_ext::MutexExt;
        if self.shared.window_mgr.lock_or_recover().print_jobs.get(&hdc).is_some_and(|j| !j.raw.is_empty()) { return true; }
        let Some(shared) = page_surface(&self.shared.window_mgr, page) else { return false };
        // The last pictures are made outside the window manager's lock: a
        // page of pels takes a while to compress.
        let bytes = shared.lock_or_recover().page_bytes();
        let has_room = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.print_jobs.get(&hdc).is_some_and(|job| job_room(held_bytes(&wm), job, bytes))
        };
        if !has_room { shared.lock_or_recover().flatten_page(); }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let held = held_bytes(&wm);
        let Some(job) = wm.print_jobs.get_mut(&hdc) else { return false };
        {
            let mut surface = shared.lock_or_recover();
            let bytes = surface.page_bytes();
            if job.pages.len() >= MAX_JOB_PAGES || !job_room(held, job, bytes) { return false; }
            job.bytes += bytes;
            job.pages.push(super::print_pdf::Page { width: surface.width, height: surface.height, items: surface.take_page() });
        }
        clear_page(&mut wm, page);
        true
    }

    /// Write `job` as a PDF file in `SPOOL_DIR`, or its raw data as they
    /// are (`.PRN`, unless they are a PDF file), named after its document
    /// and its number, never replacing a file; the number.
    fn write_spool_file(&self, job: &PrintJob) -> Option<u16> {
        use super::mutex_ext::MutexExt;
        use super::vfs::{FileAttribute, OpenFlags, OpenMode, SharingMode};
        use std::sync::atomic::{AtomicU16, Ordering};
        static NEXT_JOB: AtomicU16 = AtomicU16::new(1);
        let doc = job.doc.clone().unwrap_or_default();
        let pages;
        let (bytes, extension) = if job.raw.is_empty() {
            pages = super::print_pdf::document(&doc, &job.pages, print_forms::PRINTER_DPI)?;
            (&pages, "PDF")
        } else {
            (&job.raw, if job.raw.starts_with(PDF_MARK) { "PDF" } else { "PRN" })
        };
        let base = spool_name(&doc);
        let (handle, target, id, name) = {
            let mut dm = self.shared.drive_mgr.lock_or_recover();
            let _ = dm.create_dir(SPOOL_DIR);
            let mut found = None;
            // Numbers already taken in the folder (other processes' jobs)
            // are passed over, so a file is never replaced.
            for _ in 0..MAX_SPOOL_TRIES {
                let id = NEXT_JOB.fetch_add(1, Ordering::Relaxed).max(1);
                let name = format!("{SPOOL_DIR}\\{base}-{id}.{extension}");
                match dm.open_file(&name, OpenMode::WriteOnly, SharingMode::DenyNone,
                                   OpenFlags::from_raw(SPOOL_OPEN_FLAGS), FileAttribute::NORMAL) {
                    Ok((h, _)) => { found = Some((h, id, name)); break; }
                    Err(e) if e == super::vfs::Os2Error::OPEN_FAILED || e == super::vfs::Os2Error::FILE_EXISTS => continue,
                    Err(e) => { log::warn!("  PDF printer: {name}: {e:?}"); return None; }
                }
            }
            let (h, id, name) = found?;
            let target = dm.io_target(h);
            (h, target, id, name)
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
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        let _ = dm.close_file(handle);
        if !written {
            let _ = dm.delete_file(&name);
            return None;
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::api_registry;
    use crate::loader::spl_records::NERR_BufTooSmall;
    use crate::loader::mutex_ext::MutexExt;
    use crate::loader::vm_backend::mock::MockVcpu;
    use crate::loader::ApiResult;

    const BUF: u32 = 0x0008_0000;

    /// Call PMSPL ordinal `ord` with `args` through the registry.
    fn spl(l: &Loader, ord: u32, args: &[u32]) -> u32 {
        let e = api_registry::find(PMSPL_BASE + ord).expect("registered");
        let mut a = [0u32; 10];
        a[..args.len()].copy_from_slice(args);
        match (e.handler)(l, &mut MockVcpu::new(), 0, a) {
            ApiResult::Normal(v) => v,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn last_error(l: &Loader) -> u32 {
        l.shared.pm_errors.take(0) & 0xFFFF
    }

    /// The Dev* arms of `handle_print_call` sit at the ordinals of the
    /// import library snapshot (the Gpi* arms are checked in pm_gpi.rs).
    #[test]
    fn dev_arms_match_the_ordinal_table() {
        let table = include_str!("../../doc/os2_ordinals.md");
        let src = include_str!("pmspl.rs");
        for (ord, name) in [(605, "DevEscape"), (608, "DevQueryHardcopyCaps")] {
            assert!(table.contains(&format!("| {ord} | {name} |")), "{name} is PMGPI.{ord}");
            assert!(src.contains(&format!("{ord} => {{\n                // {name}(")), "{name} arm");
        }
    }

    const COUNTS: [u32; 3] = [BUF, BUF + 4, BUF + 8];
    const RECORDS: u32 = BUF + 64;

    /// `SplEnum…` ordinal `ord` at `level` into `room` bytes at `RECORDS`:
    /// its result, and the counts returned, there and needed.
    fn enumerate(l: &Loader, ord: u32, level: u32, room: u32) -> (u32, [u32; 3]) {
        for p in COUNTS { l.guest_write::<u32>(p, 0xDEAD).unwrap(); }
        let [ret, tot, need] = COUNTS;
        let rc = if ord == 441 { spl(l, ord, &[0, level, 7, RECORDS, room, ret, tot, need, 0]) } else { spl(l, ord, &[0, level, RECORDS, room, ret, tot, need, 0]) };
        (rc, COUNTS.map(|p| l.guest_read::<u32>(p).unwrap()))
    }

    #[test]
    fn enumerations_list_the_pdf_printer() {
        let l = Loader::new_mock();
        for (ord, level, count) in [(399, 3, 1), (399, 6, 1), (441, 0, 2), (382, 3, 1), (406, 0, 1), (407, 0, 1), (408, 1, 1)] {
            let (rc, [returned, there, needed]) = enumerate(&l, ord, level, 256);
            assert_eq!((rc, returned, there), (NO_ERROR, count, count), "ordinal {ord}");
            // One byte less, and it does not fit; none, and not even the record.
            assert_eq!(enumerate(&l, ord, level, needed - 1), (if ord == 406 || ord == 407 { NERR_BufTooSmall } else { ERROR_MORE_DATA }, [0, count, needed]), "ordinal {ord}");
            assert_eq!(enumerate(&l, ord, level, 0), (NERR_BufTooSmall, [0, count, needed]), "ordinal {ord}");
            assert_eq!(enumerate(&l, ord, 9, 256).0, ERROR_INVALID_LEVEL, "ordinal {ord}");
        }
        assert_eq!(enumerate(&l, 399, 5, 256), (NO_ERROR, [1, 1, 8]));
        assert_eq!(l.guest_read_bytes(RECORDS, 8).unwrap(), [&(RECORDS + 4).to_le_bytes()[..], b"PDF\0"].concat(), "a PSZ into the buffer");
        // The queue's job properties are the user's defaults.
        assert_eq!(enumerate(&l, 399, 3, 256).0, NO_ERROR);
        assert_eq!(l.guest_read_bytes(l.guest_read::<u32>(RECORDS + 40).unwrap(), 48).unwrap(), l.default_job_props().to_bytes());
    }

    #[test]
    fn enumerations_check_their_places() {
        let l = Loader::new_mock();
        // NULL counts are not written.
        assert_eq!(spl(&l, 399, &[0, 5, RECORDS, 8, 0, 0, 0, 0]), NO_ERROR);
        let [ret, tot, need] = COUNTS;
        const NOWHERE: u32 = 0xFFFF_FFF0;
        for (case, args) in [("the buffer", [0, 5, NOWHERE, 8, ret, tot, need, 0]), ("a count", [0, 5, RECORDS, 8, ret, NOWHERE, need, 0])] {
            for p in COUNTS { l.guest_write::<u32>(p, 0xDEAD).unwrap(); }
            assert_eq!(spl(&l, 399, &args), ERROR_INVALID_PARAMETER, "{case}");
            assert_eq!(COUNTS.map(|p| l.guest_read::<u32>(p).unwrap()), [0xDEAD; 3], "{case}: nothing written");
        }
        l.guest_write_bytes(BUF + 32, b"\\\\SERVER\0").unwrap();
        assert_eq!(spl(&l, 399, &[BUF + 32, 3, 0, 0, ret, tot, need, 0]), NERR_InvalidComputer);
        assert_eq!(spl(&l, 397, &[BUF + 32, 0, 3, 0, 0, need]), NERR_InvalidComputer);
    }

    #[test]
    fn queries_know_the_pdf_printer_alone() {
        let l = Loader::new_mock();
        for (name, queue, device) in [(&b"LPT1Q\0"[..], NERR_QNotFound, NERR_DestNotFound), (b"pdf\0", NO_ERROR, NO_ERROR)] {
            l.guest_write_bytes(BUF + 32, name).unwrap();
            l.guest_write::<u32>(BUF, 99).unwrap();
            assert_eq!(spl(&l, 397, &[0, BUF + 32, 5, RECORDS, 256, BUF]), queue);
            assert_eq!(l.guest_read::<u32>(BUF), Some(if queue == NO_ERROR { 8 } else { 0 }));
            assert_eq!(spl(&l, 381, &[0, BUF + 32, 0, RECORDS, 256, BUF]), device);
        }
        assert_eq!(l.guest_read_bytes(RECORDS, 9).unwrap(), b"PDF\0\0\0\0\0\0");
        assert_eq!(spl(&l, 397, &[0, 0, 5, RECORDS, 256, BUF]), NERR_QNotFound, "no name");
        assert_eq!(spl(&l, 397, &[0, BUF + 32, 2, RECORDS, 256, BUF]), ERROR_INVALID_LEVEL);
    }

    /// A loader whose drive C is a folder of its own.
    fn with_drive() -> (Loader, tempfile::TempDir) {
        let l = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let backend = crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(backend));
        (l, dir)
    }

    /// Raw data through the spooler become a file as they are.
    #[test]
    fn a_raw_job_is_written_as_it_is() {
        let (l, dir) = with_drive();
        l.guest_write_bytes(RECORDS, b"My label\0").unwrap();
        for (data, extension) in [(&b"\x1bE raw \0 bytes"[..], "PRN"), (b"%PDF-1.7 of its own", "PDF")] {
            let hspl = spl(&l, 301, &[0, 2, open_data(&l, "PDF", "PDF", &[])]);
            assert_ne!(hspl, SPL_ERROR);
            assert_eq!(spl(&l, 302, &[hspl, RECORDS]), 1);
            for part in data.chunks(5) {
                l.guest_write_bytes(BUF, part).unwrap();
                assert_eq!(spl(&l, 304, &[hspl, part.len() as u32, BUF]), 1);
            }
            let job = spl(&l, 303, &[hspl]);
            assert_eq!(std::fs::read(dir.path().join(format!("SPOOL/MY_LABEL-{job}.{extension}"))).unwrap(), data);
            assert_eq!(spl(&l, 306, &[hspl]), 1);
            assert_eq!((spl(&l, 306, &[hspl]), last_error(&l)), (SPL_ERROR, PMERR_SPL_INV_HSPL), "closed");
        }
    }

    #[test]
    fn queue_manager_calls_fail_with_the_documented_errors() {
        let l = Loader::new_mock();
        let open = |queue: &str, driver: &str, data_type: u32| {
            let data = open_data(&l, queue, driver, &[]);
            l.guest_write::<u32>(data + 12, data_type).unwrap();
            (spl(&l, 301, &[0, 4, data]), l.shared.pm_errors.take(0) & 0xFFFF)
        };
        l.guest_write_bytes(RECORDS, b"PM_Q_STD\0").unwrap();
        for (case, result, error) in [("another queue", open("PRINTQ", "PDF", 0), PMERR_SPL_QUEUE_NOT_FOUND), ("another driver", open("PDF", "PSCRIPT", 0), PMERR_INV_DRIVER_NAME),
                                      ("the spool format", open("PDF", "PDF", RECORDS), PMERR_SPL_INV_DATATYPE)] {
            assert_eq!(result, (SPL_ERROR, error), "{case}");
        }
        for count in [0, u32::MAX] {
            assert_eq!((spl(&l, 301, &[0, count, BUF]), last_error(&l)), (SPL_ERROR, PMERR_SPL_INV_LENGTH_OR_COUNT));
        }
        let foreign = open_data(&l, "PDF", "PDF", b"\x30\0\0\0another driver's");
        assert_eq!((spl(&l, 301, &[0, 3, foreign]), last_error(&l)), (SPL_ERROR, PMERR_INV_DRIVER_DATA));
        for data in [0, 0xFFFF_FFF0] { assert_eq!((spl(&l, 301, &[0, 1, data]), last_error(&l)), (SPL_ERROR, PMERR_INVALID_PARM)); }
        for (ord, args) in [(302, vec![1, 0]), (303, vec![1]), (304, vec![1, 4, BUF]), (305, vec![1]), (306, vec![1]), (308, vec![1])] {
            assert_eq!((spl(&l, ord, &args), last_error(&l)), (SPL_ERROR, PMERR_SPL_INV_HSPL), "ordinal {ord}");
        }
        // The default queue, a call in the wrong place each.
        let name = open_data(&l, "", "", &[]);
        let hspl = spl(&l, 301, &[0, 1, name]);
        let fails = |ord: u32, args: &[u32], error: u32| assert_eq!((spl(&l, ord, args), last_error(&l)), (SPL_ERROR, error), "ordinal {ord}");
        fails(304, &[hspl, 4, BUF], PMERR_STARTDOC_NOT_ISSUED);
        fails(303, &[hspl], PMERR_STARTDOC_NOT_ISSUED);
        fails(308, &[hspl], PMERR_STARTDOC_NOT_ISSUED);
        assert_eq!(spl(&l, 302, &[hspl, 0]), 1);
        fails(302, &[hspl, 0], PMERR_ENDDOC_NOT_ISSUED);
        fails(306, &[hspl], PMERR_ENDDOC_NOT_ISSUED);
        for count in [0, 65536, u32::MAX] { fails(304, &[hspl, count, BUF], PMERR_SPL_INV_LENGTH_OR_COUNT); }
        fails(304, &[hspl, 16, 0xFFFF_FFF8], PMERR_INVALID_PARM);
        fails(303, &[hspl], PMERR_SPL_NO_DATA);
        fails(308, &[hspl], PMERR_STARTDOC_NOT_ISSUED);
        assert_eq!((spl(&l, 302, &[hspl, 0]), spl(&l, 305, &[hspl])), (1, 1), "aborted with its document");
        fails(302, &[hspl, 0], PMERR_SPL_INV_HSPL);
        let given: Vec<u32> = (0..=MAX_SPOOL_HANDLES).map(|_| spl(&l, 301, &[0, 1, name])).collect();
        assert_eq!(given.iter().filter(|&&h| h != SPL_ERROR).count(), MAX_SPOOL_HANDLES);
    }

    #[test]
    fn a_job_that_cannot_be_written_is_told() {
        let (l, dir) = with_drive();
        std::fs::write(dir.path().join("SPOOL"), b"no folder").unwrap();
        let hspl = spl(&l, 301, &[0, 1, open_data(&l, "", "", &[])]);
        assert_eq!((spl(&l, 302, &[hspl, 0]), spl(&l, 304, &[hspl, 1, BUF])), (1, 1));
        assert_eq!((spl(&l, 303, &[hspl]), last_error(&l)), (SPL_ERROR, PMERR_SPL_NO_DISK_SPACE));
        assert_eq!((spl(&l, 302, &[hspl, 0xFFFF_FFF0]), last_error(&l)), (SPL_ERROR, PMERR_INVALID_PARM), "a name that is no memory");
    }

    /// Jobs are bounded, one alone and a process's together.
    #[test]
    fn jobs_are_bounded() {
        let job = |bytes| PrintJob { bytes, ..Default::default() };
        assert!(job_room(0, &job(MAX_JOB_BYTES - 5), 5) && !job_room(0, &job(MAX_JOB_BYTES - 5), 6));
        assert!(job_room(MAX_PROCESS_JOB_BYTES - 5, &job(0), 5) && !job_room(MAX_PROCESS_JOB_BYTES - 5, &job(0), 6));
        assert!(!job_room(usize::MAX, &job(usize::MAX), usize::MAX));
        // Raw data takes the place of the pages before it, not of raw data.
        let mut full = job(MAX_JOB_BYTES);
        assert!(!raw_room(MAX_JOB_BYTES, &full, 1));
        full.pages.push(super::super::print_pdf::Page { width: 1, height: 1, items: Default::default() });
        assert!(raw_room(MAX_JOB_BYTES, &full, MAX_JOB_BYTES) && !raw_room(MAX_JOB_BYTES, &full, MAX_JOB_BYTES + 1));
        let l = Loader::new_mock();
        let hspl = spl(&l, 301, &[0, 1, open_data(&l, "", "", &[])]);
        assert_eq!(spl(&l, 302, &[hspl, 0]), 1);
        l.shared.window_mgr.lock_or_recover().print_jobs.insert(0x6000, job(MAX_PROCESS_JOB_BYTES));
        assert_eq!((spl(&l, 304, &[hspl, 1, BUF]), last_error(&l)), (SPL_ERROR, PMERR_SPL_NO_DISK_SPACE), "a DC's job counts");
    }

    /// DEVESC_RAWDATA: the job is that data alone, whatever was drawn.
    #[test]
    fn raw_data_of_a_printer_dc_is_its_job() {
        let (l, dir) = with_drive();
        let hdc = l.open_printer_dc(0, 0, 0);
        let escape = |code: u32, count: u32, data: u32| l.dev_escape(0, hdc, code, count, GuestPtr::narrow(data), 0, 0);
        l.guest_write::<u32>(BUF, DEVESC_RAWDATA).unwrap();
        assert_eq!(escape(DEVESC_QUERYESCSUPPORT, 4, BUF), DEV_OK_ESC);
        l.guest_write_bytes(BUF, b"Raw\0^XA^XZ").unwrap();
        assert_eq!([escape(DEVESC_STARTDOC, 4, BUF), escape(DEVESC_NEWFRAME, 0, 0), escape(DEVESC_RAWDATA, 6, BUF + 4), escape(DEVESC_ENDDOC, 0, 0)], [DEV_OK_ESC; 4]);
        let files: Vec<_> = std::fs::read_dir(dir.path().join("SPOOL")).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!((files.len(), files[0].extension().unwrap().to_str(), std::fs::read(&files[0]).unwrap()), (1, Some("PRN"), b"^XA^XZ".to_vec()));
        // The page ends of a raw job make no pages, which would count.
        escape(DEVESC_STARTDOC, 0, 0);
        escape(DEVESC_NEWFRAME, 0, 0);
        let held = |l: &Loader| { let wm = l.shared.window_mgr.lock_or_recover(); let j = &wm.print_jobs[&hdc]; (j.pages.len(), j.bytes) };
        assert_eq!(held(&l).0, 1);
        for _ in 0..MAX_JOB_PAGES + 1 { assert_eq!([escape(DEVESC_RAWDATA, 1, BUF + 4), escape(DEVESC_NEWFRAME, 0, 0)], [DEV_OK_ESC; 2]); }
        assert_eq!(held(&l), (0, MAX_JOB_PAGES + 1));
        l.shared.window_mgr.lock_or_recover().print_jobs.insert(0x6000, PrintJob { bytes: MAX_PROCESS_JOB_BYTES, ..Default::default() });
        assert_eq!((escape(DEVESC_RAWDATA, 1, BUF), last_error(&l)), (DEVESC_ERROR, PMERR_SPL_NO_DISK_SPACE));
        for (count, data, error) in [(0, BUF, PMERR_INV_LENGTH_OR_COUNT), (u32::MAX, BUF, PMERR_INV_LENGTH_OR_COUNT), (16, 0xFFFF_FFF8, PMERR_INV_ESCAPE_DATA)] {
            assert_eq!((escape(DEVESC_RAWDATA, count, data), last_error(&l)), (DEVESC_ERROR, error));
        }
        for (code, count, data, error) in [(DEVESC_QUERYESCSUPPORT, 3, BUF, PMERR_INV_LENGTH_OR_COUNT), (DEVESC_QUERYESCSUPPORT, 4, 0xFFFF_FFF8, PMERR_INV_ESCAPE_DATA),
                                           (DEVESC_STARTDOC, u32::MAX, BUF, PMERR_INV_LENGTH_OR_COUNT), (DEVESC_STARTDOC, 8, 0xFFFF_FFF8, PMERR_INV_ESCAPE_DATA),
                                           (LAST_ESCAPE + 1, 0, 0, PMERR_INV_ESC_CODE), (u32::MAX, 0, 0, PMERR_INV_ESC_CODE)] {
            assert_eq!((escape(code, count, data), last_error(&l)), (DEVESC_ERROR, error), "{code} {count}");
        }
        assert_eq!((escape(8159, 0, 0), last_error(&l)), (DEVESC_NOTIMPLEMENTED, PMERR_ESC_CODE_NOT_SUPPORTED));
        // A job that is too large for one more page, or for its file.
        assert_eq!(escape(DEVESC_STARTDOC, 0, 0), DEV_OK_ESC);
        l.shared.window_mgr.lock_or_recover().print_jobs.get_mut(&hdc).unwrap().bytes = usize::MAX;
        for code in [DEVESC_NEWFRAME, DEVESC_ENDDOC] { assert_eq!((escape(code, 0, 0), last_error(&l)), (DEVESC_ERROR, PMERR_SPL_NO_DISK_SPACE), "{code}"); }
    }

    /// A `DEVOPENSTRUC` at `BUF` with these fields, strings and data after it.
    fn open_data(l: &Loader, queue: &str, driver: &str, data: &[u8]) -> u32 {
        for (i, bytes) in [queue.as_bytes(), driver.as_bytes(), data].into_iter().enumerate() {
            let at = BUF + 0x100 * (i as u32 + 1);
            l.guest_write_bytes(at, bytes).unwrap();
            if i < 2 { l.guest_write::<u8>(at + bytes.len() as u32, 0).unwrap(); }
            l.guest_write::<u32>(BUF + 4 * i as u32, if bytes.is_empty() { 0 } else { at }).unwrap();
        }
        BUF
    }

    fn props(form: &str, landscape: bool) -> JobProps {
        JobProps { form: print_forms::Form::named(form).unwrap(), landscape }
    }

    /// ADR-0238: a printer's page is the paper of its job properties, else
    /// the region's (the mock's is the United States), and the information
    /// context says the same without a page.
    #[test]
    fn a_printer_dc_has_the_paper_of_its_job_properties() {
        let l = Loader::new_mock();
        let caps = |hdc: u32| {
            assert_eq!(l.dev_query_caps(hdc, CAPS_WIDTH, 2, BUF + 0x800), Ok(()));
            (l.guest_read::<u32>(BUF + 0x800).unwrap(), l.guest_read::<u32>(BUF + 0x804).unwrap())
        };
        let a5 = props("A5", true).to_bytes();
        for (queue, driver, data, size) in [("PDF", "PDF", &a5[..], (794, 559)), ("", "", &a5[..], (794, 559)), ("PDF", "", &[][..], (816, 1056)),
                                            ("pdf", "PDF.Warpine PDF Printer", &[0; 48][..], (816, 1056))] {
            let pdop = open_data(&l, queue, driver, data);
            let hdc = l.open_printer_dc(0, 3, pdop);
            assert_ne!(hdc, DEV_ERROR, "{queue} {driver}");
            assert_eq!(caps(hdc), size, "{queue} {driver}");
            let wm = l.shared.window_mgr.lock_or_recover();
            let &DeviceContext::Printer(page, _) = wm.dcs.get(&hdc).unwrap() else { panic!("no printer") };
            let surface = wm.bitmaps[&page].surface.lock_or_recover();
            assert_eq!((surface.width, surface.height), size, "its page");
            drop(surface);
            drop(wm);
            if queue.is_empty() { continue; }
            let info = l.dev_open_dc(0, OD_INFO, 3, pdop, 0);
            assert_eq!(caps(info), size, "OD_INFO");
        }
        // Fields past the count are not the program's word.
        let pdop = open_data(&l, "PDF", "PSCRIPT", b"\x30\0\0\0junk");
        assert_eq!(caps(l.open_printer_dc(0, 1, pdop)), (816, 1056));
        let desktop = desktop_size();
        assert_eq!(caps(l.dev_open_dc(0, OD_INFO, 0, 0, 0)), desktop, "the display's");
        let pdop = open_data(&l, "LPT1", "DISPLAY", &[]);
        assert_eq!(caps(l.dev_open_dc(0, OD_INFO, 3, pdop, 0)), desktop);
    }

    /// A page the job has no room for is kept as one picture, and a process
    /// opens so many printers.
    #[test]
    fn a_page_past_the_jobs_room_is_one_picture() {
        use crate::gui::page_record::PageDrawing;
        use crate::gui::surface::{DrawOp, Mix};
        let l = Loader::new_mock();
        let hdc = l.open_printer_dc(0, 0, 0);
        let Some(&DeviceContext::Printer(page, _)) = l.shared.window_mgr.lock_or_recover().dcs.get(&hdc) else { panic!("no printer") };
        let draw = |color| {
            let surface = page_surface(&l.shared.window_mgr, page).unwrap();
            for x in 0..100 { surface.lock_or_recover().draw(DrawOp::Box { x1: 3 * x, y1: 5, x2: 3 * x, y2: 5, color, fill: true, mix: Mix::Overpaint }); }
        };
        let kinds = || {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.print_jobs[&hdc].pages.last().unwrap().items.iter().map(|i| matches!(i.drawing, PageDrawing::Picture { .. })).collect::<Vec<_>>()
        };
        draw(1);
        assert!(l.finish_page(hdc, page));
        assert_eq!(kinds(), [false; 100]);
        l.shared.window_mgr.lock_or_recover().print_jobs.get_mut(&hdc).unwrap().bytes = MAX_JOB_BYTES - 6000;
        draw(2);
        assert!(l.finish_page(hdc, page), "less as a picture");
        assert_eq!(kinds(), [true]);
        l.shared.window_mgr.lock_or_recover().print_jobs.get_mut(&hdc).unwrap().bytes = MAX_JOB_BYTES - 10;
        draw(3);
        assert!(!l.finish_page(hdc, page));

        let opened = (1..40).filter(|_| l.open_printer_dc(0, 0, 0) != DEV_ERROR).count();
        assert_eq!(opened, MAX_PRINTER_DCS - 1);
    }

    #[test]
    fn other_drivers_and_their_data_open_no_printer() {
        let l = Loader::new_mock();
        for (driver, data, error) in [("PSCRIPT", &[][..], PMERR_INV_DRIVER_NAME), ("PDF", &b"\x30\0\0\0another driver's"[..], PMERR_INV_DRIVER_DATA)] {
            let pdop = open_data(&l, "PDF", driver, data);
            assert_eq!((l.open_printer_dc(0, 3, pdop), last_error(&l)), (DEV_ERROR, error), "{driver}");
            assert_eq!((l.dev_open_dc(0, OD_INFO, 3, pdop, 0), last_error(&l)), (DEV_ERROR, error), "OD_INFO, {driver}");
        }
        let pdop = open_data(&l, "PDF", "PDF", &[]);
        l.guest_write::<u32>(pdop + 8, 0xFFFF_FFF0).unwrap();
        assert_eq!((l.open_printer_dc(0, 3, pdop), last_error(&l)), (DEV_ERROR, PMERR_INVALID_PARAMETERS), "data that is no memory");
    }

    #[test]
    fn hardcopy_caps_tell_the_papers() {
        let l = Loader::new_mock();
        let data = props("Legal", true).to_bytes();
        let hdc = l.dev_open_dc(0, OD_INFO, 3, open_data(&l, "PDF", "PDF", &data), 0);
        let ask = |hdc: u32, start: i32, count: i32, at: u32| l.dev_query_hardcopy_caps(0, hdc, start as u32, count as u32, at);
        const INFO: u32 = BUF + 0x800;
        assert_eq!(ask(hdc, 0, 0, 0), 7);
        assert_eq!(ask(hdc, 4, 9, INFO), 3, "as many as there are");
        let field = |form: u32, i: u32| l.guest_read::<u32>(INFO + form * HCINFO_LEN as u32 + HCINFO_NAME as u32 + 4 * i).unwrap();
        let fields = |form: u32| (0..9).map(|i| field(form, i)).collect::<Vec<_>>();
        assert_eq!(l.guest_read_bytes(INFO, 8).unwrap(), b"Letter\0\0");
        assert_eq!(fields(0), [279, 216, 0, 0, 279, 216, 1056, 816, HCAPS_SELECTABLE], "on its side, as the DC's page lies");
        assert_eq!(fields(1), [356, 216, 0, 0, 356, 216, 1344, 816, HCAPS_CURRENT]);
        assert_eq!((ask(1, 0, 0, 0), last_error(&l)), (DQHC_ERROR, PMERR_INV_HDC), "no printer");
        for (start, count, at, error) in [(-1, 1, INFO, PMERR_INV_FORMS_CODE), (7, 1, INFO, PMERR_INV_FORMS_CODE), (0, -1, INFO, PMERR_INV_LENGTH_OR_COUNT), (0, 1, 0xFFFF_FFF0, PMERR_INVALID_PARAMETERS)] {
            l.shared.pm_errors.take(0);
            assert_eq!((ask(hdc, start, count, at), last_error(&l)), (DQHC_ERROR, error));
        }
    }

    #[test]
    fn other_devices_have_no_escapes() {
        let l = Loader::new_mock();
        let hdc = l.shared.window_mgr.lock_or_recover().open_dc(crate::loader::pm_types::DeviceContext::Memory);
        let printer = l.dev_open_dc(0, OD_INFO, 3, open_data(&l, "PDF", "PDF", &[]), 0);
        l.guest_write::<u32>(BUF, DEVESC_STARTDOC).unwrap();
        for (hdc, code, result) in [(hdc, DEVESC_QUERYESCSUPPORT, DEVESC_NOTIMPLEMENTED), (printer, DEVESC_QUERYESCSUPPORT, DEV_OK_ESC), (printer, DEVESC_STARTDOC, DEVESC_NOTIMPLEMENTED)] {
            assert_eq!(l.dev_escape(0, hdc, code, 4, GuestPtr::narrow(BUF), 0, 0), result);
        }
        let arg = |args: [u32; 6]| move |off: u64| args[(off / 4) as usize - 1];
        assert_eq!(l.handle_print_call(0, 605, &arg([hdc, 8150, 0, 0, 0, 0])), Some(DEVESC_NOTIMPLEMENTED as u32));
        assert_eq!(l.handle_print_call(0, 605, &arg([0xBAD, 8150, 0, 0, 0, 0])), Some(DEVESC_ERROR as u32));
        assert_eq!(last_error(&l), PMERR_INV_HDC);
        assert_eq!(l.handle_print_call(0, 610, &arg([0; 6])), None, "DevOpenDC is pm_bitmap.rs's");
    }
}
