// SPDX-License-Identifier: GPL-3.0-or-later
//! Records of Warpine's own calls that begin with their size (ADR-0246
//! decision 2), so that a later Warpine can add to them.
//!
//! A record a program passes is taken when it is as long as the version of
//! it that this Warpine knows. A longer one, of a later Warpine, is taken
//! when all it adds is 0, which asks for nothing this one could miss. A
//! shorter one is none of any version so far.

use super::guest_ptr::GuestPtr;

/// How long a record may say it is, at most: far more than any version
/// will need, and no more than a call should read.
const MAX_RECORD: u32 = 4096;

/// What a record a program passed holds, taken out member by member in the
/// order of its declaration (each at its natural alignment, no gaps).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Record {
    bytes: Vec<u8>,
    at: usize,
    wide: bool,
    /// The size it stated: in an array, the distance to the next.
    pub cb: u32,
}

impl Record {
    fn next<const N: usize>(&mut self) -> [u8; N] {
        let bytes = self.bytes[self.at..self.at + N].try_into().expect("N bytes");
        self.at += N;
        bytes
    }

    /// The next member, a `ULONG` or a handle.
    pub fn long(&mut self) -> u32 { u32::from_le_bytes(self.next()) }

    /// The next member, a `LONGLONG`.
    pub fn longlong(&mut self) -> i64 { i64::from_le_bytes(self.next()) }

    /// The next member, a `ULONG_PTR`: 4 bytes, a WE program's 8.
    pub fn word(&mut self) -> u64 { if self.wide { u64::from_le_bytes(self.next()) } else { u64::from(self.long()) } }

    /// The next member, a pointer.
    pub fn pointer(&mut self) -> GuestPtr {
        if self.wide { GuestPtr::wide(self.word()) } else { GuestPtr::narrow(self.long()) }
    }
}

impl super::Loader {
    /// The record at `at`, whose version here has `sizes[0]` bytes in a
    /// 32-bit program and `sizes[1]` in a WE one; the members after its
    /// size are next. None when it is shorter, says more than this Warpine
    /// understands, or is not the program's memory.
    pub(crate) fn sized_record(&self, at: GuestPtr, sizes: [u32; 2]) -> Option<Record> {
        let known = sizes[usize::from(self.is_we())];
        let cb = self.read_at::<u32>(at)?;
        if !(known..=MAX_RECORD).contains(&cb) { return None; }
        let mut bytes = self.read_bytes_at(at, cb as usize)?;
        if bytes[known as usize..].iter().any(|&b| b != 0) { return None; }
        bytes.truncate(known as usize);
        Some(Record { bytes, at: size_of::<u32>(), wide: self.is_we(), cb })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;

    const AT: u32 = 0x0020_0000;

    #[test]
    fn a_record_is_taken_by_the_size_it_states() {
        let l = Loader::new_mock();
        let put = |words: &[u32]| for (k, w) in words.iter().enumerate() { l.guest_write::<u32>(AT + k as u32 * 4, *w).unwrap(); };
        let at = GuestPtr::narrow(AT);
        put(&[16, 7, 0xFFFF_FFFE, 0xFFFF_FFFF, 9, 0]);
        let mut r = l.sized_record(at, [16, 32]).expect("its own size");
        assert_eq!((r.cb, r.long(), r.longlong()), (16, 7, -2));
        // Longer: what this Warpine does not know must be 0.
        put(&[24]);
        assert_eq!(l.sized_record(at, [16, 32]), None, "a member it does not know is set");
        put(&[24, 7, 1, 2, 0, 0]);
        assert_eq!(l.sized_record(at, [16, 32]).map(|mut r| (r.cb, r.long(), r.word(), r.pointer())), Some((24, 7, 1, GuestPtr::narrow(2))));
        for cb in [0, 4, 15, MAX_RECORD + 1, u32::MAX] {
            put(&[cb]);
            assert_eq!(l.sized_record(at, [16, 32]), None, "a size of {cb}");
        }
        for bad in [0, 0xFFFF_FFF0] { assert_eq!(l.sized_record(GuestPtr::narrow(bad), [16, 32]), None, "at {bad:#x}"); }
    }

    /// A WE program's words are 8 bytes, and so is its record's size
    /// another.
    #[test]
    fn a_we_programs_record_has_wide_words() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        for (k, w) in [32u32, 7, 1, 2, 3, 4, 5, 6].iter().enumerate() { l.guest_write::<u32>(AT + k as u32 * 4, *w).unwrap(); }
        let mut r = l.sized_record(GuestPtr::wide(AT.into()), [16, 32]).expect("a WE program's");
        assert_eq!((r.long(), r.word(), r.pointer(), r.longlong()), (7, 2 << 32 | 1, GuestPtr::wide(4 << 32 | 3), 6 << 32 | 5));
        l.guest_write::<u32>(AT, 16).unwrap();
        assert_eq!(l.sized_record(GuestPtr::wide(AT.into()), [16, 32]), None, "a 32-bit program's size");
    }
}
