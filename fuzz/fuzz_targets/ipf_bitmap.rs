// SPDX-License-Identifier: GPL-3.0-or-later
//! The bitmaps of INF / HLP help files (src/loader/ipf_bitmap.rs, `:artwork.`):
//! reading one at the start of the data (a whole help file is tried at its
//! header's image offset too) never panics or reads past the data; a
//! bitmap read is within its bound and has every pel; LZW never writes
//! more than it is asked for.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/ipf_bitmap.rs"]
#[allow(dead_code)]
mod ipf_bitmap;

fuzz_target!(|data: &[u8]| {
    let mut at = vec![0usize];
    if data.len() >= 82 && data.starts_with(b"HSP") {
        at.push(u32::from_le_bytes(data[78..82].try_into().unwrap()) as usize);
    }
    for at in at {
        if let Ok(b) = ipf_bitmap::read_bitmap(data, at) {
            assert!(b.width >= 1 && b.width <= ipf_bitmap::MAX_SIDE && b.height >= 1 && b.height <= ipf_bitmap::MAX_SIDE);
            assert_eq!(b.rgb.len(), b.width as usize * b.height as usize);
            assert!(b.rgb.iter().all(|&p| p <= 0x00FF_FFFF));
        }
    }
    let mut out = vec![7u8; 3];
    let want = data.first().map_or(0, |&b| b as usize * 64);
    let _ = ipf_bitmap::lzw_expand(data.get(1..).unwrap_or(&[]), want, &mut out);
    assert!(out.len() <= 3 + want);
});
