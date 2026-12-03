// SPDX-License-Identifier: GPL-3.0-or-later

//! The multi-line entry field's text messages (`WC_MLE`, ADR-0148), after
//! the PM Reference's `MLM_*` pages:
//!
//! * `MLM_QUERYCHANGED` / `MLM_SETCHANGED`: the changed flag, set by every
//!   change the user or a message makes; `MLM_SETCHANGED` returns the flag
//!   it replaces.
//! * `MLM_QUERYUNDO` / `MLM_UNDO` / `MLM_RESETUNDO`: one level of undo.
//!   `MLM_UNDO` puts back the text and selection from before the last
//!   change; undoing again redoes it. Characters typed one after another are
//!   one change.
//! * `MLM_QUERYTEXTLENGTH`: the text's length in bytes of the window's
//!   codepage, line ends as stored.
//! * `MLM_SETTEXTLIMIT` / `MLM_QUERYTEXTLIMIT`: the most characters the
//!   text may hold (0: no limit, Warpine's default). Typing stops at it.
//! * `MLM_INSERT`: the NUL-terminated text at mp1 replaces the selection;
//!   the result is the number of bytes inserted.
//! * `MLM_DELETE`: mp2 characters from insertion point mp1 go; the result
//!   is the number deleted.
//! * `MLM_SEARCH`: mp1 the `MLFSEARCH_*` flags, mp2 a `MLE_SEARCHDATA`. The
//!   text `pchFind` (`cchFind` bytes, or NUL-terminated when -1) is looked
//!   for from `iptStart` up to `iptStop` (-1: the end), case ignored unless
//!   `MLFSEARCH_CASESENSITIVE`. Found: `iptStart` is moved to it, `cchFound`
//!   set, and with `MLFSEARCH_SELECTMATCH` it is selected; the result is
//!   TRUE. `MLFSEARCH_CHANGEALL` replaces every match in the range with
//!   `pchReplace` (`cchReplace` bytes, or NUL-terminated).
//!
//! Each change tells the owner `MLN_CHANGE`.
//!
//! Unverified (Warpine's own): the undo grouping of typed characters,
//! `MLM_QUERYUNDO`'s answer (TRUE, no operation type), the default limit,
//! that `WinSetWindowText` leaves the changed flag alone, and positions
//! counted in characters.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_types::OS2Window;

/// `MLE_SEARCHDATA` (natural alignment, as in the Toolkit's `pmwin.h`):
/// cb, pchFind, pchReplace, cchFind, cchReplace, iptStart, iptStop,
/// cchFound (cchReplace is the two bytes after cchFind).
const SEARCH_FIND: u32 = 4;
const SEARCH_REPLACE: u32 = 8;
const SEARCH_CCH_FIND: u32 = 12;
const SEARCH_START: u32 = 16;
const SEARCH_STOP: u32 = 20;
const SEARCH_CCH_FOUND: u32 = 24;
/// The longest text read for `MLM_INSERT` and `MLM_SEARCH`.
const MAX_MLE_TEXT: usize = 1 << 20;

/// The text and selection before a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    text: String,
    anchor: usize,
    caret: usize,
}

impl Snapshot {
    pub fn of(win: &OS2Window) -> Snapshot {
        Snapshot { text: win.text.clone(), anchor: win.edit_anchor, caret: win.edit_caret }
    }
}

/// An MLE's changed flag and undo state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MleState {
    pub changed: bool,
    undo: Option<Snapshot>,
    /// The last change was a typed character (the next one joins it).
    typing: bool,
}

impl MleState {
    /// The text changed from `before`; `typed` for a typed character, which
    /// joins a run of them in one undo step.
    pub fn changed(&mut self, before: Snapshot, typed: bool) {
        self.changed = true;
        if !(typed && self.typing && self.undo.is_some()) {
            self.undo = Some(before);
        }
        self.typing = typed;
    }

    pub fn can_undo(&self) -> bool {
        self.undo.is_some()
    }

    pub fn reset_undo(&mut self) {
        self.undo = None;
        self.typing = false;
    }
}

/// Undo `win`'s last change: its text and selection as before it, the
/// present ones kept to redo. Returns whether there was one.
pub fn undo(win: &mut OS2Window) -> bool {
    let Some(before) = win.mle.undo.take() else { return false };
    let now = Snapshot::of(win);
    win.text = before.text;
    win.edit_anchor = before.anchor;
    win.edit_caret = before.caret;
    win.mle.undo = Some(now);
    win.mle.typing = false;
    win.mle.changed = true;
    true
}

/// `chars[at..]` starts with `pat`, case ignored unless `case`.
fn matches_at(chars: &[char], at: usize, pat: &[char], case: bool) -> bool {
    chars.get(at..at + pat.len()).is_some_and(|w| {
        w.iter().zip(pat).all(|(a, b)| if case { a == b } else { a.to_lowercase().eq(b.to_lowercase()) })
    })
}

/// The first match of `pat` in `chars` starting at or after `start` and
/// ending at or before `stop`.
pub fn find(chars: &[char], pat: &[char], start: usize, stop: usize, case: bool) -> Option<usize> {
    if pat.is_empty() { return None; }
    let stop = stop.min(chars.len());
    (start..=stop.saturating_sub(pat.len())).find(|&i| i + pat.len() <= stop && matches_at(chars, i, pat, case))
}

/// `chars` with every match of `pat` in `start..stop` replaced by `with`;
/// how many were replaced.
pub fn replace_all(chars: &[char], pat: &[char], with: &[char], start: usize, stop: usize, case: bool)
                   -> (Vec<char>, usize) {
    let stop = stop.min(chars.len());
    let mut out = chars[..start.min(stop)].to_vec();
    let mut i = start.min(stop);
    let mut n = 0;
    while i < stop {
        if !pat.is_empty() && i + pat.len() <= stop && matches_at(chars, i, pat, case) {
            out.extend_from_slice(with);
            i += pat.len();
            n += 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&chars[stop..]);
    (out, n)
}

impl super::Loader {
    /// An `MLM_*` text message for MLE `hwnd`; `None` for other messages.
    pub(super) fn mle_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<u32> {
        let r = match msg {
            MLM_QUERYCHANGED => self.with_mle(hwnd, |w| w.mle.changed as u32),
            MLM_SETCHANGED => self.with_mle(hwnd, |w| {
                std::mem::replace(&mut w.mle.changed, mp1 & 0xFFFF != 0) as u32
            }),
            MLM_QUERYUNDO => self.with_mle(hwnd, |w| w.mle.can_undo() as u32),
            MLM_RESETUNDO => self.with_mle(hwnd, |w| { w.mle.reset_undo(); 1 }),
            MLM_UNDO => {
                let done = self.with_mle(hwnd, |w| undo(w) as u32) != 0;
                if done { self.mle_changed(hwnd); }
                done as u32
            }
            MLM_QUERYTEXTLENGTH => {
                let cp = self.window_codepage(hwnd);
                self.with_mle(hwnd, |w| super::codepage::cp_encode(&w.text, cp).len() as u32)
            }
            MLM_SETTEXTLIMIT => self.with_mle(hwnd, |w| { w.text_limit = mp1 as usize; 0 }),
            MLM_QUERYTEXTLIMIT => self.with_mle(hwnd, |w| w.text_limit as u32),
            MLM_INSERT => self.mle_insert(hwnd, mp1),
            MLM_DELETE => self.mle_delete(hwnd, mp1 as usize, mp2 as usize),
            MLM_SEARCH => self.mle_search(hwnd, mp1, mp2),
            _ => return None,
        };
        Some(r)
    }

    /// `f` on MLE `hwnd`'s window (0 when it is gone).
    fn with_mle(&self, hwnd: u32, f: impl FnOnce(&mut OS2Window) -> u32) -> u32 {
        self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).map_or(0, f)
    }

    /// The MLE's text changed: repaint it and tell its owner.
    fn mle_changed(&self, hwnd: u32) {
        self.repaint_control(hwnd);
        self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, MLN_CHANGE, 0);
    }

    /// Replace MLE `hwnd`'s characters `from..to` with `with`, selecting
    /// `sel` afterwards, as one change.
    fn mle_replace(&self, hwnd: u32, from: usize, to: usize, with: &[char], sel: (usize, usize)) -> bool {
        let done = self.with_mle(hwnd, |w| {
            if w.style & MLS_READONLY != 0 { return 0; }
            let chars: Vec<char> = w.text.chars().collect();
            let (from, to) = (from.min(chars.len()), to.min(chars.len()));
            let mut new: Vec<char> = chars[..from].to_vec();
            new.extend_from_slice(with);
            new.extend_from_slice(&chars[to.max(from)..]);
            if w.text_limit > 0 && new.len() > w.text_limit && new.len() > chars.len() { return 0; }
            let before = Snapshot::of(w);
            w.text = new.into_iter().collect();
            let len = w.text.chars().count();
            (w.edit_anchor, w.edit_caret) = (sel.0.min(len), sel.1.min(len));
            w.mle.changed(before, false);
            1
        }) != 0;
        if done { self.mle_changed(hwnd); }
        done
    }

    /// `MLM_INSERT`: the text at `psz` replaces the selection; bytes inserted.
    fn mle_insert(&self, hwnd: u32, psz: u32) -> u32 {
        let Some(bytes) = self.guest_cstr(psz, MAX_MLE_TEXT) else { return 0 };
        let text: Vec<char> = super::codepage::cp_decode(&bytes, self.window_codepage(hwnd)).chars().collect();
        let (a, c) = self.edit_selection(hwnd, true);
        let (from, to) = (a.min(c), a.max(c));
        let end = from + text.len();
        if self.mle_replace(hwnd, from, to, &text, (end, end)) { bytes.len() as u32 } else { 0 }
    }

    /// `MLM_DELETE`: `count` characters from `at`; how many went.
    fn mle_delete(&self, hwnd: u32, at: usize, count: usize) -> u32 {
        let len = self.with_mle(hwnd, |w| w.text.chars().count() as u32) as usize;
        let to = at.saturating_add(count).min(len);
        if at >= to { return 0; }
        if self.mle_replace(hwnd, at, to, &[], (at, at)) { (to - at) as u32 } else { 0 }
    }

    /// A string of `MLE_SEARCHDATA`: `cch` bytes at `ptr`, or up to its NUL
    /// when `cch` is -1.
    fn search_string(&self, ptr: u32, cch: i16, cp: u32) -> Option<Vec<char>> {
        let bytes = if cch < 0 { self.guest_cstr(ptr, MAX_MLE_TEXT)? } else { self.guest_read_bytes(ptr, cch as usize)? };
        Some(super::codepage::cp_decode(&bytes, cp).chars().collect())
    }

    /// `MLM_SEARCH`: see the module comment.
    fn mle_search(&self, hwnd: u32, flags: u32, pdata: u32) -> u32 {
        let read = |off: u32| self.guest_read_bytes(pdata + off, 4);
        let (Some(find_p), Some(cch)) = (read(SEARCH_FIND), read(SEARCH_CCH_FIND)) else { return 0 };
        let find_p = u32::from_le_bytes(find_p.try_into().unwrap_or([0; 4]));
        let cch_find = i16::from_le_bytes([cch[0], cch[1]]);
        let cch_replace = i16::from_le_bytes([cch[2], cch[3]]);
        let word = |off: u32| read(off).map_or(0, |b| i32::from_le_bytes(b.try_into().unwrap_or([0; 4])));
        let (start, stop) = (word(SEARCH_START).max(0) as usize, word(SEARCH_STOP));
        let cp = self.window_codepage(hwnd);
        let Some(pat) = self.search_string(find_p, cch_find, cp) else { return 0 };
        let chars: Vec<char> = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).map_or_else(Vec::new, |w| w.text.chars().collect())
        };
        let stop = if stop < 0 { chars.len() } else { stop as usize };
        let case = flags & MLFSEARCH_CASESENSITIVE != 0;
        if flags & MLFSEARCH_CHANGEALL != 0 {
            let replace_p = word(SEARCH_REPLACE) as u32;
            let Some(with) = self.search_string(replace_p, cch_replace, cp) else { return 0 };
            let (new, n) = replace_all(&chars, &pat, &with, start, stop, case);
            if n == 0 { return 0; }
            let len = new.len();
            return self.mle_replace(hwnd, 0, chars.len(), &new, (len.min(start), len.min(start))) as u32;
        }
        let Some(at) = find(&chars, &pat, start, stop, case) else { return 0 };
        let _ = self.guest_write_bytes(pdata + SEARCH_START, &(at as i32).to_le_bytes());
        let _ = self.guest_write_bytes(pdata + SEARCH_CCH_FOUND, &(pat.len() as u16).to_le_bytes());
        if flags & MLFSEARCH_SELECTMATCH != 0 {
            self.edit_set_selection(hwnd, true, at, at + pat.len());
        }
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Vec<char> { s.chars().collect() }

    #[test]
    fn find_respects_case_and_the_range() {
        let text = c("One two ONE two");
        assert_eq!(find(&text, &c("one"), 0, text.len(), false), Some(0));
        assert_eq!(find(&text, &c("one"), 1, text.len(), false), Some(8));
        assert_eq!(find(&text, &c("one"), 1, text.len(), true), None);
        assert_eq!(find(&text, &c("two"), 0, 6, false), None, "the match must end by stop");
        assert_eq!(find(&text, &c(""), 0, text.len(), false), None);
    }

    #[test]
    fn replace_all_counts_and_keeps_the_rest() {
        let (new, n) = replace_all(&c("a-b-a-b"), &c("a"), &c("xy"), 1, 7, false);
        assert_eq!((new.iter().collect::<String>(), n), ("a-b-xy-b".to_string(), 1));
        let (new, n) = replace_all(&c("AaA"), &c("a"), &c("."), 0, 3, false);
        assert_eq!((new.iter().collect::<String>(), n), ("...".to_string(), 3));
    }

    #[test]
    fn typing_is_one_undo_step_and_undo_redoes() {
        let l = super::super::Loader::new_mock();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let h = wm.create_window(super::super::pm_controls::CLASS_MLE.into(), HWND_DESKTOP, 0);
        let w = wm.get_window_mut(h).unwrap();
        w.text = "ab".into();
        let before = Snapshot::of(w);
        w.text = "abc".into();
        w.mle.changed(before, true);
        let before = Snapshot::of(w);
        w.text = "abcd".into();
        w.mle.changed(before, true);
        assert!(w.mle.changed && w.mle.can_undo());
        assert!(undo(w));
        assert_eq!(w.text, "ab", "both typed characters at once");
        assert!(undo(w));
        assert_eq!(w.text, "abcd", "undone again: redone");
        w.mle.reset_undo();
        assert!(!undo(w));
    }
}
