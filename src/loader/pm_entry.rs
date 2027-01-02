// SPDX-License-Identifier: GPL-3.0-or-later

//! What only entry fields (`WC_ENTRYFIELD`) have: their control data
//! (`ENTRYFDATA`), text limit, changed flag, the view `EM_SETFIRSTCHAR`
//! and `EN_SCROLL` are about, `ES_AUTOTAB` and `ES_AUTOSIZE`. Typing, the
//! clipboard and painting are `pm_controls.rs`'s, shared with the MLE.
//! Source: the PM Reference, *Entry Field Control Window Processing*.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_controls::{measure_in, shown_chars, CLASS_ENTRYFIELD, CLASS_MLE};
use super::pm_edit::{self, EditBuffer, EditKey, CARET_W};
use super::pm_types::{OS2Window, WindowManager};
use super::{Loader, CONTROL_LINE_H, CONTROL_TEXT_INSET};
use crate::gui::font::FontSpec;

/// `ENTRYFDATA`'s fields before `pHWXCtlData`: `cb`, `cchEditLimit`,
/// `ichMinSel`, `ichMaxSel`, a USHORT each.
const ENTRYFDATA_FIELDS_SIZE: usize = 8;

/// The first visible character of field `win`, noted in it: its view, `view_w`
/// pels wide, follows the caret, a third of its width at a time with
/// `ES_AUTOSCROLL`; where `EM_SETFIRSTCHAR` put it, it stays until the
/// caret or the text moves.
pub(super) fn follow_caret(win: &mut OS2Window, buf: &EditBuffer, view_w: i32, face: FontSpec) -> usize {
    let shown = shown_chars(win, buf.chars());
    if win.view_set != Some((buf.caret(), shown.len())) {
        win.view_set = None;
        let scroll = if win.style & ES_AUTOSCROLL != 0 { pm_edit::scroll_a_third } else { pm_edit::scroll_to_caret };
        win.edit_scroll = scroll(&shown, buf.caret(), win.edit_scroll, view_w, &measure_in(face));
    }
    win.edit_scroll = win.edit_scroll.min(shown.len());
    win.edit_scroll
}

/// Whether `key`, just typed into field `win` (its text now `buf`'s), fills
/// it at its end, with `ES_AUTOTAB`: "inserting or replacing a character in
/// the middle of the text does not result in an autotab".
pub(super) fn fills_the_field(win: &OS2Window, buf: &EditBuffer, key: EditKey, cp: u32) -> bool {
    let len = buf.chars().len();
    win.style & ES_AUTOTAB != 0 && matches!(key, EditKey::Char(_)) && win.text_limit > 0
        && buf.caret() == len && super::pm_fieldtext::size(win.style, buf.chars().iter().copied(), cp) == win.text_limit
}

/// `text` as far as entry field `win`'s limit, in codepage `cp`, lets it: "it also limits the
/// length of text that can result from sending a WM_SETWINDOWPARAMS
/// message". Other windows take all of it, an MLE its line breaks as one
/// character each (`pm_mle.rs`).
pub(super) fn within_limit(win: &OS2Window, text: &str, cp: u32) -> String {
    match win.text_limit {
        _ if win.class_name == CLASS_MLE => super::pm_mle::joined(text),
        _ if win.class_name != CLASS_ENTRYFIELD => text.to_string(),
        0 => super::pm_fieldtext::taken(win.style, text, cp),
        limit => super::pm_fieldtext::fit(win.style, &super::pm_fieldtext::taken(win.style, text, cp), limit, cp),
    }
}

impl WindowManager {
    /// The control data `ctl` of a new entry field (`ENTRYFDATA`): its text
    /// limit (0: none, as without the data) and first selection. Nothing
    /// for another class or data that is too short.
    pub(super) fn build_entry_field(&mut self, hwnd: u32, ctl: &[u8]) {
        let Some(win) = self.get_window_mut(hwnd).filter(|w| w.class_name == CLASS_ENTRYFIELD) else { return };
        let word = |i: usize| ctl.get(2 * i..2 * i + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
        let (Some(cb), Some(limit), Some(min), Some(max)) = (word(0), word(1), word(2), word(3)) else { return };
        if cb < ENTRYFDATA_FIELDS_SIZE { return; }
        let n = win.text.chars().count();
        win.text_limit = limit;
        (win.edit_anchor, win.edit_caret) = (min.min(n), max.min(n));
    }

    /// The text of window `hwnd`, asked for by its program: an entry field
    /// counts as unchanged from here (`EM_QUERYCHANGED`: "since the last
    /// time either this message or a WM_QUERYWINDOWPARAMS message has been
    /// received", which the calls for a window's text send).
    pub(super) fn text_asked(&mut self, hwnd: u32) -> String {
        let target = self.text_window(hwnd);
        let Some(w) = self.get_window_mut(target) else { return String::new() };
        if w.class_name == CLASS_ENTRYFIELD { w.mle.changed = false; }
        if w.class_name == CLASS_MLE { super::pm_mle::broken(&w.text) } else { w.text.clone() }
    }
}

impl Loader {
    /// `WinCreateWindow`'s control data `pctl` for an entry field.
    pub(super) fn init_entry_field(&self, hwnd: u32, pctl: GuestPtr) {
        if pctl.is_null() { return; }
        if !self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_some_and(|w| w.class_name == CLASS_ENTRYFIELD) { return; }
        let ctl = self.read_bytes_at(pctl, ENTRYFDATA_FIELDS_SIZE).unwrap_or_default();
        self.shared.window_mgr.lock_or_recover().build_entry_field(hwnd, &ctl);
    }

    /// `EM_SETTEXTLIMIT`, `EM_QUERYCHANGED`, `EM_QUERYFIRSTCHAR` and
    /// `EM_SETFIRSTCHAR` to entry field `hwnd`; mp1 holds a SHORT.
    pub(super) fn entry_message(&self, hwnd: u32, msg: u32, mp1: u32) -> u32 {
        let value = usize::try_from(mp1 as u16 as i16).ok();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(win) = wm.get_window_mut(hwnd) else { return 0 };
        let len = win.text.chars().count();
        match msg {
            EM_SETTEXTLIMIT => {
                // None for 0 and a negative one (Warpine's own, unverified).
                win.text_limit = value.unwrap_or(0);
                1
            }
            EM_QUERYCHANGED => u32::from(std::mem::take(&mut win.mle.changed)),
            EM_QUERYFIRSTCHAR => win.edit_scroll.min(len) as u32,
            _ => {
                let Some(first) = value.filter(|&v| v < len.max(1)) else { return 0 };
                if win.style & ES_AUTOSCROLL == 0 || win.style & (ES_CENTER | ES_RIGHT) != 0 { return 0; }
                let scrolls = first != win.edit_scroll;
                win.edit_scroll = first;
                win.view_set = Some((win.edit_caret.min(len), len));
                drop(wm);
                if scrolls { self.field_scrolled(hwnd); }
                1
            }
        }
    }

    /// The caret or the text of field `hwnd` moved: its view follows, and
    /// its owner hears `EN_SCROLL` when that scrolls it. Nothing for an MLE
    /// (`pm_mle.rs`) or a field without room for text.
    pub(super) fn field_moved(&self, hwnd: u32) {
        let scrolled = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let face = self.control_face(&wm, hwnd);
            let Some(win) = wm.get_window_mut(hwnd).filter(|w| w.class_name == CLASS_ENTRYFIELD) else { return };
            let view_w = win.cx - 2 * CONTROL_TEXT_INSET - CARET_W;
            if view_w <= 0 { return; }
            let buf = super::pm_controls::edit_buffer(win, false, face);
            let before = win.edit_scroll;
            follow_caret(win, &buf, view_w, face) != before
        };
        if scrolled { self.field_scrolled(hwnd); }
    }

    /// Field `hwnd` scrolled: drawn again, its owner told.
    fn field_scrolled(&self, hwnd: u32) {
        self.repaint_control(hwnd);
        self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, EN_SCROLL, hwnd);
    }

    /// `ES_AUTOTAB`: "the effect of a tab key" for field `hwnd`'s owner,
    /// where the field passes its own Tab keys on to.
    pub(super) fn tab_on(&self, hwnd: u32) {
        let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
        if owner != 0 && owner != hwnd {
            self.post_control_message(owner, WM_CHAR, KC_VIRTUALKEY, VK_TAB << WM_CHAR_VKEY_SHIFT);
        }
    }

    /// The size entry field `hwnd` takes for its text (`ES_AUTOSIZE`): the
    /// text with the caret after it, a line high, within the field's edges.
    pub(super) fn entry_contents_size(&self, hwnd: u32) -> Option<(i32, i32)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        let shown: String = shown_chars(w, &w.text.chars().collect::<Vec<_>>()).iter().collect();
        let text_w = measure_in(self.control_face(&wm, hwnd))(&shown);
        Some((text_w.saturating_add(2 * CONTROL_TEXT_INSET + CARET_W), CONTROL_LINE_H + 2 * CONTROL_TEXT_INSET))
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_controls::tests::{fixture, Fixture};
    use super::super::pm_hook::ChainEnd;
    use super::*;

    const RECT: (i32, i32, i32, i32) = (10, 10, 100, 24);

    /// A focused field of `style` with `text`, the caret at its end.
    fn field(style: u32, text: &str) -> (Fixture, u32) {
        let f = fixture();
        let h = f.add(CLASS_ENTRYFIELD, 5, RECT, text);
        let n = text.chars().count();
        f.with(h, |w| { w.style |= style; (w.edit_anchor, w.edit_caret) = (n, n); });
        f.loader.set_focus_window(h);
        f.posted();
        (f, h)
    }

    /// The codes of the `WM_CONTROL`s since the last look.
    fn codes(f: &Fixture) -> Vec<u32> {
        f.posted().iter().filter(|m| m.1 == WM_CONTROL).map(|m| m.2 >> 16).collect()
    }

    /// PM Reference, `EM_QUERYCHANGED`: since it or a `WM_QUERYWINDOWPARAMS`
    /// was last received; every change counts, a caret's move does not.
    #[test]
    fn a_field_says_whether_its_text_changed() {
        let (f, h) = field(0, "text");
        let changed = || f.send(h, EM_QUERYCHANGED, 0, 0);
        assert_eq!(changed(), 0, "as made");
        f.vkey(h, VK_HOME);
        assert_eq!(changed(), 0, "only the caret");
        f.type_text(h, "a");
        assert_eq!((changed(), changed()), (1, 0));
        f.loader.set_window_text(h, "new".into());
        assert_eq!(changed(), 1);
        f.type_text(h, "b");
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().text_asked(h), "newb");
        assert_eq!(changed(), 0, "its text was asked for since");
        f.send(h, EM_SETSEL, 4 << 16, 0);
        f.send(h, EM_CLEAR, 0, 0);
        assert_eq!(changed(), 1);
    }

    /// PM Reference, `EM_CUT` to `EM_PASTE`: TRUE for what was done, FALSE
    /// where nothing could be; a read-only field refuses its user only.
    #[test]
    fn clipboard_messages_say_what_they_did() {
        let (f, h) = field(ES_READONLY, "one two");
        f.loader.shared.window_mgr.lock_or_recover().local_clip_text("");
        assert_eq!((f.send(h, EM_COPY, 0, 0), f.send(h, EM_CUT, 0, 0), f.send(h, EM_CLEAR, 0, 0)), (0, 0, 1), "no selection");
        f.send(h, EM_SETSEL, 3 << 16, 0);
        assert_eq!((f.send(h, EM_PASTE, 0, 0), f.text(h).as_str()), (0, "one two"), "an empty clipboard");
        // Its keys change nothing, its messages do.
        f.send(h, WM_CHAR, KC_VIRTUALKEY | KC_SHIFT, VK_DELETE << WM_CHAR_VKEY_SHIFT);
        f.type_text(h, "x");
        assert_eq!(f.text(h), "one two");
        assert_eq!((f.send(h, EM_CUT, 0, 0), f.text(h).as_str()), (1, " two"));
        assert_eq!((f.send(h, EM_PASTE, 0, 0), f.text(h).as_str()), (1, "one two"));
        // Up to the first carriage return.
        f.loader.shared.window_mgr.lock_or_recover().local_clip_text("A\r\nB");
        assert_eq!((f.send(h, EM_PASTE, 0, 0), f.text(h).as_str()), (1, "oneA two"));
    }

    /// PM Reference, `EM_SETTEXTLIMIT` and `EN_OVERFLOW`: typing, pasting
    /// and setting the text stop at the limit; the owner hears it, and TRUE
    /// tries again.
    #[test]
    fn a_full_field_tells_its_owner_and_tries_again() {
        let (f, h) = field(0, "abc");
        f.send(h, EM_SETTEXTLIMIT, 4, 0);
        f.type_text(h, "de");
        assert_eq!((f.text(h).as_str(), codes(&f)), ("abcd", vec![EN_CHANGE, EN_OVERFLOW]));
        f.loader.shared.window_mgr.lock_or_recover().local_clip_text("xyz");
        assert_eq!((f.send(h, EM_PASTE, 0, 0), f.text(h).as_str(), codes(&f)), (0, "abcd", vec![EN_OVERFLOW]), "nothing goes in");
        // The owner answered FALSE, then TRUE without and with room.
        let answered = |msg: u32, mp: (u32, u32), answer: u32| match f.loader.overflow_answered(h, msg, mp, None, answer) {
            ChainEnd::Return(r) => (r, f.text(h)),
            _ => panic!("the message ends here"),
        };
        let key = (KC_CHAR, u32::from(b'e'));
        assert_eq!(answered(WM_CHAR, key, 0), (1, "abcd".into()));
        assert_eq!(answered(WM_CHAR, key, 1), (1, "abcd".into()), "still none");
        assert!(!codes(&f).contains(&EN_OVERFLOW), "told once a try");
        f.send(h, EM_SETTEXTLIMIT, 8, 0);
        assert_eq!(answered(WM_CHAR, key, 1), (1, "abcde".into()));
        assert_eq!(answered(EM_PASTE, (0, 0), 1), (1, "abcdexyz".into()));
        assert_eq!(answered(EM_PASTE, (0, 0), 1), (0, "abcdexyz".into()));
        // A text set is cut; less than there was is no overflow.
        f.loader.set_window_text(h, "0123456789".into());
        assert_eq!(f.text(h), "01234567");
        f.send(h, EM_SETTEXTLIMIT, 2, 0);
        codes(&f);
        f.vkey(h, VK_BACKSPACE);
        assert_eq!((f.text(h).as_str(), codes(&f)), ("0123456", vec![EN_CHANGE]));
        // None: 0 and a negative one.
        for none in [0, 0xFFFF] {
            assert_eq!(f.send(h, EM_SETTEXTLIMIT, none, 0), 1);
            f.type_text(h, "+");
        }
        assert_eq!(f.text(h), "0123456++");
    }

    /// A character of several bytes that came a message each (codepage
    /// 1208), refused for want of room: tried again it is the character,
    /// not its last byte.
    #[test]
    fn a_refused_utf8_character_is_tried_again_whole() {
        let (f, h) = field(0, "ab");
        let hmq = f.with(h, |w| w.hmq);
        f.loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap().lock_or_recover().codepage = 1208;
        f.send(h, EM_SETTEXTLIMIT, 2, 0);
        crate::loader::interrupt::begin_call(crate::loader::threads::MAIN_TID, false);
        let last = "\u{20AC}".bytes().fold(None, |_, b| Some(f.loader.dispatch_builtin_control(h, WM_CHAR, KC_CHAR, b.into())));
        crate::loader::interrupt::end_call();
        let Some(super::super::ApiResult::CallChain(chain)) = last else { panic!("the owner is asked: {last:?}") };
        let super::super::pm_hook::ChainThen::EditOverflow { typed, mp1, mp2, .. } = chain.then else { panic!("{:?}", chain.then) };
        assert_eq!(typed, Some('\u{20AC}'));
        f.send(h, EM_SETTEXTLIMIT, 8, 0);
        f.loader.overflow_answered(h, WM_CHAR, (mp1, mp2), typed, 1);
        assert_eq!(f.text(h), "ab\u{20AC}");
    }

    /// PM Reference, `EM_SETFIRSTCHAR`, `EM_QUERYFIRSTCHAR`, `EN_SCROLL`,
    /// `ES_AUTOSCROLL`.
    #[test]
    fn a_field_scrolls_where_it_is_told_and_says_so() {
        let long = "abcdefghijklmnopqrstuvwxyz0123456789";
        let (f, h) = field(ES_AUTOSCROLL, "");
        f.type_text(h, "abc");
        assert_eq!(codes(&f), [EN_CHANGE; 3], "it fits");
        f.loader.set_window_text(h, long.into());
        assert!(codes(&f).contains(&EN_SCROLL));
        let first = || f.send(h, EM_QUERYFIRSTCHAR, 0, 0);
        assert!(first() > 0);
        f.vkey(h, VK_HOME);
        assert_eq!((first(), codes(&f)), (0, vec![EN_SCROLL]));
        // Where it is put it stays, drawn too, until the caret moves.
        assert_eq!((f.send(h, EM_SETFIRSTCHAR, 5, 0), first(), codes(&f)), (1, 5, vec![EN_SCROLL]));
        let seen = f.drawn_texts(h);
        assert!(seen[0].2.starts_with("fgh"), "{seen:?}");
        assert_eq!((f.send(h, EM_SETFIRSTCHAR, 5, 0), codes(&f)), (1, vec![]), "it did not scroll");
        f.vkey(h, VK_RIGHT);
        assert_eq!(first(), 0, "back to the caret");
        for bad in [36, 0xFFFF] { assert_eq!((f.send(h, EM_SETFIRSTCHAR, bad, 0), first()), (0, 0)); }
        for style in [0, ES_AUTOSCROLL | ES_CENTER, ES_AUTOSCROLL | ES_RIGHT] {
            f.with(h, |w| w.style = WS_VISIBLE | style);
            assert_eq!(f.send(h, EM_SETFIRSTCHAR, 5, 0), 0, "{style:#x}");
        }
        // A third of the view at a time, the caret left in it.
        let w = |s: &str| 10 * s.len() as i32;
        let chars: Vec<char> = long.chars().collect();
        assert_eq!(pm_edit::scroll_a_third(&chars, 9, 0, 90, &w), 0, "still in view");
        assert_eq!(pm_edit::scroll_a_third(&chars, 10, 0, 90, &w), 4);
        assert_eq!(pm_edit::scroll_a_third(&chars, 3, 4, 90, &w), 0);
        assert_eq!(pm_edit::scroll_a_third(&chars, 10, 12, 90, &w), 7);
    }

    /// PM Reference, `ES_AUTOTAB`: a character added at the end that fills
    /// the field is a Tab too; one put or replaced in the middle is not.
    #[test]
    fn a_filled_field_acts_as_tab() {
        let tabs = |f: &Fixture| f.posted().iter().filter(|m| m.1 == WM_CHAR && m.3 == VK_TAB << WM_CHAR_VKEY_SHIFT).count();
        let (f, h) = field(ES_AUTOTAB, "");
        f.send(h, EM_SETTEXTLIMIT, 3, 0);
        f.type_text(h, "ab");
        assert_eq!(tabs(&f), 0);
        f.type_text(h, "c");
        assert_eq!(tabs(&f), 1);
        f.send(h, EM_SETSEL, 1 | 2 << 16, 0);
        f.type_text(h, "x");
        assert_eq!((f.text(h).as_str(), tabs(&f)), ("axc", 0));
        f.with(h, |w| w.style &= !ES_AUTOTAB);
        f.vkey(h, VK_END);
        f.vkey(h, VK_BACKSPACE);
        f.type_text(h, "c");
        assert_eq!(tabs(&f), 0);
    }

    /// PM Reference, *WM_CHAR (in Entry Fields)*: Ctrl+Delete deletes to the
    /// end of the field.
    #[test]
    fn ctrl_delete_deletes_to_the_end() {
        let (f, h) = field(0, "one two");
        let ctrl_del = || f.send(h, WM_CHAR, KC_VIRTUALKEY | KC_CTRL, VK_DELETE << WM_CHAR_VKEY_SHIFT);
        f.send(h, EM_SETSEL, 3 | 3 << 16, 0);
        codes(&f);
        assert_eq!((ctrl_del(), f.text(h).as_str(), codes(&f)), (1, "one", vec![EN_CHANGE]));
        assert_eq!((ctrl_del(), codes(&f)), (1, vec![]), "nothing left");
    }

    /// `ENTRYFDATA`: the limit and selection a field starts with; data too
    /// short, or of another class, changes nothing.
    #[test]
    fn control_data_sets_the_limit_and_selection() {
        let (f, h) = field(0, "abcdef");
        let of = || f.with(h, |w| (w.text_limit, w.edit_anchor, w.edit_caret));
        let give = |words: &[u16]| {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            f.loader.guest_write_bytes(0x2000, &bytes).unwrap();
            f.loader.init_entry_field(h, GuestPtr::narrow(0x2000));
        };
        give(&[4, 9, 1, 2]);
        assert_eq!(of(), (0, 6, 6), "too short");
        give(&[12, 9, 1, 40]);
        assert_eq!(of(), (9, 1, 6));
        f.loader.init_entry_field(h, GuestPtr::narrow(0));
        assert_eq!(of(), (9, 1, 6));
        // The size its text takes, where made with -1.
        f.with(h, |w| { w.style |= ES_AUTOSIZE; (w.cx, w.cy) = (-1, 20); });
        f.loader.fit_new_control(h, (-1, 20));
        let (cx, cy) = f.with(h, |w| (w.cx, w.cy));
        assert!(cx > 2 * CONTROL_TEXT_INSET + 20 && cy == 20, "{cx} x {cy}");
    }
}
