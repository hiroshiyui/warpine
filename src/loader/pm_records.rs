// SPDX-License-Identifier: GPL-3.0-or-later
//! PM's records read back from storage a program can change: the parsers
//! alone, without the loader, so the fuzz target `pm_records` reaches them
//! (ADR-0112, ADR-0191 addendum P5). Each caller keeps what needs the
//! loader (fonts, window geometry bounds, the environment's escapes).
//!
//! - `WinStoreWindowPos` / `WinRestoreWindowPos` records in the user
//!   profile (Warpine's own layout, unverified);
//! - the user-profile path `PrfReset` leaves in the session table;
//! - `PP_FONTNAMESIZE` values ("10.Helv.Underscore");
//! - the start options a `WinStartApp` child finds in its environment;
//! - structures a program gives PM calls, read from its memory once and
//!   decoded here (round five, P5): `DRAGIMAGE` ([`dragimage`]), `FONTDLG`
//!   ([`fontdlg`]), `FILEDLG` ([`filedlg`]), slider and value-set control
//!   data ([`controls`]) and `WinSetSysColors`' table ([`syscolors`]).

/// The start of a `WinStoreWindowPos` record (Warpine's own layout).
pub const WINPOS_MAGIC: &[u8; 8] = b"WRPWPOS1";
/// The little-endian `LONG`s of the record after its start: x, y, cx, cy,
/// state (0 normal, 1 minimized, 2 maximized), the normal x, y, cx, cy and
/// the icon x, y.
pub const WINPOS_FIELDS: usize = 11;

/// A `WinStoreWindowPos` record of `fields`.
pub fn encode_window_pos(fields: &[i32; WINPOS_FIELDS]) -> Vec<u8> {
    let mut r = WINPOS_MAGIC.to_vec();
    r.extend(fields.iter().flat_map(|v| v.to_le_bytes()));
    r
}

/// The fields of a `WinStoreWindowPos` record; `None` unless it is one,
/// of exactly its length.
pub fn parse_window_pos(record: &[u8]) -> Option<[i32; WINPOS_FIELDS]> {
    let body = record.strip_prefix(WINPOS_MAGIC.as_slice())?;
    if body.len() != WINPOS_FIELDS * 4 { return None; }
    let mut out = [0i32; WINPOS_FIELDS];
    for (v, b) in out.iter_mut().zip(body.as_chunks::<4>().0) {
        *v = i32::from_le_bytes(*b);
    }
    Some(out)
}

/// Longest user-profile path kept (OS/2's `CCHMAXPATH`, 260, with its NUL).
pub const MAX_PROFILE_PATH: usize = 259;

/// A user-profile path read from the session table: one line, an absolute
/// OS/2 path (`X:\…`) of characters that are not controls, at most
/// `MAX_PROFILE_PATH` bytes.
pub fn parse_profile_path(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    let b = text.as_bytes();
    let ok = b.len() >= 4 && b.len() <= MAX_PROFILE_PATH && b[0].is_ascii_alphabetic() && &b[1..3] == b":\\"
        && !text.chars().any(char::is_control);
    ok.then(|| text.to_string())
}

/// Largest point size a `PP_FONTNAMESIZE` value may name.
pub const MAX_FONT_POINTS: u32 = 120;

/// The text of a `PP_FONTNAMESIZE` value: up to its first NUL.
fn font_text(value: &[u8]) -> &[u8] {
    &value[..value.iter().position(|&b| b == 0).unwrap_or(value.len())]
}

/// A `PP_FONTNAMESIZE` value's point size (1 to `MAX_FONT_POINTS`) and
/// face, trimmed: "10.Helv" is (10, "Helv"); a face may hold more dots
/// ("12.Courier.Bold" is (12, "Courier.Bold")).
pub fn parse_font_points_face(value: &[u8]) -> Option<(u32, &str)> {
    let text = std::str::from_utf8(font_text(value)).ok()?;
    let (points, face) = text.split_once('.')?;
    let points: u32 = points.trim().parse().ok()?;
    let face = face.trim();
    (points != 0 && points <= MAX_FONT_POINTS && !face.is_empty()).then_some((points, face))
}

/// The emphases a `PP_FONTNAMESIZE` value names after its face ("10.Helv.
/// Underscore.Strikeout"): underscore and strikeout, any case.
pub fn font_emphasis(value: &[u8]) -> (bool, bool) {
    let text = String::from_utf8_lossy(font_text(value));
    let has = |word: &str| text.split('.').skip(2).any(|w| w.trim().eq_ignore_ascii_case(word));
    (has("Underscore"), has("Strikeout"))
}

/// The parts of the start options' text, as `pm_startapp` writes it:
/// `OPTIONS;FL,X,Y,CX,CY;ICON;TITLE` (the window position, the icon and
/// the title may be empty; the icon file's name in hexadecimal digits, two
/// a byte, so no `;` of it splits the record; the title still escaped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartText<'a> {
    pub options: u32,
    /// `swpInitial`'s fl, x, y, cx, cy, unbounded.
    pub swp: Option<[i64; 5]>,
    /// `PROGDETAILS.pszIcon`'s bytes (round seven P6).
    pub icon: Option<Vec<u8>>,
    pub title: Option<&'a [u8]>,
}

/// The longest icon file name a start record carries, in bytes.
pub const MAX_START_ICON: usize = 260;

/// `bytes` as hexadecimal digits, two a byte (lowercase).
pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// [`hex_encode`] undone; `None` for an odd count or a non-digit.
pub fn hex_decode(text: &[u8]) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) { return None; }
    text.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()).collect()
}

/// The parts of start options' text; `None` when it is not well formed.
pub fn parse_start_options(bytes: &[u8]) -> Option<StartText<'_>> {
    let mut parts = bytes.splitn(4, |&b| b == b';');
    let options = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    let swp_text = std::str::from_utf8(parts.next()?).ok()?;
    let swp = if swp_text.is_empty() { None } else {
        let n: Vec<i64> = swp_text.split(',').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        Some(<[i64; 5]>::try_from(n).ok()?)
    };
    let icon_text = parts.next()?;
    if icon_text.len() > 2 * MAX_START_ICON { return None; }
    let icon = if icon_text.is_empty() { None } else { Some(hex_decode(icon_text)?) };
    let title = parts.next().filter(|t| !t.is_empty());
    Some(StartText { options, swp, icon, title })
}

/// A little-endian `ULONG` at `at` (the caller has checked the length).
fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// A little-endian `USHORT` at `at` (the caller has checked the length).
fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

/// `DRAGIMAGE` (`<pmstddlg.h>`): one layer of `DrgDrag`'s picture.
pub mod dragimage {
    use super::{le16, le32};

    /// `DRAGIMAGE` fields and size.
    pub const DIM_CPTL: u32 = 2;
    pub const DIM_HIMAGE: u32 = 4;
    pub const DIM_CX_STRETCH: u32 = 8;
    pub const DIM_CY_STRETCH: u32 = 12;
    pub const DIM_FL: u32 = 16;
    pub const DIM_CX_OFFSET: u32 = 20;
    pub const DIM_CY_OFFSET: u32 = 22;
    pub const DRAGIMAGE_SIZE: u32 = 24;

    /// The fields of a `DRAGIMAGE` Warpine reads.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct DragImageRecord {
        /// `cptl`: a polygon's point count.
        pub cptl: u16,
        /// `hImage`: an icon, a bitmap, or a polygon's points.
        pub h_image: u32,
        pub cx_stretch: i32,
        pub cy_stretch: i32,
        pub fl: u32,
        pub cx_offset: i16,
        pub cy_offset: i16,
    }

    /// A `DRAGIMAGE`'s fields; `None` when `b` is shorter than one.
    pub fn parse_drag_image(b: &[u8]) -> Option<DragImageRecord> {
        if b.len() < DRAGIMAGE_SIZE as usize { return None; }
        Some(DragImageRecord {
            cptl: le16(b, DIM_CPTL as usize),
            h_image: le32(b, DIM_HIMAGE as usize),
            cx_stretch: le32(b, DIM_CX_STRETCH as usize) as i32,
            cy_stretch: le32(b, DIM_CY_STRETCH as usize) as i32,
            fl: le32(b, DIM_FL as usize),
            cx_offset: le16(b, DIM_CX_OFFSET as usize) as i16,
            cy_offset: le16(b, DIM_CY_OFFSET as usize) as i16,
        })
    }

    /// A polygon's `POINTL`s (eight bytes each; a trailing part ignored).
    pub fn parse_pointls(b: &[u8]) -> Vec<(i32, i32)> {
        b.as_chunks::<8>().0.iter()
            .map(|p| (i32::from_le_bytes([p[0], p[1], p[2], p[3]]), i32::from_le_bytes([p[4], p[5], p[6], p[7]])))
            .collect()
    }
}

/// `FONTDLG` and `FATTRS` (`<pmstddlg.h>`, `<pmwin.h>`): what `WinFontDlg`
/// reads when the dialog starts.
pub mod fontdlg {
    use super::{le16, le32};

    /// `FACESIZE` (<pmwin.h>): a face name with its NUL.
    pub const FACESIZE: usize = 32;

    // FONTDLG field offsets (<pmstddlg.h>; every field naturally aligned).
    pub const FN_CB_SIZE: usize = 0;
    pub const FN_PSZ_TITLE: usize = 12;
    pub const FN_PSZ_PREVIEW: usize = 16;
    pub const FN_PSZ_PT_SIZE_LIST: usize = 20;
    pub const FN_PFN_DLG_PROC: usize = 24;
    pub const FN_PSZ_FAMILYNAME: usize = 28;
    pub const FN_FX_POINT_SIZE: usize = 32;
    pub const FN_FL: usize = 36;
    pub const FN_FL_FLAGS: u32 = 40;
    pub const FN_FL_TYPE: u32 = 44;
    pub const FN_FL_STYLE: usize = 52;
    pub const FN_FL_STYLE_MASK: u32 = 56;
    pub const FN_CLR_FORE: usize = 60;
    pub const FN_CLR_BACK: usize = 64;
    pub const FN_LRETURN: u32 = 72;
    pub const FN_LSRC: u32 = 76;
    pub const FN_LEM_HEIGHT: u32 = 80;
    pub const FN_LX_HEIGHT: u32 = 84;
    pub const FN_LEXTERNAL_LEADING: u32 = 88;
    pub const FN_HMOD: usize = 92;
    pub const FN_FATTRS: usize = 96;
    pub const FN_SNOMINAL_POINT_SIZE: u32 = 152;
    pub const FN_US_WEIGHT: u32 = 154;
    pub const FN_US_WIDTH: u32 = 156;
    pub const FN_X: usize = 158;
    pub const FN_Y: usize = 160;
    pub const FN_US_DLG_ID: usize = 162;
    pub const FN_US_FAMILY_BUF_LEN: usize = 164;
    /// `sizeof(FONTDLG)`.
    pub const FONTDLG_SIZE: usize = 168;

    // FATTRS field offsets (<pmwin.h>).
    pub const FA_RECORD_LENGTH: usize = 0;
    pub const FA_SELECTION: usize = 2;
    pub const FA_FACENAME: usize = 8;
    pub const FA_CODEPAGE: usize = 42;
    pub const FA_MAX_BASELINE_EXT: usize = 44;
    pub const FA_AVE_CHAR_WIDTH: usize = 48;
    pub const FA_FONT_USE: usize = 54;
    /// `sizeof(FATTRS)`.
    pub const FATTRS_SIZE: usize = 56;

    /// The `FONTDLG` fields the dialog reads.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct FontDlgIn {
        pub cb_size: u32,
        pub psz_title: u32,
        pub psz_preview: u32,
        pub psz_pt_size_list: u32,
        pub pfn_dlg_proc: u32,
        pub psz_familyname: u32,
        pub fx_point_size: u32,
        pub fl: u32,
        pub fl_style: u32,
        pub fl_style_mask: u32,
        pub clr_fore: u32,
        pub clr_back: u32,
        pub hmod: u32,
        /// `fAttrs`: `fsSelection` and the face name.
        pub fa_selection: u16,
        pub fa_facename: Vec<u8>,
        pub x: i16,
        pub y: i16,
        pub dlg_id: u16,
        pub family_buf_len: u16,
    }


    /// Parse the `FONTDLG_SIZE` bytes of a `FONTDLG`; `None` when shorter.
    pub fn parse_fontdlg(b: &[u8]) -> Option<FontDlgIn> {
        if b.len() < FONTDLG_SIZE {
            return None;
        }
        let face = &b[FN_FATTRS + FA_FACENAME..FN_FATTRS + FA_FACENAME + FACESIZE];
        let end = face.iter().position(|&c| c == 0).unwrap_or(FACESIZE);
        Some(FontDlgIn {
            cb_size: le32(b, FN_CB_SIZE),
            psz_title: le32(b, FN_PSZ_TITLE),
            psz_preview: le32(b, FN_PSZ_PREVIEW),
            psz_pt_size_list: le32(b, FN_PSZ_PT_SIZE_LIST),
            pfn_dlg_proc: le32(b, FN_PFN_DLG_PROC),
            psz_familyname: le32(b, FN_PSZ_FAMILYNAME),
            fx_point_size: le32(b, FN_FX_POINT_SIZE),
            fl: le32(b, FN_FL),
            fl_style: le32(b, FN_FL_STYLE),
            fl_style_mask: le32(b, FN_FL_STYLE_MASK as usize),
            clr_fore: le32(b, FN_CLR_FORE),
            clr_back: le32(b, FN_CLR_BACK),
            hmod: le32(b, FN_HMOD),
            fa_selection: le16(b, FN_FATTRS + FA_SELECTION),
            fa_facename: face[..end].to_vec(),
            x: le16(b, FN_X) as i16,
            y: le16(b, FN_Y) as i16,
            dlg_id: le16(b, FN_US_DLG_ID),
            family_buf_len: le16(b, FN_US_FAMILY_BUF_LEN),
        })
    }

}

/// `FILEDLG` (`<pmstddlg.h>`): what `WinFileDlg` reads when the dialog
/// starts.
pub mod filedlg {
    use super::{le16, le32};

    /// `CCHMAXPATH` (`<bsedos.h>`): a full path with its NUL.
    pub const CCHMAXPATH: usize = 260;

    // FILEDLG field offsets (<pmstddlg.h>; every field naturally aligned).
    pub const FD_CB_SIZE: usize = 0;
    pub const FD_FL: usize = 4;
    pub const FD_LRETURN: u32 = 12;
    pub const FD_LSRC: u32 = 16;
    pub const FD_PSZ_TITLE: usize = 20;
    pub const FD_PSZ_OK_BUTTON: usize = 24;
    pub const FD_PFN_DLG_PROC: usize = 28;
    pub const FD_PSZ_ITYPE: usize = 32;
    pub const FD_PAPSZ_ITYPE_LIST: usize = 36;
    pub const FD_PSZ_IDRIVE: usize = 40;
    pub const FD_PAPSZ_IDRIVE_LIST: usize = 44;
    pub const FD_HMOD: usize = 48;
    pub const FD_SZ_FULL_FILE: usize = 52;
    pub const FD_PAPSZ_FQ_FILENAME: u32 = 312;
    pub const FD_UL_FQF_COUNT: u32 = 316;
    pub const FD_US_DLG_ID: usize = 320;
    pub const FD_X: usize = 322;
    pub const FD_Y: usize = 324;
    /// `sizeof(FILEDLG)`.
    pub const FILEDLG_SIZE: usize = 328;

    /// The `FILEDLG` fields the dialog reads (pointers unresolved).
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct FileDlgIn {
        pub cb_size: u32,
        pub fl: u32,
        pub psz_title: u32,
        pub psz_ok_button: u32,
        pub pfn_dlg_proc: u32,
        pub psz_itype: u32,
        pub papsz_itype_list: u32,
        pub psz_idrive: u32,
        pub papsz_idrive_list: u32,
        pub hmod: u32,
        /// `szFullFile` up to its NUL (at most `CCHMAXPATH` bytes).
        pub full_file: Vec<u8>,
        pub dlg_id: u16,
        pub x: i16,
        pub y: i16,
    }


    /// Parse the `FILEDLG_SIZE` bytes of a `FILEDLG`; `None` when shorter.
    pub fn parse_filedlg(b: &[u8]) -> Option<FileDlgIn> {
        if b.len() < FILEDLG_SIZE {
            return None;
        }
        let full = &b[FD_SZ_FULL_FILE..FD_SZ_FULL_FILE + CCHMAXPATH];
        let end = full.iter().position(|&c| c == 0).unwrap_or(CCHMAXPATH);
        Some(FileDlgIn {
            cb_size: le32(b, FD_CB_SIZE),
            fl: le32(b, FD_FL),
            psz_title: le32(b, FD_PSZ_TITLE),
            psz_ok_button: le32(b, FD_PSZ_OK_BUTTON),
            pfn_dlg_proc: le32(b, FD_PFN_DLG_PROC),
            psz_itype: le32(b, FD_PSZ_ITYPE),
            papsz_itype_list: le32(b, FD_PAPSZ_ITYPE_LIST),
            psz_idrive: le32(b, FD_PSZ_IDRIVE),
            papsz_idrive_list: le32(b, FD_PAPSZ_IDRIVE_LIST),
            hmod: le32(b, FD_HMOD),
            full_file: full[..end].to_vec(),
            dlg_id: le16(b, FD_US_DLG_ID),
            x: le16(b, FD_X) as i16,
            y: le16(b, FD_Y) as i16,
        })
    }

}

/// Slider (`SLDCDATA`) and value-set (`VSCDATA`) control data, given with
/// `WinCreateWindow`: a size, then the fields; past the size or the data,
/// a field is its default.
pub mod controls {
    use super::super::constants::{SLDCDATA_SCALE1_INCREMENTS, SLDCDATA_SCALE1_SPACING,
                                  SLDCDATA_SCALE2_INCREMENTS, SLDCDATA_SCALE2_SPACING,
                                  VSCDATA_ROW_COUNT, VSCDATA_COLUMN_COUNT};

    /// Most increments a slider's scale keeps (Warpine's bound on hostile
    /// control data).
    pub const MAX_SLIDER_INCREMENTS: u16 = 1024;
    /// Most items a value set holds (Warpine's bound on hostile `VSCDATA`).
    pub const MAX_VALUESET_ITEMS: usize = 4096;

    /// The data within its `cbSize` (the first `ULONG`), and within `ctl`.
    fn within_size(ctl: &[u8]) -> &[u8] {
        let cb = ctl.get(..4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        &ctl[..cb.min(ctl.len())]
    }

    /// `SLDCDATA`'s two scales as `(increments, spacing)`: fields past the
    /// end of `ctl` (or its `cbSize`) are 0, increments at most
    /// [`MAX_SLIDER_INCREMENTS`].
    pub fn parse_sldcdata_scales(ctl: &[u8]) -> [(u16, u16); 2] {
        let ctl = within_size(ctl);
        let w = |off: usize| ctl.get(off..off + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        [(w(SLDCDATA_SCALE1_INCREMENTS).min(MAX_SLIDER_INCREMENTS), w(SLDCDATA_SCALE1_SPACING)),
         (w(SLDCDATA_SCALE2_INCREMENTS).min(MAX_SLIDER_INCREMENTS), w(SLDCDATA_SCALE2_SPACING))]
    }

    /// `(rows, columns)` from `VSCDATA` bytes: 1 × 1 without (unverified),
    /// both at least 1 and together at most [`MAX_VALUESET_ITEMS`] items.
    pub fn parse_vscdata(ctl: &[u8]) -> (u16, u16) {
        let ctl = within_size(ctl);
        let w = |off: usize| ctl.get(off..off + 2).map_or(1, |b| u16::from_le_bytes([b[0], b[1]]));
        let rows = w(VSCDATA_ROW_COUNT).clamp(1, MAX_VALUESET_ITEMS as u16);
        let cols = w(VSCDATA_COLUMN_COUNT).clamp(1, (MAX_VALUESET_ITEMS / rows as usize) as u16);
        (rows, cols)
    }
}

/// `WinSetSysColors`' table (`<pmwin.h>`, the PM Reference).
pub mod syscolors {
    use super::super::constants::{LCOL_RESET, LCOL_PURECOLOR, LCOLF_INDRGB, LCOLF_CONSECRGB,
                                  PMERR_INVALID_FLAG, PMERR_PARAMETER_OUT_OF_RANGE,
                                  SYSCLR_SHADOWHILITEBGND, SYSCLR_HELPHILITE};

    /// The most `WinSetSysColors` data entries Warpine reads in one call.
    pub const MAX_SYS_COLOR_DATA: u32 = 4096;

    /// The table slot of system colour `clr` (`SYSCLR_*`), if it is one.
    pub fn sys_color_slot(clr: i32) -> Option<usize> {
        (SYSCLR_SHADOWHILITEBGND..=SYSCLR_HELPHILITE).contains(&clr)
            .then(|| (clr - SYSCLR_SHADOWHILITEBGND) as usize)
    }

    /// What a `WinSetSysColors` call asks for, checked: `(index, rgb)`
    /// pairs from the `count` `LONG`s at the start of `data`.
    /// `Err(PMERR_*)` when the options, format, count or data are invalid
    /// (more than [`MAX_SYS_COLOR_DATA`] entries, or fewer bytes than they
    /// take, are out of range).
    pub fn parse_sys_colors(options: u32, format: u32, start: i32, count: u32, data: &[u8])
        -> Result<Vec<(i32, u32)>, u32> {
        if options & !(LCOL_RESET | LCOL_PURECOLOR) != 0 {
            return Err(PMERR_INVALID_FLAG);
        }
        if count > MAX_SYS_COLOR_DATA || data.len() < count as usize * 4 {
            return Err(PMERR_PARAMETER_OUT_OF_RANGE);
        }
        let words: Vec<u32> = data[..count as usize * 4].as_chunks::<4>().0.iter()
            .map(|&b| u32::from_le_bytes(b)).collect();
        let pairs: Vec<(i32, u32)> = match format {
            LCOLF_INDRGB => {
                if !words.len().is_multiple_of(2) { return Err(PMERR_PARAMETER_OUT_OF_RANGE); }
                words.as_chunks::<2>().0.iter().map(|&[clr, rgb]| (clr as i32, rgb)).collect()
            }
            LCOLF_CONSECRGB => words.iter().enumerate()
                .map(|(i, &rgb)| (start.saturating_add(i as i32), rgb)).collect(),
            _ => return Err(PMERR_INVALID_FLAG),
        };
        if pairs.iter().any(|&(clr, _)| sys_color_slot(clr).is_none()) {
            return Err(PMERR_PARAMETER_OUT_OF_RANGE);
        }
        // A starting index outside the table is wrong even without data.
        if format == LCOLF_CONSECRGB && !words.is_empty() && sys_color_slot(start).is_none() {
            return Err(PMERR_PARAMETER_OUT_OF_RANGE);
        }
        Ok(pairs)
    }
}

/// A user's background choices for one window, kept in the user profile
/// under `WrpPM:PresParams` (ADR-0208, Warpine's own layout, unverified):
/// this start, then for each attribute its id (ULONG), its value's length
/// (USHORT) and the value.
pub const PRESPARAM_RECORD_MAGIC: &[u8; 6] = b"WRPPP1";
/// The attributes a record may hold, with their longest values:
/// `PP_FOREGROUNDCOLOR`, `PP_BACKGROUNDCOLOR` (4 bytes) and
/// `WRP_PP_BACKGROUNDIMAGE` (8 + 260).
pub const RECORD_ATTRIBUTES: [(u32, usize); 3] = [(1, 4), (3, 4), (0x7F00, 268)];

/// A record of `params` (only the allowed attributes, each once).
pub fn encode_presparam_record(params: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut r = PRESPARAM_RECORD_MAGIC.to_vec();
    for &(id, max) in &RECORD_ATTRIBUTES {
        if let Some((_, v)) = params.iter().find(|(i, v)| *i == id && !v.is_empty() && v.len() <= max) {
            r.extend(id.to_le_bytes());
            r.extend((v.len() as u16).to_le_bytes());
            r.extend(v);
        }
    }
    r
}

/// The attributes of a record; `None` unless it is one: its start, then
/// whole entries of allowed attributes within their lengths, each once.
pub fn parse_presparam_record(record: &[u8]) -> Option<Vec<(u32, Vec<u8>)>> {
    let mut rest = record.strip_prefix(PRESPARAM_RECORD_MAGIC.as_slice())?;
    let mut out: Vec<(u32, Vec<u8>)> = Vec::new();
    while !rest.is_empty() {
        let id = u32::from_le_bytes(rest.get(0..4)?.try_into().ok()?);
        let len = u16::from_le_bytes(rest.get(4..6)?.try_into().ok()?) as usize;
        let (_, max) = RECORD_ATTRIBUTES.iter().find(|(i, _)| *i == id)?;
        if len == 0 || len > *max || out.iter().any(|(i, _)| *i == id) { return None; }
        out.push((id, rest.get(6..6 + len)?.to_vec()));
        rest = &rest[6 + len..];
    }
    Some(out)
}

/// What a palette's drag item gives (ADR-0208): its rendering format and
/// its source name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteItem {
    /// `DRF_WRPCOLOR`, "#RRGGBB".
    Color(u32),
    /// `DRF_WRPWALLPAPER`, "mode,scale,path".
    Wallpaper { mode: u32, scale: u32, path: Vec<u8> },
    /// "DEFAULT" of either: the window's own attribute removed.
    Default { wallpaper: bool },
}

/// The rendering mechanism of palette items.
pub const DRM_WRPPRESPARAM: &str = "DRM_WRPPRESPARAM";
pub const DRF_WRPCOLOR: &str = "DRF_WRPCOLOR";
pub const DRF_WRPWALLPAPER: &str = "DRF_WRPWALLPAPER";
/// The longest wallpaper path a palette item names, without its NUL.
pub const MAX_PALETTE_PATH: usize = 259;

/// The item of format `format` (`DRF_WRPCOLOR` / `DRF_WRPWALLPAPER`) whose
/// source name is `source`; `None` for anything else.
pub fn parse_palette_item(format: &str, source: &[u8]) -> Option<PaletteItem> {
    let wallpaper = match format {
        DRF_WRPCOLOR => false,
        DRF_WRPWALLPAPER => true,
        _ => return None,
    };
    if source == b"DEFAULT" { return Some(PaletteItem::Default { wallpaper }); }
    if !wallpaper {
        let hex = source.strip_prefix(b"#").filter(|h| h.len() == 6)?;
        let hex = std::str::from_utf8(hex).ok()?;
        return u32::from_str_radix(hex, 16).ok().filter(|_| hex.bytes().all(|b| b.is_ascii_hexdigit())).map(PaletteItem::Color);
    }
    let mut parts = source.splitn(3, |&b| b == b',');
    let num = |p: Option<&[u8]>| std::str::from_utf8(p?).ok()?.parse::<u32>().ok();
    let (mode, scale) = (num(parts.next())?, num(parts.next())?);
    let path = parts.next()?;
    let ok = mode <= 3 && (1..=16).contains(&scale) && !path.is_empty() && path.len() <= MAX_PALETTE_PATH
        && !path.iter().any(|&b| b < 0x20);
    ok.then(|| PaletteItem::Wallpaper { mode, scale, path: path.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_pos_records_round_trip_and_refuse_others() {
        let fields: [i32; WINPOS_FIELDS] = std::array::from_fn(|i| i as i32 - 3);
        let r = encode_window_pos(&fields);
        assert_eq!(parse_window_pos(&r), Some(fields));
        assert_eq!(parse_window_pos(&r[..r.len() - 1]), None, "too short");
        assert_eq!(parse_window_pos(&[r.as_slice(), &[0]].concat()), None, "too long");
        assert_eq!(parse_window_pos(b"something else"), None);
    }

    #[test]
    fn profile_paths_are_absolute_lines() {
        assert_eq!(parse_profile_path(b"C:\\HOME.INI\n").as_deref(), Some("C:\\HOME.INI"));
        for bad in [&b"C:\\HOME.INI"[..], b"HOME.INI\n", b"C:HOME.INI\n", b"C:\\\n", b"C:\\A\tB\n", b"C:\\\x07.INI\n", b"1:\\A.INI\n", b"\xff:\\A\n"] {
            assert_eq!(parse_profile_path(bad), None, "{bad:?}");
        }
        let long = format!("C:\\{}\n", "A".repeat(MAX_PROFILE_PATH));
        assert_eq!(parse_profile_path(long.as_bytes()), None);
    }

    #[test]
    fn font_values_give_points_face_and_emphases() {
        assert_eq!(parse_font_points_face(b"10.Helv\0junk"), Some((10, "Helv")));
        assert_eq!(parse_font_points_face(b" 12 . Courier.Bold "), Some((12, "Courier.Bold")));
        for bad in [&b"Times"[..], b"0.Helv", b"10.", b"10. ", b"121.Helv", b"99999999999.Helv", b"\xff.Helv"] {
            assert_eq!(parse_font_points_face(bad), None, "{bad:?}");
        }
        assert_eq!(font_emphasis(b"10.Helv.Underscore"), (true, false));
        assert_eq!(font_emphasis(b"12.IBM Plex Sans Bold.Strikeout.underscore\0.x"), (true, true));
        assert_eq!(font_emphasis(b"10.Underscore"), (false, false), "the face itself");
    }

    /// Round five, P5: a `DRAGIMAGE` decoded whole; a short one refused;
    /// polygon points eight bytes each, a trailing part dropped.
    #[test]
    fn drag_images_decode_their_fields() {
        use dragimage::*;
        let mut b = vec![0u8; DRAGIMAGE_SIZE as usize];
        b[2..4].copy_from_slice(&3u16.to_le_bytes());
        b[4..8].copy_from_slice(&0xABCD_u32.to_le_bytes());
        b[8..12].copy_from_slice(&(-5i32).to_le_bytes());
        b[12..16].copy_from_slice(&40i32.to_le_bytes());
        b[16..20].copy_from_slice(&0x0009_u32.to_le_bytes());
        b[20..22].copy_from_slice(&(-7i16).to_le_bytes());
        b[22..24].copy_from_slice(&9i16.to_le_bytes());
        assert_eq!(parse_drag_image(&b), Some(DragImageRecord {
            cptl: 3, h_image: 0xABCD, cx_stretch: -5, cy_stretch: 40, fl: 9, cx_offset: -7, cy_offset: 9 }));
        assert_eq!(parse_drag_image(&b[..DRAGIMAGE_SIZE as usize - 1]), None);
        let pts = [1i32, -2, i32::MAX, i32::MIN].iter().flat_map(|v| v.to_le_bytes()).chain([1, 2, 3]).collect::<Vec<_>>();
        assert_eq!(parse_pointls(&pts), vec![(1, -2), (i32::MAX, i32::MIN)]);
        assert!(parse_pointls(&[]).is_empty());
    }

    /// The dialogs' records: their fields, a short one refused, a name
    /// without its NUL cut at the field's end.
    #[test]
    fn dialog_records_decode_and_stop_at_their_fields() {
        let mut f = vec![0u8; fontdlg::FONTDLG_SIZE];
        f[fontdlg::FN_FL..fontdlg::FN_FL + 4].copy_from_slice(&0x55u32.to_le_bytes());
        let face = fontdlg::FN_FATTRS + fontdlg::FA_FACENAME;
        f[face..face + fontdlg::FACESIZE].fill(b'A');
        let d = fontdlg::parse_fontdlg(&f).expect("a FONTDLG");
        assert_eq!((d.fl, d.fa_facename.len()), (0x55, fontdlg::FACESIZE));
        assert!(fontdlg::parse_fontdlg(&f[..fontdlg::FONTDLG_SIZE - 1]).is_none());
        let mut g = vec![0u8; filedlg::FILEDLG_SIZE];
        g[filedlg::FD_X..filedlg::FD_X + 2].copy_from_slice(&(-3i16).to_le_bytes());
        g[filedlg::FD_SZ_FULL_FILE..filedlg::FD_SZ_FULL_FILE + 3].copy_from_slice(b"A:\\");
        let d = filedlg::parse_filedlg(&g).expect("a FILEDLG");
        assert_eq!((d.x, d.full_file.as_slice()), (-3, &b"A:\\"[..]));
        assert!(filedlg::parse_filedlg(&g[..filedlg::FILEDLG_SIZE - 1]).is_none());
    }

    /// Control data within its `cbSize` and the bytes given; hostile
    /// counts clamped as the controls clamped them.
    #[test]
    fn control_data_is_bounded() {
        use controls::*;
        let sld = |cb: u32, a: u16, b: u16, c: u16, d: u16| -> Vec<u8> {
            [&cb.to_le_bytes()[..], &a.to_le_bytes(), &b.to_le_bytes(), &c.to_le_bytes(), &d.to_le_bytes()].concat()
        };
        assert_eq!(parse_sldcdata_scales(&sld(12, 6, 10, 3, 0)), [(6, 10), (3, 0)]);
        assert_eq!(parse_sldcdata_scales(&sld(12, 60000, 1, 0, 0))[0].0, MAX_SLIDER_INCREMENTS);
        assert_eq!(parse_sldcdata_scales(&sld(8, 6, 10, 3, 4)), [(6, 10), (0, 0)], "past cbSize");
        assert_eq!(parse_sldcdata_scales(&[0xFF; 3]), [(0, 0); 2]);
        let vsc = |cb: u32, r: u16, c: u16| [&cb.to_le_bytes()[..], &r.to_le_bytes(), &c.to_le_bytes()].concat();
        assert_eq!(parse_vscdata(&vsc(8, 2, 5)), (2, 5));
        assert_eq!(parse_vscdata(&vsc(8, 0, 0)), (1, 1));
        assert_eq!(parse_vscdata(&[]), (1, 1));
        let (r, c) = parse_vscdata(&vsc(8, 0xFFFF, 0xFFFF));
        assert!(r as usize * c as usize <= MAX_VALUESET_ITEMS);
    }

    /// `WinSetSysColors`' table from its bytes and count: pairs or a run
    /// from the start index; bad options, formats, counts, short data and
    /// indexes outside the table refused.
    #[test]
    fn sys_color_tables_are_checked() {
        use super::super::constants::*;
        use syscolors::*;
        let words = |w: &[u32]| w.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let clr = SYSCLR_HELPHILITE;
        assert_eq!(parse_sys_colors(0, LCOLF_INDRGB, 0, 2, &words(&[clr as u32, 0x123456])), Ok(vec![(clr, 0x123456)]));
        assert_eq!(parse_sys_colors(0, LCOLF_CONSECRGB, clr - 1, 2, &words(&[1, 2])), Ok(vec![(clr - 1, 1), (clr, 2)]));
        assert_eq!(parse_sys_colors(0, LCOLF_CONSECRGB, clr, 2, &words(&[1, 2])), Err(PMERR_PARAMETER_OUT_OF_RANGE), "past the table");
        assert_eq!(parse_sys_colors(0, LCOLF_INDRGB, 0, 1, &words(&[clr as u32])), Err(PMERR_PARAMETER_OUT_OF_RANGE), "odd");
        assert_eq!(parse_sys_colors(0x80, LCOLF_INDRGB, 0, 0, &[]), Err(PMERR_INVALID_FLAG));
        assert_eq!(parse_sys_colors(0, 9, 0, 0, &[]), Err(PMERR_INVALID_FLAG));
        assert_eq!(parse_sys_colors(0, LCOLF_CONSECRGB, clr, 2, &words(&[1])), Err(PMERR_PARAMETER_OUT_OF_RANGE), "short data");
        assert_eq!(parse_sys_colors(0, LCOLF_CONSECRGB, clr, MAX_SYS_COLOR_DATA + 1, &[]), Err(PMERR_PARAMETER_OUT_OF_RANGE));
        assert_eq!(parse_sys_colors(LCOL_RESET, LCOLF_CONSECRGB, 12345, 0, &[]), Ok(vec![]), "no data: no index");
        assert_eq!(sys_color_slot(SYSCLR_SHADOWHILITEBGND), Some(0));
        assert_eq!(sys_color_slot(SYSCLR_HELPHILITE + 1), None);
    }

    #[test]
    fn start_options_text_has_four_parts() {
        assert_eq!(parse_start_options(b"5;1,2,3,4,5;433a5c;Tit;le"),
                   Some(StartText { options: 5, swp: Some([1, 2, 3, 4, 5]), icon: Some(b"C:\\".to_vec()), title: Some(b"Tit;le") }));
        assert_eq!(parse_start_options(b"0;;;"), Some(StartText { options: 0, swp: None, icon: None, title: None }));
        assert_eq!(hex_decode(hex_encode(b"A;b\xFF").as_bytes()), Some(b"A;b\xFF".to_vec()));
        let long = "00".repeat(MAX_START_ICON + 1);
        for bad in [&b"x;;;"[..], b"1;2,3;;", b"1", b"1;1,2,3,4,5,6;;", b"-1;;;", b"1;1,2,3,4,x;;",
                    b"0;;abc;", b"0;;zz;", format!("0;;{long};").as_bytes()] {
            assert_eq!(parse_start_options(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_presparam_record_round_trips_and_bad_ones_are_refused() {
        let params = vec![(3, vec![1, 2, 3, 4]), (0x7F00, b"\x01\0\0\0\x01\0\0\0C:\\P.PNG\0".to_vec())];
        let r = encode_presparam_record(&params);
        assert_eq!(parse_presparam_record(&r), Some(params));
        // Only the allowed attributes are written.
        assert_eq!(parse_presparam_record(&encode_presparam_record(&[(15, b"10.Helv".to_vec())])), Some(Vec::new()));
        let mut twice = r.clone();
        twice.extend_from_slice(&r[6..16]);
        assert_eq!(parse_presparam_record(&twice), None, "an attribute twice");
        assert_eq!(parse_presparam_record(&r[..r.len() - 1]), None, "cut short");
        let mut long = PRESPARAM_RECORD_MAGIC.to_vec();
        long.extend(3u32.to_le_bytes());
        long.extend(5u16.to_le_bytes());
        long.extend([0; 5]);
        assert_eq!(parse_presparam_record(&long), None, "a colour of 5 bytes");
        assert_eq!(parse_presparam_record(b"WRPPP2"), None);
    }

    #[test]
    fn palette_items_are_read_strictly() {
        assert_eq!(parse_palette_item(DRF_WRPCOLOR, b"#1A2b3C"), Some(PaletteItem::Color(0x1A2B3C)));
        assert_eq!(parse_palette_item(DRF_WRPCOLOR, b"#+12345"), None);
        assert_eq!(parse_palette_item(DRF_WRPCOLOR, b"123456"), None);
        assert_eq!(parse_palette_item(DRF_WRPCOLOR, b"DEFAULT"), Some(PaletteItem::Default { wallpaper: false }));
        assert_eq!(parse_palette_item(DRF_WRPWALLPAPER, b"3,1,C:\\W,1.PNG"),
                   Some(PaletteItem::Wallpaper { mode: 3, scale: 1, path: b"C:\\W,1.PNG".to_vec() }));
        assert_eq!(parse_palette_item(DRF_WRPWALLPAPER, b"4,1,C:\\W.PNG"), None, "mode");
        assert_eq!(parse_palette_item(DRF_WRPWALLPAPER, b"0,0,C:\\W.PNG"), None, "scale");
        assert_eq!(parse_palette_item(DRF_WRPWALLPAPER, b"0,1,"), None, "no path");
        assert_eq!(parse_palette_item("DRF_TEXT", b"#000000"), None);
    }
}
