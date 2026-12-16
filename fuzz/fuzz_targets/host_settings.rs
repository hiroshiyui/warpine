// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine's host settings file, `settings.toml` (ADR-0204): the TOML
//! subset of manifests and the settings' schema, from any file; what
//! parses renders back to the same settings.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/wap/zip.rs"]
#[allow(dead_code)]
mod zip;
#[path = "../../src/wap/manifest.rs"]
#[allow(dead_code)]
mod manifest;
#[path = "../../src/settings/file.rs"]
#[allow(dead_code)]
mod file;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(s) = file::parse(text) {
        for (drive, d) in &s.drives {
            assert!((file::FIRST_DRIVE..26).contains(drive));
            assert!(file::is_host_dir(&d.path));
            assert!(d.label.as_deref().is_none_or(file::is_label));
        }
        assert_eq!(file::parse(&file::render(&s)).as_ref(), Ok(&s), "a rendering parses back alike");
    }
});
