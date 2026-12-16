// SPDX-License-Identifier: GPL-3.0-or-later
//! A host font's face (ADR-0205, `src/gui/face.rs`), from any file: a face
//! taken has a height near its em, and its glyphs give finite or empty
//! bounds and advances at the sizes Warpine draws; those within the
//! largest glyph bitmap are filled without a panic (full review
//! 2026-12-17: a face of no height blew a glyph up past all memory).
#![no_main]
#![allow(dead_code)]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/gui/face.rs"]
mod face;

/// `font.rs`'s `MAX_GLYPH_BITMAP`.
const MAX_GLYPH_BITMAP: f32 = 1024.0;

fuzz_target!(|data: &[u8]| {
    // SAFETY: the face is dropped before `data` goes; nothing keeps it.
    let data: &'static [u8] = unsafe { std::slice::from_raw_parts(data.as_ptr(), data.len()) };
    let Some(f) = face::Face::from_index(data, 0) else { return };
    let (em, height) = (f.units_per_em().unwrap_or(0.0), f.height_unscaled());
    assert!(em > 0.0 && height > 0.0 && height <= em * 16.0 && em <= height * 16.0, "{em} {height}");
    for ch in ['A', 'g', '\u{e9}', '\u{65e5}'] {
        let id = f.glyph_id(ch);
        for px in [8.0, 96.0] {
            let _ = f.h_advance(id, px);
            let Some(o) = f.outlined(id, px, face::point(0.25, 0.0)) else { continue };
            let b = o.px_bounds();
            if !(b.width() <= MAX_GLYPH_BITMAP && b.height() <= MAX_GLYPH_BITMAP) { continue; }
            let (w, h) = (b.width() as usize, b.height() as usize);
            o.draw(|x, y, _| assert!((x as usize) < w.max(1) && (y as usize) < h.max(1)));
        }
    }
});
