// SPDX-License-Identifier: GPL-3.0-or-later
//! PM's stored records (src/loader/pm_records.rs): window positions and
//! the user-profile path come from profiles and session tables a program
//! can write, font values from presentation parameters it sets, start
//! options from the environment a parent gives. A window position that
//! parses writes back to the same bytes; what the others accept stays
//! within their bounds.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/pm_records.rs"]
#[allow(dead_code)]
mod pm_records;

use pm_records::*;

fuzz_target!(|data: &[u8]| {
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
    if let Some(t) = parse_start_options(data) {
        assert!(t.title.is_none_or(|t| !t.is_empty()));
    }
});
