// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine Application Packages (ADR-0165): the modules an LX or NE file
//! in a package imports, read by `wap build` and `wap verify` from a
//! package's untrusted files (code review 2026-12-06: no target yet).
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/wap/imports.rs"]
#[allow(dead_code)]
mod imports;

fuzz_target!(|data: &[u8]| {
    let is_exe = imports::is_executable(data);
    if imports::imported_modules(data).is_some() {
        assert!(is_exe, "only an executable has imports");
    }
});
