// SPDX-License-Identifier: GPL-3.0-or-later
//
// A help instance's messages that show no panel: what a program sets
// (title, libraries, tables, the window's size) and asks (HM_QUERY)
// after WinCreateHelpInstance. helpmgr.rs has those that show one.
//
// Behaviour follows the IBM PM Reference. Where a message's page names no
// error that fits, the one answered is Warpine's own choice (doc/unverified.md),
// as is the form of the help window's caption: OS/2's help window holds its
// panels as windows with titles of their own, Warpine's shows one at a time.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::helpmgr::{HelpInstance, HelpTable, PanelKey, MAX_PANEL_NAME};
use super::mutex_ext::MutexExt;
use super::pm_helpview::{Shows, ViewPage};
use super::pm_types::WindowManager;
use super::we_alias::{with_keeper, Keeper};
use super::we_exec::message_pointer;

/// `HELPINIT.fShowPanelId` and `HM_SET_SHOW_PANEL_ID`: the number of the
/// panel shown is not in the caption, is in it, or the other of the two.
const CMIC_HIDE_PANEL_ID: u32 = 0;
const CMIC_TOGGLE_PANEL_ID: u32 = 2;

// HM_QUERY: which window (the high word of its first parameter), and how
// HMQW_VIEWPORT names the panel (the low word).
const HMQW_COVERPAGE: u32 = 1;
const HMQW_INDEX: u32 = 2;
const HMQW_TOC: u32 = 3;
const HMQW_SEARCH: u32 = 4;
pub(super) const HMQW_VIEWPORT: u32 = 7;
const HMQW_OBJCOM_WINDOW: u32 = 8;
const HMQW_INSTANCE: u32 = 9;
const HMQW_ACTIVEVIEWPORT: u32 = 10;
const HMQW_GROUP_VIEWPORT: u32 = 0xF1;
const HMQW_RES_VIEWPORT: u32 = 0xF2;
const HMQW_USERDATA: u32 = 0xF3;
const HMQVP_NUMBER: u32 = 1;
const HMQVP_NAME: u32 = 2;
const HMQVP_GROUP: u32 = 3;

/// The smallest help window (Warpine's own): its menus and a few lines.
pub(super) const HELP_WINDOW_MIN_CX: i32 = 200;
pub(super) const HELP_WINDOW_MIN_CY: i32 = 160;

/// Whether `fl`, a `CMIC_*` value, shows the panel's number, which is
/// `shown` now.
pub(super) fn shows_panel_id(fl: u32, shown: bool) -> bool {
    match fl & 0xFFFF {
        CMIC_HIDE_PANEL_ID => false,
        CMIC_TOGGLE_PANEL_ID => !shown,
        _ => true,
    }
}

/// The caption of `inst`'s help window while it shows `page`: the title the
/// program gave the window, the page's, and its number if that is wanted.
pub(super) fn help_caption(inst: &HelpInstance, page: &ViewPage) -> String {
    let title = super::codepage::cp_decode(&page.title, page.codepage);
    let mut caption = match (inst.window_title.as_str(), title.as_str()) {
        ("", only) | (only, "") => only.to_string(),
        (window, page) if window == page => window.to_string(),
        (window, page) => format!("{window} - {page}"),
    };
    if let Shows::Panel { number: Some(n), .. } = page.shows && inst.shows_panel_id {
        caption.push_str(&format!(" [{n}]"));
    }
    caption
}

/// The window `HM_QUERY`'s first parameter asks for: its high word, or the
/// low one alone for the instance, as the samples of the PM Reference's
/// `Ddf…` pages ask for it.
pub(super) fn asked_for(mp1: u32) -> u32 { if mp1 == HMQW_INSTANCE { HMQW_INSTANCE } else { mp1 >> 16 } }

impl WindowManager {
    /// What the desktop window answers thread `tid`'s `HM_QUERY`: the help
    /// instance that waits for a text from the program, which finds it by climbing
    /// from its own window (the samples of the `Ddf…` pages); else 0.
    pub(super) fn help_asked_of_desktop(&self, tid: u32, mp1: u32) -> u32 {
        if asked_for(mp1) == HMQW_INSTANCE { self.help.ddf.asking(tid) } else { 0 }
    }

    /// Give help window `win` the caption of the page its viewer shows.
    pub(super) fn caption_help_window(&mut self, win: u32) {
        let Some(inst) = self.help.instance_of(win).and_then(|h| self.help.instance(h)) else { return };
        let Some(view) = self.help_view_of(win).and_then(|v| self.help_views.get(v)) else { return };
        let caption = help_caption(inst, &view.page);
        if let Some(w) = self.get_window_mut(win) { w.text = caption; }
        self.mark_dirty(win);
    }

    /// Help instance `help`'s help window and its viewer, while it is shown.
    fn shown_help(&self, help: u32) -> Option<(u32, u32)> {
        let win = self.help.help_window(help).filter(|&w| self.get_window(w).is_some_and(|w| w.visible))?;
        Some((win, self.help_view_of(win)?))
    }
}

impl super::Loader {
    /// Message `msg` for help instance `help`, when it is one of this file's:
    /// 0 for done, or an `HMERR_*` code; for `HM_QUERY` what was asked for.
    pub(super) fn help_instance_setting(&self, help: u32, msg: u32, mp1: u32, mp2: u32) -> Option<u32> {
        Some(match msg {
            HM_LOAD_HELP_TABLE => self.help_add_table(help, HelpTable::Resource { id: mp1 & 0xFFFF, hmod: mp2 }),
            HM_CREATE_HELP_TABLE => match self.help_table_word(help, message_pointer(1, mp1)) {
                Some(at) => self.help_add_table(help, HelpTable::Memory { at, hmod: 0 }),
                None => HMERR_HELPTABLE_UNDEFINE,
            },
            HM_SET_HELP_WINDOW_TITLE => match self.help_text(mp1) {
                Some(title) => self.help_change(help, |i| i.window_title = title),
                None => HMERR_NO_MEMORY,
            },
            HM_SET_SHOW_PANEL_ID => self.help_change(help, |i| i.shows_panel_id = shows_panel_id(mp1, i.shows_panel_id)),
            HM_REPLACE_HELP_FOR_HELP => {
                self.help_change(help, |i| i.using_help = mp1 as u16);
                0
            }
            HM_SET_HELP_LIBRARY_NAME => match self.help_text(mp1) {
                Some(names) if !names.trim().is_empty() => self.help_change(help, |i| i.library = names),
                _ => HMERR_OPEN_LIB_FILE,
            },
            HM_SET_COVERPAGE_SIZE => match self.read_rectl_at(message_pointer(1, mp1)) {
                Some(r) => self.help_resize(help, r.x_right.saturating_sub(r.x_left), r.y_top.saturating_sub(r.y_bottom)),
                None => HMERR_NO_MEMORY,
            },
            HM_QUERY => self.help_query(help, asked_for(mp1), mp1 & 0xFFFF, mp2),
            HM_SET_OBJCOM_WINDOW => {
                let mut before = 0;
                self.help_change(help, |i| before = std::mem::replace(&mut i.communicator, mp1));
                before
            }
            HM_SET_USERDATA => {
                let data = super::we_exec::message_value(2, mp2);
                u32::from(self.help_change(help, |i| i.user_data = data) == 0)
            }
            _ => return None,
        })
    }

    /// The string a message names in its first parameter; `None` for an
    /// address the program does not have.
    fn help_text(&self, mp1: u32) -> Option<String> {
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        self.given_text(message_pointer(1, mp1), cp)
    }

    /// The word instance `help` keeps for the help table at `at`: a WE
    /// program's in the reservation area by its stand-in (ADR-0213).
    fn help_table_word(&self, help: u32, at: GuestPtr) -> Option<u32> {
        let word = match at {
            GuestPtr::Narrow(a) => a,
            GuestPtr::Wide(va) => with_keeper(Keeper::Window(help), || self.alias_lower(va))?,
        };
        (word != 0).then_some(word)
    }

    fn help_add_table(&self, help: u32, table: HelpTable) -> u32 {
        self.help_change(help, |i| i.tables.push(table))
    }

    /// Change instance `help` as `f` does; its window's caption follows.
    fn help_change(&self, help: u32, f: impl FnOnce(&mut HelpInstance)) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(inst) = wm.help.instance_mut(help) else { return HMERR_HELP_INSTANCE_UNDEFINE };
        f(inst);
        if let Some(win) = wm.help.help_window(help) { wm.caption_help_window(win); }
        0
    }

    /// `HM_SET_COVERPAGE_SIZE`: instance `help`'s help window is `cx` by
    /// `cy`, now or when it is made; no smaller than its parts need and no
    /// larger than the desktop.
    fn help_resize(&self, help: u32, cx: i32, cy: i32) -> u32 {
        let (dw, dh) = desktop_size();
        let fit = |v: i32, least: i32, most: u32| v.min(most as i32).max(least);
        let (cx, cy) = (fit(cx, HELP_WINDOW_MIN_CX, dw), fit(cy, HELP_WINDOW_MIN_CY, dh));
        let win = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(inst) = wm.help.instance_mut(help) else { return HMERR_HELP_INSTANCE_UNDEFINE };
            inst.size = (cx, cy);
            wm.help.help_window(help)
        };
        if let Some(win) = win {
            let (x, y) = self.shared.window_mgr.lock_or_recover().get_window(win).map_or((0, 0), |w| (w.x, w.y));
            // It stays on the desktop with its title bar, which is at the
            // top: a taller window moves down.
            let on = |v: i32, size: i32, all: u32| v.min((all as i32).saturating_sub(size)).max(0);
            self.set_window_pos(win, 0, on(x, cx, dw), on(y, cy, dh), cx, cy, SWP_SIZE | SWP_MOVE);
            self.lay_out_help_window(win);
        }
        0
    }

    /// `HM_QUERY`: window `which` of instance `help`, 0 for one it has not.
    /// The one viewer shows the contents, the index and the search results
    /// as it does a panel, so it is their window while it does.
    fn help_query(&self, help: u32, which: u32, by: u32, mp2: u32) -> u32 {
        let Some((win, view, page, library, group)) = ({
            let wm = self.shared.window_mgr.lock_or_recover();
            match which {
                HMQW_INSTANCE => return help,
                HMQW_USERDATA => {
                    let data = wm.help.instance(help).map_or(0, |i| i.user_data);
                    super::we_exec::note_whole_result(data);
                    return data as u32;
                }
                HMQW_OBJCOM_WINDOW => return wm.help.instance(help).map_or(0, |i| i.communicator),
                _ => {}
            }
            wm.shown_help(help).and_then(|(win, view)| {
                let page = &wm.help_views.get(view)?.page;
                Some((win, view, page.shows, page.library.clone(), page.window.group))
            })
        }) else { return 0 };
        let shown = |is: bool| if is { view } else { 0 };
        let (toc, number) = match page {
            Shows::Panel { toc, number } => (Some(toc), number),
            _ => (None, None),
        };
        match (which, by) {
            (HMQW_COVERPAGE, _) => win,
            (HMQW_ACTIVEVIEWPORT, _) => view,
            (HMQW_INDEX, _) => shown(page == Shows::Index),
            (HMQW_TOC, _) => shown(page == Shows::Contents),
            (HMQW_SEARCH, _) => shown(page == Shows::Results),
            (HMQW_RES_VIEWPORT, _) if mp2 == view => number.map_or(0, u32::from),
            (HMQW_GROUP_VIEWPORT, _) if mp2 == view => group.map_or(0, u32::from),
            (HMQW_VIEWPORT, HMQVP_GROUP) => shown(group.is_some() && self.read_at::<u16>(message_pointer(2, mp2)) == group),
            (HMQW_VIEWPORT, HMQVP_NUMBER) => shown(number.is_some() && self.read_at::<u16>(message_pointer(2, mp2)) == number),
            (HMQW_VIEWPORT, HMQVP_NAME) => {
                let named = self.cstr_at(message_pointer(2, mp2), MAX_PANEL_NAME)
                    .and_then(|name| self.help_panel(help, &PanelKey::Name(name)).ok());
                shown(named.is_some_and(|p| p.library == library && toc.is_some() && p.shows.toc() == toc))
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(title: &[u8], number: Option<u16>) -> ViewPage {
        ViewPage { title: title.to_vec(), codepage: 850, shows: Shows::Panel { toc: 0, number }, ..Default::default() }
    }

    #[test]
    fn the_caption_names_the_window_the_page_and_its_number() {
        let mut inst = HelpInstance::default();
        assert_eq!(help_caption(&inst, &page(b"Folders", Some(120))), "Folders");
        inst.window_title = "Shell".into();
        assert_eq!(help_caption(&inst, &page(b"Folders", Some(120))), "Shell - Folders");
        assert_eq!(help_caption(&inst, &page(b"Shell", None)), "Shell", "not twice");
        assert_eq!(help_caption(&inst, &page(b"", None)), "Shell");
        inst.shows_panel_id = true;
        assert_eq!(help_caption(&inst, &page(b"Folders", Some(120))), "Shell - Folders [120]");
        assert_eq!(help_caption(&inst, &page(b"Folders", None)), "Shell - Folders", "a panel without one");
    }

    #[test]
    fn the_panel_id_is_shown_hidden_and_toggled() {
        assert!(!shows_panel_id(CMIC_HIDE_PANEL_ID, true));
        assert!(shows_panel_id(1, false));
        assert!(shows_panel_id(CMIC_TOGGLE_PANEL_ID, false) && !shows_panel_id(CMIC_TOGGLE_PANEL_ID, true));
    }
}
