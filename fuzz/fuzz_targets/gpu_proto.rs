// SPDX-License-Identifier: GPL-3.0-or-later
//! The graphics process's messages (ADR-0217): the batches a program's
//! process puts into the buffer they share, which a hostile one fills as it
//! likes, and the answers that come back. What decodes encodes back to
//! itself.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code)]
#[path = "../../src/gpu"]
mod gpu {
    mod wire;
    pub mod proto;
}

use gpu::proto::{self, Hello, Reply, Run};

fuzz_target!(|data: &[u8]| {
    if let Ok(calls) = proto::calls(data) {
        let mut batch = Vec::new();
        for c in &calls { c.add_to(&mut batch); }
        assert_eq!(batch, data);
    }
    if let Ok(m) = proto::decode::<Reply>(data) { assert_eq!(proto::encode(&m), data); }
    if let Ok(m) = proto::decode::<Hello>(data) { assert_eq!(proto::encode(&m), data); }
    if let Ok(m) = proto::decode::<Run>(data) { assert_eq!(proto::encode(&m), data); }
});
