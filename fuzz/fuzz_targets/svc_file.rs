// SPDX-License-Identifier: GPL-3.0-or-later
//! A service file, `C:\WARPINE\SERVICES\<NAME>.SVC` (ADR-0186): the TOML
//! subset of manifests and the service's keys, from any file on drive C;
//! and CONFIG.SYS's `RUN=` lines as services.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/wap/zip.rs"]
#[allow(dead_code)]
mod zip;
#[path = "../../src/wap/manifest.rs"]
#[allow(dead_code)]
mod manifest;
#[path = "../../src/services/svc.rs"]
#[allow(dead_code)]
mod svc;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(s) = svc::parse("FUZZ", text) {
        // What parsed passes its own checks again.
        assert!(svc::is_program_path(&s.program));
        assert!(s.after.iter().all(|a| svc::is_service_name(a)));
        assert!((1..=svc::MAX_RESTART_LIMIT).contains(&s.restart_limit));
    }
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    for s in svc::run_services(&lines) {
        assert!(svc::is_program_path(&s.program));
    }
});
