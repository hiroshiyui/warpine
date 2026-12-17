// SPDX-License-Identifier: GPL-3.0-or-later
//! PM's stored records and the structures programs give PM calls
//! (src/loader/pm_records.rs): window positions and the user-profile path
//! come from profiles and session tables a program can write, font values
//! from presentation parameters it sets, start options from the
//! environment a parent gives; `DRAGIMAGE`, `FONTDLG`, `FILEDLG`, slider and
//! value-set control data and `WinSetSysColors`' table from its memory
//! (round five, P5). A window position that parses writes back to the same
//! bytes; what the others accept stays within their bounds. Session-restore
//! records (src/loader/session_record.rs, ADR-0199) come from the user
//! profile, which any program outside a package can write.
#![no_main]

use libfuzzer_sys::fuzz_target;

/// What the decoders take from src/loader/constants.rs: the same items,
/// with the same values. pm_records is included at the root, so its
/// submodules' `super::super::constants` is this module.
mod constants {
    pub const SLDCDATA_SCALE1_INCREMENTS: usize = 4;
    pub const SLDCDATA_SCALE1_SPACING: usize = 6;
    pub const SLDCDATA_SCALE2_INCREMENTS: usize = 8;
    pub const SLDCDATA_SCALE2_SPACING: usize = 10;
    pub const VSCDATA_ROW_COUNT: usize = 4;
    pub const VSCDATA_COLUMN_COUNT: usize = 6;
    pub const LCOL_RESET: u32 = 0x0001;
    pub const LCOL_PURECOLOR: u32 = 0x0004;
    pub const LCOLF_INDRGB: u32 = 1;
    pub const LCOLF_CONSECRGB: u32 = 2;
    pub const PMERR_PARAMETER_OUT_OF_RANGE: u32 = 0x1003;
    pub const PMERR_INVALID_FLAG: u32 = 0x1019;
    pub const SYSCLR_SHADOWHILITEBGND: i32 = -50;
    pub const SYSCLR_HELPHILITE: i32 = -10;
}

#[path = "../../src/loader/pm_records.rs"]
#[allow(dead_code)]
mod pm_records;

#[path = "../../src/loader/session_record.rs"]
#[allow(dead_code)]
mod session_record;

use pm_records::*;

/// The stored records, each given the whole input.
fn stored(data: &[u8]) {
    if let Some(fields) = parse_window_pos(data) {
        assert_eq!(encode_window_pos(&fields), data, "round trip");
    }
    if let Some(path) = parse_profile_path(data) {
        assert!(path.len() <= MAX_PROFILE_PATH && path.as_bytes()[1..3] == *b":\\", "{path:?}");
        assert!(!path.chars().any(char::is_control));
    }
    if let Some((points, face)) = parse_font_points_face(data) {
        assert!((1..=MAX_FONT_POINTS).contains(&points), "{points}");
        assert!(!face.is_empty() && face.trim() == face && !face.contains('\0'), "{face:?}");
    }
    let _ = font_emphasis(data);
    // A user's kept background choices (ADR-0208): only allowed attributes
    // within their lengths, each once, and the record writes back alike.
    if let Some(params) = parse_presparam_record(data) {
        assert!(params.iter().all(|(id, v)| RECORD_ATTRIBUTES.iter().any(|(i, max)| i == id && !v.is_empty() && v.len() <= *max)));
        assert_eq!(parse_presparam_record(&encode_presparam_record(&params)).map(|p| p.len()), Some(params.len()));
    }
    for format in [DRF_WRPCOLOR, DRF_WRPWALLPAPER] {
        if let Some(PaletteItem::Wallpaper { mode, scale, path }) = parse_palette_item(format, data) {
            assert!(mode <= 3 && (1..=16).contains(&scale) && !path.is_empty() && path.len() <= MAX_PALETTE_PATH);
        }
    }
    if let Some(t) = parse_start_options(data) {
        assert!(t.title.is_none_or(|t| !t.is_empty()));
        assert!(t.icon.is_none_or(|i| !i.is_empty() && i.len() <= MAX_START_ICON));
    }
    // A session-restore record (ADR-0199): what decodes is a program on a
    // drive, outside the Shell's folder, and encodes back to a record that
    // decodes the same.
    if let Some(e) = session_record::decode(data) {
        assert!(session_record::allowed_program(&e.program), "{:?}", e.program);
        assert!(e.params.len() <= session_record::MAX_PARAMS && e.state <= 2 && e.cx >= 0 && e.cy >= 0);
        let again = session_record::encode(&e).expect("a decoded record encodes");
        assert_eq!(session_record::decode(&again), Some(e));
    }
}

/// A little-endian word of `data` at `at`, 0 past its end.
fn word(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fuzz_target!(|data: &[u8]| {
    stored(data);
    // The structures from a program's memory: a selector byte, then the
    // record's bytes.
    let Some((&which, rest)) = data.split_first() else { return };
    match which % 6 {
        0 => {
            if let Some(r) = dragimage::parse_drag_image(rest) {
                assert!(rest.len() >= dragimage::DRAGIMAGE_SIZE as usize);
                let _ = r.cptl;
            }
            let pts = dragimage::parse_pointls(rest);
            assert_eq!(pts.len(), rest.len() / 8);
        }
        1 => {
            if let Some(f) = fontdlg::parse_fontdlg(rest) {
                assert!(f.fa_facename.len() <= fontdlg::FACESIZE && !f.fa_facename.contains(&0));
            }
        }
        2 => {
            if let Some(f) = filedlg::parse_filedlg(rest) {
                assert!(f.full_file.len() <= filedlg::CCHMAXPATH && !f.full_file.contains(&0));
            }
        }
        3 => {
            for (increments, _) in controls::parse_sldcdata_scales(rest) {
                assert!(increments <= controls::MAX_SLIDER_INCREMENTS);
            }
        }
        4 => {
            let (rows, cols) = controls::parse_vscdata(rest);
            assert!(rows >= 1 && cols >= 1 && rows as usize * cols as usize <= controls::MAX_VALUESET_ITEMS);
        }
        _ => {
            // Options, format, start and count from the first words; the
            // table after them.
            let (options, format, start, count) = (word(rest, 0), word(rest, 4), word(rest, 8) as i32, word(rest, 12));
            let table = rest.get(16..).unwrap_or(&[]);
            if let Ok(pairs) = syscolors::parse_sys_colors(options, format, start, count, table) {
                assert!(pairs.len() <= syscolors::MAX_SYS_COLOR_DATA as usize);
                assert!(pairs.iter().all(|&(clr, _)| syscolors::sys_color_slot(clr).is_some()));
            }
        }
    }
});
