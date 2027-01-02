// SPDX-License-Identifier: GPL-3.0-or-later

//! The items a list box (`WC_LISTBOX`) gets: `LM_INSERTITEM` and
//! `LM_INSERTMULTITEMS`. The other `LM_*` messages, its keys and its
//! painting are `pm_controls.rs`'s, its selection `pm_list.rs`'s.
//! Source: the PM Reference, *List Box Control Window Messages*.

use super::codepage::Collation;
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_controls::{CLASS_LISTBOX, MAX_LIST_ITEMS};
use super::pm_owner::{OwnerCall, OwnerCallKind};
use super::pm_types::OS2Window;
use super::we_exec::message_pointer;
use super::Loader;

/// Where new items go (`LM_INSERTITEM`'s sItemIndex, `LBOXINFO`'s
/// lItemIndex).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    End,
    At(usize),
    Sorted { descending: bool },
}

impl Place {
    /// `None` for a number that is no place in a list of `len` items.
    fn of(index: i32, len: usize) -> Option<Place> {
        match index {
            i if i == LIT_END as i32 => Some(Place::End),
            LIT_SORTASCENDING => Some(Place::Sorted { descending: false }),
            LIT_SORTDESCENDING => Some(Place::Sorted { descending: true }),
            i => usize::try_from(i).ok().filter(|&i| i <= len).map(Place::At),
        }
    }
}

/// Where `text` goes in the items of `win`, which are in `order`, the
/// sequence of `WinCompareStrings`: after the ones that compare equal.
fn sorted_place(items: &[String], text: &str, order: &Collation, descending: bool) -> usize {
    let key = order.key_of(text);
    items.partition_point(|t| {
        let other = order.key_of(t);
        if descending { other >= key } else { other <= key }
    })
}

/// Sort all items of `win`, their handles and selection with them; items
/// that compare equal keep their order.
fn sort_all(win: &mut OS2Window, order: &Collation, descending: bool) {
    let n = win.listbox_items.len();
    let keys: Vec<Vec<u8>> = win.listbox_items.iter().map(|t| order.key_of(t)).collect();
    let mut from: Vec<usize> = (0..n).collect();
    from.sort_by(|&a, &b| if descending { keys[b].cmp(&keys[a]) } else { keys[a].cmp(&keys[b]) });
    let mut to = vec![0; n];
    for (new, &old) in from.iter().enumerate() { to[old] = new; }
    let mut items = std::mem::take(&mut win.listbox_items);
    win.listbox_items = from.iter().map(|&i| std::mem::take(&mut items[i])).collect();
    if !win.item_handles.is_empty() {
        win.item_handles.resize(n, 0);
        win.item_handles = from.iter().map(|&i| win.item_handles[i]).collect();
    }
    win.listbox_sel.reordered(&to);
}

/// Put `texts` into `win` before item `at`: the items after them keep
/// their handles and selection.
fn insert_at(win: &mut OS2Window, at: usize, texts: Vec<String>) {
    let n = texts.len();
    if at < win.item_handles.len() { win.item_handles.splice(at..at, std::iter::repeat_n(0, n)); }
    if let Some((face, widest)) = &mut win.list_view.widest {
        *widest = texts.iter().map(|t| crate::gui::font::text_width(t, *face)).fold(*widest, i32::max);
    }
    win.listbox_items.splice(at..at, texts);
    win.listbox_sel.inserted(at, n);
}

impl Loader {
    /// `LM_INSERTITEM`: the text at mp2 as a new item at mp1 (a SHORT); a
    /// list that sorts does so as `WinCompareStrings` compares. Its index;
    /// `LIT_ERROR` for an index past the list or a text that cannot be
    /// read, `LIT_MEMERROR` for a full list.
    pub(super) fn listbox_insert_item(&self, hwnd: u32, mp1: u32, mp2: u32) -> u32 {
        let cp = self.window_codepage(hwnd);
        let Some(text) = self.given_text(message_pointer(2, mp2), cp) else { return LIT_ERROR as u32 };
        let index = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(win) = wm.get_window_mut(hwnd).filter(|w| w.class_name == CLASS_LISTBOX) else { return LIT_ERROR as u32 };
            let len = win.listbox_items.len();
            let Some(place) = Place::of(i32::from(mp1 as u16 as i16), len) else { return LIT_ERROR as u32 };
            if len >= MAX_LIST_ITEMS { return LIT_MEMERROR as u32; }
            let at = match place {
                Place::End => len,
                Place::At(at) => at,
                Place::Sorted { descending } => sorted_place(&win.listbox_items, &text, &Collation::of(cp), descending),
            };
            insert_at(win, at, vec![text]);
            at
        };
        self.items_inserted(hwnd, index);
        index as u32
    }

    /// `LM_INSERTMULTITEMS`: `ulItemCount` items of the `LBOXINFO` at mp1,
    /// their texts in the array of pointers at mp2, or empty ones without
    /// it. With a sort flag "the complete list is sorted after the items
    /// have been inserted". How many went in: up to the first text that
    /// cannot be read or the list's end; none for a structure that cannot
    /// be read or an index past the list.
    pub(super) fn listbox_insert_items(&self, hwnd: u32, mp1: u32, mp2: u32) -> u32 {
        let info = message_pointer(1, mp1);
        let (Some(index), Some(count)) = (self.read_at::<i32>(info), self.u32_at(info, 4)) else { return 0 };
        let len = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.listbox_items.len());
        let count = (count as usize).min(MAX_LIST_ITEMS.saturating_sub(len));
        let cp = self.window_codepage(hwnd);
        let array = message_pointer(2, mp2);
        // Pointers of the program's width.
        let step: u64 = if self.is_we() { 8 } else { 4 };
        let texts: Vec<String> = if array.is_null() { vec![String::new(); count] } else {
            (0..count as u64).map_while(|i| self.given_text(self.ptr_at(array, step * i)?, cp)).collect()
        };
        let count = texts.len();
        let first = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(win) = wm.get_window_mut(hwnd).filter(|w| w.class_name == CLASS_LISTBOX) else { return 0 };
            let len = win.listbox_items.len();
            // Another thread's items came in between.
            if len + count > MAX_LIST_ITEMS { return 0; }
            let Some(place) = Place::of(index, len) else { return 0 };
            let at = if let Place::At(at) = place { at } else { len };
            insert_at(win, at, texts);
            if let Place::Sorted { descending } = place { sort_all(win, &Collation::of(cp), descending); }
            at
        };
        if count > 0 || matches!(index, LIT_SORTASCENDING | LIT_SORTDESCENDING) { self.items_inserted(hwnd, first); }
        count as u32
    }

    /// List box `hwnd` got items, one of them now at `index`: drawn again,
    /// and the owner of an `LS_OWNERDRAW` one asked for their height, once
    /// for what comes in at one go (`pm_owner.rs`).
    fn items_inserted(&self, hwnd: u32, index: usize) {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let draws = wm.get_window(hwnd).is_some_and(|w| w.style & LS_OWNERDRAW != 0 && !w.listbox_items.is_empty());
            let measuring = wm.owner_calls.iter().any(|c| c.control == hwnd && matches!(c.kind, OwnerCallKind::MeasureList { .. }));
            if draws && !measuring {
                wm.queue_owner_call(OwnerCall { control: hwnd, kind: OwnerCallKind::MeasureList { index: index as u32 } });
            }
        }
        self.repaint_control(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_controls::tests::{fixture, Fixture};
    use super::*;

    const RECT: (i32, i32, i32, i32) = (10, 10, 200, 100);
    const TEXTS: u32 = 0x0030_0000;
    /// An address the program does not have.
    const NOWHERE: u32 = 0xE000_0000;

    fn put(f: &Fixture, n: u32, text: &str) -> u32 {
        let at = TEXTS + 0x100 * n;
        f.loader.guest_write_bytes(at, &[&super::super::codepage::cp_encode(text, 850)[..], &[0]].concat()).unwrap();
        at
    }

    fn items(f: &Fixture, h: u32) -> Vec<String> { f.with(h, |w| w.listbox_items.clone()) }

    /// PM Reference, `LM_INSERTITEM`: at the end, an index, or in the
    /// sequence of `WinCompareStrings`; LIT_ERROR for another index.
    #[test]
    fn an_item_goes_where_it_is_told() {
        let f = fixture();
        let list = f.add(CLASS_LISTBOX, 5, RECT, "");
        let add = |at: i32, n: u32, text: &str| f.send(list, LM_INSERTITEM, at as u32 & 0xFFFF, put(&f, n, text)) as i32;
        for (n, t) in ["banana", "Zebra", "apple", "Cherry", "älg"].iter().enumerate() { add(LIT_SORTASCENDING, n as u32, t); }
        assert_eq!(items(&f, list)[..4], ["apple", "banana", "Cherry", "Zebra"], "case does not count");
        assert_eq!(add(LIT_SORTASCENDING, 6, "BANANA"), 2, "after its equal");
        f.send(list, LM_DELETEALL, 0, 0);
        for (n, t) in ["b", "A", "c"].iter().enumerate() { add(LIT_SORTDESCENDING, n as u32, t); }
        assert_eq!(items(&f, list), ["c", "b", "A"]);
        assert_eq!((add(3, 1, "end"), add(0, 2, "first"), add(-1, 3, "last")), (3, 0, 5));
        for bad in [7, -4, -100] { assert_eq!(add(bad, 4, "x"), LIT_ERROR, "{bad}"); }
        assert_eq!(f.send(list, LM_INSERTITEM, 0, NOWHERE) as i32, LIT_ERROR);
        assert_eq!(items(&f, list).len(), 6);
        assert_eq!(f.send(list, LM_INSERTITEM, 0xFFFF, 0), 6, "no text is an empty one");
        // Another window collects none.
        let label = f.add("WC_STATIC", 6, RECT, "");
        for msg in [LM_INSERTITEM, LM_SELECTITEM, LM_QUERYSELECTION, LM_QUERYITEMCOUNT] {
            assert_eq!(f.send(label, msg, 0xFFFF, put(&f, 5, "x")), 0, "{msg:#x}");
        }
        assert!(items(&f, label).is_empty());
    }

    /// PM Reference, `LM_INSERTMULTITEMS`.
    #[test]
    fn many_items_go_in_at_once() {
        let f = fixture();
        let list = f.add(CLASS_LISTBOX, 5, RECT, "");
        let (info, array) = (0x2000, 0x2100);
        let insert = |at: i32, count: u32, texts: &[u32]| {
            f.loader.guest_write::<i32>(info, at).unwrap();
            f.loader.guest_write::<u32>(info + 4, count).unwrap();
            for (i, &p) in texts.iter().enumerate() { f.loader.guest_write::<u32>(array + 4 * i as u32, p).unwrap(); }
            f.send(list, LM_INSERTMULTITEMS, info, if texts.is_empty() { 0 } else { array })
        };
        let t: Vec<u32> = ["pear", "Fig", "apple", "date"].iter().enumerate().map(|(i, s)| put(&f, i as u32, s)).collect();
        assert_eq!(insert(LIT_END as i32, 2, &t[..2]), 2);
        f.send(list, LM_SETITEMHANDLE, 0, 77);
        f.send(list, LM_SELECTITEM, 0, 1);
        assert_eq!((insert(1, 1, &t[2..3]), items(&f, list)), (1, vec!["pear".into(), "apple".into(), "Fig".into()]));
        // Sorted as a whole, each item's handle and selection with it.
        assert_eq!(insert(LIT_SORTASCENDING, 1, &t[3..]), 1);
        assert_eq!(items(&f, list), ["apple", "date", "Fig", "pear"]);
        assert_eq!((f.send(list, LM_QUERYSELECTION, 0xFFFF, 0), f.send(list, LM_QUERYITEMHANDLE, 3, 0)), (3, 77));
        assert_eq!((insert(LIT_SORTDESCENDING, 0, &[]), items(&f, list)[0].as_str()), (0, "pear"), "only sorted");
        // Empty ones, before the others.
        assert_eq!((insert(0, 2, &[]), f.send(list, LM_QUERYITEMHANDLE, 2, 0)), (2, 77));
        // Up to a text that cannot be read; no place, no structure.
        assert_eq!(insert(LIT_END as i32, 3, &[t[0], NOWHERE, t[1]]), 1);
        assert_eq!((insert(99, 1, &t[..1]), f.send(list, LM_INSERTMULTITEMS, NOWHERE, 0)), (0, 0));
        assert_eq!(f.send(list, LM_QUERYITEMCOUNT, 0, 0), 7);
        // No more than a list holds.
        assert_eq!(insert(LIT_END as i32, u32::MAX, &[]) as usize, MAX_LIST_ITEMS - 7);
        assert_eq!(f.send(list, LM_INSERTITEM, 0xFFFF, t[0]) as i32, LIT_MEMERROR);
    }

    /// PM Reference, `LM_QUERYSELECTION` to `LM_SEARCHSTRING`: what a wrong
    /// or meaningless parameter answers.
    #[test]
    fn list_messages_answer_as_their_pages_say() {
        let f = fixture();
        let list = f.add(CLASS_LISTBOX, 5, RECT, "");
        for (n, t) in ["one", "two", "tüü"].iter().enumerate() { f.send(list, LM_INSERTITEM, 0xFFFF, put(&f, n as u32, t)); }
        let selected = |start: i32| f.send(list, LM_QUERYSELECTION, start as u32 & 0xFFFF, 0) as i32;
        assert_eq!(selected(0), LIT_NONE);
        assert_eq!(f.send(list, LM_SELECTITEM, 0, 0x1_0000), 0, "the flag is a USHORT: nothing to deselect");
        assert_eq!(f.send(list, LM_SELECTITEM, 0, 1), 1);
        assert_eq!((selected(LIT_FIRST), selected(0), selected(2), selected(LIT_CURSOR)), (0, 0, 0, 0), "a single selection's start is ignored");
        f.with(list, |w| w.style |= LS_MULTIPLESEL);
        f.send(list, LM_SELECTITEM, 2, 1);
        assert_eq!((selected(LIT_FIRST), selected(0), selected(2)), (0, 2, LIT_NONE));
        assert_eq!((f.send(list, LM_SELECTITEM, 1, 0), f.send(list, LM_SELECTITEM, 2, 0)), (0, 1));
        // Searching.
        let search = |flags: u32, start: i32, at: u32| f.send(list, LM_SEARCHSTRING, flags | (start as u32) << 16, at) as i32;
        let t = put(&f, 9, "t");
        assert_eq!((search(LSS_PREFIX, LIT_FIRST, t), search(LSS_PREFIX, 1, t)), (1, 2));
        assert_eq!(search(LSS_PREFIX | LSS_SUBSTRING, LIT_FIRST, t), LIT_ERROR);
        assert_eq!((search(LSS_PREFIX, 3, t), search(LSS_PREFIX, -5, t), search(LSS_PREFIX, -1, NOWHERE)), (LIT_ERROR, LIT_ERROR, LIT_ERROR));
        assert_eq!(f.send(list, LM_SETITEMTEXT, 0, NOWHERE), 0);
        assert_eq!(items(&f, list)[0], "one");
        // A text cut after a whole character, here of UTF-8.
        let hmq = f.with(list, |w| w.hmq);
        f.loader.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap().lock_or_recover().codepage = super::super::codepage::CP_UTF8;
        assert_eq!(f.send(list, LM_QUERYITEMTEXT, 2 | 5 << 16, 0x2000), 3);
        assert_eq!(f.loader.guest_read_bytes(0x2000, 4).unwrap(), "tü\0".as_bytes());
    }

    /// PM Reference, *WM_CHAR (in List Boxes)*: "if the list box displays
    /// seven items and item 1 is selected and positioned at the top, pressing
    /// the Page Down key causes item 8 to be selected and displayed at the
    /// top".
    #[test]
    fn a_page_is_as_many_items_as_are_seen() {
        let f = fixture();
        let list = f.add(CLASS_LISTBOX, 5, RECT, "");
        f.with(list, |w| w.listbox_items = (0..30).map(|i| i.to_string()).collect());
        let rows = super::super::pm_controls::rows_of(RECT.3, super::super::CONTROL_LINE_H) as u32;
        f.send(list, LM_SELECTITEM, 0, 1);
        let now = || (f.send(list, LM_QUERYSELECTION, 0xFFFF, 0), f.send(list, LM_QUERYTOPINDEX, 0, 0));
        f.vkey(list, VK_PAGEDOWN);
        assert_eq!(now(), (rows, rows));
        f.vkey(list, VK_PAGEUP);
        assert_eq!(now(), (0, 0));
        for _ in 0..30 { f.vkey(list, VK_PAGEDOWN); }
        assert_eq!(now(), (29, 30 - rows));
    }
}
