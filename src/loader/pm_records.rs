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
//! - the start options a `WinStartApp` child finds in its environment.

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
/// `OPTIONS;FL,X,Y,CX,CY;TITLE` (the window position and the title may be
/// empty; the title still escaped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartText<'a> {
    pub options: u32,
    /// `swpInitial`'s fl, x, y, cx, cy, unbounded.
    pub swp: Option<[i64; 5]>,
    pub title: Option<&'a [u8]>,
}

/// The parts of start options' text; `None` when it is not well formed.
pub fn parse_start_options(bytes: &[u8]) -> Option<StartText<'_>> {
    let mut parts = bytes.splitn(3, |&b| b == b';');
    let options = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    let swp_text = std::str::from_utf8(parts.next()?).ok()?;
    let swp = if swp_text.is_empty() { None } else {
        let n: Vec<i64> = swp_text.split(',').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        Some(<[i64; 5]>::try_from(n).ok()?)
    };
    let title = parts.next().filter(|t| !t.is_empty());
    Some(StartText { options, swp, title })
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

    #[test]
    fn start_options_text_has_three_parts() {
        assert_eq!(parse_start_options(b"5;1,2,3,4,5;Tit;le"),
                   Some(StartText { options: 5, swp: Some([1, 2, 3, 4, 5]), title: Some(b"Tit;le") }));
        assert_eq!(parse_start_options(b"0;;"), Some(StartText { options: 0, swp: None, title: None }));
        for bad in [&b"x;;"[..], b"1;2,3;", b"1", b"1;1,2,3,4,5,6;", b"-1;;", b"1;1,2,3,4,x;"] {
            assert_eq!(parse_start_options(bad), None, "{bad:?}");
        }
    }
}
