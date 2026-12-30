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

use super::constants::{ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_MEMORY, WE_POOL_END};
use super::mutex_ext::MutexExt;

/// The most bytes [`super::Loader::through_low`] copies below 4 GB for a
/// handler whose insides take 32-bit addresses (as `we_exec`'s copies:
/// 1 MB).
pub(crate) const THROUGH_LOW_MAX: u32 = 0x10_0000;

/// The longest string [`super::Loader::through_low_all`] copies below
/// 4 GB, with its NUL (a path or a name, well inside it).
pub(crate) const THROUGH_LOW_STRING_MAX: usize = 0x1_0000;

/// What a handler reads of a string that has no NUL it could reach, as
/// the calls below 4 GB read one (`read_guest_string`'s 4096 bytes).
const STRING_PREFIX_MAX: usize = 4096;

/// An address below 4 GB that is no memory in any process, given to a
/// handler in place of a pointer past 4 GB that is not the program's
/// memory (ADR-0213 addendum 2026-12-19, one refusal rule): the handler
/// fails it where, and as, it fails a bad pointer of a 32-bit program,
/// after the checks it makes before it. It lies past the pool's end, in
/// no region of guest memory, and is never chosen by the program.
pub(crate) const NO_MEMORY: u32 = 0xF800_0000;
const _: () = assert!(NO_MEMORY >= WE_POOL_END);

/// What a handler reads or writes at one of its pointers, for
/// [`super::Loader::through_low_all`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    /// The bytes from here to the end of its page: what one read takes
    /// of a string or a template, so that one next to memory that is not
    /// the program's is still read as far as it goes.
    pub(crate) fn page_left(self) -> usize {
        const PAGE: u64 = 0x1000;
        let at = match self { GuestPtr::Narrow(a) => u64::from(a), GuestPtr::Wide(va) => va };
        (PAGE - (at & (PAGE - 1))) as usize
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
guest_value!(u8, u16, u32, u64, i32);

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

    /// The `u32` at `off` bytes past `p` (a record's member).
    pub(crate) fn u32_at(&self, p: GuestPtr, off: u64) -> Option<u32> {
        self.read_at::<u32>(p.checked_add(off)?)
    }

    /// The pointer member at `p + off`, at the program's width, to follow
    /// now: no stand-in is made for it, so a pointer read only for the
    /// call's length takes no step of the table (code review of round
    /// thirty-four). [`Self::ptr_word_at`] is for a pointer Warpine keeps.
    pub(crate) fn ptr_at(&self, p: GuestPtr, off: u64) -> Option<GuestPtr> {
        let at = p.checked_add(off)?;
        if !self.is_we() { return self.read_at::<u32>(at).map(GuestPtr::narrow); }
        self.read_at::<u64>(at).map(GuestPtr::wide)
    }

    /// The pointer member at `off` bytes past `p`, at the program's width
    /// (4 bytes, a WE program's 8), as the word Warpine keeps: a WE
    /// pointer lowered, or a stand-in for one into the reservation area
    /// (`alias_ptr` follows either). None when it cannot be read or is no
    /// memory of the program.
    pub(crate) fn ptr_word_at(&self, p: GuestPtr, off: u64) -> Option<u32> {
        let at = p.checked_add(off)?;
        if !self.is_we() { return self.read_at::<u32>(at); }
        match self.read_at::<u64>(at)? {
            0 => Some(0),
            va => self.alias_lower(va),
        }
    }

    /// The `LONG` at `off` bytes past `p`.
    pub(crate) fn i32_at(&self, p: GuestPtr, off: u64) -> Option<i32> {
        self.u32_at(p, off).map(|v| v as i32)
    }

    /// Write `v` at `off` bytes past `p`.
    #[must_use = "a failed write must fail the call"]
    pub(crate) fn put_u32_at(&self, p: GuestPtr, off: u64, v: u32) -> Option<()> {
        self.write_at::<u32>(p.checked_add(off)?, v)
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

    /// Whether `len` bytes at `p` are memory the program may write, as
    /// [`Self::output_ok_at`] says, without backing a page of the area for
    /// it: for a buffer whose length is the room the program gives, of
    /// which the call may fill little (a pipe's read of up to 64 MB).
    pub(crate) fn room_ok_at(&self, p: GuestPtr, len: u32) -> bool {
        match (self.ext_of(p), self.low_of(p)) {
            (Some(off), _) => self.ext_reachable(off, len, true),
            (None, Some(low)) => self.guest_slice_mut(low, len as usize).is_some(),
            (None, None) => false,
        }
    }

    /// Whether `len` bytes at `p` are memory the program has, for an input
    /// a call takes in pieces: looked at whole before the first of them.
    pub(crate) fn input_there(&self, p: GuestPtr, len: u32) -> bool {
        match (self.ext_of(p), self.low_of(p)) {
            (Some(off), _) => self.ext_reachable(off, len, false),
            (None, Some(low)) => low.checked_add(len).is_some() && self.guest_pages_there(low, len as usize),
            (None, None) => false,
        }
    }

    /// Whether an output the call may leave out (NULL) can be written.
    pub(crate) fn place_ok_at(&self, p: GuestPtr, len: usize) -> bool {
        p.is_null() || self.output_ok_at(p, len)
    }

    /// Write an output the call checked with [`Self::place_ok_at`] before
    /// it changed anything, unless it is NULL (`write_out`'s rule: a page
    /// taken away since is logged, as what the call did stands).
    pub(crate) fn write_out_at<T: GuestValue>(&self, p: GuestPtr, v: T) {
        if !p.is_null() && self.write_at::<T>(p, v).is_none() {
            log::warn!("an output at {p:x?} checked first was taken away before the call wrote it");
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
    /// length past [`THROUGH_LOW_MAX`] fails with
    /// `ERROR_INVALID_PARAMETER`; bytes that are not the program's reach
    /// `f` as [`NO_MEMORY`] (see [`Self::through_low_all`]).
    pub(crate) fn through_low(&self, p: GuestPtr, len: u32, written: bool, f: impl FnOnce(u32) -> u32) -> u32 {
        self.through_low_all(&[(p, Span::Bytes { len, written })], |a| f(a[0]))
    }

    /// [`Self::through_low`] for each of a call's pointers at once, each
    /// with what the handler reads or writes there: `f` gets their
    /// addresses below 4 GB in order.
    ///
    /// One refusal rule (ADR-0213 addendum 2026-12-19): a span that is
    /// not the program's memory (unreadable, or written and not
    /// writable; ADR-0193 rule 6) is not copied, and `f` gets
    /// [`NO_MEMORY`] for it, so the handler fails the call as it fails
    /// such a pointer below 4 GB, after its earlier checks and before it
    /// acts, and nothing is written back there. Only what the copying
    /// itself cannot do is refused here, before `f`: a span past
    /// [`THROUGH_LOW_MAX`] and written spans past 4 GB that overlap (one
    /// copy's write-back would undo the other's) with
    /// `ERROR_INVALID_PARAMETER`, no memory for a copy with
    /// `ERROR_NOT_ENOUGH_MEMORY`. When `f` runs, the written copies go
    /// back after it; when it does not, none does.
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
                Span::Bytes { len, written } => {
                    (self.read_bytes_at(p, len as usize).filter(|_| !written || self.output_ok_at(p, len as usize)), written)
                }
                Span::Str => (self.string_bytes_at(p), false),
            };
            // Not the program's memory: the handler fails it.
            let Some(data) = data else { lows.push(NO_MEMORY); continue };
            let len = data.len() as u32;
            if written && copies.iter().any(|c| c.3 && overlap(*c, p, len)) {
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

    /// The NUL-terminated string at `p` decoded in the process's
    /// codepage, as `read_guest_string` reads one below 4 GB: as far as
    /// it is the program's memory, at most 4096 bytes.
    pub(crate) fn string_at(&self, p: GuestPtr) -> String {
        self.string_cp_at(p, self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// [`Self::string_at`] decoded with codepage `cp` (PM text uses its
    /// message queue's).
    pub(crate) fn string_cp_at(&self, p: GuestPtr, cp: u32) -> String {
        self.text_at(p, cp, STRING_PREFIX_MAX)
    }

    /// The text a message brings at `p`, as [`Self::string_cp_at`]: none for
    /// NULL is an empty one, `None` for an address the program does not have.
    pub(crate) fn given_text(&self, p: GuestPtr, cp: u32) -> Option<String> {
        if p.is_null() { return Some(String::new()); }
        self.read_bytes_at(p, 1)?;
        Some(self.string_cp_at(p, cp))
    }

    /// A window's text at `p` (`read_window_text`: up to
    /// `MAX_WINDOW_TEXT_LEN` bytes, the whole text of an MLE).
    pub(crate) fn window_text_at(&self, p: GuestPtr, cp: u32) -> String {
        self.text_at(p, cp, super::guest_mem::MAX_WINDOW_TEXT_LEN)
    }

    /// The NUL-terminated byte string at `p`, at most `max` bytes before
    /// its NUL, as `guest_cstr` reads one below 4 GB: `None` for NULL, for
    /// one that runs out of the program's memory, or a longer one.
    pub(crate) fn cstr_at(&self, p: GuestPtr, max: usize) -> Option<Vec<u8>> {
        if let Some(low) = self.low_of(p) { return self.guest_cstr(low, max); }
        let mut out = Vec::new();
        let mut at = p;
        while out.len() <= max {
            let to_page = at.page_left();
            let n = to_page.min(max + 1 - out.len());
            let piece = self.read_bytes_at(at, n)?;
            if let Some(end) = piece.iter().position(|&c| c == 0) {
                out.extend_from_slice(&piece[..end]);
                return Some(out);
            }
            out.extend_from_slice(&piece);
            at = at.checked_add(n as u64)?;
        }
        None
    }

    /// `p` for a structure a program's procedure is given, whose pointer
    /// members Warpine keeps as 32-bit words raised when the structure is
    /// built: the address below 4 GB (the pool's lowered) with 0, or 0
    /// with the program's whole address, where no 32-bit one reaches.
    pub(crate) fn split_pointer(&self, p: GuestPtr) -> (u32, u64) {
        match (self.low_of(p), p) {
            (Some(low), _) => (low, 0),
            (None, GuestPtr::Wide(va)) => (0, va),
            (None, GuestPtr::Narrow(_)) => (0, 0),
        }
    }

    /// `p` as a message parameter for the program's own procedure: its
    /// address as the program has it (a pool address lowered at the call
    /// boundary raised to the window again).
    pub(crate) fn mparam_of(&self, p: GuestPtr) -> u64 {
        match p {
            GuestPtr::Narrow(a) => self.we_raise(a),
            GuestPtr::Wide(va) => va,
        }
    }

    /// The bytes at `p`, at most `max`: all of them, or as many as are
    /// the program's memory before the first page that is not (a
    /// template whose stated size runs past its block).
    pub(crate) fn prefix_at(&self, p: GuestPtr, max: usize) -> Vec<u8> {
        if let Some(all) = self.read_bytes_at(p, max) { return all; }
        let mut out = Vec::new();
        let mut at = p;
        while out.len() < max {
            let to_page = at.page_left();
            let n = to_page.min(max - out.len());
            let Some(piece) = self.read_bytes_at(at, n) else { break };
            out.extend_from_slice(&piece);
            let Some(next) = at.checked_add(n as u64) else { break };
            at = next;
        }
        out
    }

    /// The string's bytes at `p` without their NUL, at most `max`: as far
    /// as they are the program's memory, as `read_guest_text` reads them.
    pub(crate) fn text_bytes_at(&self, p: GuestPtr, max: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = p;
        while out.len() < max {
            let to_page = at.page_left();
            let n = to_page.min(max - out.len());
            let Some(piece) = self.read_bytes_at(at, n) else { break };
            if let Some(end) = piece.iter().position(|&c| c == 0) {
                out.extend_from_slice(&piece[..end]);
                break;
            }
            out.extend_from_slice(&piece);
            let Some(next) = at.checked_add(n as u64) else { break };
            at = next;
        }
        out
    }

    /// The string at `p`, at most `max` bytes, decoded with `cp`: below
    /// 4 GB (or in the pool's window) by the 32-bit calls' reader, which
    /// ends it where the program's memory does; in the reservation area
    /// page by page, ending the same way.
    fn text_at(&self, p: GuestPtr, cp: u32, max: usize) -> String {
        match self.low_of(p) {
            Some(low) => self.read_guest_text(low, cp, max),
            None => super::codepage::cp_decode(&self.text_bytes_at(p, max), cp),
        }
    }

    /// The string at `p` with its NUL, read page by page, as a handler
    /// would read it below 4 GB: None when its first byte is not the
    /// program's memory (an empty string to `read_guest_string`); one
    /// that runs into such memory, or past [`THROUGH_LOW_STRING_MAX`],
    /// before its NUL is what was readable, at most
    /// [`STRING_PREFIX_MAX`] bytes, ended with a NUL.
    pub(crate) fn string_bytes_at(&self, p: GuestPtr) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut at = p;
        while out.len() < THROUGH_LOW_STRING_MAX {
            let to_page = at.page_left();
            let n = to_page.min(THROUGH_LOW_STRING_MAX - out.len());
            let Some(piece) = self.read_bytes_at(at, n) else { break };
            if let Some(end) = piece.iter().position(|&c| c == 0) {
                out.extend_from_slice(&piece[..=end]);
                return Some(out);
            }
            out.extend_from_slice(&piece);
            let Some(next) = at.checked_add(n as u64) else { break };
            at = next;
        }
        if out.is_empty() { return None; }
        out.truncate(STRING_PREFIX_MAX);
        out.push(0);
        Some(out)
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
        assert_eq!(l.pool_alloc_zeroed(0x3000), Some(WE_POOL_BASE));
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
        // Past the block: not the program's memory, so the handler gets an
        // address that is none and fails it itself (one refusal rule).
        assert_eq!(l.through_low(p, 0x2000, false, |a| { assert_eq!(a, NO_MEMORY); 5 }), 5, "past the block");
    }

    /// `through_low_all`: a string to its NUL across a page, bytes
    /// written back, a pointer below 4 GB as it is, all at once; a string
    /// with no NUL in the program's memory is what a handler would read
    /// of it below 4 GB (its readable start, ended), and one whose first
    /// byte is no memory is an address that is none.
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
        // 0x1000 bytes without a NUL, then memory that is nobody's.
        let rc = l.through_low_all(&[(GuestPtr::wide(va + 0x1000), Span::Str)], |a| {
            assert_eq!(l.read_guest_string(a[0]).len(), 0x1000, "the readable start, as below 4 GB");
            NO_ERROR
        });
        assert_eq!(rc, NO_ERROR);
        // No memory at its first byte: an empty string to a handler.
        let rc = l.through_low_all(&[(GuestPtr::wide(va + 0x2000), Span::Str)], |a| {
            assert_eq!(a[0], NO_MEMORY);
            l.read_guest_string(a[0]).len() as u32
        });
        assert_eq!(rc, 0);
        // Longer than a handler reads: its first 4096 bytes.
        let mut long = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { long = v; true }), NO_ERROR);
        l.we_write_bytes(long, &[b'y'; 0x3000]).unwrap();
        assert_eq!(l.through_low_all(&[(GuestPtr::wide(long + 1), Span::Str)], |a| l.read_guest_string(a[0]).len() as u32), STRING_PREFIX_MAX as u32);
    }

    /// One refusal rule (ADR-0213 addendum 2026-12-19): an output past
    /// 4 GB the program may not write, or a span that is no memory, is
    /// an address that is none to the handler, which fails the call
    /// itself before it acts (ADR-0193 rule 6), and nothing is written
    /// back there; written spans that overlap are refused here.
    #[test]
    fn through_low_all_gives_no_memory_for_what_is_not_the_programs() {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va + 0x1000).unwrap();
        assert_eq!(l.ext_set_mem(off, 0x1000, PAG_READ), NO_ERROR);
        let ran = std::cell::Cell::new(false);
        // A handler as Warpine's are: its outputs checked before it acts.
        let handler = |a: &[u32]| {
            ran.set(true);
            if a.iter().any(|&c| !l.guest_output_ok(c, 4)) { return ERROR_INVALID_PARAMETER; }
            for &c in a { l.guest_write::<u32>(c, 99).unwrap(); }
            NO_ERROR
        };
        let read_only = [(GuestPtr::wide(va + 0x1000), Span::Bytes { len: 4, written: true })];
        assert_eq!(l.through_low_all(&read_only, |a| { assert_eq!(a, &[NO_MEMORY]); handler(a) }), ERROR_INVALID_PARAMETER);
        assert!(ran.get(), "a read-only output: the handler fails it");
        assert_eq!(l.we_read_u32(va + 0x1000), Some(0), "and it is not written");
        assert_eq!(l.through_low_all(&[(GuestPtr::wide(va + 0x1000), Span::Bytes { len: 4, written: false })], |_| NO_ERROR), NO_ERROR,
                   "only read: a read-only page will do");
        // A first output copied, a second that is no memory: the handler
        // fails the call before it writes, so nothing changes.
        l.we_write_u32(va, 5).unwrap();
        let ptrs = [(GuestPtr::wide(va), Span::Bytes { len: 4, written: true }), (GuestPtr::wide(va + 0x2000), Span::Bytes { len: 4, written: true })];
        assert_eq!(l.through_low_all(&ptrs, |a| { assert_eq!(a[1], NO_MEMORY); handler(a) }), ERROR_INVALID_PARAMETER);
        assert_eq!(l.we_read_u32(va), Some(5), "unchanged");
        // NO_MEMORY is no memory to any accessor, at any length.
        for len in [0usize, 1, 4, 0x1000, 0x0800_0000, 0x1000_0000] {
            assert!(!l.guest_output_ok(NO_MEMORY, len) && l.guest_read_bytes(NO_MEMORY, len.max(1)).is_none(), "{len:#x}");
        }
        assert!(l.guest_write::<u32>(NO_MEMORY, 1).is_none() && l.guest_read::<u32>(NO_MEMORY).is_none());
        assert_eq!(l.read_guest_string(NO_MEMORY), "");
        // Overlapping outputs: refused before the handler.
        ran.set(false);
        let ptrs = [(GuestPtr::wide(va), Span::Bytes { len: 8, written: true }), (GuestPtr::wide(va + 4), Span::Bytes { len: 4, written: true })];
        assert_eq!(l.through_low_all(&ptrs, handler), ERROR_INVALID_PARAMETER);
        assert!(!ran.get());
        // A 32-bit program's pointers: as they are, no copies.
        let low = [(GuestPtr::narrow(0x9000), Span::Bytes { len: 4, written: true }), (GuestPtr::narrow(0x9010), Span::Str)];
        assert_eq!(l.through_low_all(&low, |a| { assert_eq!(a, &[0x9000, 0x9010]); NO_ERROR }), NO_ERROR);
    }
}
