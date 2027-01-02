// SPDX-License-Identifier: GPL-3.0-or-later
//! The package starter's requests (ADR-0200): packets from a confined
//! Warpine process, read by the unconfined helper. The input is split into
//! packets at each 0xFF byte; a packet's first bit of its first byte (after
//! the split) says whether it carried a descriptor.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/package_starter/request.rs"]
#[allow(dead_code)]
mod request;

const ALLOWED: &[&str] = &["WARPINE_PID", "WARPINE_OS2ARGS"];

fuzz_target!(|data: &[u8]| {
    let mut reader = request::Reader::new(ALLOWED);
    for chunk in data.split(|&b| b == 0xFF) {
        let Some((&flags, packet)) = chunk.split_first() else { continue };
        match reader.push(packet, flags & 1 != 0) {
            Ok(request::Step::Done(req)) => {
                // What was taken holds to the limits.
                assert!(request::is_package_path(&req.args[0]));
                assert!(req.args.len() <= request::MAX_ARGS && req.vars.len() <= request::MAX_VARS);
                assert!(req.fds.iter().all(|&t| t < request::MAX_TARGET_FD));
                assert!(req.vars.iter().all(|(n, _)| ALLOWED.contains(&n.as_str())));
                return;
            }
            Ok(request::Step::More(_)) => {}
            Err(_) => return,
        }
        if let Some(id) = request::input_engine(packet) { assert!(id.len() <= 64 && !id.contains('/') && !id.starts_with('-')); }
        if let Some(vars) = request::block(packet, ALLOWED) { assert!(vars.len() <= ALLOWED.len() && vars.iter().all(|(_, v)| !v.contains(&0))); }
        let _ = request::answer(packet);
        let _ = request::signal(packet);
    }
});
