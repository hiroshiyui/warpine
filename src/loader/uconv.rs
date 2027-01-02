// SPDX-License-Identifier: GPL-3.0-or-later
//
// UCONV.DLL — Unicode conversion API (OS/2 ULS subset).
//
// Implements the core UniXxx APIs used by OS/2 applications to convert between
// codepage-encoded byte strings and UCS-2 (UTF-16LE) Unicode (UniChar = USHORT).
//
// # Handle semantics
// `UniCreateUconvObject` parses a UCS-2 codepage name (e.g. L"IBM-850"),
// allocates a UCONV_OBJECT handle, and records the codepage in `UconvManager`.
// `UniUconvToUcs`/`UniUconvFromUcs` look up the codepage by handle and delegate
// to `codepage::cp_decode`/`cp_encode`.
//
// # Return codes (<ulserrno.h>: ULS_API_ERROR_BASE 0x20400 plus an index)
//   ULS_SUCCESS          0
//   ULS_ILLEGALSEQUENCE  0x20402 — a sequence the codepage cannot hold
//   ULS_INVALID          0x2040E — null or invalid argument, unknown codepage name
//   ULS_BADOBJECT        0x2040F — invalid UconvObject
//   ULS_BUFFERFULL       0x20412 — output buffer too small
//   ULS_BADATTR          0x20415 — UniSetUconvObject's attributes refused

use std::collections::HashMap;
use tracing::debug;
use super::codepage::{cp_decode_strict, cp_encode, cp_encode_counted};
use super::guest_ptr::GuestPtr;
use super::MutexExt;

// ── Return codes ──────────────────────────────────────────────────────────────

pub const ULS_SUCCESS:      u32 = 0;
const ULS_API_ERROR_BASE:   u32 = 0x0002_0400;
pub const ULS_ILLEGALSEQUENCE: u32 = ULS_API_ERROR_BASE | 2;
pub const ULS_NOMEMORY:     u32 = ULS_API_ERROR_BASE | 13;
pub const ULS_INVALID:      u32 = ULS_API_ERROR_BASE | 14;
pub const ULS_BADOBJECT:    u32 = ULS_API_ERROR_BASE | 15;
pub const ULS_BUFFERFULL:   u32 = ULS_API_ERROR_BASE | 18;
pub const ULS_BADATTR:      u32 = ULS_API_ERROR_BASE | 21;

/// Internal sentinel: conversion object created for UTF-8 (no OS/2 codepage number).
const CP_UTF8: u32 = 0xFFFF_FFFE;
/// The most input bytes one `UniUconvToUcs` / `UniUconvFromUcs` call takes
/// (the editor's largest file, 4 MB, and then some).
const MAX_CONVERSION: u32 = 16 * 1024 * 1024;
/// UTF-8's OS/2 codepage number, as a process codepage.
const CP_UTF8_NUMBER: u32 = 1208;

// ── Streaming conversion ─────────────────────────────────────────────────────

/// The longest byte sequence that makes one character in any codepage
/// Warpine converts (UTF-8's four bytes; DBCS codepages take two).
const MAX_CHAR_BYTES: usize = 4;

/// `bytes` decoded strictly from codepage `cp` (or UTF-8): `None` for a
/// sequence the codepage does not have, or one cut short.
fn decode_strict(bytes: &[u8], cp: u32) -> Option<String> {
    if cp == CP_UTF8 { std::str::from_utf8(bytes).ok().map(str::to_owned) } else { cp_decode_strict(bytes, cp) }
}

/// The first character of `bytes` in codepage `cp`: its length in bytes and
/// its text; `None` when no sequence of up to [`MAX_CHAR_BYTES`] makes one.
fn first_char(bytes: &[u8], cp: u32) -> Option<(usize, String)> {
    (1..=bytes.len().min(MAX_CHAR_BYTES))
        .find_map(|len| decode_strict(&bytes[..len], cp).filter(|t| !t.is_empty()).map(|t| (len, t)))
}

/// Whether `rest`, no character of codepage `cp`, is the beginning of one.
fn is_cut_short(rest: &[u8], cp: u32) -> bool {
    if cp == CP_UTF8 { std::str::from_utf8(rest).is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none()) }
    else { matches!(rest, [lead] if super::locale::is_dbcs_lead_byte(*lead, cp)) }
}

/// `UniUconvToUcs`'s conversion of `bytes` from codepage `cp` into at most
/// `out_left` UniChars, as the UCONV interface streams it: the bytes it
/// took, the UniChars it made, and `ULS_SUCCESS` when it took them all,
/// else `ULS_ILLEGALSEQUENCE` at a sequence the codepage does not have (or
/// one cut short at the end) or `ULS_BUFFERFULL` at a character that does
/// not fit; what came before is converted.
fn to_ucs_part(bytes: &[u8], cp: u32, out_left: usize) -> (usize, Vec<u16>, u32) {
    // All of it at once, as it usually is.
    if let Some(text) = decode_strict(bytes, cp) {
        let units: Vec<u16> = text.encode_utf16().collect();
        if units.len() <= out_left { return (bytes.len(), units, ULS_SUCCESS); }
    }
    // Else a character at a time, up to where it stops.
    let (mut at, mut units) = (0, Vec::new());
    while at < bytes.len() {
        let Some((len, text)) = first_char(&bytes[at..], cp) else { return (at, units, ULS_ILLEGALSEQUENCE) };
        let before = units.len();
        units.extend(text.encode_utf16());
        if units.len() > out_left {
            units.truncate(before);
            return (at, units, ULS_BUFFERFULL);
        }
        at += len;
    }
    (at, units, ULS_SUCCESS)
}

/// `UniUconvFromUcs`'s conversion of the UniChars `wchars` into at most
/// `out_left` bytes of codepage `cp`, as [`to_ucs_part`] streams: the
/// UniChars it took, the bytes it made, the characters the codepage lacks
/// (each its substitution byte) and the return code; a lone surrogate is
/// `ULS_ILLEGALSEQUENCE`.
fn from_ucs_part(wchars: &[u16], cp: u32, out_left: usize) -> (usize, Vec<u8>, usize, u32) {
    let encode = |text: String| if cp == CP_UTF8 { (text.into_bytes(), 0) } else { cp_encode_counted(&text, cp) };
    if let Ok(text) = String::from_utf16(wchars) {
        let (bytes, subs) = encode(text);
        if bytes.len() <= out_left { return (wchars.len(), bytes, subs, ULS_SUCCESS); }
    }
    let (mut at, mut out, mut subs) = (0, Vec::new(), 0);
    for c in char::decode_utf16(wchars.iter().copied()) {
        let Ok(c) = c else { return (at, out, subs, ULS_ILLEGALSEQUENCE) };
        let (bytes, n) = encode(c.to_string());
        if out.len() + bytes.len() > out_left { return (at, out, subs, ULS_BUFFERFULL); }
        out.extend_from_slice(&bytes);
        subs += n;
        at += c.len_utf16();
    }
    (at, out, subs, ULS_SUCCESS)
}

/// How many of `in_left` input bytes one `UniUconvToUcs` call reads and
/// decodes for `out_left` UniChars of room (review of c390ac8f: reading
/// all of the input on every call made streaming through a small buffer
/// quadratic). No character takes more than [`MAX_CHAR_BYTES`] bytes per
/// UniChar it makes, so the output is full before the conversion reaches
/// the window's last character: the window never ends a call early, nor
/// cuts a sequence it would then call illegal.
fn to_ucs_window(in_left: u32, out_left: u32) -> u32 {
    const CHAR: u32 = MAX_CHAR_BYTES as u32;
    in_left.min(out_left.saturating_mul(CHAR).saturating_add(CHAR))
}

/// The most UniChars one character takes (a surrogate pair).
const MAX_CHAR_UNITS: u32 = 2;

/// How many of `in_left` UniChars one `UniUconvFromUcs` call reads for
/// `out_left` bytes of room, as [`to_ucs_window`]: every character makes
/// at least one byte (its substitution byte if the codepage lacks it) from
/// at most [`MAX_CHAR_UNITS`] UniChars, and one more character's worth
/// tells whether the next one fits.
fn from_ucs_window(in_left: u32, out_left: u32) -> u32 {
    in_left.min(out_left.saturating_add(1).saturating_mul(MAX_CHAR_UNITS))
}

// ── UconvManager ─────────────────────────────────────────────────────────────

/// The attributes `UniSetUconvObject` may change (`uconv_attribute_t`);
/// Warpine records them for `UniQueryUconvObject`, its conversions do not
/// act on them yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UconvAttrs {
    pub options: u8,
    pub state: u8,
    /// `conv_endian_t`: source, target.
    pub endian: (u16, u16),
    pub displaymask: u32,
    pub converttype: u32,
    pub subchar: Vec<u8>,
    pub subuni: Vec<u16>,
}

/// `UCONV_OPTION_SUBSTITUTE_FROM_UNICODE`: the default substitution.
const UCONV_OPTION_SUBSTITUTE_FROM_UNICODE: u8 = 1;
/// `DSPMASK_DATA`: every control character is data.
const DSPMASK_DATA: u32 = 0xFFFF_FFFF;
/// The byte `cp_encode` puts for a character the codepage lacks, and the
/// Unicode replacement character.
const DEFAULT_SUBCHAR: u8 = b'?';
const DEFAULT_SUBUNI: u16 = 0xFFFD;

impl Default for UconvAttrs {
    fn default() -> Self {
        UconvAttrs {
            options: UCONV_OPTION_SUBSTITUTE_FROM_UNICODE, state: 0, endian: (0, 0),
            displaymask: DSPMASK_DATA, converttype: 0,
            subchar: vec![DEFAULT_SUBCHAR], subuni: vec![DEFAULT_SUBUNI],
        }
    }
}

/// Tracks live UCONV_OBJECT handles → codepage mappings.
pub struct UconvManager {
    objects: HashMap<u32, u32>, // UCONV_OBJECT handle → codepage (CP_UTF8 for UTF-8)
    attrs: HashMap<u32, UconvAttrs>,
    next_handle: u32,
}

impl Default for UconvManager {
    fn default() -> Self { Self::new() }
}

/// Most conversion objects a process holds at once (Warpine's own bound,
/// unverified; code review 2026-12-06: they were never limited).
pub const MAX_UCONV_OBJECTS: usize = 4096;
/// The first handle, and the bit every handle has.
const FIRST_UCONV_HANDLE: u32 = 0x8001;

impl UconvManager {
    pub fn new() -> Self {
        Self { objects: HashMap::new(), attrs: HashMap::new(), next_handle: FIRST_UCONV_HANDLE }
    }

    /// Allocate a new handle for `cp` and return it; `None` when the
    /// process holds [`MAX_UCONV_OBJECTS`]. A handle in use is never handed
    /// out again, after the numbers wrap too.
    pub fn create(&mut self, cp: u32) -> Option<u32> {
        if self.objects.len() >= MAX_UCONV_OBJECTS { return None; }
        while self.objects.contains_key(&self.next_handle) {
            self.next_handle = self.next_handle.wrapping_add(1) | 0x8000;
        }
        let h = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1) | 0x8000;
        self.objects.insert(h, cp);
        self.attrs.insert(h, UconvAttrs::default());
        Some(h)
    }

    /// Look up the codepage for a handle.  Returns `None` for invalid handles.
    pub fn lookup(&self, h: u32) -> Option<u32> {
        self.objects.get(&h).copied()
    }

    /// Free a handle.  Returns `true` if found and removed.
    pub fn free(&mut self, h: u32) -> bool {
        self.attrs.remove(&h);
        self.objects.remove(&h).is_some()
    }

    /// The attributes of a handle.
    pub fn attrs(&self, h: u32) -> Option<&UconvAttrs> {
        self.attrs.get(&h)
    }

    /// Replace the attributes of a handle; false for an unknown one.
    pub fn set_attrs(&mut self, h: u32, a: UconvAttrs) -> bool {
        self.attrs.get_mut(&h).map(|slot| *slot = a).is_some()
    }
}

// ── API implementations ───────────────────────────────────────────────────────

/// A conversion's places at its caller's width (ADR-0213 stage 3b): the
/// input's and the output's pointers, what is left of each, and the
/// substitution count (null for none). A 32-bit program's pointers and
/// `size_t`s are four bytes and its data below 4 GB; a WE program's are
/// eight, its data wherever it has it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Conversion {
    pub pp_in: GuestPtr,
    pub p_in_left: GuestPtr,
    pub pp_out: GuestPtr,
    pub p_out_left: GuestPtr,
    pub p_subs: GuestPtr,
}

impl Conversion {
    fn narrow(p: [u32; 5]) -> Self {
        let [pp_in, p_in_left, pp_out, p_out_left, p_subs] = p.map(GuestPtr::narrow);
        Conversion { pp_in, p_in_left, pp_out, p_out_left, p_subs }
    }

    /// A WE program's places, as it passed them.
    pub(crate) fn wide(p: [u64; 5]) -> Self {
        let [pp_in, p_in_left, pp_out, p_out_left, p_subs] = p.map(GuestPtr::wide);
        Conversion { pp_in, p_in_left, pp_out, p_out_left, p_subs }
    }

    fn is_wide(&self) -> bool {
        matches!(self.pp_in, GuestPtr::Wide(_))
    }

    /// The size of a pointer or a `size_t` in a place.
    fn word(&self) -> usize {
        if self.is_wide() { 8 } else { 4 }
    }

    /// The data at address `v` read from a place.
    fn data(&self, v: u64) -> GuestPtr {
        // A 32-bit program's address came from a 4-byte place.
        if self.is_wide() { GuestPtr::wide(v) } else { GuestPtr::narrow(v as u32) }
    }
}

/// A pointer's address, to write into its place.
fn address(p: GuestPtr) -> u64 {
    match p {
        GuestPtr::Narrow(a) => u64::from(a),
        GuestPtr::Wide(va) => va,
    }
}

impl super::Loader {
    // ── UniCreateUconvObject (ordinal 1) ──────────────────────────────────────
    //
    //   APIRET UniCreateUconvObject(UniChar *ucsName, UCONV_OBJECT *puobj)
    //
    //   args[0] = ucsName  — ptr to UCS-2 (null-terminated) codepage name,
    //                        e.g. L"IBM-850" or L"UTF-8"
    //   args[1] = puobj    — ptr to UCONV_OBJECT (u32) to receive the handle

    pub fn uni_create_uconv_object(&self, ucs_name_ptr: u32, p_uobj: u32) -> u32 {
        if ucs_name_ptr == 0 || p_uobj == 0 { return ULS_INVALID; }
        // A name that cannot be read is no empty name (round twenty: it
        // made an object of the process codepage).
        if self.guest_read::<u16>(ucs_name_ptr).is_none() { return ULS_INVALID; }

        let name = self.read_guest_ucs2(ucs_name_ptr);
        debug!("UniCreateUconvObject name={:?}", name);

        // An empty name is the process codepage (IBM's ULS reference:
        // "a null string" for UniCreateUconvObject's code_set).
        let name = if name.trim().is_empty() {
            match self.process_codepage() {
                CP_UTF8_NUMBER => "UTF-8".to_string(),
                cp => format!("IBM-{cp}"),
            }
        } else { name };
        let cp = match parse_uconv_name(&name) {
            Some(cp) => cp,
            None => {
                debug!("  unrecognised name {:?}", name);
                return ULS_INVALID;
            }
        };

        if !self.guest_output_ok(p_uobj, 4) { return ULS_INVALID; }
        let Some(handle) = self.shared.uconv_mgr.lock_or_recover().create(cp) else { return ULS_NOMEMORY };
        if self.guest_write::<u32>(p_uobj, handle).is_none() {
            self.shared.uconv_mgr.lock_or_recover().free(handle);
            return ULS_INVALID;
        }
        debug!("  handle=0x{:X} cp={}", handle, cp);
        ULS_SUCCESS
    }

    // ── UniFreeUconvObject (ordinal 4) ────────────────────────────────────────
    //
    //   APIRET UniFreeUconvObject(UCONV_OBJECT uobj)
    //
    //   args[0] = uobj — handle returned by UniCreateUconvObject

    pub fn uni_free_uconv_object(&self, uobj: u32) -> u32 {
        let ok = self.shared.uconv_mgr.lock_or_recover().free(uobj);
        if ok { ULS_SUCCESS } else { ULS_BADOBJECT }
    }

    // ── UniUconvToUcs (ordinal 2) ─────────────────────────────────────────────
    //
    //   APIRET UniUconvToUcs(
    //       UCONV_OBJECT  uobj,
    //       void        **ppInBuf,       ← updated in place
    //       size_t       *pInBytesLeft,  ← updated in place
    //       UniChar     **ppOutBuf,      ← updated in place
    //       size_t       *pOutCharsLeft, ← updated in place
    //       size_t       *pNumSubs       ← updated in place (may be null)
    //   )
    //
    //   args[0] = uobj
    //   args[1] = ppInBuf       (ptr to ptr to input bytes)
    //   args[2] = pInBytesLeft  (ptr to u32 byte count)
    //   args[3] = ppOutBuf      (ptr to ptr to UCS-2 output)
    //   args[4] = pOutCharsLeft (ptr to u32 UniChar count)
    //   args[5] = pNumSubs      (ptr to u32, may be null)

    /// Whether a conversion's in / out pointers and counts, and its
    /// substitution count when given, can all be written: checked before
    /// any output is written (ADR-0193 rule 6).
    fn conversion_outputs_ok(&self, c: &Conversion) -> bool {
        let word = c.word();
        [c.pp_in, c.p_in_left, c.pp_out, c.p_out_left].iter().all(|&p| self.output_ok_at(p, word))
            && (c.p_subs.is_null() || self.output_ok_at(c.p_subs, word))
    }

    /// A pointer or a `size_t` in a conversion's place.
    fn conversion_word(&self, place: GuestPtr) -> Option<u64> {
        match place {
            GuestPtr::Narrow(_) => self.read_at::<u32>(place).map(u64::from),
            GuestPtr::Wide(_) => self.read_at::<u64>(place),
        }
    }

    #[must_use = "a failed write must fail the call"]
    fn set_conversion_word(&self, place: GuestPtr, v: u64) -> Option<()> {
        match place {
            // A 32-bit program's values came from 4-byte places.
            GuestPtr::Narrow(_) => self.write_at::<u32>(place, v as u32),
            GuestPtr::Wide(_) => self.write_at::<u64>(place, v),
        }
    }

    /// A conversion's input, `len` bytes of the program's.
    fn conversion_input(&self, at: GuestPtr, len: usize) -> Option<Vec<u8>> {
        match at {
            GuestPtr::Narrow(a) => self.guest_read_buffer(a, len),
            wide => self.read_bytes_at(wide, len),
        }
    }

    /// What a conversion reads of its places: the input's and the
    /// output's addresses and what is left of each. `None`: a place that
    /// cannot be read or written.
    fn conversion_state(&self, c: &Conversion) -> Option<[u64; 4]> {
        let state = [self.conversion_word(c.pp_in)?, self.conversion_word(c.p_in_left)?,
                     self.conversion_word(c.pp_out)?, self.conversion_word(c.p_out_left)?];
        self.conversion_outputs_ok(c).then_some(state)
    }

    /// A conversion's places after it took `consumed` bytes of input and
    /// made `produced` bytes in `units` of output, `in_units` of input
    /// (the counts count UniChars on the UCS side); pointers advance
    /// without wrapping (code review 2026-12-04). The output is written
    /// in one write, which must succeed before anything is reported
    /// consumed.
    #[allow(clippy::too_many_arguments)]
    fn conversion_done(&self, c: &Conversion, state: [u64; 4], consumed: u64, in_unit: u64, out: &[u8], out_unit: u64, subs: u64) -> bool {
        let [in_ptr, in_left, out_ptr, out_left] = state;
        let produced = out.len() as u64;
        let (Some(in_end), Some(out_end)) = (c.data(in_ptr).checked_add(consumed), c.data(out_ptr).checked_add(produced)) else { return false };
        if !out.is_empty() && self.write_bytes_at(c.data(out_ptr), out).is_none() { return false; }
        self.set_conversion_word(c.pp_in, address(in_end)).is_some()
            && self.set_conversion_word(c.p_in_left, in_left - consumed / in_unit).is_some()
            && self.set_conversion_word(c.pp_out, address(out_end)).is_some()
            && self.set_conversion_word(c.p_out_left, out_left - produced / out_unit).is_some()
            && (c.p_subs.is_null() || self.set_conversion_word(c.p_subs, subs).is_some())
    }

    pub fn uni_uconv_to_ucs(&self, uobj: u32, pp_in: u32, p_in_left: u32, pp_out: u32, p_out_left: u32, p_subs: u32) -> u32 {
        self.uni_uconv_to_ucs_at(uobj, Conversion::narrow([pp_in, p_in_left, pp_out, p_out_left, p_subs]))
    }

    /// UniUconvToUcs with its places at the caller's width.
    pub(crate) fn uni_uconv_to_ucs_at(&self, uobj: u32, c: Conversion) -> u32 {
        let cp = match self.shared.uconv_mgr.lock_or_recover().lookup(uobj) {
            Some(cp) => cp,
            None => return ULS_BADOBJECT,
        };
        let Some(state) = self.conversion_state(&c) else { return ULS_INVALID };
        let [in_ptr, in_left, out_ptr, out_left] = state;
        debug!("UniUconvToUcs uobj=0x{:X} cp={} in=0x{:X} inLeft={} out=0x{:X} outLeft={}",
               uobj, cp, in_ptr, in_left, out_ptr, out_left);

        if in_ptr == 0 || out_ptr == 0 { return ULS_INVALID; }

        // Read input bytes from guest memory, as many as the call may take
        // (code review 2026-12-03: the count is the guest's). Room past
        // what a `ULONG` counts is more than any input fills.
        let Some(in_bytes) = u32::try_from(in_left).ok().filter(|&n| n <= MAX_CONVERSION) else { return ULS_INVALID };
        let room = u32::try_from(out_left).unwrap_or(u32::MAX);
        let window = to_ucs_window(in_bytes, room);
        let Some(bytes) = self.conversion_input(c.data(in_ptr), window as usize) else { return ULS_INVALID };

        // As much as converts and fits (code review 2026-12-08: the call was
        // all or nothing): the pointers and counts advance past it, and an
        // invalid sequence or a full buffer stops it there.
        let (consumed, ucs2, rc) = to_ucs_part(&bytes, cp, room as usize);
        let out: Vec<u8> = ucs2.iter().flat_map(|w| w.to_le_bytes()).collect();
        if !self.conversion_done(&c, state, consumed as u64, 1, &out, 2, 0) { return ULS_INVALID; }
        rc
    }

    // ── UniUconvFromUcs (ordinal 3) ───────────────────────────────────────────
    //
    //   APIRET UniUconvFromUcs(
    //       UCONV_OBJECT  uobj,
    //       UniChar     **ppInBuf,       ← updated in place
    //       size_t       *pInCharsLeft,  ← updated in place
    //       void        **ppOutBuf,      ← updated in place
    //       size_t       *pOutBytesLeft, ← updated in place
    //       size_t       *pNumSubs       ← updated in place (may be null)
    //   )

    pub fn uni_uconv_from_ucs(&self, uobj: u32, pp_in: u32, p_in_left: u32, pp_out: u32, p_out_left: u32, p_subs: u32) -> u32 {
        self.uni_uconv_from_ucs_at(uobj, Conversion::narrow([pp_in, p_in_left, pp_out, p_out_left, p_subs]))
    }

    /// UniUconvFromUcs with its places at the caller's width. Its page has
    /// `ULS_INVALID` for what is no conversion object, unlike the others'.
    pub(crate) fn uni_uconv_from_ucs_at(&self, uobj: u32, c: Conversion) -> u32 {
        let Some(cp) = self.shared.uconv_mgr.lock_or_recover().lookup(uobj) else { return ULS_INVALID };
        let Some(state) = self.conversion_state(&c) else { return ULS_INVALID };
        let [in_ptr, in_left, out_ptr, out_left] = state;
        debug!("UniUconvFromUcs uobj=0x{:X} cp={} in=0x{:X} inLeft={} out=0x{:X} outLeft={}",
               uobj, cp, in_ptr, in_left, out_ptr, out_left);

        if in_ptr == 0 || out_ptr == 0 { return ULS_INVALID; }

        // Read UCS-2 (u16 LE) input from guest memory, bounded (code
        // review 2026-12-03: the count is the guest's).
        let Some(in_chars) = u32::try_from(in_left).ok().filter(|&n| n <= MAX_CONVERSION / 2) else { return ULS_INVALID };
        let room = u32::try_from(out_left).unwrap_or(u32::MAX);
        let window = from_ucs_window(in_chars, room);
        let Some(raw) = self.conversion_input(c.data(in_ptr), window as usize * 2) else { return ULS_INVALID };
        let wchars: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|&b| u16::from_le_bytes(b)).collect();

        // As much as converts and fits, as UniUconvToUcs.
        let (consumed, bytes, subs, rc) = from_ucs_part(&wchars, cp, room as usize);
        if !self.conversion_done(&c, state, consumed as u64 * 2, 2, &bytes, 1, subs as u64) { return ULS_INVALID; }
        rc
    }

    // ── UniMapCpToUcsCp (ordinal 10)──────────────────────────────────────────
    //
    //   APIRET UniMapCpToUcsCp(ULONG ulCodePage, UniChar *ucsCodePage, size_t n)
    //
    //   ulCodePage   — OS/2 codepage number (e.g. 850)
    //   ucsCodePage  — ptr to UCS-2 output buffer
    //   n            — max UniChars in output buffer (including NUL)

    pub(crate) fn uni_map_cp_to_ucs_cp(&self, cp: u32, out: GuestPtr, max_chars: u64) -> u32 {
        if out.is_null() { return ULS_INVALID; }
        let Some(name) = cp_to_ibm_name(cp) else { return ULS_INVALID };
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        if name.len() as u64 > max_chars { return ULS_BUFFERFULL; }
        if self.write_bytes_at(out, &ucs2_bytes(&name)).is_none() { return ULS_INVALID; }
        ULS_SUCCESS
    }

    // ── UniStrToUcs (ordinal 12) ──────────────────────────────────────────────
    //
    //   int UniStrToUcs(UconvObject uobj, UniChar *ucsbuf, char *str, int size)
    //
    // The NUL-terminated `str`, its NUL included, as UniChars in `ucsbuf`
    // (room for `size` UniChars); a short buffer gets what fits, cut before
    // the character that would not, and `ULS_BUFFERFULL`. Bytes the codepage
    // does not have stop it with `ULS_ILLEGALSEQUENCE`, a character cut short
    // at the end with `ULS_INVALID`; what came before is converted.

    pub(crate) fn uni_str_to_ucs(&self, uobj: u32, ucsbuf: GuestPtr, text: GuestPtr, size: u32) -> u32 {
        let Some(cp) = self.shared.uconv_mgr.lock_or_recover().lookup(uobj) else { return ULS_BADOBJECT };
        let Ok(room) = usize::try_from(size as i32) else { return ULS_INVALID };
        if ucsbuf.is_null() { return ULS_INVALID; }
        let Some(mut bytes) = self.cstr_at(text, MAX_UNI_STRING) else { return ULS_INVALID };
        let len = bytes.len();
        bytes.push(0);
        let (taken, units, rc) = to_ucs_part(&bytes, cp, room);
        debug!("UniStrToUcs uobj=0x{uobj:X} cp={cp} -> {} UniChars", units.len());
        if self.write_bytes_at(ucsbuf, &ucs2_bytes(&units)).is_none() { return ULS_INVALID; }
        if rc == ULS_ILLEGALSEQUENCE && is_cut_short(&bytes[taken..len], cp) { ULS_INVALID } else { rc }
    }

    // ── UniStrFromUcs (ordinal 11) ────────────────────────────────────────────
    //
    //   int UniStrFromUcs(UconvObject uobj, char *outbuf, UniChar *ucsstr, int size)
    //
    // The NUL-terminated `ucsstr`, its NUL included, in the object's codepage
    // (`size` bytes of room), always substituting what the codepage lacks; a
    // short buffer gets the characters that fit whole and `ULS_BUFFERFULL`.

    pub(crate) fn uni_str_from_ucs(&self, uobj: u32, outbuf: GuestPtr, ucsstr: GuestPtr, size: u32) -> u32 {
        let Some(cp) = self.shared.uconv_mgr.lock_or_recover().lookup(uobj) else { return ULS_BADOBJECT };
        let Ok(room) = usize::try_from(size as i32) else { return ULS_INVALID };
        if outbuf.is_null() { return ULS_INVALID; }
        let Some(units) = self.uconv_nul_ucs2(ucsstr) else { return ULS_INVALID };
        let mut out = Vec::new();
        let mut full = false;
        for ch in char::decode_utf16(units.iter().copied().chain(std::iter::once(0))) {
            let ch = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
            let mut tmp = [0u8; 4];
            let piece: Vec<u8> = if cp == CP_UTF8 { ch.encode_utf8(&mut tmp).as_bytes().to_vec() } else { cp_encode(ch.encode_utf8(&mut tmp), cp) };
            if out.len() + piece.len() > room { full = true; break; }
            out.extend_from_slice(&piece);
        }
        if self.write_bytes_at(outbuf, &out).is_none() { return ULS_INVALID; }
        if full { ULS_BUFFERFULL } else { ULS_SUCCESS }
    }

    // ── UniQueryUconvObject (ordinal 7) / UniSetUconvObject (ordinal 8) ───────
    //
    //   int UniQueryUconvObject(UconvObject uobj, uconv_attribute_t *attr,
    //       size_t size, char first[256], char other[256], udcrange_t udcrange[32])
    //   int UniSetUconvObject(UconvObject uobj, uconv_attribute_t *attr)
    //
    // A NULL `attr`, `first`, `other` or `udcrange` is not filled; `size`
    // must hold the version-0 structure, which is the same at both widths.

    pub(crate) fn uni_query_uconv_object(&self, uobj: u32, attr: GuestPtr, size: u64, first: GuestPtr, other: GuestPtr, udcrange: GuestPtr) -> u32 {
        let (cp, attrs) = {
            let mgr = self.shared.uconv_mgr.lock_or_recover();
            match (mgr.lookup(uobj), mgr.attrs(uobj)) {
                (Some(cp), Some(a)) => (cp, a.clone()),
                _ => return ULS_BADOBJECT,
            }
        };
        if !attr.is_null() && size < UCONV_ATTR_SIZE as u64 { return ULS_INVALID; }
        let (lead, trail) = byte_tables(cp);
        // No user-defined character ranges: all 32 empty.
        let (attributes, ranges) = (attribute_bytes(cp, &attrs), [0u8; UDCRANGE_BYTES]);
        let outputs: [(GuestPtr, &[u8]); 4] = [(attr, &attributes), (first, &lead), (other, &trail), (udcrange, &ranges)];
        // All or none: a failed call changes nothing.
        let wanted = || outputs.iter().filter(|(p, _)| !p.is_null());
        if !wanted().all(|(p, bytes)| self.output_ok_at(*p, bytes.len())) { return ULS_INVALID; }
        if wanted().any(|(p, bytes)| self.write_bytes_at(*p, bytes).is_none()) { return ULS_INVALID; }
        ULS_SUCCESS
    }

    pub(crate) fn uni_set_uconv_object(&self, uobj: u32, attr: GuestPtr) -> u32 {
        if self.shared.uconv_mgr.lock_or_recover().lookup(uobj).is_none() { return ULS_BADOBJECT; }
        let Some(bytes) = self.read_bytes_at(attr, UCONV_ATTR_SIZE) else { return ULS_INVALID };
        let Some(attrs) = parse_attribute(&bytes) else { return ULS_BADATTR };
        self.shared.uconv_mgr.lock_or_recover().set_attrs(uobj, attrs);
        ULS_SUCCESS
    }

    // ── Private helpers ───────────────────────────────────────────────────────

    /// The UniChars of the NUL-terminated UCS-2 string at `p` (without its
    /// NUL), at most `MAX_UNI_STRING` of them.
    fn uconv_nul_ucs2(&self, p: GuestPtr) -> Option<Vec<u16>> {
        let mut out = Vec::new();
        for i in 0..=MAX_UNI_STRING as u64 {
            match self.read_at::<u16>(p.checked_add(2 * i)?)? { 0 => return Some(out), u => out.push(u) }
        }
        None
    }

    /// Read a null-terminated UCS-2 string from guest memory.
    fn read_guest_ucs2(&self, ptr: u32) -> String {
        let mut wchars = Vec::new();
        let mut off = ptr;
        loop {
            match self.guest_read::<u16>(off) {
                Some(0) | None => break,
                Some(wc) => { wchars.push(wc); off += 2; }
            }
            if wchars.len() > 512 { break; } // safety limit
        }
        String::from_utf16_lossy(&wchars)
    }
}

// ── Free-standing helpers ─────────────────────────────────────────────────────

/// Parse a UCS-2 codepage name (already decoded to `&str`) into a warpine
/// codepage number.  Returns `None` for unrecognised names.
///
/// Accepted forms (all case-insensitive):
///   - `"IBM-437"`, `"IBM-850"`, … (IBM-NNN / IBM-NNNN)
///   - `"IBM437"`, `"IBM850"`, …
///   - `"CP437"`, `"CP-437"`, …
///   - `"UTF-8"`, `"UTF8"`, `"IBM-1208"` → CP_UTF8 sentinel
fn parse_uconv_name(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();
    let s = upper.trim();

    if s == "UTF-8" || s == "UTF8" {
        return Some(CP_UTF8);
    }

    // Strip "IBM-", "IBM", "CP-", or "CP" prefix, then parse the numeric suffix.
    let digits = if let Some(rest) = s.strip_prefix("IBM-") {
        rest
    } else if let Some(rest) = s.strip_prefix("IBM") {
        rest
    } else if let Some(rest) = s.strip_prefix("CP-") {
        rest
    } else if let Some(rest) = s.strip_prefix("CP") {
        rest
    } else {
        s
    };

    let cp: u32 = digits.trim().parse().ok()?;

    // Only codepages Warpine can convert.
    if cp == CP_UTF8_NUMBER { return Some(CP_UTF8); }
    super::stubs::SUPPORTED_CODEPAGES.contains(&cp).then_some(cp)
}

/// UniChars as they lie in the guest's memory.
fn ucs2_bytes(units: &[u16]) -> Vec<u8> { units.iter().flat_map(|u| u.to_le_bytes()).collect() }

/// The name of codepage `cp` that `UniCreateUconvObject` takes; `None` for
/// one it does not have.
fn cp_to_ibm_name(cp: u32) -> Option<String> {
    let name = format!("IBM-{cp}");
    parse_uconv_name(&name).map(|_| name)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

// ── uconv_attribute_t ────────────────────────────────────────────────────────

/// The longest string the string calls read, in units.
const MAX_UNI_STRING: usize = 64 * 1024;
/// `uconv_attribute_t` version 0 (<uconv.h>): version, the four lengths,
/// esid, options, state, endian (source, target), displaymask, converttype,
/// subchar_len, subuni_len, subchar[16], subuni[8].
pub const UCONV_ATTR_SIZE: usize = 60;
const MAX_SUBCHAR: usize = 16;
const MAX_SUBUNI: usize = 8;
/// `udcrange_t udcrange[32]`, two USHORTs each.
const UDCRANGE_BYTES: usize = 32 * 4;
/// The `conv_endian_t` values (`ENDIAN_SYSTEM`, `ENDIAN_BIG`, `ENDIAN_LITTLE`).
const ENDIANS: [u16; 3] = [0x0000, 0xFEFF, 0xFFFE];
/// The `options` values (`UCONV_OPTION_SUBSTITUTE_*`, 0 for none).
const MAX_OPTION: u8 = 3;
/// Encoding scheme ids (`enum uconv_esid`).
const ESID_SBCS_PC: u16 = 0x3100;
const ESID_MBCS_PC: u16 = 0x3300;
const ESID_UTF_8: u16 = 0x7807;

/// The DBCS lead-byte ranges of `cp` (empty for an SBCS codepage).
fn dbcs_leads(cp: u32) -> &'static [(u8, u8)] {
    if cp == CP_UTF8 { &[] } else { super::locale::dbcs_lead_ranges(cp) }
}

/// `UniQueryUconvObject`'s `first` and `other` tables: each byte's
/// character length as a first byte, and whether it can follow one.
pub fn byte_tables(cp: u32) -> ([u8; 256], [u8; 256]) {
    let mut first = [1u8; 256];
    let mut other = [0u8; 256];
    if cp == CP_UTF8 {
        for b in 0..256usize {
            first[b] = match b { 0x00..=0x7F => 1, 0xC2..=0xDF => 2, 0xE0..=0xEF => 3, 0xF0..=0xF4 => 4, _ => 0 };
            other[b] = u8::from((0x80..=0xBF).contains(&b));
        }
    } else {
        for &(lo, hi) in dbcs_leads(cp) {
            for b in lo..=hi { first[b as usize] = 2; }
        }
        if !dbcs_leads(cp).is_empty() {
            other[0x40..=0xFE].fill(1);
        }
    }
    (first, other)
}

/// A `uconv_attribute_t` for an object of codepage `cp` with `a`.
pub fn attribute_bytes(cp: u32, a: &UconvAttrs) -> [u8; UCONV_ATTR_SIZE] {
    let dbcs = !dbcs_leads(cp).is_empty();
    let (mb_max, esid) = if cp == CP_UTF8 { (3, ESID_UTF_8) } else if dbcs { (2, ESID_MBCS_PC) } else { (1, ESID_SBCS_PC) };
    let mut b = [0u8; UCONV_ATTR_SIZE];
    b[4] = 1; // mb_min_len
    b[5] = mb_max;
    b[6] = 1; // usc_min_len
    b[7] = 1; // usc_max_len
    b[8..10].copy_from_slice(&esid.to_le_bytes());
    b[10] = a.options;
    b[11] = a.state;
    b[12..14].copy_from_slice(&a.endian.0.to_le_bytes());
    b[14..16].copy_from_slice(&a.endian.1.to_le_bytes());
    b[16..20].copy_from_slice(&a.displaymask.to_le_bytes());
    b[20..24].copy_from_slice(&a.converttype.to_le_bytes());
    b[24..26].copy_from_slice(&(a.subchar.len() as u16).to_le_bytes());
    b[26..28].copy_from_slice(&(a.subuni.len() as u16).to_le_bytes());
    b[28..28 + a.subchar.len()].copy_from_slice(&a.subchar);
    for (i, u) in a.subuni.iter().enumerate() { b[44 + 2 * i..46 + 2 * i].copy_from_slice(&u.to_le_bytes()); }
    b
}

/// The settable attributes of a `uconv_attribute_t`, or `None` when they
/// are refused (`ULS_BADATTR`): a version other than 0, an unknown option
/// or endian, substitution strings longer than their arrays.
pub fn parse_attribute(b: &[u8]) -> Option<UconvAttrs> {
    // Every read bounded, whatever the length check below (code review
    // 2026-12-06: the indexing relied on it alone).
    let u16_at = |o: usize| b.get(o..o + 2).map_or(0, |w| u16::from_le_bytes([w[0], w[1]]));
    let u32_at = |o: usize| b.get(o..o + 4).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
    if b.len() < UCONV_ATTR_SIZE || u32_at(0) != 0 { return None; }
    let (subchar_len, subuni_len) = (u16_at(24) as usize, u16_at(26) as usize);
    let endian = (u16_at(12), u16_at(14));
    if b[10] > MAX_OPTION || subchar_len > MAX_SUBCHAR || subuni_len > MAX_SUBUNI
        || !ENDIANS.contains(&endian.0) || !ENDIANS.contains(&endian.1) {
        return None;
    }
    Some(UconvAttrs {
        options: b[10],
        state: b[11],
        endian,
        displaymask: u32_at(16),
        converttype: u32_at(20),
        subchar: b[28..28 + subchar_len].to_vec(),
        subuni: (0..subuni_len).map(|i| u16_at(44 + 2 * i)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(p: u32) -> GuestPtr { GuestPtr::narrow(p) }

    /// Code review 2026-12-06: conversion objects are bounded per process,
    /// and a handle in use is not handed out again after the numbers wrap.
    #[test]
    fn conversion_objects_are_bounded_and_handles_unique() {
        let mut m = UconvManager::new();
        let first = m.create(850).unwrap();
        for _ in 1..MAX_UCONV_OBJECTS { m.create(850).unwrap(); }
        assert_eq!(m.create(850), None, "full");
        assert!(m.free(first));
        m.next_handle = first; // as after wrapping
        let again = m.create(437).unwrap();
        assert_eq!(again, first, "the freed one");
        m.free(again + 1);
        m.next_handle = first;
        assert_eq!(m.create(437), Some(first + 1), "skips the handle in use");
    }
    use super::super::Loader;

    /// Write a null-terminated UCS-2 string into guest memory at `ptr`.
    fn write_ucs2(loader: &Loader, ptr: u32, s: &str) {
        let wchars: Vec<u16> = s.encode_utf16().collect();
        for (i, &wc) in wchars.iter().enumerate() {
            loader.guest_write::<u16>(ptr + i as u32 * 2, wc).unwrap();
        }
        // Null terminator
        loader.guest_write::<u16>(ptr + wchars.len() as u32 * 2, 0).unwrap();
    }

    fn alloc(loader: &Loader, bytes: u32) -> u32 {
        loader.shared.mem_mgr.lock_or_recover().alloc(bytes).expect("alloc failed")
    }

    // ── UniCreateUconvObject ──────────────────────────────────────────────────

    #[test]
    fn test_uni_create_ibm850() {
        let loader = Loader::new_mock();
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "IBM-850");
        let h_buf = alloc(&loader, 4);

        let rc = loader.uni_create_uconv_object(name_buf, h_buf);
        assert_eq!(rc, ULS_SUCCESS);

        let handle = loader.guest_read::<u32>(h_buf).unwrap();
        assert!(handle != 0, "handle must be nonzero");

        let cp = loader.shared.uconv_mgr.lock_or_recover().lookup(handle);
        assert_eq!(cp, Some(850));
    }

    /// An empty name is the process codepage (437 in the mock, then 850).
    #[test]
    fn an_empty_name_is_the_process_codepage() {
        let loader = Loader::new_mock();
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "");
        let h_buf = alloc(&loader, 4);
        let cp_now = loader.process_codepage();
        assert_eq!(loader.uni_create_uconv_object(name_buf, h_buf), ULS_SUCCESS);
        let handle = loader.guest_read::<u32>(h_buf).unwrap();
        assert_eq!(loader.shared.uconv_mgr.lock_or_recover().lookup(handle), Some(cp_now));
        loader.shared.active_codepage.store(850, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(loader.uni_create_uconv_object(name_buf, h_buf), ULS_SUCCESS);
        let handle = loader.guest_read::<u32>(h_buf).unwrap();
        assert_eq!(loader.shared.uconv_mgr.lock_or_recover().lookup(handle), Some(850));
    }

    #[test]
    fn test_uni_create_utf8() {
        let loader = Loader::new_mock();
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "UTF-8");
        let h_buf = alloc(&loader, 4);

        assert_eq!(loader.uni_create_uconv_object(name_buf, h_buf), ULS_SUCCESS);
        let handle = loader.guest_read::<u32>(h_buf).unwrap();
        let cp = loader.shared.uconv_mgr.lock_or_recover().lookup(handle);
        assert_eq!(cp, Some(CP_UTF8));
    }

    #[test]
    fn test_uni_create_invalid_name_returns_error() {
        let loader = Loader::new_mock();
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "BOGUS-CPNAME");
        let h_buf = alloc(&loader, 4);

        assert_eq!(loader.uni_create_uconv_object(name_buf, h_buf), ULS_INVALID);
    }

    #[test]
    fn test_uni_create_null_ptrs_return_invalid() {
        let loader = Loader::new_mock();
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "IBM-437");
        let h_buf = alloc(&loader, 4);

        assert_eq!(loader.uni_create_uconv_object(0, h_buf), ULS_INVALID);
        assert_eq!(loader.uni_create_uconv_object(name_buf, 0), ULS_INVALID);
    }

    // ── UniFreeUconvObject ────────────────────────────────────────────────────

    #[test]
    fn test_uni_free_success_and_double_free() {
        let loader = Loader::new_mock();
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "IBM-437");
        let h_buf = alloc(&loader, 4);
        loader.uni_create_uconv_object(name_buf, h_buf);
        let handle = loader.guest_read::<u32>(h_buf).unwrap();

        assert_eq!(loader.uni_free_uconv_object(handle), ULS_SUCCESS);
        // After free the handle is gone — double-free returns BADOBJECT.
        assert_eq!(loader.uni_free_uconv_object(handle), ULS_BADOBJECT);
    }

    #[test]
    fn test_uni_free_invalid_handle() {
        let loader = Loader::new_mock();
        assert_eq!(loader.uni_free_uconv_object(0xDEADBEEF), ULS_BADOBJECT);
    }

    // ── UniUconvToUcs ─────────────────────────────────────────────────────────

    #[test]
    fn test_uni_uconv_to_ucs_cp850() {
        let loader = Loader::new_mock();

        // Create CP850 conversion object.
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "IBM-850");
        let h_buf = alloc(&loader, 4);
        loader.uni_create_uconv_object(name_buf, h_buf);
        let uobj = loader.guest_read::<u32>(h_buf).unwrap();

        // Input: "caf\x82" — 0x82 is 'é' in CP850.
        let in_data = alloc(&loader, 8);
        loader.guest_write_bytes(in_data, b"caf\x82").unwrap();

        // Output buffer (4 UniChars = 8 bytes).
        let out_data = alloc(&loader, 16);

        // Set up double-pointer indirection buffers.
        let pp_in  = alloc(&loader, 4); loader.guest_write::<u32>(pp_in,  in_data).unwrap();
        let in_left = alloc(&loader, 4); loader.guest_write::<u32>(in_left, 4).unwrap();
        let pp_out = alloc(&loader, 4); loader.guest_write::<u32>(pp_out, out_data).unwrap();
        let out_left = alloc(&loader, 4); loader.guest_write::<u32>(out_left, 8).unwrap();

        let rc = loader.uni_uconv_to_ucs(uobj, pp_in, in_left, pp_out, out_left, 0);
        assert_eq!(rc, ULS_SUCCESS);

        // "café" in UCS-2 LE: 'c'=0x0063, 'a'=0x0061, 'f'=0x0066, 'é'=0x00E9.
        assert_eq!(loader.guest_read::<u16>(out_data),     Some(0x0063)); // 'c'
        assert_eq!(loader.guest_read::<u16>(out_data.wrapping_add(2)), Some(0x0061)); // 'a'
        assert_eq!(loader.guest_read::<u16>(out_data.wrapping_add(4)), Some(0x0066)); // 'f'
        assert_eq!(loader.guest_read::<u16>(out_data.wrapping_add(6)), Some(0x00E9)); // 'é'

        // Remaining output chars updated: 8 - 4 = 4.
        assert_eq!(loader.guest_read::<u32>(out_left), Some(4));
        // Input fully consumed.
        assert_eq!(loader.guest_read::<u32>(in_left), Some(0));
    }

    #[test]
    fn test_uni_uconv_to_ucs_ascii_passthrough() {
        let loader = Loader::new_mock();

        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "IBM-437");
        let h_buf = alloc(&loader, 4);
        loader.uni_create_uconv_object(name_buf, h_buf);
        let uobj = loader.guest_read::<u32>(h_buf).unwrap();

        let in_data = alloc(&loader, 8);
        loader.guest_write_bytes(in_data, b"Hi").unwrap();
        let out_data = alloc(&loader, 16);

        let pp_in   = alloc(&loader, 4); loader.guest_write::<u32>(pp_in,   in_data).unwrap();
        let in_left = alloc(&loader, 4); loader.guest_write::<u32>(in_left,  2).unwrap();
        let pp_out  = alloc(&loader, 4); loader.guest_write::<u32>(pp_out,  out_data).unwrap();
        let out_left = alloc(&loader, 4); loader.guest_write::<u32>(out_left, 4).unwrap();

        assert_eq!(loader.uni_uconv_to_ucs(uobj, pp_in, in_left, pp_out, out_left, 0), ULS_SUCCESS);
        assert_eq!(loader.guest_read::<u16>(out_data),     Some(b'H' as u16));
        assert_eq!(loader.guest_read::<u16>(out_data.wrapping_add(2)), Some(b'i' as u16));
    }

    // ── UniUconvFromUcs ───────────────────────────────────────────────────────

    #[test]
    fn test_uni_uconv_from_ucs_cp850() {
        let loader = Loader::new_mock();

        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "IBM-850");
        let h_buf = alloc(&loader, 4);
        loader.uni_create_uconv_object(name_buf, h_buf);
        let uobj = loader.guest_read::<u32>(h_buf).unwrap();

        // Input UCS-2: "café" (4 UniChars).
        let in_data = alloc(&loader, 16);
        for (i, &wc) in [0x0063u16, 0x0061, 0x0066, 0x00E9].iter().enumerate() {
            loader.guest_write::<u16>(in_data + i as u32 * 2, wc).unwrap();
        }

        let out_data = alloc(&loader, 8);

        let pp_in   = alloc(&loader, 4); loader.guest_write::<u32>(pp_in,   in_data).unwrap();
        let in_left = alloc(&loader, 4); loader.guest_write::<u32>(in_left,  4).unwrap();
        let pp_out  = alloc(&loader, 4); loader.guest_write::<u32>(pp_out,  out_data).unwrap();
        let out_left = alloc(&loader, 4); loader.guest_write::<u32>(out_left, 8).unwrap();

        assert_eq!(loader.uni_uconv_from_ucs(uobj, pp_in, in_left, pp_out, out_left, 0), ULS_SUCCESS);

        // "café" in CP850: 'c'=0x63, 'a'=0x61, 'f'=0x66, 'é'=0x82.
        assert_eq!(loader.guest_read::<u8>(out_data),     Some(0x63)); // 'c'
        assert_eq!(loader.guest_read::<u8>(out_data.wrapping_add(1)), Some(0x61)); // 'a'
        assert_eq!(loader.guest_read::<u8>(out_data.wrapping_add(2)), Some(0x66)); // 'f'
        assert_eq!(loader.guest_read::<u8>(out_data.wrapping_add(3)), Some(0x82)); // 'é' in CP850
    }

    /// Invalid input is ULS_ILLEGALSEQUENCE, not replaced; characters a
    /// codepage lacks become '?' and are counted (code review 2026-12-03).
    #[test]
    fn invalid_input_is_refused_and_substitutions_counted() {
        let loader = Loader::new_mock();
        let obj = |name: &str| {
            let n = alloc(&loader, 32);
            write_ucs2(&loader, n, name);
            let h = alloc(&loader, 4);
            assert_eq!(loader.uni_create_uconv_object(n, h), ULS_SUCCESS);
            loader.guest_read::<u32>(h).unwrap()
        };
        let (utf8, w1252) = (obj("UTF-8"), obj("IBM-1252"));
        let cell = |v: u32| { let p = alloc(&loader, 4); loader.guest_write::<u32>(p, v).unwrap(); p };
        // "caf\xE9" is not UTF-8.
        let input = alloc(&loader, 8);
        loader.guest_write_bytes(input, b"caf\xE9").unwrap();
        let out = alloc(&loader, 32);
        assert_eq!(loader.uni_uconv_to_ucs(utf8, cell(input), cell(4), cell(out), cell(16), 0), ULS_ILLEGALSEQUENCE);
        // U+2500 (a box-drawing line) is not in Windows-1252: '?', counted.
        let ucs = alloc(&loader, 8);
        for (i, wc) in [0x61u16, 0x2500, 0x62].iter().enumerate() { loader.guest_write::<u16>(ucs + i as u32 * 2, *wc).unwrap(); }
        let subs = cell(99);
        assert_eq!(loader.uni_uconv_from_ucs(w1252, cell(ucs), cell(3), cell(out), cell(16), subs), ULS_SUCCESS);
        assert_eq!(loader.guest_read_bytes(out, 3).unwrap(), b"a?b");
        assert_eq!(loader.guest_read::<u32>(subs), Some(1));
        // A count beyond what a call may take is refused.
        assert_eq!(loader.uni_uconv_to_ucs(utf8, cell(input), cell(u32::MAX), cell(out), cell(16), 0), ULS_INVALID);
    }

    /// Code review 2026-12-08: a conversion streams. It converts what it
    /// can, advances the pointers and counts past it, and stops with
    /// ULS_ILLEGALSEQUENCE at a bad sequence or ULS_BUFFERFULL at a
    /// character that does not fit, so the caller goes on from there.
    #[test]
    fn conversions_stop_part_way_and_advance() {
        use super::{to_ucs_part, from_ucs_part, CP_UTF8};
        let a = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        // UTF-8: "aé" then a bad byte; a 3-byte character that does not fit.
        assert_eq!(to_ucs_part(b"a\xC3\xA9\xFFb", CP_UTF8, 10), (3, a("aé"), ULS_ILLEGALSEQUENCE));
        assert_eq!(to_ucs_part("ab\u{20AC}".as_bytes(), CP_UTF8, 2), (2, a("ab"), ULS_BUFFERFULL));
        assert_eq!(to_ucs_part(b"a\xC3", CP_UTF8, 10), (1, a("a"), ULS_ILLEGALSEQUENCE), "cut short");
        // U+1F600 takes two UniChars: with one left it does not fit.
        assert_eq!(to_ucs_part("x\u{1F600}".as_bytes(), CP_UTF8, 2), (1, a("x"), ULS_BUFFERFULL));
        assert_eq!(to_ucs_part("x\u{1F600}".as_bytes(), CP_UTF8, 3), (5, a("x\u{1F600}"), ULS_SUCCESS));
        // A DBCS codepage (932, Shift-JIS): "A" and U+3042 (82 A0) fit in
        // two, the next does not.
        assert_eq!(to_ucs_part(b"A\x82\xA0\x82\xA2", 932, 2), (3, a("A\u{3042}"), ULS_BUFFERFULL));
        // From UCS: a lone surrogate stops it; a full buffer too.
        let w = [0x61u16, 0xD800, 0x62];
        assert_eq!(from_ucs_part(&w, CP_UTF8, 10), (1, b"a".to_vec(), 0, ULS_ILLEGALSEQUENCE));
        assert_eq!(from_ucs_part(&a("a\u{e9}b"), CP_UTF8, 2), (1, b"a".to_vec(), 0, ULS_BUFFERFULL));
        assert_eq!(from_ucs_part(&a("a\u{e9}b"), 850, 2), (2, vec![b'a', 0x82], 0, ULS_BUFFERFULL));
        assert_eq!(from_ucs_part(&a("a\u{2500}\u{263A}"), 1252, 2), (2, b"a?".to_vec(), 1, ULS_BUFFERFULL));
    }

    /// Review of c390ac8f (V3): a call reads only a window of its input
    /// sized by the room for output, and converts exactly as it would with
    /// all of it: the same bytes taken, the same output, the same code.
    #[test]
    fn a_call_reads_only_what_its_output_can_take() {
        use super::{to_ucs_part, from_ucs_part, to_ucs_window, from_ucs_window, CP_UTF8};
        assert_eq!(to_ucs_window(16 * 1024 * 1024, 8), 36);
        assert_eq!(to_ucs_window(10, 8), 10);
        assert_eq!(to_ucs_window(u32::MAX, u32::MAX), u32::MAX, "no overflow");
        assert_eq!(from_ucs_window(u32::MAX, u32::MAX), u32::MAX, "no overflow");
        assert_eq!(from_ucs_window(1_000_000, 8), 18);
        assert_eq!(from_ucs_window(3, 8), 3);
        let texts = ["plain ascii text here", "a\u{e9}\u{20AC}\u{1F600}b\u{1F600}\u{1F600}\u{20AC}", "\u{1F600}\u{1F600}\u{1F600}\u{1F600}x"];
        for text in texts {
            let bytes = text.as_bytes();
            let ucs: Vec<u16> = text.encode_utf16().collect();
            for out in 0..24usize {
                let w = to_ucs_window(bytes.len() as u32, out as u32) as usize;
                assert_eq!(to_ucs_part(&bytes[..w], CP_UTF8, out), to_ucs_part(bytes, CP_UTF8, out), "{text:?} to UCS, {out}");
                let w = from_ucs_window(ucs.len() as u32, out as u32) as usize;
                for cp in [CP_UTF8, 850] {
                    assert_eq!(from_ucs_part(&ucs[..w], cp, out), from_ucs_part(&ucs, cp, out), "{text:?} from UCS to {cp}, {out}");
                }
            }
        }
        // Shift-JIS (932): two bytes a character.
        let sjis = b"A\x82\xA0\x82\xA2B\x82\xA4";
        for out in 0..8usize {
            let w = to_ucs_window(sjis.len() as u32, out as u32) as usize;
            assert_eq!(to_ucs_part(&sjis[..w], 932, out), to_ucs_part(sjis, 932, out), "932, {out}");
        }
    }

    /// Through the API: with a little room, an input count far past the
    /// guest's buffer is not read past what the call can convert.
    #[test]
    fn a_small_output_buffer_reads_a_small_window() {
        let loader = Loader::new_mock();
        let n = alloc(&loader, 32);
        write_ucs2(&loader, n, "UTF-8");
        let h = alloc(&loader, 4);
        assert_eq!(loader.uni_create_uconv_object(n, h), ULS_SUCCESS);
        let uobj = loader.guest_read::<u32>(h).unwrap();
        let cell = |v: u32| { let p = alloc(&loader, 4); loader.guest_write::<u32>(p, v).unwrap(); p };
        // The input ends where the allocator's area does; Warpine's own
        // paging blocks follow, so reading all of `in_left` is refused.
        let input = crate::loader::constants::DYNAMIC_ALLOC_END - 16;
        loader.guest_write_bytes(input, b"abcdefghijklmnop").unwrap();
        let out = alloc(&loader, 16);
        let (pp_in, in_left, pp_out, out_left) = (cell(input), cell(4096), cell(out), cell(2));
        assert_eq!(loader.uni_uconv_to_ucs(uobj, pp_in, in_left, pp_out, out_left, 0), ULS_BUFFERFULL);
        assert_eq!(loader.guest_read::<u32>(in_left), Some(4094));
        assert_eq!(loader.guest_read_bytes(out, 4).unwrap(), [b'a', 0, b'b', 0]);
    }

    /// The API advances the caller's pointers and counts by what it
    /// converted when it stops part-way.
    #[test]
    fn a_full_buffer_advances_the_pointers() {
        let loader = Loader::new_mock();
        let n = alloc(&loader, 32);
        write_ucs2(&loader, n, "UTF-8");
        let h = alloc(&loader, 4);
        assert_eq!(loader.uni_create_uconv_object(n, h), ULS_SUCCESS);
        let uobj = loader.guest_read::<u32>(h).unwrap();
        let cell = |v: u32| { let p = alloc(&loader, 4); loader.guest_write::<u32>(p, v).unwrap(); p };
        let input = alloc(&loader, 8);
        loader.guest_write_bytes(input, b"abc\xFFd").unwrap();
        let out = alloc(&loader, 16);
        let (pp_in, in_left, pp_out, out_left) = (cell(input), cell(5), cell(out), cell(2));
        assert_eq!(loader.uni_uconv_to_ucs(uobj, pp_in, in_left, pp_out, out_left, 0), ULS_BUFFERFULL);
        assert_eq!((loader.guest_read::<u32>(pp_in), loader.guest_read::<u32>(in_left)), (Some(input + 2), Some(3)));
        assert_eq!((loader.guest_read::<u32>(pp_out), loader.guest_read::<u32>(out_left)), (Some(out + 4), Some(0)));
        // Going on with more room: "c", then the bad byte.
        loader.guest_write::<u32>(out_left, 8).unwrap();
        assert_eq!(loader.uni_uconv_to_ucs(uobj, pp_in, in_left, pp_out, out_left, 0), ULS_ILLEGALSEQUENCE);
        assert_eq!((loader.guest_read::<u32>(pp_in), loader.guest_read::<u32>(in_left)), (Some(input + 3), Some(2)));
        assert_eq!(loader.guest_read::<u32>(out_left), Some(7));
        assert_eq!(loader.guest_read::<u16>(out + 4), Some(u16::from(b'c')));
        // From UCS: two of three characters fit.
        let ucs = alloc(&loader, 8);
        for (i, wc) in [0x78u16, 0x79, 0x7A].iter().enumerate() { loader.guest_write::<u16>(ucs + i as u32 * 2, *wc).unwrap(); }
        let (pp_in, in_left, pp_out, out_left) = (cell(ucs), cell(3), cell(out), cell(2));
        assert_eq!(loader.uni_uconv_from_ucs(uobj, pp_in, in_left, pp_out, out_left, 0), ULS_BUFFERFULL);
        assert_eq!((loader.guest_read::<u32>(pp_in), loader.guest_read::<u32>(in_left)), (Some(ucs + 4), Some(1)));
        assert_eq!((loader.guest_read::<u32>(pp_out), loader.guest_read::<u32>(out_left)), (Some(out + 2), Some(0)));
        assert_eq!(loader.guest_read_bytes(out, 2).unwrap(), b"xy");
    }

    #[test]
    fn test_uni_uconv_from_ucs_bad_handle() {
        let loader = Loader::new_mock();
        let dummy = alloc(&loader, 16);
        loader.guest_write::<u32>(dummy, dummy + 4).unwrap(); // pp_in points into dummy area
        let in_left = alloc(&loader, 4); loader.guest_write::<u32>(in_left, 0).unwrap();
        let pp_out  = alloc(&loader, 4); loader.guest_write::<u32>(pp_out, dummy + 8).unwrap();
        let out_left = alloc(&loader, 4); loader.guest_write::<u32>(out_left, 8).unwrap();

        assert_eq!(
            loader.uni_uconv_from_ucs(0xDEAD, dummy, in_left, pp_out, out_left, 0),
            ULS_INVALID
        );
    }

    // ── UniMapCpToUcsCp ───────────────────────────────────────────────────────

    #[test]
    fn test_uni_map_cp_to_ucs_cp_850() {
        let loader = Loader::new_mock();
        let buf = alloc(&loader, 32);
        assert_eq!(loader.uni_map_cp_to_ucs_cp(850, at(buf), 16), ULS_SUCCESS);

        // Read back the UCS-2 string and decode.
        let mut wchars = Vec::new();
        for i in 0..16 {
            let wc = loader.guest_read::<u16>(buf + i * 2).unwrap();
            if wc == 0 { break; }
            wchars.push(wc);
        }
        let s = String::from_utf16_lossy(&wchars);
        assert_eq!(s, "IBM-850");
    }

    #[test]
    fn test_uni_map_cp_to_ucs_cp_null_buf() {
        let loader = Loader::new_mock();
        assert_eq!(loader.uni_map_cp_to_ucs_cp(437, at(0), 16), ULS_INVALID);
        assert_eq!(loader.uni_map_cp_to_ucs_cp(437, at(0xFFFF_FFF0), 16), ULS_INVALID, "unwritable");
        let buf = alloc(&loader, 32);
        assert_eq!(loader.uni_map_cp_to_ucs_cp(999, at(buf), 16), ULS_INVALID, "no such code page");
    }

    /// `UniMapCpToUcsCp`'s name is one `UniCreateUconvObject` takes, for each
    /// code page a program may have (866 and UTF-8 had none).
    #[test]
    fn every_code_page_has_a_name_that_makes_an_object() {
        for &cp in super::super::stubs::SUPPORTED_CODEPAGES.iter().chain([&CP_UTF8_NUMBER]) {
            let name = cp_to_ibm_name(cp).unwrap_or_else(|| panic!("{cp} has no name"));
            assert!(parse_uconv_name(&name).is_some_and(|p| p == cp || p == CP_UTF8), "{name}");
        }
        assert_eq!(cp_to_ibm_name(999), None);
    }

    /// Code review 2026-12-04: output that cannot be written fails, and
    /// nothing is reported consumed.
    #[test]
    fn unwritable_output_fails_and_consumes_nothing() {
        let loader = Loader::new_mock();
        let name_buf = alloc(&loader, 32);
        write_ucs2(&loader, name_buf, "IBM-437");
        let h_buf = alloc(&loader, 4);
        loader.uni_create_uconv_object(name_buf, h_buf);
        let uobj = loader.guest_read::<u32>(h_buf).unwrap();
        let in_data = alloc(&loader, 8);
        loader.guest_write_bytes(in_data, b"Hi").unwrap();
        let pp_in   = alloc(&loader, 4); loader.guest_write::<u32>(pp_in,   in_data).unwrap();
        let in_left = alloc(&loader, 4); loader.guest_write::<u32>(in_left,  2).unwrap();
        let pp_out  = alloc(&loader, 4); loader.guest_write::<u32>(pp_out,  0xFFFF_FFFE).unwrap();
        let out_left = alloc(&loader, 4); loader.guest_write::<u32>(out_left, 4).unwrap();
        assert_eq!(loader.uni_uconv_to_ucs(uobj, pp_in, in_left, pp_out, out_left, 0), ULS_INVALID);
        assert_eq!(loader.guest_read::<u32>(in_left), Some(2), "nothing consumed");
        assert_eq!(loader.guest_read::<u32>(pp_in), Some(in_data));
    }

    // ── parse_uconv_name ─────────────────────────────────────────────────────

    #[test]
    fn test_parse_uconv_name_ibm_forms() {
        assert_eq!(parse_uconv_name("IBM-850"),  Some(850));
        assert_eq!(parse_uconv_name("IBM850"),   Some(850));
        assert_eq!(parse_uconv_name("IBM-437"),  Some(437));
        assert_eq!(parse_uconv_name("ibm-1252"), Some(1252)); // case-insensitive
        assert_eq!(parse_uconv_name("CP850"),    Some(850));
        assert_eq!(parse_uconv_name("CP-437"),   Some(437));
    }

    #[test]
    fn test_parse_uconv_name_utf8() {
        assert_eq!(parse_uconv_name("UTF-8"),  Some(CP_UTF8));
        assert_eq!(parse_uconv_name("UTF8"),   Some(CP_UTF8));
        assert_eq!(parse_uconv_name("utf-8"),  Some(CP_UTF8));
    }

    #[test]
    fn test_parse_uconv_name_invalid() {
        assert_eq!(parse_uconv_name("BOGUS"),     None);
        assert_eq!(parse_uconv_name("IBM-999"),   None); // unsupported codepage
        assert_eq!(parse_uconv_name(""),           None);
        assert_eq!(parse_uconv_name("IBM-"),       None);
    }

    fn object(loader: &Loader, name: &str) -> u32 {
        let name_buf = alloc(loader, 64);
        write_ucs2(loader, name_buf, name);
        let h_buf = alloc(loader, 4);
        assert_eq!(loader.uni_create_uconv_object(name_buf, h_buf), ULS_SUCCESS);
        loader.guest_read::<u32>(h_buf).unwrap()
    }

    /// The return codes are <ulserrno.h>'s.
    #[test]
    fn uls_codes_are_the_toolkits() {
        assert_eq!((ULS_INVALID, ULS_BADOBJECT, ULS_BUFFERFULL, ULS_BADATTR), (0x2040E, 0x2040F, 0x20412, 0x20415));
    }

    #[test]
    fn strings_convert_with_their_nul_and_stop_at_a_short_buffer() {
        let loader = Loader::new_mock();
        let h = object(&loader, "IBM-850");
        let src = alloc(&loader, 16);
        loader.guest_write_bytes(src, b"A\x82z\0").unwrap(); // 0x82 is é in CP850
        let ucs = alloc(&loader, 32);
        assert_eq!(loader.uni_str_to_ucs(h, at(ucs), at(src), 8), ULS_SUCCESS);
        let units: Vec<u16> = (0..4).map(|i| loader.guest_read::<u16>(ucs + 2 * i).unwrap()).collect();
        assert_eq!(units, [0x41, 0xE9, 0x7A, 0]);
        assert_eq!(loader.uni_str_to_ucs(h, at(ucs), at(src), 3), ULS_BUFFERFULL, "no room for the NUL");
        let out = alloc(&loader, 16);
        assert_eq!(loader.uni_str_from_ucs(h, at(out), at(ucs), 16), ULS_SUCCESS);
        assert_eq!(loader.guest_read_bytes(out, 4).unwrap(), b"A\x82z\0");
        assert_eq!(loader.uni_str_from_ucs(h, at(out), at(ucs), 2), ULS_BUFFERFULL);
        assert_eq!(loader.uni_str_from_ucs(h, at(out), at(ucs), u32::MAX), ULS_INVALID, "a size is an int");
        assert_eq!(loader.uni_str_to_ucs(h, at(ucs), at(src), u32::MAX), ULS_INVALID);
        // A character of two UniChars is not cut in half.
        let h8 = object(&loader, "UTF-8");
        loader.guest_write_bytes(src, "A😀\0".as_bytes()).unwrap();
        loader.guest_write::<u16>(ucs + 2, 0x5555).unwrap();
        assert_eq!(loader.uni_str_to_ucs(h8, at(ucs), at(src), 2), ULS_BUFFERFULL);
        assert_eq!((loader.guest_read::<u16>(ucs), loader.guest_read::<u16>(ucs + 2)), (Some(0x41), Some(0x5555)));
        assert_eq!(loader.uni_str_from_ucs(0x1234, at(out), at(ucs), 16), ULS_BADOBJECT);
    }

    /// The page of `UniStrToUcs`: bytes that are no character, and a
    /// character cut short at the end, are told apart. They were replaced.
    #[test]
    fn a_strings_bad_bytes_are_told() {
        let loader = Loader::new_mock();
        let (src, ucs) = (alloc(&loader, 16), alloc(&loader, 32));
        let convert = |cp: &str, text: &[u8]| {
            loader.guest_write_bytes(src, text).unwrap();
            loader.guest_write_bytes(ucs, &[0x55; 32]).unwrap();
            let rc = loader.uni_str_to_ucs(object(&loader, cp), at(ucs), at(src), 8);
            (rc, [0, 2].map(|i| loader.guest_read::<u16>(ucs + i).unwrap()))
        };
        for (cp, text, want) in [("UTF-8", &b"A\xFFB\0"[..], ULS_ILLEGALSEQUENCE), ("UTF-8", b"A\xE3\x81\0", ULS_INVALID), ("UTF-8", b"A\xE3B\0", ULS_ILLEGALSEQUENCE),
                                 ("IBM-943", b"A\x82\0", ULS_INVALID), ("IBM-943", b"A\x82\x20\0", ULS_ILLEGALSEQUENCE), ("IBM-950", b"A\xA4\0", ULS_INVALID)] {
            assert_eq!(convert(cp, text), (want, [0x41, 0x5555]), "{cp} {text:x?}");
        }
    }

    #[test]
    fn attributes_are_queried_and_set() {
        let loader = Loader::new_mock();
        let h = object(&loader, "IBM-932");
        let attr = alloc(&loader, UCONV_ATTR_SIZE as u32);
        let first = alloc(&loader, 256);
        assert_eq!(loader.uni_query_uconv_object(h, at(attr), UCONV_ATTR_SIZE as u64, at(first), at(0), at(0)), ULS_SUCCESS);
        let b = loader.guest_read_bytes(attr, UCONV_ATTR_SIZE).unwrap();
        assert_eq!((b[4], b[5]), (1, 2), "mixed SBCS / DBCS");
        assert_eq!(loader.guest_read::<u8>(first.wrapping_add(0x81)), Some(2), "a Shift-JIS lead byte");
        assert_eq!(loader.guest_read::<u8>(first.wrapping_add(0x41)), Some(1));
        assert_eq!(loader.uni_query_uconv_object(h, at(attr), 8, at(0), at(0), at(0)), ULS_INVALID, "too small for version 0");
        // One output that cannot be written: none is.
        loader.guest_write_bytes(attr, &[0xAA; UCONV_ATTR_SIZE]).unwrap();
        assert_eq!(loader.uni_query_uconv_object(h, at(attr), UCONV_ATTR_SIZE as u64, at(0), at(0xFFFF_FFF0), at(0)), ULS_INVALID);
        assert_eq!(loader.guest_read_bytes(attr, UCONV_ATTR_SIZE).unwrap(), [0xAA; UCONV_ATTR_SIZE]);
        // Set a substitution character and big-endian output, then read them back.
        let mut set = b.clone();
        set[14..16].copy_from_slice(&0xFEFFu16.to_le_bytes());
        set[24..26].copy_from_slice(&1u16.to_le_bytes());
        set[28] = b'#';
        loader.guest_write_bytes(attr, &set).unwrap();
        assert_eq!(loader.uni_set_uconv_object(h, at(attr)), ULS_SUCCESS);
        assert_eq!(loader.uni_query_uconv_object(h, at(attr), UCONV_ATTR_SIZE as u64, at(0), at(0), at(0)), ULS_SUCCESS);
        let back = loader.guest_read_bytes(attr, UCONV_ATTR_SIZE).unwrap();
        assert_eq!((u16::from_le_bytes([back[14], back[15]]), back[28]), (0xFEFF, b'#'));
        set[12..14].copy_from_slice(&0x1234u16.to_le_bytes());
        loader.guest_write_bytes(attr, &set).unwrap();
        assert_eq!(loader.uni_set_uconv_object(h, at(attr)), ULS_BADATTR, "an unknown endian");
        assert_eq!(byte_tables(CP_UTF8).0[0xE3], 3);
        assert_eq!(byte_tables(850).1[0x80], 0, "no trail bytes in an SBCS codepage");
    }
}
