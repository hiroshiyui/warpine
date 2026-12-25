// SPDX-License-Identifier: GPL-3.0-or-later
//! The graphics process's messages (ADR-0217): the batches a program's
//! process puts into the buffer they share, which a hostile one fills as it
//! likes. Each call's arguments are rebuilt for the driver: whatever comes,
//! every pointer in them is null or into memory made for them, and what
//! goes back is as long as it says.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code)]
#[path = "../../src/gpu"]
mod gpu {
    pub mod changes;
    pub mod layout;
    pub mod memory;
    pub mod proto;
    #[allow(deprecated)]
    pub mod tables;
}

use gpu::{changes, layout, memory, proto, tables};

fuzz_target!(|data: &[u8]| {
    if let Some(m) = proto::Hello::decode(data) { assert_eq!(m.encode(), data); }
    if let Some(m) = proto::Answer::decode(data) { assert_eq!(m.encode(), data); }
    let _ = proto::run_length(data);
    // What changed in mapped memory, and what comes back of it.
    if let Some(runs) = changes::read(data) { assert!(runs.iter().map(|r| r.1.len()).sum::<usize>() <= data.len()); }
    if let Some(parts) = memory::parts(data) { assert_eq!(parts.1.iter().map(|p| p.1.len() + 12).sum::<usize>() + 8, data.len()); }
    let Some(calls) = proto::calls(data) else { return };
    for (ordinal, arguments) in calls {
        let Some(call) = tables::CALLS.iter().find(|c| c.ordinal == ordinal) else { continue };
        // Handles below 64 are the client's.
        let Some(r) = layout::rebuild(call, arguments, &|_, h| (h < 64).then(|| h + 1000)) else { continue };
        assert_eq!(r.args.len(), call.params.len());
        let back = layout::answer(call, &r, &mut |_, raw| raw);
        // The program's side takes it, whatever room it gave.
        let memory = layout::Buffer::new(64);
        let mut rest = &back[..];
        while !rest.is_empty() {
            let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
            rest = &rest[4 + n..];
        }
        let _ = layout::scatter(&layout::Outputs::default(), &back, &memory);
    }
});
