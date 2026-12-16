// SPDX-License-Identifier: GPL-3.0-or-later
//! FIND.EXE (ADR-0152 addendum; in Rust since ADR-0148 addendum
//! 2026-12-16): the lines of files, or of the standard input, that contain
//! a string, as OS/2's Command Reference describes it:
//!
//! ```text
//! FIND [/V] [/C] [/N] [/I] "string" [[d:][path]file ...]
//! ```
//!
//! `/V` the lines that do not contain the string, `/C` only the number of
//! such lines, `/N` each line with its number, as `[n]`, `/I` upper and
//! lower case alike. Each file named is headed by `---------- NAME`. Ends
//! with 0 when a line was found, 1 when none was, 2 for a wrong command
//! line or a file that cannot be read (Warpine's own codes).

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use core::fmt::Write;
use warpine_os2::file::{self, File, Stdout};
use warpine_os2::process;
use warpine_os2::text::{Lines, Stop};

const EXIT_FOUND: u32 = 0;
const EXIT_NOT_FOUND: u32 = 1;
const EXIT_ERROR: u32 = 2;

#[derive(Default)]
struct Options {
    invert: bool,
    count: bool,
    number: bool,
    nocase: bool,
}

/// Whether `needle` occurs in `hay`, with case or without (ASCII).
fn contains(hay: &[u8], needle: &[u8], nocase: bool) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| if nocase { w.eq_ignore_ascii_case(needle) } else { w == needle })
}

/// How many leading arguments are options: the words starting with `/`
/// before the string, read from the command line as typed, where quotes
/// still show (code review 2026-12-03: FIND "/V" took the string for the
/// option).
fn leading_options(tail: &[u8]) -> usize {
    let mut n = 0;
    let mut words = tail.split(|&b| b == b' ' || b == b'\t').filter(|w| !w.is_empty());
    while words.next().is_some_and(|w| w[0] == b'/') { n += 1; }
    n
}

/// Searches one input; how many lines matched, and whether memory ran out.
fn search(out: &mut Stdout, read: impl FnMut(&mut [u8]) -> Result<usize, u32>, name: Option<&[u8]>,
          needle: &[u8], o: &Options) -> (u32, bool) {
    let (mut number, mut matched) = (0u32, 0u32);
    if let (Some(name), false) = (name, o.count) {
        out.write(b"\r\n---------- ");
        out.write(name);
        out.write(b"\r\n");
    }
    // Typed lines get their answer at once, not at the end of the input.
    let live = name.is_none() && file::stdin_is_device();
    let mut lines = Lines::new(read);
    for line in lines.by_ref() {
        number = number.wrapping_add(1);
        if contains(&line.text, needle, o.nocase) != o.invert {
            matched = matched.wrapping_add(1);
            if !o.count {
                if o.number { let _ = write!(out, "[{number}]"); }
                out.write(&line.text);
                out.write(if line.crlf { b"\r\n" } else { b"\n" });
                if live { out.flush(); }
            }
        }
    }
    let out_of_memory = lines.stopped() == Some(Stop::OutOfMemory);
    if out_of_memory { out.write(b"FIND: not enough memory\r\n"); }
    if o.count {
        match name {
            Some(name) => {
                out.write(b"---------- ");
                out.write(name);
                let _ = write!(out, ": {matched}\r\n");
            }
            None => { let _ = write!(out, "{matched}\r\n"); }
        }
    }
    (matched, out_of_memory)
}

fn usage(out: &mut Stdout) -> u32 {
    out.write(b"usage: FIND [/V] [/C] [/N] [/I] \"string\" [file ...]\r\n");
    EXIT_ERROR
}

fn run(out: &mut Stdout) -> u32 {
    let args = process::args();
    let options = leading_options(process::command_line().1);
    let mut o = Options::default();
    let mut i = 0;
    while i < args.len() && args[i].first() == Some(&b'/') && i < options {
        if args[i].len() != 2 { return usage(out); }
        match args[i][1].to_ascii_uppercase() {
            b'V' => o.invert = true,
            b'C' => o.count = true,
            b'N' => o.number = true,
            b'I' => o.nocase = true,
            _ => return usage(out),
        }
        i += 1;
    }
    let Some(needle) = args.get(i) else { return usage(out) };
    let (mut matched, mut failed, mut out_of_memory) = (0u32, false, false);
    let files = &args[i + 1..];
    for name in files {
        match File::open(name) {
            Ok(mut f) => {
                let (m, oom) = search(out, |buf| f.read(buf), Some(name), needle, &o);
                matched = matched.wrapping_add(m);
                out_of_memory |= oom;
            }
            Err(_) => {
                out.write(b"FIND: ");
                out.write(name);
                out.write(b" cannot be read\r\n");
                failed = true;
            }
        }
    }
    if files.is_empty() {
        let (m, oom) = search(out, file::read_stdin, None, needle, &o);
        matched = m;
        out_of_memory = oom;
    }
    if failed || out_of_memory { EXIT_ERROR } else if matched > 0 { EXIT_FOUND } else { EXIT_NOT_FOUND }
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let mut out = Stdout::new();
    let code = run(&mut out);
    out.flush();
    code
}
