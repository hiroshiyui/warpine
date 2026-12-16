// SPDX-License-Identifier: GPL-3.0-or-later
//! A host font file's table directory and names (ADR-0205,
//! `src/gui/sfnt_names.rs`), from any file: its faces' names are short
//! printable ASCII, a collection gives at most its bound of faces, and a
//! file read again gives the same faces.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/gui/sfnt_names.rs"]
mod sfnt_names;

fn reader(data: &[u8]) -> impl FnMut(u64, usize) -> Vec<u8> + '_ {
    move |at, len| {
        let start = usize::try_from(at).unwrap_or(usize::MAX).min(data.len());
        data[start..start.saturating_add(len).min(data.len())].to_vec()
    }
}

fuzz_target!(|data: &[u8]| {
    let faces = sfnt_names::faces(&mut reader(data));
    assert!(faces.len() as u32 <= sfnt_names::MAX_COLLECTION);
    for f in &faces {
        assert!(!f.family.is_empty() && f.family.len() <= sfnt_names::MAX_FAMILY);
        assert!(f.family.bytes().all(|b| (0x20..0x7F).contains(&b)));
        assert!(f.index < sfnt_names::MAX_COLLECTION);
    }
    // Read again, the same faces: nothing depends on state of the reader.
    assert_eq!(sfnt_names::faces(&mut reader(data)), faces);
});
