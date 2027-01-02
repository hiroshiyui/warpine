// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `WinTrackRect` / `WinShowTrackRect` (PMWIN 890 / 882; ADR-0089):
//! tracking a rectangle with the pointer or the keyboard on the calling
//! thread (IBM *PM Programming Reference*).
//!
//! - **Input.** The call captures the pointer for the tracking window, so
//!   every move and button release reaches the thread's queue through the
//!   usual routing (`pm_input.rs`), and loops on that queue
//!   ([`super::Loader::take_message`]), taking only pointer and keyboard
//!   messages (`WM_MOUSEMOVE` .. `WM_CHAR`); other messages wait.
//!   - Pointer moves move the edges, counted from where the pointer was
//!     at the message the thread read last (`WinQueryMsgPos`), with the
//!     buttons as they were then (`WinGetKeyState`): a drag already
//!     queued still counts from its press.
//!   - Releasing the button that was down when the call began accepts (any
//!     release when none was), and so does Enter.
//!   - Esc cancels.
//!   - The arrows step by `cxKeyboard` / `cyKeyboard`.
//!   - The rectangle arithmetic is [`super::track::Tracker`].
//! - **Messages other programs send** the thread, and `WM_HITTEST` asks,
//!   run as `WinGetMsg` runs them; the call is then made again
//!   (`AfterSent::Rerun`) and finds its session, so it goes on. A session
//!   knows its call by the return address and the `TRACKINFO` pointer; a
//!   second `WinTrackRect` on the thread while one runs (from a window
//!   procedure) fails.
//! - **The outline** is the rectangle's border (`cxBorder` / `cyBorder`
//!   wide) inverted on `hps`, or on a PS of `hwnd` when `hps` is
//!   NULLHANDLE. Drawing it again removes it. `WinShowTrackRect(FALSE)` /
//!   `(TRUE)` hide and show it, counted. With `hwnd` = `HWND_DESKTOP` and no
//!   `hps`, the outline is the compositor's, over every frame
//!   (`desktop_outline`; ADR-0089 addendum 2026-12-17).
//! - **At the end** the outline goes, the capture goes back to the window
//!   that had it, and `rclTrack` holds the rectangle (the starting one
//!   after a cancel). Returns TRUE when accepted, FALSE when cancelled.

use super::guest_ptr::GuestPtr;
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_capture::Capture;
use super::pm_msgqueue::Taken;
use super::track::{Rectl, TrackInfo, Tracker, TI_RCL_TRACK, TRACKINFO_SIZE};
/// A `RECTL`'s size: four LONGs.
const RECTL_BYTES: usize = 16;
use super::ApiResult;
use crate::gui::surface::{DrawOp, Mix};
use log::debug;

/// A `WinTrackRect` in progress on one thread (a field of
/// `WindowManager`, by vCPU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackSession {
    /// The window the rectangle is in.
    pub hwnd: u32,
    /// The call: its return address and `TRACKINFO` pointer.
    call: (u32, GuestPtr),
    tracker: Tracker,
    /// The rectangle now.
    current: Rectl,
    /// Where the outline is drawn (0: nowhere), and whether Warpine made
    /// that presentation space.
    hps: u32,
    pub(super) own_ps: bool,
    border: (i32, i32),
    /// The outline drawn now.
    shown: Option<Rectl>,
    /// `WinShowTrackRect(FALSE)` calls not yet undone.
    hidden: u32,
    /// The window holding the capture for the tracking, and the one that
    /// held it before.
    capture: u32,
    prev_capture: Capture,
    /// The release that ends a pointer tracking (`WM_BUTTONnUP`; 0: any).
    end_on: u32,
    /// The call is being made again after a message the thread ran.
    resuming: bool,
    /// A frame's own tracking (`WM_TRACKFRAME`, ADR-0089 phase 2): the
    /// frame, moved and sized live as the rectangle changes (0: a
    /// `WinTrackRect`).
    pub frame: u32,
    /// The `TRACKINFO` block the frame is asked to fill
    /// (`WM_QUERYTRACKINFO`) before its tracking starts (0: none), and its
    /// answer once it returned.
    ask_block: u32,
    answered: Option<u32>,
}

/// `WinDefWindowProc`'s PMWIN ordinal: a frame's tracking goes on by the
/// call being made again (`AfterSent::Rerun`), as `WinTrackRect`'s does.
/// A subclass passing `WM_TRACKFRAME` on through `WrpBuiltinWindowProc`
/// has the same arguments.
pub(super) const ORD_WIN_DEF_WINDOW_PROC: u32 = 911;
/// `WinTrackRect`'s.
pub(super) const ORD_WIN_TRACK_RECT: u32 = 890;

/// The pointer-and-keyboard message range the tracking takes.
const TRACK_FIRST: u32 = WM_MOUSEMOVE;
const TRACK_LAST: u32 = WM_CHAR;

/// The button-release message for a button-down message, if it is one.
fn release_of(down: u32) -> Option<u32> {
    match down {
        WM_BUTTON1DOWN => Some(WM_BUTTON1UP),
        WM_BUTTON2DOWN => Some(WM_BUTTON2UP),
        WM_BUTTON3DOWN => Some(WM_BUTTON3UP),
        _ => None,
    }
}

/// The border strips of `r`, `b` wide, that together invert the outline
/// once: top and bottom full width, left and right between them; the
/// whole rectangle when the strips would overlap. Inclusive corners.
fn outline_strips(r: Rectl, b: (i32, i32)) -> Vec<(i32, i32, i32, i32)> {
    let (bx, by) = (b.0.max(1), b.1.max(1));
    if r.width() <= 0 || r.height() <= 0 {
        return Vec::new();
    }
    let (l, bo, ri, t) = (r.left, r.bottom, r.right.saturating_sub(1), r.top.saturating_sub(1));
    if r.width() <= bx.saturating_mul(2) || r.height() <= by.saturating_mul(2) {
        return vec![(l, bo, ri, t)];
    }
    vec![
        (l, t - by + 1, ri, t),
        (l, bo, ri, bo + by - 1),
        (l, bo + by, l + bx - 1, t - by),
        (ri - bx + 1, bo + by, ri, t - by),
    ]
}

impl super::pm_types::WindowManager {
    /// A press on subclassed frame `frame`'s chrome that its `WM_HITTEST`
    /// let through and that moves or sizes it (ADR-0089 phase 2): posted
    /// to the frame as `WM_TRACKFRAME(fs)`, stamped with the press at
    /// desktop point `at`, where the tracking counts from. False when the
    /// frame has no queue.
    pub fn post_track_frame(&self, frame: u32, fs: u32, at: (i32, i32)) -> bool {
        let Some(mq) = self.find_hmq_for_hwnd(frame).and_then(|h| self.get_mq(h)) else { return false };
        let mut q = mq.lock_or_recover();
        q.messages.push_back(super::pm_types::OS2Message {
            hwnd: frame, msg: WM_TRACKFRAME, mp1: fs, mp2: 0, time: super::stubs::ms_count().max(1),
            x: at.0, y: at.1, wide: None,
        });
        q.cond.notify_one();
        true
    }
}

impl TrackSession {
    /// Whether its call is being made again after a message the thread ran.
    pub(super) fn resuming(&self) -> bool { self.resuming }

    /// Whether its outline is the compositor's, on the desktop: a
    /// `WinTrackRect` there without a presentation space.
    pub(super) fn on_desktop(&self) -> bool {
        self.hwnd == HWND_DESKTOP && self.hps == 0 && self.frame == 0
    }
}

impl super::pm_types::WindowManager {
    /// Show the desktop's tracking outline as `strips`, or take it away
    /// when those are shown: inverting it again (round nine P5).
    pub(super) fn toggle_desktop_outline(&mut self, strips: Vec<(i32, i32, i32, i32)>) {
        self.desktop_outline = if self.desktop_outline.as_ref() == Some(&strips) { None } else { Some(strips) };
        self.desktop_outline_changed = true;
    }

    /// Take the desktop's tracking outline away.
    pub(super) fn clear_desktop_outline(&mut self) {
        if self.desktop_outline.take().is_some() { self.desktop_outline_changed = true; }
    }
}

impl super::Loader {
    /// Invert the outline of `r` on `hps`; for no PS, on the desktop when
    /// `desktop` (a `WinTrackRect` there, round nine P5: the compositor's
    /// outline, shown or taken away as inverting it again would), else
    /// nowhere.
    fn invert_outline(&self, desktop: bool, hps: u32, r: Rectl, border: (i32, i32)) {
        if hps == 0 {
            if desktop { self.shared.window_mgr.lock_or_recover().toggle_desktop_outline(outline_strips(r, border)); }
            return;
        }
        let Some(t) = self.ps_target(hps) else { return };
        for (x1, y1, x2, y2) in outline_strips(r, border) {
            self.draw_ps(&t, DrawOp::Box { x1, y1, x2, y2, color: 0, fill: true, mix: Mix::Invert });
        }
    }

    /// Show the session's outline at `r`, removing the old one (when it
    /// is not hidden).
    fn move_outline(&self, s: &mut TrackSession, r: Rectl) {
        if s.hidden == 0 {
            if let Some(old) = s.shown { self.invert_outline(s.on_desktop(), s.hps, old, s.border); }
            self.invert_outline(s.on_desktop(), s.hps, r, s.border);
            s.shown = Some(r);
        }
        // A frame's own tracking moves and sizes the frame as it goes, as
        // the frames Warpine tracks itself do (unverified: OS/2 drags an
        // outline).
        if s.frame != 0 && r != s.current { self.place_tracked_frame(s.frame, r); }
        s.current = r;
    }

    /// Put `frame` at desktop rectangle `r`.
    fn place_tracked_frame(&self, frame: u32, r: Rectl) {
        let _ = self.set_window_pos(frame, 0, r.left, r.bottom, r.width(), r.height(), SWP_MOVE | SWP_SIZE);
    }

    /// Frame `frame`'s rectangle on the desktop.
    fn frame_rectl(&self, frame: u32) -> Option<Rectl> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(frame)?;
        Some(Rectl { left: w.x, bottom: w.y, right: w.x.saturating_add(w.cx), top: w.y.saturating_add(w.cy) })
    }

    /// `WinDefWindowProc`'s `WM_QUERYTRACKINFO(flags, pti)` for a frame
    /// (ADR-0089 phase 2): the limits Warpine tracks frames within, written
    /// to `pti` (TRUE; FALSE for a `TRACKINFO` it cannot write): its
    /// border, the keyboard step, the frame's rectangle, the desktop as the
    /// boundary (`TF_PARTINBOUNDARY` for a move, unverified), the smallest
    /// frame and the desktop's size, and `flags`.
    pub(super) fn frame_query_track_info(&self, frame: u32, flags: u32, pti: u32) -> u32 {
        let Some(track) = self.frame_rectl(frame) else { return 0 };
        // A program's TRACKINFO in the reservation area (mp2 of the
        // message being handled) is written where it is.
        let far = match super::we_exec::message_pointer(2, pti) {
            p @ super::guest_ptr::GuestPtr::Wide(_) => Some(p),
            _ => None,
        };
        let writable = match far {
            Some(p) => self.output_ok_at(p, TRACKINFO_SIZE as usize),
            None => self.guest_output_ok(pti, TRACKINFO_SIZE as usize),
        };
        if !writable { return 0; }
        let border = self.shared.window_mgr.lock_or_recover().get_window(frame)
            .map_or(1, |w| frame_border_width(w.frame_flags).max(1));
        let (dw, dh) = self.shared.window_mgr.lock_or_recover().screen_size();
        let (dw, dh) = (dw as i32, dh as i32);
        let step = super::track::FRAME_TRACK_STEP;
        let min = super::track::FRAME_MIN_TRACK_SIZE;
        let fs = flags | if flags & TF_MOVE == TF_MOVE { TF_PARTINBOUNDARY } else { 0 };
        let info = TrackInfo {
            border: (border, border), grid: (0, 0), keyboard: (step, step), track,
            boundary: Rectl { left: 0, bottom: 0, right: dw, top: dh },
            min_size: (min, min), max_size: (dw, dh), fs,
        };
        match far {
            // Writable, as checked above.
            Some(p) => { let _ = self.write_bytes_at(p, &info.to_bytes()); }
            None => self.write_out_bytes(pti, &info.to_bytes()),
        }
        1
    }

    /// `WinDefWindowProc`'s `WM_TRACKFRAME(flags)` for a frame (ADR-0089
    /// phase 2): the frame is asked `WM_QUERYTRACKINFO` through its own
    /// procedure (a subclass may change the limits), then the pointer or
    /// the keyboard tracks it on this thread, as `WinTrackRect` tracks a
    /// rectangle in the desktop, the frame moved and sized as it goes.
    /// TRUE when accepted; FALSE when cancelled (the frame back where it
    /// was), refused by the frame's answer, or nested in another tracking.
    pub(super) fn frame_track(&self, vcpu: u32, frame: u32, flags: u32) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let existing = self.shared.window_mgr.lock_or_recover().tracks.get(&vcpu).copied();
        match existing {
            Some(mut s) if s.frame == frame && s.resuming => {
                s.resuming = false;
                self.shared.window_mgr.lock_or_recover().tracks.insert(vcpu, s);
                return self.track_loop(vcpu, ORD_WIN_DEF_WINDOW_PROC);
            }
            Some(s) if s.frame == frame && s.ask_block != 0 => {
                if let Some(answer) = s.answered { return self.frame_track_start(vcpu, s, answer); }
                // Asked and not answered: another call of the frame's own.
                return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
            }
            Some(_) => return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS),
            None => {}
        }
        if !self.has_msg_queue(vcpu) { return self.pm_fail(vcpu, PMERR_NO_MSG_QUEUE); }
        let (pfn, capture) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(frame) else { drop(wm); return self.pm_fail(vcpu, PMERR_INVALID_HWND) };
            (w.pfn_wp, wm.capture)
        };
        let Some(block) = self.alloc_for_warpine(TRACKINFO_SIZE) else { return self.pm_fail(vcpu, PMERR_HEAP_OUT_OF_MEMORY) };
        let s = TrackSession {
            hwnd: HWND_DESKTOP, call: (0, GuestPtr::narrow(frame)), tracker: Tracker::new(TrackInfo::default(), (0, 0)),
            current: Rectl::default(), hps: 0, own_ps: false, border: (1, 1), shown: None, hidden: 0,
            capture: 0, prev_capture: capture, end_on: 0, resuming: false, frame, ask_block: block, answered: None,
        };
        self.shared.window_mgr.lock_or_recover().tracks.insert(vcpu, s);
        if pfn == 0 {
            // No procedure to ask: the frame's own answer.
            let answer = self.frame_query_track_info(frame, flags, block);
            return self.frame_track_start(vcpu, s, answer);
        }
        let step = CallStep::send(pfn, frame, WM_QUERYTRACKINFO, flags, block);
        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::TrackFrameInfo { ordinal: ORD_WIN_DEF_WINDOW_PROC }))
    }

    /// The frame answered `WM_QUERYTRACKINFO` (`answer`) on thread `vcpu`.
    pub(crate) fn track_frame_info_done(&self, vcpu: u32, answer: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(s) = wm.tracks.get_mut(&vcpu) && s.ask_block != 0 { s.answered = Some(answer); }
    }

    /// Start frame tracking `s` with the `TRACKINFO` its block holds, the
    /// frame having answered `answer` (FALSE: no tracking).
    fn frame_track_start(&self, vcpu: u32, mut s: TrackSession, answer: u32) -> ApiResult {
        let info = self.guest_read_bytes(s.ask_block, TRACKINFO_SIZE as usize).and_then(|b| TrackInfo::parse(&b));
        self.shared.mem_mgr.lock_or_recover().free(s.ask_block);
        s.ask_block = 0;
        let (Some(info), true, Some(_)) = (info, answer != 0, self.frame_rectl(s.frame)) else {
            self.shared.window_mgr.lock_or_recover().tracks.remove(&vcpu);
            return ApiResult::Normal(0);
        };
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(vcpu);
        let pointer = self.track_start_pointer(hmq);
        let mut tracker = Tracker::new(info, pointer);
        if info.fs & TF_SETPOINTERPOS != 0 {
            let at = tracker.pointer_start();
            let _ = self.win_set_pointer_pos(vcpu, HWND_DESKTOP, at.0, at.1);
            tracker = Tracker::new(info, at);
        }
        debug!("  [VCPU {}] WM_TRACKFRAME frame={} rect={:?} fs={:#x}", vcpu, s.frame, info.track, info.fs);
        s.tracker = tracker;
        s.current = info.track;
        s.border = info.border;
        s.capture = s.frame;
        self.set_track_capture(s.frame);
        self.shared.window_mgr.lock_or_recover().tracks.insert(vcpu, s);
        self.track_loop(vcpu, ORD_WIN_DEF_WINDOW_PROC)
    }

    /// The tracking window takes the pointer.
    fn set_track_capture(&self, hwnd: u32) {
        self.shared.window_mgr.lock_or_recover().set_capture(hwnd);
    }

    /// WinTrackRect(HWND hwnd, HPS hps, PTRACKINFO pti) -> BOOL. `ret` is
    /// the call's return address (see [`TrackSession::call`]).
    pub(super) fn win_track_rect(&self, vcpu: u32, ordinal: u32, ret: u32, hwnd: u32, hps: u32, pti: GuestPtr) -> ApiResult {
        let existing = self.shared.window_mgr.lock_or_recover().tracks.get(&vcpu).copied();
        if let Some(s) = existing {
            if s.resuming && s.call == (ret, pti) {
                if let Some(t) = self.shared.window_mgr.lock_or_recover().tracks.get_mut(&vcpu) { t.resuming = false; }
                return self.track_loop(vcpu, ordinal);
            }
            // A second tracking on the thread (unverified error).
            return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
        }
        if !self.has_msg_queue(vcpu) { return self.pm_fail(vcpu, PMERR_NO_MSG_QUEUE); }
        let desktop = hwnd == HWND_DESKTOP;
        // check only: the track runs later as a modal loop, which looks
        // the window up as it goes.
        if !desktop && !self.pm_check_hwnd(vcpu, hwnd, false) { return ApiResult::Normal(0); }
        let Some(info) = self.read_bytes_at(pti, TRACKINFO_SIZE as usize).and_then(|b| TrackInfo::parse(&b)) else {
            return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
        };
        // The tracked rectangle is written back into `rclTrack` when the
        // tracking ends: checked now (ADR-0193 rule 6).
        if !pti.checked_add(u64::from(TI_RCL_TRACK)).is_some_and(|at| self.output_ok_at(at, RECTL_BYTES)) {
            return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
        }
        // The pointer goes to the tracking window; for the desktop to the
        // thread's focus window, when it has it.
        // The pointer and the buttons as of the message the thread read
        // last (WinQueryMsgPos, WinGetKeyState), not as they are now: the
        // moves and the release that followed the press starting the
        // tracking may already wait in the queue, and they count from the
        // press.
        let (capture, prev_capture, origin, end_on, hmq) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let own = |h: u32| wm.get_window(h).is_some_and(|w| wm.queue_thread(w.hmq) == Some(vcpu));
            let capture = if desktop { Some(wm.focus_hwnd()).filter(|&f| own(f)) } else { Some(hwnd) };
            let origin = wm.window_origin(hwnd).unwrap_or((0, 0));
            let hmq = wm.thread_queue(vcpu);
            let held = [(VK_BUTTON1, WM_BUTTON1UP), (VK_BUTTON2, WM_BUTTON2UP), (VK_BUTTON3, WM_BUTTON3UP)]
                .into_iter().find(|&(vk, _)| wm.key_state.key_state_for(hmq, vk) & KEY_STATE_DOWN != 0).map_or(0, |(_, up)| up);
            (capture, wm.capture, origin, held, hmq)
        };
        let pointer = self.track_start_pointer(hmq);
        let Some(capture) = capture else { return self.pm_fail(vcpu, PMERR_INVALID_HWND) };
        let mut tracker = Tracker::new(info, (pointer.0.saturating_sub(origin.0), pointer.1.saturating_sub(origin.1)));
        if info.fs & TF_SETPOINTERPOS != 0 {
            let at = tracker.pointer_start();
            let _ = self.win_set_pointer_pos(vcpu, HWND_DESKTOP, at.0.saturating_add(origin.0), at.1.saturating_add(origin.1));
            tracker = Tracker::new(info, at);
        }
        let (ps, own_ps) = match hps {
            0 if desktop => (0, false),
            // Made only for a window that still is one (ADR-0191 rule 2).
            0 => match self.checked_hwnd(vcpu, hwnd, false) {
                Some(mut wm) => (wm.create_ps(hwnd), true),
                None => return ApiResult::Normal(0),
            },
            h => (h, false),
        };
        debug!("  [VCPU {}] WinTrackRect hwnd={} rect={:?} fs={:#x}", vcpu, hwnd, info.track, info.fs);
        let mut s = TrackSession {
            hwnd, call: (ret, pti), tracker, current: info.track, hps: ps, own_ps,
            border: info.border, shown: None, hidden: 0, capture, prev_capture, end_on, resuming: false,
            frame: 0, ask_block: 0, answered: None,
        };
        self.move_outline(&mut s, info.track);
        self.set_track_capture(capture);
        self.shared.window_mgr.lock_or_recover().tracks.insert(vcpu, s);
        self.track_loop(vcpu, ordinal)
    }

    /// Where the pointer was at the message queue `hmq` read last (its
    /// `WinQueryMsgPos`); the pointer now when the queue has read nothing.
    fn track_start_pointer(&self, hmq: Option<u32>) -> (i32, i32) {
        let (mq, now) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (hmq.and_then(|h| wm.get_mq(h)), wm.key_state.pointer.get())
        };
        mq.map(|mq| {
            let q = mq.lock_or_recover();
            if q.last_msg_time == 0 { now } else { q.last_msg_pos }
        }).unwrap_or(now)
    }

    /// Take the tracking's input until it ends, or until the thread is
    /// to run a message first.
    fn track_loop(&self, vcpu: u32, ordinal: u32) -> ApiResult {
        use super::pm_remote::AfterSent;
        loop {
            // A message the filters let through comes first; a new one goes
            // to them before it is used (MSGF_TRACK).
            let held = self.shared.window_mgr.lock_or_recover().track_held.remove(&vcpu);
            let filtered = held.is_some();
            let taken = match held {
                Some(m) => Some(Taken::Message(m)),
                None => self.take_message(vcpu, 0, TRACK_FIRST, TRACK_LAST, PM_REMOVE, true, false, false, false),
            };
            let (found, gone) = {
                let wm = self.shared.window_mgr.lock_or_recover();
                let s = wm.tracks.get(&vcpu).copied();
                let window = |s: TrackSession| if s.frame != 0 { s.frame } else { s.hwnd };
                (s, s.is_some_and(|s| window(s) != HWND_DESKTOP && !wm.is_window(window(s))))
            };
            let Some(mut s) = found else { return ApiResult::Normal(0) };
            let before = s.shown;
            // The window it goes on in was destroyed: nobody can end it.
            if gone { return self.track_end(vcpu, s, false); }
            let resume = |s: &mut TrackSession| {
                s.resuming = true;
                self.put_track(vcpu, s, before);
            };
            if let Some(Taken::Message(m)) = &taken && !filtered && m.msg != WM_QUIT
                && let Some(chain) = self.track_filter_chain(vcpu, ordinal, m) {
                resume(&mut s);
                return chain;
            }
            match taken {
                Some(Taken::Sent(m)) => { resume(&mut s); return self.run_sent(vcpu, m, AfterSent::Rerun(ordinal)); }
                Some(Taken::HitTest(a)) => { resume(&mut s); return self.hit_test_chain(vcpu, a, AfterSent::Rerun(ordinal)); }
                Some(Taken::AutoDispatch(m, wide)) => { resume(&mut s); return self.auto_dispatch(vcpu, m, wide, ordinal); }
                // Neither is asked for: the tracking names its own range.
                Some(Taken::LookAgain) => {}
                Some(Taken::CheckFilter) => { resume(&mut s); return self.check_filter_chain(vcpu, ordinal); }
                // Interrupted (the call is made again) or the process ends.
                None => { resume(&mut s); return ApiResult::Normal(0); }
                Some(Taken::Message(m)) => {
                    let end = match m.msg {
                        WM_QUIT => {
                            // WM_QUIT cancels; it stays for the program's own loop.
                            self.shared.window_mgr.lock_or_recover().post_thread_quit(vcpu, (m.mp1, m.mp2));
                            Some(false)
                        }
                        WM_MOUSEMOVE => {
                            let origin = |h: u32| self.shared.window_mgr.lock_or_recover().window_origin(h).unwrap_or((0, 0));
                            let (o_msg, o_trk) = (origin(m.hwnd), origin(s.hwnd));
                            let x = (m.mp1 & 0xFFFF) as i16 as i32 + o_msg.0 - o_trk.0;
                            let y = (m.mp1 >> 16) as i16 as i32 + o_msg.1 - o_trk.1;
                            let r = s.tracker.pointer((x, y));
                            if r != s.current { self.move_outline(&mut s, r); }
                            None
                        }
                        WM_BUTTON1UP | WM_BUTTON2UP | WM_BUTTON3UP if s.end_on == 0 || s.end_on == m.msg => Some(true),
                        WM_CHAR => {
                            let flags = m.mp1 & 0xFFFF;
                            let vk = (m.mp2 >> WM_CHAR_VKEY_SHIFT) & 0xFF;
                            if flags & KC_KEYUP != 0 || flags & KC_VIRTUALKEY == 0 { None } else {
                                let dir = match vk {
                                    VK_LEFT => Some((-1, 0)), VK_RIGHT => Some((1, 0)),
                                    VK_UP => Some((0, 1)), VK_DOWN => Some((0, -1)),
                                    _ => None,
                                };
                                match (vk, dir) {
                                    (_, Some(d)) => {
                                        let r = s.tracker.step(d);
                                        if r != s.current { self.move_outline(&mut s, r); }
                                        None
                                    }
                                    (VK_NEWLINE | VK_ENTER, _) => Some(true),
                                    (VK_ESC, _) => Some(false),
                                    _ => None,
                                }
                            }
                        }
                        // A press with no button held makes the next release end it.
                        down => {
                            if s.end_on == 0 && let Some(up) = release_of(down) { s.end_on = up; }
                            None
                        }
                    };
                    if let Some(accept) = end {
                        return self.track_end(vcpu, s, accept);
                    }
                    self.put_track(vcpu, &s, before);
                }
            }
        }
    }

    /// Keep what the tracking loop changed in its copy `s`, whose outline was
    /// `before` when it was taken. What others changed meanwhile stays
    /// theirs: `WinShowTrackRect`'s count (a thread that draws hides the
    /// outline around its drawing), the PS a destroyed window took along.
    ///
    /// The outline is drawn by inverting, so what is on the screen now is
    /// `before`, the loop's and the others' changes together, in any order;
    /// what then is too much or missing is inverted once more.
    fn put_track(&self, vcpu: u32, s: &TrackSession, before: Option<Rectl>) {
        let mut inverted = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(t) = wm.tracks.get_mut(&vcpu) else { return };
            let (hidden, own_ps, by_others) = (t.hidden, t.own_ps, t.shown);
            // (One that has none, not being hidden, gets none.)
            let drawn = hidden == 0 && (s.shown.is_some() || s.hidden != 0);
            *t = TrackSession { hidden, own_ps, shown: drawn.then_some(s.current), ..*s };
            vec![before, s.shown, by_others, t.shown]
        };
        while let Some(r) = inverted.pop() {
            let Some(r) = r else { continue };
            match inverted.iter().position(|&o| o == Some(r)) {
                Some(twice) => { inverted.remove(twice); }
                None => self.invert_outline(s.on_desktop(), s.hps, r, s.border),
            }
        }
    }

    /// The message filters of the thread's queue for message `m` the
    /// tracking loop took: a chain of `(hab, pqmsg, MSGF_TRACK)` calls,
    /// the `QMSG` copied below the caller's stack, with the message held
    /// for the resumed call (`ChainThen::TrackFilter`). `None` without
    /// filters (or inside a hook), when the message is used at once.
    fn track_filter_chain(&self, vcpu: u32, ordinal: u32, m: &super::pm_types::OS2Message) -> Option<ApiResult> {
        use super::pm_hook::{CallChain, CallStep, ChainThen, HK_MSGFILTER, MSGF_TRACK};
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(vcpu)?;
        let procs = self.hooks_to_call(vcpu, hmq, HK_MSGFILTER);
        if procs.is_empty() { return None; }
        // The 32-bit QMSG (a WE program's filter gets it at 64 bits, round
        // nine W3: the step's `qmsg`).
        let qmsg = vec![m.hwnd, m.msg, m.mp1, m.mp2, m.time, m.x as u32, m.y as u32, 0];
        let steps = procs.into_iter().map(|p| CallStep::Guest {
            proc_addr: p, args: vec![super::constants::MOCK_HAB, 0, MSGF_TRACK], block: qmsg.clone(),
            block_arg: 1, stop_on_true: true, window: 0, wide: None, raised: 0, qmsg: Some(1), whole: Vec::new(), second: 0,
        }).collect();
        self.shared.window_mgr.lock_or_recover().track_held.insert(vcpu, m.clone());
        let mut chain = CallChain::new(vcpu, steps, true, ChainThen::TrackFilter { ordinal });
        // A WE program's message parameters past 32 bits reach its filters
        // whole (round nine follow-ups; the loop goes on with the message
        // it held, whatever a filter writes).
        chain.qmsg_whole = m.wide.map(|w| (super::pm_hook::QMSG_WHOLE_IN_BLOCK, w));
        Some(self.start_chain(chain))
    }

    /// End the tracking: remove the outline, give the capture back, write
    /// `rclTrack` (the start after a cancel) and return whether it was
    /// accepted.
    fn track_end(&self, vcpu: u32, mut s: TrackSession, accept: bool) -> ApiResult {
        if s.hidden == 0 && let Some(old) = s.shown.take() {
            self.invert_outline(s.on_desktop(), s.hps, old, s.border);
        }
        self.finish_track(vcpu, &s);
        let r = if accept { s.current } else { s.tracker.original() };
        // A frame's own tracking: a cancel puts the frame back; there is
        // no TRACKINFO of the program's to write.
        if s.frame != 0 {
            if !accept && r != s.current { self.place_tracked_frame(s.frame, r); }
            debug!("  [VCPU {}] WM_TRACKFRAME ends: {} {:?}", vcpu, if accept { "accepted" } else { "cancelled" }, r);
            return ApiResult::Normal(accept as u32);
        }
        let rect: Vec<u8> = [r.left, r.bottom, r.right, r.top].iter().flat_map(|v| v.to_le_bytes()).collect();
        // best effort: checked when the call began (ADR-0193 rule 6); a
        // page the program freed meanwhile is not written.
        let _ = s.call.1.checked_add(u64::from(TI_RCL_TRACK)).and_then(|at| self.write_bytes_at(at, &rect));
        debug!("  [VCPU {}] WinTrackRect ends: {} {:?}", vcpu, if accept { "accepted" } else { "cancelled" }, r);
        ApiResult::Normal(accept as u32)
    }

    /// Forget thread `vcpu`'s tracking: the capture goes back and a PS
    /// Warpine made is freed (also when the thread ends while tracking).
    pub(crate) fn finish_track(&self, vcpu: u32, s: &TrackSession) {
        let (restore, ask_block) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // The table's own flag, not the copy's: the window and its PS
            // may have gone meanwhile (ADR-0191 addendum: the PS was freed
            // twice, perhaps another window's by then).
            let removed = wm.tracks.remove(&vcpu);
            if removed.is_some_and(|t| t.own_ps) { wm.remove_ps(s.hps); }
            // Its outline on the desktop goes with it (a thread that ended
            // while tracking left it shown).
            if removed.is_some_and(|t| t.on_desktop() && t.shown.is_some() && t.hidden == 0) {
                wm.clear_desktop_outline();
            }
            // A frame's TRACKINFO block not read yet (the thread ended
            // while the frame was asked).
            (wm.capture.hwnd() == s.capture, removed.map_or(0, |t| t.ask_block))
        };
        // Freed after the window manager's lock (the locks' order: code
        // review of round thirty-one).
        if ask_block != 0 { self.shared.mem_mgr.lock_or_recover().free(ask_block); }
        if restore {
            self.shared.window_mgr.lock_or_recover().restore_capture(s.prev_capture);
        }
    }

    /// WinShowTrackRect(HWND hwnd, BOOL fShow) -> BOOL: hide (counted) or
    /// show again the outline of the tracking in `hwnd`; FALSE when none
    /// runs there.
    pub(super) fn win_show_track_rect(&self, vcpu: u32, hwnd: u32, show: bool) -> ApiResult {
        // The count changes in place under one lock, and the outline is
        // drawn after it (drawing takes the window manager again). Code
        // review 2026-12-04: a copy taken under one lock and put back
        // under another brought back a tracking that had ended meanwhile
        // and undid changes made in between.
        let invert = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(s) = wm.tracks.values_mut().find(|s| s.hwnd == hwnd) else {
                drop(wm);
                return self.pm_fail(vcpu, PMERR_INVALID_HWND);
            };
            if show {
                if s.hidden > 0 {
                    s.hidden -= 1;
                    if s.hidden == 0 {
                        s.shown = Some(s.current);
                        Some((s.on_desktop(), s.hps, s.current, s.border))
                    } else { None }
                } else { None }
            } else {
                let old = if s.hidden == 0 { s.shown.take() } else { None };
                s.hidden = s.hidden.saturating_add(1);
                old.map(|r| (s.on_desktop(), s.hps, r, s.border))
            }
        };
        if let Some((desktop, hps, r, border)) = invert {
            self.invert_outline(desktop, hps, r, border);
        }
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pm_types::OS2Message;
    use super::super::Loader;

    const PTI: u32 = 0x3000;

    /// The value a call returned (it never chains in these tests).
    fn val(r: ApiResult) -> u32 {
        match r { ApiResult::Normal(v) => v, other => panic!("{other:?}") }
    }
    const RET: u32 = 0x1_2345;

    /// WM_TRACKFRAME answered by `frame`: what its windows are told while it
    /// is tracked is sent in between, and the call goes on.
    fn tracked(l: &Loader, frame: u32, flags: u32) -> u32 {
        loop {
            let mut c = match l.frame_track(0, frame, flags) { ApiResult::CallChain(c) => c, r => return val(r) };
            c.steps.clear();
            assert_eq!(l.finish_chain(&c), super::super::pm_hook::ChainEnd::Rerun(ORD_WIN_DEF_WINDOW_PROC));
        }
    }

    /// A loader with a window on thread 0's queue, `msgs` queued for it,
    /// and a TRACKINFO at `PTI` (rectangle 10,10 – 60,40, keyboard step 5).
    fn setup(fs: u32, msgs: &[(u32, u32, u32)]) -> (Loader, u32) {
        let loader = Loader::new_mock();
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("Trk".into(), 0x1234, 0);
            let hwnd = wm.create_window("Trk".into(), 0, hmq);
            let mq = wm.get_mq(hmq).unwrap();
            for &(msg, mp1, mp2) in msgs {
                mq.lock_or_recover().messages.push_back(OS2Message { hwnd, msg, mp1, mp2, time: 0, x: 0, y: 0, wide: None });
            }
            hwnd
        };
        let words: [i32; 19] = [1, 1, 0, 0, 5, 5, 10, 10, 60, 40, 0, 0, 0, 0, 0, 0, 0, 0, fs as i32];
        for (i, w) in words.iter().enumerate() { loader.guest_write::<i32>(PTI + 4 * i as u32, *w).unwrap(); }
        (loader, hwnd)
    }

    /// ADR-0089 phase 2: `WM_TRACKFRAME` asks the frame's own procedure
    /// `WM_QUERYTRACKINFO` (its default answer: the frame, the desktop,
    /// Warpine's smallest frame), then tracks it with the limits the
    /// program answered: a drag far in stops at the program's minimum,
    /// the frame sized as it goes, its top-left corner kept.
    #[test]
    fn a_frame_tracks_itself_within_the_limits_it_answers() {
        use super::super::pm_hook::CallStep;
        use super::super::track::FRAME_MIN_TRACK_SIZE;
        let (l, frame) = setup(0, &[]);
        let flags = TF_RIGHT | TF_BOTTOM;
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let client = wm.create_window("Trk".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            let w = wm.get_window_mut(frame).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (100, 200, 400, 300, true);
        }
        // The frame's default answer.
        assert_eq!(l.frame_query_track_info(frame, flags, PTI), 1);
        let info = TrackInfo::parse(&l.guest_read_bytes(PTI, TRACKINFO_SIZE as usize).unwrap()).unwrap();
        // The same into a WE program's TRACKINFO in the reservation area
        // (round thirty-four), and FALSE for one that is no memory.
        {
            use crate::loader::guest_ptr::GuestPtr;
            l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(l.enable_we_pool());
            let mut far = 0u64;
            assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
            let ask = |at: u64| l.with_builtin_mparams(u64::from(flags), at, |a, b| l.frame_query_track_info(frame, a, b)).unwrap();
            assert_eq!(ask(far), 1);
            assert_eq!(TrackInfo::parse(&l.read_bytes_at(GuestPtr::wide(far), TRACKINFO_SIZE as usize).unwrap()).unwrap(), info);
            assert_eq!(ask(far + 0x10_0000), 0);
            l.shared.we_program.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        assert_eq!(info.track, Rectl { left: 100, bottom: 200, right: 500, top: 500 });
        assert_eq!(info.min_size, (FRAME_MIN_TRACK_SIZE, FRAME_MIN_TRACK_SIZE));
        assert_eq!(info.fs, flags, "a size keeps no boundary flag of its own");
        // WM_TRACKFRAME: the frame's procedure is asked first.
        let ApiResult::CallChain(chain) = l.frame_track(0, frame, flags) else { panic!("WM_QUERYTRACKINFO sent") };
        let CallStep::Guest { args, .. } = &chain.steps[0] else { panic!("a send") };
        assert_eq!((args[0], args[1], args[2]), (frame, WM_QUERYTRACKINFO, flags));
        let block = args[3];
        // The program's answer: the default, with a larger minimum.
        assert_eq!(l.frame_query_track_info(frame, flags, block), 1);
        l.guest_write::<i32>(block + 56, 300).unwrap();
        l.guest_write::<i32>(block + 60, 250).unwrap();
        l.track_frame_info_done(0, 1);
        // The pointer from the corner far in, then the release.
        let origin = l.shared.window_mgr.lock_or_recover().window_origin(frame).unwrap_or((0, 0));
        l.shared.window_mgr.lock_or_recover().key_state.pointer.set((499, 200));
        let at = |x: i32, y: i32| ((x - origin.0) as u32 & 0xFFFF) | (((y - origin.1) as u32) << 16);
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.tid_to_hmq[&0]).unwrap();
            let mut q = mq.lock_or_recover();
            for (msg, mp1) in [(WM_MOUSEMOVE, at(150, 450)), (WM_BUTTON1UP, at(150, 450))] {
                q.messages.push_back(OS2Message { hwnd: frame, msg, mp1, mp2: 0, time: 0, x: 0, y: 0, wide: None });
            }
        }
        assert_eq!(tracked(&l, frame, flags), 1, "accepted by the release");
        let w = l.shared.window_mgr.lock_or_recover().get_window(frame).map(|w| (w.x, w.y, w.cx, w.cy)).unwrap();
        assert_eq!(w, (100, 250, 300, 250), "held to the answered minimum, its top-left corner kept");
        assert!(l.shared.window_mgr.lock_or_recover().tracks.is_empty(), "the session ended");
        // A second WM_TRACKFRAME while one waits for its answer is refused.
        let ApiResult::CallChain(_) = l.frame_track(0, frame, flags) else { panic!("asked again") };
        assert_eq!(val(l.frame_track(0, frame, TF_MOVE)), 0, "not answered yet: refused");
    }

    /// Round six: a subclassed frame's keyboard size (`SC_SIZE`) is posted
    /// `WM_TRACKFRAME` (the bottom-right corner, the pointer put there),
    /// and the arrows step it within the minimum the program answers;
    /// Esc puts it back.
    #[test]
    fn a_subclassed_frames_keyboard_size_tracks_on_its_thread() {
        use super::super::constants::{FCF_SIZEBORDER, FCF_TITLEBAR, SC_SIZE};
        let (l, frame) = setup(0, &[]);
        let client = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let client = wm.create_window("Trk".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            let w = wm.get_window_mut(frame).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (100, 200, 400, 300, true);
            w.frame_flags = FCF_SIZEBORDER | FCF_TITLEBAR;
            let (tx, _rx) = crate::gui::create_gui_channel();
            wm.gui_tx = Some(tx);
            client
        };
        assert!(l.frame_syscommand(client, SC_SIZE, 0));
        // No edges: the first arrow along each axis picks one (round seven P4).
        let flags = TF_SETPOINTERPOS;
        let posted: Vec<(u32, u32)> = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.tid_to_hmq[&0]).unwrap();
            let msgs: Vec<(u32, u32)> = mq.lock_or_recover().messages.drain(..).map(|m| (m.msg, m.mp1)).collect();
            msgs
        };
        assert_eq!(posted, vec![(WM_TRACKFRAME, flags)], "WM_TRACKFRAME, not the GUI's tracking");
        let push = |keys: &[u32]| {
            let wm = l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.tid_to_hmq[&0]).unwrap();
            let mut q = mq.lock_or_recover();
            for &vk in keys {
                let (msg, mp1, mp2) = key(vk);
                q.messages.push_back(OS2Message { hwnd: frame, msg, mp1, mp2, time: 0, x: 0, y: 0, wide: None });
            }
        };
        // The frame's procedure answers with a 300 x 250 minimum.
        let answer = |l: &Loader| {
            let ApiResult::CallChain(chain) = l.frame_track(0, frame, flags) else { panic!("WM_QUERYTRACKINFO sent") };
            let super::super::pm_hook::CallStep::Guest { args, .. } = &chain.steps[0] else { panic!("a send") };
            let block = args[3];
            assert_eq!(l.frame_query_track_info(frame, flags, block), 1);
            l.guest_write::<i32>(block + 56, 300).unwrap();
            l.guest_write::<i32>(block + 60, 250).unwrap();
            l.track_frame_info_done(0, 1);
        };
        answer(&l);
        // Left picks the left edge and Down the bottom one; Right and Up
        // then move them in, far past the minimum; then Enter.
        let many: Vec<u32> = [VK_LEFT].into_iter().chain(std::iter::repeat_n(VK_RIGHT, 40))
            .chain([VK_DOWN]).chain(std::iter::repeat_n(VK_UP, 40)).chain([VK_NEWLINE]).collect();
        push(&many);
        assert_eq!(tracked(&l, frame, flags), 1, "accepted by Enter");
        let size = |l: &Loader| l.shared.window_mgr.lock_or_recover().get_window(frame).map(|w| (w.x, w.y, w.cx, w.cy)).unwrap();
        assert_eq!(size(&l), (200, 250, 300, 250), "held to the answered minimum, its top-right corner kept");
        // Esc puts it back.
        answer(&l);
        push(&[VK_RIGHT, VK_RIGHT, VK_ESC]);
        assert_eq!(tracked(&l, frame, flags), 0, "cancelled by Esc");
        assert_eq!(size(&l), (200, 250, 300, 250), "back where it was");
    }

    fn rect(l: &Loader) -> [i32; 4] {
        [0, 1, 2, 3].map(|i| l.guest_read::<i32>(PTI + TI_RCL_TRACK + 4 * i).unwrap())
    }

    fn mouse(x: i32, y: i32) -> (u32, u32, u32) { (WM_MOUSEMOVE, (x as u32 & 0xFFFF) | ((y as u32) << 16), 0) }
    fn key(vk: u32) -> (u32, u32, u32) { (WM_CHAR, KC_VIRTUALKEY, vk << WM_CHAR_VKEY_SHIFT) }

    /// The message filters see each message the loop takes, with
    /// MSGF_TRACK: the call becomes their chain, the message waits, and a
    /// filter's TRUE drops it before the call goes on.
    #[test]
    fn the_message_filters_see_tracking_messages() {
        use super::super::pm_hook::{CallStep, ChainEnd, ChainThen, HK_MSGFILTER, MSGF_TRACK};
        let (l, hwnd) = setup(TF_MOVE, &[mouse(7, 3), (WM_BUTTON1UP, 0, 0)]);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            assert!(wm.hooks.set(hmq, HK_MSGFILTER, 0x7100));
        }
        let ApiResult::CallChain(mut chain) = l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI)) else { panic!("a chain") };
        assert_eq!(chain.then, ChainThen::TrackFilter { ordinal: 890 });
        let CallStep::Guest { proc_addr, args, block, block_arg, .. } = chain.steps[0].clone() else { panic!() };
        assert_eq!((proc_addr, args[2], block[1], block_arg), (0x7100, MSGF_TRACK, WM_MOUSEMOVE, 1));
        // The filter swallows the move: it is dropped, the call goes on.
        chain.steps.pop_front();
        chain.returned(1, true);
        assert_eq!(l.finish_chain(&chain), ChainEnd::Rerun(890));
        assert!(l.shared.window_mgr.lock_or_recover().track_held.is_empty(), "dropped");
        // The release goes to the filter too; let through, it ends the call.
        let ApiResult::CallChain(mut chain) = l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI)) else { panic!("a chain") };
        chain.steps.pop_front();
        chain.returned(0, true);
        assert_eq!(l.finish_chain(&chain), ChainEnd::Rerun(890));
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 1, "accepted by the release let through");
        assert_eq!(rect(&l), [10, 10, 60, 40], "the swallowed move moved nothing");
    }

    /// A message that ran during the tracking and was left by an exception
    /// ends it: the pointer goes back, and the thread can track again.
    #[test]
    fn a_tracking_left_during_a_message_ends() {
        use super::super::callback_leave::tests::chain_frame;
        use super::super::pm_hook::ChainThen;
        use super::super::pm_remote::{AfterSent, SentFinish};
        let sent = |after| ChainThen::AnswerSent { id: None, hwnd: 1, after, finish: SentFinish::Reply, calls: 1 };
        for then in [sent(AfterSent::Rerun(890)), ChainThen::Again { ordinal: 890 }, ChainThen::FilterChecked { ordinal: 890 }] {
            let (l, hwnd) = setup(TF_MOVE, &[]);
            {
                let mut wm = l.shared.window_mgr.lock_or_recover();
                let hmq = wm.tid_to_hmq[&0];
                assert!(wm.hooks.set(hmq, super::super::pm_hook::HK_MSGFILTER, 0x7100));
                wm.post_msg(hwnd, WM_MOUSEMOVE, 0, 0);
            }
            assert!(matches!(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI)), ApiResult::CallChain(_)));
            // Another call's chain, made inside it, leaves it.
            l.let_go(chain_frame(0, ChainThen::Again { ordinal: 915 }));
            assert_eq!(l.shared.window_mgr.lock_or_recover().capture.hwnd(), hwnd);
            l.let_go(chain_frame(0, then));
            let wm = l.shared.window_mgr.lock_or_recover();
            assert!(wm.tracks.is_empty() && wm.capture.hwnd() == 0, "{then:?}");
        }
    }

    /// A WE program's message past 32 bits (posted by its own code) reaches
    /// the tracking loop's filters whole: the chain carries its parameters
    /// for the step's block (round nine follow-ups); a 32-bit one carries
    /// none.
    #[test]
    fn the_tracking_filters_get_a_we_message_s_whole_parameters() {
        use super::super::pm_hook::{HK_MSGFILTER, QMSG_WHOLE_IN_BLOCK};
        let (l, hwnd) = setup(TF_MOVE, &[mouse(7, 3)]);
        let whole = [0x1_0007_0003u64, 0x2_0000_0000];
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            assert!(wm.hooks.set(hmq, HK_MSGFILTER, 0x7100));
            let mq = wm.get_mq(hmq).unwrap();
            mq.lock_or_recover().messages[0].wide = Some(whole);
        }
        let ApiResult::CallChain(chain) = l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI)) else { panic!("a chain") };
        assert_eq!(chain.qmsg_whole, Some((QMSG_WHOLE_IN_BLOCK, whole)));
        let (l, hwnd) = setup(TF_MOVE, &[mouse(7, 3)]);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            assert!(wm.hooks.set(hmq, HK_MSGFILTER, 0x7100));
        }
        let ApiResult::CallChain(chain) = l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI)) else { panic!("a chain") };
        assert_eq!(chain.qmsg_whole, None);
    }

    /// The pointer moves the rectangle; the release accepts it; the
    /// capture goes back; the session is gone.
    #[test]
    fn the_pointer_moves_and_a_release_accepts() {
        let (l, hwnd) = setup(TF_MOVE, &[mouse(7, 3), mouse(20, 5), (WM_BUTTON1UP, 0, 0)]);
        l.shared.window_mgr.lock_or_recover().set_capture(0);
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 1);
        assert_eq!(rect(&l), [30, 15, 80, 45], "moved by the last pointer offset");
        let wm = l.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.capture.hwnd(), 0, "the capture went back");
        assert!(wm.tracks.is_empty());
    }

    /// The tracking starts where the pointer was at the message read last
    /// (the press), not where it is now: a program slow to call
    /// WinTrackRect, with the drag's moves and release already queued,
    /// still moves the rectangle by the drag's offset.
    #[test]
    fn the_pointer_counts_from_the_message_read_last() {
        let (l, hwnd) = setup(TF_MOVE, &[mouse(7, 3), mouse(20, 5), (WM_BUTTON1UP, 0, 0)]);
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.key_state.pointer.set((20, 5));   // the drag is over
            let mq = wm.get_mq(wm.thread_queue(0).unwrap()).unwrap();
            let mut q = mq.lock_or_recover();
            q.last_msg_time = 1;
            q.last_msg_pos = (0, 0);      // the press
        }
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 1);
        assert_eq!(rect(&l), [30, 15, 80, 45], "moved by the drag's offset");
    }

    /// Arrows step one edge; Enter accepts; other messages stay queued.
    #[test]
    fn keys_step_the_edges_and_enter_accepts() {
        let (l, hwnd) = setup(TF_RIGHT | TF_TOP, &[(WM_TIMER, 1, 0), key(VK_RIGHT), key(VK_RIGHT), key(VK_UP), key(VK_NEWLINE)]);
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 1);
        assert_eq!(rect(&l), [10, 10, 70, 45]);
        let wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.tid_to_hmq[&0];
        let left: Vec<u32> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter().map(|m| m.msg).collect();
        assert_eq!(left, vec![WM_TIMER], "only the tracking's input was taken");
    }

    /// Esc cancels: FALSE and the starting rectangle; a key release and a
    /// non-virtual key do nothing.
    #[test]
    fn esc_cancels_and_keeps_the_start() {
        let up = (WM_CHAR, KC_VIRTUALKEY | KC_KEYUP, VK_RIGHT << WM_CHAR_VKEY_SHIFT);
        let (l, hwnd) = setup(TF_MOVE, &[key(VK_RIGHT), up, (WM_CHAR, 0, 0), key(VK_ESC)]);
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 0);
        assert_eq!(rect(&l), [10, 10, 60, 40]);
    }

    /// WM_QUIT cancels and stays for the program's own loop.
    #[test]
    fn wm_quit_cancels_and_stays_queued() {
        let (l, hwnd) = setup(TF_MOVE, &[(WM_QUIT, 0, 0)]);
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 0);
        let wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.tid_to_hmq[&0];
        assert!(wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter().any(|m| m.msg == WM_QUIT));
    }

    /// Round thirty-one (ADR-0207 addendum): a tracking whose filter or
    /// frame threw ends: the thread's session and the message it held are
    /// forgotten, the frame's `TRACKINFO` block freed.
    #[test]
    fn a_tracking_left_by_an_exception_ends() {
        use crate::loader::pm_hook::{CallChain, ChainThen};
        let (l, hwnd) = setup(TF_MOVE, &[]);
        let block = l.shared.mem_mgr.lock_or_recover().alloc(64).unwrap();
        let s = TrackSession {
            hwnd, call: (RET, GuestPtr::narrow(PTI)), tracker: Tracker::new(TrackInfo::default(), (0, 0)), current: Rectl::default(),
            hps: 0, own_ps: false, border: (1, 1), shown: None, hidden: 0, capture: hwnd, prev_capture: Capture::default(),
            end_on: 0, resuming: false, frame: hwnd, ask_block: block, answered: None,
        };
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.tracks.insert(0, s);
            wm.track_held.insert(0, OS2Message { hwnd, msg: 1, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
        }
        let chain = Box::new(CallChain::new(0, Vec::new(), false, ChainThen::TrackFrameInfo { ordinal: 1 }));
        l.let_go(crate::loader::CallbackFrame::for_test(crate::loader::FrameKind::CallChain { chain, stops: false }));
        let wm = l.shared.window_mgr.lock_or_recover();
        assert!(wm.tracks.is_empty() && wm.track_held.is_empty());
        drop(wm);
        assert!(l.shared.mem_mgr.lock_or_recover().block_size(block).is_none(), "its block is freed");
    }

    /// A second tracking on the thread fails while one runs; a call made
    /// again (the same return address and TRACKINFO) resumes it.
    #[test]
    fn a_second_tracking_fails_and_the_same_call_resumes() {
        let (l, hwnd) = setup(TF_MOVE, &[]);
        let mut s = TrackSession {
            hwnd, call: (RET, GuestPtr::narrow(PTI)), tracker: Tracker::new(TrackInfo::default(), (0, 0)), current: Rectl::default(),
            hps: 0, own_ps: false, border: (1, 1), shown: None, hidden: 0, capture: hwnd, prev_capture: Capture::default(),
            end_on: 0, resuming: false, frame: 0, ask_block: 0, answered: None,
        };
        l.shared.window_mgr.lock_or_recover().tracks.insert(0, s);
        assert_eq!(val(l.win_track_rect(0, 890, RET + 4, hwnd, 0, GuestPtr::narrow(PTI))), 0, "another call: fails");
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 0, "not resuming: fails");
        s.resuming = true;
        l.shared.window_mgr.lock_or_recover().tracks.insert(0, s);
        // Resumed: the loop finds Esc and ends.
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let (m, mp1, mp2) = key(VK_ESC);
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.push_back(OS2Message { hwnd, msg: m, mp1, mp2, time: 0, x: 0, y: 0, wide: None });
        }
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(PTI))), 0);
        assert!(l.shared.window_mgr.lock_or_recover().tracks.is_empty(), "ended");
    }

    /// The thread that draws hides the outline around its drawing while the
    /// tracking loop moves it on its own copy: the count stays the other
    /// thread's, and what is on the screen is what the table says.
    #[test]
    fn an_outline_hidden_while_the_loop_moves_it_is_hidden() {
        let (l, hwnd) = setup(TF_MOVE, &[]);
        let at = |x: i32| Rectl { left: x, bottom: 1, right: x + 9, top: 9 };
        let hps = l.shared.window_mgr.lock_or_recover().create_ps(hwnd);
        let start = TrackSession {
            hwnd, call: (RET, GuestPtr::narrow(PTI)), tracker: Tracker::new(TrackInfo::default(), (0, 0)), current: at(1),
            hps, own_ps: false, border: (1, 1), shown: Some(at(1)), hidden: 0, capture: hwnd,
            prev_capture: Capture::default(), end_on: 0, resuming: false, frame: 0, ask_block: 0, answered: None,
        };
        let surface = l.shared.window_mgr.lock_or_recover().frame_surface(hwnd).unwrap();
        let blank = surface.lock_or_recover().pel(1, 1);
        // Each case: the count at the loop's start, what the other thread
        // does meanwhile, and whether the outline is there in the end.
        for (hidden, others, there) in [(0, &[false][..], false), (0, &[false, true], true), (1, &[true], true), (1, &[true, false], false), (0, &[], true)] {
            let mut s = start;
            (s.hidden, s.shown) = (hidden, (hidden == 0).then_some(at(1)));
            if let Some(r) = s.shown { l.invert_outline(false, hps, r, s.border); }
            l.shared.window_mgr.lock_or_recover().tracks.insert(0, s);
            let before = s.shown;
            for &show in others { l.win_show_track_rect(0, hwnd, show); }
            l.move_outline(&mut s, at(40));
            l.put_track(0, &s, before);
            let t = l.shared.window_mgr.lock_or_recover().tracks.remove(&0).unwrap();
            assert_eq!((t.shown, t.current), (there.then_some(at(40)), at(40)), "{hidden} {others:?}");
            let pels = { let s = surface.lock_or_recover(); (s.pel(1, 1), s.pel(40, 1)) };
            assert_eq!(pels.0, blank, "{hidden} {others:?}: nothing left where it was");
            assert_eq!(pels.1 != blank, there, "{hidden} {others:?}");
            if let Some(r) = t.shown { l.invert_outline(false, hps, r, t.border); }
        }
    }

    /// WinShowTrackRect counts hides; FALSE without a tracking there.
    #[test]
    fn show_track_rect_counts_hides() {
        let (l, hwnd) = setup(TF_MOVE, &[]);
        assert_eq!(val(l.win_show_track_rect(0, hwnd, false)), 0, "no tracking");
        let s = TrackSession {
            hwnd, call: (RET, GuestPtr::narrow(PTI)), tracker: Tracker::new(TrackInfo::default(), (0, 0)), current: Rectl::default(),
            hps: 0, own_ps: false, border: (1, 1), shown: Some(Rectl::default()), hidden: 0, capture: hwnd,
            prev_capture: Capture::default(), end_on: 0, resuming: false, frame: 0, ask_block: 0, answered: None,
        };
        l.shared.window_mgr.lock_or_recover().tracks.insert(0, s);
        let hidden = |l: &Loader| { let wm = l.shared.window_mgr.lock_or_recover(); (wm.tracks[&0].hidden, wm.tracks[&0].shown.is_some()) };
        l.win_show_track_rect(0, hwnd, false);
        l.win_show_track_rect(0, hwnd, false);
        assert_eq!(hidden(&l), (2, false));
        l.win_show_track_rect(0, hwnd, true);
        assert_eq!(hidden(&l), (1, false), "still hidden once");
        l.win_show_track_rect(0, hwnd, true);
        assert_eq!(hidden(&l), (0, true), "shown again");
        assert_eq!(val(l.win_show_track_rect(0, hwnd, true)), 1, "an extra show does nothing");
        assert_eq!(hidden(&l), (0, true));
    }

    /// Code review 2026-12-04: WinShowTrackRect copied the session under
    /// one lock and put it back under another, so a tracking that ended in
    /// between came back, and changes made in between were undone. It now
    /// changes the session in place, draws after the lock, and never adds
    /// one: a session gone meanwhile stays gone.
    #[test]
    fn show_track_rect_changes_the_session_in_place_and_draws_after_the_lock() {
        let (l, hwnd) = setup(TF_MOVE, &[]);
        let hps = l.shared.window_mgr.lock_or_recover().create_ps(hwnd);
        let r = Rectl { left: 1, bottom: 1, right: 9, top: 9 };
        let s = TrackSession {
            hwnd, call: (RET, GuestPtr::narrow(PTI)), tracker: Tracker::new(TrackInfo::default(), (0, 0)), current: r,
            hps, own_ps: false, border: (1, 1), shown: Some(r), hidden: 0, capture: hwnd,
            prev_capture: Capture::default(), end_on: 0, resuming: true, frame: 0, ask_block: 0, answered: None,
        };
        l.shared.window_mgr.lock_or_recover().tracks.insert(3, s);
        // Drawing on `hps` takes the window manager: this would deadlock if
        // it ran under the lock.
        assert_eq!(val(l.win_show_track_rect(0, hwnd, false)), 1);
        assert_eq!(val(l.win_show_track_rect(0, hwnd, false)), 1);
        assert_eq!(val(l.win_show_track_rect(0, hwnd, true)), 1);
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let t = &wm.tracks[&3];
            assert_eq!((t.hidden, t.shown, t.resuming, t.current), (1, None, true, r), "the rest untouched");
        }
        l.shared.window_mgr.lock_or_recover().tracks.remove(&3);
        assert_eq!(val(l.win_show_track_rect(0, hwnd, true)), 0, "ended: FALSE");
        assert!(l.shared.window_mgr.lock_or_recover().tracks.is_empty(), "and not brought back");
    }

    /// A bad TRACKINFO pointer fails; no session is left.
    #[test]
    fn an_unreadable_trackinfo_fails() {
        let (l, hwnd) = setup(TF_MOVE, &[]);
        assert_eq!(val(l.win_track_rect(0, 890, RET, hwnd, 0, GuestPtr::narrow(0xFFFF_FFF0))), 0);
        assert!(l.shared.window_mgr.lock_or_recover().tracks.is_empty());
    }

    #[test]
    fn the_outline_is_four_strips_or_the_whole_rectangle() {
        let r = Rectl { left: 10, bottom: 20, right: 110, top: 70 };
        let s = outline_strips(r, (2, 3));
        assert_eq!(s, vec![(10, 67, 109, 69), (10, 20, 109, 22), (10, 23, 11, 66), (108, 23, 109, 66)]);
        // Every pel of the border once: the strips do not overlap.
        let area: i32 = s.iter().map(|&(x1, y1, x2, y2)| (x2 - x1 + 1) * (y2 - y1 + 1)).sum();
        assert_eq!(area, 100 * 50 - 96 * 44);
        assert_eq!(outline_strips(Rectl { left: 0, bottom: 0, right: 4, top: 50 }, (2, 2)), vec![(0, 0, 3, 49)], "too narrow");
        assert_eq!(outline_strips(Rectl { left: 5, bottom: 5, right: 5, top: 9 }, (1, 1)), vec![], "empty");
        assert_eq!(outline_strips(r, (0, 0)).len(), 4, "a border of 0 is 1 pel");
    }
}
