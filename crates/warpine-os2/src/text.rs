// SPDX-License-Identifier: GPL-3.0-or-later
//! Text a program reads (ADR-0148 addendum 2026-12-16): lines of any
//! length from a file or the standard input, and a command line's
//! arguments. Pure code, no system call: the host's tests include this
//! file by `#[path]` (`tests/guest_text.rs`).

use alloc::vec::Vec;

/// The ASCII end-of-file mark OS/2 text files may end with: the input ends
/// there for good.
pub const CTRL_Z: u8 = 0x1A;
/// How much is read at a time.
const CHUNK: usize = 4096;

/// One line, without its line end.
#[derive(Debug, PartialEq, Eq)]
pub struct Line {
    pub text: Vec<u8>,
    /// It ended in `\r\n` (else in `\n`, or at the end of the input).
    pub crlf: bool,
}

/// Why the lines stopped before the input's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Memory ran out: the lines read are not all of them.
    OutOfMemory,
    /// The read failed with this OS/2 error code.
    Read(u32),
}

/// The lines `read` gives: `read(buf)` fills the front of `buf` and says
/// how much, 0 at the end, or fails with an OS/2 error code.
pub struct Lines<R: FnMut(&mut [u8]) -> Result<usize, u32>> {
    read: R,
    buf: Vec<u8>,
    at: usize,
    ended: bool,
    stop: Option<Stop>,
}

impl<R: FnMut(&mut [u8]) -> Result<usize, u32>> Lines<R> {
    pub fn new(read: R) -> Self {
        Lines { read, buf: Vec::new(), at: 0, ended: false, stop: None }
    }

    /// Why the lines stopped early, if they did.
    pub fn stopped(&self) -> Option<Stop> {
        self.stop
    }

    /// More input behind what is held; false at the end (or a failure).
    fn fill(&mut self) -> bool {
        if self.ended || self.stop.is_some() { return false; }
        if self.at > 0 {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        let have = self.buf.len();
        if self.buf.try_reserve(CHUNK).is_err() {
            self.stop = Some(Stop::OutOfMemory);
            return false;
        }
        self.buf.resize(have + CHUNK, 0);
        match (self.read)(&mut self.buf[have..]) {
            Ok(n) => {
                self.buf.truncate(have + n.min(CHUNK));
                if n == 0 { self.ended = true; }
                n > 0
            }
            Err(rc) => {
                self.buf.truncate(have);
                self.stop = Some(Stop::Read(rc));
                false
            }
        }
    }
}

impl<R: FnMut(&mut [u8]) -> Result<usize, u32>> Iterator for Lines<R> {
    type Item = Line;

    fn next(&mut self) -> Option<Line> {
        // How many held bytes after `at` hold no line end: `fill` keeps
        // them at the front, so the search goes on behind them.
        let mut searched = 0;
        loop {
            let held = &self.buf[self.at..];
            if let Some(i) = held[searched..].iter().position(|&b| b == b'\n' || b == CTRL_Z) {
                let end = searched + i;
                let ctrl_z = held[end] == CTRL_Z;
                let line = self.take(end);
                if ctrl_z {
                    // Nothing after a Ctrl+Z is read; an empty line before
                    // it is none (`lines.h`).
                    self.ended = true;
                    self.buf.clear();
                    self.at = 0;
                    return line.filter(|l| !l.text.is_empty() || l.crlf);
                }
                self.at += 1;
                return line;
            }
            searched = held.len();
            if !self.fill() {
                if searched == 0 { return None; }
                let line = self.take(searched);
                self.buf.clear();
                self.at = 0;
                return line;
            }
        }
    }
}

impl<R: FnMut(&mut [u8]) -> Result<usize, u32>> Lines<R> {
    /// The `len` held bytes from `at` as a line (its `\r` before the line
    /// end taken off), `at` moved past them; `None` when memory ran out.
    fn take(&mut self, len: usize) -> Option<Line> {
        let mut bytes = &self.buf[self.at..self.at + len];
        let crlf = bytes.last() == Some(&b'\r');
        if crlf { bytes = &bytes[..len - 1]; }
        let mut text = Vec::new();
        if text.try_reserve_exact(bytes.len()).is_err() {
            self.stop = Some(Stop::OutOfMemory);
            return None;
        }
        text.extend_from_slice(bytes);
        self.at += len;
        Some(Line { text, crlf })
    }
}

/// A command line's arguments (the part after the program's name), split
/// as the SDK's C runtime splits them (`crt0.c`): at spaces and tabs
/// outside double quotes, which are taken off; `\"` is a quote kept.
pub fn split_args(tail: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut p = 0;
    loop {
        while p < tail.len() && (tail[p] == b' ' || tail[p] == b'\t') { p += 1; }
        if p >= tail.len() { break; }
        let mut arg = Vec::new();
        let mut quoted = false;
        while p < tail.len() && (quoted || (tail[p] != b' ' && tail[p] != b'\t')) {
            if tail[p] == b'\\' && tail.get(p + 1) == Some(&b'"') {
                arg.push(b'"');
                p += 2;
            } else if tail[p] == b'"' {
                quoted = !quoted;
                p += 1;
            } else {
                arg.push(tail[p]);
                p += 1;
            }
        }
        out.push(arg);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// A reader giving `data` `step` bytes at a time.
    fn reader(data: &[u8], step: usize) -> impl FnMut(&mut [u8]) -> Result<usize, u32> + '_ {
        let mut at = 0;
        move |buf| {
            let n = step.min(buf.len()).min(data.len() - at);
            buf[..n].copy_from_slice(&data[at..at + n]);
            at += n;
            Ok(n)
        }
    }

    fn lines(data: &[u8], step: usize) -> Vec<(Vec<u8>, bool)> {
        Lines::new(reader(data, step)).map(|l| (l.text, l.crlf)).collect()
    }

    #[test]
    fn lines_keep_their_ending_and_any_length() {
        for step in [1, 3, 4096] {
            assert_eq!(lines(b"a\r\nbc\n\r\nlast", step),
                       [(b"a".to_vec(), true), (b"bc".to_vec(), false), (vec![], true), (b"last".to_vec(), false)]);
            let long = vec![b'x'; 10_000];
            let mut data = long.clone();
            data.extend_from_slice(b"\r\ny\n");
            assert_eq!(lines(&data, step), [(long.clone(), true), (b"y".to_vec(), false)]);
        }
        assert!(lines(b"", 1).is_empty());
        assert_eq!(lines(b"\n", 1), [(vec![], false)]);
    }

    #[test]
    fn a_ctrl_z_ends_the_input_for_good() {
        for step in [1, 4096] {
            assert_eq!(lines(b"a /V b\r\nplain\r\n\x1Ahidden /V\r\n", step),
                       [(b"a /V b".to_vec(), true), (b"plain".to_vec(), true)]);
            assert_eq!(lines(b"half\x1Arest\n", step), [(b"half".to_vec(), false)]);
        }
    }

    #[test]
    fn a_failed_read_stops_the_lines_and_says_so() {
        let mut first = true;
        let mut l = Lines::new(|buf: &mut [u8]| {
            if first { first = false; buf[..4].copy_from_slice(b"ok\nx"); Ok(4) } else { Err(109) }
        });
        assert_eq!(l.next().map(|l| l.text), Some(b"ok".to_vec()));
        assert_eq!(l.next().map(|l| l.text), Some(b"x".to_vec()), "what was read before the failure");
        assert_eq!(l.next(), None);
        assert_eq!(l.stopped(), Some(Stop::Read(109)));
    }

    #[test]
    fn arguments_split_as_the_c_runtime_splits_them() {
        let args = split_args(br#"  /I "apple pie"	C:\FRUIT.TXT a\"b "" "#);
        assert_eq!(args, [b"/I".to_vec(), b"apple pie".to_vec(), br"C:\FRUIT.TXT".to_vec(), br#"a"b"#.to_vec(), vec![]]);
        assert!(split_args(b"   ").is_empty());
        assert_eq!(split_args(br#""/V" x"#)[0], b"/V".to_vec());
    }
}
