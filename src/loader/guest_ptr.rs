//! A program's pointer at its own width (ADR-0213): what an API handler
//! takes for a pointer argument in place of a bare 32-bit address, so that
//! one handler serves 32-bit programs and WE programs, whose memory may
//! lie past 4 GB (the pool's window, ADR-0187; the reservation area,
//! ADR-0210).
//!
//! A `GuestPtr` is made only from a call's argument at the call boundary:
//! [`GuestPtr::narrow`] from a 32-bit program's stack word (or a WE call's
//! argument already lowered below 4 GB), [`GuestPtr::wide`] from a WE
//! program's register or stack slot as it passed it. Memory is reached
//! only through the accessors here, which bound it as the existing calls
//! do: below 4 GB through `guest_read_bytes` / `guest_write_bytes`, which
//! refuse Warpine's protected memory; the pool's window lowered to the
//! pool; the reservation area page by page through its entries. There is
//! no way back to a bare `u32`.

use super::constants::{ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_MEMORY};
use super::mutex_ext::MutexExt;

/// The most bytes [`super::Loader::through_low`] copies below 4 GB for a
/// handler whose insides take 32-bit addresses (as `we_exec`'s copies:
/// 1 MB).
pub(crate) const THROUGH_LOW_MAX: u32 = 0x10_0000;

/// The longest string [`super::Loader::through_low_all`] copies below
/// 4 GB, with its NUL (a path or a name, well inside it).
pub(crate) const THROUGH_LOW_STRING_MAX: usize = 0x1_0000;

/// What a handler reads or writes at one of its pointers, for
/// [`super::Loader::through_low_all`].
#[derive(Clone, Copy, Debug)]
pub(crate) enum Span {
    /// `len` bytes, written back when `written`.
    Bytes { len: u32, written: bool },
    /// A string the call only reads, to its NUL.
    Str,
}

/// Whether a written copy (`c`: the program's pointer and its length)
/// overlaps `len` bytes at `p`; only wide pointers are copied.
fn overlap(c: (GuestPtr, u32, u32, bool), p: GuestPtr, len: u32) -> bool {
    match (c.0, p) {
        (GuestPtr::Wide(a), GuestPtr::Wide(b)) => a < b.saturating_add(u64::from(len)) && b < a.saturating_add(u64::from(c.2)),
        _ => false,
    }
}

/// A program's pointer argument, at the width it was passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GuestPtr {
    /// A 32-bit address below 4 GB: a 32-bit program's, or a WE call's
    /// argument lowered or copied below 4 GB for a handler.
    Narrow(u32),
    /// A WE program's own address, as it passed it.
    Wide(u64),
}

impl GuestPtr {
    /// A 32-bit program's pointer argument.
    pub(crate) fn narrow(address: u32) -> Self {
        GuestPtr::Narrow(address)
    }

    /// A WE program's pointer argument, as it passed it.
    pub(crate) fn wide(address: u64) -> Self {
        GuestPtr::Wide(address)
    }

    /// `n` bytes on, at the pointer's width; None past its width's end.
    pub(crate) fn checked_add(self, n: u64) -> Option<Self> {
        match self {
            GuestPtr::Narrow(a) => u32::try_from(n).ok().and_then(|n| a.checked_add(n)).map(GuestPtr::Narrow),
            GuestPtr::Wide(va) => va.checked_add(n).map(GuestPtr::Wide),
        }
    }

    pub(crate) fn is_null(self) -> bool {
        matches!(self, GuestPtr::Narrow(0) | GuestPtr::Wide(0))
    }
}

/// A value the accessors read and write in the guest's byte order.
pub(crate) trait GuestValue: Copy {
    const SIZE: usize;
    fn from_le(bytes: &[u8]) -> Self;
    fn to_le(self) -> Vec<u8>;
}

macro_rules! guest_value {
    ($($t:ty),*) => {$(
        impl GuestValue for $t {
            const SIZE: usize = std::mem::size_of::<$t>();
            fn from_le(bytes: &[u8]) -> Self {
                let mut b = [0u8; std::mem::size_of::<$t>()];
                b.copy_from_slice(&bytes[..Self::SIZE]);
                <$t>::from_le_bytes(b)
            }
            fn to_le(self) -> Vec<u8> { self.to_le_bytes().to_vec() }
        }
    )*};
}
guest_value!(u32, u64);

impl super::Loader {
    /// `len` bytes at `p`; None when they are not all the program's
    /// memory (or are Warpine's protected memory).
    pub(crate) fn read_bytes_at(&self, p: GuestPtr, len: usize) -> Option<Vec<u8>> {
        match p {
            GuestPtr::Narrow(a) => self.guest_read_bytes(a, len),
            GuestPtr::Wide(va) => self.we_read_bytes(va, len),
        }
    }

    /// Write `data` at `p`; None when it is not all memory the program
    /// may write.
    #[must_use = "a failed write must fail the call"]
    pub(crate) fn write_bytes_at(&self, p: GuestPtr, data: &[u8]) -> Option<()> {
        match p {
            GuestPtr::Narrow(a) => self.guest_write_bytes(a, data),
            GuestPtr::Wide(va) => self.we_write_bytes(va, data),
        }
    }

    pub(crate) fn read_at<T: GuestValue>(&self, p: GuestPtr) -> Option<T> {
        self.read_bytes_at(p, T::SIZE).map(|b| T::from_le(&b))
    }

    #[must_use = "a failed write must fail the call"]
    pub(crate) fn write_at<T: GuestValue>(&self, p: GuestPtr, v: T) -> Option<()> {
        self.write_bytes_at(p, &v.to_le())
    }

    /// Whether `len` bytes at `p` are memory the program may write, checked
    /// before a call acts on an output (ADR-0193 rule 6).
    pub(crate) fn output_ok_at(&self, p: GuestPtr, len: usize) -> bool {
        match (self.ext_of(p), self.low_of(p)) {
            (Some(off), _) => self.ext_writable(off, len),
            (None, Some(low)) => self.guest_output_ok(low, len),
            (None, None) => false,
        }
    }

    /// `p` as an address below 4 GB, for code that takes one: a narrow
    /// pointer as it is, a wide one below 4 GB or in the pool's window
    /// lowered (`we_lower`); None for one in the reservation area or no
    /// memory of the program's.
    pub(crate) fn low_of(&self, p: GuestPtr) -> Option<u32> {
        match p {
            GuestPtr::Narrow(a) => Some(a),
            GuestPtr::Wide(va) => self.we_lower(va),
        }
    }

    /// `p`'s offset in the reservation area (ADR-0210), if it is there.
    pub(crate) fn ext_of(&self, p: GuestPtr) -> Option<u64> {
        match p {
            GuestPtr::Narrow(_) => None,
            GuestPtr::Wide(va) => self.ext_offset(va),
        }
    }

    /// Run `f`, which takes a 32-bit address, on `len` bytes at `p`: the
    /// address itself when it is below 4 GB (`low_of`), else a copy of
    /// the bytes in a block of Warpine's below it, written back after
    /// `f` when `written`. The handler names the length, which is what
    /// its own code reads or writes there, so the copy holds all of it
    /// (unlike a length guessed from the call's prototype, ADR-0213). A
    /// length past [`THROUGH_LOW_MAX`], or bytes that are not the
    /// program's, fail with `ERROR_INVALID_PARAMETER`.
    pub(crate) fn through_low(&self, p: GuestPtr, len: u32, written: bool, f: impl FnOnce(u32) -> u32) -> u32 {
        self.through_low_all(&[(p, Span::Bytes { len, written })], |a| f(a[0]))
    }

    /// [`Self::through_low`] for each of a call's pointers at once, each
    /// with what the handler reads or writes there: `f` gets their
    /// addresses below 4 GB in order. Before `f` runs, every copied span
    /// is read and every written one checked for writing (ADR-0193 rule
    /// 6), so a call that cannot give back what it writes fails before it
    /// acts; written spans past 4 GB that overlap are refused, as one
    /// copy's write-back would undo the other's. When `f` runs, the
    /// written copies go back after it; when it does not, none does.
    pub(crate) fn through_low_all(&self, ptrs: &[(GuestPtr, Span)], f: impl FnOnce(&[u32]) -> u32) -> u32 {
        // Every pointer below 4 GB (all of a 32-bit program's): as they are.
        if let Some(lows) = ptrs.iter().map(|&(p, _)| self.low_of(p)).collect::<Option<Vec<u32>>>() {
            return f(&lows);
        }
        let mut lows = Vec::with_capacity(ptrs.len());
        let mut copies: Vec<(GuestPtr, u32, u32, bool)> = Vec::new();
        let mut rc = None;
        for &(p, span) in ptrs {
            if let Some(low) = self.low_of(p) { lows.push(low); continue; }
            let (data, written) = match span {
                Span::Bytes { len, .. } if len > THROUGH_LOW_MAX => { rc = Some(ERROR_INVALID_PARAMETER); break; }
                Span::Bytes { len, written } => (self.read_bytes_at(p, len as usize), written),
                Span::Str => (self.string_bytes_at(p), false),
            };
            let Some(data) = data else { rc = Some(ERROR_INVALID_PARAMETER); break };
            let len = data.len() as u32;
            if written && (!self.output_ok_at(p, len as usize) || copies.iter().any(|c| c.3 && overlap(*c, p, len))) {
                rc = Some(ERROR_INVALID_PARAMETER);
                break;
            }
            let Some(copy) = self.alloc_for_warpine(len.max(1)) else { rc = Some(ERROR_NOT_ENOUGH_MEMORY); break };
            copies.push((p, copy, len, written));
            if self.guest_write_bytes(copy, &data).is_none() { rc = Some(ERROR_INVALID_PARAMETER); break; }
            lows.push(copy);
        }
        let rc = match rc {
            Some(refused) => refused,
            None => {
                let mut rc = f(&lows);
                for &(p, copy, len, written) in &copies {
                    // A page the program freed meanwhile fails the call.
                    if written && self.guest_read_bytes(copy, len as usize).and_then(|d| self.write_bytes_at(p, &d)).is_none() {
                        rc = ERROR_INVALID_PARAMETER;
                    }
                }
                rc
            }
        };
        let mut mem = self.shared.mem_mgr.lock_or_recover();
        for &(_, copy, _, _) in &copies { mem.free(copy); }
        rc
    }

    /// The string at `p` with its NUL, read page by page; None past
    /// [`THROUGH_LOW_STRING_MAX`] or memory that is not the program's.
    fn string_bytes_at(&self, p: GuestPtr) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut at = p;
        while out.len() < THROUGH_LOW_STRING_MAX {
            let to_page = match at {
                GuestPtr::Narrow(a) => 0x1000 - (a & 0xFFF) as usize,
                GuestPtr::Wide(va) => 0x1000 - (va & 0xFFF) as usize,
            };
            let n = to_page.min(THROUGH_LOW_STRING_MAX - out.len());
            let piece = self.read_bytes_at(at, n)?;
            if let Some(end) = piece.iter().position(|&c| c == 0) {
                out.extend_from_slice(&piece[..=end]);
                return Some(out);
            }
            out.extend_from_slice(&piece);
            at = at.checked_add(n as u64)?;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE, WE_HIGH_BASE, WE_POOL_BASE};
    use std::sync::atomic::Ordering;

    /// The accessors at both widths: a narrow pointer below 4 GB as the
    /// 32-bit calls reach it, Warpine's protected memory refused at both;
    /// a wide one in the pool's window and in the reservation area,
    /// across a page there; anything else no memory.
    #[test]
    fn pointers_reach_memory_at_their_width() {
        let l = crate::loader::Loader::new_mock();
        assert_eq!(l.write_at::<u32>(GuestPtr::narrow(0x9000), 0x1234_5678), Some(()));
        assert_eq!(l.read_at::<u32>(GuestPtr::narrow(0x9000)), Some(0x1234_5678));
        let gdt = crate::loader::constants::SYSTEM_AREA_BASE;
        assert_eq!(l.write_at::<u32>(GuestPtr::narrow(gdt), 1), None, "protected memory");
        assert_eq!(l.read_at::<u32>(GuestPtr::narrow(gdt)), None);
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let window = GuestPtr::wide(WE_HIGH_BASE + 0x2000);
        assert_eq!(l.write_at::<u64>(window, 0xAABB_CCDD_EEFF_0011), Some(()));
        assert_eq!(l.guest_read::<u64>(WE_POOL_BASE + 0x2000), Some(0xAABB_CCDD_EEFF_0011), "the window is the pool");
        assert_eq!(l.low_of(window), Some(WE_POOL_BASE + 0x2000));
        assert_eq!(l.read_at::<u32>(GuestPtr::wide(u64::from(gdt))), None, "protected below 4 GB too");
        assert_eq!(l.read_at::<u32>(GuestPtr::wide(u64::from(WE_POOL_BASE))), None, "the pool's own address is none of the program's");
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let across = GuestPtr::wide(va + 0xFFE);
        assert_eq!(l.write_at::<u32>(across, 0xCAFE_F00D), Some(()));
        assert_eq!(l.read_at::<u32>(across), Some(0xCAFE_F00D), "across a page of the area");
        assert_eq!((l.low_of(across), l.ext_of(across).is_some()), (None, true));
        assert_eq!(l.read_at::<u32>(GuestPtr::wide(va + 0x2000)), None, "past the block");
        assert!(GuestPtr::wide(0).is_null() && GuestPtr::narrow(0).is_null() && !across.is_null());
        assert_eq!(GuestPtr::narrow(u32::MAX - 3).checked_add(4), None, "a narrow pointer stays below 4 GB");
        assert_eq!(GuestPtr::narrow(8).checked_add(1 << 32), None);
        assert_eq!(GuestPtr::wide(u64::from(u32::MAX)).checked_add(1), Some(GuestPtr::wide(1 << 32)));
    }

    /// `through_low`: a pointer below 4 GB passed as it is; one in the
    /// reservation area copied below for the call and back when written,
    /// only when written; a length past the bound refused.
    #[test]
    fn through_low_copies_the_handlers_length() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        assert_eq!(l.through_low(GuestPtr::wide(0x9000), 4, true, |a| { assert_eq!(a, 0x9000); NO_ERROR }), NO_ERROR);
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        l.we_write_bytes(va, b"abcdefgh").unwrap();
        let p = GuestPtr::wide(va);
        let rc = l.through_low(p, 8, true, |a| {
            assert_ne!(a, 0);
            assert_eq!(l.guest_read_bytes(a, 8).as_deref(), Some(&b"abcdefgh"[..]), "the copy holds the length");
            l.guest_write_bytes(a, b"ABCD").unwrap();
            NO_ERROR
        });
        assert_eq!(rc, NO_ERROR);
        assert_eq!(l.we_read_bytes(va, 8).as_deref(), Some(&b"ABCDefgh"[..]), "written back");
        assert_eq!(l.through_low(p, 8, false, |a| { l.guest_write_bytes(a, b"zz").unwrap(); NO_ERROR }), NO_ERROR);
        assert_eq!(l.we_read_bytes(va, 2).as_deref(), Some(&b"AB"[..]), "only read: not written back");
        assert_eq!(l.through_low(p, THROUGH_LOW_MAX + 1, false, |_| NO_ERROR), ERROR_INVALID_PARAMETER);
        assert_eq!(l.through_low(p, 0x2000, false, |_| NO_ERROR), ERROR_INVALID_PARAMETER, "past the block");
    }

    /// `through_low_all`: a string to its NUL across a page, bytes
    /// written back, a pointer below 4 GB as it is, all at once; a string
    /// with no NUL in the program's memory refuses the call before `f`.
    #[test]
    fn through_low_all_copies_strings_and_buffers_together() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        l.we_write_bytes(va + 0xFFC, b"C:\\X.TXT\0").unwrap();
        let ptrs = [(GuestPtr::wide(va + 0xFFC), Span::Str), (GuestPtr::wide(va + 0x1800), Span::Bytes { len: 4, written: true }),
                    (GuestPtr::wide(0x9000), Span::Bytes { len: 4, written: true })];
        let rc = l.through_low_all(&ptrs, |a| {
            assert_eq!(l.guest_read_bytes(a[0], 9).as_deref(), Some(&b"C:\\X.TXT\0"[..]), "the string whole, across the page");
            assert_eq!(a[2], 0x9000, "below 4 GB as it is");
            l.guest_write::<u32>(a[1], 77).unwrap();
            NO_ERROR
        });
        assert_eq!(rc, NO_ERROR);
        assert_eq!(l.we_read_u32(va + 0x1800), Some(77));
        l.we_write_bytes(va + 0x1000, &[b'x'; 0x1000]).unwrap();
        let called = std::cell::Cell::new(false);
        assert_eq!(l.through_low_all(&[(GuestPtr::wide(va + 0x1000), Span::Str)], |_| { called.set(true); NO_ERROR }), ERROR_INVALID_PARAMETER);
        assert!(!called.get(), "refused before the handler runs");
    }

    /// The review of round fifteen: an output past 4 GB the program may
    /// not write fails the call before the handler acts (ADR-0193 rule
    /// 6); a refusal after an earlier copy writes nothing back; written
    /// spans that overlap are refused.
    #[test]
    fn through_low_all_refuses_before_the_handler_acts() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va + 0x1000).unwrap();
        assert_eq!(l.ext_set_mem(off, 0x1000, PAG_READ), NO_ERROR);
        let ran = std::cell::Cell::new(false);
        let handler = |a: &[u32]| { ran.set(true); for &c in a { l.guest_write::<u32>(c, 99).unwrap(); } NO_ERROR };
        let read_only = [(GuestPtr::wide(va + 0x1000), Span::Bytes { len: 4, written: true })];
        assert_eq!(l.through_low_all(&read_only, handler), ERROR_INVALID_PARAMETER);
        assert!(!ran.get(), "a read-only output: the handler never ran");
        assert_eq!(l.through_low_all(&[(GuestPtr::wide(va + 0x1000), Span::Bytes { len: 4, written: false })], |_| NO_ERROR), NO_ERROR,
                   "only read: a read-only page will do");
        // A first output copied, a second that cannot be read: nothing ran,
        // nothing written back.
        l.we_write_u32(va, 5).unwrap();
        let ptrs = [(GuestPtr::wide(va), Span::Bytes { len: 4, written: true }), (GuestPtr::wide(va + 0x2000), Span::Bytes { len: 4, written: true })];
        assert_eq!(l.through_low_all(&ptrs, handler), ERROR_INVALID_PARAMETER);
        assert!(!ran.get());
        assert_eq!(l.we_read_u32(va), Some(5), "not written back");
        // Overlapping outputs: refused.
        let ptrs = [(GuestPtr::wide(va), Span::Bytes { len: 8, written: true }), (GuestPtr::wide(va + 4), Span::Bytes { len: 4, written: true })];
        assert_eq!(l.through_low_all(&ptrs, handler), ERROR_INVALID_PARAMETER);
        assert!(!ran.get());
        // A 32-bit program's pointers: as they are, no copies.
        let low = [(GuestPtr::narrow(0x9000), Span::Bytes { len: 4, written: true }), (GuestPtr::narrow(0x9010), Span::Str)];
        assert_eq!(l.through_low_all(&low, |a| { assert_eq!(a, &[0x9000, 0x9010]); NO_ERROR }), NO_ERROR);
    }
}
