// SPDX-License-Identifier: GPL-3.0-or-later
//! The values of `WM_SYSCOMMAND` a frame looks beyond itself for (PM
//! Programming Reference; ADR-0249): the next window, and help.
//!
//! Warpine's own choices, where the page is silent (unverified):
//! * the next main window (`SC_NEXT`) is the next one in the Window List
//!   the user can switch to, whichever program it is of;
//! * the next frame window (`SC_NEXTFRAME`) and the next one with the same
//!   owner (`SC_NEXTWINDOW`) are of this program, and the one at the bottom
//!   of them: asked again and again, each has its turn.

use super::constants::*;
use super::helpmgr::find_help_association;
use super::mutex_ext::MutexExt;
use super::pm_switch::{SWL_JUMPABLE, SWL_VISIBLE};
use super::pm_types::WindowManager;
use super::{ApiResult, Loader};

pub const SC_NEXT: u32 = 0x8005;
pub const SC_NEXTFRAME: u32 = 0x8009;
pub const SC_NEXTWINDOW: u32 = 0x8010;
pub const SC_HELPKEYS: u32 = 0x8012;
pub const SC_HELPINDEX: u32 = 0x8013;
pub const SC_HELPEXTENDED: u32 = 0x8014;

/// The next of `handles` after `current`, round to the first; the first
/// when `current` is none of them.
fn next_after(handles: &[u32], current: u32) -> Option<u32> {
    let at = handles.iter().position(|&h| h == current).map_or(0, |i| (i + 1) % handles.len());
    handles.get(at).copied().filter(|&h| h != current)
}

impl WindowManager {
    /// The frame `SC_NEXTFRAME` activates after `frame`, or `SC_NEXTWINDOW`
    /// (`owned`).
    fn next_frame_of(&self, frame: u32, owned: bool) -> Option<u32> {
        let owner = self.get_window(frame)?.owner;
        self.z_order.iter().copied().find(|&h| {
            h != frame && self.is_frame(h) && self.get_window(h).is_some_and(|w| {
                w.visible && w.style & (WS_DISABLED | WS_MINIMIZED) == 0 && (!owned || w.owner == owner)
            }) && !self.kept_from_input(h)
        })
    }
}

impl Loader {
    /// `WM_SYSCOMMAND(cmd)` in frame, client or dialog `hwnd`, when it is
    /// one of this module's.
    pub(super) fn outward_syscommand(&self, tid: u32, hwnd: u32, cmd: u32, mp2: u32) -> Option<ApiResult> {
        let help = match cmd {
            SC_NEXT => { self.next_main_window(tid, hwnd); return Some(ApiResult::Normal(0)); }
            SC_NEXTFRAME | SC_NEXTWINDOW => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let frame = wm.client_to_frame(hwnd);
                if let Some(next) = wm.next_frame_of(frame, cmd == SC_NEXTWINDOW) { wm.activate_frame(next, true); }
                return Some(ApiResult::Normal(0));
            }
            SC_HELPKEYS => HM_KEYS_HELP,
            SC_HELPINDEX => HM_HELP_INDEX,
            SC_HELPEXTENDED => HM_EXT_HELP,
            _ => return None,
        };
        let (instance, client) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let client = wm.frame_to_client.get(&hwnd).copied().filter(|&c| c != hwnd && wm.is_window(c));
            (find_help_association(&wm, wm.client_to_frame(hwnd)).map(|(_, help)| help), client)
        };
        Some(match (instance, client) {
            (Some(instance), _) => self.win_send_msg(tid, instance, help, 0, 0),
            (None, Some(client)) => self.win_send_msg(tid, client, WM_SYSCOMMAND, cmd.into(), mp2.into()), // values, by the message
            (None, None) => ApiResult::Normal(0),
        })
    }

    /// `SC_NEXT`: switch to the main window after `hwnd`'s in the Window
    /// List.
    fn next_main_window(&self, tid: u32, hwnd: u32) {
        let Ok(entries) = self.switch_entries(tid) else { return };
        let own = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.client_to_frame(hwnd)
        };
        let current = entries.iter().find(|(_, c)| c.hwnd == own || c.hwnd == hwnd).map_or(0, |&(h, _)| h);
        let handles: Vec<u32> = entries.iter()
            .filter(|(h, c)| *h == current || c.visibility & SWL_VISIBLE != 0 && c.jump & SWL_JUMPABLE != 0)
            .map(|&(h, _)| h).collect();
        if let Some(next) = next_after(&handles, current) { self.win_switch_to_program(tid, next); }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_hook::CallStep;
    use super::*;

    const TID: u32 = 1;

    /// Three frames of one program, the last on top and active.
    fn three_frames() -> (Loader, [u32; 3], u32) {
        let l = Loader::new_mock();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(TID, hmq);
        wm.register_class("App".into(), 0x1234, 0);
        let mut client = 0;
        let frames = [(); 3].map(|()| {
            let f = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            client = wm.create_window("App".into(), f, hmq);
            wm.frame_to_client.insert(f, client);
            wm.get_window_mut(f).unwrap().visible = true;
            wm.z_push_top(f);
            f
        });
        wm.start_active(frames[2]);
        drop(wm);
        (l, frames, client)
    }

    fn active(l: &Loader) -> u32 { l.shared.window_mgr.lock_or_recover().focused_hwnd() }

    #[test]
    fn each_frame_has_its_turn() {
        let (l, f, _) = three_frames();
        let go = |cmd| { let at = active(&l); let _ = l.def_window_proc(TID, at, WM_SYSCOMMAND, cmd, 0); active(&l) };
        assert_eq!([go(SC_NEXTFRAME), go(SC_NEXTFRAME), go(SC_NEXTFRAME)], [f[0], f[1], f[2]]);
        // With the same owner: f1 owns f0 and f2.
        for h in [f[0], f[2]] { l.shared.window_mgr.lock_or_recover().get_window_mut(h).unwrap().owner = f[1]; }
        assert_eq!([go(SC_NEXTWINDOW), go(SC_NEXTWINDOW)], [f[0], f[2]]);
        l.shared.window_mgr.lock_or_recover().get_window_mut(f[0]).unwrap().style |= WS_DISABLED;
        assert_eq!(go(SC_NEXTWINDOW), f[2], "a disabled one is passed by");
    }

    #[test]
    fn the_next_entry_goes_round() {
        assert_eq!(next_after(&[1, 2, 3], 1), Some(2));
        assert_eq!(next_after(&[1, 2, 3], 3), Some(1));
        assert_eq!(next_after(&[1, 2, 3], 9), Some(1), "one that is not there");
        assert_eq!(next_after(&[1], 1), None);
        assert_eq!(next_after(&[], 1), None);
    }

    #[test]
    fn help_goes_to_the_help_instance_or_the_client() {
        let (l, f, client) = three_frames();
        let sent = |r: ApiResult| match r {
            ApiResult::CallChain(c) => c.steps.iter().filter_map(|s| match s {
                CallStep::Guest { args, .. } => Some((args[0], args[1], args[2])),
                CallStep::Builtin { hwnd, msg, mp1, .. } => Some((*hwnd, *msg, *mp1)),
                _ => None,
            }).next_back(),
            ApiResult::Callback { hwnd, msg, mp1, .. } => Some((hwnd, msg, mp1 as u32)),
            _ => None,
        };
        assert_eq!(sent(l.def_window_proc(TID, f[2], WM_SYSCOMMAND, SC_HELPKEYS, 0)), Some((client, WM_SYSCOMMAND, SC_HELPKEYS)));
        assert_eq!(sent(l.def_window_proc(TID, client, WM_SYSCOMMAND, SC_HELPKEYS, 0)), None, "its client has seen it");
        let help = super::super::helpmgr::tests::an_instance(&l);
        assert!(l.shared.window_mgr.lock_or_recover().help.associate(f[2], help));
        // Without a library the instance reports to the window: no panel.
        let asked = sent(l.def_window_proc(TID, f[2], WM_SYSCOMMAND, SC_HELPEXTENDED, 0));
        assert!(asked.is_none_or(|(hwnd, msg, _)| hwnd != client || msg != WM_SYSCOMMAND), "{asked:x?}");
    }
}
