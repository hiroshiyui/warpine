// SPDX-License-Identifier: GPL-3.0-or-later
//! A PO file of translations (ADR-0237), which `os2rc` reads: any text is
//! read or refused, and what is read can be compared with its English text.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/po.rs"]
mod po;

fuzz_target!(|file: &str| {
    let Ok(entries) = po::parse(file) else { return };
    let lines = file.lines().count();
    for e in &entries {
        assert!(!e.english.is_empty() && !e.text.is_empty() && (1..=lines).contains(&e.line));
        let _ = po::faults(&e.english, &e.text);
        assert!(po::faults(&e.text, &e.text).is_empty(), "a text has all that itself has");
    }
});
