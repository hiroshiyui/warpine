// SPDX-License-Identifier: GPL-3.0-or-later
//! MORE.EXE (ADR-0152 addendum; in Rust since ADR-0148 addendum
//! 2026-12-16): the standard input one screen at a time, as OS/2's Command
//! Reference describes it:
//!
//! ```text
//! MORE < file          command | MORE
//! ```
//!
//! After each screenful it shows `--More--` and waits for a key; any key
//! shows the next screenful. Lines longer than the screen is wide take as
//! many rows as they need. When the output is not the screen (redirected
//! to a file or a pipe) the text passes through without pauses (Warpine's
//! choice, unverified). Ends with 0, or 2 for a wrong command line.

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use warpine_os2::file::{self, Stdout};
use warpine_os2::text::{Lines, Stop};
use warpine_os2::{kbd, process, vio};

const EXIT_OK: u32 = 0;
const EXIT_ERROR: u32 = 2;
const DEFAULT_ROWS: usize = 25;
const DEFAULT_COLUMNS: usize = 80;
const MORE_PROMPT: &[u8] = b"--More--";

/// Shows the prompt, waits for a key and clears the prompt's row.
fn pause_for_key(out: &mut Stdout) {
    out.write(MORE_PROMPT);
    out.flush();
    kbd::getchar();
    out.write(b"\r        \r");
}

fn run(out: &mut Stdout) -> u32 {
    if !process::args().is_empty() {
        out.write(b"usage: MORE < file, or: command | MORE\r\n");
        return EXIT_ERROR;
    }
    let screen = file::stdout_is_screen();
    let (mut rows, mut columns) = (DEFAULT_ROWS, DEFAULT_COLUMNS);
    if screen && let Ok((r, c)) = vio::mode() && r > 1 && c > 0 {
        (rows, columns) = (usize::from(r), usize::from(c));
    }
    let mut used = 0usize;
    let mut lines = Lines::new(file::read_stdin);
    for line in lines.by_ref() {
        if screen {
            let need = line.text.len().div_ceil(columns).max(1);
            // One row stays for the prompt.
            if used > 0 && used + need > rows - 1 {
                pause_for_key(out);
                used = 0;
            }
            used += need;
        }
        out.write(&line.text);
        out.write(if line.crlf { b"\r\n" } else { b"\n" });
    }
    if lines.stopped() == Some(Stop::OutOfMemory) {
        out.write(b"MORE: not enough memory\r\n");
        return EXIT_ERROR;
    }
    EXIT_OK
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let mut out = Stdout::new();
    let code = run(&mut out);
    out.flush();
    code
}
