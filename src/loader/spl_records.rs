// SPDX-License-Identifier: GPL-3.0-or-later

//! What the spooler's enumerations and queries tell of the PDF printer
//! (ADR-0238): its queue, printer, port, driver and queue processor, as the
//! records of `<pmspl.h>` at each information level, and how such a record
//! lies in the program's buffer at both widths. No guest memory here:
//! `pmspl.rs` has the calls.

use super::constants::ERROR_MORE_DATA;
use super::print_forms::DRIVER_AND_DEVICE;

/// The name of the queue, the printer and the port alike (ADR-0202).
pub const PDF_QUEUE: &str = "PDF";
/// The queue processor: OS/2's own name, whose work is `print_pdf.rs`'s.
const QUEUE_PROCESSOR: &str = "PMPRINT";
/// The comment a user reads beside the queue and the printer.
const COMMENT: &str = "PDF files in C:\\SPOOL";
/// Room for a port's or device's, a queue processor's, and a driver's and
/// its device's name, final NUL included (`PDLEN`, `QNLEN`,
/// `DRIV_NAME_SIZE`, `DRIV_DEVICENAME_SIZE` and one).
const PORT_ROOM: usize = 9;
const PROCESSOR_ROOM: usize = 13;
const DRIVER_ROOM: usize = 9;
const DEVICE_ROOM: usize = 32;
/// `PRQ_DEF_PRIORITY`, `PRQ3_TYPE_APPDEFAULT`: the default queue.
const DEFAULT_PRIORITY: u16 = 5;
const TYPE_DEFAULT_QUEUE: u16 = 4;
/// `SplEnumPrinter`'s types: a queue, a device without one, a device of a
/// queue; and its restriction to this computer.
pub const SPL_PR_QUEUE: u32 = 1;
pub const SPL_PR_QUEUED_DEVICE: u32 = 4;
/// `NERR_BufTooSmall` (`NERR_BASE` + 23): no room for a record's own fields.
#[allow(non_upper_case_globals)]
pub const NERR_BufTooSmall: u32 = 2123;

/// What an enumeration lists, or a query tells one of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplObject {
    Queue,
    /// `SplEnumPrinter`, with its types.
    Printer(u32),
    Device,
    Driver,
    Port,
    QueueProcessor,
}

/// A field of a record.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Field {
    Short(u16),
    Long(u32),
    /// A name within the record, in this much room.
    Name(&'static str, usize),
    /// A pointer to text after the records, or NULL.
    Text(Option<&'static str>),
    /// A pointer to the job properties, after the records.
    JobProps,
}

/// The records of an object at a level: what fits a buffer of any width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Records(Vec<Vec<Field>>);

/// The records of `object` at information level `level`; `None` for a level
/// the reference does not give it.
pub fn records(object: SplObject, level: u32) -> Option<Records> {
    use Field::{JobProps, Long, Name, Short, Text};
    let text = |s: &'static str| Text(Some(s));
    let queue = || vec![text(PDF_QUEUE), Short(DEFAULT_PRIORITY), Short(0), Short(0), Short(TYPE_DEFAULT_QUEUE), text(""), text(QUEUE_PROCESSOR),
                        text(""), text(COMMENT), Short(0), Short(0), text(PDF_QUEUE), text(DRIVER_AND_DEVICE), JobProps];
    // On no other computer.
    let remote = || { let mut f = queue(); f.extend([Text(None), Text(None)]); f };
    let printer = |kind: u32| vec![Long(kind), Text(None), text(PDF_QUEUE), text(COMMENT), text(PDF_QUEUE)];
    Some(Records(match (object, level) {
        // Level 4 is level 3, and level 7 too, with the queue's jobs after
        // it: there never is one.
        (SplObject::Queue, 3 | 4 | 7) => vec![queue()],
        (SplObject::Queue, 5) => vec![vec![text(PDF_QUEUE)]],
        (SplObject::Queue, 6) => vec![remote()],
        (SplObject::Printer(kinds), 0) => [SPL_PR_QUEUE, SPL_PR_QUEUED_DEVICE].into_iter().filter(|k| kinds & k != 0).map(printer).collect(),
        (SplObject::Device, 0) => vec![vec![Name(PDF_QUEUE, PORT_ROOM)]],
        (SplObject::Device, 2) => vec![vec![text(PDF_QUEUE)]],
        (SplObject::Device, 3) => vec![vec![text(PDF_QUEUE), text(""), text(PDF_QUEUE), Short(0), Short(0), text(""), text(COMMENT),
                                            text(DRIVER_AND_DEVICE), Short(0), Short(0)]],
        (SplObject::Driver, 0) => vec![vec![Name(DRIVER_AND_DEVICE, DRIVER_ROOM + DEVICE_ROOM)]],
        (SplObject::Port, 0) => vec![vec![Name(PDF_QUEUE, PORT_ROOM)]],
        // The port driver is Warpine itself: no file is.
        (SplObject::Port, 1) => vec![vec![text(PDF_QUEUE), text(PDF_QUEUE), text("")]],
        (SplObject::QueueProcessor, 0) => vec![vec![Name(QUEUE_PROCESSOR, PROCESSOR_ROOM)]],
        _ => return None,
    }))
}

impl Records {
    pub fn count(&self) -> usize { self.0.len() }

    /// The buffer at address `base` holding these records: their fields one
    /// after another, pointers `wide` or not, then what they point to.
    pub fn image(&self, base: u64, wide: bool, job_props: &[u8]) -> Image {
        let pointer = if wide { 8 } else { 4 };
        let size = |f: &Field| match f { Field::Short(_) => 2, Field::Long(_) => 4, Field::Name(_, room) => *room, Field::Text(_) | Field::JobProps => pointer };
        let fields = || self.0.iter().flatten();
        let fixed: usize = fields().map(size).sum();
        // The job properties come first: their fields want a multiple of four.
        let (mut bytes, mut after) = (Vec::with_capacity(fixed), Vec::new());
        let props_at = fixed.next_multiple_of(4);
        if fields().any(|f| *f == Field::JobProps) {
            after.resize(props_at - fixed, 0);
            after.extend_from_slice(job_props);
        }
        for field in fields() {
            let address = match field {
                Field::Short(v) => { bytes.extend_from_slice(&v.to_le_bytes()); continue; }
                Field::Long(v) => { bytes.extend_from_slice(&v.to_le_bytes()); continue; }
                Field::Name(name, room) => {
                    let end = bytes.len() + room;
                    bytes.extend_from_slice(name.as_bytes());
                    bytes.resize(end, 0);
                    continue;
                }
                Field::Text(None) => 0,
                Field::JobProps => base.wrapping_add(props_at as u64),
                Field::Text(Some(text)) => {
                    let at = base.wrapping_add((fixed + after.len()) as u64);
                    after.extend_from_slice(text.as_bytes());
                    after.push(0);
                    at
                }
            };
            bytes.extend_from_slice(&address.to_le_bytes()[..pointer]);
        }
        bytes.append(&mut after);
        Image { bytes, fixed }
    }
}

/// Records as they lie in the program's buffer.
pub struct Image {
    pub bytes: Vec<u8>,
    /// How much of it the records are, without what they point to.
    fixed: usize,
}

impl Image {
    /// Why a buffer of `room` bytes does not hold it: too small for the
    /// records, or for what they point to.
    pub fn too_large_for(&self, room: usize) -> Option<u32> {
        if room < self.fixed { Some(NERR_BufTooSmall) } else if room < self.bytes.len() { Some(ERROR_MORE_DATA) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROPS: [u8; 4] = [1, 2, 3, 4];

    fn image(object: SplObject, level: u32, base: u64, wide: bool) -> Vec<u8> {
        records(object, level).unwrap().image(base, wide, &PROPS).bytes
    }

    /// The text at `address` of a buffer at `base`.
    fn text(bytes: &[u8], base: u64, address: u64) -> String {
        let rest = &bytes[(address - base) as usize..];
        String::from_utf8(rest[..rest.iter().position(|&b| b == 0).unwrap()].to_vec()).unwrap()
    }

    #[test]
    fn only_the_documented_levels_are_there() {
        for (object, levels) in [(SplObject::Queue, &[3, 4, 5, 6, 7][..]), (SplObject::Printer(7), &[0]), (SplObject::Device, &[0, 2, 3]),
                                 (SplObject::Driver, &[0]), (SplObject::Port, &[0, 1]), (SplObject::QueueProcessor, &[0])] {
            let there: Vec<u32> = (0..10).chain([u32::MAX]).filter(|&l| records(object, l).is_some()).collect();
            assert_eq!(there, levels, "{object:?}");
        }
    }

    #[test]
    fn a_queue_record_lies_as_prqinfo3() {
        const BASE: u64 = 0x5000;
        let b = image(SplObject::Queue, 3, BASE, false);
        let long = |o: usize| u64::from(u32::from_le_bytes(b[o..o + 4].try_into().unwrap()));
        let short = |o: usize| u16::from_le_bytes(b[o..o + 2].try_into().unwrap());
        assert_eq!([0, 12, 16, 20, 24, 32, 36].map(|o| text(&b, BASE, long(o))),
                   ["PDF", "", "PMPRINT", "", COMMENT, "PDF", DRIVER_AND_DEVICE]);
        assert_eq!([4, 6, 8, 10, 28, 30].map(short), [5, 0, 0, 4, 0, 0]);
        assert_eq!(long(40), BASE + 44, "the job properties, right after the record");
        assert_eq!(b[44..48], PROPS);
        assert_eq!(b.last(), Some(&0));
    }

    /// A WE program's records have pointers of 8 bytes, its own addresses.
    #[test]
    fn a_wide_record_points_past_4_gb() {
        const BASE: u64 = 0x12_3456_7000;
        let b = image(SplObject::Queue, 6, BASE, true);
        let long = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        assert_eq!([0, 16, 24, 32, 40, 52, 60].map(|o| text(&b, BASE, long(o))),
                   ["PDF", "", "PMPRINT", "", COMMENT, "PDF", DRIVER_AND_DEVICE]);
        assert_eq!([long(68), long(76), long(84)], [BASE + 92, 0, 0], "job properties; no other computer");
        assert_eq!(b[92..96], PROPS);
        assert_eq!(records(SplObject::Queue, 7), records(SplObject::Queue, 3), "level 7 is level 3 with its jobs");
    }

    #[test]
    fn names_within_a_record_fill_their_room() {
        let b = image(SplObject::Driver, 0, 0, false);
        assert_eq!((b.len(), &b[..24]), (41, &b"PDF.Warpine PDF Printer\0"[..]), "one name, DRIVER.DEVICE");
        assert_eq!(image(SplObject::QueueProcessor, 0, 0, true).len(), 13);
        assert_eq!([SplObject::Device, SplObject::Port].map(|o| image(o, 0, 0, false)), [b"PDF\0\0\0\0\0\0"; 2].map(|b| b.to_vec()));
    }

    #[test]
    fn printers_are_listed_by_their_types() {
        let kinds = |asked: u32| records(SplObject::Printer(asked), 0).unwrap().count();
        assert_eq!([0, 1, 2, 4, 5, 0x107].map(kinds), [0, 1, 0, 1, 2, 2]);
        assert!(image(SplObject::Printer(2), 0, 0, false).is_empty());
        let b = image(SplObject::Printer(5), 0, 0x100, false);
        assert_eq!((b[0], b[20]), (1, 4), "the queue, then its device");
        assert_eq!(text(&b, 0x100, u64::from(b[28]) | u64::from(b[29]) << 8), "PDF");
    }

    #[test]
    fn a_small_buffer_has_its_error() {
        let i = records(SplObject::Queue, 5).unwrap().image(0, false, &PROPS);
        assert_eq!([0, 3, 4, 7, 8, 100].map(|room| i.too_large_for(room)),
                   [Some(NERR_BufTooSmall), Some(NERR_BufTooSmall), Some(ERROR_MORE_DATA), Some(ERROR_MORE_DATA), None, None]);
    }
}
