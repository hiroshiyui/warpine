// SPDX-License-Identifier: GPL-3.0-or-later

//! Printing: the PMSPL spooler and the printer side of PMGPI's device
//! contexts — without any printer.
//!
//! Warpine has no printer drivers, print queues or ports, and printing is
//! not supported. Programs commonly ask the spooler what there is at
//! start-up or when the user opens a print dialog, and must be told
//! "nothing" in the documented ways rather than crash on a missing entry
//! point:
//!
//! * The enumerations (`SplEnumQueue`, `SplEnumPrinter`, `SplEnumDevice`,
//!   `SplEnumDriver`, `SplEnumPort`, `SplEnumQueueProcessor`) succeed with
//!   an empty list: `*pcReturned = *pcTotal = *pcbNeeded = 0` and
//!   `NO_ERROR`. An information level outside the documented ones is
//!   `ERROR_INVALID_LEVEL`; a computer name (a network spooler) is
//!   `NERR_InvalidComputer` — unverified: Warpine has no network.
//! * `SplQueryQueue` / `SplQueryDevice` name a queue / device that does not
//!   exist: `NERR_QNotFound` / `NERR_DestNotFound`.
//! * `SplQmOpen` fails (`SPL_ERROR`, a NULL handle) with
//!   `PMERR_SPL_QUEUE_NOT_FOUND` when the open data names a queue and
//!   `PMERR_SPL_NO_DEFAULT_QUEUE` when it does not (both unverified as the
//!   exact codes); every other `SplQm*` call is given a handle no
//!   `SplQmOpen` returned: `SPL_ERROR` with `PMERR_SPL_INV_HSPL`.
//! * `DevOpenDC(OD_QUEUED / OD_DIRECT)` opens the PDF printer (ADR-0202):
//!   a page bitmap its presentation spaces draw into, and a job of pages
//!   that `DevEscape`'s document escapes make and `DEVESC_ENDDOC` writes as
//!   a PDF file in `C:\SPOOL` (`print_pdf.rs`).
//! * `DevEscape` on Warpine's other device contexts (memory, information,
//!   window) implements no escape: `DEVESC_NOTIMPLEMENTED`; on an unknown
//!   one `DEVESC_ERROR` with `PMERR_INV_HDC`.
//! * `DevPostDeviceModes` (a printer driver's job-properties dialog) has no
//!   driver to ask: `DPDM_ERROR` with `PMERR_DRIVER_NOT_FOUND` (unverified).
//!
//! The error values come from `<pmerr.h>` / `<bseerr.h>`; which ones the
//! real spooler returns where the IBM references are silent is marked
//! unverified above.

use super::constants::*;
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
/// `PMERR_SPL_NO_DEFAULT_QUEUE`: no queue named and no default queue.
pub const PMERR_SPL_NO_DEFAULT_QUEUE: u32 = 0x4028;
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
/// `DEV_OK` (`<pmdev.h>`): an escape that worked.
pub const DEV_OK_ESC: i32 = 1;
/// The PDF printer's queue name (`DEVOPENSTRUC.pszLogAddress`; none names
/// it too).
pub const PDF_QUEUE: &str = "PDF";
/// Where its jobs go: OS/2's spool path.
pub const SPOOL_DIR: &str = "C:\\SPOOL";
/// Its page: A4 (210 × 297 mm) at 96 pels an inch (Warpine's choice).
pub const PRINTER_DPI: u32 = 96;
pub const PAGE_CX: u32 = 794;
pub const PAGE_CY: u32 = 1123;
/// Most pages, and compressed bytes, a job holds (Warpine's bounds).
pub const MAX_JOB_PAGES: usize = 1000;
pub const MAX_JOB_BYTES: usize = 64 << 20;
/// Most compressed pages all of a process's jobs hold together.
pub const MAX_PROCESS_JOB_BYTES: usize = 256 << 20;
/// Most spool file numbers tried for a new file (job numbers are
/// `USHORT`s).
const MAX_SPOOL_TRIES: u32 = u16::MAX as u32;
/// Longest document name kept.
const MAX_DOC_NAME: usize = 255;
/// White, a page's colour.
const PAGE_WHITE: u32 = 0x00FF_FFFF;

/// A PDF printer job: the pages finished so far and the document's name
/// once `DEVESC_STARTDOC` named it.
#[derive(Default)]
pub struct PrintJob {
    pub doc: Option<String>,
    pub pages: Vec<super::print_pdf::Page>,
    pub bytes: usize,
}

/// The `CAPS_*` values of the PDF printer: an A4 page at 96 dpi, true
/// colour, of family `OD_QUEUED`.
pub fn printer_cap(index: u32) -> u32 {
    let m = crate::gui::font::metrics(crate::gui::font::FontSpec::system());
    let (char_w, char_h) = (m.avg_char_width.max(1) as u32, m.line_height.max(1) as u32);
    match index {
        CAPS_FAMILY => OD_QUEUED,
        CAPS_WIDTH => PAGE_CX,
        CAPS_HEIGHT => PAGE_CY,
        CAPS_WIDTH_IN_CHARS => PAGE_CX / char_w,
        CAPS_HEIGHT_IN_CHARS => PAGE_CY / char_h,
        CAPS_HORIZONTAL_RESOLUTION | CAPS_VERTICAL_RESOLUTION => super::pm_bitmap::PELS_PER_METRE_96DPI,
        CAPS_CHAR_WIDTH => char_w,
        CAPS_CHAR_HEIGHT => char_h,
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
        b.surface.lock_or_recover().draw(DrawOp::Box { x1: 0, y1: 0, x2: PAGE_CX as i32 - 1, y2: PAGE_CY as i32 - 1,
                                                        color: PAGE_WHITE, fill: true, mix: Mix::Overpaint });
    }
}

/// Printer page bitmap `page`'s pels as RGB rows, top first; `None` when
/// the bitmap is gone.
fn page_rgb(wm: &super::mutex_ext::Ordered<super::pm_types::WindowManager>, page: u32) -> Option<Vec<u8>> {
    use super::mutex_ext::MutexExt;
    // The page's surface, read after the window manager's lock: 2.7 MB of
    // pels are copied (code review 2026-12-16).
    let shared = wm.lock_or_recover().bitmaps.get(&page)?.surface.clone();
    let surface = shared.lock_or_recover();
    let mut out = Vec::with_capacity((PAGE_CX * PAGE_CY * 3) as usize);
    for y in (0..surface.height as i32).rev() {
        for p in surface.row_pels(y)? {
            out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
        }
    }
    Some(out)
}

/// The spooler enumerations and the information levels each documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplEnum {
    Queue,
    Printer,
    Device,
    /// Drivers, ports and queue processors: any level (the levels each
    /// accepts are not checked — unverified).
    Other,
}

impl SplEnum {
    /// Whether `level` is a documented information level of this
    /// enumeration: `PRQINFO0..6`, printers level 0 only, `PRDINFO0..3`.
    pub fn level_ok(self, level: u32) -> bool {
        match self {
            SplEnum::Queue => level <= 6,
            SplEnum::Printer => level == 0,
            SplEnum::Device => level <= 3,
            SplEnum::Other => true,
        }
    }
}

/// The result of an enumeration with no entries: the error code, before
/// any count is written. `computer` = a computer name was given.
pub fn enum_result(kind: SplEnum, level: u32, computer: bool) -> u32 {
    if computer {
        NERR_InvalidComputer
    } else if !kind.level_ok(level) {
        ERROR_INVALID_LEVEL
    } else {
        NO_ERROR
    }
}

/// The error of `SplQmOpen` with `named` = the open data names a queue.
pub fn qm_open_error(named: bool) -> u32 {
    if named { PMERR_SPL_QUEUE_NOT_FOUND } else { PMERR_SPL_NO_DEFAULT_QUEUE }
}

impl Loader {
    /// Whether the string at `psz` is non-empty (`psz` may be NULL).
    fn spl_named(&self, psz: u32) -> bool {
        psz != 0 && self.guest_read::<u8>(psz).is_some_and(|b| b != 0)
    }

    /// Write 0 to each of the guest ULONGs at `ptrs` that is not NULL;
    /// false, nothing written, when one cannot take it (ADR-0193 rule 6).
    fn spl_zero(&self, ptrs: &[u32]) -> bool {
        if !ptrs.iter().all(|&p| p == 0 || self.guest_output_ok(p, 4)) { return false; }
        for &p in ptrs.iter().filter(|&&p| p != 0) { self.write_out::<u32>(p, 0); }
        true
    }

    /// `SplEnumQueue` / `SplEnumDevice` / `SplEnumDriver` / … : an empty list.
    #[allow(clippy::too_many_arguments)]
    pub fn spl_enum(&self, kind: SplEnum, psz_computer: u32, level: u32,
                    pc_returned: u32, pc_total: u32, pcb_needed: u32) -> u32 {
        let rc = enum_result(kind, level, self.spl_named(psz_computer));
        if rc == NO_ERROR && !self.spl_zero(&[pc_returned, pc_total, pcb_needed]) {
            return ERROR_INVALID_PARAMETER;
        }
        rc
    }

    /// `SplQueryQueue` / `SplQueryDevice`: the name given is not there.
    pub fn spl_query(&self, psz_computer: u32, pcb_needed: u32, not_found: u32) -> u32 {
        if self.spl_named(psz_computer) {
            return NERR_InvalidComputer;
        }
        // The call fails either way; the size is a courtesy.
        let _ = self.spl_zero(&[pcb_needed]);
        not_found
    }

    /// `SplQmOpen(pszToken, lCount, pqmdopData)`: no queue to open. The
    /// first field of the open data (`QMOPENDATA`, as `DEVOPENSTRUC`) is the
    /// queue name.
    pub fn spl_qm_open(&self, tid: u32, l_count: u32, pqmdop: u32) -> u32 {
        let named = l_count as i32 >= 1 && pqmdop != 0
            && self.guest_read::<u32>(pqmdop).is_some_and(|p| self.spl_named(p));
        self.pm_error(tid, qm_open_error(named));
        SPL_ERROR
    }

    /// `SplQmStartDoc` / `SplQmWrite` / `SplQmEndDoc` / `SplQmClose` /
    /// `SplQmAbort` / `SplQmAbortDoc`: no handle is valid.
    pub fn spl_qm_invalid(&self, tid: u32) -> u32 {
        self.pm_error(tid, PMERR_SPL_INV_HSPL);
        SPL_ERROR
    }

    /// PMGPI's printer calls; `None` for other ordinals.
    pub(super) fn handle_print_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        Some(match ordinal {
            605 => {
                // DevEscape(HDC hdc, LONG lCode, LONG lInCount, PBYTE pbInData,
                //           PLONG plOutCount, PBYTE pbOutData) → LONG
                self.dev_escape(tid, arg(4), arg(8), arg(12), arg(16), arg(20), arg(24)) as u32
            }
            609 => {
                // DevPostDeviceModes(HAB hab, PDRIVDATA pdrivDriverData,
                //                    PSZ pszDriverName, PSZ pszDeviceName,
                //                    PSZ pszName, ULONG flOptions) → LONG
                self.pm_error(tid, PMERR_DRIVER_NOT_FOUND);
                DPDM_ERROR as u32
            }
            _ => return None,
        })
    }

    /// DevEscape on `hdc`: the PDF printer's document escapes (ADR-0202);
    /// Warpine's other device contexts implement none.
    #[allow(clippy::too_many_arguments)]
    fn dev_escape(&self, tid: u32, hdc: u32, code: u32, in_count: u32, in_data: u32, pout_count: u32, out_data: u32) -> i32 {
        use super::mutex_ext::MutexExt;
        let dc = self.shared.window_mgr.lock_or_recover().dcs.get(&hdc).copied();
        let page = match dc {
            None => { self.pm_error(tid, PMERR_INV_HDC); return DEVESC_ERROR; }
            Some(super::pm_types::DeviceContext::Printer(page)) => page,
            Some(_) => return DEVESC_NOTIMPLEMENTED,
        };
        match code {
            DEVESC_QUERYESCSUPPORT => {
                let asked = if in_count >= 4 { self.guest_read::<u32>(in_data) } else { None };
                match asked {
                    Some(DEVESC_QUERYESCSUPPORT | DEVESC_STARTDOC | DEVESC_ENDDOC | DEVESC_ABORTDOC | DEVESC_NEWFRAME) => DEV_OK_ESC,
                    _ => DEVESC_NOTIMPLEMENTED,
                }
            }
            DEVESC_STARTDOC => {
                let n = (in_count as usize).min(MAX_DOC_NAME);
                let bytes = if in_data != 0 && n > 0 { self.guest_read_bytes(in_data, n).unwrap_or_default() } else { Vec::new() };
                let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                let doc = super::codepage::cp_decode(&bytes[..end], self.thread_codepage(tid));
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let job = wm.print_jobs.entry(hdc).or_default();
                *job = PrintJob { doc: Some(doc), ..Default::default() };
                clear_page(&mut wm, page);
                DEV_OK_ESC
            }
            DEVESC_NEWFRAME => if self.finish_page(hdc, page) { DEV_OK_ESC } else { DEVESC_ERROR },
            DEVESC_ABORTDOC => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.print_jobs.insert(hdc, PrintJob::default());
                clear_page(&mut wm, page);
                DEV_OK_ESC
            }
            DEVESC_ENDDOC => {
                // The last page, unless it is blank after others.
                let some = self.shared.window_mgr.lock_or_recover().print_jobs.get(&hdc).is_some_and(|j| !j.pages.is_empty());
                let blank = some && page_rgb(&self.shared.window_mgr, page).is_none_or(|rgb| rgb.iter().all(|&b| b == 0xFF));
                if !blank && !self.finish_page(hdc, page) { return DEVESC_ERROR; }
                let job = self.shared.window_mgr.lock_or_recover().print_jobs.insert(hdc, PrintJob::default()).unwrap_or_default();
                let Some(id) = self.write_spool_file(&job) else { return DEVESC_ERROR };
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
            _ => DEVESC_NOTIMPLEMENTED,
        }
    }

    /// DevOpenDC for a printer: the PDF printer's queue (none named, or
    /// `PDF`), a white page bitmap and an empty job; another queue is
    /// `PMERR_SPL_QUEUE_NOT_FOUND` (ADR-0202).
    pub(super) fn open_printer_dc(&self, tid: u32, count: u32, pdop: u32) -> u32 {
        use super::mutex_ext::MutexExt;
        let queue = if count >= 1 && pdop != 0 {
            match self.guest_read::<u32>(pdop) {
                Some(0) => String::new(),
                Some(psz) => self.read_guest_string(psz),
                None => { self.pm_error(tid, PMERR_INVALID_PARAMETERS); return DEV_ERROR; }
            }
        } else { String::new() };
        if !queue.is_empty() && !queue.eq_ignore_ascii_case(PDF_QUEUE) {
            self.pm_error(tid, PMERR_SPL_QUEUE_NOT_FOUND);
            return DEV_ERROR;
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.bitmap_room(PAGE_CX, PAGE_CY) { drop(wm); self.pm_error(tid, PMERR_INSUFFICIENT_MEMORY); return DEV_ERROR; }
        let page = wm.create_bitmap(crate::gui::surface::Surface::new(PAGE_CX, PAGE_CY), 24, 1);
        clear_page(&mut wm, page);
        let hdc = wm.open_dc(super::pm_types::DeviceContext::Printer(page));
        wm.print_jobs.insert(hdc, PrintJob::default());
        hdc
    }

    /// The page drawn so far added to `hdc`'s job, and a white one started;
    /// false past the job's bounds.
    fn finish_page(&self, hdc: u32, page: u32) -> bool {
        use super::mutex_ext::MutexExt;
        let Some(rgb) = page_rgb(&self.shared.window_mgr, page) else { return false };
        let zlib_rgb = super::print_pdf::compress_rgb(&rgb);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // The process's jobs together are bounded too: a job a DC.
        let held: usize = wm.print_jobs.values().map(|j| j.bytes).sum();
        if held.saturating_add(zlib_rgb.len()) > MAX_PROCESS_JOB_BYTES { return false; }
        let Some(job) = wm.print_jobs.get_mut(&hdc) else { return false };
        if job.pages.len() >= MAX_JOB_PAGES || job.bytes.saturating_add(zlib_rgb.len()) > MAX_JOB_BYTES { return false; }
        job.bytes += zlib_rgb.len();
        job.pages.push(super::print_pdf::Page { width: PAGE_CX, height: PAGE_CY, zlib_rgb });
        clear_page(&mut wm, page);
        true
    }

    /// Write `job` as a PDF file in `SPOOL_DIR`, named after its document
    /// and its number, never replacing a file; the number.
    fn write_spool_file(&self, job: &PrintJob) -> Option<u16> {
        use super::mutex_ext::MutexExt;
        use super::vfs::{FileAttribute, OpenFlags, OpenMode, SharingMode};
        use std::sync::atomic::{AtomicU16, Ordering};
        static NEXT_JOB: AtomicU16 = AtomicU16::new(1);
        let doc = job.doc.clone().unwrap_or_default();
        let bytes = super::print_pdf::document(&doc, &job.pages, PRINTER_DPI);
        let base = spool_name(&doc);
        let (handle, target, id, name) = {
            let mut dm = self.shared.drive_mgr.lock_or_recover();
            let _ = dm.create_dir(SPOOL_DIR);
            let mut found = None;
            // Numbers already taken in the folder (other processes' jobs)
            // are passed over, so a file is never replaced.
            for _ in 0..MAX_SPOOL_TRIES {
                let id = NEXT_JOB.fetch_add(1, Ordering::Relaxed).max(1);
                let name = format!("{SPOOL_DIR}\\{base}-{id}.PDF");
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
        for (ord, name) in [(605, "DevEscape"), (609, "DevPostDeviceModes")] {
            assert!(table.contains(&format!("| {ord} | {name} |")), "{name} is PMGPI.{ord}");
            assert!(src.contains(&format!("{ord} => {{\n                // {name}(")), "{name} arm");
        }
    }

    #[test]
    fn levels_and_computer_names() {
        assert_eq!(enum_result(SplEnum::Queue, 3, false), NO_ERROR);
        assert_eq!(enum_result(SplEnum::Queue, 6, false), NO_ERROR);
        assert_eq!(enum_result(SplEnum::Queue, 7, false), ERROR_INVALID_LEVEL);
        assert_eq!(enum_result(SplEnum::Printer, 0, false), NO_ERROR);
        assert_eq!(enum_result(SplEnum::Printer, 1, false), ERROR_INVALID_LEVEL);
        assert_eq!(enum_result(SplEnum::Device, 3, false), NO_ERROR);
        assert_eq!(enum_result(SplEnum::Device, 4, false), ERROR_INVALID_LEVEL);
        assert_eq!(enum_result(SplEnum::Other, 99, false), NO_ERROR);
        assert_eq!(enum_result(SplEnum::Queue, 3, true), NERR_InvalidComputer, "no network spooler");
        assert_eq!(qm_open_error(true), PMERR_SPL_QUEUE_NOT_FOUND);
        assert_eq!(qm_open_error(false), PMERR_SPL_NO_DEFAULT_QUEUE);
    }

    #[test]
    fn enumerations_return_empty_lists() {
        let l = Loader::new_mock();
        for p in 0..3 { l.guest_write::<u32>(BUF + 4 * p, 0xDEAD).unwrap(); }
        let (ret, tot, need) = (BUF, BUF + 4, BUF + 8);
        // SplEnumQueue(NULL, 3, pBuf, cbBuf, &ret, &tot, &need, NULL)
        assert_eq!(spl(&l, 399, &[0, 3, BUF + 64, 256, ret, tot, need, 0]), NO_ERROR);
        for p in [ret, tot, need] { assert_eq!(l.guest_read::<u32>(p), Some(0)); }
        // SplEnumPrinter(NULL, 0, SPL_PR_QUEUE, …)
        l.guest_write::<u32>(ret, 7).unwrap();
        assert_eq!(spl(&l, 441, &[0, 0, 1, BUF + 64, 256, ret, tot, need, 0]), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(ret), Some(0));
        assert_eq!(spl(&l, 441, &[0, 1, 1, BUF + 64, 256, ret, tot, need, 0]), ERROR_INVALID_LEVEL);
        for ord in [382, 406, 407, 408] {
            assert_eq!(spl(&l, ord, &[0, 0, 0, 0, ret, tot, need, 0]), NO_ERROR, "ordinal {ord}");
        }
        // NULL count pointers are not written.
        assert_eq!(spl(&l, 399, &[0, 0, 0, 0, 0, 0, 0, 0]), NO_ERROR);
        // A computer name.
        l.guest_write_bytes(BUF + 32, b"\\\\SERVER\0").unwrap();
        assert_eq!(spl(&l, 399, &[BUF + 32, 3, 0, 0, ret, tot, need, 0]), NERR_InvalidComputer);
    }

    #[test]
    fn queries_find_nothing() {
        let l = Loader::new_mock();
        l.guest_write_bytes(BUF + 32, b"LPT1Q\0").unwrap();
        l.guest_write::<u32>(BUF, 99).unwrap();
        assert_eq!(spl(&l, 397, &[0, BUF + 32, 3, BUF + 64, 256, BUF]), NERR_QNotFound);
        assert_eq!(l.guest_read::<u32>(BUF), Some(0));
        assert_eq!(spl(&l, 381, &[0, BUF + 32, 0, BUF + 64, 256, BUF]), NERR_DestNotFound);
    }

    #[test]
    fn queue_manager_calls_fail_with_the_documented_errors() {
        let l = Loader::new_mock();
        // DEVOPENSTRUC-like data: queue name first.
        l.guest_write_bytes(BUF + 32, b"PRINTQ\0").unwrap();
        l.guest_write::<u32>(BUF, BUF + 32).unwrap();
        assert_eq!(spl(&l, 301, &[BUF + 40, 4, BUF]), SPL_ERROR);
        assert_eq!(last_error(&l), PMERR_SPL_QUEUE_NOT_FOUND);
        assert_eq!(spl(&l, 301, &[0, 0, 0]), SPL_ERROR);
        assert_eq!(last_error(&l), PMERR_SPL_NO_DEFAULT_QUEUE);
        for (ord, args) in [(302, vec![1, 0]), (303, vec![1]), (304, vec![1, 4, BUF]),
                            (305, vec![1]), (306, vec![1]), (308, vec![1])] {
            assert_eq!(spl(&l, ord, &args), SPL_ERROR, "ordinal {ord}");
            assert_eq!(last_error(&l), PMERR_SPL_INV_HSPL, "ordinal {ord}");
        }
    }

    #[test]
    fn device_escapes_and_job_properties_are_not_available() {
        let l = Loader::new_mock();
        let hdc = l.shared.window_mgr.lock_or_recover().open_dc(crate::loader::pm_types::DeviceContext::Memory);
        let arg = |args: [u32; 6]| move |off: u64| args[(off / 4) as usize - 1];
        assert_eq!(l.handle_print_call(0, 605, &arg([hdc, 8150, 0, 0, 0, 0])), Some(DEVESC_NOTIMPLEMENTED as u32));
        assert_eq!(l.handle_print_call(0, 605, &arg([0xBAD, 8150, 0, 0, 0, 0])), Some(DEVESC_ERROR as u32));
        assert_eq!(last_error(&l), PMERR_INV_HDC);
        assert_eq!(l.handle_print_call(0, 609, &arg([0; 6])), Some(DPDM_ERROR as u32));
        assert_eq!(last_error(&l), PMERR_DRIVER_NOT_FOUND);
        assert_eq!(l.handle_print_call(0, 610, &arg([0; 6])), None, "DevOpenDC is pm_bitmap.rs's");
    }
}
