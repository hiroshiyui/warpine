// SPDX-License-Identifier: GPL-3.0-or-later
//! The C preprocessor `os2rc` and `somidl` share (ADR-0099, 0122): a
//! source from anywhere a program's sources come from, preprocessed in
//! memory, reading no file. Run with a large `-max_len` (fuzz/run.sh does)
//! so runs of casts and doubling macros fit (code review 2026-12-06).
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/cpp.rs"]
#[allow(dead_code)]
mod cpp;

fuzz_target!(|data: &[u8]| {
    let mut pre = cpp::Preprocessor::new(Vec::new(), &[]);
    pre.reads_files = false;
    let _ = pre.run_text(data, std::path::Path::new("fuzz.h"), true, None);
    assert!(pre.out.len() <= cpp::MAX_OUTPUT_TOKENS);
});
