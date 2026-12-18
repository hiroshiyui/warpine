// SPDX-License-Identifier: GPL-3.0-or-later

//! A metafile's stored form (ADR-0212 decision 4): what `GpiSaveMetaFile`
//! writes, `GpiLoadMetaFile` reads and the bits calls pass.
//!
//! Warpine's own format, not IBM's (MO:DCA structured fields holding GOCA
//! orders): a metafile here is a recorded picture.
//!
//! ```text
//! 0   8  signature "WRPMETA\x1A" (no MO:DCA field starts so: theirs
//!        begin with 0x5A or a length and 0xD3)
//! 8   2  version, 1
//! 10  2  the description's length in bytes (UTF-8, at most 1012)
//! 12  4  the picture's width in pels
//! 16  4  its height in pels
//! 20  4  its units: 0, pels
//! 24  4  the deflated picture's length in bytes
//! 28  …  the description, then the picture deflated: rows from the top,
//!        each pel three bytes, red, green, blue
//! ```
//!
//! Pure, and shared with the fuzz target `metafile` by `#[path]`: a
//! stored metafile comes from a file or from a program, so the reader
//! bounds every length before it allocates, inflates no more than the
//! picture's size, and refuses what follows the picture.

/// The signature.
pub const SIGNATURE: [u8; 8] = *b"WRPMETA\x1A";
/// The version written, and the only one read.
pub const VERSION: u16 = 1;
/// The header's length.
pub const HEADER_LEN: usize = 28;
/// The longest description in bytes: 253 characters of up to four bytes.
pub const MAX_DESCRIPTION_BYTES: usize = 1012;
/// The widest and highest picture read.
pub const MAX_DIMENSION: u32 = 4096;
/// The most pels read: a 4096 × 1024 picture, or a page four times the
/// PDF printer's.
pub const MAX_PELS: u64 = 4 * 1024 * 1024;
/// The longest stored metafile: the header, the description and a picture
/// stored without gain, which [`encode`] writes as stored blocks itself
/// when deflating would give more (code review 2026-12-19: the deflater's
/// own blocks for data that does not pack are smaller, and passed it).
pub const MAX_STORED_LEN: usize = HEADER_LEN + MAX_DESCRIPTION_BYTES + stored_len_of(MAX_PELS as usize * BYTES_PER_PEL);
/// The most bytes a deflate stored block holds, and what each costs.
const STORED_BLOCK: usize = 65535;
const STORED_BLOCK_HEADER: usize = 5;

/// The length of `raw_len` bytes written as deflate stored blocks.
const fn stored_len_of(raw_len: usize) -> usize {
    let blocks = if raw_len == 0 { 1 } else { raw_len.div_ceil(STORED_BLOCK) };
    raw_len + blocks * STORED_BLOCK_HEADER
}

/// `raw` as a deflate stream of stored blocks.
fn stored_blocks(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(stored_len_of(raw.len()));
    let mut chunks = raw.chunks(STORED_BLOCK).peekable();
    if chunks.peek().is_none() { out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]); }
    while let Some(chunk) = chunks.next() {
        let len = chunk.len() as u16;
        out.push(chunks.peek().is_none() as u8);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}
/// The units written: pels.
pub const UNITS_PELS: u32 = 0;
/// A stored pel: red, green, blue.
const BYTES_PER_PEL: usize = 3;
/// The level the picture is deflated at.
const DEFLATE_LEVEL: u8 = 6;

/// A metafile's picture and description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// `width * height` pels as 0x00RRGGBB, rows from the top.
    pub pels: Vec<u32>,
    pub description: String,
}

/// Why stored bits are no metafile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Shorter than a header, or than the lengths its header gives.
    Truncated,
    /// Another signature: IBM's metafiles among them.
    NotAMetafile,
    /// A version this Warpine does not read.
    Version,
    /// A size, unit or length outside the bounds.
    Bounds,
    /// A description that is not UTF-8.
    Description,
    /// A picture that does not inflate to its size, or bytes after it.
    Picture,
}

/// Whether a picture of `width` × `height` pels is within the bounds.
pub fn fits(width: u32, height: u32) -> bool {
    (1..=MAX_DIMENSION).contains(&width) && (1..=MAX_DIMENSION).contains(&height)
        && width as u64 * height as u64 <= MAX_PELS
}

/// `picture` in its stored form; `None` when it is outside the bounds or
/// its pels are not `width * height`.
pub fn encode(picture: &Picture) -> Option<Vec<u8>> {
    let description = picture.description.as_bytes();
    if !fits(picture.width, picture.height) || description.len() > MAX_DESCRIPTION_BYTES
        || picture.pels.len() as u64 != picture.width as u64 * picture.height as u64 {
        return None;
    }
    let mut raw = Vec::with_capacity(picture.pels.len() * BYTES_PER_PEL);
    for &pel in &picture.pels { raw.extend_from_slice(&[(pel >> 16) as u8, (pel >> 8) as u8, pel as u8]); }
    let mut packed = miniz_oxide::deflate::compress_to_vec(&raw, DEFLATE_LEVEL);
    // Never longer than the picture stored: the bound of a stored form.
    if packed.len() > stored_len_of(raw.len()) { packed = stored_blocks(&raw); }
    let mut out = Vec::with_capacity(HEADER_LEN + description.len() + packed.len());
    out.extend_from_slice(&SIGNATURE);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(description.len() as u16).to_le_bytes());
    out.extend_from_slice(&picture.width.to_le_bytes());
    out.extend_from_slice(&picture.height.to_le_bytes());
    out.extend_from_slice(&UNITS_PELS.to_le_bytes());
    out.extend_from_slice(&u32::try_from(packed.len()).ok()?.to_le_bytes());
    out.extend_from_slice(description);
    out.extend_from_slice(&packed);
    Some(out)
}

/// The length the header at the start of `bytes` gives its metafile: the
/// header, the description and the deflated picture. `None` without a
/// whole header of this format.
pub fn stored_len(bytes: &[u8]) -> Option<usize> {
    let header = bytes.get(..HEADER_LEN)?;
    if header[..8] != SIGNATURE { return None; }
    let description = u16::from_le_bytes([header[10], header[11]]) as usize;
    let packed = u32::from_le_bytes([header[24], header[25], header[26], header[27]]) as usize;
    HEADER_LEN.checked_add(description)?.checked_add(packed)
}

/// The pels of the picture the header at the start of `bytes` describes;
/// `None` without a whole header of this format.
pub fn claimed_pels(bytes: &[u8]) -> Option<u64> {
    let header = bytes.get(..HEADER_LEN)?;
    if header[..8] != SIGNATURE { return None; }
    let at = |i: usize| u32::from_le_bytes([header[i], header[i + 1], header[i + 2], header[i + 3]]) as u64;
    Some(at(12) * at(16))
}

/// The picture stored in `bytes`.
pub fn decode(bytes: &[u8]) -> Result<Picture, Refusal> {
    let header = bytes.get(..HEADER_LEN).ok_or(Refusal::Truncated)?;
    if header[..8] != SIGNATURE { return Err(Refusal::NotAMetafile); }
    let u16_at = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    if u16_at(8) != VERSION { return Err(Refusal::Version); }
    let (description_len, width, height, units, packed_len) = (u16_at(10) as usize, u32_at(12), u32_at(16), u32_at(20), u32_at(24) as usize);
    if !fits(width, height) || units != UNITS_PELS || description_len > MAX_DESCRIPTION_BYTES { return Err(Refusal::Bounds); }
    let rest = &bytes[HEADER_LEN..];
    let description = rest.get(..description_len).ok_or(Refusal::Truncated)?;
    let packed = &rest[description_len..];
    if packed.len() < packed_len { return Err(Refusal::Truncated); }
    if packed.len() > packed_len { return Err(Refusal::Picture); }
    let description = std::str::from_utf8(description).map_err(|_| Refusal::Description)?.to_owned();
    if description.contains('\0') { return Err(Refusal::Description); }
    // Bounded: at most MAX_PELS pels of three bytes.
    let raw_len = width as usize * height as usize * BYTES_PER_PEL;
    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, raw_len).map_err(|_| Refusal::Picture)?;
    if raw.len() != raw_len { return Err(Refusal::Picture); }
    let pels = raw.as_chunks::<BYTES_PER_PEL>().0.iter().map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect();
    Ok(Picture { width, height, pels, description })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Picture {
        Picture { width: 3, height: 2, pels: vec![0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0, 0x00FF_FFFF, 0x0012_3456],
                  description: "Größe 3×2".into() }
    }

    #[test]
    fn a_picture_round_trips() {
        let stored = encode(&sample()).unwrap();
        assert_eq!(&stored[..8], b"WRPMETA\x1A");
        assert_eq!(decode(&stored), Ok(sample()));
        assert_eq!(stored_len(&stored), Some(stored.len()));
        assert_eq!((stored_len(&stored[..HEADER_LEN - 1]), stored_len(&[0; HEADER_LEN])), (None, None));
        // A page of one colour packs small, and comes back whole.
        let page = Picture { width: 794, height: 1123, pels: vec![0x00FF_FFFF; 794 * 1123], description: String::new() };
        let stored = encode(&page).unwrap();
        assert!(stored.len() < 16 * 1024, "{}", stored.len());
        assert_eq!(decode(&stored), Ok(page));
    }

    #[test]
    fn what_is_outside_the_bounds_is_not_encoded() {
        let mut p = sample();
        p.pels.pop();
        assert_eq!(encode(&p), None, "pels that are not width × height");
        assert_eq!(encode(&Picture { width: 0, ..sample() }), None);
        assert_eq!(encode(&Picture { description: "x".repeat(MAX_DESCRIPTION_BYTES + 1), ..sample() }), None);
        assert!(!fits(MAX_DIMENSION + 1, 1) && !fits(MAX_DIMENSION, MAX_DIMENSION) && fits(MAX_DIMENSION, 1024));
    }

    #[test]
    fn damaged_bits_are_refused() {
        let stored = encode(&sample()).unwrap();
        assert_eq!(decode(&stored[..HEADER_LEN - 1]), Err(Refusal::Truncated));
        assert_eq!(decode(&stored[..stored.len() - 1]), Err(Refusal::Truncated));
        assert_eq!(decode(b"\x5A\x00\x10\xD3\xA8\xA8 an IBM metafile's start"), Err(Refusal::NotAMetafile));
        let with = |at: usize, bytes: &[u8]| { let mut s = stored.clone(); s[at..at + bytes.len()].copy_from_slice(bytes); s };
        assert_eq!(decode(&with(8, &2u16.to_le_bytes())), Err(Refusal::Version));
        assert_eq!(decode(&with(12, &0u32.to_le_bytes())), Err(Refusal::Bounds), "no width");
        assert_eq!(decode(&with(12, &(MAX_DIMENSION + 1).to_le_bytes())), Err(Refusal::Bounds));
        assert_eq!(decode(&with(20, &1u32.to_le_bytes())), Err(Refusal::Bounds), "units other than pels");
        assert_eq!(decode(&with(10, &2000u16.to_le_bytes())), Err(Refusal::Bounds), "a description too long");
        // A size the picture does not inflate to, either way.
        assert_eq!(decode(&with(16, &3u32.to_le_bytes())), Err(Refusal::Picture));
        assert_eq!(decode(&with(16, &1u32.to_le_bytes())), Err(Refusal::Picture));
        // Bytes after the picture, a broken stream, a description that is
        // not text.
        let mut longer = stored.clone();
        longer.push(0);
        assert_eq!(decode(&longer), Err(Refusal::Picture));
        let last = stored.len() - 1;
        let mut broken = stored.clone();
        for b in &mut broken[HEADER_LEN + sample().description.len()..last] { *b = 0xFF; }
        assert_eq!(decode(&broken), Err(Refusal::Picture));
        assert_eq!(decode(&with(HEADER_LEN, &[0xFF])), Err(Refusal::Description));
        assert_eq!(decode(&with(HEADER_LEN, &[0])), Err(Refusal::Description), "a zero in the description");
    }

    /// Code review 2026-12-19: a picture that does not pack is stored in
    /// blocks of the encoder's own, so no stored form passes
    /// `MAX_STORED_LEN`; it reads back the same.
    #[test]
    fn a_picture_that_does_not_pack_keeps_to_the_bound() {
        let mut seed = 0x2545_F491u32;
        let mut noise = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed & 0x00FF_FFFF };
        let picture = Picture { width: 512, height: 300, pels: (0..512 * 300).map(|_| noise()).collect(), description: "x".repeat(100) };
        let stored = encode(&picture).unwrap();
        let raw = 512 * 300 * BYTES_PER_PEL;
        assert!(stored.len() <= HEADER_LEN + 100 + stored_len_of(raw), "{}", stored.len());
        assert_eq!(decode(&stored), Ok(picture));
        assert_eq!(claimed_pels(&stored), Some(512 * 300));
        // Stored blocks of every shape inflate to their bytes.
        for len in [0usize, 1, STORED_BLOCK, STORED_BLOCK + 1, 3 * STORED_BLOCK] {
            let raw: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let blocks = stored_blocks(&raw);
            assert_eq!(blocks.len(), stored_len_of(len));
            assert_eq!(miniz_oxide::inflate::decompress_to_vec_with_limit(&blocks, len).unwrap(), raw);
        }
        assert_eq!(MAX_STORED_LEN, HEADER_LEN + MAX_DESCRIPTION_BYTES + 12_582_912 + 193 * 5);
    }

    /// A header that claims the largest picture over a few bytes costs no
    /// allocation of its size: the inflate stops at what is there.
    #[test]
    fn a_large_claim_over_little_data_is_refused() {
        let mut stored = encode(&sample()).unwrap();
        stored[12..16].copy_from_slice(&MAX_DIMENSION.to_le_bytes());
        stored[16..20].copy_from_slice(&1024u32.to_le_bytes());
        assert_eq!(decode(&stored), Err(Refusal::Picture));
    }
}
