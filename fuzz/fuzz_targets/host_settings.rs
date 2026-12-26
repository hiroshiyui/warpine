// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine's host settings file, `settings.toml` (ADR-0204): the TOML
//! subset of manifests and the settings' schema, from any file; what
//! parses renders back to the same settings. And a session's locale.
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
#[path = "../../src/settings/locale_names.rs"]
#[allow(dead_code)]
mod locale_names;
#[path = "../../src/settings/table.rs"]
#[allow(dead_code)]
mod table;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    // A program's or a desktop client's statement of the session's locale
    // (ADR-0233): what is taken reads back alike, and is short.
    if let Some(said) = locale_names::Said::parse(text) {
        let again = said.to_string();
        assert!(again.len() <= locale_names::MAX_SAID);
        assert_eq!(locale_names::Said::parse(&again).as_ref(), Some(&said), "{again}");
    }
    if let Ok(s) = file::parse(text) {
        for (drive, d) in &s.drives {
            assert!((file::FIRST_DRIVE..26).contains(drive));
            assert!(file::is_host_dir(&d.path));
            assert!(d.label.as_deref().is_none_or(file::is_label));
        }
        // A package's overrides (ADR-0211 decision 4): every entry kept is
        // a grant word, and applying them never widens past what they name.
        for o in s.packages.values() {
            assert!(o.deny.iter().all(|d| file::parse_grant(d, true).is_ok()));
            assert!(o.allow.iter().all(|a| file::parse_grant(a, false).is_ok()));
            let mut p = manifest::Permissions { network: manifest::Network::Server, ..manifest::Permissions::default() };
            file::apply_override(&mut p, o);
            for d in o.deny.iter().filter_map(|d| file::parse_grant(d, true).ok()) {
                if let file::Grant::Files { path, write: false } = d {
                    assert!(!p.read.iter().chain(&p.write).any(|g| file::within(g, &path) || file::within(&path, g)), "a denied place is held");
                }
            }
        }
        // Only what the table keeps, with a value it takes (ADR-0225).
        for (key, value) in &s.values {
            assert!(table::by_key(key).is_some_and(|s| s.kept() && s.kind.accepts(value)));
        }
        assert_eq!(file::parse(&file::render(&s)).as_ref(), Ok(&s), "a rendering parses back alike");
    }
});
