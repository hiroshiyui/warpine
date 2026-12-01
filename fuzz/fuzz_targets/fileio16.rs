// SPDX-License-Identifier: GPL-3.0-or-later
//! The command list of OS/2 1.x's DosFileIO (src/loader/fileio16.rs): a
//! 16-bit program's bytes. Parsing never panics, an error names an offset
//! inside the list, and every field written back lies inside it.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/fileio16.rs"]
#[allow(dead_code)]
mod fileio16;

use fileio16::*;

fuzz_target!(|data: &[u8]| {
    match parse_file_io(data) {
        Ok(cmds) => {
            assert!(cmds.len() <= MAX_COMMANDS);
            for (at, c) in &cmds {
                assert!(*at < data.len());
                match c {
                    FileIoCmd::Seek { new_position_at: w, .. } => assert!(w + 4 <= data.len()),
                    FileIoCmd::Read { actual_at: w, .. } | FileIoCmd::Write { actual_at: w, .. } => assert!(w + 2 <= data.len()),
                    FileIoCmd::Lock { ranges, .. } => assert!(ranges.len() <= MAX_RECORDS),
                    FileIoCmd::Unlock { ranges } => assert!(ranges.len() <= MAX_RECORDS),
                }
            }
        }
        Err(at) => assert!(at < data.len().max(1)),
    }
});
