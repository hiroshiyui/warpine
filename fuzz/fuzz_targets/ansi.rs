// SPDX-License-Identifier: GPL-3.0-or-later
//! The ANSI escape-sequence parser (src/loader/ansi.rs): a program's
//! console output, so untrusted. Every sequence stays within its bounds,
//! and a keyboard reassignment (`ESC[…p`) yields a key and a bounded string.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/ansi.rs"]
#[allow(dead_code)]
mod ansi;

use ansi::*;

fuzz_target!(|data: &[u8]| {
    let mut parser = AnsiParser::new();
    for &b in data {
        if let Feed::Sequence(csi) = parser.feed(b) {
            assert!(csi.params.len() <= MAX_PARAMS);
            assert_eq!(csi.items.len(), csi.params.len());
            if let Some((_, string)) = key_assignment(&csi.items) {
                assert!(string.len() <= MAX_SEQUENCE_LEN);
            }
        }
    }
});
