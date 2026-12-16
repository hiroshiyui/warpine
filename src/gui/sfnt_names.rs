// SPDX-License-Identifier: GPL-3.0-or-later
//! What a host font file holds (ADR-0205): its faces' family names,
//! styles and pitch, read from the OpenType table directory and its
//! `name`, `OS/2` and `post` tables alone, so a font is indexed without
//! being read whole. The file comes through `read(offset, len)`, which
//! gives fewer bytes (or none) past its end; nothing it gives is trusted.
//! Shared with the fuzz target `host_font` (`#[path]`).

#![forbid(unsafe_code)]

/// The most faces of a collection (`ttcf`) read.
pub const MAX_COLLECTION: u32 = 64;
/// The most table records of a face read.
const MAX_TABLES: u16 = 256;
/// The longest `name` table read.
const MAX_NAME_TABLE: u32 = 256 * 1024;
/// The longest family name kept: an OS/2 face name holds 31 bytes and its
/// NUL (`FACESIZE`), so a longer one could not be asked for.
pub const MAX_FAMILY: usize = 31;

const TAG_COLLECTION: u32 = u32::from_be_bytes(*b"ttcf");
const TAG_NAME: u32 = u32::from_be_bytes(*b"name");
const TAG_OS2: u32 = u32::from_be_bytes(*b"OS/2");
const TAG_POST: u32 = u32::from_be_bytes(*b"post");
const TAG_CMAP: u32 = u32::from_be_bytes(*b"cmap");
const TAG_GLYF: u32 = u32::from_be_bytes(*b"glyf");
const TAG_CFF: u32 = u32::from_be_bytes(*b"CFF ");
const TAG_CFF2: u32 = u32::from_be_bytes(*b"CFF2");
/// The sfnt versions of a face: TrueType outlines, CFF ones (`OTTO`), and
/// Apple's `true`.
const SFNT_VERSIONS: [u32; 3] = [0x0001_0000, u32::from_be_bytes(*b"OTTO"), u32::from_be_bytes(*b"true")];

/// `name` IDs: the family, the subfamily (style) and the typographic
/// family, which groups more than four styles under one name.
const NAME_FAMILY: u16 = 1;
const NAME_SUBFAMILY: u16 = 2;
const NAME_TYPO_FAMILY: u16 = 16;
const PLATFORM_MAC: u16 = 1;
const PLATFORM_WINDOWS: u16 = 3;
const LANG_EN_US: u16 = 0x0409;
/// `OS/2`'s `fsSelection` bits and the weight from which a face is bold.
const FS_ITALIC: u16 = 0x0001;
const FS_BOLD: u16 = 0x0020;
const WEIGHT_BOLD: u16 = 600;
/// The weights and width a face without an `OS/2` table is taken to have.
pub const WEIGHT_REGULAR: u16 = 400;
pub const WEIGHT_BOLD_FACE: u16 = 700;
pub const WIDTH_NORMAL: u16 = 5;

/// One face of a font file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaceInfo {
    /// Its index in a collection (0 in a single face's file).
    pub index: u32,
    /// Its family name: printable ASCII, at most [`MAX_FAMILY`] bytes.
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    /// Fixed pitch (`post`'s `isFixedPitch`).
    pub fixed: bool,
    /// `OS/2`'s `usWeightClass` (100 to 900) and `usWidthClass` (1 to 9,
    /// 5 normal): of the faces of one style, the one nearest a regular or
    /// bold weight at the normal width is drawn (code review of group D).
    pub weight: u16,
    pub width: u16,
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// Exactly `len` bytes at `offset`, or `None`.
fn read_exact(read: &mut dyn FnMut(u64, usize) -> Vec<u8>, offset: u64, len: usize) -> Option<Vec<u8>> {
    let b = read(offset, len);
    (b.len() == len).then_some(b)
}

/// The faces of the font file `read` gives: each one that has outlines
/// and a character map and a family name an OS/2 program can ask for.
pub fn faces(read: &mut dyn FnMut(u64, usize) -> Vec<u8>) -> Vec<FaceInfo> {
    let Some(head) = read_exact(read, 0, 12) else { return Vec::new() };
    let Some(tag) = be32(&head, 0) else { return Vec::new() };
    let offsets: Vec<(u32, u64)> = if tag == TAG_COLLECTION {
        let n = be32(&head, 8).unwrap_or(0).min(MAX_COLLECTION);
        let Some(table) = read_exact(read, 12, n as usize * 4) else { return Vec::new() };
        (0..n).filter_map(|i| Some((i, u64::from(be32(&table, i as usize * 4)?)))).collect()
    } else {
        vec![(0, 0)]
    };
    offsets.into_iter().filter_map(|(index, at)| face(read, index, at)).collect()
}

/// The face whose table directory is at `at`.
fn face(read: &mut dyn FnMut(u64, usize) -> Vec<u8>, index: u32, at: u64) -> Option<FaceInfo> {
    let dir = read_exact(read, at, 12)?;
    if !SFNT_VERSIONS.contains(&be32(&dir, 0)?) { return None; }
    let count = be16(&dir, 4)?.min(MAX_TABLES);
    let records = read_exact(read, at.checked_add(12)?, usize::from(count) * 16)?;
    let table = |tag: u32| -> Option<(u64, u32)> {
        (0..usize::from(count)).find_map(|i| {
            let r = i * 16;
            (be32(&records, r)? == tag).then(|| Some((u64::from(be32(&records, r + 8)?), be32(&records, r + 12)?)))?
        })
    };
    if table(TAG_CMAP).is_none() || [TAG_GLYF, TAG_CFF, TAG_CFF2].iter().all(|&t| table(t).is_none()) {
        return None;
    }
    let (name_at, name_len) = table(TAG_NAME)?;
    if name_len > MAX_NAME_TABLE { return None; }
    let name = read_exact(read, name_at, name_len as usize)?;
    // The family of at most four styles first, as OS/2's face names are
    // (a typographic family holds widths and weights an OS/2 program could
    // not tell apart); the typographic one when that is too long.
    let family = english_name(&name, NAME_FAMILY).or_else(|| english_name(&name, NAME_TYPO_FAMILY))?;
    let subfamily = english_name(&name, NAME_SUBFAMILY).unwrap_or_default().to_ascii_lowercase();
    // The style from OS/2 (its first 64 bytes hold the weight at 4 and
    // fsSelection at 62), else from the subfamily's words.
    let os2 = table(TAG_OS2).and_then(|(at, len)| (len >= 64).then_some(at)).and_then(|at| read_exact(read, at, 64));
    let (bold, italic, weight, width) = match os2 {
        Some(t) => {
            let (weight, width, sel) = (be16(&t, 4)?, be16(&t, 6)?, be16(&t, 62)?);
            (sel & FS_BOLD != 0 || weight >= WEIGHT_BOLD, sel & FS_ITALIC != 0, weight, width)
        }
        None => {
            let bold = subfamily.contains("bold");
            (bold, subfamily.contains("italic") || subfamily.contains("oblique"),
             if bold { WEIGHT_BOLD_FACE } else { WEIGHT_REGULAR }, WIDTH_NORMAL)
        }
    };
    let fixed = table(TAG_POST).and_then(|(at, len)| (len >= 16).then_some(at))
        .and_then(|at| read_exact(read, at, 16)).and_then(|t| be32(&t, 12)).is_some_and(|f| f != 0);
    Some(FaceInfo { index, family, bold, italic, fixed, weight, width })
}

/// Name `id`'s English text: Windows' US English (UTF-16BE) first, else a
/// Windows one of another language, else Macintosh Roman's English. Only
/// printable ASCII names of at most [`MAX_FAMILY`] bytes are taken (an
/// OS/2 face name is in the program's code page; ASCII is in all of them).
fn english_name(t: &[u8], id: u16) -> Option<String> {
    let count = be16(t, 2)?;
    let strings = usize::from(be16(t, 4)?);
    let mut best: Option<(u8, String)> = None;
    for i in 0..usize::from(count) {
        let r = 6 + i * 12;
        let (platform, lang, name_id) = (be16(t, r)?, be16(t, r + 4)?, be16(t, r + 6)?);
        if name_id != id { continue; }
        let (len, off) = (usize::from(be16(t, r + 8)?), usize::from(be16(t, r + 10)?));
        let start = strings.checked_add(off)?;
        let Some(bytes) = t.get(start..start.checked_add(len)?) else { continue };
        let (rank, text) = match platform {
            PLATFORM_WINDOWS => {
                let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
                (if lang == LANG_EN_US { 0 } else { 1 }, String::from_utf16(&units).ok())
            }
            PLATFORM_MAC if lang == 0 => (2, bytes.is_ascii().then(|| String::from_utf8_lossy(bytes).into_owned())),
            _ => continue,
        };
        let Some(text) = text.map(|s| s.trim().to_string()) else { continue };
        if text.is_empty() || text.len() > MAX_FAMILY || !text.bytes().all(|b| (0x20..0x7F).contains(&b)) { continue; }
        if best.as_ref().is_none_or(|(r, _)| rank < *r) { best = Some((rank, text)); }
    }
    best.map(|(_, s)| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(data: &[u8]) -> impl FnMut(u64, usize) -> Vec<u8> + '_ {
        move |at, len| {
            let start = (at as usize).min(data.len());
            data[start..start.saturating_add(len).min(data.len())].to_vec()
        }
    }

    /// A face's file of the given tables (tag, data), at offset `base` of
    /// a file whose first `base` bytes the caller fills.
    fn sfnt(tables: &[(&[u8; 4], Vec<u8>)], base: usize) -> Vec<u8> {
        let mut out = vec![0, 1, 0, 0];
        out.extend((tables.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        let mut at = base + 12 + tables.len() * 16;
        let mut body: Vec<u8> = Vec::new();
        for (tag, data) in tables {
            out.extend(*tag);
            out.extend([0; 4]);
            out.extend((at as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            at += data.len();
            body.extend(data);
        }
        out.extend(body);
        out
    }

    /// A `name` table of (platform, language, id, text) records.
    fn name_table(records: &[(u16, u16, u16, &str)]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut out = vec![0, 0];
        out.extend((records.len() as u16).to_be_bytes());
        out.extend(((6 + records.len() * 12) as u16).to_be_bytes());
        for &(platform, lang, id, text) in records {
            let bytes: Vec<u8> = if platform == PLATFORM_WINDOWS {
                text.encode_utf16().flat_map(u16::to_be_bytes).collect()
            } else { text.as_bytes().to_vec() };
            for v in [platform, if platform == PLATFORM_WINDOWS { 1 } else { 0 }, lang, id,
                      bytes.len() as u16, strings.len() as u16] {
                out.extend(v.to_be_bytes());
            }
            strings.extend(bytes);
        }
        out.extend(strings);
        out
    }

    fn os2(weight: u16, selection: u16) -> Vec<u8> {
        let mut t = vec![0; 64];
        t[4..6].copy_from_slice(&weight.to_be_bytes());
        t[6..8].copy_from_slice(&WIDTH_NORMAL.to_be_bytes());
        t[62..64].copy_from_slice(&selection.to_be_bytes());
        t
    }

    fn post(fixed: bool) -> Vec<u8> {
        let mut t = vec![0; 32];
        t[12..16].copy_from_slice(&u32::from(fixed).to_be_bytes());
        t
    }

    fn face_file(family: &str, weight: u16, selection: u16, fixed: bool, base: usize) -> Vec<u8> {
        sfnt(&[(b"cmap", vec![0; 4]), (b"glyf", vec![0; 4]),
               (b"name", name_table(&[(PLATFORM_MAC, 0, 1, "Mac Name"), (PLATFORM_WINDOWS, 0x0407, 1, "German"),
                                      (PLATFORM_WINDOWS, LANG_EN_US, 1, family)])),
               (b"OS/2", os2(weight, selection)), (b"post", post(fixed))], base)
    }

    #[test]
    fn a_face_s_family_style_and_pitch_are_read() {
        let file = face_file("Test Mono", 700, FS_ITALIC, true, 0);
        assert_eq!(faces(&mut reader(&file)),
                   [FaceInfo { index: 0, family: "Test Mono".into(), bold: true, italic: true, fixed: true, weight: 700, width: WIDTH_NORMAL }]);
        let file = face_file("Test Sans", 400, 0, false, 0);
        let f = &faces(&mut reader(&file))[0];
        assert_eq!((f.family.as_str(), f.bold, f.italic, f.fixed), ("Test Sans", false, false, false));
    }

    #[test]
    fn the_four_style_family_first_and_the_subfamily_without_os2() {
        let file = |family: &str| sfnt(&[(b"cmap", vec![0; 4]), (b"CFF ", vec![0; 4]),
                          (b"name", name_table(&[(PLATFORM_WINDOWS, LANG_EN_US, 1, family),
                                                 (PLATFORM_WINDOWS, LANG_EN_US, 2, "Bold Oblique"),
                                                 (PLATFORM_WINDOWS, LANG_EN_US, 16, "Fam"),
                                                 (PLATFORM_MAC, 0, 1, "Mac")]))], 0);
        assert_eq!(faces(&mut reader(&file("Fam Condensed"))),
                   [FaceInfo { index: 0, family: "Fam Condensed".into(), bold: true, italic: true, fixed: false,
                               weight: WEIGHT_BOLD_FACE, width: WIDTH_NORMAL }]);
        let long = "Fam Extra Condensed SemiBold Narrow";
        assert_eq!(faces(&mut reader(&file(long)))[0].family, "Mac", "too long: Macintosh's family, still of four styles");
        let only_typo = sfnt(&[(b"cmap", vec![0; 4]), (b"CFF ", vec![0; 4]),
                               (b"name", name_table(&[(PLATFORM_WINDOWS, LANG_EN_US, 1, long),
                                                      (PLATFORM_WINDOWS, LANG_EN_US, 16, "Fam")]))], 0);
        assert_eq!(faces(&mut reader(&only_typo))[0].family, "Fam", "no other: the typographic family");
    }

    #[test]
    fn a_collection_s_faces_are_each_read() {
        let first = face_file("One", 400, 0, false, 20);
        let mut file = b"ttcf".to_vec();
        file.extend([0, 1, 0, 0, 0, 0, 0, 2]);
        file.extend(20u32.to_be_bytes());
        file.extend(((20 + first.len()) as u32).to_be_bytes());
        file.extend(&first);
        file.extend(face_file("Two", 400, 0, false, 20 + first.len()));
        let got: Vec<_> = faces(&mut reader(&file)).into_iter().map(|f| (f.index, f.family)).collect();
        assert_eq!(got, [(0, "One".to_string()), (1, "Two".to_string())]);
    }

    #[test]
    fn faces_without_outlines_names_or_with_long_or_odd_names_are_left_out() {
        let no_outlines = sfnt(&[(b"cmap", vec![0; 4]), (b"name", name_table(&[(PLATFORM_WINDOWS, LANG_EN_US, 1, "X")]))], 0);
        assert!(faces(&mut reader(&no_outlines)).is_empty());
        let long = face_file(&"L".repeat(MAX_FAMILY + 1), 400, 0, false, 0);
        let f = faces(&mut reader(&long));
        assert_eq!(f[0].family, "German", "the long English name skipped, another language's taken");
        let only_cjk = sfnt(&[(b"cmap", vec![0; 4]), (b"glyf", vec![0; 4]),
                             (b"name", name_table(&[(PLATFORM_WINDOWS, LANG_EN_US, 1, "日本")]))], 0);
        assert!(faces(&mut reader(&only_cjk)).is_empty());
    }

    #[test]
    fn short_and_junk_files_read_as_no_faces() {
        let file = face_file("Cut", 400, 0, false, 0);
        for len in 0..file.len() {
            // Never a panic; a cut name table gives no face.
            let _ = faces(&mut reader(&file[..len]));
        }
        assert!(faces(&mut reader(b"not a font at all")).is_empty());
        let mut huge = b"ttcf\0\x01\0\0\xff\xff\xff\xff".to_vec();
        huge.extend([0xff; 64]);
        assert!(faces(&mut reader(&huge)).is_empty());
    }
}
