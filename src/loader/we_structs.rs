// SPDX-License-Identifier: GPL-3.0-or-later
//! The structures a WE call converts (ADR-0180 addendum part 11, ADR-0188),
//! without the loader (ADR-0213 addendum 2026-12-19, round eighteen), so
//! the fuzz target `we_structs` reaches them: a structure laid out
//! otherwise in 64-bit code (`Layout`, its `Member`s) becomes the 32-bit
//! bytes the handlers read (`narrow`), each pointer as the caller's `lower`
//! gives it or the whole refused, and what the call wrote goes back over
//! the program's bytes (`widen_back`), its pointers left alone. Which call
//! converts which argument is `we_convert.rs`'s `STRUCT_CALLS`.

use super::we_args::resource_mark;

/// A member of a structure a WE call converts (`STRUCT_CALLS`): its
/// offsets in the 64-bit layout (`at64`) and the 32-bit one the handlers
/// read (`at32`).
#[derive(Debug, Clone, Copy)]
pub(crate) enum Member {
    /// A pointer: 8 bytes, below 4 GB, becoming 4.
    Pointer { at64: u32, at32: u32 },
    /// A pointer or a resource's mark, `MAKELONG(id, 0xFFFF)` (`HELPINIT`'s
    /// help table): the mark becomes its 32 bits, also when 64-bit code
    /// sign-extended it (`MAKELONG` is a signed `LONG`); anything else as a
    /// `Pointer`.
    PointerOrResource { at64: u32, at32: u32 },
    /// Bytes laid out alike: copied as they are, both ways.
    Bytes { at64: u32, at32: u32, len: u32 },
    /// The structure's own `ULONG` length (`PROGDETAILS.Length`, which a
    /// handler checks): narrowed to the 32-bit end of the members the
    /// 64-bit length covers whole (`narrow_length`), never written back.
    Length { at64: u32, at32: u32 },
    /// The same as a `USHORT` (`VIOMODEINFO.cb`).
    Length16 { at64: u32, at32: u32 },
    /// A message parameter (`MPARAM`, ADR-0188 addendum 2): the handler
    /// gets its low half (and it whole through `qmsg_mparams`); it comes
    /// back zero-extended, or whole as `note_qmsg_mparams` gives it.
    Mparam { at64: u32, at32: u32 },
    /// A 64-bit value the call only writes (a window procedure
    /// `WinQueryClassInfo` gives, the `MPARAM`s `WinGetMsg` fills): not
    /// read, so whatever the program left there is never refused; it
    /// comes back zero-extended.
    Out64 { at64: u32, at32: u32 },
}

impl Member {
    /// Its offsets and lengths: `(at64, at32, len64, len32)`.
    pub(crate) fn extent(self) -> (u32, u32, u32, u32) {
        match self {
            Member::Pointer { at64, at32 } | Member::PointerOrResource { at64, at32 } => (at64, at32, 8, 4),
            Member::Bytes { at64, at32, len } => (at64, at32, len, len),
            Member::Length { at64, at32 } => (at64, at32, 4, 4),
            Member::Length16 { at64, at32 } => (at64, at32, 2, 2),
            Member::Mparam { at64, at32 } | Member::Out64 { at64, at32 } => (at64, at32, 8, 4),
        }
    }
}

/// A 64-bit structure's length `len64` as the 32-bit layout's: the end of
/// the last 32-bit member whose 64-bit member lies within it (so a
/// program giving the whole 64-bit size gives the whole 32-bit one).
pub(crate) fn narrow_length(layout: &Layout, len64: u32) -> u32 {
    layout.members.iter().map(|m| m.extent())
        .filter(|&(at64, _, l64, _)| at64 + l64 <= len64)
        .map(|(_, at32, _, l32)| at32 + l32).max().unwrap_or(0)
}

/// A structure laid out otherwise in 64-bit code (ADR-0180 addendum,
/// robustness part 11; Warpine's own, from the SDK's headers as GCC lays
/// them out under `__x86_64__`, held to them by
/// `we_layouts_match_the_sdk_headers`): its sizes and members, every byte
/// of the 32-bit layout covered.
#[derive(Debug)]
pub(crate) struct Layout {
    pub(crate) size64: u32,
    pub(crate) size32: u32,
    pub(crate) members: &'static [Member],
}

/// `EAOP2`: two list pointers and the error offset (the lists themselves
/// are laid out alike).
pub(crate) static EAOP2: Layout = Layout { size64: 24, size32: 12, members: &[
    Member::Pointer { at64: 0, at32: 0 }, Member::Pointer { at64: 8, at32: 4 },
    Member::Bytes { at64: 16, at32: 8, len: 4 },
] };
/// `FILELOCKL`: two `LONGLONG`s, alike in both (marked only for its 64-bit
/// members).
pub(crate) static FILELOCKL: Layout = Layout { size64: 16, size32: 16, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 16 },
] };
/// `PRFPROFILE` (packed in the SDK): two counts and two string pointers.
pub(crate) static PRFPROFILE: Layout = Layout { size64: 24, size32: 16, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 4 }, Member::Pointer { at64: 4, at32: 4 },
    Member::Bytes { at64: 12, at32: 8, len: 4 }, Member::Pointer { at64: 16, at32: 12 },
] };
/// `ICONINFO` (`os2/pmctl.h`, 2-byte packed; round twenty-nine): its
/// length and format, the icon file's name, the module and resource, the
/// data's length and the data.
pub(crate) static ICONINFO: Layout = Layout { size64: 36, size32: 28, members: &[
    Member::Length { at64: 0, at32: 0 }, Member::Bytes { at64: 4, at32: 4, len: 4 },
    Member::Pointer { at64: 8, at32: 8 }, Member::Bytes { at64: 16, at32: 12, len: 12 },
    Member::Pointer { at64: 28, at32: 24 },
] };
/// Where a 64-bit `ICONINFO`'s `cbIconData` lies.
pub(crate) const ICONINFO_CB_ICON_DATA_64: u32 = 24;
/// `LISTIO` (packed): the handle, command and offset, the buffer pointer,
/// then the counts, results and reserved words. `DosListIO` reads its
/// entries where they lie (`dos_list_io_at`), so no call converts these
/// two; kept for the layout test, which holds the offsets there to them.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) static LISTIO: Layout = Layout { size64: 56, size32: 52, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 12 }, Member::Pointer { at64: 12, at32: 12 },
    Member::Bytes { at64: 20, at32: 16, len: 36 },
] };
/// `LISTIOL` (packed): as `LISTIO` with a `LONGLONG` offset.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) static LISTIOL: Layout = Layout { size64: 60, size32: 56, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 16 }, Member::Pointer { at64: 16, at32: 16 },
    Member::Bytes { at64: 24, at32: 20, len: 36 },
] };

/// `PROGDETAILS` (`pmshl.h`, 4-byte packed): its length, the `PROGTYPE`
/// (two `ULONG`s), six string pointers, then `swpInitial` (an `SWP`, laid
/// out alike).
pub(crate) static PROGDETAILS: Layout = Layout { size64: 96, size32: 72, members: &[
    Member::Length { at64: 0, at32: 0 }, Member::Bytes { at64: 4, at32: 4, len: 8 },
    Member::Pointer { at64: 12, at32: 12 }, Member::Pointer { at64: 20, at32: 16 }, Member::Pointer { at64: 28, at32: 20 },
    Member::Pointer { at64: 36, at32: 24 }, Member::Pointer { at64: 44, at32: 28 }, Member::Pointer { at64: 52, at32: 32 },
    Member::Bytes { at64: 60, at32: 36, len: 36 },
] };
/// `PROGTITLE` (4-byte packed): the program's handle, its `PROGTYPE`, its
/// title pointer.
/// Converted by no call since the program list's queries write their own
/// at the program's width (`pmshapi.rs`, round nine follow-ups); kept for
/// the layout test, which holds `pmshapi`'s sizes to it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) static PROGTITLE: Layout = Layout { size64: 20, size32: 16, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 12 }, Member::Pointer { at64: 12, at32: 12 },
] };

/// One `PSZ` of an array of them: `DevOpenDC`'s `PDEVOPENDATA` and
/// `SplQmOpen`'s `PQMOPENDATA` (a `DEVOPENSTRUC`'s fields, as many as the
/// call's count names, so no field past them is read; round eight W1).
pub(crate) static PSZ_ITEM: Layout = Layout { size64: 8, size32: 4, members: &[Member::Pointer { at64: 0, at32: 0 }] };
/// One `PSZ` of a table of them the call reads as many as its count
/// names: `DrgDragFiles`' files, types and target names (round nine W4).
pub(crate) static PSZ_LIST: Layout = Layout { size64: 8, size32: 4, members: &[Member::Pointer { at64: 0, at32: 0 }] };
/// `POLYGON` (`os2/pm.h`, 4-byte packed): its point count, then the
/// points' pointer.
pub(crate) static POLYGON: Layout = Layout { size64: 12, size32: 8, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 4 }, Member::Pointer { at64: 4, at32: 4 },
] };

/// `VIOMODEINFO` (`os2/sub.h`, 2-byte packed): its length `cb`, the mode's
/// fields, then `ext_data_addr` (ADR-0180 addendum part 17).
pub(crate) static VIOMODEINFO: Layout = Layout { size64: 38, size32: 34, members: &[
    Member::Length16 { at64: 0, at32: 0 }, Member::Bytes { at64: 2, at32: 2, len: 28 }, Member::Pointer { at64: 30, at32: 30 },
] };
/// `VIOPHYSBUF`: the buffer's address, its length, a selector (and the
/// padding after it).
pub(crate) static VIOPHYSBUF: Layout = Layout { size64: 16, size32: 12, members: &[
    Member::Pointer { at64: 0, at32: 0 }, Member::Bytes { at64: 8, at32: 4, len: 8 },
] };

/// `QMSG` (`os2/pm.h`): the window and message, `mp1` and `mp2` (64-bit
/// `MPARAM`s, ADR-0188 and its addendum 2), the time, the pointer's
/// position and a reserved word, laid out alike.
pub(crate) static QMSG: Layout = Layout { size64: 40, size32: 32, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 8 }, Member::Mparam { at64: 8, at32: 8 }, Member::Mparam { at64: 16, at32: 12 },
    Member::Bytes { at64: 24, at32: 16, len: 16 },
] };
/// Where a 64-bit `QMSG`'s `mp1` lies (`mp2` follows it).
pub(crate) const QMSG_MP1_64: u32 = 8;

/// `CLASSINFO` (`os2/pm.h`, 4-byte packed) as `WinQueryClassInfo` fills
/// it: the class style, the window procedure (code, below 4 GB; written
/// back zero-extended) and the window words' size.
pub(crate) static CLASSINFO: Layout = Layout { size64: 16, size32: 12, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 4 }, Member::Out64 { at64: 4, at32: 4 }, Member::Bytes { at64: 12, at32: 8, len: 4 },
] };

/// `FILEDLG` (`os2/pmstddlg.h`, 2-byte packed; round six W2): its size
/// and flags, `lReturn` / `lSRC`, seven pointers (the title, OK button,
/// dialog procedure, initial type and its list, initial drive and its
/// list), `hMod` and `szFullFile`, the file list's pointer, then its count,
/// the dialog's id, position and `sEAType`.
pub(crate) static FILEDLG: Layout = Layout { size64: 360, size32: 328, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 20 },
    Member::Pointer { at64: 20, at32: 20 }, Member::Pointer { at64: 28, at32: 24 }, Member::Pointer { at64: 36, at32: 28 },
    Member::Pointer { at64: 44, at32: 32 }, Member::Pointer { at64: 52, at32: 36 }, Member::Pointer { at64: 60, at32: 40 },
    Member::Pointer { at64: 68, at32: 44 },
    Member::Bytes { at64: 76, at32: 48, len: 264 },
    Member::Pointer { at64: 340, at32: 312 },
    Member::Bytes { at64: 348, at32: 316, len: 12 },
] };
/// Where a 64-bit `FILEDLG`'s and `FONTDLG`'s `pfnDlgProc` lies.
pub(crate) const STD_DLG_PROC_64: u32 = 36;
/// Where a 64-bit `ICONINFO`'s `fFormat`, `pszFileName` and `pIconData` lie.
pub(crate) const ICONINFO_FORMAT_64: u32 = 4;
pub(crate) const ICONINFO_FILE_NAME_64: u32 = 8;
pub(crate) const ICONINFO_ICON_DATA_64: u32 = 28;
/// Where a 64-bit `FILEDLG`'s `papszFQFilename` lies.
pub(crate) const FILEDLG_FQ_FILENAME_64: u32 = 340;

/// `FONTDLG` (`os2/pmstddlg.h`, 2-byte packed; round six W2): its size
/// and presentation spaces, five pointers (the title, preview text, point
/// size list, dialog procedure, family name), then the rest alike.
pub(crate) static FONTDLG: Layout = Layout { size64: 188, size32: 168, members: &[
    Member::Bytes { at64: 0, at32: 0, len: 12 },
    Member::Pointer { at64: 12, at32: 12 }, Member::Pointer { at64: 20, at32: 16 }, Member::Pointer { at64: 28, at32: 20 },
    Member::Pointer { at64: 36, at32: 24 }, Member::Pointer { at64: 44, at32: 28 },
    Member::Bytes { at64: 52, at32: 32, len: 136 },
] };

/// `HELPINIT` (`os2/pmhelp.h`, 2-byte packed; round six W2): its length,
/// the return code, the tutorial's name, the help table (a pointer, or a
/// resource's `MAKELONG(id, 0xFFFF)`, kept as its 32 bits even
/// sign-extended), the modules'
/// and ids' words, the window's title, `fShowPanelId`, the libraries.
pub(crate) static HELPINIT: Layout = Layout { size64: 60, size32: 44, members: &[
    Member::Length { at64: 0, at32: 0 }, Member::Bytes { at64: 4, at32: 4, len: 4 },
    Member::Pointer { at64: 8, at32: 8 }, Member::PointerOrResource { at64: 16, at32: 12 },
    Member::Bytes { at64: 24, at32: 16, len: 16 }, Member::Pointer { at64: 40, at32: 32 },
    Member::Bytes { at64: 48, at32: 36, len: 4 }, Member::Pointer { at64: 52, at32: 40 },
] };

/// A structure argument the handler reads at its 64-bit layout itself
/// (round six W2: a standard dialog keeps its structure past the call,
/// `Loader::we_narrow_copy`; a help table's entries, `helpmgr.rs`): its
/// pointer is lowered, nothing converted.
pub(crate) static WIDE: Layout = Layout { size64: 0, size32: 0, members: &[] };

/// The structures the standard dialogs keep in a 32-bit copy while they
/// run, widened back at each commit (round six W2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WideStruct { FileDlg, FontDlg }

impl WideStruct {
    pub(crate) fn layout(self) -> &'static Layout {
        match self { WideStruct::FileDlg => &FILEDLG, WideStruct::FontDlg => &FONTDLG }
    }

    /// Its 64-bit size.
    pub(crate) fn size64(self) -> u32 { self.layout().size64 }
}

/// The converted structures, by name, for the layout tests and the fuzz
/// target `we_structs`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) static LAYOUTS: &[(&str, &Layout)] = &[("EAOP2", &EAOP2), ("FILELOCKL", &FILELOCKL), ("PRFPROFILE", &PRFPROFILE),
                                       ("LISTIO", &LISTIO), ("LISTIOL", &LISTIOL), ("PROGDETAILS", &PROGDETAILS),
                                       ("PROGTITLE", &PROGTITLE), ("VIOMODEINFO", &VIOMODEINFO), ("VIOPHYSBUF", &VIOPHYSBUF), ("QMSG", &QMSG),
                                       ("CLASSINFO", &CLASSINFO), ("FILEDLG", &FILEDLG), ("FONTDLG", &FONTDLG), ("HELPINIT", &HELPINIT),
                                       ("POLYGON", &POLYGON), ("ICONINFO", &ICONINFO)];

/// `n` structures of `layout` at `at` (64-bit) as the 32-bit layout's
/// bytes, each pointer as `lower` gives it (ADR-0187); `None` for one that
/// cannot be read or a pointer `lower` refuses. A layout without bytes
/// (`WIDE`, which no call converts) gives none.
pub(crate) fn narrow(read: &dyn Fn(u32, usize) -> Option<Vec<u8>>, lower: &dyn Fn(u64) -> Option<u32>, layout: &Layout, at: u32, n: u32) -> Option<Vec<u8>> {
    if layout.size64 == 0 || layout.size32 == 0 { return Some(Vec::new()); }
    let all = read(at, (layout.size64 as usize).checked_mul(n as usize)?)?;
    let mut out = vec![0u8; layout.size32 as usize * n as usize];
    for (from, to) in all.chunks_exact(layout.size64 as usize).zip(out.chunks_exact_mut(layout.size32 as usize)) {
        for m in layout.members {
            match *m {
                Member::Pointer { at64, at32 } => {
                    let p = u64::from_le_bytes(from[at64 as usize..at64 as usize + 8].try_into().ok()?);
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&(if p == 0 { 0 } else { lower(p)? }).to_le_bytes());
                }
                Member::PointerOrResource { at64, at32 } => {
                    let p = u64::from_le_bytes(from[at64 as usize..at64 as usize + 8].try_into().ok()?);
                    let v = match resource_mark(p) {
                        Some(mark) => mark,
                        None if p == 0 => 0,
                        None => lower(p)?,
                    };
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&v.to_le_bytes());
                }
                Member::Bytes { at64, at32, len } => {
                    to[at32 as usize..(at32 + len) as usize].copy_from_slice(&from[at64 as usize..(at64 + len) as usize]);
                }
                Member::Length { at64, at32 } => {
                    let len64 = u32::from_le_bytes(from[at64 as usize..at64 as usize + 4].try_into().ok()?);
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&narrow_length(layout, len64).to_le_bytes());
                }
                Member::Length16 { at64, at32 } => {
                    let len64 = u16::from_le_bytes(from[at64 as usize..at64 as usize + 2].try_into().ok()?);
                    let len32 = narrow_length(layout, u32::from(len64)) as u16;
                    to[at32 as usize..at32 as usize + 2].copy_from_slice(&len32.to_le_bytes());
                }
                Member::Mparam { at64, at32 } => {
                    to[at32 as usize..at32 as usize + 4].copy_from_slice(&from[at64 as usize..at64 as usize + 4]);
                }
                Member::Out64 { .. } => {}
            }
        }
    }
    Some(out)
}

/// The 32-bit structures `narrow32` copied back over the 64-bit ones
/// `wide`: their members but the pointers.
pub(crate) fn widen_back(layout: &Layout, wide: &mut [u8], narrow32: &[u8]) {
    if layout.size64 == 0 || layout.size32 == 0 { return; }
    for (to, from) in wide.chunks_exact_mut(layout.size64 as usize).zip(narrow32.chunks_exact(layout.size32 as usize)) {
        for m in layout.members {
            match *m {
                Member::Bytes { at64, at32, len } => {
                    to[at64 as usize..(at64 + len) as usize].copy_from_slice(&from[at32 as usize..(at32 + len) as usize]);
                }
                Member::Mparam { at64, at32 } | Member::Out64 { at64, at32 } => {
                    let v = u32::from_le_bytes(from[at32 as usize..at32 as usize + 4].try_into().expect("4 bytes"));
                    to[at64 as usize..at64 as usize + 8].copy_from_slice(&u64::from(v).to_le_bytes());
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::we_args::narrow_values_fit;

    /// Lowering without a pool: below 4 GB as it is.
    fn low(v: u64) -> Option<u32> { u32::try_from(v).ok() }

    /// A layout without bytes (`WIDE`, read by the handler where it is)
    /// converts to nothing, whatever is asked (the fuzz target's finding).
    #[test]
    fn a_layout_without_bytes_converts_to_nothing() {
        assert_eq!(narrow(&|_, _| None, &low, &WIDE, 0, 3), Some(Vec::new()));
        let mut wide = [0xA5u8; 8];
        widen_back(&WIDE, &mut wide, &[1, 2, 3, 4]);
        assert_eq!(wide, [0xA5; 8]);
    }

    /// Each converted structure's 32-bit layout is covered exactly once,
    /// its 64-bit members inside it.
    #[test]
    fn struct_layouts_cover_their_bytes() {
        for (name, l) in LAYOUTS {
            let mut covered = vec![false; l.size32 as usize];
            for m in l.members {
                let (at64, at32, len64, len32) = m.extent();
                assert!(at64 + len64 <= l.size64, "{name}: a member past its 64-bit size");
                for b in at32..at32 + len32 {
                    assert!(!covered[b as usize], "{name}: byte {b} twice");
                    covered[b as usize] = true;
                }
            }
            assert!(covered.iter().all(|&c| c), "{name}: a byte not covered");
        }
    }

    /// `QMSG` (ADR-0188 and its addendum 2): its 64-bit `MPARAM`s reach
    /// the handler as their low halves (whole through `qmsg_mparams`), one
    /// past 32 bits too, and come back zero-extended.
    #[test]
    fn a_qmsg_carries_its_mparams_low_halves_to_the_handler() {
        let mut wide = vec![0u8; 40];
        wide[..4].copy_from_slice(&0x8001u32.to_le_bytes());
        wide[4..8].copy_from_slice(&0x1001u32.to_le_bytes());
        wide[8..16].copy_from_slice(&0x1234u64.to_le_bytes());
        wide[16..24].copy_from_slice(&0xFFFF_FFFFu64.to_le_bytes());
        wide[24..28].copy_from_slice(&77u32.to_le_bytes());
        let read = |_: u32, len: usize| Some(wide[..len].to_vec());
        let narrow32 = narrow(&read, &low, &QMSG, 0, 1).expect("narrowed");
        assert_eq!(narrow32.len(), 32);
        assert_eq!((&narrow32[8..12], &narrow32[12..16], &narrow32[16..20]),
                   (&0x1234u32.to_le_bytes()[..], &0xFFFF_FFFFu32.to_le_bytes()[..], &77u32.to_le_bytes()[..]));
        let mut back = vec![0xAAu8; 40];
        widen_back(&QMSG, &mut back, &narrow32);
        assert_eq!(back, wide, "the whole QMSG back, the MPARAMs zero-extended");
        let mut too_wide = wide.clone();
        too_wide[8..16].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(too_wide[..len].to_vec());
        let low32 = narrow(&read, &low, &QMSG, 0, 1).expect("an MPARAM past 32 bits is not refused");
        assert_eq!(&low32[8..12], &[0; 4], "its low half");
        assert!(narrow_values_fit(4, 0b1100, [1, 2, 3, 1 << 32, 0, 0], |_| None).is_err());
        assert!(narrow_values_fit(4, 0b1100, [1, 2, 3, 4, 0, 0], |_| None).is_ok());
    }

    /// A structure converts to its 32-bit layout and back (its members but
    /// the pointers); a pointer above 4 GB is refused.
    #[test]
    fn structures_narrow_and_widen() {
        let mut wide = vec![0u8; 2 * LISTIO.size64 as usize];
        for (i, e) in wide.chunks_exact_mut(LISTIO.size64 as usize).enumerate() {
            e[0..4].copy_from_slice(&(7 + i as u32).to_le_bytes()); // hFile
            e[12..20].copy_from_slice(&(0x2_0000u64 + i as u64).to_le_bytes()); // pBuffer
            e[20..24].copy_from_slice(&64u32.to_le_bytes()); // NumBytes
        }
        let read = |_: u32, len: usize| Some(wide[..len].to_vec());
        let narrow32 = narrow(&read, &low, &LISTIO, 0, 2).expect("narrowed");
        assert_eq!(narrow32.len(), 2 * 52);
        assert_eq!(&narrow32[52..56], &8u32.to_le_bytes());
        assert_eq!(&narrow32[52 + 12..52 + 16], &0x2_0001u32.to_le_bytes());
        assert_eq!(&narrow32[52 + 16..52 + 20], &64u32.to_le_bytes());
        // The call writes Actual and RetCode; they come back, the pointer stays.
        let mut written = narrow32.clone();
        written[52 + 20..52 + 24].copy_from_slice(&64u32.to_le_bytes());
        written[52 + 24..52 + 28].copy_from_slice(&5u32.to_le_bytes());
        let mut back = wide.clone();
        widen_back(&LISTIO, &mut back, &written);
        assert_eq!(&back[56 + 24..56 + 28], &64u32.to_le_bytes());
        assert_eq!(&back[56 + 28..56 + 32], &5u32.to_le_bytes());
        assert_eq!(&back[56 + 12..56 + 20], &0x2_0001u64.to_le_bytes());
        let mut high = wide.clone();
        high[12..20].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(high[..len].to_vec());
        assert!(narrow(&read, &low, &LISTIO, 0, 1).is_none(), "a pointer above 4 GB");
    }

    /// Round six W2: FILEDLG, FONTDLG and HELPINIT narrow to their 32-bit
    /// layouts (pointers lowered, the rest moved) and back (the pointers
    /// left as the program had them); HELPINIT's length narrowed to 44.
    #[test]
    fn the_dialog_and_help_structures_narrow_and_widen() {
        let mut fd = vec![0u8; 360];
        fd[0..4].copy_from_slice(&328u32.to_le_bytes());
        fd[20..28].copy_from_slice(&0x0003_0000u64.to_le_bytes()); // pszTitle
        fd[68..76].copy_from_slice(&0x0003_0100u64.to_le_bytes()); // papszIDriveList
        fd[80..83].copy_from_slice(b"C:\\");
        fd[352..354].copy_from_slice(&7u16.to_le_bytes()); // usDlgId
        let read = |_: u32, len: usize| Some(fd[..len].to_vec());
        let n = narrow(&read, &low, &FILEDLG, 0, 1).expect("narrowed");
        assert_eq!(n.len(), 328);
        assert_eq!(&n[20..24], &0x0003_0000u32.to_le_bytes());
        assert_eq!(&n[44..48], &0x0003_0100u32.to_le_bytes());
        assert_eq!(&n[52..55], b"C:\\");
        assert_eq!(&n[320..322], &7u16.to_le_bytes());
        let mut written = n.clone();
        written[12..16].copy_from_slice(&1u32.to_le_bytes()); // lReturn
        written[316..320].copy_from_slice(&2u32.to_le_bytes()); // ulFQFCount
        let mut back = fd.clone();
        widen_back(&FILEDLG, &mut back, &written);
        assert_eq!(&back[12..16], &1u32.to_le_bytes());
        assert_eq!(&back[348..352], &2u32.to_le_bytes());
        assert_eq!(&back[20..28], &0x0003_0000u64.to_le_bytes(), "pointers left");
        let mut font = [0u8; 188];
        font[44..52].copy_from_slice(&0x0004_0000u64.to_le_bytes()); // pszFamilyname
        font[52..56].copy_from_slice(&(12u32 << 16).to_le_bytes()); // fxPointSize
        let read = |_: u32, len: usize| Some(font[..len].to_vec());
        let n = narrow(&read, &low, &FONTDLG, 0, 1).expect("narrowed");
        assert_eq!((&n[28..32], &n[32..36]), (&0x0004_0000u32.to_le_bytes()[..], &(12u32 << 16).to_le_bytes()[..]));
        let mut hi = [0u8; 60];
        hi[0..4].copy_from_slice(&60u32.to_le_bytes());
        hi[16..24].copy_from_slice(&0xFFFF_0005u64.to_le_bytes()); // a help-table resource
        hi[52..60].copy_from_slice(&0x0005_0000u64.to_le_bytes()); // pszHelpLibraryName
        let read = |_: u32, len: usize| Some(hi[..len].to_vec());
        let n = narrow(&read, &low, &HELPINIT, 0, 1).expect("narrowed");
        assert_eq!(&n[0..4], &44u32.to_le_bytes(), "the length narrowed");
        assert_eq!(&n[12..16], &0xFFFF_0005u32.to_le_bytes(), "a resource mark as it is");
        // `(PHELPTABLE)MAKELONG(id, 0xFFFF)` in 64-bit code: a signed LONG,
        // sign-extended; the same mark. Any other such value is refused.
        hi[16..24].copy_from_slice(&0xFFFF_FFFF_FFFF_0005u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(hi[..len].to_vec());
        let n = narrow(&read, &low, &HELPINIT, 0, 1).expect("narrowed");
        assert_eq!(&n[12..16], &0xFFFF_0005u32.to_le_bytes(), "a sign-extended resource mark");
        hi[16..24].copy_from_slice(&0xFFFF_FFFF_8000_0005u64.to_le_bytes());
        let read = |_: u32, len: usize| Some(hi[..len].to_vec());
        assert!(narrow(&read, &low, &HELPINIT, 0, 1).is_none(), "no mark, no address");
        assert_eq!(&n[40..44], &0x0005_0000u32.to_le_bytes());
    }

    /// `PROGDETAILS`: its length narrowed to the 32-bit end of what the
    /// 64-bit length covers (the whole 96 bytes: 72, so `WinStartApp`
    /// reads `swpInitial`; up to `pszEnvironment`: 36), its pointers
    /// narrowed, the length never written back.
    #[test]
    fn a_structure_length_is_narrowed_with_it() {
        assert_eq!(narrow_length(&PROGDETAILS, 96), 72);
        assert_eq!(narrow_length(&PROGDETAILS, 60), 36);
        assert_eq!(narrow_length(&PROGDETAILS, 0), 0);
        let mut wide = vec![0u8; 96];
        wide[..4].copy_from_slice(&96u32.to_le_bytes());
        wide[20..28].copy_from_slice(&0x0002_0000u64.to_le_bytes()); // pszExecutable
        wide[60..64].copy_from_slice(&7u32.to_le_bytes()); // swpInitial.fl
        let read = |_: u32, len: usize| Some(wide[..len].to_vec());
        let narrow32 = narrow(&read, &low, &PROGDETAILS, 0, 1).expect("narrowed");
        assert_eq!(&narrow32[..4], &72u32.to_le_bytes());
        assert_eq!(&narrow32[16..20], &0x0002_0000u32.to_le_bytes());
        assert_eq!(&narrow32[36..40], &7u32.to_le_bytes());
        let mut back = wide.clone();
        widen_back(&PROGDETAILS, &mut back, &narrow32);
        assert_eq!(&back[..4], &96u32.to_le_bytes(), "the program's length stays");
    }

    /// Round nine follow-ups: the program list's queries write their
    /// structures at these sizes and their pointers from offset 12, 8 bytes
    /// each.
    #[test]
    fn the_program_lists_sizes_are_the_layouts() {
        use crate::loader::pmshapi::{PROGDETAILS_SIZE_WE, PROGTITLE_SIZE_WE};
        assert_eq!((PROGDETAILS.size64, PROGTITLE.size64), (PROGDETAILS_SIZE_WE, PROGTITLE_SIZE_WE));
        assert!(matches!(PROGTITLE.members[1], Member::Pointer { at64: 12, .. }));
        assert!(matches!(PROGDETAILS.members[2], Member::Pointer { at64: 12, .. }));
        assert!(matches!(PROGDETAILS.members[5], Member::Pointer { at64: 36, at32: 24 }), "the start-up directory: 12 + (24 - 12) * 2");
    }

    /// The 64-bit layouts are the SDK headers' as GCC lays them out for
    /// x86-64 (skipped without GCC).
    #[test]
    fn we_layouts_match_the_sdk_headers() {
        let has_gcc = std::process::Command::new("gcc").arg("--version").output().is_ok_and(|o| o.status.success());
        if !has_gcc { return; }
        let members: &[(&str, &[&str])] = &[
            ("EAOP2", &["fpGEA2List", "fpFEA2List", "oError"]),
            ("FILELOCKL", &["lOffset", "lRange"]),
            ("PRFPROFILE", &["cchUserName", "pszUserName", "cchSysName", "pszSysName"]),
            ("LISTIO", &["hFile", "CmdFlag", "Offset", "pBuffer", "NumBytes", "Actual", "RetCode", "Reserved", "Reserved2", "Reserved3"]),
            ("LISTIOL", &["hFile", "CmdFlag", "Offset", "pBuffer", "NumBytes", "Actual", "RetCode", "Reserved", "Reserved2", "Reserved3"]),
            ("PROGDETAILS", &["Length", "progt", "pszTitle", "pszExecutable", "pszParameters", "pszStartupDir", "pszIcon",
                              "pszEnvironment", "swpInitial"]),
            ("PROGTITLE", &["hprog", "progt", "pszTitle"]),
            ("VIOMODEINFO", &["cb", "fbType", "color", "col", "row", "hres", "vres", "fmt_ID", "attrib", "buf_addr", "buf_length",
                              "full_length", "partial_length", "ext_data_addr"]),
            ("VIOPHYSBUF", &["pBuf", "cb", "asel"]),
            ("QMSG", &["hwnd", "msg", "mp1", "mp2", "time", "ptl", "reserved"]),
            ("CLASSINFO", &["flClassStyle", "pfnWindowProc", "cbWindowData"]),
            ("FILEDLG", &["cbSize", "fl", "ulUser", "lReturn", "lSRC", "pszTitle", "pszOKButton", "pfnDlgProc", "pszIType",
                          "papszITypeList", "pszIDrive", "papszIDriveList", "hMod", "szFullFile", "papszFQFilename",
                          "ulFQFCount", "usDlgId", "x", "y", "sEAType"]),
            ("FONTDLG", &["cbSize", "hpsScreen", "hpsPrinter", "pszTitle", "pszPreview", "pszPtSizeList", "pfnDlgProc",
                          "pszFamilyname", "fxPointSize", "fl", "flFlags", "flType", "flTypeMask", "flStyle", "flStyleMask",
                          "clrFore", "clrBack", "ulUser", "lReturn", "lSRC", "lEmHeight", "lXHeight", "lExternalLeading",
                          "hMod", "fAttrs", "sNominalPointSize", "usWeight", "usWidth", "x", "y", "usDlgId", "usFamilyBufLen",
                          "usReserved"]),
            ("HELPINIT", &["cb", "ulReturnCode", "pszTutorialName", "phtHelpTable", "hmodHelpTableModule",
                           "hmodAccelActionBarModule", "idAccelTable", "idActionBar", "pszHelpWindowTitle", "fShowPanelId",
                           "pszHelpLibraryName"]),
            ("POLYGON", &["ulPoints", "aPointl"]),
            ("ICONINFO", &["cb", "fFormat", "pszFileName", "hmod", "resid", "cbIconData", "pIconData"]),
        ];
        let mut c = String::from("#include <os2.h>\n#include <stddef.h>\n#include <stdio.h>\nint main(void) {\n");
        for (s, fields) in members {
            c += &format!("printf(\"{s} %zu\\n\", sizeof({s}));\n");
            for f in *fields {
                c += &format!("printf(\"{s}.{f} %zu %zu\\n\", offsetof({s}, {f}), sizeof((({s} *)0)->{f}));\n");
            }
        }
        c += "return 0; }\n";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("l.c"), c).unwrap();
        let sdk = concat!(env!("CARGO_MANIFEST_DIR"), "/sdk/include");
        let out = std::process::Command::new("gcc").args(["-m64", "-I", sdk, "-o"]).arg(dir.path().join("l"))
            .arg(dir.path().join("l.c")).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(std::process::Command::new(dir.path().join("l")).output().unwrap().stdout).unwrap();
        let get = |key: &str| -> Vec<u32> {
            text.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(' ')))
                .unwrap_or_else(|| panic!("{key}")).split(' ').map(|v| v.parse().unwrap()).collect()
        };
        for (name, l) in LAYOUTS {
            assert_eq!(get(name), [l.size64], "{name}'s size");
            // Every member's 64-bit extent falls inside one of the table's,
            // and a pointer member is the table's pointer there.
            let fields = members.iter().find(|(n, _)| n == name).unwrap().1;
            for f in fields {
                let v = get(&format!("{name}.{f}"));
                let (at, len) = (v[0], v[1]);
                // The headers' pointers must be the table's pointers.
                let pointer = matches!(*f, "fpGEA2List" | "fpFEA2List" | "pszUserName" | "pszSysName" | "pBuffer" | "pIconData")
                    || f.starts_with("psz") || matches!(*f, "ext_data_addr" | "pBuf");
                let inside = l.members.iter().any(|m| match *m {
                    Member::Pointer { at64, .. } | Member::PointerOrResource { at64, .. } => at == at64 && len == 8,
                    Member::Bytes { at64, len: n, .. } => !pointer && at >= at64 && at + len <= at64 + n,
                    Member::Length { at64, .. } => !pointer && at == at64 && len == 4,
                    Member::Length16 { at64, .. } => !pointer && at == at64 && len == 2,
                    Member::Mparam { at64, .. } | Member::Out64 { at64, .. } => !pointer && at == at64 && len == 8,
                });
                assert!(inside, "{name}.{f} at {at}, {len} bytes, is not in the table");
            }
        }
    }
}
