// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine Application Packages (ADR-0165): the ZIP subset a `.WAP` is,
//! from any download. Every entry of a package that parses is read
//! (inflated within its declared size, its CRC checked); a package that
//! reads whole writes back to one that reads to the same entries.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/wap/zip.rs"]
#[allow(dead_code)]
mod zip;

fuzz_target!(|data: &[u8]| {
    let Ok(a) = zip::Archive::parse(data) else { return };
    let mut files = Vec::new();
    for e in a.entries() {
        match a.read(e) {
            Ok(contents) => files.push((e.name.clone(), contents)),
            Err(_) => return,
        }
    }
    let Ok(bytes) = zip::write(&files) else { return };
    let b = zip::Archive::parse(&bytes).expect("a written package parses");
    assert_eq!(b.entries().len(), files.len());
    for (e, (name, contents)) in b.entries().iter().zip(&files) {
        assert_eq!(&e.name, name);
        assert_eq!(&b.read(e).expect("a written entry reads"), contents);
    }
});
