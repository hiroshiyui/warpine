// SPDX-License-Identifier: GPL-3.0-or-later

//! What an MLE asks its owner (PM Programming Reference, `WM_CONTROL` in
//! *Multiline Entry Fields*; ADR-0249):
//!
//! * `MLN_MARGIN` for a mouse message in the margins, the strips between
//!   its border and its text: TRUE takes the message, else it goes to the
//!   nearest point of the text. A press the owner leaves to the MLE begins
//!   a drag, and of that there is no question until the button is up.
//! * `MLN_SEARCHPAUSE` while `MLM_SEARCH` looks for a text: TRUE stops it.
//!
//! Warpine's own choices (unverified):
//! * the margins are as wide as the text's inset from the border. Where an
//!   MLE without a scroll bar ends, they end;
//! * a drag that began in the text is no margin's event either;
//! * the pauses come after every [`SEARCH_PAUSE`] characters, in a long
//!   text after every sixteenth of it, not by the
//!   clock ("the interval … is implementation-dependent"): a search takes
//!   milliseconds here, and a program sees the same pauses each time;
//! * an owner without a procedure of the program's is asked nothing.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::pm_controls::{edit_pos_at, mouse_pos, CLASS_MLE};
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::{ApiResult, Loader, MutexExt, CONTROL_TEXT_INSET};

/// The characters searched between two `MLN_SEARCHPAUSE`, in a text of
/// less than [`MOST_PAUSES`] times as many.
pub(super) const SEARCH_PAUSE: usize = 0x1_0000;
/// The most pauses in a longer one: each begins the search anew.
const MOST_PAUSES: usize = 16;

/// The margin of a text area `cx` × `cy` whose bottom is at `y` that the
/// point is in (`MLFMARGIN_*`). The corners belong to the sides.
fn margin_at((y, cx, cy): (i32, i32, i32), (px, py): (i32, i32)) -> Option<u32> {
    let inset = CONTROL_TEXT_INSET;
    if !(0..cx).contains(&px) || !(y..y + cy).contains(&py) { return None; }
    if px < inset { return Some(MLFMARGIN_LEFT); }
    if px >= cx - inset { return Some(MLFMARGIN_RIGHT); }
    if py < y + inset { return Some(MLFMARGIN_BOTTOM); }
    (py >= y + cy - inset).then_some(MLFMARGIN_TOP)
}

/// Whether `msg` begins a drag in an MLE; ends it.
fn presses(msg: u32) -> bool { matches!(msg, WM_BUTTON1DOWN | WM_BUTTON1DBLCLK) }

fn releases(msg: u32) -> bool { msg == WM_BUTTON1UP }

/// Where a search of a text goes, in the order it goes there.
pub(super) type Ranges = [std::ops::Range<usize>; 2];

/// `ranges` up to `distance` characters from their start.
pub(super) fn cut_ranges([first, second]: Ranges, distance: usize) -> Ranges {
    let rest = distance.saturating_sub(first.len()).min(second.len());
    [first.start..first.end.min(first.start.saturating_add(distance)), second.start..second.start + rest]
}

/// The point `distance` characters after the start of `ranges`.
pub(super) fn point_at([first, second]: &Ranges, distance: usize) -> usize {
    if distance <= first.len() { first.start + distance } else { (second.start + distance - first.len()).min(second.end) }
}

/// As [`point_at`], with the beginning of the range it lies in before it.
pub(super) fn stopped_at(ranges: &Ranges, distance: usize) -> (usize, usize) {
    let first = distance <= ranges[0].len();
    (ranges[usize::from(!first)].start, point_at(ranges, distance))
}

impl Loader {
    /// The window and procedure of MLE `hwnd`'s owner and its own id, when
    /// the owner can be asked from here.
    fn mle_asks(&self, hwnd: u32) -> Option<(u32, u32, u32, u32)> {
        let tid = super::interrupt::current_vcpu()?;
        if super::pm_dialog::in_builtin_step() { return None; }
        self.mle_asks_for(tid, hwnd)
    }

    /// As [`Self::mle_asks`], by a chain of thread `tid`.
    fn mle_asks_for(&self, tid: u32, hwnd: u32) -> Option<(u32, u32, u32, u32)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let owner = wm.notify_target(hwnd);
        let pfn = wm.get_window(owner).filter(|_| owner != hwnd)?.pfn_wp;
        (pfn != 0).then_some((tid, owner, pfn, wm.get_window(hwnd)?.id))
    }

    /// A mouse message for MLE `hwnd`, of height `cy`: the owner's first when
    /// it lies in a margin. `None`: the MLE handles it.
    pub(super) fn mle_margin_message(&self, hwnd: u32, msg: u32, (mp1, mp2): (u32, u32)) -> Option<ApiResult> {
        let at = mouse_pos(mp1);
        let (margin, near) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let (held, face) = (wm.pressed_control == hwnd, self.control_face(&wm, hwnd));
            let w = wm.get_window_mut(hwnd)?;
            // Asked already, and left to the MLE.
            if std::mem::take(&mut w.mle.margin_answered) {
                w.mle.margin_drag |= presses(msg);
                return None;
            }
            // A new press: the one before it is over, though its release went
            // elsewhere (to a window that took the capture).
            if presses(msg) { w.mle.margin_drag = false; }
            let dragging = w.mle.margin_drag || held;
            if releases(msg) { w.mle.margin_drag = false; }
            if dragging { return None; }
            let [(_, y, cx, cy), ..] = super::pm_mle::mle_layout(w.style, w.cx, w.cy);
            let margin = margin_at((y, cx, cy), at)?;
            (margin, edit_pos_at(w, true, face, w.cy, at))
        };
        let (tid, owner, pfn, id) = self.mle_asks(hwnd)?;
        // MLEMARGSTRUCT: afMargins and usMouMsg, USHORTs, and iptNear.
        let block = vec![margin | (msg << 16), near as u32];
        let step = CallStep::send_block(pfn, owner, WM_CONTROL, (MLN_MARGIN << 16) | (id & 0xFFFF), block);
        Some(self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::MleMargin { hwnd, msg, mp1, mp2 })))
    }

    /// The owner answered `MLN_MARGIN`.
    pub(super) fn mle_margin_answered(&self, hwnd: u32, msg: u32, (mp1, mp2): (u32, u32), taken: bool) -> ChainEnd {
        if taken { return ChainEnd::Return(1); }
        let there = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd).filter(|w| w.class_name == CLASS_MLE)
            .map(|w| w.mle.margin_answered = true).is_some();
        if !there { return ChainEnd::Return(0); }
        let result = self.dispatch_builtin_control(hwnd, msg, mp1, mp2);
        // For this message only, whoever answered it.
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd) { w.mle.margin_answered = false; }
        super::helpmgr::chain_end(result)
    }

    /// `MLM_SEARCH` to MLE `hwnd`: the owner is asked at each pause that
    /// comes before a match.
    pub(super) fn mle_search_message(&self, hwnd: u32, flags: u32, data: GuestPtr) -> ApiResult {
        self.mle_search_on(hwnd, flags, data, 0, self.mle_asks(hwnd))
    }

    /// The search goes on after `searched` characters; `owner` is whom it
    /// asks.
    fn mle_search_on(&self, hwnd: u32, flags: u32, data: GuestPtr, searched: usize, owner: Option<(u32, u32, u32, u32)>) -> ApiResult {
        let len = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.text.len());
        let distance = searched.saturating_add(SEARCH_PAUSE.max(len / MOST_PAUSES));
        let pause = self.mle_search_passes(hwnd, flags, data, distance).and_then(|at| Some((at, owner?)));
        let Some((at, (tid, owner, pfn, id))) = pause else { return ApiResult::Normal(self.mle_search(hwnd, flags, data, None)) };
        let step = CallStep::send(pfn, owner, WM_CONTROL, (MLN_SEARCHPAUSE << 16) | (id & 0xFFFF), at as u32);
        self.start_chain(CallChain::new(tid, vec![step], false, ChainThen::MleSearch { hwnd, flags, data, searched: distance }))
    }

    /// The owner answered `MLN_SEARCHPAUSE` after `searched` characters, in
    /// a chain of thread `tid`.
    pub(super) fn mle_search_answered(&self, tid: u32, (hwnd, flags, data): (u32, u32, GuestPtr), searched: usize, stop: bool) -> ChainEnd {
        let there = self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_some_and(|w| w.class_name == CLASS_MLE);
        if !there { return ChainEnd::Return(0); }
        if stop { return ChainEnd::Return(self.mle_search(hwnd, flags, data, Some(searched))); }
        super::helpmgr::chain_end(self.mle_search_on(hwnd, flags, data, searched, self.mle_asks_for(tid, hwnd)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::interrupt::{begin_call, end_call};
    use super::super::pm_controls::tests::{fixture, Fixture};
    use super::*;

    /// `f` as a call of the main thread's.
    fn run_as_vcpu(f: impl FnOnce()) {
        begin_call(super::super::threads::MAIN_TID, false);
        f();
        end_call();
    }

    const RECT: (i32, i32, i32, i32) = (10, 10, 200, 80);
    /// A procedure of the program's, which these tests never run.
    const PROC: u32 = 0x1_2340;

    fn mle(f: &Fixture, text: &str) -> u32 {
        let h = f.add(CLASS_MLE, 7, RECT, text);
        let owner = f.loader.shared.window_mgr.lock_or_recover().notify_target(h);
        f.with(owner, |w| w.pfn_wp = PROC);
        h
    }

    fn at(x: i32, y: i32) -> u32 { (x as u32 & 0xFFFF) | ((y as u32) << 16) }

    /// The `WM_CONTROL` a chain begins with: its code, the words of its
    /// block and its mp2.
    fn asked(r: &ApiResult) -> Option<(u32, Vec<u32>, u32)> {
        let ApiResult::CallChain(c) = r else { return None };
        match c.steps.front()? {
            CallStep::Guest { proc_addr: PROC, args, block, .. } if args[1] == WM_CONTROL => Some((args[2] >> 16, block.clone(), args[3])),
            _ => None,
        }
    }

    #[test]
    fn margins_have_their_sides_to_the_corners() {
        let m = |x, y| margin_at((0, 100, 50), (x, y));
        assert_eq!((m(0, 25), m(99, 25), m(50, 0), m(50, 49)),
                   (Some(MLFMARGIN_LEFT), Some(MLFMARGIN_RIGHT), Some(MLFMARGIN_BOTTOM), Some(MLFMARGIN_TOP)));
        assert_eq!((m(0, 0), m(99, 49)), (Some(MLFMARGIN_LEFT), Some(MLFMARGIN_RIGHT)), "the corners are the sides'");
        assert_eq!((m(50, 25), m(-1, 25), m(50, 50)), (None, None, None));
    }

    #[test]
    fn mln_margin_asks_the_owner_first() {
        let f = fixture();
        let h = mle(&f, "abc\ndef");
        run_as_vcpu(|| {
            let r = f.loader.dispatch_builtin_control(h, WM_BUTTON1DOWN, at(1, 40), 0);
            let (code, block, _) = asked(&r).expect("the owner is asked");
            assert_eq!((code, block[0]), (MLN_MARGIN, MLFMARGIN_LEFT | (WM_BUTTON1DOWN << 16)));
            assert!(block[1] <= 7, "the nearest point of the text");
            assert!(f.loader.shared.window_mgr.lock_or_recover().pressed_control != h, "nothing done yet");
            // TRUE: the owner took it. FALSE: as in the text, and the drag
            // that begins is the MLE's.
            assert!(matches!(f.loader.mle_margin_answered(h, WM_BUTTON1DOWN, (at(1, 40), 0), true), ChainEnd::Return(1)));
            assert!(f.loader.shared.window_mgr.lock_or_recover().pressed_control != h);
            assert!(matches!(f.loader.mle_margin_answered(h, WM_BUTTON1DOWN, (at(1, 40), 0), false), ChainEnd::Return(1)));
            assert_eq!(f.loader.shared.window_mgr.lock_or_recover().pressed_control, h);
            assert!(asked(&f.loader.dispatch_builtin_control(h, WM_MOUSEMOVE, at(1, 42), 0)).is_none());
            assert!(asked(&f.loader.dispatch_builtin_control(h, WM_BUTTON1UP, at(1, 42), 0)).is_none());
            assert!(asked(&f.loader.dispatch_builtin_control(h, WM_MOUSEMOVE, at(1, 42), 0)).is_some(), "asked again");
            assert!(asked(&f.loader.dispatch_builtin_control(h, WM_MOUSEMOVE, at(60, 40), 0)).is_none(), "in the text");
            // A drag whose release another window got: the next press asks.
            f.loader.mle_margin_answered(h, WM_BUTTON1DOWN, (at(1, 40), 0), false);
            f.loader.shared.window_mgr.lock_or_recover().pressed_control = 0;
            assert!(asked(&f.loader.dispatch_builtin_control(h, WM_BUTTON1DOWN, at(1, 40), 0)).is_some());
        });
    }

    #[test]
    fn ranges_are_cut_where_a_search_stops() {
        let r = || [10..20, 0..5];
        assert_eq!((cut_ranges(r(), 4), cut_ranges(r(), 12), cut_ranges(r(), 99)), ([10..14, 0..0], [10..20, 0..2], r()));
        assert_eq!((point_at(&r(), 4), point_at(&r(), 10), point_at(&r(), 12)), (14, 20, 2));
    }

    #[test]
    fn mln_searchpause_asks_during_a_long_search() {
        use super::super::pm_mle::tests::{search_data, SEARCH_AT};
        let f = fixture();
        let text = format!("{}needle", "x".repeat(SEARCH_PAUSE * 2 + 100));
        let h = mle(&f, &text);
        search_data(&f, "needle", None, (0, -1));
        let start = || f.loader.guest_read::<i32>(SEARCH_AT + 16);
        run_as_vcpu(|| {
            let r = f.loader.dispatch_builtin_control(h, MLM_SEARCH, 0, SEARCH_AT);
            assert_eq!(asked(&r), Some((MLN_SEARCHPAUSE, vec![], SEARCH_PAUSE as u32)));
        });
        // The rest is no call of the thread's any more.
        let answered = |searched, stop| f.loader.mle_search_answered(super::super::threads::MAIN_TID, (h, 0, GuestPtr::narrow(SEARCH_AT)), searched, stop);
        let ChainEnd::Next(c) = answered(SEARCH_PAUSE, false) else { panic!("asked again") };
        assert_eq!(asked(&ApiResult::CallChain(c)), Some((MLN_SEARCHPAUSE, vec![], 2 * SEARCH_PAUSE as u32)));
        run_as_vcpu(|| {
            // Stopped: not found, and how far it came.
            assert!(matches!(answered(2 * SEARCH_PAUSE, true), ChainEnd::Return(0)));
            assert_eq!(start(), Some(2 * SEARCH_PAUSE as i32 - 5), "a needle may have begun there");
            // The match comes before the next pause.
            assert!(matches!(answered(2 * SEARCH_PAUSE, false), ChainEnd::Return(1)));
            assert_eq!(start(), Some(2 * SEARCH_PAUSE as i32 + 100));
            // A short text has no pause.
            f.with(h, |w| w.text = "a needle".into());
            search_data(&f, "needle", None, (0, -1));
            assert!(matches!(f.loader.dispatch_builtin_control(h, MLM_SEARCH, 0, SEARCH_AT), ApiResult::Normal(1)));
        });
    }
}
