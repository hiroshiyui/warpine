// SPDX-License-Identifier: GPL-3.0-or-later
//! What the desktop server and its process keeper say to each other
//! (src/keeper/proto.rs, ADR-0231). The keeper is in no sandbox, and the
//! server that asks it draws what every program sends. What parses must
//! encode back to the same bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;

mod loader {
    pub mod session_threads {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Identity { pub pid: u32, pub start: u64 }
    }
}

#[path = "../../src/keeper/proto.rs"]
#[allow(dead_code)]
mod proto;

use proto::*;

fuzz_target!(|data: &[u8]| {
    if let Ok(r) = Request::decode(data) { assert_eq!(r.encode(), data); }
    if let Ok(r) = Reply::decode(data) {
        assert!(r.rows.len() <= ROWS_TO_A_PACKET && r.rows.iter().all(|r| r.name.len() <= MAX_NAME && r.package.len() <= MAX_NAME));
        assert_eq!(r.encode(), data);
    }
});
