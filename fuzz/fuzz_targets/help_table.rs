// SPDX-License-Identifier: GPL-3.0-or-later
//! Help tables (ADR-0143 addendum): a program's `HELPTABLE` /
//! `HELPSUBTABLE`, in its memory or as resources. Both parsers take any
//! bytes; their lists are bounded, and a subtable's length found word by
//! word stays within the data it was read from.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/help_table.rs"]
#[allow(dead_code)]
mod help_table;

fuzz_target!(|data: &[u8]| {
    let items = help_table::parse_table(data);
    assert!(items.len() <= help_table::MAX_HELP_ENTRIES);
    if let Ok(pairs) = help_table::parse_subtable(data) {
        assert!(pairs.iter().all(|&(field, _)| field != 0));
    }
    let word = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    if let Some(size) = word(0) {
        assert!(help_table::subtable_len(size, &word) <= help_table::MAX_SUBTABLE_BYTES);
    }
});
