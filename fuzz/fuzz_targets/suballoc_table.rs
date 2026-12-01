// SPDX-License-Identifier: GPL-3.0-or-later
//! The shared suballocation table (src/loader/suballoc_table.rs): the
//! session's `suballoc` file is written by every process of the session,
//! so its text is untrusted. A table that parses must stay within its
//! bounds, encode back to itself, and take the allocator's calls.
#![no_main]

use std::collections::HashSet;

use libfuzzer_sys::fuzz_target;

/// What suballoc_table.rs takes from src/loader/constants.rs: the same
/// items, with the same values (constants.rs reaches the GUI's fonts).
#[allow(dead_code)]
mod constants {
    pub const DOSSUB_INIT: u32 = 1;
    pub const DOSSUB_GROW: u32 = 2;
    pub const DOSSUB_SPARSE_OBJ: u32 = 4;
    pub const DOSSUB_SERIALIZE: u32 = 8;
    pub const NO_ERROR: u32 = 0;
    pub const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
    pub const ERROR_INVALID_PARAMETER: u32 = 87;
    pub const ERROR_DOSSUB_SHRINK: u32 = 310;
    pub const ERROR_DOSSUB_NOMEM: u32 = 311;
    pub const ERROR_DOSSUB_OVERLAP: u32 = 312;
    pub const ERROR_DOSSUB_BADSIZE: u32 = 313;
    pub const ERROR_DOSSUB_BADFLAG: u32 = 314;
    pub const ERROR_DOSSUB_CORRUPTED: u32 = 532;
    pub const SHARED_ARENA_BASE: u32 = 0x0E00_0000;
    pub const SHARED_ARENA_SIZE: u32 = 32 * 1024 * 1024;
}

#[path = "../../src/loader/suballoc_table.rs"]
#[allow(dead_code)]
mod suballoc_table;

use constants::{SHARED_ARENA_BASE, SHARED_ARENA_SIZE};
use suballoc_table::*;

fuzz_target!(|data: &[u8]| {
    let (lo, hi) = (SHARED_ARENA_BASE, SHARED_ARENA_BASE + SHARED_ARENA_SIZE);
    let Some(mut t) = SubAllocTable::parse(data, lo, hi) else { return };
    let text = t.encode();
    assert!(text.len() <= MAX_SHARED_TABLE_BYTES);
    assert_eq!(SubAllocTable::parse(text.as_bytes(), lo, hi).as_ref(), Some(&t), "encodes back to itself");
    // The calls keep it parseable.
    let first = data.first().map_or(lo, |&b| lo + u32::from(b) * 64);
    let _ = t.alloc(first, 24);
    let _ = t.free(first, first + 64, 8);
    let _ = t.set(7, first, 0, 0, hi);
    let _ = t.unset(7, first);
    t.sweep(&HashSet::from([1, 2, 3]), |_, _| true);
    let text = t.encode();
    assert_eq!(SubAllocTable::parse(text.as_bytes(), lo, hi).as_ref(), Some(&t), "still encodes back");
});
