// SPDX-License-Identifier: GPL-3.0-or-later

//! The page list of a new notebook (`BKS_TABBEDDIALOG`): "a popup menu that
//! lists all the pages in the notebook", shown when button 2 is clicked on
//! a tab or the border (PM Reference, *Notebook Controls*, *Page List*).
//!
//! - A major tab with more than one page has them in a submenu, its own
//!   page first.
//! - A page's entry is its minor tab's text, else its major tab's, else its
//!   status line's; without any it is blank.
//! - A choice turns to the page, as a click on its tab does: the owner is
//!   asked first.
//!
//! The choice comes back to the notebook as `WM_SYSCOMMAND` with the
//! entry's number, which it takes only while a list it showed is waiting
//! for it. TODO(unverified): that the top page is checked in the list.

use super::constants::*;
use super::pm_notebook::{NotebookState, Page, BKA_MAJOR, BKA_MINOR, BKA_STATUSTEXTON};
use super::pm_types::MenuItem;
use super::{Loader, MutexExt};

/// The most pages a list names, each by a number of its own.
const MAX_LISTED: usize = 0x7FFF;

/// What the list calls `page`.
fn entry_text(page: &Page) -> &str {
    if page.style & (BKA_MAJOR | BKA_MINOR) != 0 { &page.tab_text }
    else if page.style & BKA_STATUSTEXTON != 0 { &page.status }
    else { "" }
}

/// The page list of `pages` with page `top` on top: entry `n` (from 1) is
/// the page at `n - 1`.
fn page_list(pages: &[Page], top: u32) -> Vec<MenuItem> {
    let entry = |(i, p): (usize, &Page)| MenuItem {
        id: i as u16 + 1, style: MIS_TEXT | MIS_SYSCOMMAND, attr: if p.id == top { MIA_CHECKED } else { 0 },
        text: entry_text(p).to_string(), ..MenuItem::default()
    };
    let pages = &pages[..pages.len().min(MAX_LISTED)];
    let major = |p: &Page| p.style & BKA_MAJOR != 0;
    let (mut items, mut at) = (Vec::new(), 0);
    while at < pages.len() {
        let end = if major(&pages[at]) {
            pages[at + 1..].iter().position(major).map_or(pages.len(), |n| at + 1 + n)
        } else { at + 1 };
        let inside: Vec<MenuItem> = pages.iter().enumerate().take(end).skip(at).map(entry).collect();
        match <[MenuItem; 1]>::try_from(inside) {
            Ok([only]) => items.push(only),
            Err(children) => items.push(MenuItem {
                id: 0, style: MIS_TEXT | MIS_SUBMENU, text: entry_text(&pages[at]).to_string(), children, ..MenuItem::default()
            }),
        }
        at = end;
    }
    items
}

impl Loader {
    /// Button 2 was clicked at `at` on a tab or the border of notebook
    /// `hwnd` (`s`): show its page list there. FALSE without a desktop or
    /// pages.
    pub(super) fn show_page_list(&self, hwnd: u32, s: &NotebookState, at: (i32, i32)) -> bool {
        let items = page_list(&s.pages, s.top);
        if items.is_empty() { return false; }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some((x, y)) = wm.window_origin(hwnd) else { return false };
        let face = wm.menu_face(hwnd);
        let Some(tx) = wm.gui_tx.as_ref() else { return false };
        let request = crate::gui::message::PopupRequest {
            owner: hwnd, menu: 0, items, face, x: x.saturating_add(at.0), y: y.saturating_add(at.1),
            position_on_item: false, item: None, default: None, buttons: 1 | 2, button_down: false, drops_down: false,
        };
        if tx.send(crate::gui::GUIMessage::PopupMenu(request)).is_err() { return false; }
        if let Some(n) = wm.get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut()) { n.listed = s.pages.iter().take(MAX_LISTED).map(|p| p.id).collect(); }
        true
    }

    /// The page entry `n` of the last list of notebook `hwnd` stands for;
    /// the list is done with then.
    pub(super) fn listed_page(&self, hwnd: u32, n: u32) -> Option<u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let listed = &mut wm.get_window_mut(hwnd)?.notebook.as_deref_mut()?.listed;
        let page = listed.get((n as usize).checked_sub(1)?).copied()?;
        listed.clear();
        Some(page)
    }

    /// Other input reached notebook `hwnd`: its page list is closed.
    pub(super) fn page_list_closed(&self, hwnd: u32) {
        if let Some(n) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut()) { n.listed.clear(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: u32, style: u16, tab: &str, status: &str) -> Page {
        Page { id, style, data: 0, hwnd: 0, tab_text: tab.into(), status: status.into(), bitmap: 0, tab_color: None, dialog: None }
    }

    #[test]
    fn a_major_tab_of_several_pages_has_a_submenu() {
        let pages = [
            page(7, BKA_STATUSTEXTON, "no tab", "First of all"),
            page(8, BKA_MAJOR, "~Alone", ""),
            page(9, BKA_MAJOR | BKA_STATUSTEXTON, "Many", "status"),
            page(10, BKA_MINOR, "small", ""),
            page(11, 0, "", "not shown"),
            page(12, BKA_MAJOR, "Last", ""),
        ];
        let list = page_list(&pages, 10);
        let texts: Vec<(&str, usize)> = list.iter().map(|i| (i.text.as_str(), i.children.len())).collect();
        assert_eq!(texts, [("First of all", 0), ("~Alone", 0), ("Many", 3), ("Last", 0)]);
        let inside: Vec<(u16, &str)> = list[2].children.iter().map(|i| (i.id, i.text.as_str())).collect();
        assert_eq!(inside, [(3, "Many"), (4, "small"), (5, "")], "its own page first, a page without a text blank");
        assert_eq!(list[2].children[1].attr, MIA_CHECKED, "the top page");
        assert_eq!((list[0].id, list[3].id), (1, 6));
        assert!(page_list(&[], 0).is_empty());
    }
}
