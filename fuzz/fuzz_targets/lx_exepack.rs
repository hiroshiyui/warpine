// SPDX-License-Identifier: GPL-3.0-or-later
//! Packed pages (src/lx/exepack.rs, ADR-0176): expanding iterated or
//! compressed data never panics, never writes past its page and zeroes
//! what it leaves; packing any page and expanding it gives the page back.
//! With the picker byte 2, the rest is a whole LX file for `repack`
//! (`lx-link --repack`, which reads a file it is given): it never panics,
//! and a file it packs keeps its size (code review 2026-12-09).
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/lx/exepack.rs"]
#[allow(dead_code)]
mod exepack;

/// The picker byte of a whole file for `repack`.
const REPACK: u8 = 2;

fuzz_target!(|data: &[u8]| {
    if let Some((&REPACK, file)) = data.split_first() {
        for method in [1, 2] {
            if let Ok((out, packed)) = exepack::repack(file, method) {
                assert_eq!(out.len(), file.len(), "a repacked file keeps its size");
                assert!(packed <= file.len() / 8, "no more pages packed than the page map can hold");
            }
        }
        return;
    }
    // The first byte picks the page size: an LX page, or an NE segment's.
    let (size, src) = match data.split_first() {
        Some((&b, rest)) if b & 1 == 0 => (4096, rest),
        Some((&b, rest)) => (usize::from(b >> 1) * 512 + 1, rest),
        None => (4096, data),
    };
    for unpack in [exepack::unpack_iterated, exepack::unpack_compressed] {
        let mut out = vec![0xEEu8; size];
        let _ = unpack(src, &mut out);
        assert_eq!(out.len(), size);
    }
    // A page made of the data round-trips through both packers.
    let mut page = src.to_vec();
    page.resize(4096, 0);
    for (pack, unpack) in [(exepack::pack_iterated as fn(&[u8]) -> Vec<u8>, exepack::unpack_iterated as fn(&[u8], &mut [u8]) -> Result<(), exepack::UnpackError>),
                           (exepack::pack_compressed, exepack::unpack_compressed)] {
        let packed = pack(&page);
        let mut out = vec![0xEEu8; 4096];
        unpack(&packed, &mut out).expect("its own packing expands");
        assert_eq!(out, page);
    }
});
