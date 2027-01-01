// SPDX-License-Identifier: GPL-3.0-or-later
//! How far a VIO, KBD or MOU call reaches through each of its pointers
//! (ADR-0213 addendum 2026-12-20, round twenty-two).
//!
//! The sub-dispatchers read a 32-bit caller's Pascal slots, so a WE
//! program's pointer into the reservation area goes to them as a copy
//! below 4 GB ([`super::Loader::through_low_all`]), as long as the call
//! reads or writes there. `gen_api` marks the pointers whose type gives
//! their size (`WeCall::fixed`); [`UNSIZED`] names the others, whose
//! lengths are arguments or words of the program's memory.
//!
//! Arguments are numbered as the rows number them: in the order of
//! `os2/sub.h`'s reversed prototypes, the last documented argument first.

use super::guest_ptr::{GuestPtr, Span};
use super::mutex_ext::MutexExt;
use super::we_exec::WeCall;

/// How long the memory at a pointer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Len {
    /// As many bytes as its type has.
    Bytes(u32),
    /// The `USHORT` argument `arg` counts its bytes.
    Counted { arg: usize },
    /// The `USHORT` at the pointer argument `arg` counts its bytes, at
    /// most `max` (a `PUSHORT pcb`, a record's `cb`).
    CountedAt { arg: usize, max: u32 },
    /// The `USHORT` at the pointer argument `count` counts its bytes, and
    /// the call writes no more than the screen holds from the cell at
    /// the arguments `row` and `col` on, `unit` bytes a cell (the
    /// default screen's, `hvio` 0: another's is as long as its count).
    Cells { count: usize, row: usize, col: usize, unit: u32 },
    /// Its own first `USHORT` counts its bytes, `min` at least (the
    /// header a handler reads whatever the word says) and `max` at most.
    Own { min: u32, max: u32 },
    /// A string, to its NUL.
    Str,
}

/// A pointer argument, how long its memory is and whether the call
/// writes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sized {
    pub arg: usize,
    pub len: Len,
    pub written: bool,
}

const fn read(arg: usize, len: Len) -> Sized { Sized { arg, len, written: false } }
const fn written(arg: usize, len: Len) -> Sized { Sized { arg, len, written: true } }

/// A cell: a character and its attribute.
const CELL: u32 = 2;
/// `VioGetState` / `VioSetState`: the header a handler reads (`cb`,
/// `type`, the first register) and the longest request, a palette's 16
/// registers after it.
const STATE_MIN: u32 = 6;
const STATE_MAX: u32 = STATE_MIN + 16 * 2;
/// `VioGetMode` / `VioSetMode`: `cb`, and the whole `VIOMODEINFO`.
const MODE_MIN: u32 = 2;
const MODE_MAX: u32 = super::we_structs::VIOMODEINFO.size64;
/// `KbdStringIn`'s longest line (`kbdcalls.rs`'s own bound).
const STRING_IN_MAX: u32 = 255;
/// A text pointer's shape: its AND and XOR masks.
const PTR_SHAPE: u32 = super::moucalls::MOU_TEXT_SHAPE_LEN as u32;

/// The pointers no type sizes: (module, call, its pointers).
static UNSIZED: &[(&str, &str, &[Sized])] = &[
    // (hkbd, fsWait, pchIn, pch): the line, as long as STRINGINBUF.cb.
    ("KBDCALLS", "KbdStringIn", &[written(3, Len::CountedAt { arg: 2, max: STRING_IN_MAX })]),
    // (hvio, pCell, cbLines, …): the cell that fills the freed lines.
    ("VIOCALLS", "VioScrollUp", &[read(1, Len::Bytes(CELL))]),
    ("VIOCALLS", "VioScrollDn", &[read(1, Len::Bytes(CELL))]),
    ("VIOCALLS", "VioScrollLf", &[read(1, Len::Bytes(CELL))]),
    ("VIOCALLS", "VioScrollRt", &[read(1, Len::Bytes(CELL))]),
    // (hvio, usColumn, usRow, cb, pch)
    ("VIOCALLS", "VioWrtCellStr", &[read(4, Len::Counted { arg: 3 })]),
    ("VIOCALLS", "VioWrtCharStr", &[read(4, Len::Counted { arg: 3 })]),
    // (hvio, pAttr, usColumn, usRow, cb, pch)
    ("VIOCALLS", "VioWrtCharStrAtt", &[read(1, Len::Bytes(1)), read(5, Len::Counted { arg: 4 })]),
    // (hvio, cb, pch)
    ("VIOCALLS", "VioWrtTTY", &[read(2, Len::Counted { arg: 1 })]),
    // (hvio, usColumn, usRow, cb, p): one attribute, cell or character, repeated.
    ("VIOCALLS", "VioWrtNAttr", &[read(4, Len::Bytes(1))]),
    ("VIOCALLS", "VioWrtNCell", &[read(4, Len::Bytes(CELL))]),
    ("VIOCALLS", "VioWrtNChar", &[read(4, Len::Bytes(1))]),
    // (hvio, pvioModeInfo): as long as its own cb.
    ("VIOCALLS", "VioGetMode", &[written(1, Len::Own { min: MODE_MIN, max: MODE_MAX })]),
    ("VIOCALLS", "VioSetMode", &[read(1, Len::Own { min: MODE_MIN, max: MODE_MAX })]),
    // (hvio, pfNotLocked, fWait)
    ("VIOCALLS", "VioScrLock", &[written(1, Len::Bytes(1))]),
    // (hvio, usColumn, usRow, pcb, pch): as long as *pcb.
    ("VIOCALLS", "VioReadCellStr", &[written(4, Len::Cells { count: 3, row: 2, col: 1, unit: CELL })]),
    ("VIOCALLS", "VioReadCharStr", &[written(4, Len::Cells { count: 3, row: 2, col: 1, unit: 1 })]),
    // (hvio, pState): a request as long as its own cb.
    ("VIOCALLS", "VioGetState", &[written(1, Len::Own { min: STATE_MIN, max: STATE_MAX })]),
    ("VIOCALLS", "VioSetState", &[read(1, Len::Own { min: STATE_MIN, max: STATE_MAX })]),
    // (hmou, pmoupsInfo, pBuf): the masks, when PTRSHAPE.cb has room for them.
    ("MOUCALLS", "MouGetPtrShape", &[written(2, Len::CountedAt { arg: 1, max: PTR_SHAPE })]),
    ("MOUCALLS", "MouSetPtrShape", &[read(2, Len::Bytes(PTR_SHAPE))]),
    // (phmou, pszDvrName)
    ("MOUCALLS", "MouOpen", &[read(1, Len::Str)]),
    // (flFuncs, pszEntryName, pszModName)
    ("MOUCALLS", "MouRegister", &[read(1, Len::Str), read(2, Len::Str)]),
    ("MOUCALLS", "MouInitReal", &[read(0, Len::Str)]),
];

/// Marks of `gen_api`'s that say more than the handler does (code
/// review, round twenty-two): (call, argument, its length when it is not
/// its type's, whether the call writes there). A record a call only
/// reads need not be writable and is not written back; one a handler
/// fills by its own `cb` is as long as that.
static RETYPED: &[(&str, usize, Option<Len>, bool)] = &[
    ("KbdSetStatus", 1, None, false),
    ("KbdSetHWID", 1, None, false),
    ("KbdSetCustXt", 1, None, false),
    ("KbdGetHWID", 1, Some(Len::Own { min: HWID_MIN, max: HWID_MAX }), true),
    ("VioSetCurType", 1, None, false),
    ("VioSetFont", 1, None, false),
    ("VioPopUp", 1, None, false),
    ("VioGetConfig", 1, Some(Len::Own { min: CONFIG_MIN, max: CONFIG_MAX }), true),
    ("MouSetHotKey", 1, None, false),
    ("MouSetScaleFact", 1, None, false),
    ("MouSetEventMask", 1, None, false),
    ("MouSetPtrPos", 1, None, false),
    ("MouSetDevStatus", 1, None, false),
    ("MouSetThreshold", 1, None, false),
    ("MouRemovePtr", 1, None, false),
    ("MouSetPtrShape", 1, None, false),
    ("MouReadEventQue", 1, None, false),
];
/// `KBDHWID`: `cb` at least, the whole record at most.
const HWID_MIN: u32 = 2;
const HWID_MAX: u32 = 8;
/// `VioGetConfig`: `cb`, and the `VIOCONFIGINFO` with its two lists
/// (`vio_mode.rs`).
const CONFIG_MIN: u32 = 2;
const CONFIG_MAX: u32 = 40;

/// Every pointer of `call` with its length: the row's marks, [`UNSIZED`]
/// and its converted structures (`structs`: argument, the 64-bit
/// layout's size, whether the call writes it).
pub(crate) fn sized(call: &WeCall, structs: &[(usize, u32, bool)]) -> Vec<Sized> {
    let mut all: Vec<Sized> = call.fixed.iter()
        .map(|&(arg, len, out)| {
            let arg = usize::from(arg);
            match RETYPED.iter().find(|r| r.0 == call.name && r.1 == arg) {
                Some(&(_, _, retyped, written)) => Sized { arg, len: retyped.unwrap_or(Len::Bytes(len)), written },
                None => Sized { arg, len: Len::Bytes(len), written: out },
            }
        })
        .collect();
    if let Some((_, _, more)) = UNSIZED.iter().find(|(m, n, _)| *m == call.module && *n == call.name) {
        all.extend_from_slice(more);
    }
    // A record its handler reads at the program's width (`WIDE`) is sized above.
    all.extend(structs.iter().filter(|s| s.1 != 0).map(|&(arg, len, out)| Sized { arg, len: Len::Bytes(len), written: out }));
    all
}

impl super::Loader {
    /// The span of `s` for a call with the arguments `raw`: its length
    /// read from them or from the program's memory where they point (a
    /// word that cannot be read counts nothing: the handler fails it).
    pub(crate) fn we_sub_span(&self, s: &Sized, raw: &[u64]) -> Span {
        let word = |at: u64| self.read_at::<u16>(GuestPtr::wide(at)).map_or(0, u32::from);
        let arg = |k: usize| raw.get(k).copied().unwrap_or(0);
        let len = match s.len {
            Len::Bytes(len) => len,
            // A USHORT: its register's upper bits are not its.
            Len::Counted { arg: k } => u32::from(arg(k) as u16),
            Len::CountedAt { arg: k, max } => word(arg(k)).min(max),
            Len::Cells { count, row, col, unit } => {
                let said = word(arg(count));
                // The default screen (`hvio`, the rows' first argument, 0).
                if arg(0) as u16 != 0 { said } else {
                    let (rows, cols) = { let c = self.shared.console_mgr.lock_or_recover(); (u64::from(c.rows), u64::from(c.cols)) };
                    let before = u64::from(arg(row) as u16) * cols + u64::from(arg(col) as u16);
                    let room = (rows * cols).saturating_sub(before).saturating_mul(u64::from(unit));
                    said.min(u32::try_from(room).unwrap_or(u32::MAX))
                }
            }
            Len::Own { min, max } => word(arg(s.arg)).clamp(min, max),
            Len::Str => return Span::Str,
        };
        Span::Bytes { len, written: s.written }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::we_calls::WE_CALLS;

    /// Every byte a `USHORT` can count.
    const USHORT_MAX: u32 = u16::MAX as u32;

    fn subsystem() -> impl Iterator<Item = &'static WeCall> {
        WE_CALLS.iter().filter(|c| matches!(c.module, "VIOCALLS" | "KBDCALLS" | "MOUCALLS"))
    }

    /// No pointer of a subsystem call is left without a length, none has
    /// two, and a length names arguments the call has.
    #[test]
    fn every_pointer_has_one_length() {
        let wide = |name: &str| if matches!(name, "VioGetMode" | "VioSetMode") { 0b10 } else { 0 };
        let mut rows = 0;
        for call in subsystem() {
            rows += 1;
            // The converted structures are told by the boundary.
            let all = sized(call, &[]);
            let mut seen = 0u16;
            for s in &all {
                assert!(s.arg < usize::from(call.args), "{}: argument {}", call.name, s.arg);
                assert_eq!(seen & (1 << s.arg), 0, "{}: argument {} twice", call.name, s.arg);
                seen |= 1 << s.arg;
                match s.len {
                    Len::Counted { arg } => assert!(arg < usize::from(call.args) && call.pointers & (1 << arg) == 0, "{}", call.name),
                    Len::CountedAt { arg, .. } => assert!(call.pointers & (1 << arg) != 0 && arg != s.arg, "{}", call.name),
                    Len::Cells { count, row, col, .. } => {
                        assert!(call.pointers & (1 << count) != 0 && count != s.arg, "{}", call.name);
                        assert!(call.pointers & ((1 << row) | (1 << col) | 1) == 0, "{}", call.name);
                    }
                    Len::Own { min, max } => assert!(min <= max),
                    Len::Bytes(_) | Len::Str => {}
                }
            }
            // A record read at the program's width has no mark of its own.
            assert_eq!(seen, call.pointers | call.null_only & wide(call.name), "{}: its pointers and their lengths", call.name);
        }
        assert_eq!(rows, 95, "the subsystem calls");
        for (name, arg, _, _) in RETYPED {
            let call = subsystem().find(|c| c.name == *name).unwrap_or_else(|| panic!("{name} is no call"));
            assert!(call.fixed.iter().any(|f| usize::from(f.0) == *arg), "{name}: argument {arg} has no mark");
        }
        // What a call only reads is not written back.
        let of = |name: &str| sized(subsystem().find(|c| c.name == name).expect("a call"), &[]);
        assert_eq!(of("KbdSetStatus"), [read(1, Len::Bytes(10))]);
        assert_eq!(of("KbdGetStatus"), [written(1, Len::Bytes(10))]);
        assert_eq!(of("VioGetConfig"), [written(1, Len::Own { min: 2, max: 40 })]);
        assert_eq!(of("MouReadEventQue"), [read(1, Len::Bytes(2)), written(2, Len::Bytes(10))]);
        for (module, name, _) in UNSIZED {
            assert!(subsystem().any(|c| c.module == *module && c.name == *name), "{name} is no call");
        }
    }

    #[test]
    fn lengths_come_from_arguments_and_memory() {
        let l = super::super::Loader::new_mock();
        const AT: u32 = 0x9000;
        l.guest_write::<u16>(AT, 300).unwrap();
        let at = u64::from(AT);
        let span = |len, raw: &[u64]| l.we_sub_span(&written(0, len), raw);
        assert_eq!(span(Len::Bytes(7), &[]), Span::Bytes { len: 7, written: true });
        // A USHORT's register may hold anything above its 16 bits.
        assert_eq!(span(Len::Counted { arg: 1 }, &[0, 0xFFFF_0000_0015]), Span::Bytes { len: 0x15, written: true });
        assert_eq!(span(Len::CountedAt { arg: 1, max: 255 }, &[0, at]), Span::Bytes { len: 255, written: true });
        assert_eq!(span(Len::CountedAt { arg: 1, max: USHORT_MAX }, &[0, at]), Span::Bytes { len: 300, written: true });
        assert_eq!(span(Len::Own { min: 6, max: 38 }, &[at]), Span::Bytes { len: 38, written: true });
        // A word that is no memory counts nothing; a header is still asked for.
        assert_eq!(span(Len::CountedAt { arg: 1, max: 255 }, &[0, u64::MAX - 1]), Span::Bytes { len: 0, written: true });
        assert_eq!(span(Len::Own { min: 6, max: 38 }, &[u64::MAX - 1]), Span::Bytes { len: 6, written: true });
        assert_eq!(l.we_sub_span(&read(0, Len::Str), &[at]), Span::Str);
        // A screen's cells from (row, col) on: no more is written,
        // whatever the count says (65535 for a small buffer is valid).
        l.guest_write::<u16>(AT, u16::MAX).unwrap();
        let (rows, cols) = { let c = l.shared.console_mgr.lock_or_recover(); (u32::from(c.rows), u32::from(c.cols)) };
        let cells = |raw: &[u64]| l.we_sub_span(&written(4, Len::Cells { count: 3, row: 2, col: 1, unit: 2 }), raw);
        assert_eq!(cells(&[0, 0, 0, at, 0]), Span::Bytes { len: (rows * cols * 2).min(65535), written: true });
        assert_eq!(cells(&[0, u64::from(cols) - 3, u64::from(rows) - 1, at, 0]), Span::Bytes { len: 6, written: true });
        assert_eq!(cells(&[0, 0, u64::from(rows), at, 0]), Span::Bytes { len: 0, written: true }, "past the screen");
        assert_eq!(cells(&[1, 0, 0, at, 0]), Span::Bytes { len: 65535, written: true }, "another screen");
    }
}
