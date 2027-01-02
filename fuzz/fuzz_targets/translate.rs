// SPDX-License-Identifier: GPL-3.0-or-later
//! A program's translations (ADR-0236): a `.res` file, and a resource made
//! of the program's own (its first resource) and translations (the others
//! of the file), all untrusted. The first byte picks the kind.
#![no_main]

use libfuzzer_sys::fuzz_target;

/// What res_templates.rs and translate.rs take from
/// src/loader/constants.rs, with the same values.
mod constants {
    pub const AF_SYSCOMMAND: u16 = 0x0100;
    pub const AF_HELP: u16 = 0x0200;
    pub const WC_STATIC_ATOM: u32 = 0xFFFF_0005;
    pub const MIS_TEXT: u16 = 0x0001;
    pub const MIS_BITMAP: u16 = 0x0002;
    pub const MIS_SEPARATOR: u16 = 0x0004;
    pub const MIS_BREAK: u16 = 0x0400;
    pub const MIS_BREAKSEPARATOR: u16 = 0x0800;
    pub const MIS_SUBMENU: u16 = 0x0010;
    pub const MIS_END: u16 = 0x8000;
}

#[path = "../../src/loader/res_file.rs"]
mod res_file;
#[path = "../../src/loader/res_templates.rs"]
#[allow(dead_code)]
mod res_templates;
#[path = "../../src/loader/translate.rs"]
mod translate;

/// Latin-1 in both directions, as a stand-in for a code page.
fn decode(bytes: &[u8], _cp: u32) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fuzz_target!(|data: &[u8]| {
    let Some((&kind, rest)) = data.split_first() else { return };
    let Ok(list) = res_file::parse_res(rest, "fuzz") else { return };
    let kind = [None, Some(translate::Whole::Menu), Some(translate::Whole::Dialog), Some(translate::Whole::Accelerators)][usize::from(kind % 4)];
    // Characters past "z" stand for ones the code page lacks.
    let encode = |s: &str| s.bytes().all(|b| b <= b'z').then(|| s.as_bytes().to_vec());
    let codec = translate::Codec { codepage: 850, decode: &decode, encode: &encode };
    let Some((own, theirs)) = list.split_first() else { return };
    let theirs: Vec<&[u8]> = theirs.iter().map(|r| r.data.as_slice()).collect();
    if let Some(kind) = kind {
        if let Some(i) = translate::chosen(kind, &own.data, &theirs, &codec) { assert!(i < theirs.len()); }
        return;
    }
    let Some(made) = translate::texts(&own.data, &theirs, &codec) else { return };
    for i in 0..res_templates::STRINGS_PER_BUNDLE as usize {
        let mine = res_templates::bundle_string(&own.data, i).unwrap_or(&[]);
        let text = res_templates::bundle_string(&made, i).expect("a bundle made is whole");
        assert_eq!(text.is_empty(), mine.is_empty(), "no string more and none less");
        assert!(text == mine || text.iter().all(|&b| b <= b'z'), "only what the code page writes");
    }
});
