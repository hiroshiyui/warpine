// SPDX-License-Identifier: GPL-3.0-or-later

//! What of a window is to be seen: `WinQueryVisibleRegion`, and
//! `WinSetVisibleRegionNotify` with `WM_VRNDISABLED` and `WM_VRNENABLED`
//! (PM Reference).
//!
//! A window that asked for it is told when its visible region changes, or
//! goes elsewhere on the screen with it, and when `WinLockWindowUpdate`
//! holds and releases it: "drawing should be suspended", then "drawing can
//! resume", with whether the region is another one. Like a window's place
//! (`pm_place.rs`) that follows from comparing what it was told last with
//! what is so when a call ends, whatever the call was. A window of another
//! thread is told there ([`SentKind::Placed`]).
//!
//! [`SentKind::Placed`]: super::pm_remote::SentKind::Placed
//!
//! Warpine's own (unverified):
//! * each window on the desktop has a picture of its own, which a program
//!   draws into also where another window is over it: what is over a frame
//!   takes nothing from the region;
//! * siblings and children are left out by `WS_CLIPSIBLINGS` and
//!   `WS_CLIPCHILDREN`, as in what the window draws;
//! * both messages of a change come after it;
//! * a window that went elsewhere with the same region is told TRUE: where
//!   on the screen it may be drawn to is another place;
//! * a locked window's region is asked for as if it was not locked.

use std::collections::HashMap;

use super::constants::*;
use super::pm_region::rgn_value;
use super::pm_remote::{SentKind, SentMessage};
use super::pm_types::WindowManager;
use super::{ApiResult, Loader};
use crate::gui::region::{RRect, Region, SetOp};

/// The window's drawing is to stop: it is being changed or locked.
pub const WM_VRNDISABLED: u32 = 0x007E;
/// It may go on; mp1 whether the visible region is another one.
pub const WM_VRNENABLED: u32 = 0x007F;

/// What a window was told last.
#[derive(Debug, Clone, PartialEq)]
struct Told {
    /// Its bottom-left corner on the screen.
    at: (i32, i32),
    region: Region,
    locked: bool,
    /// Its thread has been woken to tell it.
    woken: bool,
}

/// The windows that asked to be told.
#[derive(Default)]
pub struct Watched(HashMap<u32, Told>);

impl Watched {
    pub fn len(&self) -> usize { self.0.len() }

    pub fn forget(&mut self, gone: &dyn Fn(&u32) -> bool) { self.0.retain(|h, _| !gone(h)); }
}

/// The messages that lead from `old` to `new`: each with its mp1.
fn messages(old: &Told, new: &Told) -> Vec<(u32, u32)> {
    let changed = (old.at, &old.region) != (new.at, &new.region);
    match (old.locked, new.locked) {
        // (A change under the lock is told when it ends.)
        (true, true) => Vec::new(),
        (true, false) => vec![(WM_VRNENABLED, u32::from(changed))],
        (false, true) => vec![(WM_VRNDISABLED, 0)],
        (false, false) if changed => vec![(WM_VRNDISABLED, 0), (WM_VRNENABLED, 1)],
        (false, false) => Vec::new(),
    }
}

impl WindowManager {
    /// What of window `hwnd` is to be seen, in its own coordinates: its
    /// rectangle within its parents' and the screen's, less what its styles
    /// leave out. Empty for one that is not shown.
    pub(super) fn visible_region(&self, hwnd: u32) -> Region {
        self.visible_at(hwnd).map_or_else(Region::empty, |(_, r)| r)
    }

    fn visible_at(&self, hwnd: u32) -> Option<((i32, i32), Region)> {
        let at = self.window_origin(hwnd)?;
        if !self.is_window_visible(hwnd) || self.minmax_state(self.find_frame_for_hwnd(hwnd)) & WS_MINIMIZED != 0 {
            return Some((at, Region::empty()));
        }
        let mut seen = RRect::new(0, 0, self.sys_value(SV_CXSCREEN), self.sys_value(SV_CYSCREEN));
        let mut h = hwnd;
        for _ in 0..super::pm_paint_style::MAX_ANCESTORS {
            let Some(w) = self.get_window(h) else { break };
            let (x, y) = self.window_origin(h)?;
            seen = RRect::new(seen.x0.max(x), seen.y0.max(y), seen.x1.min(x.saturating_add(w.cx)), seen.y1.min(y.saturating_add(w.cy)));
            if self.is_top_dialog(h) { break; }
            h = w.parent;
        }
        if seen.x0 >= seen.x1 || seen.y0 >= seen.y1 { return Some((at, Region::empty())); }
        let mut region = Region::rect(seen);
        region.offset(at.0.saturating_neg(), at.1.saturating_neg());
        let region = match self.style_clip(hwnd, None) {
            Some(own) => Region::combine(&region, &own, SetOp::And)?,
            None => region,
        };
        Some((at, region))
    }

    /// Whether `WinLockWindowUpdate` holds `hwnd`: it, a window it is in, or
    /// the desktop is locked.
    fn is_held(&self, hwnd: u32) -> bool {
        let mut h = hwnd;
        for _ in 0..super::pm_paint_style::MAX_ANCESTORS {
            if self.update_locked == 0 { return false; }
            if self.update_locked == h || self.update_locked == HWND_DESKTOP { return true; }
            match self.get_window(h) { Some(w) => h = w.parent, None => return false }
        }
        false
    }

    fn told_now(&self, hwnd: u32) -> Option<Told> {
        let (at, region) = self.visible_at(hwnd)?;
        Some(Told { at, region, locked: self.is_held(hwnd), woken: false })
    }

    /// `hwnd` is to be told of its visible region from now on, or no more.
    fn watch_region(&mut self, hwnd: u32, on: bool) {
        match self.told_now(hwnd).filter(|_| on) {
            // (Asked again: what it is owed stays owed.)
            Some(now) => { self.place.watched.0.entry(hwnd).or_insert(now); }
            None => { self.place.watched.0.remove(&hwnd); }
        }
        self.recount_places();
    }

    /// What the windows of queue `own` that asked are owed now, as `(window,
    /// message, mp1)`; they count as told. The threads of the others are
    /// woken to do the same.
    pub(super) fn owed_regions(&mut self, own: Option<u32>) -> Vec<(u32, u32, u32)> {
        if self.place.watched.0.is_empty() { return Vec::new(); }
        let mut windows: Vec<u32> = self.place.watched.0.keys().copied().collect();
        windows.sort_unstable();
        let mut owed = Vec::new();
        for hwnd in windows {
            let Some(mut now) = self.told_now(hwnd) else { continue };
            let queue = self.find_hmq_for_hwnd(hwnd);
            let Some(old) = self.place.watched.0.get(&hwnd) else { continue };
            if queue != own {
                if old.woken || messages(old, &now).is_empty() { continue; }
                // (No room in its queue: tried again at the next call.)
                let woken = queue.is_some_and(|q| self.queue_sent(q, SentMessage { id: None, hwnd, kind: SentKind::Placed }));
                if let Some(old) = self.place.watched.0.get_mut(&hwnd) { old.woken = woken; }
                continue;
            }
            let Some(old) = self.place.watched.0.get_mut(&hwnd) else { continue };
            owed.extend(messages(old, &now).into_iter().map(|(msg, mp1)| (hwnd, msg, mp1)));
            // What changes under the lock is compared with what was told.
            if now.locked { (now.at, now.region) = (old.at, old.region.clone()); }
            *old = now;
        }
        owed
    }
}

impl Loader {
    /// WinSetVisibleRegionNotify(HWND hwnd, BOOL fEnable) -> BOOL
    pub(super) fn win_set_visible_region_notify(&self, tid: u32, hwnd: u32, enable: bool) -> ApiResult {
        // Checked and acted on under one lock (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        wm.watch_region(hwnd, enable);
        ApiResult::Normal(1)
    }

    /// WinQueryVisibleRegion(HWND hwnd, HRGN hrgn) -> ULONG (`RGN_*`):
    /// region `hrgn`, made by a `GpiCreate…Region` call, becomes the
    /// window's visible region.
    pub(super) fn win_query_visible_region(&self, tid: u32, hwnd: u32, hrgn: u32) -> ApiResult {
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(RGN_ERROR) };
        let error = if wm.regions.get(hrgn).is_none() { Some(PMERR_INV_HRGN) }
            else if wm.clip_owner(hrgn).is_some() { Some(PMERR_HRGN_BUSY) } else { None };
        if let Some(e) = error {
            drop(wm);
            self.pm_error(tid, e);
            return ApiResult::Normal(RGN_ERROR);
        }
        let region = wm.visible_region(hwnd);
        let kind = rgn_value(region.complexity());
        let _ = wm.regions.set(hrgn, region); // it was there
        ApiResult::Normal(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::super::mutex_ext::MutexExt;
    use super::super::pm_error::error_id;
    use super::super::pm_paint_style::WS_CLIPSIBLINGS;
    use super::super::pm_hook::CallStep;
    use super::super::pm_place::tests::settled;
    use super::super::pm_win::tests::{call_pmwin, minmax_window};
    use super::super::vm_backend::mock::MockVcpu;
    use super::*;

    const QUERY: u32 = 1000;
    const NOTIFY: u32 = 1001;
    const LAST_ERROR: u32 = 753;

    fn call(loader: &Loader, ordinal: u32, args: &[u32]) -> u32 { call_pmwin(loader, &mut MockVcpu::new(), ordinal, args) }

    fn region(rects: &[(i32, i32, i32, i32)]) -> Region {
        Region::from_rects(&rects.iter().map(|&(a, b, c, d)| RRect::new(a, b, c, d)).collect::<Vec<_>>()).unwrap()
    }

    /// A standard window that is shown.
    fn shown_window(loader: &Loader) -> (u32, u32) {
        let (frame, client) = minmax_window(loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        for h in [frame, client] { wm.get_window_mut(h).unwrap().visible = true; }
        (frame, client)
    }

    /// A child of the client at `(x, y)`, 60 by 40.
    fn child(wm: &mut WindowManager, client: u32, x: i32, y: i32) -> u32 {
        let hmq = wm.find_hmq_for_hwnd(client).unwrap();
        let h = wm.create_window("App".into(), client, hmq);
        let w = wm.get_window_mut(h).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible, w.pfn_wp) = (x, y, 60, 40, true, 0x1234);
        h
    }

    #[test]
    fn the_visible_region_is_what_the_parents_and_the_styles_leave() {
        let loader = Loader::new_mock();
        let (_, client) = shown_window(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let a = child(&mut wm, client, -20, 10);
        assert_eq!(wm.visible_region(a), region(&[(20, 0, 60, 40)]), "left of its parent nothing is seen");
        let b = child(&mut wm, client, 10, 30);
        assert_eq!(wm.visible_region(a), region(&[(20, 0, 60, 40)]), "a sibling over it takes nothing by itself");
        wm.get_window_mut(a).unwrap().style |= WS_CLIPSIBLINGS;
        assert_eq!(wm.visible_region(a), region(&[(20, 0, 60, 20), (20, 20, 30, 40)]), "WS_CLIPSIBLINGS");
        wm.get_window_mut(b).unwrap().visible = false;
        assert_eq!(wm.visible_region(a), region(&[(20, 0, 60, 40)]));
        wm.get_window_mut(client).unwrap().visible = false;
        assert!(wm.visible_region(a).is_empty(), "nor one in a hidden window");
    }

    #[test]
    fn the_program_gets_the_region_in_one_of_its_own() {
        let loader = Loader::new_mock();
        let (_, client) = shown_window(&loader);
        let (a, hrgn) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            (child(&mut wm, client, 10, 10), wm.regions.create(Region::empty()).unwrap())
        };
        assert_eq!(call(&loader, QUERY, &[a, hrgn]), RGN_RECT);
        assert_eq!(**loader.shared.window_mgr.lock_or_recover().regions.get(hrgn).unwrap(), region(&[(0, 0, 60, 40)]));
        loader.shared.window_mgr.lock_or_recover().get_window_mut(a).unwrap().visible = false;
        assert_eq!(call(&loader, QUERY, &[a, hrgn]), RGN_NULL);
        for (args, error) in [([0xDEAD, hrgn], PMERR_INVALID_HWND), ([a, 0xDEAD], PMERR_INV_HRGN)] {
            assert_eq!(call(&loader, QUERY, &args), RGN_ERROR);
            assert_eq!(call(&loader, LAST_ERROR, &[MOCK_HAB]), error_id(SEVERITY_ERROR, error));
        }
        assert_eq!(call(&loader, NOTIFY, &[0xDEAD, 1]), 0);
        assert_eq!(call(&loader, LAST_ERROR, &[MOCK_HAB]), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    #[test]
    fn a_window_that_asked_is_told_of_every_change_once() {
        let loader = Loader::new_mock();
        let (frame, client) = shown_window(&loader);
        let a = child(&mut loader.shared.window_mgr.lock_or_recover(), client, 10, 10);
        settled(&mut loader.shared.window_mgr.lock_or_recover());
        let owed = || {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let own = wm.find_hmq_for_hwnd(client);
            wm.owed_regions(own)
        };
        let change = |f: &dyn Fn(&mut WindowManager)| { f(&mut loader.shared.window_mgr.lock_or_recover()); owed() };
        assert!(change(&|wm| wm.get_window_mut(a).unwrap().cx = 50).is_empty(), "nobody asked");
        assert_eq!(call(&loader, NOTIFY, &[a, 1]), 1);
        assert!(owed().is_empty(), "nothing changed since");
        let both = vec![(a, WM_VRNDISABLED, 0), (a, WM_VRNENABLED, 1)];
        assert_eq!(change(&|wm| wm.get_window_mut(a).unwrap().cx = 40), both, "sized");
        assert!(owed().is_empty(), "told once");
        assert_eq!(change(&|wm| wm.get_window_mut(frame).unwrap().x += 5), both, "its frame went elsewhere");
        assert_eq!(change(&|wm| wm.get_window_mut(client).unwrap().visible = false), both);
        // The lock: one message at its begin and one at its end, which says
        // what changed between them.
        assert_eq!(change(&|wm| wm.update_locked = client), [(a, WM_VRNDISABLED, 0)]);
        assert!(change(&|wm| wm.get_window_mut(client).unwrap().visible = true).is_empty(), "told when the lock ends");
        assert_eq!(change(&|wm| wm.update_locked = 0), [(a, WM_VRNENABLED, 1)]);
        assert_eq!(change(&|wm| wm.update_locked = HWND_DESKTOP), [(a, WM_VRNDISABLED, 0)]);
        assert_eq!(change(&|wm| wm.update_locked = 0), [(a, WM_VRNENABLED, 0)], "nothing changed");
        assert_eq!(call(&loader, NOTIFY, &[a, 0]), 1);
        assert!(change(&|wm| wm.get_window_mut(a).unwrap().cx = 30).is_empty(), "no longer asked for");
        // A window that is gone is not told.
        call(&loader, NOTIFY, &[a, 1]);
        loader.shared.window_mgr.lock_or_recover().destroy_window(a);
        assert!(owed().is_empty());
        assert_eq!(loader.shared.window_mgr.lock_or_recover().place.watched.len(), 0);
    }

    #[test]
    fn a_window_of_another_thread_is_told_there() {
        let loader = Loader::new_mock();
        let (_, client) = shown_window(&loader);
        let a = child(&mut loader.shared.window_mgr.lock_or_recover(), client, 10, 10);
        assert_eq!(call(&loader, NOTIFY, &[a, 1]), 1);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        settled(&mut wm);
        let (its, other) = (wm.find_hmq_for_hwnd(a), wm.create_mq(7));
        let waiting = |wm: &WindowManager| {
            let mq = wm.get_mq(its.unwrap()).unwrap();
            mq.lock_or_recover().sent.iter().filter(|s| s.kind == SentKind::Placed && s.hwnd == a).count()
        };
        assert!(wm.owed_regions(Some(other)).is_empty() && waiting(&wm) == 0, "nothing changed");
        wm.get_window_mut(a).unwrap().cx = 40;
        assert!(wm.owed_regions(Some(other)).is_empty(), "not by this thread");
        assert!(wm.owed_regions(Some(other)).is_empty());
        assert_eq!(waiting(&wm), 1, "woken once");
        assert_eq!(wm.owed_regions(its), [(a, WM_VRNDISABLED, 0), (a, WM_VRNENABLED, 1)]);
        wm.get_window_mut(a).unwrap().cx = 50;
        wm.owed_regions(Some(other));
        assert_eq!(waiting(&wm), 2, "and for the next change");
    }

    #[test]
    fn a_frames_go_where_its_messages_do() {
        let loader = Loader::new_mock();
        let (frame, client) = shown_window(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().pfn_wp = 0x4321;
        assert_eq!(call(&loader, NOTIFY, &[frame, 1]), 1);
        let notes = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            settled(&mut wm);
            wm.get_window_mut(frame).unwrap().cx += 5;
            wm.owed_places(0)
        };
        let [_, note] = notes[..] else { panic!("{}", notes.len()) };
        let Some(CallStep::Guest { proc_addr: 0x4321, args, .. }) = loader.place_step(note) else { panic!() };
        assert_eq!(args[..3], [client, WM_VRNENABLED, 1]);
    }
}
