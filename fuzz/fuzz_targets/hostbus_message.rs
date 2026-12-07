// SPDX-License-Identifier: GPL-3.0-or-later
//! The host's session bus (ADR-0171): messages as the host's D-Bus sends
//! them to Warpine's client, read without a panic in either byte order,
//! within the reader's limits; a header's length never exceeds them, and
//! signatures are checked however deep.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code)]
#[path = "../../src/hostbus/message.rs"]
mod message;

fuzz_target!(|data: &[u8]| {
    if data.len() >= message::FIXED_HEADER + 4 {
        if let Ok(n) = message::message_length(data) {
            assert!(n <= message::MAX_MESSAGE);
        }
    }
    if let Ok(m) = message::decode(data) {
        assert!(m.serial != 0 && (message::METHOD_CALL..=message::SIGNAL).contains(&m.kind));
    }
    let _ = message::check_signature(data);
});
