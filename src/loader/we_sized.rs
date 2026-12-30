// SPDX-License-Identifier: GPL-3.0-or-later
//! How far a PM call outside PMWIN reaches through each of its pointers
//! (ADR-0213 stage 5c, round twenty-five).
//!
//! PMGPI's handlers, and those of the PM modules in the registry
//! (PMSHAPI, PMSPL, PMDRAG, PMWP), read 32-bit addresses. A WE program's
//! pointer into the reservation area goes to them as a copy below 4 GB
//! ([`super::Loader::through_low_all`]) as long as the call reads or
//! writes there, written back after the call: the lengths are this
//! table's, written from what each call's handler reads and writes, not
//! from the prototype's types (a `PPOINTL` is as many points as the
//! call's count says). `we_sub.rs` is the same for VIO, KBD and MOU.
//!
//! Arguments are numbered as the rows number them, from 0, in the
//! documented order.

use super::guest_ptr::{GuestPtr, Span, THROUGH_LOW_MAX};
use super::we_exec::WeCall;

/// How long the memory at a pointer is.
#[derive(Clone, Copy)]
pub(crate) enum Extent {
    /// So many bytes.
    Bytes(u32),
    /// A string, to its NUL.
    Str,
    /// A string a handler fails when it has no NUL within 64 KB: no
    /// memory then, never a part of it.
    Strz,
    /// A `ULONG` count of `unit` bytes (no negative one).
    UCount { arg: usize, unit: u32 },
    /// As `Count`, `max` bytes at most: what the handler itself stops at.
    CountMax { arg: usize, unit: u32, max: u32 },
    /// `unit` bytes for each of the count in the `LONG` argument `arg`
    /// (none for a negative one).
    Count { arg: usize, unit: u32 },
    /// Room for an answer of so many bytes, the `ULONG` argument `arg`: as
    /// much of it as a copy holds, and the handler is told so
    /// ([`super::Loader::we_told_rooms`]). For an answer that is never
    /// longer, a name or a list the call says is cut short.
    Room { arg: usize },
    /// Its own first `ULONG` counts its bytes, `min` at least and `max`
    /// at most.
    Own { min: u32, max: u32 },
    /// What this says of the call's arguments (`None`: not known, the
    /// handler gets no memory).
    With(fn(&super::Loader, &[u64]) -> Option<u32>),
    /// Memory Warpine gave the program, never in the reservation area (a
    /// `DRAGINFO`, a drag's string handle's place): a pointer there is no
    /// memory for the handler.
    Warpines,
    /// Memory the handler neither reads nor writes (a reserved pointer;
    /// the buffer of a query that has nothing to give): it gets none. An
    /// entry changes with the handler that starts to use it.
    Unused,
}

/// A pointer argument, how long its memory is and whether the call
/// writes there.
#[derive(Clone, Copy)]
pub(crate) struct Sized {
    pub arg: usize,
    pub extent: Extent,
    pub written: bool,
}

const fn r(arg: usize, extent: Extent) -> Sized { Sized { arg, extent, written: false } }
const fn w(arg: usize, extent: Extent) -> Sized { Sized { arg, extent, written: true } }
use Extent::{Bytes, Count, CountMax, Own, Room, Str, Strz, UCount, Unused, Warpines, With};

const POINTL: u32 = 8;
const RECTL: u32 = 16;
const SIZEL: u32 = 8;
const LONG: u32 = 4;
const LONGLONG: u32 = 8;
const DATETIME: u32 = 11;
/// A `MATRIXLF`, or as many of its nine elements as a count says.
const MATRIXLF: u32 = 36;
const FATTRS: u32 = 56;
const STR8: u32 = 8;
const ARCPARAMS: u32 = 16;
const RGNRECT: u32 = 16;
/// `BITMAPINFOHEADER`, and the shortest and the whole `BITMAPINFOHEADER2`.
const BMP_OLD: u32 = 12;
const BMP2_MIN: u32 = 16;
const BMP2_MAX: u32 = 64;
/// The longest string a profile or program call takes.
const STRZ_MAX: u32 = 0x1_0000;
const FONTMETRICS: u32 = 228;
/// `TXTBOX_COUNT` points.
const TEXT_BOX: u32 = 5 * POINTL;
/// A pointer's place in a WE program.
const PLACE: u32 = 8;
const WRPPACKAGE: u32 = 1388;
const WRPVERSION: u32 = 16;
const SWP: u32 = 36;
/// `SWCNTRL`: seven words, the title's 64 bytes, the program type.
const SWCNTRL: u32 = 96;
const DRAGITEM: u32 = 36;
const DRAGIMAGE: u32 = 24;
const CONVERSIONPOS: u32 = 28;
const CANDIDATEPOS: u32 = 32;

/// A bundle of attributes, as long as its primitive type's (the `LONG`
/// argument 1): `LINEBUNDLE`, `CHARBUNDLE`, `MARKERBUNDLE`, `AREABUNDLE`,
/// `IMAGEBUNDLE`.
fn bundle(_: &super::Loader, a: &[u64]) -> Option<u32> {
    Some(match a.get(1).copied()? as u32 {
        1 => 28,
        2 => 52,
        3 | 4 => 24,
        5 => 12,
        _ => return None,
    })
}

fn long(a: &[u64], k: usize) -> Option<u32> {
    let v = a.get(k).copied()? as u32;
    Some(if (v as i32) < 0 { 0 } else { v })
}

/// A `BITMAPINFO2` (or the old `BITMAPINFO`) at argument `K`: its header,
/// as long as its first word says, and its colour table, as many entries
/// as its bit count has colours.
fn bitmap_info<const K: usize>(l: &super::Loader, a: &[u64]) -> Option<u32> {
    let at = a.get(K).copied()?;
    let cb = l.read_at::<u32>(GuestPtr::wide(at))?;
    let (bits_at, entry) = if cb == BMP_OLD { (10, 3) } else { (14, 4) };
    if cb != BMP_OLD && !(BMP2_MIN..=BMP2_MAX).contains(&cb) { return None; }
    let bits = l.read_at::<u16>(GuestPtr::wide(at.checked_add(bits_at)?))?;
    let colours = if bits <= 8 { 1u32 << bits } else { 0 };
    cb.checked_add(colours * entry)
}

/// `GpiQueryCharStringPos(At)`'s positions: one more than the count in
/// argument `K`.
fn positions<const K: usize>(_: &super::Loader, a: &[u64]) -> Option<u32> {
    long(a, K)?.checked_add(1)?.checked_mul(POINTL)
}

/// `GpiQueryFonts`' metrics: as many as `*plReqFonts`, each as long as
/// `lMetricsLength`.
fn fonts(l: &super::Loader, a: &[u64]) -> Option<u32> {
    let n = l.read_at::<u32>(GuestPtr::wide(a.get(3).copied()?))?;
    if (n as i32) < 0 { return Some(0); }
    n.checked_mul(long(a, 4)?)
}

/// `GpiQueryRegionRects`' rectangles: as many as its `RGNRECT.crc`.
fn region_rects(l: &super::Loader, a: &[u64]) -> Option<u32> {
    l.read_at::<u32>(GuestPtr::wide(a.get(3).copied()?.checked_add(4)?))?.checked_mul(RECTL)
}

/// The `HCINFO`s of all the printer's forms (`DevQueryHardcopyCaps`).
const HCINFOS_MAX: u32 = (super::pmspl::HCINFO_LEN * super::print_forms::FORMS.len()) as u32;

/// `DevEscape`'s output: as long as `*plOutCount`.
fn escape_out(l: &super::Loader, a: &[u64]) -> Option<u32> {
    let n = l.read_at::<u32>(GuestPtr::wide(a.get(4).copied()?))?;
    Some(if (n as i32) < 0 { 0 } else { n })
}

/// A buffer whose length the `ULONG` at argument `K` holds, in units of
/// `UNIT` bytes.
fn room_at<const K: usize, const UNIT: u32>(l: &super::Loader, a: &[u64]) -> Option<u32> {
    l.read_at::<u32>(GuestPtr::wide(a.get(K).copied()?))?.checked_mul(UNIT)
}

/// `ImQueryCandidateList`'s list: none when it asks how many lists there
/// are, which leaves the length alone.
fn candidate_room(l: &super::Loader, a: &[u64]) -> Option<u32> {
    if a.get(1).copied()? as u32 == u32::MAX { return Some(0); }
    room_at::<3, 1>(l, a)
}

/// `ImQueryInfoMsg`'s text: none for a level or an index, which come in the
/// length's place.
fn message_room(l: &super::Loader, a: &[u64]) -> Option<u32> {
    use super::im32::{IMR_INFOMSG_ERRINDEX, IMR_INFOMSG_ERRLEVEL};
    if matches!(a.get(1).copied()? as u32, IMR_INFOMSG_ERRLEVEL | IMR_INFOMSG_ERRINDEX) { return Some(0); }
    room_at::<3, 1>(l, a)
}

/// `DevQueryDeviceNames`' arrays: of the entries of `UNIT` bytes there is
/// room for, by the count at argument `K`, the one the handler writes.
fn names<const K: usize, const UNIT: u32>(l: &super::Loader, a: &[u64]) -> Option<u32> {
    let room = l.read_at::<i32>(GuestPtr::wide(a.get(K).copied()?))?;
    Some(room.clamp(0, 1) as u32 * UNIT)
}

/// `GpiPolyFilletSharp`'s sharpness values: one for each fillet, a
/// fillet two points.
fn sharpness(_: &super::Loader, a: &[u64]) -> Option<u32> { Some(long(a, 1)? / 2 * LONG) }

/// The modules whose calls the table sizes.
const MODULES: &[&str] = &["PMGPI", "PMSHAPI", "PMSPL", "PMDRAG", "PMWP", "WARPINE", "OS2IM"];

/// The calls' pointers: (module, call, its pointers).
static SIZED: &[(&str, &str, &[Sized])] = &[
    ("OS2IM", "ImAssociateInstance", &[w(2, Bytes(LONG))]),
    ("OS2IM", "ImConvertString", &[r(1, Unused), w(2, Unused), w(3, Unused)]),
    ("OS2IM", "ImCreateInstance", &[w(0, Bytes(LONG))]),
    ("OS2IM", "ImDeregisterWord", &[r(1, Unused), r(3, Unused)]),
    ("OS2IM", "ImEscape", &[w(2, Unused)]),
    ("OS2IM", "ImGetConversionString", &[w(2, With(room_at::<3, 1>)), w(3, Bytes(LONG))]),
    ("OS2IM", "ImGetInstance", &[w(1, Bytes(LONG))]),
    ("OS2IM", "ImGetResultString", &[w(2, With(room_at::<3, 1>)), w(3, Bytes(LONG))]),
    ("OS2IM", "ImGetStatusString", &[w(2, With(room_at::<3, 1>)), w(3, Bytes(LONG))]),
    ("OS2IM", "ImIsIMEMessage", &[w(4, Bytes(LONG))]),
    ("OS2IM", "ImQueryCandidateList", &[w(2, With(candidate_room)), w(3, Bytes(LONG))]),
    ("OS2IM", "ImQueryCandidateWindowPos", &[w(1, Bytes(CANDIDATEPOS))]),
    ("OS2IM", "ImQueryConversionAngle", &[w(1, Bytes(POINTL))]),
    ("OS2IM", "ImQueryConversionFont", &[w(1, Bytes(FATTRS))]),
    ("OS2IM", "ImQueryConversionFontSize", &[w(1, Bytes(SIZEL))]),
    ("OS2IM", "ImQueryConversionWindowPos", &[w(1, Bytes(CONVERSIONPOS))]),
    ("OS2IM", "ImQueryCurrentIME", &[w(1, Bytes(LONG))]),
    ("OS2IM", "ImQueryDefaultIME", &[w(1, Bytes(LONG))]),
    ("OS2IM", "ImQueryDefaultIMWindow", &[w(1, Bytes(LONG))]),
    ("OS2IM", "ImQueryIMEID", &[r(0, Str), w(1, Bytes(LONG))]),
    ("OS2IM", "ImQueryIMEInfo", &[w(1, With(room_at::<2, 1>)), w(2, Bytes(LONG))]),
    ("OS2IM", "ImQueryIMEList", &[w(1, With(room_at::<2, LONG>)), w(2, Bytes(LONG))]),
    ("OS2IM", "ImQueryIMEProperty", &[w(2, Bytes(LONG))]),
    ("OS2IM", "ImQueryIMMode", &[w(1, Bytes(LONG)), w(2, Bytes(LONG))]),
    ("OS2IM", "ImQueryInfoMsg", &[w(2, With(message_room)), w(3, Bytes(LONG))]),
    ("OS2IM", "ImQueryMsgQueueProperty", &[w(1, Bytes(LONG))]),
    ("OS2IM", "ImQueryRegisterWordType", &[w(1, Bytes(LONG)), w(2, Unused)]),
    ("OS2IM", "ImQueryStatusWindowPos", &[w(1, Bytes(POINTL)), w(2, Bytes(SIZEL))]),
    ("OS2IM", "ImRegisterWord", &[r(1, Unused), r(3, Unused)]),
    ("OS2IM", "ImSetCandidateWindowPos", &[r(1, Bytes(CANDIDATEPOS))]),
    ("OS2IM", "ImSetConversionAngle", &[r(1, Bytes(POINTL))]),
    ("OS2IM", "ImSetConversionFont", &[r(1, Bytes(FATTRS))]),
    ("OS2IM", "ImSetConversionFontSize", &[r(1, Bytes(SIZEL))]),
    ("OS2IM", "ImSetConversionString", &[r(2, Unused), r(4, Unused)]),
    ("OS2IM", "ImSetConversionWindowPos", &[r(1, Bytes(CONVERSIONPOS))]),
    ("OS2IM", "ImSetStatusWindowPos", &[r(1, Bytes(POINTL))]),
    ("OS2IM", "ImShowIMEDlg", &[r(2, Unused)]),
    ("PMGPI", "GpiBitBlt", &[r(3, Count { arg: 2, unit: POINTL })]),
    ("PMGPI", "GpiBox", &[r(2, Bytes(POINTL))]),
    ("PMGPI", "GpiCallSegmentMatrix", &[r(3, CountMax { arg: 2, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiCharString", &[r(2, Count { arg: 1, unit: 1 })]),
    ("PMGPI", "GpiCharStringAt", &[r(1, Bytes(POINTL)), r(3, Count { arg: 2, unit: 1 })]),
    ("PMGPI", "GpiConvert", &[w(4, Count { arg: 3, unit: POINTL })]),
    ("PMGPI", "GpiCreateLogFont", &[r(1, Bytes(STR8)), r(3, Bytes(FATTRS))]),
    ("PMGPI", "GpiCreatePS", &[r(2, Bytes(SIZEL))]),
    ("PMGPI", "GpiCreateRegion", &[r(2, Count { arg: 1, unit: RECTL })]),
    ("PMGPI", "GpiCreateEllipticRegion", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiCreateRoundRectRegion", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiExcludeClipRectangle", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiIntersectClipRectangle", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiLine", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiImage", &[r(2, Bytes(SIZEL)), r(4, Count { arg: 3, unit: 1 })]),
    ("PMGPI", "GpiLoadFonts", &[r(1, Str)]),
    ("PMGPI", "GpiLoadMetaFile", &[r(1, Str)]),
    ("PMGPI", "GpiMarker", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiMove", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiOffsetClipRegion", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiOffsetRegion", &[r(2, Bytes(POINTL))]),
    // (hps, hmf, lCount1, alOptarray, plSegCount, lCount2, pszDesc)
    ("PMGPI", "GpiPlayMetaFile", &[r(3, Count { arg: 2, unit: LONG }), w(4, Bytes(LONG)), w(6, Count { arg: 5, unit: 1 })]),
    // Two points: one on the arc and its end.
    ("PMGPI", "GpiPointArc", &[r(1, Bytes(2 * POINTL))]),
    ("PMGPI", "GpiPolyFillet", &[r(2, Count { arg: 1, unit: POINTL })]),
    ("PMGPI", "GpiPolyFilletSharp", &[r(2, Count { arg: 1, unit: POINTL }), r(3, With(sharpness))]),
    ("PMGPI", "GpiPolyLine", &[r(2, Count { arg: 1, unit: POINTL })]),
    ("PMGPI", "GpiPolyLineDisjoint", &[r(2, Count { arg: 1, unit: POINTL })]),
    ("PMGPI", "GpiPolyMarker", &[r(2, Count { arg: 1, unit: POINTL })]),
    ("PMGPI", "GpiPolySpline", &[r(2, Count { arg: 1, unit: POINTL })]),
    ("PMGPI", "GpiPtInRegion", &[r(2, Bytes(POINTL))]),
    ("PMGPI", "GpiPtVisible", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiRectVisible", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiSetBitmapDimension", &[r(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiQueryBitmapDimension", &[w(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiQueryColorData", &[w(2, Count { arg: 1, unit: LONG })]),
    ("PMGPI", "GpiQueryDefCharBox", &[w(1, Bytes(SIZEL))]),
    // Warpine's fonts have no pairs to write.
    ("PMGPI", "GpiQueryKerningPairs", &[w(2, Unused)]),
    ("PMGPI", "GpiQueryLogicalFont", &[w(2, Bytes(STR8)), w(3, CountMax { arg: 4, unit: 1, max: FATTRS })]),
    ("PMGPI", "GpiQueryRealColors", &[w(4, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiQuerySetIds", &[w(2, Count { arg: 1, unit: LONG }), w(3, Count { arg: 1, unit: STR8 }), w(4, Count { arg: 1, unit: LONG })]),
    ("PMGPI", "GpiQueryArcParams", &[w(1, Bytes(ARCPARAMS))]),
    ("PMGPI", "GpiQueryCharAngle", &[w(1, Bytes(POINTL))]),
    ("PMGPI", "GpiQueryCharBox", &[w(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiQueryCharShear", &[w(1, Bytes(POINTL))]),
    ("PMGPI", "GpiQueryClipBox", &[w(1, Bytes(RECTL))]),
    ("PMGPI", "GpiQueryBoundaryData", &[w(1, Bytes(RECTL))]),
    ("PMGPI", "GpiQueryCurrentPosition", &[w(1, Bytes(POINTL))]),
    ("PMGPI", "GpiQueryDefaultViewMatrix", &[w(2, CountMax { arg: 1, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiQueryDeviceBitmapFormats", &[w(2, Count { arg: 1, unit: LONG })]),
    ("PMGPI", "GpiQueryFontMetrics", &[w(2, CountMax { arg: 1, unit: 1, max: FONTMETRICS })]),
    ("PMGPI", "GpiQueryGraphicsField", &[w(1, Bytes(RECTL))]),
    ("PMGPI", "GpiQueryMarkerBox", &[w(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiQueryModelTransformMatrix", &[w(2, CountMax { arg: 1, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiQueryPS", &[w(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiQueryPageViewport", &[w(1, Bytes(RECTL))]),
    ("PMGPI", "GpiQueryPatternRefPoint", &[w(1, Bytes(POINTL))]),
    ("PMGPI", "GpiQueryPel", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiQueryRegionBox", &[w(2, Bytes(RECTL))]),
    ("PMGPI", "GpiQuerySegmentNames", &[w(4, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiQuerySegmentTransformMatrix", &[w(3, CountMax { arg: 2, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiQueryTextBox", &[r(2, Count { arg: 1, unit: 1 }), w(4, CountMax { arg: 3, unit: POINTL, max: TEXT_BOX })]),
    ("PMGPI", "GpiQueryViewingLimits", &[w(1, Bytes(RECTL))]),
    ("PMGPI", "GpiQueryViewingTransformMatrix", &[w(2, CountMax { arg: 1, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiQueryWidthTable", &[w(3, Count { arg: 2, unit: LONG })]),
    ("PMGPI", "GpiRectInRegion", &[r(2, Bytes(RECTL))]),
    ("PMGPI", "GpiSaveMetaFile", &[r(1, Str)]),
    ("PMGPI", "GpiSetArcParams", &[r(1, Bytes(ARCPARAMS))]),
    ("PMGPI", "GpiSetCharAngle", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiSetCharBox", &[r(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiSetCharShear", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiSetClipRegion", &[w(2, Bytes(LONG))]),
    ("PMGPI", "GpiSetCurrentPosition", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiSetDefaultViewMatrix", &[r(2, CountMax { arg: 1, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiSetGraphicsField", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiSetMarkerBox", &[r(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiSetModelTransformMatrix", &[r(2, CountMax { arg: 1, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiSetPS", &[r(1, Bytes(SIZEL))]),
    ("PMGPI", "GpiSetPageViewport", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiSetPatternRefPoint", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiSetPel", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiSetRegion", &[r(3, Count { arg: 2, unit: RECTL })]),
    ("PMGPI", "GpiSetSegmentTransformMatrix", &[r(3, CountMax { arg: 2, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiSetViewingLimits", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiSetViewingTransformMatrix", &[r(2, CountMax { arg: 1, unit: LONG, max: MATRIXLF })]),
    ("PMGPI", "GpiWCBitBlt", &[r(3, Count { arg: 2, unit: POINTL })]),
    ("PMGPI", "GpiTranslate", &[w(1, Bytes(MATRIXLF)), r(3, Bytes(POINTL))]),
    // (hps, pmatrixlf, lOptions, afxScale, pptlCenter): two scale factors.
    ("PMGPI", "GpiScale", &[w(1, Bytes(MATRIXLF)), r(3, Bytes(2 * LONG)), r(4, Bytes(POINTL))]),
    ("PMGPI", "GpiRotate", &[w(1, Bytes(MATRIXLF)), r(4, Bytes(POINTL))]),
    ("PMGPI", "GpiQueryDefArcParams", &[w(1, Bytes(ARCPARAMS))]),
    ("PMGPI", "GpiQueryDefViewingLimits", &[w(1, Bytes(RECTL))]),
    ("PMGPI", "GpiSetDefArcParams", &[r(1, Bytes(ARCPARAMS))]),
    ("PMGPI", "GpiSetDefViewingLimits", &[r(1, Bytes(RECTL))]),
    ("PMGPI", "GpiQueryBitmapParameters", &[w(1, Bytes(BMP_OLD))]),
    // (hps, prclRect, flOptions, lCount, pchString, alAdx)
    ("PMGPI", "GpiCharStringPos", &[r(1, Bytes(RECTL)), r(4, Count { arg: 3, unit: 1 }), r(5, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiCharStringPosAt", &[r(1, Bytes(POINTL)), r(2, Bytes(RECTL)), r(5, Count { arg: 4, unit: 1 }), r(6, Count { arg: 4, unit: LONG })]),
    ("PMGPI", "GpiQueryAttrs", &[w(3, With(bundle))]),
    // (hps, flOptions, lCount, pchString, alXincrements, aptlPositions)
    ("PMGPI", "GpiQueryCharStringPos", &[r(3, Count { arg: 2, unit: 1 }), r(4, Count { arg: 2, unit: LONG }), w(5, With(positions::<2>))]),
    ("PMGPI", "GpiQueryCharStringPosAt", &[r(1, Bytes(POINTL)), r(4, Count { arg: 3, unit: 1 }), r(5, Count { arg: 3, unit: LONG }), w(6, With(positions::<3>))]),
    // (hps, flOptions, pszFacename, plReqFonts, lMetricsLength, afmMetrics)
    ("PMGPI", "GpiQueryFonts", &[r(2, Str), w(3, Bytes(LONG)), w(5, With(fonts))]),
    // (hps, hrgn, prclBound, prgnrcControl, prclRect)
    ("PMGPI", "GpiQueryRegionRects", &[r(2, Bytes(RECTL)), w(3, Bytes(RGNRECT)), w(4, With(region_rects))]),
    ("PMGPI", "GpiSetAttrs", &[r(4, With(bundle))]),
    ("PMGPI", "GpiQueryDefAttrs", &[w(3, With(bundle))]),
    ("PMGPI", "GpiSetDefAttrs", &[r(3, With(bundle))]),
    ("PMGPI", "GpiCreateLogColorTable", &[r(5, Count { arg: 4, unit: LONG })]),
    ("PMGPI", "GpiQueryLogColorTable", &[w(4, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiCreatePalette", &[r(4, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiAnimatePalette", &[r(4, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiSetPaletteEntries", &[r(4, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiQueryPaletteInfo", &[w(5, Count { arg: 4, unit: LONG })]),
    // The bits themselves are taken where they are (`WHOLE`).
    ("PMGPI", "GpiCreateBitmap", &[r(1, Own { min: BMP_OLD, max: BMP2_MAX }), r(4, With(bitmap_info::<4>))]),
    ("PMGPI", "GpiQueryBitmapBits", &[w(4, With(bitmap_info::<4>))]),
    ("PMGPI", "GpiQueryBitmapInfoHeader", &[w(1, Own { min: BMP_OLD, max: BMP2_MAX })]),
    ("PMGPI", "GpiSetBitmapBits", &[r(4, With(bitmap_info::<4>))]),
    ("PMGPI", "GpiDrawBits", &[r(2, With(bitmap_info::<2>)), r(4, Count { arg: 3, unit: POINTL })]),
    // (hdc, lCode, lInCount, pbInData, plOutCount, pbOutData)
    // The data are taken where they are (`WHOLE`): raw data of any length.
    ("PMGPI", "DevEscape", &[w(4, Bytes(LONG)), w(5, With(escape_out))]),
    ("PMGPI", "DevQueryCaps", &[w(3, Count { arg: 2, unit: LONG })]),
    // (hdc, lStartForm, lForms, phciHcInfo): no more than there are.
    ("PMGPI", "DevQueryHardcopyCaps", &[w(3, CountMax { arg: 2, unit: super::pmspl::HCINFO_LEN as u32, max: HCINFOS_MAX })]),
    ("PMGPI", "GpiPartialArc", &[r(1, Bytes(POINTL))]),
    ("PMGPI", "GpiQueryCharExtra", &[w(1, Bytes(LONG))]),
    ("PMGPI", "GpiQueryCharBreakExtra", &[w(1, Bytes(LONG))]),
    ("PMGPI", "GpiFrameRegion", &[r(2, Bytes(SIZEL))]),
    // (hps, lCountp, aptlPoints, lCount, pmatlfArray)
    ("PMGPI", "GpiConvertWithMatrix", &[w(2, Count { arg: 1, unit: POINTL }), r(4, Count { arg: 3, unit: LONG })]),
    ("PMGPI", "GpiLoadPublicFonts", &[r(1, Str)]),
    ("PMGPI", "GpiUnloadPublicFonts", &[r(1, Str)]),
    ("PMGPI", "GpiQueryTextAlignment", &[w(1, Bytes(LONG)), w(2, Bytes(LONG))]),
    // Their strings; the open data is a converted structure
    // (`we_convert.rs`'s `POINTEES`).
    ("PMGPI", "DevOpenDC", &[r(2, Str)]),
    // The job properties are where the program has them (`WHOLE`): a
    // dialog writes them after the call's copies are gone.
    // One device and one data type: what the handler writes at most.
    ("PMGPI", "DevQueryDeviceNames", &[r(1, Str), w(2, Bytes(LONG)), w(3, With(names::<2, 32>)), w(4, With(names::<2, 64>)), w(5, Bytes(LONG)), w(6, With(names::<5, 16>))]),
    ("PMGPI", "DevPostDeviceModes", &[r(2, Str), r(3, Str), r(4, Str)]),

    // ── PMSHAPI ─────────────────────────────────────────────────────────
    ("PMSHAPI", "PrfQueryProfileSize", &[r(1, Strz), r(2, Strz), w(3, Bytes(LONG))]),
    ("PMSHAPI", "PrfOpenProfile", &[r(1, Strz)]),
    ("PMSHAPI", "PrfQueryProfileInt", &[r(1, Strz), r(2, Strz)]),
    // (hini, pszApp, pszKey, pszDefault, pBuffer, cchBufferMax): the
    // buffers of these three are taken where they are (`REGISTRY_WHOLE`).
    ("PMSHAPI", "PrfQueryProfileString", &[r(1, Strz), r(2, Strz), r(3, Strz)]),
    ("PMSHAPI", "PrfWriteProfileString", &[r(1, Strz), r(2, Strz), r(3, Strz)]),
    ("PMSHAPI", "PrfQueryProfileData", &[r(1, Strz), r(2, Strz), w(4, Bytes(LONG))]),
    ("PMSHAPI", "PrfWriteProfileData", &[r(1, Strz), r(2, Strz)]),
    ("PMSHAPI", "PrfQueryProgramTitles", &[w(4, Bytes(LONG))]),
    // (hwndNotify, pDetails, pszParams, Reserved, fbOptions)
    ("PMSHAPI", "WinStartApp", &[r(2, Strz), r(3, Warpines)]),
    ("PMSHAPI", "WinAddSwitchEntry", &[r(0, Bytes(SWCNTRL))]),
    ("PMSHAPI", "WinCreateSwitchEntry", &[r(1, Bytes(SWCNTRL))]),
    ("PMSHAPI", "WinChangeSwitchEntry", &[r(1, Bytes(SWCNTRL))]),
    ("PMSHAPI", "WinQuerySwitchEntry", &[w(1, Bytes(SWCNTRL))]),
    ("PMSHAPI", "WinQuerySwitchList", &[w(1, Room { arg: 2 })]),
    ("PMSHAPI", "WinQuerySessionTitle", &[w(2, Room { arg: 3 })]),
    ("PMSHAPI", "WinQueryTaskTitle", &[w(1, Room { arg: 2 })]),
    ("PMSHAPI", "WinQueryTaskSizePos", &[w(2, Bytes(SWP))]),
    // ── PMSPL ───────────────────────────────────────────────────────────
    ("PMSPL", "SplQmOpen", &[r(0, Str)]),
    // The enumerations and queries are `we_native.rs`'s: their records have
    // pointers into the program's own buffer.
    ("PMSPL", "SplQmStartDoc", &[r(1, Str)]),
    // ── PMDRAG ──────────────────────────────────────────────────────────
    // A DRAGINFO is shared memory Warpine gave (DrgAllocDraginfo), never
    // in the area, and a DRAGITEM is told by its address in one.
    // A drag's images are read as it starts, before the program runs.
    // (hwndSource, pdinfo, pdimg, cdimg, vkTerminate, pRsvd)
    ("PMDRAG", "DrgDrag", &[r(1, Warpines), r(2, UCount { arg: 3, unit: DRAGIMAGE }), r(5, Unused)]),
    // (hwndSource, pdinfo, pdimg, cdimg, pRsvd)
    // (A lazy drag shows no image: its handler never reads them.)
    ("PMDRAG", "DrgLazyDrag", &[r(1, Warpines), r(2, Unused), r(4, Unused)]),
    ("PMDRAG", "DrgAccessDraginfo", &[r(0, Warpines)]),
    ("PMDRAG", "DrgAddStrHandle", &[r(0, Str)]),
    ("PMDRAG", "DrgDeleteDraginfoStrHandles", &[r(0, Warpines)]),
    ("PMDRAG", "DrgFreeDraginfo", &[r(0, Warpines)]),
    ("PMDRAG", "DrgPushDraginfo", &[r(0, Warpines)]),
    ("PMDRAG", "DrgQueryDragitem", &[r(0, Warpines), w(2, CountMax { arg: 1, unit: 1, max: DRAGITEM })]),
    ("PMDRAG", "DrgQueryDragitemCount", &[r(0, Warpines)]),
    ("PMDRAG", "DrgQueryDragitemPtr", &[r(0, Warpines)]),
    ("PMDRAG", "DrgQueryNativeRMF", &[r(0, Warpines), w(2, Room { arg: 1 })]),
    ("PMDRAG", "DrgQueryNativeRMFLen", &[r(0, Warpines)]),
    ("PMDRAG", "DrgQueryStrName", &[w(2, Room { arg: 1 })]),
    ("PMDRAG", "DrgQueryTrueType", &[r(0, Warpines), w(2, Room { arg: 1 })]),
    ("PMDRAG", "DrgQueryTrueTypeLen", &[r(0, Warpines)]),
    ("PMDRAG", "DrgSetDragPointer", &[r(0, Warpines)]),
    // (pdinfo, pdimg, cdimg, pRsvd)
    ("PMDRAG", "DrgSetDragImage", &[r(0, Warpines), r(1, Count { arg: 2, unit: DRAGIMAGE }), r(3, Warpines)]),
    ("PMDRAG", "DrgSetDragitem", &[r(0, Warpines), r(1, CountMax { arg: 2, unit: 1, max: DRAGITEM })]),
    ("PMDRAG", "DrgVerifyNativeRMF", &[r(0, Warpines), r(1, Str)]),
    ("PMDRAG", "DrgVerifyRMF", &[r(0, Warpines), r(1, Str), r(2, Str)]),
    ("PMDRAG", "DrgVerifyTrueType", &[r(0, Warpines), r(1, Str)]),
    ("PMDRAG", "DrgVerifyType", &[r(0, Warpines), r(1, Str)]),
    // (pditem, pszType, cbMatch, pszMatch)
    ("PMDRAG", "DrgVerifyTypeSet", &[r(0, Warpines), r(1, Str), w(3, Room { arg: 2 })]),
    ("PMDRAG", "DrgAcceptDroppedFiles", &[r(1, Str), r(2, Str)]),
    ("PMDRAG", "DrgLazyDrop", &[r(2, Bytes(POINTL))]),
    ("PMDRAG", "DrgQueryDraginfoPtr", &[r(0, Warpines)]),
    // An item of a DRAGINFO, told by its address there.
    ("PMDRAG", "DrgQueryDraginfoPtrFromDragitem", &[r(0, Warpines)]),
    ("PMDRAG", "DrgReallocDraginfo", &[r(0, Warpines)]),
    // ── PMWP ────────────────────────────────────────────────────────────
    ("PMWP", "WinRegisterObjectClass", &[r(0, Str), r(1, Str)]),
    ("PMWP", "WinDeregisterObjectClass", &[r(0, Str)]),
    ("PMWP", "WinStoreWindowPos", &[r(0, Str), r(1, Str)]),
    ("PMWP", "WinRestoreWindowPos", &[r(0, Str), r(1, Str)]),
    ("PMWP", "WinLoadFileIcon", &[r(0, Str)]),
    ("PMWP", "WinSetFileIcon", &[r(0, Str)]),
    ("PMWP", "WinReplaceObjectClass", &[r(0, Str), r(1, Str)]),
    ("PMWP", "WinSetObjectData", &[r(1, Str)]),
    ("PMWP", "WinQueryObject", &[r(0, Str)]),
    ("PMWP", "WinQueryObjectPath", &[w(1, Room { arg: 2 })]),
    ("PMWP", "WinCreateObject", &[r(0, Str), r(1, Str), r(2, Str), r(3, Str)]),
    // WARPINE's own calls (round twenty-six); a string is `Strz` where
    // its handler fails one without its NUL (`guest_cstr`). The bus calls take their
    // pointers as stand-ins instead (`we_exec::aliased`).
    ("WARPINE", "WrpQueryRuntimeBlock", &[w(0, Bytes(PLACE))]),
    // Unwind tables and code are a module's, which Warpine loaded: an
    // address in the reservation area is in no module.
    ("WARPINE", "WrpRegisterUnwindTables", &[r(0, Warpines)]),
    ("WARPINE", "WrpDeregisterUnwindTables", &[r(0, Warpines)]),
    ("WARPINE", "WrpQueryUnwindTables", &[r(0, Warpines), w(1, Bytes(PLACE))]),
    ("WARPINE", "WrpLoadIcon", &[r(0, Strz)]),
    ("WARPINE", "WrpLoadPackageIcon", &[r(0, Strz)]),
    ("WARPINE", "WrpLoadModuleIcon", &[r(0, Str)]),
    ("WARPINE", "WrpQueryPackage", &[r(0, Strz), w(1, Own { min: 4, max: WRPPACKAGE })]),
    ("WARPINE", "WrpQueryPackageSigner", &[r(0, Strz), w(1, Room { arg: 2 })]),
    ("WARPINE", "WrpQueryPackageGrants", &[r(0, Strz), w(1, Room { arg: 2 })]),
    ("WARPINE", "WrpClearEngineData", &[r(0, Strz)]),
    ("WARPINE", "WrpQueryEngineLanguages", &[r(0, Strz), w(1, Room { arg: 2 })]),
    ("WARPINE", "WrpSetSessionLocale", &[r(0, Strz)]),
    ("WARPINE", "WrpQueryLocale", &[w(1, Room { arg: 2 })]),
    ("WARPINE", "WrpQueryLocaleInfo", &[r(0, Strz), w(2, Room { arg: 3 })]),
    ("WARPINE", "WrpQueryLanguages", &[r(0, Strz), w(1, Room { arg: 2 })]),
    ("WARPINE", "WrpTime64", &[w(0, Bytes(LONGLONG))]),
    ("WARPINE", "WrpGetDateTime64", &[w(0, Bytes(DATETIME)), w(1, Bytes(LONGLONG))]),
    ("WARPINE", "WrpLocalTime64", &[r(0, Bytes(LONGLONG)), w(1, Bytes(DATETIME))]),
    ("WARPINE", "WrpMakeTime64", &[r(0, Bytes(DATETIME)), w(1, Bytes(LONGLONG))]),
    ("WARPINE", "WrpQueryVersion", &[w(0, Own { min: 4, max: WRPVERSION })]),
    ("WARPINE", "WrpGrantFile", &[r(0, Str), r(1, Str)]),
    ("WARPINE", "WrpSetTaskbarButtonRect", &[r(1, Bytes(RECTL))]),
    ("WARPINE", "WrpWpsReserveHandle", &[r(0, Strz), w(1, Bytes(LONG))]),
    ("WARPINE", "WrpQueryPipeClient", &[w(1, Room { arg: 2 })]),
    ("WARPINE", "WrpIoOpenQueue", &[w(0, Bytes(LONG))]),
];

/// The registry's calls whose handlers take a pointer where it is
/// (`we_exec::pointer`), as `WHOLE`'s: a place written after the call
/// returned (the unwinder's, by the run loop), a buffer written with
/// pointers into itself (the program list's queries), a profile's data
/// and lists of names (round forty-two).
pub(crate) const REGISTRY_WHOLE: &[(&str, &str, u16)] = &[
    ("WARPINE", "WrpQueryCallbackCaller", 0b110),
    ("PMSHAPI", "PrfQueryDefinition", 0b100),
    ("PMSHAPI", "PrfQueryProgramTitles", 0b100),
    ("PMSHAPI", "PrfQueryProfileString", 0b1_0000),
    ("PMSHAPI", "PrfQueryProfileData", 0b1000),
    ("PMSHAPI", "PrfWriteProfileData", 0b1000),
];

/// The pointers of `module`'s registry call `name` its handler takes
/// where they are.
pub(crate) fn registry_whole(module: &str, name: &str) -> u16 {
    REGISTRY_WHOLE.iter().find(|c| c.0 == module && c.1 == name).map_or(0, |c| c.2)
}

/// PMGPI's pointers its handlers take where they are, as PMWIN's of
/// `we_pm.rs`'s `PM_WHOLE` (`we_exec::pointer`): a bitmap's bits and a
/// metafile's (round thirty-six), which may be longer than a copy may be,
/// and job properties a dialog fills (ADR-0238).
pub(crate) const WHOLE: &[(&str, u16)] = &[
    ("GpiCreateBitmap", 0b01000),
    ("GpiQueryMetaFileBits", 0b01000),
    ("GpiSetMetaFileBits", 0b01000),
    ("GpiQueryBitmapBits", 0b01000),
    ("GpiSetBitmapBits", 0b01000),
    ("GpiDrawBits", 0b00010),
    ("DevPostDeviceModes", 0b00010),
    ("DevEscape", 0b01000),
];

/// The pointers of `module`'s call `name` this table sizes.
pub(crate) fn sized(module: &str, name: &str) -> &'static [Sized] {
    if !MODULES.contains(&module) { return &[]; }
    SIZED.iter().find(|c| c.0 == module && c.1 == name).map_or(&[], |c| c.2)
}

/// The pointer arguments of `call` that reach memory anywhere through
/// this table: copied by their lengths, or taken whole.
pub(crate) fn covered(call: &WeCall) -> u16 {
    let copied = sized(call.module, call.name).iter().fold(0u16, |m, s| m | (1 << s.arg));
    let whole = if call.module == "PMGPI" { WHOLE.iter().find(|c| c.0 == call.name).map_or(0, |c| c.1) } else { registry_whole(call.module, call.name) };
    copied | whole
}

impl super::Loader {
    /// The span of `s` for a call with the arguments `raw`; `None` for
    /// memory the handler is to get as none.
    pub(crate) fn we_sized_span(&self, s: &Sized, raw: &[u64]) -> Option<Span> {
        let arg = |k: usize| raw.get(k).copied();
        let len = match s.extent {
            Bytes(len) => len,
            Str => return Some(Span::Str),
            Strz => self.whole_string_len(GuestPtr::wide(arg(s.arg)?))?,
            Count { arg: k, unit } => long(raw, k)?.checked_mul(unit)?,
            UCount { arg: k, unit } => (*raw.get(k)? as u32).checked_mul(unit)?,
            Room { arg: k } => (*raw.get(k)? as u32).min(THROUGH_LOW_MAX),
            CountMax { arg: k, unit, max } => long(raw, k)?.checked_mul(unit)?.min(max),
            Own { min, max } => self.read_at::<u32>(GuestPtr::wide(arg(s.arg)?))?.clamp(min, max),
            With(f) => f(self, raw)?,
            Warpines | Unused => return None,
        };
        Some(Span::Bytes { len, written: s.written })
    }

    /// The arguments `raw` with the rooms of the pointers `sized` lists as
    /// their copies are long ([`Extent::Room`]), for the handler.
    pub(crate) fn we_told_rooms<'a>(&self, sized: impl Iterator<Item = &'a Sized>, raw: &mut [u64]) {
        for s in sized {
            if let Room { arg } = s.extent && let Some(cb) = raw.get_mut(arg) {
                *cb = u64::from((*cb as u32).min(THROUGH_LOW_MAX));
            }
        }
    }

    /// The length with its NUL of the string at `p`, when it ends within
    /// [`STRZ_MAX`] bytes of readable memory.
    pub(crate) fn whole_string_len(&self, p: GuestPtr) -> Option<u32> {
        const PAGE: u64 = 4096;
        let GuestPtr::Wide(start) = p else { return None };
        let mut at = start;
        while at - start < u64::from(STRZ_MAX) {
            // To the page's end: the next page may be no memory.
            let n = (PAGE - at % PAGE).min(u64::from(STRZ_MAX) - (at - start));
            let bytes = self.read_bytes_at(GuestPtr::wide(at), n as usize)?;
            if let Some(nul) = bytes.iter().position(|&b| b == 0) {
                return u32::try_from(at - start + nul as u64 + 1).ok();
            }
            at = at.checked_add(n)?;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::we_calls::WE_CALLS;

    /// The pointers of these modules' calls no length is written for
    /// yet, with why (ADR-0213 stage 5c's addendum).
    pub(crate) const LEFT: &[(&str, u16)] = &[];

    /// Every entry names a row, once, its arguments pointers of that
    /// row, each once; and every pointer of a covered module's row has a
    /// length, is taken whole, or is listed as left.
    #[test]
    fn every_pointer_has_one_length() {
        for (i, (module, name, all)) in SIZED.iter().enumerate() {
            assert!(SIZED[..i].iter().all(|c| (c.0, c.1) != (*module, *name)), "{name} twice");
            let row = WE_CALLS.iter().find(|c| c.module == *module && c.name == *name).unwrap_or_else(|| panic!("{name} is no row"));
            assert!(MODULES.contains(module), "{name}: {module} is not looked up");
            assert!(super::super::we_native::find(module, name).is_none(), "{name}: a native call takes its pointers itself");
            assert!(!super::super::we_exec::aliased(module, name), "{name}: its pointers are stand-ins");
            let mut seen = 0u16;
            for s in *all {
                assert!(s.arg < usize::from(row.args), "{name}: argument {}", s.arg);
                assert!(row.pointers & (1 << s.arg) != 0, "{name}: argument {} is no pointer", s.arg);
                assert_eq!(seen & (1 << s.arg), 0, "{name}: argument {} twice", s.arg);
                seen |= 1 << s.arg;
                match s.extent {
                    Count { arg, .. } | CountMax { arg, .. } | UCount { arg, .. } | Room { arg } => assert!(arg < usize::from(row.args) && row.pointers & (1 << arg) == 0, "{name}"),
                    Own { min, max } => assert!(min <= max, "{name}"),
                    _ => {}
                }
            }
        }
        for (module, name, mask) in REGISTRY_WHOLE {
            let row = WE_CALLS.iter().find(|c| c.module == *module && c.name == *name).unwrap_or_else(|| panic!("{name} is no row"));
            // A structure the handler reads at the program's width is a
            // NULL-only pointer of the generated row.
            assert!(mask & !(row.pointers | row.null_only) == 0 && *mask != 0, "{name}");
            assert!(MODULES.contains(module) && sized(module, name).iter().all(|s| mask & (1 << s.arg) == 0), "{name}: copied and whole");
            assert!((0..16).filter(|k| mask & (1 << k) != 0).all(|k| k < super::super::we_args::REGISTER_ARGS), "{name}: a register's argument");
        }
        for (name, mask) in WHOLE {
            let row = WE_CALLS.iter().find(|c| c.module == "PMGPI" && c.name == *name).unwrap_or_else(|| panic!("{name} is no row"));
            assert!(mask & !row.pointers == 0, "{name}");
            assert_eq!(sized("PMGPI", name).iter().fold(0u16, |m, s| m | (1 << s.arg)) & mask, 0, "{name}: copied and whole");
        }
        let mut wrong = Vec::new();
        let native = |c: &WeCall| super::super::we_native::find(c.module, c.name).is_some();
        let aliased = |c: &WeCall| super::super::we_exec::aliased(c.module, c.name);
        // The memory calls take every pointer whole (`we_wide_memory_call`).
        let memory = |c: &WeCall| super::super::we_exec::route(c.ordinal) == super::super::we_exec::Route::Memory;
        for row in WE_CALLS.iter().filter(|c| MODULES.contains(&c.module) && !native(c) && !aliased(c) && !memory(c)) {
            let left = LEFT.iter().find(|c| c.0 == row.name).map_or(0, |c| c.1);
            assert_eq!(covered(row) & left, 0, "{}: left and covered", row.name);
            if (covered(row) | left) & row.pointers != row.pointers { wrong.push(format!("(\"{}\", {:#b}),", row.name, row.pointers & !covered(row))); }
        }
        assert!(wrong.is_empty(), "pointers neither sized nor left:\n{}", wrong.join("\n"));
    }


    /// Lengths come from the arguments and the program's memory: a count
    /// stops at the handler's own bound, and a string without its NUL is
    /// no memory, never a part of it.
    #[test]
    fn lengths_come_from_arguments_and_memory() {
        use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let len = |s: Sized, raw: &[u64]| match l.we_sized_span(&s, raw) { Some(Span::Bytes { len, .. }) => Some(len), _ => None };
        assert_eq!(len(w(1, Count { arg: 0, unit: POINTL }), &[3, at]), Some(24));
        assert_eq!(len(w(1, Count { arg: 0, unit: POINTL }), &[0xFFFF_FFFF, at]), Some(0), "a negative count");
        assert_eq!(len(w(1, Count { arg: 0, unit: POINTL }), &[0x4000_0000, at]), None, "past 32 bits");
        assert_eq!(len(w(1, CountMax { arg: 0, unit: 1, max: FONTMETRICS }), &[4096, at]), Some(FONTMETRICS));
        // Room for an answer: as much as a copy holds, the handler told
        // so; no other argument changes.
        let title = w(1, Room { arg: 2 });
        for (cb, told) in [(16u64, 16u64), (0, 0), (0x20_0000, 0x10_0000), (0xFFFF_FFFF, 0x10_0000)] {
            let mut raw = [0x20_0000, at, cb];
            assert_eq!(len(title, &raw), Some(told as u32));
            l.we_told_rooms([title, r(0, Str)].iter(), &mut raw);
            assert_eq!(raw, [0x20_0000, at, told]);
        }
        // A string across the pages' end, and one that runs out of memory.
        l.write_bytes_at(GuestPtr::wide(at + 0xFFC), b"across\0").expect("the area");
        assert_eq!(len(r(0, Strz), &[at + 0xFFC]), Some(7));
        l.write_bytes_at(GuestPtr::wide(at + 0x1000), &[b'x'; 0x1000]).expect("the area");
        assert_eq!(len(r(0, Strz), &[at + 0x1800]), None, "no NUL before the memory ends");
        assert!(l.we_sized_span(&r(0, Warpines), &[at]).is_none());
        // A header's own length, between its bounds.
        l.write_bytes_at(GuestPtr::wide(at), &12u32.to_le_bytes()).expect("the area");
        assert_eq!(len(w(0, Own { min: BMP_OLD, max: BMP2_MAX }), &[at]), Some(12));
        l.write_bytes_at(GuestPtr::wide(at), &4096u32.to_le_bytes()).expect("the area");
        assert_eq!(len(w(0, Own { min: BMP_OLD, max: BMP2_MAX }), &[at]), Some(BMP2_MAX));
    }
}
