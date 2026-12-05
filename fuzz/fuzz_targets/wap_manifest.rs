// SPDX-License-Identifier: GPL-3.0-or-later
//! A Warpine Application Package's manifest, `WAP.TOML` (ADR-0165): the
//! strict TOML subset and its schema, from any package.
#![no_main]

use libfuzzer_sys::fuzz_target;

// manifest.rs checks paths with `super::zip`.
#[path = "../../src/wap/zip.rs"]
#[allow(dead_code)]
mod zip;
#[path = "../../src/wap/manifest.rs"]
#[allow(dead_code)]
mod manifest;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let _ = manifest::parse_document(text);
    if let Ok(m) = manifest::parse(text) {
        // What parsed passes its own checks again.
        assert!(manifest::check_id(&m.id).is_ok());
        assert!(manifest::check_package_path(&m.program).is_ok());
    }
});
