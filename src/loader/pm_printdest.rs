// SPDX-License-Identifier: GPL-3.0-or-later

//! The `PRINTDEST` of `DM_PRINTOBJECT` and `DM_PRINT`: what a printer object
//! tells the source of something dropped on it about the printer, for
//! `DevPostDeviceModes` and `DevOpenDC` (the PM Reference).
//!
//! A source in another program cannot read the printer object's memory, so
//! the structure goes to it in a block of the session's arena, laid out for
//! both widths: the 32-bit structure at the block's start, a WE program's at
//! [`WE_AT`], the strings and the driver's data once after them. The
//! receiving side takes the one of its own width ([`for_receiver`]). The
//! block is the receiver's until it ends: the Reference tells it to copy
//! what it needs, and a thread of its own may still be doing so.

use super::shared_arena::in_arena;
use super::Loader;

pub const DM_PRINTOBJECT: u32 = 0x0320;
pub const DM_PRINT: u32 = 0x032A;

/// Where a WE program's structure lies in the block. The 32-bit one, and
/// its array, end before it.
const WE_AT: u32 = 0x80;
/// Where the strings start.
const TEXTS_AT: u32 = 0x100;
/// A `DEVOPENSTRUC`'s fields, and which of them is the driver's data.
const OPEN_FIELDS: u32 = 9;
const FIELD_PDRIV: u32 = 2;
/// The longest string taken over, and the most driver's data (Warpine's
/// bounds).
const MAX_TEXT: usize = 1024;
const MAX_DRIVDATA: u32 = 0x8000;

/// A `PRINTDEST`'s layout at one width (PM's headers pack to 2): its size, where its fields lie, and
/// a pointer's size.
struct Layout {
    size: u32,
    token: u32,
    count: u32,
    data: u32,
    fl: u32,
    printer: u32,
    pointer: u32,
}

const LAYOUT_32: Layout = Layout { size: 28, token: 8, count: 12, data: 16, fl: 20, printer: 24, pointer: 4 };
const LAYOUT_WE: Layout = Layout { size: 40, token: 8, count: 16, data: 20, fl: 28, printer: 32, pointer: 8 };
/// `lType`, at both widths.
const PD_TYPE: u32 = 4;

/// Whether `msg`'s mp2 is a `PRINTDEST`.
pub fn carries_print_dest(msg: u32) -> bool {
    matches!(msg, DM_PRINTOBJECT | DM_PRINT)
}

/// What a `PRINTDEST` says, out of any program's memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PrintDest {
    kind: u32,
    token: Option<Vec<u8>>,
    /// `DevOpenDC`'s fields; the driver's data as they are.
    data: Vec<Option<Vec<u8>>>,
    fl: u32,
    printer: Option<Vec<u8>>,
}

impl Loader {
    /// Pointer at `at` of a structure laid out as `lay` says; `None` when it
    /// cannot be read or is no memory of a WE program's below 4 GB or in
    /// the pool's window, 0 for none.
    fn dest_pointer(&self, at: u32, lay: &Layout) -> Option<u32> {
        if lay.pointer == 4 { return self.guest_read::<u32>(at); }
        self.we_lower(self.guest_read::<u64>(at)?)
    }

    /// The bytes at `p` up to a null, with it; `None` when there is none
    /// within [`MAX_TEXT`].
    fn dest_text(&self, p: u32) -> Option<Vec<u8>> {
        let mut text = Vec::new();
        loop {
            let b = self.guest_read::<u8>(p.checked_add(text.len() as u32)?)?;
            text.push(b);
            if b == 0 { return Some(text); }
            if text.len() >= MAX_TEXT { return None; }
        }
    }

    /// The `PRINTDEST` at `p`, laid out as `lay` says.
    fn read_print_dest(&self, p: u32, lay: &Layout) -> Option<PrintDest> {
        let text = |at: u32| match self.dest_pointer(at, lay)? {
            0 => Some(None),
            s => self.dest_text(s).map(Some),
        };
        if self.guest_read::<u32>(p)? != lay.size { return None; }
        let field = |off: u32| p.checked_add(off);
        let array = self.dest_pointer(field(lay.data)?, lay)?;
        let count = if array == 0 { 0 } else { self.guest_read::<u32>(field(lay.count)?)?.min(OPEN_FIELDS) };
        let mut data = Vec::new();
        for i in 0..count {
            let at = array.checked_add(i * lay.pointer)?;
            data.push(match self.dest_pointer(at, lay)? {
                0 => None,
                d if i == FIELD_PDRIV => {
                    let cb = self.guest_read::<u32>(d)?;
                    if !(4..=MAX_DRIVDATA).contains(&cb) { return None; }
                    Some(self.guest_read_bytes(d, cb as usize)?)
                }
                s => Some(self.dest_text(s)?),
            });
        }
        Some(PrintDest {
            kind: self.guest_read::<u32>(field(PD_TYPE)?)?,
            token: text(field(lay.token)?)?,
            data,
            fl: self.guest_read::<u32>(field(lay.fl)?)?,
            printer: text(field(lay.printer)?)?,
        })
    }

    /// Write `dest` at `at` as `lay` says, its array after it; `places` is
    /// where the strings and the data lie: the token, the fields, the
    /// printer (0: none).
    fn write_print_dest(&self, at: u32, lay: &Layout, dest: &PrintDest, places: &[u32]) {
        let word = |off: u32, v: u32| self.write_out::<u32>(at + off, v);
        let pointer = |off: u32, v: u32| {
            if lay.pointer == 4 { self.write_out::<u32>(at + off, v) } else { self.write_out::<u64>(at + off, u64::from(v)) }
        };
        let n = dest.data.len() as u32;
        word(0, lay.size);
        word(PD_TYPE, dest.kind);
        pointer(lay.token, places[0]);
        word(lay.count, n);
        pointer(lay.data, if n == 0 { 0 } else { at + lay.size });
        word(lay.fl, dest.fl);
        pointer(lay.printer, places[places.len() - 1]);
        for (i, &p) in places[1..places.len() - 1].iter().enumerate() { pointer(lay.size + i as u32 * lay.pointer, p); }
    }

    /// The `PRINTDEST` at `p` in a block of the session's arena that a
    /// program of either width reads (the module's comment); `None` when it
    /// is not a `PRINTDEST` or there is no memory.
    pub(super) fn print_dest_block(&self, p: u32) -> Option<u32> {
        let dest = self.read_print_dest(p, if self.is_we() { &LAYOUT_WE } else { &LAYOUT_32 })?;
        let parts: Vec<Option<&Vec<u8>>> =
            std::iter::once(&dest.token).chain(&dest.data).chain(std::iter::once(&dest.printer)).map(Option::as_ref).collect();
        // The driver's data start with a LONG: each part on a multiple of 4.
        let room = |part: &Vec<u8>| (part.len() as u32).next_multiple_of(4);
        let block = self.drag_block_alloc(TEXTS_AT + parts.iter().flatten().map(|b| room(b)).sum::<u32>())?;
        let mut next = block + TEXTS_AT;
        let places: Vec<u32> = parts.iter().map(|part| part.map_or(0, |bytes| {
            let at = next;
            next += room(bytes);
            self.write_out_bytes(at, bytes);
            at
        })).collect();
        self.write_print_dest(block, &LAYOUT_32, &dest, &places);
        self.write_print_dest(block + WE_AT, &LAYOUT_WE, &dest, &places);
        Some(block)
    }

    /// mp2 of `msg` as this program reads it: the `PRINTDEST` of its own
    /// width in a block another program made.
    pub(super) fn print_dest_for_receiver(&self, msg: u32, mp2: u64) -> u64 {
        let other = u32::try_from(mp2).ok().filter(|&p| carries_print_dest(msg) && self.is_we() && in_arena(p));
        match other {
            Some(p) if self.guest_read::<u32>(p) == Some(LAYOUT_32.size) => u64::from(p + WE_AT),
            _ => mp2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u32 = 0x0010_0000;

    /// A 32-bit `PRINTDEST` at `AT` with the PDF printer's fields and two
    /// words of driver's data.
    fn dest(l: &Loader) {
        let word = |off: u32, v: u32| l.guest_write::<u32>(AT + off, v).unwrap();
        for (off, v) in [(0, 28), (4, 5), (8, AT + 0x100), (12, 4), (16, AT + 0x40), (20, 3), (24, AT + 0x120)] { word(off, v); }
        for (i, v) in [AT + 0x120, AT + 0x120, AT + 0x140, 0].into_iter().enumerate() { word(0x40 + 4 * i as u32, v); }
        l.guest_write_bytes(AT + 0x100, b"*\0").unwrap();
        l.guest_write_bytes(AT + 0x120, b"PDF\0").unwrap();
        word(0x140, 8);
        word(0x144, 0x1234_5678);
    }

    /// Both widths find the same printer in the block.
    #[test]
    fn a_printers_description_is_read_at_either_width() {
        let l = Loader::new_mock();
        dest(&l);
        let block = l.print_dest_block(AT).unwrap();
        let pdf = || Some(b"PDF\0".to_vec());
        let all = PrintDest {
            kind: 5, token: Some(b"*\0".to_vec()), fl: 3, printer: pdf(),
            data: vec![pdf(), pdf(), Some([8u32.to_le_bytes(), 0x1234_5678u32.to_le_bytes()].concat()), None],
        };
        assert_eq!(l.read_print_dest(block, &LAYOUT_32), Some(all.clone()));
        assert_eq!(l.read_print_dest(block + WE_AT, &LAYOUT_WE), Some(all));
        // A 32-bit program reads the block's start, any other message's mp2
        // stays what it is.
        assert_eq!(l.print_dest_for_receiver(DM_PRINTOBJECT, block.into()), u64::from(block));
        assert_eq!(l.print_dest_for_receiver(0x0321, u64::MAX), u64::MAX);
    }

    /// What is no `PRINTDEST` is refused, not copied.
    #[test]
    fn a_broken_description_is_refused() {
        let l = Loader::new_mock();
        for (off, v) in [(0, 27), (8, 0xFFFF_FFFF), (16, 0xFFFF_FFF0), (24, 0xFFFF_FFFF)] {
            dest(&l);
            l.guest_write::<u32>(AT + off, v).unwrap();
            assert_eq!(l.print_dest_block(AT), None, "{off}");
        }
        for cb in [3, MAX_DRIVDATA + 1] {
            dest(&l);
            l.guest_write::<u32>(AT + 0x140, cb).unwrap();
            assert_eq!(l.print_dest_block(AT), None, "{cb} bytes of driver's data");
        }
        dest(&l);
        l.guest_write_bytes(AT + 0x100, &[b'x'; MAX_TEXT + 1]).unwrap();
        assert_eq!(l.print_dest_block(AT), None, "a string without an end");
        // No fields at all is a printer too.
        dest(&l);
        l.guest_write::<u32>(AT + 16, 0).unwrap();
        assert!(l.print_dest_block(AT).is_some());
    }
}
