// SPDX-License-Identifier: GPL-3.0-or-later
//! Job properties (src/loader/print_forms.rs, ADR-0238): a `DRIVDATA` is
//! what the program passes, perhaps kept in a file of its own. What is read
//! as job properties is written back as the same ones, its page within
//! what a surface holds.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/print_forms.rs"]
#[allow(dead_code)]
mod print_forms;

/// `gui::surface::MAX_SURFACE_DIM`.
const MAX_SURFACE_DIM: u32 = 8192;

fuzz_target!(|data: &[u8]| {
    use print_forms::{given, Given};
    if let Given::Props(props) = given(data) {
        assert_eq!(given(&props.to_bytes()), Given::Props(props), "job properties round-trip");
        let (cx, cy) = props.pels();
        assert!((1..=MAX_SURFACE_DIM).contains(&cx) && (1..=MAX_SURFACE_DIM).contains(&cy));
    }
    let _ = print_forms::is_driver(&String::from_utf8_lossy(data));
});
