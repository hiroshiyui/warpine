// SPDX-License-Identifier: GPL-3.0-or-later
//! `WM_NEXTMENU` (PM Programming Reference; ADR-0249): the arrow keys went
//! past an end of a menu, and its owner names the menu that comes next. A
//! frame answers with its system menu for its menu bar, and with its menu
//! bar for its system menu.
//!
//! Warpine's own choices, where the pages are silent (unverified):
//! * with no other menu the keys go round in the menu bar, and do nothing
//!   in the system menu of a frame without one; where the owner names none
//!   the system menu is closed;
//! * the next menu is entered at its first item, or at its last one when
//!   the keys went past the beginning, with its pull-down open;
//! * a menu that is no frame's menu bar or system menu is not entered, and
//!   counts as none.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_menubar::{ended_mode, MenuMode};
use super::pm_owner::{OwnerCall, OwnerCallKind, OwnerSetup};
use super::Loader;

pub const WM_NEXTMENU: u32 = 0x004E;

/// Whether key `vk` in menu mode `old`, which led to `new`, went past an
/// end of the menu bar: `Some(true)` past its beginning.
pub(super) fn past_an_end(old: MenuMode, new: MenuMode, vk: u32) -> Option<bool> {
    if !new.sub.is_empty() { return None; }
    match vk {
        // (Left in a cascade closes it, in the same item.)
        VK_LEFT if old.sub.is_empty() && new.item >= old.item => Some(true),
        VK_RIGHT if new.item <= old.item => Some(false),
        _ => None,
    }
}

impl Loader {
    /// Ask the owner of `menu`, whose end the keys went past, for the next.
    pub(super) fn ask_next_menu(&self, menu: u32, previous: bool) {
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall { control: menu, kind: OwnerCallKind::NextMenu { previous } });
    }

    /// The owner call of [`Self::ask_next_menu`]: to the owner itself, a
    /// frame for its menus. One without a procedure answers as a frame.
    pub(super) fn next_menu_setup(&self, menu: u32, previous: bool) -> OwnerSetup {
        let (owner, wnd_proc) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let owner = wm.notify_target(menu);
            (owner, wm.own_proc(owner))
        };
        let (mp1, mp2) = (menu, u32::from(previous));
        if wnd_proc == 0 {
            let next = self.frame_default_message(owner, WM_NEXTMENU, mp1, mp2).unwrap_or(0);
            self.enter_next_menu(menu, previous, next);
            return OwnerSetup::Skip;
        }
        OwnerSetup::Call { wnd_proc, owner, msg: WM_NEXTMENU, mp1, mp2, block: Vec::new(), hps: 0 }
    }

    /// The owner named `next`: the menu left is `menu`.
    pub(super) fn enter_next_menu(&self, menu: u32, previous: bool, next: u32) {
        let (from_bar, next_bar, next_system) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let frame = wm.find_frame_for_hwnd(next);
            // (As the keys find it: `frame_menu_bar`.)
            let of = |h: u32| wm.find_child_by_id(h, FID_MENU).unwrap_or(0);
            (of(wm.find_frame_for_hwnd(menu)) == menu,
             (next != 0 && of(frame) == next).then_some(next),
             (next != 0 && wm.find_child_by_id(frame, FID_SYSMENU) == Some(next)).then_some(frame))
        };
        if let Some(frame) = next_system {
            if from_bar { self.set_menu_mode(menu, None); }
            self.frame_syscommand(frame, SC_SYSMENU, CMDSRC_MENU);
            return;
        }
        // Round in the bar itself when there is no other.
        let Some(bar) = next_bar.or(from_bar.then_some(menu)) else { return };
        let dropped = self.menu_mode(menu).is_none_or(|m| m.row.is_some());
        let mode = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(bar).and_then(|w| ended_mode(&w.menu_items, previous, dropped))
        };
        if from_bar && bar != menu { self.set_menu_mode(menu, None); }
        if mode.is_some() { self.set_menu_mode(bar, mode); }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_menubar::Path;
    use super::*;

    #[test]
    fn the_keys_leave_a_bar_at_its_ends() {
        let at = |item, sub: &[usize]| MenuMode { item, row: Some(0), sub: Path::of(sub) };
        assert_eq!(past_an_end(at(0, &[]), at(2, &[]), VK_LEFT), Some(true));
        assert_eq!(past_an_end(at(2, &[]), at(0, &[]), VK_RIGHT), Some(false));
        assert_eq!(past_an_end(at(0, &[]), at(0, &[]), VK_RIGHT), Some(false), "the only item");
        assert_eq!(past_an_end(at(0, &[]), at(1, &[]), VK_RIGHT), None);
        assert_eq!(past_an_end(at(1, &[]), at(0, &[]), VK_LEFT), None);
        assert_eq!(past_an_end(at(1, &[]), at(1, &[0]), VK_RIGHT), None, "a cascade opens");
        assert_eq!(past_an_end(at(1, &[0]), at(1, &[]), VK_LEFT), None, "and closes");
        assert_eq!(past_an_end(at(2, &[0]), at(0, &[]), VK_RIGHT), Some(false), "from a cascade on");
        assert_eq!(past_an_end(at(0, &[]), at(0, &[]), VK_DOWN), None);
    }
}
