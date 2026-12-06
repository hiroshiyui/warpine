// SPDX-License-Identifier: GPL-3.0-or-later
//! The system message bus (ADR-0166): what a client sends the broker, and
//! the broker a client, from any process of the session, and what the
//! broker and the session's launcher say on their pair. Every packet
//! that decodes encodes back to itself; every argument body is checked
//! against its signature without a panic, however deep or long.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code)]
#[path = "../../src/bus"]
mod bus {
    pub mod types;
    pub mod proto;
}

use bus::proto::{ClientMsg, LaunchMsg, ServerMsg};

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = ClientMsg::decode(data) {
        assert_eq!(ClientMsg::decode(&m.encode()).as_ref(), Ok(&m));
        if let ClientMsg::Call { args, .. } | ClientMsg::Emit { args, .. } | ClientMsg::Reply { args, .. } = &m {
            let _ = args.well_formed();
        }
    }
    if let Ok(m) = ServerMsg::decode(data) {
        assert_eq!(ServerMsg::decode(&m.encode()).as_ref(), Ok(&m));
    }
    // The broker and the launcher's own messages (ADR-0167 step 2).
    if let Ok(m) = LaunchMsg::decode(data) {
        assert_eq!(LaunchMsg::decode(&m.encode()).as_ref(), Ok(&m));
    }
    // The bytes as a signature, and the rest as a body of its type.
    let split = data.first().map_or(0, |&b| usize::from(b)).min(data.len());
    if let Some(t) = bus::types::decode_type(&data[..split]) {
        let _ = bus::types::check(&t, &data[split..]);
    }
});
