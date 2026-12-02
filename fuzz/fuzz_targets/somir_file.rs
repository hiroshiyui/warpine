// SPDX-License-Identifier: GPL-3.0-or-later
//! The Interface Repository file (ADR-0145): `somidl -u` reads the file
//! it updates, which anyone may have written. It is read (bounded in size
//! and TypeCode depth), and what it gives is written back and read again
//! to the same records.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/cpp.rs"]
#[allow(dead_code)]
mod cpp;
#[path = "../../src/somidl/mod.rs"]
#[allow(dead_code)]
mod somidl;

fuzz_target!(|data: &[u8]| {
    if let Ok(records) = somidl::ir::read(data) {
        let again = somidl::ir::read(&somidl::ir::write(&records)).expect("a written file reads back");
        assert_eq!(again, records);
    }
});
