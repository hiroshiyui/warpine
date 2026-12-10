// SPDX-License-Identifier: GPL-3.0-or-later
//! Packed pages (ADR-0176): LX's iterated pages (`EXEPACK:1`, page flag 1,
//! also NE's iterated segments) and compressed pages (`EXEPACK:2`, page
//! flag 5), expanded on load and written by `lx-link --exepack`.
//!
//! The formats follow two public, licence-compatible readers (ADR-0175):
//! kStuff's `kLdrModLX.c` (MIT) and 2ine's `lx_loader.c` (zlib). Where
//! they differ, Warpine's choices are marked here and in
//! `doc/unverified.md`; the packer writes only what both read alike.
//!
//! No other crate module is used: `lx_link` and the fuzz target
//! `lx_exepack` include this file by `#[path]`.

/// Why a packed page could not be expanded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpackError {
    /// It would write past the end of its page (or segment).
    Overrun,
    /// A record runs past the end of the packed data.
    Truncated,
    /// A copy reaches before the start of the page.
    BackReference,
}

impl std::fmt::Display for UnpackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            UnpackError::Overrun => "a packed page expands past its end",
            UnpackError::Truncated => "a packed page ends inside a record",
            UnpackError::BackReference => "a packed page copies from before its start",
        })
    }
}

/// Expand iterated data (LX page flag 1, NE's iterated segments) into
/// `dst`, zeroing what the records leave. Each record is a 16-bit count,
/// a 16-bit length and that many bytes, repeated count times; a count of
/// zero ends the data (kStuff; 2ine reads on, unverified), as does fewer
/// than four bytes left when they start with a zero count.
pub fn unpack_iterated(src: &[u8], dst: &mut [u8]) -> Result<(), UnpackError> {
    dst.fill(0);
    let (mut s, mut d) = (0usize, 0usize);
    while s < src.len() {
        let mut head = [0u8; 4];
        let have = (src.len() - s).min(4);
        head[..have].copy_from_slice(&src[s..s + have]);
        let count = usize::from(u16::from_le_bytes([head[0], head[1]]));
        if count == 0 { break; }
        if have < 4 { return Err(UnpackError::Truncated); }
        let len = usize::from(u16::from_le_bytes([head[2], head[3]]));
        s += 4;
        let data = src.get(s..s + len).ok_or(UnpackError::Truncated)?;
        let total = count.checked_mul(len).ok_or(UnpackError::Overrun)?;
        if total > dst.len() - d { return Err(UnpackError::Overrun); }
        if len > 0 {
            for chunk in dst[d..d + total].chunks_exact_mut(len) {
                chunk.copy_from_slice(data);
            }
        }
        d += total;
        s += len;
    }
    Ok(())
}

/// Copy `len` bytes from `off` bytes back, one byte at a time, so that a
/// copy overlapping what it writes repeats it (2ine's reading for every
/// kind). kStuff copies kind 1 as `memmove`, which LIBCn's packed tools
/// show wrong (their jump tables come out zero); kinds 2 and 3 by words,
/// which differs only from one byte back (unverified, ADR-0176).
fn copy_back(dst: &mut [u8], d: usize, off: usize, len: usize) -> Result<(), UnpackError> {
    if off > d { return Err(UnpackError::BackReference); }
    if len > dst.len() - d { return Err(UnpackError::Overrun); }
    for i in d..d + len {
        dst[i] = dst[i - off];
    }
    Ok(())
}

/// Copy `len` literal bytes from `src` at `s` to `dst` at `d`.
fn literal(src: &[u8], s: usize, dst: &mut [u8], d: usize, len: usize) -> Result<(), UnpackError> {
    let data = src.get(s..s + len).ok_or(UnpackError::Truncated)?;
    if len > dst.len() - d { return Err(UnpackError::Overrun); }
    dst[d..d + len].copy_from_slice(data);
    Ok(())
}

/// Expand a compressed page (LX page flag 5) into `dst`, zeroing what the
/// data leaves. The low two bits of each record's first byte give its kind:
/// - 0: bits 2–7 the length of a literal that follows; if they are zero,
///   the next byte is a count and the one after it the byte to repeat, and
///   a count of zero ends the data (kStuff; 2ine reads on: unverified);
/// - 1: two bytes, a literal of bits 2–3 bytes, then bits 4–6 + 3 bytes
///   copied from bits 7–15 back;
/// - 2: two bytes, bits 2–3 + 3 bytes copied from bits 4–15 back;
/// - 3: three bytes, a literal of bits 2–5 bytes, then bits 6–11 bytes
///   copied from bits 12–23 back.
pub fn unpack_compressed(src: &[u8], dst: &mut [u8]) -> Result<(), UnpackError> {
    dst.fill(0);
    let byte = |i: usize| src.get(i).copied().map(usize::from).ok_or(UnpackError::Truncated);
    let (mut s, mut d) = (0usize, 0usize);
    while s < src.len() {
        let b0 = usize::from(src[s]);
        match b0 & 3 {
            0 if b0 != 0 => {
                let len = b0 >> 2;
                literal(src, s + 1, dst, d, len)?;
                s += 1 + len;
                d += len;
            }
            0 => {
                let count = byte(s + 1)?;
                if count == 0 { break; }
                let fill = byte(s + 2)?;
                if count > dst.len() - d { return Err(UnpackError::Overrun); }
                dst[d..d + count].fill(fill as u8);
                s += 3;
                d += count;
            }
            1 => {
                let b1 = byte(s + 1)?;
                let (lit, len, off) = ((b0 >> 2) & 3, ((b0 >> 4) & 7) + 3, (b1 << 1) | (b0 >> 7));
                literal(src, s + 2, dst, d, lit)?;
                s += 2 + lit;
                d += lit;
                copy_back(dst, d, off, len)?;
                d += len;
            }
            2 => {
                let b1 = byte(s + 1)?;
                let (len, off) = (((b0 >> 2) & 3) + 3, (b1 << 4) | (b0 >> 4));
                copy_back(dst, d, off, len)?;
                s += 2;
                d += len;
            }
            _ => {
                let (b1, b2) = (byte(s + 1)?, byte(s + 2)?);
                let (lit, len, off) = ((b0 >> 2) & 0xF, ((b1 & 0xF) << 2) | (b0 >> 6), (b2 << 4) | (b1 >> 4));
                literal(src, s + 3, dst, d, lit)?;
                s += 3 + lit;
                d += lit;
                copy_back(dst, d, off, len)?;
                d += len;
            }
        }
    }
    Ok(())
}

/// The page without its trailing zeros, which both formats leave to the
/// zero fill.
fn trimmed(page: &[u8]) -> &[u8] {
    let end = page.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    &page[..end]
}

/// How many times the byte at `i` repeats from there (at most `max`).
fn run_at(data: &[u8], i: usize, max: usize) -> usize {
    data[i..].iter().take(max).take_while(|&&b| b == data[i]).count()
}

/// Shortest run of one byte the packers write as a run.
const MIN_RUN: usize = 6;

/// Pack `page` as iterated data: runs of one byte as records of their
/// own, the bytes between them as records repeated once.
pub fn pack_iterated(page: &[u8]) -> Vec<u8> {
    let data = trimmed(page);
    let mut out = Vec::new();
    let record = |out: &mut Vec<u8>, count: usize, bytes: &[u8]| {
        out.extend_from_slice(&(count as u16).to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(bytes);
    };
    let (mut i, mut lit) = (0usize, 0usize);
    while i < data.len() {
        let run = run_at(data, i, usize::from(u16::MAX));
        if run >= MIN_RUN {
            if lit < i { record(&mut out, 1, &data[lit..i]); }
            record(&mut out, run, &data[i..=i]);
            i += run;
            lit = i;
        } else {
            i += 1;
        }
    }
    if lit < data.len() { record(&mut out, 1, &data[lit..]); }
    out
}

/// Longest copy the compressed format's third kind holds.
const MAX_COPY: usize = 63;
/// Farthest back a copy reaches (12 bits).
const MAX_OFFSET: usize = 0xFFF;

/// The longest earlier match for `data[i..]`: (length, distance back), at
/// least two bytes back, so that both readers copy it alike.
fn longest_match(data: &[u8], i: usize) -> (usize, usize) {
    let mut best = (0, 0);
    let limit = (data.len() - i).min(MAX_COPY);
    for off in 2..=i.min(MAX_OFFSET) {
        let len = (0..limit).take_while(|&k| data[i + k] == data[i + k - off]).count();
        if len > best.0 {
            best = (len, off);
            if len == limit { break; }
        }
    }
    best
}

/// Pack `page` as compressed data, with only the kinds and copies that
/// kStuff and 2ine read alike: literals and runs (kind 0), and copies of
/// kinds 2 and 3 from at least two bytes back (never kind 1).
pub fn pack_compressed(page: &[u8]) -> Vec<u8> {
    let data = trimmed(page);
    let mut out = Vec::new();
    let flush = |out: &mut Vec<u8>, bytes: &[u8]| {
        for chunk in bytes.chunks(63) {
            out.push((chunk.len() as u8) << 2);
            out.extend_from_slice(chunk);
        }
    };
    let (mut i, mut lit) = (0usize, 0usize);
    while i < data.len() {
        let run = run_at(data, i, 255);
        let (len, off) = longest_match(data, i);
        if run >= MIN_RUN && run >= len {
            flush(&mut out, &data[lit..i]);
            out.extend_from_slice(&[0, run as u8, data[i]]);
            i += run;
            lit = i;
        } else if (3..=6).contains(&len) {
            flush(&mut out, &data[lit..i]);
            out.push(((off as u8 & 0xF) << 4) | (((len - 3) as u8) << 2) | 2);
            out.push((off >> 4) as u8);
            i += len;
            lit = i;
        } else if len > 6 {
            flush(&mut out, &data[lit..i]);
            out.push(((len as u8 & 3) << 6) | 3);
            out.push((((off & 0xF) as u8) << 4) | (len >> 2) as u8);
            out.push((off >> 4) as u8);
            i += len;
            lit = i;
        } else {
            i += 1;
        }
    }
    flush(&mut out, &data[lit..]);
    out
}

/// A packer: a page in, its packed records out.
type Packer = fn(&[u8]) -> Vec<u8>;

/// Page-map flags of the two packed kinds.
pub const PAGE_ITERATED: u16 = 1;
pub const PAGE_COMPRESSED: u16 = 5;
const PAGE_LEGAL: u16 = 0;
const PAGE_SIZE: usize = 4096;

/// Rewrite the LX file `file` with its pages packed by `method` (1:
/// iterated, 2: compressed), each page only where that makes it smaller.
/// A packed page is written over its stored bytes, at the same offset,
/// and its page-map entry given its new size and flags; nothing else
/// moves, so the file keeps its size (unverified: the space a packed page
/// frees is left, not reclaimed). Returns the new file and how many pages
/// were packed.
pub fn repack(file: &[u8], method: u8) -> Result<(Vec<u8>, usize), String> {
    let (flag, pack): (u16, Packer) = match method {
        1 => (PAGE_ITERATED, pack_iterated),
        2 => (PAGE_COMPRESSED, pack_compressed),
        _ => return Err(format!("unknown EXEPACK method {method} (1 or 2)")),
    };
    let u32_at = |o: usize| file.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
        .ok_or_else(|| "truncated LX file".to_string());
    // After an MZ stub, or at the start of a file without one.
    let lx = if file.starts_with(b"MZ") { u32_at(0x3C)? } else { 0 };
    // A WE file (ADR-0179) has the LX layout: its pages pack the same way.
    if !matches!(file.get(lx..lx + 2), Some(b"LX") | Some(b"WE")) { return Err("not an LX file".into()); }
    let (pages, shift, map, data_pages) = (u32_at(lx + 0x14)?, u32_at(lx + 0x2C)?, u32_at(lx + 0x48)?, u32_at(lx + 0x80)?);
    if shift > 12 { return Err(format!("page offset shift {shift} is too large")); }
    let mut out = file.to_vec();
    let mut packed = 0;
    for p in 0..pages {
        let entry = lx.checked_add(map).and_then(|m| m.checked_add(p * 8)).ok_or("bad page map offset")?;
        let e = file.get(entry..entry + 8).ok_or("truncated page map")?;
        let (offset, size, flags) = (u32::from_le_bytes([e[0], e[1], e[2], e[3]]) as usize,
                                     usize::from(u16::from_le_bytes([e[4], e[5]])), u16::from_le_bytes([e[6], e[7]]));
        if flags != PAGE_LEGAL || size == 0 || size > PAGE_SIZE { continue; }
        let start = data_pages.checked_add(offset << shift).ok_or("bad page offset")?;
        let mut page = file.get(start..start + size).ok_or("a page lies outside the file")?.to_vec();
        page.resize(PAGE_SIZE, 0);
        let bytes = pack(&page);
        if bytes.len() >= size { continue; }
        out[start..start + bytes.len()].copy_from_slice(&bytes);
        out[start + bytes.len()..start + size].fill(0);
        out[entry + 4..entry + 6].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
        out[entry + 6..entry + 8].copy_from_slice(&flag.to_le_bytes());
        packed += 1;
    }
    Ok((out, packed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with runs, repeats and noise, as code and data have.
    fn sample_page(seed: u32) -> Vec<u8> {
        let mut page = vec![0u8; PAGE_SIZE];
        let mut x = seed;
        for (i, byte) in page.iter_mut().enumerate().take(3000) {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *byte = match i / 500 {
                0 => (x >> 16) as u8,
                1 => 0x90,
                2 => b"OS/2 Warp "[i % 10],
                3 => (x >> 24) as u8 & 0x0F,
                _ => (i as u8).wrapping_mul(3),
            };
        }
        page
    }

    #[test]
    fn both_packers_round_trip_and_shrink_a_page() {
        for seed in [1, 7, 12345] {
            let page = sample_page(seed);
            let mut out = vec![0xAAu8; PAGE_SIZE];
            let it = pack_iterated(&page);
            assert!(it.len() < PAGE_SIZE);
            unpack_iterated(&it, &mut out).unwrap();
            assert_eq!(out, page, "iterated, seed {seed}");
            let co = pack_compressed(&page);
            assert!(co.len() < it.len(), "compressed is smaller than iterated");
            unpack_compressed(&co, &mut out).unwrap();
            assert_eq!(out, page, "compressed, seed {seed}");
        }
        let zero = vec![0u8; PAGE_SIZE];
        assert!(pack_iterated(&zero).is_empty() && pack_compressed(&zero).is_empty(), "the zero fill does it");
    }

    /// The records as the two readers describe them, by hand.
    #[test]
    fn hand_made_records_expand_as_documented() {
        let mut out = [0u8; 32];
        // Iterated: "ab" three times, then 'z' twice, then the end.
        unpack_iterated(&[3, 0, 2, 0, b'a', b'b', 2, 0, 1, 0, b'z', 0, 0], &mut out).unwrap();
        assert_eq!(&out[..9], b"abababzz\0");
        // Compressed: literal "xy" (kind 0), a run of five 'q' (kind 0,
        // zero), kind 2: 3 bytes from 7 back ("xyq"), kind 1: literal
        // "k", 3 bytes from 4 back ("xyq"), kind 3: no literal, 6 bytes from 2
        // back (overlapping: repeats), then the end.
        let src = [
            2 << 2, b'x', b'y',
            0, 5, b'q',
            (7 << 4) | 2, 0,
            (1 << 2) | 1, 4 >> 1, b'k',
            ((6 & 3) << 6) | 3, (2 << 4) | (6 >> 2), 0,
            0, 0,
        ];
        unpack_compressed(&src, &mut out).unwrap();
        assert_eq!(&out[..20], b"xyqqqqqxyqkxyqyqyqyq");
        assert!(out[20..].iter().all(|&b| b == 0), "the rest zeroed");
    }

    #[test]
    fn broken_records_are_refused_not_followed() {
        let mut out = [0u8; 16];
        assert_eq!(unpack_iterated(&[20, 0, 1, 0, 7], &mut out), Err(UnpackError::Overrun));
        assert_eq!(unpack_iterated(&[1, 0, 9, 0, 7], &mut out), Err(UnpackError::Truncated));
        assert_eq!(unpack_iterated(&[1, 0, 9], &mut out), Err(UnpackError::Truncated));
        assert_eq!(unpack_iterated(&[0, 0, 9], &mut out), Ok(()), "a zero count ends it");
        assert_eq!(unpack_compressed(&[5 << 2, 1, 2], &mut out), Err(UnpackError::Truncated));
        assert_eq!(unpack_compressed(&[0, 17, 1], &mut out), Err(UnpackError::Overrun));
        assert_eq!(unpack_compressed(&[1 << 2, b'a', (2 << 4) | 2, 0], &mut out), Err(UnpackError::BackReference));
        assert_eq!(unpack_compressed(&[3, 0xF0], &mut out), Err(UnpackError::Truncated));
        assert_eq!(unpack_compressed(&[], &mut out), Ok(()));
        assert!(out.iter().all(|&b| b == 0));
    }

    /// A 64 KB NE segment expands as far as its records say.
    #[test]
    fn iterated_data_fills_a_whole_segment() {
        let mut seg = vec![0u8; 0x10000];
        unpack_iterated(&[0xFF, 0xFF, 1, 0, 0x5A], &mut seg).unwrap();
        assert!(seg[..0xFFFF].iter().all(|&b| b == 0x5A) && seg[0xFFFF] == 0);
    }
}
