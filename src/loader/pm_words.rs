// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A window's words: the bytes its class reserves for the program
//! (`cbWindowData` of `WinRegisterClass`), one area whichever call reads or
//! writes it (ADR-0249, PM Reference `WinSetWindowULong`: "the units of
//! index are bytes").
//!
//! The area grows as it is written, so a window costs nothing for words it
//! does not use; where it ends is checked before
//! (`pm_error::window_word_in_range`).

use std::collections::HashMap;

/// The most bytes a class may reserve for a window (Warpine's bound,
/// unverified: the documents name none).
pub const MAX_CLASS_WINDOW_DATA: u32 = 0x1_0000;

/// The bytes [`WindowWords::was_set`] can tell about: a frame's own words
/// (`QWS_FLAGS` ... `QWS_YMINIMIZE`) are among them.
const TOLD_BYTES: usize = 64;

/// The words of one window.
#[derive(Default)]
pub struct WindowWords {
    bytes: Vec<u8>,
    /// Which of the first [`TOLD_BYTES`] bytes were written, a bit each.
    set: u64,
    /// The reserved words at negative indices Warpine gives no meaning.
    reserved: HashMap<i32, u32>,
    /// Pointers `WinSetWindowPtr` was given in a WE program's reservation
    /// area, whole (ADR-0213 stage 5b): the word holds the low half, and
    /// one that no longer matches it was set since.
    wide: HashMap<i32, u64>,
}

impl WindowWords {
    fn read<const N: usize>(&self, index: usize) -> [u8; N] {
        let mut out = [0; N];
        for (i, b) in out.iter_mut().enumerate() {
            *b = index.checked_add(i).and_then(|at| self.bytes.get(at)).copied().unwrap_or(0);
        }
        out
    }

    fn write(&mut self, index: usize, value: &[u8]) {
        // The class's bound, checked by the caller, is never past this one.
        let Some(end) = index.checked_add(value.len()).filter(|&e| e <= MAX_CLASS_WINDOW_DATA as usize) else { return };
        if self.bytes.len() < end { self.bytes.resize(end, 0); }
        self.bytes[index..end].copy_from_slice(value);
        for i in index..end.min(TOLD_BYTES) { self.set |= 1 << i; }
    }

    /// The 32-bit word at `index`; 0 when it was never set.
    pub fn long(&self, index: i32) -> u32 {
        match usize::try_from(index) {
            Ok(i) => u32::from_le_bytes(self.read(i)),
            Err(_) => self.reserved.get(&index).copied().unwrap_or(0),
        }
    }

    pub fn set_long(&mut self, index: i32, value: u32) {
        match usize::try_from(index) {
            Ok(i) => self.write(i, &value.to_le_bytes()),
            Err(_) => { self.reserved.insert(index, value); }
        }
    }

    /// The 16-bit word at `index`; 0 when it was never set.
    pub fn short(&self, index: i32) -> u16 {
        usize::try_from(index).map_or(0, |i| u16::from_le_bytes(self.read(i)))
    }

    pub fn set_short(&mut self, index: i32, value: u16) {
        if let Ok(i) = usize::try_from(index) { self.write(i, &value.to_le_bytes()); }
    }

    /// The 16-bit word at `index` when one of its bytes was ever set.
    pub fn short_if_set(&self, index: i32) -> Option<u16> {
        self.was_set(index).then(|| self.short(index))
    }

    fn was_set(&self, index: i32) -> bool {
        usize::try_from(index).is_ok_and(|i| i + 1 < TOLD_BYTES && self.set & (0b11 << i) != 0)
    }

    /// The pointer at `index` as `WinSetWindowPtr` was given it, when it
    /// is one kept whole that no other call has written over since.
    pub fn wide(&self, index: i32) -> Option<u64> {
        self.wide.get(&index).copied().filter(|&va| va as u32 == self.long(index))
    }

    /// `WinSetWindowPtr`: `low`, or the low half of `whole`, which is kept.
    pub fn set_pointer(&mut self, index: i32, low: u32, whole: Option<u64>) {
        self.set_long(index, low);
        match whole {
            Some(va) => { self.wide.insert(index, va); }
            None => { self.wide.remove(&index); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_of_every_size_are_bytes_of_one_area() {
        let mut w = WindowWords::default();
        w.set_short(0, 0x1122);
        w.set_short(2, 0x3344);
        assert_eq!(w.long(0), 0x3344_1122);
        w.set_long(2, 0xAABB_CCDD);
        assert_eq!((w.short(0), w.short(2), w.short(4), w.short(1)), (0x1122, 0xCCDD, 0xAABB, 0xDD11));
        assert_eq!(w.long(100), 0, "never set");
        // The last bytes of the area, and none past it.
        let last = MAX_CLASS_WINDOW_DATA as i32 - 4;
        w.set_long(last, 7);
        w.set_long(last + 1, 9);
        w.set_long(i32::MAX, 9);
        assert_eq!((w.long(last), w.bytes.len()), (7, MAX_CLASS_WINDOW_DATA as usize));
    }

    #[test]
    fn a_frames_words_tell_whether_they_were_set() {
        let mut w = WindowWords::default();
        assert_eq!(w.short_if_set(0x14), None);
        w.set_long(0x0C, 0);
        assert_eq!((w.short_if_set(0x0C), w.short_if_set(0x0E), w.short_if_set(0x10)), (Some(0), Some(0), None));
        assert_eq!((w.short_if_set(-1), w.short_if_set(63), w.short_if_set(i32::MAX)), (None, None, None));
    }

    #[test]
    fn a_whole_pointer_ends_with_its_low_half() {
        let mut w = WindowWords::default();
        w.set_pointer(4, 0x5678, Some(0x12_0000_5678));
        assert_eq!((w.wide(4), w.long(4)), (Some(0x12_0000_5678), 0x5678));
        w.set_short(4, 1);
        assert_eq!(w.wide(4), None, "written over");
        w.set_pointer(4, 0x99, None);
        assert_eq!((w.wide(4), w.long(4)), (None, 0x99));
    }
}
