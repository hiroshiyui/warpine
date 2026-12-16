// SPDX-License-Identifier: GPL-3.0-or-later
//! SORT.EXE (ADR-0152 addendum; in Rust since ADR-0148 addendum
//! 2026-12-16): the lines of the standard input in order, on the standard
//! output, as OS/2's Command Reference describes it:
//!
//! ```text
//! SORT [/R] [/+n] < input > output
//! ```
//!
//! `/R` in reverse order, `/+n` compare from column n (1 is the first).
//! Lines compare without regard to case (Warpine's choice, unverified),
//! and lines that compare equal keep their order. Ends with 0, or 2 for a
//! wrong command line or when memory runs out.

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

use alloc::vec::Vec;
use core::cmp::Ordering;
use warpine_os2::file::{self, Stdout};
use warpine_os2::process;
use warpine_os2::text::{Line, Lines, Stop};

const EXIT_OK: u32 = 0;
const EXIT_ERROR: u32 = 2;

/// The part of `line` from column `column` (0-based) on, empty for a
/// shorter line.
fn key(line: &[u8], column: usize) -> &[u8] {
    line.get(column..).unwrap_or(&[])
}

/// The SDK's `stricmp`: byte by byte, ASCII letters lower-cased.
fn compare_nocase(a: &[u8], b: &[u8]) -> Ordering {
    a.iter().map(u8::to_ascii_lowercase).cmp(b.iter().map(u8::to_ascii_lowercase))
}

fn usage(out: &mut Stdout) -> u32 {
    out.write(b"usage: SORT [/R] [/+n] < input > output\r\n");
    EXIT_ERROR
}

fn run(out: &mut Stdout) -> u32 {
    let (mut reverse, mut column) = (false, 0usize);
    for arg in process::args() {
        match arg.as_slice() {
            [b'/', r] if r.eq_ignore_ascii_case(&b'R') => reverse = true,
            [b'/', b'+', digits @ ..] if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) => {
                // As strtoul: a column past every line's end saturates.
                let n = digits.iter().fold(0usize, |n, &d| n.saturating_mul(10).saturating_add(usize::from(d - b'0')));
                if n == 0 { return usage(out); }
                column = n - 1;
            }
            _ => return usage(out),
        }
    }
    let mut lines = Lines::new(file::read_stdin);
    let mut all: Vec<Line> = Vec::new();
    for line in lines.by_ref() {
        if all.try_reserve(1).is_err() {
            out.write(b"SORT: not enough memory\r\n");
            return EXIT_ERROR;
        }
        all.push(line);
    }
    // A failed read sorts what was read, as the C version did.
    if lines.stopped() == Some(Stop::OutOfMemory) {
        out.write(b"SORT: not enough memory\r\n");
        return EXIT_ERROR;
    }
    // A stable sort: lines that compare equal keep their order, reversed
    // or not.
    all.sort_by(|a, b| {
        let c = compare_nocase(key(&a.text, column), key(&b.text, column));
        if reverse { c.reverse() } else { c }
    });
    for line in &all {
        out.write(&line.text);
        out.write(if line.crlf { b"\r\n" } else { b"\n" });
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
