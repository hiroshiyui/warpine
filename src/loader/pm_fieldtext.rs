// SPDX-License-Identifier: GPL-3.0-or-later

//! What an entry field takes, and how typing goes in (PM Programming
//! Reference, *Entry Field Control Window Processing*; ADR-0249):
//!
//! * The text limit counts bytes in the codepage of the field's queue. With
//!   `ES_MIXED` every change between single-byte and double-byte characters
//!   counts one more, for the shift characters of an EBCDIC codepage.
//! * `ES_SBCS` and `ES_DBCS` fields take characters of one width only.
//! * In overtype mode a typed character replaces the one after the cursor.
//!   The mode is the system's (`SV_INSERTMODE`), of entry fields and MLEs
//!   alike; the Insert key and `EM_SETINSERTMODE` set it.
//!
//! Warpine's own choices, where the pages are silent (unverified):
//! * in the UTF-8 codepage a double-byte character is a wide one;
//! * what is pasted or set loses the characters an `ES_SBCS` or `ES_DBCS`
//!   field does not take, without a sound;
//! * the Insert key is taken by the field with the focus, whose owner hears
//!   `EN_INSERTMODETOGGLE`; an MLE has no such notification;
//! * without `ES_MARGIN` the field has neither border nor another place for
//!   its text;
//! * overtyping shows as a line under the character that is replaced. The
//!   MLE's page selects that character instead: then Backspace would delete
//!   it, and `MLM_QUERYSEL` tell of a selection nobody made.

use super::codepage::{cp_encode, CP_UTF8};
use super::constants::*;
use super::pm_controls::{is_edit_control, CLASS_ENTRYFIELD};
use super::pm_edit::EditBuffer;
use super::pm_types::WindowManager;
use super::{Loader, MutexExt};

/// The bits of an entry field's style that say which characters it takes.
const ES_KINDS: u32 = ES_MIXED;

/// Whether `ch` is a double-byte character in codepage `cp`.
fn is_double(ch: char, cp: u32) -> bool {
    if cp == CP_UTF8 { return super::vio_utf8::char_cells(ch) > 1; }
    cp_encode(ch.encode_utf8(&mut [0; 4]), cp).len() > 1
}

/// Whether an entry field of `style` takes `ch`.
pub(super) fn takes(style: u32, ch: char, cp: u32) -> bool {
    match style & ES_KINDS {
        ES_SBCS => !is_double(ch, cp),
        ES_DBCS => is_double(ch, cp),
        _ => true,
    }
}

/// `text` without what an entry field of `style` does not take.
pub(super) fn taken(style: u32, text: &str, cp: u32) -> String {
    text.chars().filter(|&ch| takes(style, ch, cp)).collect()
}

/// How much of the text limit `text` uses in an entry field of `style`.
pub(super) fn size(style: u32, text: &str, cp: u32) -> usize {
    let bytes = cp_encode(text, cp).len();
    if style & ES_KINDS != ES_MIXED { return bytes; }
    // "For every conversion from SBCS to DBCS there must be a corresponding
    // return": the text begins and ends with single-byte characters.
    let (mut shifts, mut before) = (0, false);
    for double in text.chars().map(|ch| is_double(ch, cp)).chain([false]) {
        shifts += usize::from(double != before);
        before = double;
    }
    bytes + shifts
}

/// The beginning of `text` that fits a limit of `limit` bytes.
pub(super) fn fit(style: u32, text: &str, limit: usize, cp: u32) -> String {
    // Longer texts use more, so the last one that fits is found by halves.
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
    let n = ends.partition_point(|&end| size(style, &text[..end], cp) <= limit);
    text[..ends[n.saturating_sub(1)]].to_string()
}

/// A character is about to be typed into `buf` in overtype mode: the one
/// after the cursor is selected, so that it is replaced. Not at the end of
/// a line, and not with a selection, which is replaced itself.
pub(super) fn overtype(buf: &mut EditBuffer) {
    let at = buf.caret();
    if !buf.has_selection() && buf.chars().get(at).is_some_and(|c| !matches!(c, '\r' | '\n')) {
        buf.set_selection(at, at + 1);
    }
}

/// Whether a `WM_CHAR` is the Insert key alone.
pub(super) fn is_insert_key(mp1: u32, mp2: u32) -> bool {
    mp1 & KC_VIRTUALKEY != 0 && mp1 & (KC_SHIFT | KC_CTRL | KC_ALT) == 0 && mp2 >> WM_CHAR_VKEY_SHIFT == VK_INSERT
}

impl WindowManager {
    /// Whether typing replaces what is there.
    pub(super) fn overtypes(&self) -> bool { self.sys_value(SV_INSERTMODE) == 0 }

    /// Whether the field of control `hwnd` has a border: an entry field's
    /// with `ES_MARGIN`, or as part of another control, whose own style says
    /// it (`SPBS_NOBORDER`). Other controls' have.
    pub(super) fn has_field_border(&self, hwnd: u32) -> bool {
        let Some(w) = self.get_window(hwnd).filter(|w| w.class_name == CLASS_ENTRYFIELD) else { return true };
        match self.spin_of(hwnd).and_then(|s| self.get_window(s)) {
            Some(spin) => spin.style & SPBS_NOBORDER == 0,
            None => w.style & ES_MARGIN != 0 || self.combo_of(hwnd).is_some(),
        }
    }
}

impl Loader {
    /// Set the system's insert mode (`insert`), and draw the field with the
    /// focus again, whose cursor shows it. What the mode was.
    pub(super) fn set_insert_mode(&self, insert: bool) -> bool {
        let (was, field) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let was = !wm.overtypes();
            wm.sys_values.insert(SV_INSERTMODE, i32::from(insert));
            (was, wm.focus_hwnd())
        };
        let edits = self.shared.window_mgr.lock_or_recover().get_window(field).is_some_and(|w| is_edit_control(&w.class_name));
        if was != insert && edits { self.repaint_control(field); }
        was
    }

    /// `EM_SETINSERTMODE` to entry field `hwnd`: whether it was insert mode.
    pub(super) fn entry_set_insert_mode(&self, hwnd: u32, insert: bool) -> u32 {
        let was = self.set_insert_mode(insert);
        self.repaint_control(hwnd);
        u32::from(was)
    }

    /// The Insert key in entry field or MLE `hwnd`.
    pub(super) fn insert_key(&self, hwnd: u32, multiline: bool) {
        let insert = self.shared.window_mgr.lock_or_recover().overtypes();
        self.set_insert_mode(insert);
        if !multiline { self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, EN_INSERTMODETOGGLE, hwnd); }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_controls::tests::{fixture, Fixture};
    use super::super::pm_controls::CLASS_MLE;
    use super::*;
    use crate::loader::CONTROL_FIELD_COLOR;

    /// Japanese, a double-byte codepage.
    const DBCS: u32 = 932;

    fn field(f: &Fixture, style: u32, text: &str) -> u32 {
        let h = f.add(CLASS_ENTRYFIELD, 5, (10, 10, 200, 25), text);
        f.with(h, |w| w.style = style | WS_VISIBLE);
        h
    }

    fn told(f: &Fixture) -> Vec<u32> {
        f.posted().into_iter().filter(|m| m.1 == WM_CONTROL).map(|m| m.2 >> 16).collect()
    }

    #[test]
    fn a_limit_counts_bytes_and_the_shifts_of_a_mixed_text() {
        let used = |style: u32, text: &str| size(style, text, DBCS);
        assert_eq!((used(ES_ANY, "abc"), used(ES_ANY, "a日本b")), (3, 6));
        assert_eq!((used(ES_MIXED, "abc"), used(ES_MIXED, "a日本b")), (3, 8), "from and to double-byte");
        assert_eq!((used(ES_MIXED, "a日"), used(ES_MIXED, "日"), used(ES_MIXED, "日a")), (5, 4, 5), "each shift has its return");
        assert_eq!(size(ES_ANY, "é日", CP_UTF8), 5);
        assert_eq!(fit(ES_ANY, "a日本b", 4, DBCS), "a日", "no half of a character");
        assert_eq!((fit(ES_ANY, "abc", 5, DBCS).as_str(), fit(ES_ANY, "abc", 0, DBCS).as_str()), ("abc", ""));
        let f = fixture();
        let h = field(&f, 0, "");
        assert_eq!(f.send(h, EM_SETTEXTLIMIT, 3, 0), 1);
        f.type_text(h, "abcd");
        assert_eq!(f.text(h), "abc", "typing stops at the limit");
    }

    #[test]
    fn a_field_takes_characters_of_its_width_only() {
        assert_eq!((taken(ES_SBCS, "a日b", DBCS), taken(ES_DBCS, "a日b", DBCS)), ("ab".into(), "日".into()));
        assert_eq!((taken(ES_MIXED, "a日b", DBCS), taken(ES_ANY, "a日b", DBCS)), ("a日b".into(), "a日b".into()));
        assert_eq!(taken(ES_SBCS, "é한", CP_UTF8), "é");
        // The fixture's codepage has no double-byte characters.
        let f = fixture();
        let h = field(&f, ES_DBCS, "");
        f.type_text(h, "x");
        assert_eq!(f.text(h), "", "refused");
        f.with(h, |w| (w.text, w.edit_anchor, w.edit_caret) = ("é".into(), 0, 1));
        assert!(f.loader.edit_clipboard(h, false, super::super::pm_controls::ClipboardCmd::Paste, true, "abc").is_none());
        assert_eq!(f.text(h), "é", "nothing of it is for the field: the selection stays");
        f.with(h, |w| (w.text, w.edit_anchor, w.edit_caret) = (String::new(), 0, 0));
        f.with(h, |w| w.style = ES_SBCS | WS_VISIBLE);
        f.type_text(h, "x");
        assert_eq!(f.text(h), "x");
    }

    #[test]
    fn typing_replaces_the_next_character_in_overtype_mode() {
        let f = fixture();
        let h = field(&f, 0, "abc");
        assert_eq!(f.send(h, EM_SETINSERTMODE, 0, 0), 1, "it was insert mode");
        f.with(h, |w| (w.edit_anchor, w.edit_caret) = (1, 1));
        f.type_text(h, "XYZ");
        assert_eq!((f.text(h).as_str(), f.caret(h)), ("aXYZ", 4), "at the end it is added");
        f.with(h, |w| (w.edit_anchor, w.edit_caret) = (0, 3));
        f.type_text(h, "-");
        assert_eq!(f.text(h), "-Z", "a selection is replaced as ever");
        assert_eq!((f.send(h, EM_SETINSERTMODE, 1, 0), f.send(h, EM_SETINSERTMODE, 1, 0)), (0, 1));
        f.type_text(h, "+");
        assert_eq!(f.text(h), "-+Z");
        // A line break is not replaced.
        let m = f.add(CLASS_MLE, 6, (10, 40, 200, 80), "ab\ncd");
        f.with(m, |w| (w.edit_anchor, w.edit_caret) = (1, 1));
        f.send(h, EM_SETINSERTMODE, 0, 0);
        f.type_text(m, "XY");
        assert_eq!(f.text(m), "aXY\ncd");
    }

    /// `ES_MARGIN`: "a border … around the control".
    #[test]
    fn a_field_has_a_border_with_es_margin() {
        let f = fixture();
        let h = field(&f, 0, "abc");
        let has = || f.loader.shared.window_mgr.lock_or_recover().has_field_border(h);
        let plain = f.drawn_fills(h, CONTROL_FIELD_COLOR);
        assert!(!has() && plain.iter().any(|&(x1, _, x2, _)| x2 - x1 == 199), "to its edges: {plain:?}");
        f.with(h, |w| w.style |= ES_MARGIN);
        assert!(has() && !f.drawn_fills(h, CONTROL_FIELD_COLOR).iter().any(|&(x1, _, x2, _)| x2 - x1 == 199));
    }

    #[test]
    fn the_insert_key_changes_the_mode_and_tells_the_owner() {
        let f = fixture();
        let h = field(&f, 0, "abc");
        told(&f);
        assert_eq!(f.vkey(h, VK_INSERT), 1);
        assert_eq!(told(&f), [EN_INSERTMODETOGGLE]);
        assert_eq!(f.loader.query_sys_value(SV_INSERTMODE), 0);
        assert_eq!(f.send(h, WM_CHAR, KC_VIRTUALKEY | KC_KEYUP, VK_INSERT << WM_CHAR_VKEY_SHIFT), 1, "its release is taken");
        assert_eq!(f.loader.query_sys_value(SV_INSERTMODE), 0);
        f.send(h, WM_CHAR, KC_VIRTUALKEY | KC_ALT, VK_INSERT << WM_CHAR_VKEY_SHIFT);
        assert_eq!(f.loader.query_sys_value(SV_INSERTMODE), 0, "with Alt it is another key");
        f.vkey(h, VK_INSERT);
        assert_eq!(f.loader.query_sys_value(SV_INSERTMODE), 1);
    }
}
