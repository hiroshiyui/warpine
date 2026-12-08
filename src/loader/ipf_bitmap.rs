// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The bitmaps of INF / HLP help files (`:artwork.`, ADR-0146 addendum).
//!
//! The layout is the one Open Watcom's IPF compiler `wipfc` writes
//! (`bitmap.cpp`, `btmpblk.cpp`), the public specification ADR-0132 takes;
//! little-endian and packed. A panel's escape sequence `0x0E` (or `0x0F`
//! with subcode 0, a hypergraphic) names a bitmap by its offset from the
//! header's image offset (the first bitmap is at 0). There:
//!
//! - a file header (18 bytes): `"bM"`, its size, the hot spot, the bits'
//!   offset (sizes from before compression: not used), the info header's
//!   size (12);
//! - an OS/2 1.x info header (8 bytes): width, height, planes, bits per
//!   pel (1, 4, 8 or 24);
//! - for 1 to 8 bits per pel, a palette of `1 << bits` entries, blue,
//!   green, red;
//! - the data's size (`u32`, counting what follows it), the block size
//!   (`u16`: the uncompressed size of every block but the last), then the
//!   blocks: a `u16` counting the type byte and the data, the type (0 the
//!   data as is, 2 LZW), the data. The rows run bottom up, each padded to
//!   four bytes, and the blocks together hold `rows × height` bytes.
//!
//! The LZW codes: 0–255 the bytes, 256 clears the table, 257 ends; new
//! entries from 258; 9 bits wide at first, a bit more when the next entry
//! would need it, up to 12; most significant bit first. After a clear (and
//! at the start) the first code is a byte.
//!
//! No `Loader`: the fuzz target (`fuzz/fuzz_targets/ipf_bitmap.rs`) reads
//! this file alone. Every size comes from the file and is checked; the
//! picture is bounded ([`MAX_SIDE`]).

/// A help bitmap's pels: `width` × `height`, top row first, `0x00RRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpBitmap {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u32>,
}

/// Why a bitmap could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitmapError {
    /// Outside the file, or shorter than its headers say.
    Truncated,
    /// Not a bitmap of the kinds wipfc writes.
    Unsupported,
    /// The blocks do not decode to the picture.
    Malformed,
}

/// The largest side read (Warpine's own bound).
pub const MAX_SIDE: u32 = 4096;
const MAGIC: &[u8; 2] = b"bM";
const FILE_HEADER: usize = 18;
const INFO_HEADER: usize = 8;
const INFO_HEADER_SIZE: u32 = 12;
const BLOCK_RAW: u8 = 0;
const BLOCK_LZW: u8 = 2;

fn u16_at(d: &[u8], at: usize) -> Option<u16> { Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?)) }
fn u32_at(d: &[u8], at: usize) -> Option<u32> { Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?)) }

/// The width and height the bitmap at file offset `at` of help file
/// `data` says it has, without decoding it (`read_bitmap` checks them).
pub fn bitmap_size(data: &[u8], at: usize) -> Option<(u32, u32)> {
    let head = data.get(at..)?;
    if head.get(..2) != Some(MAGIC) { return None; }
    Some((u16_at(head, FILE_HEADER)? as u32, u16_at(head, FILE_HEADER + 2)? as u32))
}

/// The bitmap at file offset `at` of help file `data`.
pub fn read_bitmap(data: &[u8], at: usize) -> Result<HelpBitmap, BitmapError> {
    use BitmapError::*;
    let head = data.get(at..).ok_or(Truncated)?;
    if head.get(..2) != Some(MAGIC) { return Err(Unsupported); }
    if u32_at(head, 14).ok_or(Truncated)? != INFO_HEADER_SIZE { return Err(Unsupported); }
    let info = FILE_HEADER;
    let (width, height) = (u16_at(head, info).ok_or(Truncated)? as u32, u16_at(head, info + 2).ok_or(Truncated)? as u32);
    let (planes, bits) = (u16_at(head, info + 4).ok_or(Truncated)?, u16_at(head, info + 6).ok_or(Truncated)?);
    if planes != 1 || !matches!(bits, 1 | 4 | 8 | 24) { return Err(Unsupported); }
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE { return Err(Unsupported); }
    let mut pos = info + INFO_HEADER;
    let palette: Vec<u32> = if bits <= 8 {
        let n = 1usize << bits;
        let p = head.get(pos..pos + 3 * n).ok_or(Truncated)?;
        pos += 3 * n;
        p.chunks(3).map(|c| u32::from(c[2]) << 16 | u32::from(c[1]) << 8 | u32::from(c[0])).collect()
    } else { Vec::new() };
    let data_size = u32_at(head, pos).ok_or(Truncated)? as usize;
    let block_size = u16_at(head, pos + 4).ok_or(Truncated)? as usize;
    let end = (pos + 4).checked_add(data_size).ok_or(Truncated)?;
    let blocks = head.get(pos + 6..end).ok_or(Truncated)?;
    let row_bytes = (width as usize * bits as usize).div_ceil(32) * 4;
    let total = row_bytes * height as usize;
    if block_size == 0 { return Err(Malformed); }
    let mut pels = Vec::with_capacity(total);
    let mut i = 0;
    while pels.len() < total {
        let size = u16_at(blocks, i).ok_or(Truncated)? as usize;
        if size == 0 { return Err(Malformed); }
        let ty = *blocks.get(i + 2).ok_or(Truncated)?;
        let body = blocks.get(i + 3..i + 2 + size).ok_or(Truncated)?;
        i += 2 + size;
        let want = block_size.min(total - pels.len());
        let before = pels.len();
        match ty {
            BLOCK_RAW => pels.extend_from_slice(body.get(..want).ok_or(Malformed)?),
            BLOCK_LZW => lzw_expand(body, want, &mut pels)?,
            _ => return Err(Unsupported),
        }
        if pels.len() - before != want { return Err(Malformed); }
    }
    let mut rgb = Vec::with_capacity(width as usize * height as usize);
    for row in (0..height as usize).rev() {
        let r = &pels[row * row_bytes..(row + 1) * row_bytes];
        for x in 0..width as usize {
            rgb.push(match bits {
                24 => u32::from(r[3 * x + 2]) << 16 | u32::from(r[3 * x + 1]) << 8 | u32::from(r[3 * x]),
                _ => {
                    let bit = x * bits as usize;
                    let byte = r[bit / 8];
                    let index = (byte >> (8 - bits as usize - bit % 8)) & ((1u16 << bits) - 1) as u8;
                    palette[index as usize]
                }
            });
        }
    }
    Ok(HelpBitmap { width, height, rgb })
}

const LZW_CLEAR: u16 = 256;
const LZW_END: u16 = 257;
const LZW_FIRST: u16 = 258;
const LZW_MIN_BITS: u32 = 9;
const LZW_MAX_BITS: u32 = 12;

/// Expand LZW `data` onto `out`, at most `want` bytes.
pub fn lzw_expand(data: &[u8], want: usize, out: &mut Vec<u8>) -> Result<(), BitmapError> {
    let start = out.len();
    // Each entry: its prefix code and its last byte (bytes are 0..=255).
    let mut prefix = vec![0u16; 1 << LZW_MAX_BITS];
    let mut last = vec![0u8; 1 << LZW_MAX_BITS];
    let (mut bits, mut next) = (LZW_MIN_BITS, LZW_FIRST);
    let mut prev: Option<u16> = None;
    let (mut acc, mut have, mut i) = (0u32, 0u32, 0usize);
    let mut stack = Vec::with_capacity(1 << LZW_MAX_BITS);
    loop {
        while have < bits {
            let Some(&b) = data.get(i) else { return Ok(()) };
            acc = (acc << 8) | u32::from(b);
            have += 8;
            i += 1;
        }
        let code = ((acc >> (have - bits)) & ((1 << bits) - 1)) as u16;
        have -= bits;
        match code {
            LZW_END => return Ok(()),
            LZW_CLEAR => {
                (bits, next, prev) = (LZW_MIN_BITS, LZW_FIRST, None);
                continue;
            }
            _ => {}
        }
        // The string of `code` (or, for the entry being made, the previous
        // string and its first byte), onto the stack in reverse.
        stack.clear();
        let mut c = match prev {
            None if code < LZW_CLEAR => code,
            None => return Err(BitmapError::Malformed),
            Some(_) if code < next => code,
            Some(p) if code == next => {
                stack.push(0); // its last byte: the string's first, set below
                p
            }
            Some(_) => return Err(BitmapError::Malformed),
        };
        while c >= LZW_FIRST {
            stack.push(last[c as usize]);
            c = prefix[c as usize];
        }
        stack.push(c as u8);
        let first = c as u8;
        if prev.is_some() && code == next { stack[0] = first; }
        for &b in stack.iter().rev() {
            if out.len() - start >= want { return Err(BitmapError::Malformed); }
            out.push(b);
        }
        if let Some(p) = prev && next < (1 << LZW_MAX_BITS) {
            prefix[next as usize] = p;
            last[next as usize] = first;
            next += 1;
        }
        // One bit more once the next entry would not fit (the decoder runs a
        // code behind the encoder, which widens after adding it).
        if next + 1 >= (1 << bits) && bits < LZW_MAX_BITS { bits += 1; }
        prev = Some(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An LZW encoder as wipfc's (`btmpblk.cpp`): for the tests.
    fn compress(input: &[u8]) -> Vec<u8> {
        use std::collections::HashMap;
        let mut dict: HashMap<(u16, u8), u16> = HashMap::new();
        let (mut bits, mut next) = (LZW_MIN_BITS, LZW_FIRST);
        let (mut acc, mut have, mut out) = (0u64, 0u32, Vec::new());
        let put = |code: u16, bits: u32, acc: &mut u64, have: &mut u32, out: &mut Vec<u8>| {
            *acc = (*acc << bits) | u64::from(code);
            *have += bits;
            while *have >= 8 { out.push((*acc >> (*have - 8)) as u8); *have -= 8; }
        };
        let Some((&first, rest)) = input.split_first() else { return Vec::new() };
        let mut cur = u16::from(first);
        for &b in rest {
            if let Some(&c) = dict.get(&(cur, b)) { cur = c; continue; }
            put(cur, bits, &mut acc, &mut have, &mut out);
            if next < (1 << LZW_MAX_BITS) {
                dict.insert((cur, b), next);
                next += 1;
                if next >= (1 << bits) && bits < LZW_MAX_BITS { bits += 1; }
            } else {
                put(LZW_CLEAR, bits, &mut acc, &mut have, &mut out);
                dict.clear();
                (bits, next) = (LZW_MIN_BITS, LZW_FIRST);
            }
            cur = u16::from(b);
        }
        put(cur, bits, &mut acc, &mut have, &mut out);
        put(LZW_END, bits, &mut acc, &mut have, &mut out);
        if have > 0 { out.push((acc << (8 - have)) as u8); }
        out
    }

    /// The bitmap wipfc wrote for `samples/pm_bitmap_test/quadrants.bmp`
    /// (an 8 × 8 24-bit picture of four coloured quadrants) in a help
    /// library, `:artwork name='quadrants.bmp'.` (the bytes from its image
    /// offset).
    #[test]
    fn a_bitmap_wipfc_wrote_decodes_to_the_source_picture() {
        let hlp = include_bytes!("../../tests/ipf/artwork.hlp");
        let at = u32::from_le_bytes(hlp[78..82].try_into().unwrap()) as usize;
        let bmp = read_bitmap(hlp, at).unwrap();
        assert_eq!((bmp.width, bmp.height), (8, 8));
        // The source, a Windows bitmap: rows bottom up from its bits offset.
        let src = include_bytes!("../../samples/pm_bitmap_test/quadrants.bmp");
        let bits = u32::from_le_bytes(src[10..14].try_into().unwrap()) as usize;
        let want: Vec<u32> = (0..8).rev().flat_map(|row| (0..8).map(move |x| {
            let p = bits + row * 24 + 3 * x;
            u32::from(src[p + 2]) << 16 | u32::from(src[p + 1]) << 8 | u32::from(src[p])
        })).collect();
        assert_eq!(bmp.rgb, want);
    }

    #[test]
    fn lzw_round_trips_through_widths_and_clears() {
        let mut input = Vec::new();
        for i in 0..20_000u32 { input.push((i * 7 % 251) as u8 ^ (i / 300) as u8); }
        input.extend(std::iter::repeat_n(b'a', 5000));
        let packed = compress(&input);
        let mut out = Vec::new();
        lzw_expand(&packed, input.len(), &mut out).unwrap();
        assert_eq!(out, input);
        let mut short = Vec::new();
        assert_eq!(lzw_expand(&packed, 100, &mut short), Err(BitmapError::Malformed), "more than wanted");
    }

    #[test]
    fn junk_codes_are_malformed_not_a_panic() {
        // 9-bit 300 (no such entry yet) as the first code.
        let mut out = Vec::new();
        assert_eq!(lzw_expand(&[0x96, 0x00], 10, &mut out), Err(BitmapError::Malformed));
        for seed in 0..200u32 {
            let junk: Vec<u8> = (0..64).map(|i| (seed.wrapping_mul(2_654_435_761).wrapping_add(i * 97) >> 7) as u8).collect();
            let _ = lzw_expand(&junk, 1000, &mut Vec::new());
            let _ = read_bitmap(&junk, 0);
        }
    }

    /// A bitmap block as wipfc writes one: an 8-bit 2 × 2 with a palette.
    #[test]
    fn a_paletted_bitmap_is_read_bottom_up() {
        let rows: Vec<u8> = [1u8, 0, 0, 0, 0, 1, 0, 0].to_vec(); // bottom row "1 0", top "0 1", 4-byte rows
        let packed = compress(&rows);
        let mut b = Vec::new();
        b.extend_from_slice(b"bM");
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&12u32.to_le_bytes());
        for v in [2u16, 2, 1, 8] { b.extend_from_slice(&v.to_le_bytes()); }
        let mut palette = vec![0u8; 3 * 256];
        palette[..6].copy_from_slice(&[0xFF, 0, 0, 0, 0, 0xFF]); // 0 blue, 1 red
        b.extend_from_slice(&palette);
        b.extend_from_slice(&((2 + 2 + 1 + packed.len()) as u32).to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(&((packed.len() + 1) as u16).to_le_bytes());
        b.push(BLOCK_LZW);
        b.extend_from_slice(&packed);
        let bmp = read_bitmap(&b, 0).unwrap();
        assert_eq!((bmp.width, bmp.height), (2, 2));
        assert_eq!(bmp.rgb, [0x0000FF, 0xFF0000, 0xFF0000, 0x0000FF]);
        assert_eq!(read_bitmap(&b[..b.len() - 1], 0), Err(BitmapError::Truncated));
        let mut big = b.clone();
        big[18..20].copy_from_slice(&5000u16.to_le_bytes());
        assert_eq!(read_bitmap(&big, 0), Err(BitmapError::Unsupported));
    }
}
