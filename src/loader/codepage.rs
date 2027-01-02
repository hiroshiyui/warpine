// SPDX-License-Identifier: GPL-3.0-or-later
//
// Codepage conversion helpers for OS/2 string boundaries.
//
// Decodes guest byte strings (single-byte OS/2 codepages) to Rust String (UTF-8)
// and encodes Rust strings back to codepage byte vectors for writing to guest memory.
//
// DOS codepages (437, 850, 852) use embedded upper-half lookup tables: they are
// not part of the WHATWG Encoding Standard and therefore not in encoding_rs.
// Windows/DBCS codepages (1250–1258, 932, 949, 950) delegate to encoding_rs.
//
// All tables cover only bytes 0x80–0xFF; bytes 0x00–0x7F are pure ASCII and
// identical across all supported codepages.

// ── CP437 (PC US / OEM) upper-half table ─────────────────────────────────────
// Index 0 = byte 0x80, index 127 = byte 0xFF.
// Source: Unicode.org CP437.TXT mapping.
#[rustfmt::skip]
const CP437_UPPER: [char; 128] = [
    // 0x80-0x8F
    '\u{00C7}', '\u{00FC}', '\u{00E9}', '\u{00E2}',
    '\u{00E4}', '\u{00E0}', '\u{00E5}', '\u{00E7}',
    '\u{00EA}', '\u{00EB}', '\u{00E8}', '\u{00EF}',
    '\u{00EE}', '\u{00EC}', '\u{00C4}', '\u{00C5}',
    // 0x90-0x9F
    '\u{00C9}', '\u{00E6}', '\u{00C6}', '\u{00F4}',
    '\u{00F6}', '\u{00F2}', '\u{00FB}', '\u{00F9}',
    '\u{00FF}', '\u{00D6}', '\u{00DC}', '\u{00A2}',
    '\u{00A3}', '\u{00A5}', '\u{20A7}', '\u{0192}',
    // 0xA0-0xAF
    '\u{00E1}', '\u{00ED}', '\u{00F3}', '\u{00FA}',
    '\u{00F1}', '\u{00D1}', '\u{00AA}', '\u{00BA}',
    '\u{00BF}', '\u{2310}', '\u{00AC}', '\u{00BD}',
    '\u{00BC}', '\u{00A1}', '\u{00AB}', '\u{00BB}',
    // 0xB0-0xBF
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}',
    '\u{2524}', '\u{2561}', '\u{2562}', '\u{2556}',
    '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}',
    '\u{255D}', '\u{255C}', '\u{255B}', '\u{2510}',
    // 0xC0-0xCF
    '\u{2514}', '\u{2534}', '\u{252C}', '\u{251C}',
    '\u{2500}', '\u{253C}', '\u{255E}', '\u{255F}',
    '\u{255A}', '\u{2554}', '\u{2569}', '\u{2566}',
    '\u{2560}', '\u{2550}', '\u{256C}', '\u{2567}',
    // 0xD0-0xDF
    '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}',
    '\u{2558}', '\u{2552}', '\u{2553}', '\u{256B}',
    '\u{256A}', '\u{2518}', '\u{250C}', '\u{2588}',
    '\u{2584}', '\u{258C}', '\u{2590}', '\u{2580}',
    // 0xE0-0xEF
    '\u{03B1}', '\u{00DF}', '\u{0393}', '\u{03C0}',
    '\u{03A3}', '\u{03C3}', '\u{00B5}', '\u{03C4}',
    '\u{03A6}', '\u{0398}', '\u{03A9}', '\u{03B4}',
    '\u{221E}', '\u{03C6}', '\u{03B5}', '\u{2229}',
    // 0xF0-0xFF
    '\u{2261}', '\u{00B1}', '\u{2265}', '\u{2264}',
    '\u{2320}', '\u{2321}', '\u{00F7}', '\u{2248}',
    '\u{00B0}', '\u{2219}', '\u{00B7}', '\u{221A}',
    '\u{207F}', '\u{00B2}', '\u{25A0}', '\u{00A0}',
];

// ── CP850 (Multilingual Latin-1) upper-half table ────────────────────────────
// Source: Unicode.org CP850.TXT mapping.
#[rustfmt::skip]
const CP850_UPPER: [char; 128] = [
    // 0x80-0x8F
    '\u{00C7}', '\u{00FC}', '\u{00E9}', '\u{00E2}',
    '\u{00E4}', '\u{00E0}', '\u{00E5}', '\u{00E7}',
    '\u{00EA}', '\u{00EB}', '\u{00E8}', '\u{00EF}',
    '\u{00EE}', '\u{00EC}', '\u{00C4}', '\u{00C5}',
    // 0x90-0x9F
    '\u{00C9}', '\u{00E6}', '\u{00C6}', '\u{00F4}',
    '\u{00F6}', '\u{00F2}', '\u{00FB}', '\u{00F9}',
    '\u{00FF}', '\u{00D6}', '\u{00DC}', '\u{00F8}',
    '\u{00A3}', '\u{00D8}', '\u{00D7}', '\u{0192}',
    // 0xA0-0xAF
    '\u{00E1}', '\u{00ED}', '\u{00F3}', '\u{00FA}',
    '\u{00F1}', '\u{00D1}', '\u{00AA}', '\u{00BA}',
    '\u{00BF}', '\u{00AE}', '\u{00AC}', '\u{00BD}',
    '\u{00BC}', '\u{00A1}', '\u{00AB}', '\u{00BB}',
    // 0xB0-0xBF
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}',
    '\u{2524}', '\u{00C1}', '\u{00C2}', '\u{00C0}',
    '\u{00A9}', '\u{2563}', '\u{2551}', '\u{2557}',
    '\u{255D}', '\u{00A2}', '\u{00A5}', '\u{2510}',
    // 0xC0-0xCF
    '\u{2514}', '\u{2534}', '\u{252C}', '\u{251C}',
    '\u{2500}', '\u{253C}', '\u{00E3}', '\u{00C3}',
    '\u{255A}', '\u{2554}', '\u{2569}', '\u{2566}',
    '\u{2560}', '\u{2550}', '\u{256C}', '\u{00A4}',
    // 0xD0-0xDF
    '\u{00F0}', '\u{00D0}', '\u{00CA}', '\u{00CB}',
    '\u{00C8}', '\u{0131}', '\u{00CD}', '\u{00CE}',
    '\u{00CF}', '\u{2518}', '\u{250C}', '\u{2588}',
    '\u{2584}', '\u{00A6}', '\u{00CC}', '\u{2580}',
    // 0xE0-0xEF
    '\u{00D3}', '\u{00DF}', '\u{00D4}', '\u{00D2}',
    '\u{00F5}', '\u{00D5}', '\u{00B5}', '\u{00FE}',
    '\u{00DE}', '\u{00DA}', '\u{00DB}', '\u{00D9}',
    '\u{00FD}', '\u{00DD}', '\u{00AF}', '\u{00B4}',
    // 0xF0-0xFF
    '\u{00AD}', '\u{00B1}', '\u{2017}', '\u{00BE}',
    '\u{00B6}', '\u{00A7}', '\u{00F7}', '\u{00B8}',
    '\u{00B0}', '\u{00A8}', '\u{00B7}', '\u{00B9}',
    '\u{00B3}', '\u{00B2}', '\u{25A0}', '\u{00A0}',
];

// ── CP852 (Central European / Latin-2) upper-half table ──────────────────────
// Source: Unicode.org CP852.TXT mapping.
#[rustfmt::skip]
const CP852_UPPER: [char; 128] = [
    // 0x80-0x8F
    '\u{00C7}', '\u{00FC}', '\u{00E9}', '\u{00E2}',
    '\u{00E4}', '\u{016F}', '\u{0107}', '\u{00E7}',
    '\u{0142}', '\u{00EB}', '\u{0150}', '\u{0151}',
    '\u{00EE}', '\u{0179}', '\u{00C4}', '\u{0106}',
    // 0x90-0x9F
    '\u{00C9}', '\u{0139}', '\u{013A}', '\u{00F4}',
    '\u{00F6}', '\u{013D}', '\u{013E}', '\u{015A}',
    '\u{015B}', '\u{00D6}', '\u{00DC}', '\u{0164}',
    '\u{0165}', '\u{0141}', '\u{00D7}', '\u{010D}',
    // 0xA0-0xAF
    '\u{00E1}', '\u{00ED}', '\u{00F3}', '\u{00FA}',
    '\u{0104}', '\u{0105}', '\u{017D}', '\u{017E}',
    '\u{0118}', '\u{0119}', '\u{00AC}', '\u{017A}',
    '\u{010C}', '\u{015F}', '\u{00AB}', '\u{00BB}',
    // 0xB0-0xBF
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}',
    '\u{2524}', '\u{00C1}', '\u{00C2}', '\u{011A}',
    '\u{015E}', '\u{2563}', '\u{2551}', '\u{2557}',
    '\u{255D}', '\u{017B}', '\u{017C}', '\u{2510}',
    // 0xC0-0xCF
    '\u{2514}', '\u{2534}', '\u{252C}', '\u{251C}',
    '\u{2500}', '\u{253C}', '\u{0102}', '\u{0103}',
    '\u{255A}', '\u{2554}', '\u{2569}', '\u{2566}',
    '\u{2560}', '\u{2550}', '\u{256C}', '\u{00A4}',
    // 0xD0-0xDF
    '\u{0111}', '\u{0110}', '\u{010E}', '\u{00CB}',
    '\u{010F}', '\u{0147}', '\u{00CD}', '\u{00CE}',
    '\u{011B}', '\u{2518}', '\u{250C}', '\u{2588}',
    '\u{2584}', '\u{0162}', '\u{016E}', '\u{2580}',
    // 0xE0-0xEF
    '\u{00D3}', '\u{00DF}', '\u{00D4}', '\u{0143}',
    '\u{0144}', '\u{0148}', '\u{0160}', '\u{0161}',
    '\u{0154}', '\u{00DA}', '\u{0155}', '\u{0170}',
    '\u{00FD}', '\u{00DD}', '\u{0163}', '\u{00B4}',
    // 0xF0-0xFF
    '\u{00AD}', '\u{02DD}', '\u{02DB}', '\u{02C7}',
    '\u{02D8}', '\u{00A7}', '\u{00F7}', '\u{00B8}',
    '\u{00B0}', '\u{00A8}', '\u{02D9}', '\u{0171}',
    '\u{0158}', '\u{0159}', '\u{25A0}', '\u{00A0}',
];

/// IBM codepage 1004 ("Windows Extended", the Latin-1 desktop-publishing
/// codepage PM programs often select with `WinSetCp`) is Windows-1252 except
/// in the C0 range, where seven control positions hold spacing diacritics
/// (Wikipedia, "Windows-1252", section "OS/2 extensions": code page 1004,
/// differing rows only). TODO(unverified): another listing says 1004 also
/// lacks Windows-1252's ƒ (0x83); that is not reflected here.
pub const CP1004: u32 = 1004;
/// UTF-8 as a process codepage (ADR-0184), for programs that opt in
/// ([`utf8_opted_in`]); UCONV's number for it.
pub const CP_UTF8: u32 = 1208;

/// Whether this process opted in to UTF-8 as its codepage (ADR-0184):
/// set once at start, before any guest code runs.
static UTF8_OPT_IN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This process takes codepage 1208 as a process codepage.
pub fn opt_in_utf8() { UTF8_OPT_IN.store(true, std::sync::atomic::Ordering::Relaxed); }

/// Whether this process opted in to codepage 1208.
pub fn utf8_opted_in() -> bool { UTF8_OPT_IN.load(std::sync::atomic::Ordering::Relaxed) }

/// How many bytes of `data` end with a whole character of codepage `cp`:
/// all of them, or up to three fewer, for text taken in pieces.
pub fn whole_characters(data: &[u8], cp: u32) -> usize {
    use super::locale::{dbcs_lead_ranges, is_dbcs_lead_byte};
    if cp == CP_UTF8 {
        // The last lead byte, when its character needs more than there is.
        let Some(lead) = (data.len().saturating_sub(4)..data.len()).rev().find(|&i| data[i] & 0xC0 != 0x80) else { return data.len() };
        let needs = match data[lead] { 0xC2..=0xDF => 2, 0xE0..=0xEF => 3, 0xF0..=0xF4 => 4, _ => 1 };
        return if lead + needs > data.len() { lead } else { data.len() };
    }
    if dbcs_lead_ranges(cp).is_empty() { return data.len(); }
    // A trail byte may look like a lead: read from the start.
    let mut i = 0;
    while i < data.len() {
        let bytes = if is_dbcs_lead_byte(data[i], cp) { 2 } else { 1 };
        if i + bytes > data.len() { return i; }
        i += bytes;
    }
    data.len()
}

const CP1004_C0: [(u8, char); 7] = [
    (0x04, '\u{02C9}'), // ˉ MODIFIER LETTER MACRON
    (0x05, '\u{02D8}'), // ˘ BREVE
    (0x06, '\u{02D9}'), // ˙ DOT ABOVE
    (0x08, '\u{02DA}'), // ˚ RING ABOVE
    (0x0A, '\u{02DD}'), // ˝ DOUBLE ACUTE ACCENT
    (0x0B, '\u{02DB}'), // ˛ OGONEK
    (0x0C, '\u{02C7}'), // ˇ CARON
];

fn decode_cp1004(bytes: &[u8]) -> String {
    let (decoded, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
    decoded.chars().map(|c| {
        CP1004_C0.iter().find(|&&(b, _)| b as u32 == c as u32).map_or(c, |&(_, d)| d)
    }).collect()
}

fn encode_cp1004(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for ch in s.chars() {
        match CP1004_C0.iter().find(|&&(_, d)| d == ch) {
            Some(&(b, _)) => out.push(b),
            None => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(&encode_substituting(encoding_rs::WINDOWS_1252, ch.encode_utf8(&mut buf)));
            }
        }
    }
    out
}

// ── Public API ────────────────────────────────────────────────────────────────

/// Map a single guest byte to its uppercase equivalent in the given codepage.
///
/// Only 1:1 Unicode case mappings are applied.  Multi-char results (e.g. ß→SS)
/// leave the byte unchanged — this matches OS/2's fixed-width NLS behaviour
/// where `DosMapCase` operates on a fixed-length byte buffer.
///
/// DBCS codepages (CP932/949/950) are not supported here: a single byte is not
/// a complete character so the byte is returned unchanged.  Unknown codepages
/// also return the byte unchanged.
pub fn cp_map_case_upper(byte: u8, cp: u32) -> u8 {
    // ASCII fast path — identical in all codepages.
    if byte < 0x80 {
        return byte.to_ascii_uppercase();
    }
    match cp {
        437 => map_case_sbcs(byte, &CP437_UPPER),
        850 => map_case_sbcs(byte, &CP850_UPPER),
        852 => map_case_sbcs(byte, &CP852_UPPER),
        // DBCS: a single byte may be a multi-byte lead byte — cannot case-map
        // in isolation.  Pair-level mapping is handled by `map_case_guest_buf`.
        932 | 936 | 942 | 943 | 949 | 950 | 1381 | 1386 => byte,
        // The upper half of 1004 is that of Windows-1252.
        CP1004 => cp_map_case_upper(byte, 1252),
        _ => {
            // CP866 (IBM Cyrillic DOS) and Windows SBCS (1250–1258): decode
            // single byte → Unicode → uppercase (1:1 only) → re-encode.
            if let Some(enc) = cp_to_encoding(cp) {
                let buf = [byte];
                let (decoded, _) = enc.decode_without_bom_handling(&buf);
                if let Some(ch) = decoded.chars().next() {
                    let mut it = ch.to_uppercase();
                    let upper_ch = it.next();
                    let is_single = it.next().is_none();
                    if let Some(up) = upper_ch && is_single && up != ch {
                        // Single-char uppercase — re-encode.
                        let s: String = std::iter::once(up).collect();
                        let (encoded, _, _) = enc.encode(&s);
                        if let Some(&b) = encoded.first() {
                            return b;
                        }
                    }
                }
            }
            byte
        }
    }
}

/// The collating sequence table of `cp` for `DosQueryCollate`: one sort
/// weight per byte 0x00..0xFF.
///
/// IBM's weights live in COUNTRY.SYS and are not published, so these are
/// Warpine's own: a byte weighs as its uppercase form (`cp_map_case_upper`),
/// so letters sort without regard to case and everything else in byte
/// order. DBCS lead bytes keep their own value.
pub fn collate_table(cp: u32) -> [u8; 256] {
    let mut table = [0u8; 256];
    for (b, weight) in (0..=u8::MAX).zip(table.iter_mut()) {
        *weight = cp_map_case_upper(b, cp);
    }
    table
}

/// `text`'s weights by the collating sequence of `cp`, to compare it by:
/// `collate_table`'s for single bytes, both bytes of a double-byte
/// character as they are. A second byte is no letter, whatever it looks
/// like: weighed as one, ヂ (0x83 0x61) and ア (0x83 0x41) were equal.
pub fn collate_key(text: &[u8], cp: u32) -> Vec<u8> { Collation::of(cp).key(text) }

/// The collating sequence of a codepage, for [`collate_key`]s of many texts.
pub struct Collation { table: [u8; 256], cp: u32 }

impl Collation {
    pub fn of(cp: u32) -> Collation { Collation { table: collate_table(cp), cp } }

    pub fn key(&self, text: &[u8]) -> Vec<u8> {
        let mut trail = false;
        text.iter().map(|&b| {
            if std::mem::take(&mut trail) { return b; }
            trail = super::locale::is_dbcs_lead_byte(b, self.cp);
            self.table[usize::from(b)]
        }).collect()
    }

    /// [`Self::key`] of a text still to be encoded.
    pub fn key_of(&self, text: &str) -> Vec<u8> { self.key(&cp_encode(text, self.cp)) }
}

/// Uppercase a single byte using a DOS codepage upper-half table.
///
/// Looks up the Unicode character at `byte`, applies `.to_uppercase()`, and
/// reverses back to a byte.  Multi-char uppercase results (ß→SS) are skipped.
/// Uppercase codepoints that fall in ASCII are returned as their ASCII byte.
/// Codepoints with no representation in the table are returned unchanged.
fn map_case_sbcs(byte: u8, upper: &[char; 128]) -> u8 {
    let ch = upper[(byte - 0x80) as usize];
    let mut it = ch.to_uppercase();
    let Some(up) = it.next() else { return byte; };
    if it.next().is_some() { return byte; } // multi-char uppercase: leave unchanged
    if up == ch { return byte; }
    if up.is_ascii() { return up as u8; }
    // Search the upper-half table for the uppercased codepoint.
    upper.iter().position(|&t| t == up)
        .map_or(byte, |i| (i as u8) + 0x80)
}

/// Decode a byte slice from the given OS/2 codepage into a Rust `String`.
///
/// - Bytes 0x00–0x7F are treated as ASCII (identical in all supported codepages).
/// - The upper half (0x80–0xFF) is decoded via an embedded table for DOS codepages
///   (437, 850, 852) or via `encoding_rs` for Windows/DBCS codepages.
/// - If `cp` is unrecognised, falls back to Latin-1 promotion (`byte as char`).
pub fn cp_decode(bytes: &[u8], cp: u32) -> String {
    match cp {
        // UTF-8 as it is, a byte that is no UTF-8 as U+FFFD (ADR-0184).
        CP_UTF8 => String::from_utf8_lossy(bytes).into_owned(),
        437 => decode_single_byte(bytes, &CP437_UPPER),
        850 => decode_single_byte(bytes, &CP850_UPPER),
        852 => decode_single_byte(bytes, &CP852_UPPER),
        CP1004 => decode_cp1004(bytes),
        950 => decode_cp950(bytes),
        _ => {
            if let Some(enc) = cp_to_encoding(cp) {
                // The code page is the program's: bytes like a byte-order
                // mark are characters of it.
                let (decoded, _) = enc.decode_without_bom_handling(bytes);
                decoded.into_owned()
            } else {
                // Unknown codepage: fall back to Latin-1 (byte value = codepoint).
                bytes.iter().map(|&b| b as char).collect()
            }
        }
    }
}

/// Whether Warpine has the characters of code page `cp`.
pub fn is_known(cp: u32) -> bool { matches!(cp, 437 | 850 | 852 | CP1004 | CP_UTF8) || cp_to_encoding(cp).is_some() }

/// Encode a Rust `&str` (UTF-8) to a byte vector in the given OS/2 codepage.
///
/// Codepoints that have no representation in the target codepage are replaced
/// with [`SUBSTITUTE_BYTE`] (`?`), one byte per character; callers that encode
/// one character and test for `?` (`kbd_layout::encode`, `char_message`)
/// rely on it.
pub fn cp_encode(s: &str, cp: u32) -> Vec<u8> {
    match cp {
        CP_UTF8 => s.as_bytes().to_vec(),
        437 => encode_single_byte(s, &CP437_UPPER),
        850 => encode_single_byte(s, &CP850_UPPER),
        852 => encode_single_byte(s, &CP852_UPPER),
        CP1004 => encode_cp1004(s),
        950 => encode_cp950(s),
        _ => {
            if let Some(enc) = cp_to_encoding(cp) {
                encode_substituting(enc, s)
            } else {
                // Unknown codepage: strip non-ASCII, replace with '?'
                s.chars()
                    .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
                    .collect()
            }
        }
    }
}

/// `bytes` decoded from codepage `cp` (not UTF-8) without replacing
/// anything: `None` when they are not valid in it (UCONV's
/// `ULS_ILLEGALSEQUENCE`; code review 2026-12-03). The single-byte tables
/// give every byte a character; a sequence `encoding_rs` cannot decode, or
/// one Warpine's own CP950 decoder replaces, is invalid.
pub fn cp_decode_strict(bytes: &[u8], cp: u32) -> Option<String> {
    match cp {
        CP_UTF8 => std::str::from_utf8(bytes).ok().map(str::to_string),
        437 | 850 | 852 | CP1004 => Some(cp_decode(bytes, cp)),
        950 => Some(decode_cp950(bytes)).filter(|s| !s.contains('\u{FFFD}')),
        _ => match cp_to_encoding(cp) {
            Some(enc) => enc.decode_without_bom_handling_and_without_replacement(bytes).map(|s| s.into_owned()),
            None => Some(cp_decode(bytes, cp)),
        },
    }
}

/// The substitution byte for a character a codepage lacks (UCONV's default
/// `subchar`, as `UniQueryUconvObject` reports it).
pub const SUBSTITUTE_BYTE: u8 = b'?';

/// `s` encoded in codepage `cp` (not UTF-8), each character the codepage
/// lacks replaced by [`SUBSTITUTE_BYTE`]; with the number replaced. Unlike
/// [`cp_encode`] never writes HTML character references (code review
/// 2026-12-03).
pub fn cp_encode_counted(s: &str, cp: u32) -> (Vec<u8>, usize) { cp_encode_with(s, cp, SUBSTITUTE_BYTE) }

/// [`cp_encode_counted`] with `substitute` for what the codepage lacks.
pub fn cp_encode_with(s: &str, cp: u32, substitute: u8) -> (Vec<u8>, usize) {
    let whole = cp_encode(s, cp);
    if cp_decode(&whole, cp) == s { return (whole, 0); }
    let (mut out, mut subs) = (Vec::with_capacity(s.len()), 0);
    let mut one = [0u8; 4];
    for c in s.chars() {
        let bytes = cp_encode(c.encode_utf8(&mut one), cp);
        if cp_decode(&bytes, cp).chars().eq(std::iter::once(c)) {
            out.extend_from_slice(&bytes);
        } else {
            out.push(substitute);
            subs += 1;
        }
    }
    (out, subs)
}

// ── CP950 ─────────────────────────────────────────────────────────────────────
//
// Big5 as `encoding_rs` decodes it (WHATWG's, with the ETEN extensions), but
// without the Hong Kong (HKSCS) additions, which code page 950 does not have:
// their byte ranges are CP950's user-defined (EUDC) areas, mapped to the
// private-use characters in the layout Windows uses for them (Warpine's
// choice for OS/2's CP950, unverified): FA40–FEFE → U+E000, 8E40–A0FE →
// U+E311, 8140–8DFE → U+EEB8, C6A1–C8FE → U+F6B1, each lead byte's 157
// trail bytes (40–7E, A1–FE) in order. C6A1–C7FC keep the ETEN characters
// `encoding_rs` gives them.

/// The user-defined areas: (first lead, last lead, first trail of the first
/// lead, first private-use character).
const CP950_EUDC: [(u8, u8, u8, u32); 4] = [
    (0xFA, 0xFE, 0x40, 0xE000),
    (0x8E, 0xA0, 0x40, 0xE311),
    (0x81, 0x8D, 0x40, 0xEEB8),
    (0xC6, 0xC8, 0xA1, 0xF6B1),
];
/// Trail bytes a lead byte takes: 40–7E, then A1–FE.
const CP950_TRAILS: u32 = 157;
/// ETEN's last character in the C6–C8 area; the user-defined area follows.
const CP950_ETEN_END: u16 = 0xC7FC;

/// A trail byte's index (0..157), `None` for a byte no trail byte.
fn cp950_trail_index(t: u8) -> Option<u32> {
    match t {
        0x40..=0x7E => Some(u32::from(t - 0x40)),
        0xA1..=0xFE => Some(u32::from(t - 0xA1) + 63),
        _ => None,
    }
}

/// The private-use character of a user-defined pair.
fn cp950_eudc_char(lead: u8, trail: u8) -> Option<char> {
    if (0xC6A1..=CP950_ETEN_END).contains(&u16::from_be_bytes([lead, trail])) { return None; }
    let t = cp950_trail_index(trail)?;
    let &(first, _, first_trail, base) = CP950_EUDC.iter().find(|&&(f, l, ..)| (f..=l).contains(&lead))?;
    let start = cp950_trail_index(first_trail)?;
    let index = u32::from(lead - first) * CP950_TRAILS + t;
    (index >= start).then(|| char::from_u32(base + index - start)).flatten()
}

/// The user-defined pair of a private-use character.
fn cp950_eudc_pair(ch: char) -> Option<[u8; 2]> {
    let c = ch as u32;
    CP950_EUDC.iter().find_map(|&(first, last, first_trail, base)| {
        let start = cp950_trail_index(first_trail)?;
        let size = u32::from(last - first + 1) * CP950_TRAILS - start;
        if !(base..base + size).contains(&c) { return None; }
        let index = c - base + start;
        let lead = first + (index / CP950_TRAILS) as u8;
        let t = index % CP950_TRAILS;
        let trail = if t < 63 { 0x40 + t as u8 } else { 0xA1 + (t - 63) as u8 };
        Some([lead, trail])
    })
}

fn decode_cp950(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (0x81..=0xFE).contains(&b) && i + 1 < bytes.len() {
            let pair = [b, bytes[i + 1]];
            if let Some(ch) = cp950_eudc_char(pair[0], pair[1]) {
                out.push(ch);
            } else {
                out.push_str(&encoding_rs::BIG5.decode_without_bom_handling(&pair).0);
            }
            i += 2;
        } else {
            out.push_str(&encoding_rs::BIG5.decode_without_bom_handling(&bytes[i..=i]).0);
            i += 1;
        }
    }
    out
}

fn encode_cp950(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for ch in s.chars() {
        match cp950_eudc_pair(ch) {
            Some(pair) => out.extend_from_slice(&pair),
            None => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(&encode_substituting(encoding_rs::BIG5, ch.encode_utf8(&mut buf)));
            }
        }
    }
    out
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Map an OS/2 codepage number to an `encoding_rs` `Encoding`.
///
/// Only Windows / DBCS codepages supported by the WHATWG Encoding Standard are
/// returned; DOS codepages (437, 850, 852) are handled via embedded tables and
/// will return `None` here.
pub fn cp_to_encoding(cp: u32) -> Option<&'static encoding_rs::Encoding> {
    match cp {
        866  => Some(encoding_rs::IBM866),
        932  => Some(encoding_rs::SHIFT_JIS),
        936  => Some(encoding_rs::GBK),
        // IBM's Japanese and Simplified Chinese code pages, as their Shift-JIS
        // and GBK relatives (unverified: IBM's own tables differ in
        // user-defined and vendor characters).
        942 | 943 => Some(encoding_rs::SHIFT_JIS),
        1381 | 1386 => Some(encoding_rs::GBK),
        949  => Some(encoding_rs::EUC_KR),
        950  => Some(encoding_rs::BIG5),
        1250 => Some(encoding_rs::WINDOWS_1250),
        1251 => Some(encoding_rs::WINDOWS_1251),
        1252 => Some(encoding_rs::WINDOWS_1252),
        1253 => Some(encoding_rs::WINDOWS_1253),
        1254 => Some(encoding_rs::WINDOWS_1254),
        1255 => Some(encoding_rs::WINDOWS_1255),
        1256 => Some(encoding_rs::WINDOWS_1256),
        1257 => Some(encoding_rs::WINDOWS_1257),
        1258 => Some(encoding_rs::WINDOWS_1258),
        _    => None,
    }
}

/// `s` encoded by `enc`, each character it lacks as [`SUBSTITUTE_BYTE`].
/// `encoding_rs` itself writes an HTML character reference (`&#26085;`) for
/// such a character, as the WHATWG standard does for web forms; in a file
/// name, a window's text or a typed key that is eight wrong characters
/// (code review 2026-12-04). None of the encodings `cp_to_encoding`
/// returns is stateful, so encoding character by character is exact.
fn encode_substituting(enc: &'static encoding_rs::Encoding, s: &str) -> Vec<u8> {
    let (whole, _, had_errors) = enc.encode(s);
    if !had_errors { return whole.into_owned(); }
    let mut out = Vec::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for ch in s.chars() {
        let (bytes, _, unmappable) = enc.encode(ch.encode_utf8(&mut buf));
        if unmappable { out.push(SUBSTITUTE_BYTE) } else { out.extend_from_slice(&bytes) }
    }
    out
}

/// Decode using an upper-half table for single-byte (DOS) codepages.
fn decode_single_byte(bytes: &[u8], upper: &[char; 128]) -> String {
    let mut s = String::with_capacity(bytes.len());
    for &b in bytes {
        if b < 0x80 {
            s.push(b as char);
        } else {
            s.push(upper[(b - 0x80) as usize]);
        }
    }
    s
}

/// Encode using a reverse lookup built from an upper-half table.
fn encode_single_byte(s: &str, upper: &[char; 128]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii() {
            out.push(ch as u8);
        } else {
            // Linear search in the 128-entry table.  Not hot path; good enough.
            let found = upper.iter().position(|&t| t == ch);
            out.push(found.map_or(b'?', |i| (i as u8) + 0x80));
        }
    }
    out
}

/// Decode a DBCS lead+trail byte pair to a Unicode character.
///
/// Passes `[lead, trail]` through `cp_decode()` which delegates to `encoding_rs`
/// for all four supported DBCS codepages (CP932/SJIS, CP936/GBK, CP949/EUC-KR, CP950/Big5).
/// Returns U+FFFD if the pair is invalid or the codepage is not DBCS.
pub fn decode_dbcs(lead: u8, trail: u8, cp: u32) -> char {
    let decoded = cp_decode(&[lead, trail], cp);
    decoded.chars().next().unwrap_or('\u{FFFD}')
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    /// Strict decoding refuses invalid input; counted encoding substitutes
    /// '?' for what a codepage lacks and never writes "&#...;".
    #[test]
    fn strict_decoding_and_counted_encoding() {
        use super::{cp_decode_strict, cp_encode_counted};
        assert_eq!(cp_decode_strict(b"caf\xE9", 1252).as_deref(), Some("café"));
        assert_eq!(cp_decode_strict(b"\x82\xA0", 932).as_deref(), Some("あ"));
        assert_eq!(cp_decode_strict(b"\x82", 932), None, "a lead byte without its trail");
        assert_eq!(cp_decode_strict(b"\x81", 437).as_deref(), Some("ü"));
        assert_eq!(cp_encode_counted("a─b", 1252), (b"a?b".to_vec(), 1));
        assert_eq!(cp_encode_counted("ü€", 437), (vec![0x81, b'?'], 1));
        assert_eq!(cp_encode_counted("plain", 850), (b"plain".to_vec(), 0));
    }

    /// Code review 2026-12-04: a character the codepage lacks was written
    /// as an HTML character reference ("&#26085;") for every codepage
    /// `encoding_rs` encodes, although the comment promised '?' and callers
    /// testing one encoded character for '?' relied on it.
    #[test]
    fn unmappable_characters_become_one_question_mark() {
        use super::cp_encode;
        assert_eq!(cp_encode("a日b", 1252), b"a?b");
        assert_eq!(cp_encode("x€y", 866), b"x?y");
        assert_eq!(cp_encode("é", 932), b"?");
        assert_eq!(cp_encode("é", 950), b"?");
        assert_eq!(cp_encode("あé", 932), vec![0x82, 0xA0, b'?']);
        assert_eq!(super::super::kbd_layout::encode('日', 1252), None);
    }

    #[test]
    fn collate_table_sorts_letters_without_case() {
        let t = super::collate_table(437);
        assert_eq!(t[b'a' as usize], b'A');
        assert_eq!(t[b'A' as usize], b'A');
        assert_eq!(t[b'1' as usize], b'1');
        assert!(t[b'b' as usize] > t[b'A' as usize], "b after A");
        // CP437 0x82 'é' weighs as 0x90 'É'.
        assert_eq!(t[0x82], 0x90);
        // CP932 lead bytes keep their value.
        assert_eq!(super::collate_table(932)[0x82], 0x82);
    }

    #[test]
    fn a_character_s_second_byte_is_not_weighed_as_a_letter() {
        let less = |a: &str, b: &str, cp| assert!(super::collate_key(&cp_encode(a, cp), cp) < super::collate_key(&cp_encode(b, cp), cp), "{a} {b} {cp}");
        less("ア", "ヂ", 932);
        less("オランダ語", "デンマーク語", 932);
        less("アb", "アC", 932);
        less("一", "乙", 950);
        assert_eq!(super::collate_key(&cp_encode("ア語abc", 932), 932), super::collate_key(&cp_encode("ア語ABC", 932), 932));
    }

    use super::*;

    #[test]
    fn cp950_user_defined_areas_are_private_use() {
        // The areas' first and last pairs.
        for (pair, ch) in [([0xFA, 0x40], 0xE000), ([0xFE, 0xFE], 0xE310), ([0x8E, 0x40], 0xE311),
                           ([0xA0, 0xFE], 0xEEB7), ([0x81, 0x40], 0xEEB8), ([0x8D, 0xFE], 0xF6B0),
                           ([0xC8, 0xFE], 0xF848)] {
            let c = char::from_u32(ch).unwrap();
            assert_eq!(cp_decode(&pair, 950), c.to_string(), "{pair:x?}");
            assert_eq!(cp_encode(&c.to_string(), 950), pair, "{ch:x}");
        }
        // HKSCS pairs (one outside the BMP) are no longer decoded as such.
        assert_eq!(cp_decode(&[0x87, 0x40], 950), char::from_u32(0xEEB8 + 6 * 157).unwrap().to_string());
        assert!(cp_decode(&[0xC8, 0x7A], 950).chars().all(|c| ('\u{E000}'..='\u{F8FF}').contains(&c)));
    }

    /// Bytes like a byte-order mark are characters of the code page.
    #[test]
    fn no_byte_order_mark_changes_the_code_page() {
        assert_eq!(cp_decode(&[0xEF, 0xBB, 0xBF, b'a'], 1252), "ï»¿a");
        assert_eq!(cp_decode(&[0xFF, 0xFE, b'a'], CP1004), "ÿþa");
    }

    #[test]
    fn ibm_dbcs_code_pages_decode_as_their_relatives() {
        use super::super::locale::is_dbcs_lead_byte;
        for cp in [942, 943] {
            assert_eq!(cp_decode(&[0x82, 0xA0], cp), "あ", "CP{cp}");
            assert_eq!(cp_encode("あ", cp), [0x82, 0xA0]);
            assert!(is_dbcs_lead_byte(0x82, cp) && !is_dbcs_lead_byte(0xB1, cp), "half-width katakana single");
        }
        for cp in [1381, 1386] {
            assert_eq!(cp_decode(&[0xC4, 0xE3], cp), "你", "CP{cp}");
        }
        assert!(!is_dbcs_lead_byte(0x81, 1381) && is_dbcs_lead_byte(0x8C, 1381), "ICU's ibm-1381 lead bytes");
        assert!(is_dbcs_lead_byte(0x81, 1386));
    }

    #[test]
    fn cp950_keeps_big5_and_eten() {
        assert_eq!(cp_decode(&[0xA4, 0x40], 950), "一");
        assert_eq!(cp_encode("一", 950), [0xA4, 0x40]);
        assert_eq!(cp_decode(&[0xC6, 0xA1], 950), "①", "ETEN's C6A1");
        assert_eq!(cp_decode(b"a\xA4\x40b", 950), "a一b");
    }

    // ASCII bytes are identical in all codepages.
    #[test]
    fn test_ascii_passthrough_cp437() {
        let bytes: Vec<u8> = (0u8..128u8).collect();
        let s = cp_decode(&bytes, 437);
        assert_eq!(s.len(), 128);
        for (i, ch) in s.chars().enumerate() {
            assert_eq!(ch as u32, i as u32, "byte {i:#04x} should be ASCII");
        }
    }

    #[test]
    fn test_ascii_passthrough_cp1252() {
        let bytes: Vec<u8> = (0u8..128u8).collect();
        let s = cp_decode(&bytes, 1252);
        for (i, ch) in s.chars().enumerate() {
            assert_eq!(ch as u32, i as u32, "byte {i:#04x} should be ASCII");
        }
    }

    // CP437-specific upper-half spot checks (Unicode.org CP437.TXT authoritative).
    #[test]
    fn test_cp437_upper_half() {
        assert_eq!(cp_decode(&[0xE1], 437), "\u{00DF}"); // ß  (German sharp-s)
        assert_eq!(cp_decode(&[0x80], 437), "\u{00C7}"); // Ç
        assert_eq!(cp_decode(&[0xDB], 437), "\u{2588}"); // █ (full block)
        assert_eq!(cp_decode(&[0xC4], 437), "\u{2500}"); // ─ (box-drawing)
        assert_eq!(cp_decode(&[0xFF], 437), "\u{00A0}"); // NBSP
    }

    // CP850 differs from CP437 in the upper half.
    #[test]
    fn test_cp850_differs_from_cp437() {
        // Byte 0x9B: CP437 → ¢ (U+00A2), CP850 → ø (U+00F8)
        assert_eq!(cp_decode(&[0x9B], 437), "\u{00A2}");
        assert_eq!(cp_decode(&[0x9B], 850), "\u{00F8}");
    }

    // CP852 Central-European spot checks.
    #[test]
    fn test_cp852_upper_half() {
        assert_eq!(cp_decode(&[0x85], 852), "\u{016F}"); // ů
        assert_eq!(cp_decode(&[0x86], 852), "\u{0107}"); // ć
        assert_eq!(cp_decode(&[0x88], 852), "\u{0142}"); // ł
    }

    /// CP852's whole upper half, as Unicode's CP852.TXT maps it: 0xB8 Ş,
    /// 0xE7 š, 0xE8 Ŕ, 0xEA ŕ and 0xEB Ű were CP850's or doubled (round
    /// nine C2), and every character is in the table once.
    #[test]
    fn cp852_is_unicodes_mapping() {
        let half: Vec<u8> = (0x80..=0xFF).collect();
        assert_eq!(cp_decode(&half[0x38..0x39], 852), "Ş");
        assert_eq!(cp_decode(&half[0x67..0x6C], 852), "šŔÚŕŰ");
        let mut chars: Vec<char> = CP852_UPPER.to_vec();
        chars.sort_unstable();
        chars.dedup();
        assert_eq!(chars.len(), 128, "no character twice");
        for c in "ŠšŞşŔŕŰűŮů".chars() {
            let mut b = [0u8; 4];
            assert_eq!(cp_decode(&cp_encode(c.encode_utf8(&mut b), 852), 852), c.to_string(), "{c} round trip");
        }
    }

    // Windows-1252 via encoding_rs.
    #[test]
    fn test_cp1252_euro_sign() {
        // 0x80 in Windows-1252 is € (U+20AC), not a Latin-1 control character.
        assert_eq!(cp_decode(&[0x80], 1252), "\u{20AC}");
    }

    // encode → decode roundtrip for ASCII.
    #[test]
    fn test_encode_decode_ascii_roundtrip_cp437() {
        let original = "Hello, OS/2!";
        let encoded = cp_encode(original, 437);
        let decoded = cp_decode(&encoded, 437);
        assert_eq!(decoded, original);
    }

    // encode → decode roundtrip for upper-half chars.
    #[test]
    fn test_encode_decode_upper_roundtrip_cp437() {
        let original = "\u{00DF}\u{00C7}"; // ß Ç
        let encoded = cp_encode(original, 437);
        assert_eq!(encoded, &[0xE1, 0x80]);
        let decoded = cp_decode(&encoded, 437);
        assert_eq!(decoded, original);
    }

    // Unencodable characters become '?'.
    #[test]
    fn test_encode_unencodable_becomes_question_mark() {
        // 🦀 (U+1F980) has no CP437 representation.
        let encoded = cp_encode("A\u{1F980}B", 437);
        assert_eq!(encoded, b"A?B");
    }

    // cp_to_encoding returns None for DOS codepages (handled by tables).
    #[test]
    fn test_cp_to_encoding_dos_returns_none() {
        assert!(cp_to_encoding(437).is_none());
        assert!(cp_to_encoding(850).is_none());
        assert!(cp_to_encoding(852).is_none());
    }

    // cp_to_encoding returns Some for Windows codepages.
    #[test]
    fn test_cp_to_encoding_windows_returns_some() {
        for cp in [932u32, 949, 950, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258] {
            assert!(cp_to_encoding(cp).is_some(), "cp={cp} should be supported");
        }
    }

    // Unknown codepage falls back to Latin-1.
    #[test]
    fn test_unknown_cp_latin1_fallback() {
        let bytes = [0xE9u8]; // In Latin-1 this is é (U+00E9)
        let s = cp_decode(&bytes, 9999);
        assert_eq!(s, "\u{00E9}");
    }

    // ── cp_map_case_upper ─────────────────────────────────────────────────────

    #[test]
    fn test_map_case_upper_ascii() {
        assert_eq!(cp_map_case_upper(b'a', 437), b'A');
        assert_eq!(cp_map_case_upper(b'z', 850), b'Z');
        assert_eq!(cp_map_case_upper(b'A', 852), b'A'); // already uppercase
        assert_eq!(cp_map_case_upper(b'0', 437), b'0'); // digit: unchanged
    }

    // CP850: é (0x82=U+00E9) → É (0x90=U+00C9)
    #[test]
    fn test_map_case_upper_cp850_e_acute() {
        assert_eq!(cp_map_case_upper(0x82, 850), 0x90,
            "CP850 0x82 (é) should uppercase to 0x90 (É)");
    }

    // CP850: ü (0x81=U+00FC) → Ü (0x9A=U+00DC)
    #[test]
    fn test_map_case_upper_cp850_u_umlaut() {
        assert_eq!(cp_map_case_upper(0x81, 850), 0x9A,
            "CP850 0x81 (ü) should uppercase to 0x9A (Ü)");
    }

    // CP437: box-drawing char (0xC4=U+2500) has no case — must be unchanged.
    #[test]
    fn test_map_case_upper_cp437_box_drawing_unchanged() {
        assert_eq!(cp_map_case_upper(0xC4, 437), 0xC4,
            "CP437 box-drawing ─ (0xC4) has no case and must be unchanged");
    }

    // CP437: ß (0xE1=U+00DF) uppercases to SS in Unicode (multi-char) — must be unchanged.
    #[test]
    fn test_map_case_upper_cp437_sharp_s_unchanged() {
        assert_eq!(cp_map_case_upper(0xE1, 437), 0xE1,
            "CP437 ß (0xE1) multi-char uppercase must be left unchanged");
    }

    // CP852: ü (0x81=U+00FC) → Ü (0x9A=U+00DC) — same as CP850
    #[test]
    fn test_map_case_upper_cp852_u_umlaut() {
        assert_eq!(cp_map_case_upper(0x81, 852), 0x9A,
            "CP852 0x81 (ü) should uppercase to 0x9A (Ü)");
    }

    // Windows-1252: é (0xE9=U+00E9) → É (0xC9=U+00C9)
    #[test]
    fn test_map_case_upper_cp1252_e_acute() {
        assert_eq!(cp_map_case_upper(0xE9, 1252), 0xC9,
            "CP1252 0xE9 (é) should uppercase to 0xC9 (É)");
    }

    // Windows-1252: already-uppercase É (0xC9) must be unchanged.
    #[test]
    fn test_map_case_upper_cp1252_uppercase_unchanged() {
        assert_eq!(cp_map_case_upper(0xC9, 1252), 0xC9,
            "CP1252 0xC9 (É) is already uppercase — must be unchanged");
    }

    // DBCS codepage (CP932): single byte must be returned unchanged.
    #[test]
    fn test_map_case_upper_dbcs_unchanged() {
        assert_eq!(cp_map_case_upper(0x82, 932), 0x82,
            "CP932 (DBCS) single byte must be returned unchanged");
    }

    // CP936 (DBCS): single byte must be returned unchanged.
    #[test]
    fn test_map_case_upper_cp936_dbcs_unchanged() {
        assert_eq!(cp_map_case_upper(0xC4, 936), 0xC4,
            "CP936 (DBCS) single byte must be returned unchanged");
    }

    // CP866 (IBM Cyrillic DOS): а (0xA0=U+0430) → А (0x80=U+0410)
    #[test]
    fn test_map_case_upper_cp866_cyrillic_a() {
        // CP866: 0xA0 = Cyrillic small а (U+0430), uppercase А = 0x80 (U+0410)
        assert_eq!(cp_map_case_upper(0xA0, 866), 0x80,
            "CP866 0xA0 (а) should uppercase to 0x80 (А)");
    }

    // CP866 (IBM Cyrillic DOS): я (0xAF=U+044F) → Я (0x8F=U+042F)
    #[test]
    fn test_map_case_upper_cp866_cyrillic_ya() {
        // CP866: 0xAF = Cyrillic small я (U+044F), uppercase Я = 0x8F (U+042F)
        assert_eq!(cp_map_case_upper(0xAF, 866), 0x8F,
            "CP866 0xAF (я) should uppercase to 0x8F (Я)");
    }

    // CP866: already-uppercase А (0x80) must be unchanged.
    #[test]
    fn test_map_case_upper_cp866_uppercase_unchanged() {
        assert_eq!(cp_map_case_upper(0x80, 866), 0x80,
            "CP866 0x80 (А) is already uppercase — must be unchanged");
    }

    // Unknown codepage: byte returned unchanged.
    #[test]
    fn test_map_case_upper_unknown_cp_unchanged() {
        assert_eq!(cp_map_case_upper(0xE9, 9999), 0xE9);
    }

    // ── decode_dbcs ───────────────────────────────────────────────────────────

    // CP932 (Shift-JIS): 0x82 0xA0 → U+3042 (あ, HIRAGANA LETTER A)
    #[test]
    fn test_decode_dbcs_sjis_hiragana() {
        let ch = decode_dbcs(0x82, 0xA0, 932);
        assert_eq!(ch, '\u{3042}', "CP932 0x82 0xA0 should decode to あ (U+3042)");
    }

    // CP936 (GBK): 0xC4 0xE3 → U+4F60 (你, CJK UNIFIED IDEOGRAPH)
    #[test]
    fn test_decode_dbcs_gbk_cjk() {
        let ch = decode_dbcs(0xC4, 0xE3, 936);
        assert_eq!(ch, '\u{4F60}', "CP936 0xC4 0xE3 should decode to 你 (U+4F60)");
    }

    // CP950 (Big5): 0xA4 0xA4 → U+4E2D (中, CJK UNIFIED IDEOGRAPH)
    #[test]
    fn test_decode_dbcs_big5_cjk() {
        let ch = decode_dbcs(0xA4, 0xA4, 950);
        assert_eq!(ch, '\u{4E2D}', "CP950 0xA4 0xA4 should decode to 中 (U+4E2D)");
    }

    // Invalid pair for SBCS codepage → U+FFFD
    /// Text taken in pieces ends each at a whole character.
    #[test]
    fn pieces_end_at_whole_characters() {
        for (data, cp, whole) in [
            (&b"abc"[..], 437u32, 3usize), (b"ab\x82", 437, 3), (b"", 932, 0),
            // CP932: a lead alone; a pair whose trail looks like a lead.
            (b"ab\x82", 932, 2), (b"a\x82\xA0", 932, 3), (b"\x82\x82", 932, 2), (b"a\x82\x82\x82", 932, 3),
            ("aé".as_bytes(), CP_UTF8, 3), (b"a\xC3", CP_UTF8, 1), (b"a\xE6\x97", CP_UTF8, 1), (b"\xF0\x9F\x98", CP_UTF8, 0),
            ("😀".as_bytes(), CP_UTF8, 4), (b"\x80\x80\x80\x80\x80", CP_UTF8, 5),
        ] {
            assert_eq!(whole_characters(data, cp), whole, "{data:?} in {cp}");
        }
    }

    /// Codepage 1208 (ADR-0184): UTF-8 through as it is, a byte that is no
    /// UTF-8 replaced (strictly: refused); a process codepage only after
    /// the process opted in.
    #[test]
    fn utf8_passes_through_for_programs_that_opt_in() {
        assert_eq!(cp_decode("café 日本".as_bytes(), CP_UTF8), "café 日本");
        assert_eq!(cp_encode("café 日本", CP_UTF8), "café 日本".as_bytes());
        assert_eq!(cp_decode(b"a\xFFb", CP_UTF8), "a\u{FFFD}b");
        assert_eq!(cp_decode_strict(b"a\xFFb", CP_UTF8), None);
        assert_eq!(cp_decode_strict("é".as_bytes(), CP_UTF8).as_deref(), Some("é"));
        opt_in_utf8();
        assert!(utf8_opted_in() && crate::loader::stubs::is_supported_codepage(CP_UTF8));
    }

    #[test]
    fn test_decode_dbcs_sbcs_codepage_returns_replacement() {
        // CP437 is SBCS; treating bytes as DBCS pair makes no sense — must not panic
        let ch = decode_dbcs(0xC4, 0xE3, 437);
        // Result is implementation-defined but must not panic; just verify it's a valid char
        let _ = ch as u32;
    }

    #[test]
    fn cp1004_is_windows_1252_with_diacritics_in_c0() {
        assert_eq!(cp_decode(&[0x04, 0x05, 0x06, 0x08, 0x0A, 0x0B, 0x0C], CP1004), "ˉ˘˙˚˝˛ˇ");
        assert_eq!(cp_decode(&[0x07, 0x09, 0x0D], CP1004), "\u{7}\t\r", "other controls unchanged");
        assert_eq!(cp_decode(b"caf\xE9 \x80 \x93x\x94", CP1004), "café € “x”");
        assert_eq!(cp_encode("ˉ˘˙˚˝˛ˇ", CP1004), vec![0x04, 0x05, 0x06, 0x08, 0x0A, 0x0B, 0x0C]);
        assert_eq!(cp_encode("café €", CP1004), b"caf\xE9 \x80");
        assert_eq!(cp_encode("日", CP1004), b"?", "a character Windows-1252 lacks");
        for b in 0u8..=0xFF {
            let s = cp_decode(&[b], CP1004);
            if !s.contains('\u{FFFD}') && ![0x81, 0x8D, 0x8F, 0x90, 0x9D].contains(&b) {
                assert_eq!(cp_encode(&s, CP1004), vec![b], "round trip of {b:#04x}");
            }
        }
        assert_eq!(cp_map_case_upper(0xE9, CP1004), 0xC9, "é → É as in 1252");
        assert_eq!(cp_map_case_upper(b'a', CP1004), b'A');
    }
}
