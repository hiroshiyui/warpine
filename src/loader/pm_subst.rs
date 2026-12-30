// SPDX-License-Identifier: GPL-3.0-or-later
//! `WinSubstituteStrings`: a text with `%0` to `%9` in it, for each of
//! which the window's procedure gives the text to put there
//! (`WM_SUBSTITUTESTRING`), as a dialog's items get theirs while it is made
//! (`pm_dlgbuild.rs`).
//!
//! The procedure is asked for one marker at a time and its string is read
//! before the next is asked: a program may use one buffer for all.
//!
//! Warpine's own (unverified):
//! * once the result is full, nothing more is asked;
//! * a text cut short ends before a character of two bytes, not in it;
//! * another program's window is refused, as its string would lie in that
//!   program's memory.

use super::constants::{PMERR_INVALID_PARAMETERS, WM_SUBSTITUTESTRING};
use super::guest_mem::MAX_WINDOW_TEXT_LEN;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::{ApiResult, Loader};

/// The sign that begins a marker.
const MARK: u8 = b'%';

/// A text on its way through the substitution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Substitution {
    source: Vec<u8>,
    /// How much of `source` is done.
    at: usize,
    out: Vec<u8>,
    /// Most bytes of the result, its NUL not counted.
    max: usize,
    codepage: u32,
}

impl Substitution {
    pub fn new(source: Vec<u8>, max: usize, codepage: u32) -> Self {
        Substitution { source, at: 0, out: Vec::new(), max, codepage }
    }

    /// Whether `text` has anything to be put in or taken out.
    pub fn wanted(text: &str) -> bool {
        text.as_bytes().windows(2).any(|w| w[0] == MARK && (w[1] == MARK || w[1].is_ascii_digit()))
    }

    /// Copies up to the next marker and gives its digit; `None` at the end
    /// of the text, or when the result is full.
    pub fn next_marker(&mut self) -> Option<u8> {
        while let Some(&b) = self.source.get(self.at) {
            if self.out.len() > self.max { return None; }
            match (b, self.source.get(self.at + 1)) {
                (MARK, Some(&d)) if d.is_ascii_digit() => {
                    self.at += 2;
                    return Some(d - b'0');
                }
                (MARK, Some(&MARK)) => self.at += 1,
                _ => {}
            }
            self.out.push(b);
            self.at += 1;
        }
        None
    }

    /// Puts `text` in place of the marker.
    pub fn put(&mut self, text: &[u8]) { self.out.extend_from_slice(text); }

    /// How many bytes a marker's text is looked at for: one more than fit,
    /// so that one too long is known to be.
    pub fn room(&self) -> usize { self.max.saturating_add(1).saturating_sub(self.out.len()) }

    /// The result, cut to its most bytes.
    pub fn finish(self) -> Vec<u8> {
        let mut out = self.out;
        if out.len() > self.max {
            let mut end = 0;
            while let Some(&b) = out.get(end) {
                let n = if super::locale::is_dbcs_lead_byte(b, self.codepage) { 2 } else { 1 };
                if end + n > self.max { break; }
                end += n;
            }
            out.truncate(end);
        }
        out
    }
}

impl Loader {
    /// `WinSubstituteStrings(hwnd, pszSrc, lDestMax, pszDest)`: the length
    /// of the result, 0 for an error.
    pub(super) fn win_substitute_strings(&self, tid: u32, hwnd: u32, source: GuestPtr, max: i32, out: GuestPtr) -> ApiResult {
        let codepage = {
            let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
            wm.queue_codepage(hwnd)
        }.unwrap_or_else(|| self.process_codepage());
        let room = usize::try_from(max).unwrap_or(0);
        let text = self.cstr_at(source, MAX_WINDOW_TEXT_LEN);
        let (Some(text), true) = (text, room > 0 && self.output_ok_at(out, 1)) else {
            return self.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        };
        let most = (room - 1).min(MAX_WINDOW_TEXT_LEN);
        match self.substitute(tid, hwnd, Substitution::new(text, most, codepage), out) {
            ChainEnd::Next(chain) => self.start_chain(*chain),
            ChainEnd::Return(n) => ApiResult::Normal(n),
            _ => ApiResult::Normal(0),
        }
    }

    /// Asks for the next marker of `text`, or writes the result to `out`.
    fn substitute(&self, tid: u32, hwnd: u32, mut text: Substitution, out: GuestPtr) -> ChainEnd {
        if let Some(digit) = text.next_marker() {
            let pfn = self.shared.window_mgr.lock_or_recover().own_proc(hwnd);
            let step = CallStep::send(pfn, hwnd, WM_SUBSTITUTESTRING, u32::from(digit), 0);
            let mut chain = CallChain::new(tid, vec![step], false, ChainThen::Substituted { hwnd, out });
            chain.text = Some(Box::new(text));
            return ChainEnd::Next(Box::new(chain));
        }
        let mut bytes = text.finish();
        let n = bytes.len() as u32;
        bytes.push(0);
        let written = self.write_bytes_at(out, &bytes).is_some();
        ChainEnd::Return(if self.pm_check(tid, written, PMERR_INVALID_PARAMETERS) { n } else { 0 })
    }

    /// `chain` came back with the text for a marker ([`ChainThen::Substituted`]).
    pub(super) fn substituted(&self, chain: &CallChain, hwnd: u32, out: GuestPtr) -> ChainEnd {
        let Some(mut text) = chain.text.as_deref().cloned() else { return ChainEnd::Return(0) };
        // Destroyed as it was asked?
        // check only: the next step looks it up
        // again under its own lock.
        if !self.pm_check_hwnd(chain.tid, hwnd, false) { return ChainEnd::Return(0); }
        text.put(&self.substitution_text(self.whole_answer(chain), text.room()));
        self.substitute(chain.tid, hwnd, text, out)
    }

    /// The procedure's whole answer to `chain`'s last call.
    pub(super) fn whole_answer(&self, chain: &CallChain) -> u64 {
        if self.is_we() { chain.last_wide } else { u64::from(chain.last) }
    }

    /// The string a procedure answered `WM_SUBSTITUTESTRING` with, at most
    /// `max` bytes of it: none for NULL or no memory of the program's.
    pub(super) fn substitution_text(&self, answer: u64, max: usize) -> Vec<u8> {
        if answer == 0 { return Vec::new(); }
        let at = self.we_lower(answer).map_or(GuestPtr::wide(answer), GuestPtr::narrow);
        self.text_bytes_at(at, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &[u8], max: usize, cp: u32, give: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
        let mut s = Substitution::new(source.to_vec(), max, cp);
        let mut asked = Vec::new();
        while let Some(d) = s.next_marker() {
            asked.push(d);
            let text = give.get(usize::from(d)).copied().unwrap_or_default();
            s.put(&text[..text.len().min(s.room())]);
        }
        (s.finish(), asked)
    }

    #[test]
    fn markers_are_replaced_and_everything_else_is_kept() {
        let give: &[&[u8]] = &[b"zero", b"", b"%0"];
        assert_eq!(run(b"a%0b%1c%2d", 100, 437, give), (b"azerobc%0d".to_vec(), vec![0, 1, 2]), "what is put in is not looked at");
        assert_eq!(run(b"100%% %x % %", 100, 437, give), (b"100% %x % %".to_vec(), vec![]));
        assert_eq!(run(b"%%0", 100, 437, give), (b"%0".to_vec(), vec![]));
        assert_eq!(run(b"%9", 100, 437, give), (vec![], vec![9]), "no string");
        assert!(Substitution::wanted("a%3") && Substitution::wanted("%%") && !Substitution::wanted("5% of %x"));
    }

    #[test]
    fn a_result_that_is_full_is_cut_and_asks_no_more() {
        let give: &[&[u8]] = &[b"12345"];
        assert_eq!(run(b"%0%0", 5, 437, give), (b"12345".to_vec(), vec![0, 0]), "just full: the next is still asked");
        assert_eq!(run(b"%0%0", 4, 437, give), (b"1234".to_vec(), vec![0]));
        assert_eq!(run(b"abc", 0, 437, give), (vec![], vec![]));
        // Two bytes a character (code page 932).
        let kanji: &[u8] = &[0x88, 0x9F, 0x88, 0xA0];
        assert_eq!(run(kanji, 3, 932, give).0, kanji[..2]);
        assert_eq!(run(kanji, 3, 437, give).0, kanji[..3]);
    }

    /// The call: a built-in window has no strings to give, a window's own
    /// procedure is asked one marker after the other.
    #[test]
    fn the_call_asks_the_windows_procedure() {
        use crate::loader::pm_win::tests::call_pmwin_raw;
        const SRC: u32 = 0x3_0000;
        const DEST: u32 = 0x3_1000;
        const REPLY: u32 = 0x3_2000;
        const PROC: u32 = 0x2_5000;
        let l = Loader::new_mock();
        l.guest_write_bytes(SRC, b"<%1%2>\0").unwrap();
        let hwnd = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.create_window("WC_STATIC".into(), 1, hmq)
        };
        let call = |hwnd, src, max: i32, dest| call_pmwin_raw(&l, 886, &[hwnd, src, max as u32, dest]);
        let ended = |r| match r { ApiResult::Normal(v) => v, _ => panic!("a value") };
        for bad in [(hwnd, SRC, 0, DEST), (hwnd, SRC, -1, DEST), (hwnd, 0, 9, DEST), (hwnd, SRC, 9, 0), (0xDEAD, SRC, 9, DEST)] {
            assert_eq!(ended(call(bad.0, bad.1, bad.2, bad.3)), 0, "{bad:x?}");
        }
        l.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).unwrap().pfn_wp = PROC;
        let ApiResult::CallChain(mut chain) = call(hwnd, SRC, 9, DEST) else { panic!("asked") };
        for (digit, reply) in [(1, b"one\0"), (2, b"two\0")] {
            assert_eq!(chain.steps.iter().cloned().collect::<Vec<_>>(), [CallStep::send(PROC, hwnd, WM_SUBSTITUTESTRING, digit, 0)]);
            chain.steps.clear();
            // The same buffer for every answer.
            l.guest_write_bytes(REPLY, reply).unwrap();
            chain.returned_wide(REPLY.into(), REPLY, false);
            match l.finish_chain(&chain) {
                ChainEnd::Next(next) => chain = next,
                ChainEnd::Return(n) => assert_eq!((digit, n), (2, 8)),
                _ => panic!("no other end"),
            }
        }
        assert_eq!(l.guest_read_bytes(DEST, 9).unwrap(), b"<onetwo>\0");
    }
}
