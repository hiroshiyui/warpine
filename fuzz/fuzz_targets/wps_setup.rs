// SPDX-License-Identifier: GPL-3.0-or-later
//! Workplace Shell setup strings (src/loader/wps_setup.rs, ADR-0130): a
//! program's WinCreateObject / WinSetObjectData strings, scanned for keys,
//! escaped and queued. The first byte splits the input into a key and a
//! setup string. Scanning never panics; an escaped value that does not end
//! in '^' scans back to itself and lets the next queued item be found (a
//! value ending in '^' cannot be followed by an item: '^;' is an escaped
//! semicolon); a title, whose trailing carets are dropped, always can.
//! The rest is also read as an object's record (its saved values).
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/wps_setup.rs"]
#[allow(dead_code)]
mod wps_setup;

fuzz_target!(|data: &[u8]| {
    let Some((&split, rest)) = data.split_first() else { return };
    let (key, text) = rest.split_at((split as usize).min(rest.len()));
    // A double-byte codepage's text half of the time.
    let is_lead = |b: u8| split & 1 != 0 && matches!(b, 0x81..=0x9F | 0xE0..=0xFC);
    let _ = wps_setup::scan(text, key, &is_lead);
    let whole = wps_setup::whole_characters(text, &is_lead);
    let text = whole.as_slice();
    // An escaped value scans back, under a key it cannot contain, and the
    // next queued item is still found after it.
    if !text.ends_with(b"^") {
        let mut setup = b"K=".to_vec();
        setup.extend(wps_setup::escape(text, &is_lead));
        assert_eq!(wps_setup::scan(&setup, b"K", &is_lead).as_deref(), Some(text), "an escaped value scans back");
        let queued = wps_setup::append(&setup, b"Z=1", &is_lead);
        assert_eq!(wps_setup::scan(&queued, b"Z", &is_lead).as_deref(), Some(&b"1"[..]), "the next item is found");
        // A key queued again: the later value wins.
        let again = wps_setup::append(&queued, b"K=later", &is_lead);
        assert_eq!(wps_setup::scan(&again, b"K", &is_lead).as_deref(), Some(&b"later"[..]), "the last occurrence wins");
    }
    // A title is always followed safely.
    let mut title = b"TITLE=".to_vec();
    title.extend(wps_setup::title_value(text, &is_lead));
    assert_eq!(wps_setup::scan(&wps_setup::append(&title, b"Z=1", &is_lead), b"Z", &is_lead).as_deref(), Some(&b"1"[..]), "a title is followed");
    let _ = wps_setup::new_record(key);
    // A record read as libwps reads it (round nine K5): the values found
    // lie within it, and a program's fields come from it and the queue.
    if let Some((class, values)) = wps_setup::record_values(rest) {
        assert!(class.len() <= wps_setup::MAX_CLASS_NAME);
        assert!(values.iter().map(|v| v.data.len()).sum::<usize>() <= rest.len());
        let _ = wps_setup::program_fields(rest, key, &is_lead);
    }
});
