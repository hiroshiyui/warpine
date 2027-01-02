// SPDX-License-Identifier: GPL-3.0-or-later
//! What the user can choose in a help window: the push buttons of its
//! control area (`:ctrl.`, `:pbutton.`, `ctrlarea=`) and its menu bar,
//! Warpine's or the program's own (`HELPINIT.idActionBar`), ADR-0254.
//!
//! The control area is a strip at the bottom of the help window, its push
//! buttons in rows from the left. Only a library that defines one, or a
//! program with a tutorial, has one: the menu bar has the same commands.
//!
//! A program's own bar has the command values of IBM's `HMTAILOR.H` for
//! what the Help Manager does itself. Those Warpine's help window has are
//! done, its other ones are shown disabled, and any other value is the
//! program's: `HM_ACTIONBAR_COMMAND`.
//!
//! Unverified, Warpine's own: where the area is and how it looks, that it
//! is left out when nobody defines it, and what Back and Forward mean (the
//! panel before and after in the contents).

use super::constants::*;
use super::helpmgr::PanelKey;
use super::ipf_file::{self as ipf, Controls, DEFAULT_CONTROLS, NO_CONTROLS, OWN_BUTTONS};
use super::mutex_ext::MutexExt;
use super::pm_types::{MenuItem, WindowManager};
use super::{ApiResult, Loader};
use crate::gui::font::{self, FontSpec};
use crate::texts;

// The predefined push buttons' numbers (<pmhelp.h>, CTRL_*_ID). A group of
// a help file counts the first seven in this order.
const CTRL_PREVIOUS: u16 = 1;
const CTRL_SEARCH: u16 = 2;
const CTRL_PRINT: u16 = 3;
const CTRL_INDEX: u16 = 4;
const CTRL_CONTENTS: u16 = 5;
const CTRL_BACK: u16 = 6;
const CTRL_FORWARD: u16 = 7;
const CTRL_TUTORIAL: u16 = 0xFF;
/// The default control area of a help window.
const DEFAULT_BUTTONS: [u16; 5] = [CTRL_PREVIOUS, CTRL_SEARCH, CTRL_PRINT, CTRL_INDEX, CTRL_TUTORIAL];

/// The first push button's window id, and how many a page has at most
/// (Warpine's own).
const FIRST_BUTTON_ID: u32 = 0x4000;
const MAX_BUTTONS: usize = 64;
/// A push button's height, its least width, the space at its text's sides,
/// and the space between two.
const BUTTON_CY: i32 = 24;
const BUTTON_MIN_CX: i32 = 60;
const BUTTON_PAD: i32 = 12;
const BUTTON_GAP: i32 = 4;

/// The command values of a program's own menu bar (`HMTAILOR.H`).
const IDM_SEARCH: u16 = 0x7F01;
const IDM_PRINT: u16 = 0x7F02;
const IDM_TOC: u16 = 0x7F23;
const IDM_PREVIOUS: u16 = 0x7F29;
const IDM_USING_HELP: u16 = 0x7F31;
const IDM_GENERAL_HELP: u16 = 0x7F32;
const IDM_KEYS_HELP: u16 = 0x7F33;
const IDM_HELP_INDEX: u16 = 0x7F34;
const IDM_TUTORIAL: u16 = 0x7F37;
/// Those of the Help Manager that Warpine's help window has nothing for:
/// IDM_VIEWPORT, IDM_CLIP_COPY, IDM_CLIP_CF, IDM_CLIP_AF, IDM_LIBRARIES,
/// IDM_VIEWPAGES, and IDM_OPTION_EXPLEVEL to IDM_OPTION_COLALL.
const IDM_NOT_HERE: [u16; 11] = [0x7F05, 0x7F11, 0x7F12, 0x7F13, 0x7F14, 0x7F21, 0x7F24, 0x7F25, 0x7F26, 0x7F27, 0x7F28];

/// A push button: its number (`res=`) and text, `~` before the mnemonic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    pub res: u16,
    pub text: String,
}

/// What a menu choice or a push button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Previous,
    Search,
    Print,
    Contents,
    Index,
    Using,
    General,
    Keys,
    Tutorial,
    Back,
    Forward,
}

impl Command {
    /// What the predefined push button `res` does.
    fn of_button(res: u16) -> Option<Command> {
        Some(match res {
            CTRL_PREVIOUS => Command::Previous,
            CTRL_SEARCH => Command::Search,
            CTRL_PRINT => Command::Print,
            CTRL_INDEX => Command::Index,
            CTRL_CONTENTS => Command::Contents,
            CTRL_BACK => Command::Back,
            CTRL_FORWARD => Command::Forward,
            CTRL_TUTORIAL => Command::Tutorial,
            _ => return None,
        })
    }

    /// What the choice `id` of a program's own bar does, if it is one of
    /// the Help Manager's.
    fn of_own_bar(id: u16) -> Option<Command> {
        Some(match id {
            IDM_SEARCH => Command::Search,
            IDM_PRINT => Command::Print,
            IDM_TOC => Command::Contents,
            IDM_PREVIOUS => Command::Previous,
            IDM_USING_HELP => Command::Using,
            IDM_GENERAL_HELP => Command::General,
            IDM_KEYS_HELP => Command::Keys,
            IDM_HELP_INDEX => Command::Index,
            IDM_TUTORIAL => Command::Tutorial,
            _ => return None,
        })
    }
}

/// The predefined push button `res`.
fn own_button(res: u16) -> Option<Control> {
    let text = match res {
        CTRL_PREVIOUS => texts::HELP_PREVIOUS,
        CTRL_SEARCH => texts::HELP_SEARCH,
        CTRL_PRINT => texts::HELP_PRINT,
        CTRL_INDEX => texts::HELP_SHOW_INDEX,
        CTRL_CONTENTS => texts::HELP_SHOW_CONTENTS,
        CTRL_BACK => texts::HELP_BACK,
        CTRL_FORWARD => texts::HELP_FORWARD,
        CTRL_TUTORIAL => texts::HELP_TUTORIAL,
        _ => return None,
    };
    Some(Control { res, text: text.shown().into() })
}

/// The push buttons of a page whose control area is `area` (`None`: the
/// cover page's) in a file with `controls`, whose text is in `codepage`.
fn page_controls(controls: &Controls, area: Option<u16>, codepage: u32, has_tutorial: bool) -> Vec<Control> {
    let group = match area.unwrap_or(controls.cover) {
        NO_CONTROLS => return Vec::new(),
        DEFAULT_CONTROLS if has_tutorial => return DEFAULT_BUTTONS.into_iter().filter_map(own_button).collect(),
        DEFAULT_CONTROLS => return Vec::new(),
        n => n as usize - 1,
    };
    let buttons = controls.groups.get(group).map(Vec::as_slice).unwrap_or_default();
    buttons.iter().take(MAX_BUTTONS).filter_map(|&n| match n.checked_sub(OWN_BUTTONS) {
        None => own_button(n + 1),
        Some(author) => controls.buttons.get(author as usize)
            .map(|b| Control { res: b.res, text: super::codepage::cp_decode(&b.text, codepage) }),
    }).collect()
}

/// A program's own bar as the help window shows it: the choices it has
/// nothing for disabled.
fn own_bar(mut items: Vec<MenuItem>) -> Vec<MenuItem> {
    for item in &mut items {
        if item.children.is_empty() && IDM_NOT_HERE.contains(&item.id) { item.attr |= MIA_DISABLED; }
        item.children = own_bar(std::mem::take(&mut item.children));
    }
    items
}

/// Where push buttons of the widths `widths` go in a strip `cx` wide, in
/// rows from the top: each one's `(x, row)`, and how many rows.
fn button_places(widths: &[i32], cx: i32) -> (Vec<(i32, i32)>, i32) {
    let (mut x, mut row) = (0, 0);
    let places = widths.iter().map(|w| {
        if x > 0 && x + w > cx { (x, row) = (0, row + 1); }
        let at = (x, row);
        x += w + BUTTON_GAP;
        at
    }).collect();
    (places, if widths.is_empty() { 0 } else { row + 1 })
}

fn button_width(text: &str) -> i32 {
    let (shown, _) = super::pm_dialog::mnemonic_label(text);
    (font::text_width(&shown, FontSpec::system()) + 2 * BUTTON_PAD).max(BUTTON_MIN_CX)
}

impl WindowManager {
    /// The push buttons of help window `win` in a strip `cx` wide: each
    /// one's window and `(x, y, cx, cy)` from the strip's lower-left
    /// corner, and the strip's height (0 without any).
    pub(super) fn help_button_places(&self, win: u32, cx: i32) -> (Vec<(u32, [i32; 4])>, i32) {
        let buttons = self.help_view_of(win).and_then(|v| self.help_views.get(v)).map(|v| v.buttons.as_slice()).unwrap_or_default();
        let widths: Vec<i32> = buttons.iter().map(|(h, _)| self.get_window(*h).map_or(0, |w| button_width(&w.text)).min(cx)).collect();
        let (places, rows) = button_places(&widths, cx);
        let step = BUTTON_CY + BUTTON_GAP;
        let placed = buttons.iter().zip(places).zip(&widths)
            .map(|((&(hwnd, _), (x, row)), &w)| (hwnd, [x, (rows - 1 - row) * step, w, BUTTON_CY])).collect();
        (placed, rows * step)
    }
}

impl Loader {
    /// The push buttons for a page of `library` whose heading names
    /// control area `area`.
    pub(super) fn help_page_controls(&self, help: u32, library: Option<&str>, area: Option<u16>) -> Vec<Control> {
        let has_tutorial = self.shared.window_mgr.lock_or_recover().help.instance(help).is_some_and(|i| !i.tutorial.is_empty());
        let data = library.and_then(|name| self.help_library(name));
        let controls = data.as_deref().map(|d| ipf::parse_controls(d).unwrap_or_default()).unwrap_or_default();
        page_controls(&controls, area, data.as_deref().map_or(0, ipf::text_codepage), has_tutorial)
    }

    /// `HM_CONTROL`'s own handling: push button `res` joins the control
    /// area of viewer `view`.
    pub(super) fn help_add_control(&self, view: u32, res: u16) {
        let win = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let win = wm.get_window(view).map_or(0, |w| w.parent);
            let hmq = wm.get_window(view).map_or(0, |w| w.hmq);
            let Some(v) = wm.help_views.get(view) else { return };
            let count = v.buttons.len();
            let Some(control) = v.page.controls.iter().find(|c| c.res == res).cloned().or_else(|| own_button(res)) else { return };
            if count >= MAX_BUTTONS || v.buttons.iter().any(|&(_, r)| r == res) { return; }
            let button = wm.create_window("WC_BUTTON".to_string(), win, hmq);
            if let Some(w) = wm.get_window_mut(button) {
                w.text = control.text;
                w.id = FIRST_BUTTON_ID + count as u32;
                w.owner = win;
                w.style = BS_PUSHBUTTON | BS_NOPOINTERFOCUS | WS_VISIBLE | WS_TABSTOP;
                w.visible = true;
            }
            if let Some(v) = wm.help_views.get_mut(view) { v.buttons.push((button, res)); }
            win
        };
        self.lay_out_help_window(win);
    }

    /// Viewer `view` of help window `win` shows another page: its push
    /// buttons go.
    pub(super) fn clear_help_controls(&self, win: u32, view: u32) {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(v) = wm.help_views.get_mut(view) else { return };
            let buttons = std::mem::take(&mut v.buttons);
            if buttons.is_empty() { return; }
            if buttons.iter().any(|&(h, _)| h == wm.focused_hwnd()) { wm.put_focus(view); }
            for (button, _) in buttons { wm.destroy_window(button); }
        }
        self.lay_out_help_window(win);
    }

    /// The push button whose `WM_COMMAND` has the value `id`, if it is one
    /// of viewer `view`'s: its number and window.
    pub(super) fn help_button(&self, view: u32, id: u32) -> Option<(u16, u32)> {
        let at = id.checked_sub(FIRST_BUTTON_ID)?;
        self.shared.window_mgr.lock_or_recover().help_views.get(view)?.buttons.get(at as usize).map(|&(h, res)| (res, h))
    }

    /// What push button `res` does when the program leaves it to Warpine:
    /// nothing for an author's own.
    pub(super) fn help_button_acts(&self, tid: u32, view: u32, res: u16) -> ApiResult {
        match Command::of_button(res) {
            Some(command) => self.help_command(tid, view, command),
            None => ApiResult::Normal(0),
        }
    }

    /// The choice `id` of the program's own bar in viewer `view`'s window.
    pub(super) fn help_own_bar_command(&self, tid: u32, view: u32, id: u16) -> ApiResult {
        if let Some(command) = Command::of_own_bar(id) { return self.help_command(tid, view, command); }
        if IDM_NOT_HERE.contains(&id) { return ApiResult::Normal(0); }
        let help = self.shared.window_mgr.lock_or_recover().help_views.get(view).map_or(0, |v| v.instance);
        self.help_notify(tid, self.help_active(help, 0), HM_ACTIONBAR_COMMAND, u32::from(id), 0, 0)
    }

    /// The menu bar and accelerator table the program gave instance `help`
    /// for its help window (`HELPINIT`), those it has.
    pub(super) fn help_own_bar(&self, tid: u32, help: u32) -> (Option<Vec<MenuItem>>, Option<u32>) {
        let Some((hmod, bar, accel)) = self.shared.window_mgr.lock_or_recover().help.instance(help)
            .map(|i| (i.hmod_accel_action_bar, i.id_action_bar, i.id_accel_table)) else { return (None, None) };
        let items = (bar != 0).then(|| self.load_menu_resource(hmod, bar, tid)).flatten().map(own_bar);
        let table = (accel != 0).then(|| self.load_accel_table(hmod, accel)).flatten().filter(|&h| h != 0);
        (items, table)
    }

    /// The panel before or after the one viewer `view` shows, in the
    /// contents of its library.
    pub(super) fn help_neighbour(&self, view: u32, is_next: bool) -> Option<(String, u16)> {
        let (library, toc) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let page = &wm.help_views.get(view)?.page;
            (page.library.clone()?, page.shows.toc()?)
        };
        let data = self.help_library(&library)?;
        let header = ipf::parse_header(&data).ok()?;
        let entries = ipf::parse_toc(&data, &header).ok()?;
        let is_shown = |&i: &usize| !entries[i].hidden;
        let at = toc as usize;
        let to = if is_next { (at.saturating_add(1)..entries.len()).find(is_shown) } else { (0..at.min(entries.len())).rev().find(is_shown) };
        Some((library, u16::try_from(to?).ok()?))
    }

    /// The panel `key` names, for a link of a text the program made.
    pub(super) fn follow_help_key(&self, tid: u32, view: u32, key: &PanelKey, ret: u32) -> ApiResult {
        let help = self.shared.window_mgr.lock_or_recover().help_views.get(view).map_or(0, |v| v.instance);
        match self.help_panel(help, key) {
            Ok(panel) => self.show_help_page(tid, view, self.help_panel_page(&panel), ret),
            Err(code) => self.help_notify(tid, self.help_active(help, 0), HM_ERROR, code, 0, ret),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ipf_file::AuthorButton;

    fn numbers(c: &[Control]) -> Vec<u16> { c.iter().map(|c| c.res).collect() }

    #[test]
    fn a_page_has_its_groups_buttons_or_the_cover_pages() {
        let none = Controls::default();
        assert!(page_controls(&none, None, 850, false).is_empty(), "the menu bar has the commands");
        assert_eq!(numbers(&page_controls(&none, None, 850, true)), DEFAULT_BUTTONS);
        let file = Controls {
            buttons: vec![AuthorButton { res: 300, text: b"~\x94l".to_vec() }],
            groups: vec![vec![0, 6, 7], vec![4, 9]],
            cover: 1,
        };
        let cover = page_controls(&file, None, 850, true);
        assert_eq!(numbers(&cover), [CTRL_PREVIOUS, CTRL_FORWARD, 300]);
        assert_eq!(cover[2].text, "~öl");
        assert_eq!(numbers(&page_controls(&file, Some(2), 850, false)), [CTRL_CONTENTS], "no such author's button");
        assert!(page_controls(&file, Some(NO_CONTROLS), 850, true).is_empty());
        assert!(page_controls(&file, Some(9), 850, true).is_empty(), "no such group");
    }

    #[test]
    fn buttons_stand_in_rows() {
        assert_eq!(button_places(&[], 100), (vec![], 0));
        assert_eq!(button_places(&[40, 40, 40], 100), (vec![(0, 0), (44, 0), (0, 1)], 2));
        assert_eq!(button_places(&[200, 10], 100), (vec![(0, 0), (0, 1)], 2));
    }

    #[test]
    fn a_programs_bar_keeps_what_the_help_window_can_do() {
        let item = |id: u16, children: Vec<MenuItem>| MenuItem { id, children, ..Default::default() };
        let bar = own_bar(vec![item(0x7F00, vec![item(IDM_SEARCH, vec![]), item(0x7F05, vec![]), item(0x7F80, vec![])])]);
        let disabled: Vec<bool> = bar[0].children.iter().map(|i| i.attr & MIA_DISABLED != 0).collect();
        assert_eq!(disabled, [false, true, false]);
        assert!(bar[0].attr & MIA_DISABLED == 0);
        assert_eq!(Command::of_own_bar(IDM_TOC), Some(Command::Contents));
        assert_eq!(Command::of_own_bar(0x7F80), None);
    }
}
