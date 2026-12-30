// SPDX-License-Identifier: GPL-3.0-or-later
//! A bitmap on the clipboard (ADR-0249): bytes another program put there.
//! What is read is exactly the input and encodes to it again.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/clip_picture.rs"]
mod clip_picture;

use clip_picture::{decode, encode};

fuzz_target!(|data: &[u8]| {
    let Some((h, rows)) = decode(data) else { return };
    let rows: Vec<Vec<u32>> = rows.collect();
    assert_eq!(rows.len(), h.cy as usize);
    assert!(rows.iter().all(|r| r.len() == h.cx as usize));
    assert_eq!(encode(h, rows.into_iter()), data);
});
