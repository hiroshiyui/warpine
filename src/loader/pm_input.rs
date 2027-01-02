// SPDX-License-Identifier: GPL-3.0-or-later

//! The system input queue: keyboard and pointer input in arrival order.
//!
//! PM routes an input event only when a thread reads it, not when it
//! arrives, so a key typed right after a key that moves the focus goes to
//! the new focus window. The GUI thread therefore does not post keystrokes to
//! a window's queue: it appends them here, and `WinGetMsg` / `WinPeekMsg` /
//! the modal dialog loop take the oldest event when its target window
//! belongs to the reading thread's queue. As in PM:
//!
//! - a thread reads its posted messages, then input, then `WM_PAINT`, then
//!   `WM_TIMER` ([`WindowManager::next_queued`], [`Rank`]);
//! - input is taken in order: an event for another thread's window blocks
//!   the events behind it until that thread has read it;
//! - a key goes to the focus window at the time it is read (`key_target`),
//!   and a typed character is encoded in that window's queue codepage then.
//!
//! Pointer input is routed when it is read too (ADR-0051). The PM Guide
//! ("Capturing Mouse Input") posts a mouse message "to the window that is
//! under the mouse pointer at the time the system reads the mouse input
//! events from the system message queue", and its events are "strictly
//! ordered so that a new event cannot be processed until all previous events
//! are fully processed": a key typed after a click goes to another window
//! "only if that window became active as a result of the mouse click". So
//! the GUI thread queues a pointer event in desktop coordinates
//! ([`InputEvent::Pointer`]), and when the event reaches the head of the
//! queue and its thread looks for input ([`WindowManager::take_up_input`]):
//!
//! - it is hit-tested: the capture window, a built-in control held with
//!   button 1, else the window under the pointer (a disabled frame takes
//!   none; a button-1 message goes to the built-in control under it);
//! - a button press activates its frame (`WM_ACTIVATE`, posted, so read
//!   before the click) and a button-1 press beside the focused control takes
//!   the focus from it;
//! - it becomes an [`InputEvent::Window`] for that window.
//!
//! The window under the pointer is the deepest visible window there (any
//! class; static controls let the pointer through; a disabled window takes
//! nothing). A window whose class has `CS_HITTEST` is asked `WM_HITTEST`
//! first, when the event is read (the PM Reference: "when an application
//! requests a message through WinPeekMsg or WinGetMsg"): `HT_NORMAL` takes
//! the message, `HT_TRANSPARENT` passes it to the windows beneath,
//! `HT_DISCARD` and `HT_ERROR` drop it (`HT_ERROR` still activates the frame
//! of a press). The reading thread makes that call ([`HitAsk`]) and reads
//! again (ADR-0058).
//!
//! Mouse moves are coalesced: a move queued right behind another move that
//! is not yet routed replaces it.
//!
//! Clicks on frame chrome (title bar, buttons, sizing border) stay with the
//! GUI thread, which activates the frame at once; it first fixes the target
//! of the keys still waiting ([`WindowManager::pin_pending_input`]), since
//! they were typed for the old active window.

use std::collections::VecDeque;

use super::constants::{
    KC_CHAR, WS_DISABLED, WM_BUTTON1DBLCLK, WM_BUTTON1DOWN, WM_BUTTON1UP, WM_BUTTON2DBLCLK,
    WM_BUTTON2DOWN, WM_BUTTON3DBLCLK, WM_BUTTON3DOWN, WM_CHAR, WM_CHAR_REPEAT_SHIFT, WM_MOUSEMOVE,
    WM_PAINT, WM_TIMER, KC_VIRTUALKEY, KC_KEYUP, KC_SHIFT, KC_CTRL, KC_ALT, WM_CHAR_VKEY_SHIFT,
    WM_VSCROLL, WM_HSCROLL, SBS_VERT, WM_BUTTON1CLICK, WM_BUTTON2CLICK, WM_BUTTON3CLICK,
    WM_BUTTON2UP, WM_BUTTON3UP, WM_CHORD, WM_OPEN, WM_TEXTEDIT, WM_SINGLESELECT, WM_BEGINSELECT, WM_ENDSELECT,
};
use super::mutex_ext::MutexExt;
use super::pm_types::{OS2Message, WindowManager};

/// At most this many events wait in the queue; later ones are dropped (a
/// thread that stopped reading its queue cannot make it grow without bound).
pub const MAX_INPUT_EVENTS: usize = 1024;

/// One event of the system input queue.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    /// A key press or release: the `WM_CHAR` parameters, for the focus
    /// window at the time the event is read.
    Key { mp1: u32, mp2: u32 },
    /// A typed character (SDL text input), encoded when the event is read.
    Char(char),
    /// A key press with the character it typed, or its release
    /// (`gui/typing.rs`): one `WM_CHAR`, the character encoded when the
    /// event is read; in a release without `KC_CHAR`.
    Typed { mp1: u32, mp2: u32, ch: char },
    /// A message for a window already fixed (a pointer event taken up, a
    /// key whose target a click on frame chrome fixed, a drag message).
    Window { hwnd: u32, msg: u32, mp1: u32, mp2: u32 },
    /// A pointer message (`WM_MOUSEMOVE`, `WM_BUTTONn*`) at desktop point
    /// `(x, y)` (bottom-left origin), hit-tested when it is read; `mp2` is
    /// its second parameter (the `KC_*` flags in the high word).
    Pointer { msg: u32, x: i32, y: i32, mp2: u32 },
    /// A press on the chrome of `frame`, whose procedure the program
    /// subclassed, at desktop point `(x, y)` (ADR-0058 addendum
    /// 2026-12-11): the frame is asked `WM_HITTEST` when its thread reads
    /// it, and the GUI thread hears the answer (`GUIMessage::ChromeAnswer`,
    /// `id` its press). It is never delivered as a message.
    Chrome { frame: u32, x: i32, y: i32, id: u32 },
    /// What an input method composes, or its result, in a process that
    /// makes input method calls (`im32.rs`): for window `hwnd`, or 0 for
    /// the focus window when the event is read. Never delivered as it is:
    /// it becomes messages sent to the window.
    Compose { hwnd: u32, what: Box<super::im32::Composed> },
    Result { hwnd: u32, text: String },
}

/// `WM_CONTEXTMENU` (Warp 4): mp1 = the pointer position in the window, mp2
/// = `MPFROM2SHORT(0, fPointer)`, where, unlike elsewhere, TRUE is the
/// keyboard (Shift+F10) and FALSE the pointer (its page).
pub const WM_CONTEXTMENU: u32 = 0x0424;
/// mp2 of a `WM_CONTEXTMENU` the keyboard asked for.
pub const MENU_BY_KEY: u32 = 1 << 16;

/// The parameters of pointer message `msg` at `point` (packed) in its
/// window: the point and `mp2`, but for the messages whose pages have them
/// otherwise.
pub fn pointer_params(msg: u32, point: u32, mp2: u32) -> (u32, u32) {
    match msg {
        WM_OPEN | WM_TEXTEDIT => (1, point),
        WM_CHORD => (0, mp2),
        _ => (point, mp2),
    }
}

/// mp2 of pointer message `msg` made of what was done with the buttons
/// (`gui/gestures.rs`), the `KC_*` flags `keys` held: the hit-test result
/// (`HT_NORMAL`) and, for a click, the keys; TRUE for what is asked for by
/// the pointer.
pub fn gesture_mp2(msg: u32, keys: u32) -> u32 {
    match msg {
        WM_BUTTON1CLICK | WM_BUTTON2CLICK | WM_BUTTON3CLICK => keys << 16,
        WM_SINGLESELECT | WM_BEGINSELECT | WM_ENDSELECT | super::pm_drag::WM_BEGINDRAG | super::pm_drag::WM_ENDDRAG => 1,
        _ => 0,
    }
}

/// Whether `msg` tells of the pointer: a move, a button, or what was done
/// with them.
pub fn is_pointer_message(msg: u32) -> bool {
    matches!(msg, WM_MOUSEMOVE | WM_BUTTON1DOWN..=WM_BUTTON3DBLCLK) || is_made_message(msg)
}

/// Whether `msg` is made of what was done with the buttons, or asked for
/// with it (`gui/gestures.rs`).
fn is_made_message(msg: u32) -> bool {
    matches!(msg, WM_CHORD..=WM_BUTTON3CLICK | WM_SINGLESELECT | WM_OPEN | WM_CONTEXTMENU | WM_TEXTEDIT | WM_BEGINSELECT
        | WM_ENDSELECT | super::pm_drag::WM_BEGINDRAG | super::pm_drag::WM_ENDDRAG)
}
/// Lines one wheel notch scrolls (`WM_VSCROLL` `SB_LINEUP` /
/// `SB_LINEDOWN` to the window under the pointer, as OS/2 wheel drivers
/// send; Warp 4 has no wheel message).
pub const WHEEL_LINES: i32 = 3;

/// Whether the `WM_CHAR` `(mp1, mp2)` presses the key system value
/// `spec` names (`SV_CONTEXTMENUKB`, `SV_BEGINDRAGKB`: low word the `VK_*`
/// key, high word the `KC_SHIFT` / `KC_CTRL` / `KC_ALT` held, the others
/// not); 0 names none.
pub fn is_system_key(spec: i32, mp1: u32, mp2: u32) -> bool {
    let (vk, kc) = (spec as u32 & 0xFFFF, (spec as u32 >> 16) & (KC_SHIFT | KC_CTRL | KC_ALT));
    let fs = mp1 & 0xFFFF;
    vk != 0 && fs & KC_VIRTUALKEY != 0 && fs & KC_KEYUP == 0 && fs & (KC_SHIFT | KC_CTRL | KC_ALT) == kc
        && mp2 >> WM_CHAR_VKEY_SHIFT == vk
}

/// The `WM_CHAR` parameters `(mp1, mp2)` of typed character `ch` in
/// codepage `cp`: `KC_CHAR` with a repeat count of one, and the character in
/// mp2 — a single byte, or for a double-byte character the lead byte in the
/// low byte and the trail byte in the high byte. `None` for a control
/// character or one the codepage cannot represent.
pub fn char_message(ch: char, cp: u32) -> Option<(u32, u32)> {
    if ch.is_control() {
        return None;
    }
    let mut utf8 = [0u8; 4];
    let s = ch.encode_utf8(&mut utf8);
    let chr = match super::codepage::cp_encode(s, cp)[..] {
        // `cp_encode` substitutes '?' for unrepresentable characters.
        [b] if b != b'?' || ch == '?' => b as u32,
        [lead, trail] => lead as u32 | ((trail as u32) << 8),
        _ => return None,
    };
    Some((KC_CHAR | (1 << WM_CHAR_REPEAT_SHIFT), chr))
}

/// The `WM_CHAR` parameters of typed character `ch` in codepage 1208
/// (UTF-8, ADR-0184 step 5): one message a byte of its UTF-8, each
/// `KC_CHAR` with a repeat count of one; none for a control character.
pub fn utf8_char_messages(ch: char) -> Vec<(u32, u32)> {
    if ch.is_control() { return Vec::new(); }
    let mut buf = [0u8; 4];
    ch.encode_utf8(&mut buf).bytes().map(|b| (KC_CHAR | (1 << WM_CHAR_REPEAT_SHIFT), u32::from(b))).collect()
}

/// What reading the head of the input queue gives.
enum Head {
    /// The event goes to `hmq` as this message.
    Deliver { hmq: u32, msg: OS2Message },
    /// A pointer event whose thread is that of queue `hmq`: it must be taken
    /// up there ([`WindowManager::take_up_input`]) before it is delivered.
    TakeUp { hmq: u32 },
    /// The event cannot be delivered (no window or queue, a character the
    /// codepage lacks): drop it.
    Drop,
}

/// Whether `msg` presses a mouse button (`WM_BUTTONnDOWN` / `WM_BUTTONnDBLCLK`).
fn is_press(msg: u32) -> bool {
    matches!(msg, WM_BUTTON1DOWN | WM_BUTTON1DBLCLK | WM_BUTTON2DOWN | WM_BUTTON2DBLCLK
        | WM_BUTTON3DOWN | WM_BUTTON3DBLCLK)
}

/// Pack a point as a pointer message's mp1, `MPFROM2SHORT(x, y)`.
pub fn pack_point(x: i32, y: i32) -> u32 {
    (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16)
}

/// `CS_HITTEST` (`<pmwin.h>`): windows of the class are asked `WM_HITTEST`.
pub const CS_HITTEST: u32 = 0x0000_0008;
pub const WM_HITTEST: u32 = 0x000C;
pub const HT_NORMAL: i32 = 0;
pub const HT_TRANSPARENT: i32 = -1;
pub const HT_DISCARD: i32 = -2;
pub const HT_ERROR: i32 = -3;
/// Most windows one pointer event may pass through (`HT_TRANSPARENT`).
const MAX_HIT_SKIPS: usize = 64;
/// How deep the search for the window under the pointer goes.
const MAX_HIT_DEPTH: usize = 64;

/// `QS_*` flags of `WinQueryQueueStatus` (`<pmwin.h>`).
pub const QS_KEY: u32 = 0x0001;
pub const QS_MOUSEBUTTON: u32 = 0x0002;
pub const QS_MOUSEMOVE: u32 = 0x0004;
pub const QS_TIMER: u32 = 0x0008;
pub const QS_PAINT: u32 = 0x0010;
pub const QS_POSTMSG: u32 = 0x0020;
pub const QS_SEM1: u32 = 0x0040;
pub const QS_SEM2: u32 = 0x0080;
pub const QS_SEM3: u32 = 0x0100;
pub const QS_SEM4: u32 = 0x0200;
pub const QS_SENDMSG: u32 = 0x0400;
pub const WM_SEM1: u32 = 0x0025;
pub const WM_SEM2: u32 = 0x0026;
pub const WM_SEM3: u32 = 0x0027;
pub const WM_SEM4: u32 = 0x0028;

/// One thing in a queue as `WinQueryQueueStatus` tells them apart: a
/// queued message, an input event (its serial number) or a message another
/// program sent, with its `QS_*` flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusKey {
    Message { flag: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32 },
    Input { flag: u32, seq: u64 },
    Sent { hwnd: u32, id: Option<u64>, kind: super::pm_remote::SentKind },
}

impl StatusKey {
    fn flag(&self) -> u32 {
        match *self {
            StatusKey::Message { flag, .. } | StatusKey::Input { flag, .. } => flag,
            StatusKey::Sent { .. } => QS_SENDMSG,
        }
    }
}

/// The `QS_*` flag of message `msg` in a queue.
fn status_flag(msg: u32) -> u32 {
    match msg {
        WM_CHAR => QS_KEY,
        WM_MOUSEMOVE => QS_MOUSEMOVE,
        m if is_pointer_message(m) => QS_MOUSEBUTTON,
        WM_PAINT => QS_PAINT,
        WM_TIMER => QS_TIMER,
        WM_SEM1 => QS_SEM1,
        WM_SEM2 => QS_SEM2,
        WM_SEM3 => QS_SEM3,
        WM_SEM4 => QS_SEM4,
        _ => QS_POSTMSG,
    }
}

/// A pointer event at the head of the input queue whose window is to be
/// asked `WM_HITTEST` by the thread of queue `hmq` before it is read:
/// `WM_HITTEST(mp1 = the point in `hwnd`'s coordinates, mp2 = 0)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitAsk {
    pub hmq: u32,
    pub hwnd: u32,
    pub mp1: u32,
}

/// Where a pointer event goes: its window and the point in that window's
/// coordinates, and the frame it lies in (activated by a press).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerTarget {
    pub hwnd: u32,
    pub x: i32,
    pub y: i32,
    pub frame: u32,
    /// The window was chosen by the capture or a held control, not by the
    /// pointer's position: a press does not activate or move the focus.
    pub held: bool,
}

/// Where a queued message ranks when a thread reads its queue. The PM
/// Reference ranks `WM_TIMER` "lower than all other messages except
/// WM_SEM4" and the `WM_PAINT` / `WM_TIMER` messages the system generates
/// below `WM_SEM2`, itself "lower than any other message", and `WM_SEM1`
/// "higher than any other type of message": input comes behind the posted
/// messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rank {
    Sem1,
    Posted,
    Sem2,
    Paint,
    Sem3,
    Timer,
    Sem4,
}

impl Rank {
    pub fn of(msg: u32) -> Rank {
        match msg {
            WM_SEM1 => Rank::Sem1,
            WM_SEM2 => Rank::Sem2,
            WM_PAINT => Rank::Paint,
            WM_SEM3 => Rank::Sem3,
            WM_TIMER => Rank::Timer,
            WM_SEM4 => Rank::Sem4,
            _ => Rank::Posted,
        }
    }
}

impl WindowManager {
    /// `WinGetMsg` / `WinPeekMsg` / the modal loop: the next message for
    /// queue `hmq` that passes `pass`, in PM's order — its posted messages
    /// in the order they were posted, then input from the system input
    /// queue, then `WM_PAINT`, then `WM_TIMER` (see [`Rank`]). Removed from
    /// its queue when `remove` is set.
    pub fn next_queued(&mut self, hmq: u32, remove: bool, pass: impl Fn(&WindowManager, &OS2Message) -> bool)
        -> Option<OS2Message>
    {
        let found = self.find_queued(hmq, remove, pass)?;
        let mq = self.get_mq(hmq)?;
        Some(self.note_read(&mq, found))
    }

    /// The message [`Self::next_queued`] would find, left in the queue and
    /// not noted as read (`pm_checkfilter.rs`).
    pub fn peek_queued(&mut self, hmq: u32, pass: impl Fn(&WindowManager, &OS2Message) -> bool) -> Option<OS2Message> {
        self.find_queued(hmq, false, pass)
    }

    fn find_queued(&mut self, hmq: u32, remove: bool, pass: impl Fn(&WindowManager, &OS2Message) -> bool)
        -> Option<OS2Message>
    {
        let mq_arc = self.get_mq(hmq)?;
        // Set again below for simulated input that says so.
        if remove { mq_arc.lock_or_recover().last_no_record = false; }
        // A click at the head of the input queue takes effect first: the
        // activation messages it posts are read before it.
        self.im_follow_focus();
        self.take_up_input(hmq);
        // Or for messages sent to its windows, which the thread runs first.
        let sent = self.has_sent(hmq);
        let asking = sent || self.hit_ask.is_some_and(|a| a.hmq == hmq);
        // The queue's lock is held only while it is searched: reading input
        // may lock other queues.
        let take = |wm: &WindowManager, rank: Rank| {
            let mut mq = mq_arc.lock_or_recover();
            let i = mq.messages.iter().position(|m| Rank::of(m.msg) == rank && pass(wm, m))?;
            if remove { mq.messages.remove(i) } else { mq.messages.get(i).cloned() }
        };
        if let Some(m) = take(self, Rank::Sem1) { return Some(m); }
        let posted = take(self, Rank::Posted);
        // It is done with the input it read before, and with what that
        // posted to it: a message its filter keeps back waits still.
        if posted.is_none() && !sent && !mq_arc.lock_or_recover().messages.iter().any(|m| Rank::of(m.msg) == Rank::Posted) {
            self.handling.remove(&hmq);
        }
        posted.or_else(|| {
            // Input waits for its WM_HITTEST answer; so do paint and timers.
            if asking { return None; }
            let probe = loop {
                match self.next_input(hmq, false, |_| true) {
                    // What was made of the buttons holds nothing back for a
                    // thread that reads the mouse's own messages only (a
                    // tracking of its own): it is posted, and read later.
                    Some(probe) if is_made_message(probe.msg) && !pass(self, &probe) => {
                        self.handling.insert(hmq);
                        let Some(m) = self.next_input(hmq, true, |_| true) else { break None };
                        mq_arc.lock_or_recover().post(m);
                    }
                    probe => break probe,
                }
            };
            match probe {
                Some(probe) if pass(self, &probe) =>
                    if remove {
                        self.handling.insert(hmq);
                        self.next_input(hmq, true, |_| true)
                    } else { Some(probe) },
                _ => [Rank::Sem2, Rank::Paint, Rank::Sem3, Rank::Timer, Rank::Sem4].into_iter().find_map(|rank| take(self, rank)),
            }
        })
    }

    /// A message the thread of queue `mq` reads: stamped with the time and
    /// pointer position now if it has none yet (one put into the queue
    /// without `PM_MsgQueue::post`), and remembered as the queue's last message
    /// (`WinQueryMsgTime` / `WinQueryMsgPos`).
    fn note_read(&self, mq: &std::sync::Arc<std::sync::Mutex<super::pm_types::PM_MsgQueue>>,
                 mut m: OS2Message) -> OS2Message {
        if m.time == 0 {
            m.time = super::stubs::ms_count();
            (m.x, m.y) = self.key_state.pointer.get();
        }
        let mut q = mq.lock_or_recover();
        q.last_msg_time = m.time;
        q.last_msg_pos = (m.x, m.y);
        m
    }

    /// Append `ev` to the system input queue and wake the thread that is to
    /// read the oldest event.
    pub fn post_input(&mut self, ev: InputEvent) {
        // A journal-playback hook disables the keyboard and mouse (the PM
        // Reference; pm_journal.rs): the event is dropped, and a desktop
        // server's acknowledged.
        // So does WinEnablePhysInput.
        if self.hooks.playback().is_some() || self.key_state.phys_input_off {
            if let Some(t) = self.input_tag && !self.input.iter().any(|q| q.token == Some(t)) { self.ack_input(t); }
            return;
        }
        self.post_played_input(ev);
    }

    /// [`Self::post_input`] for an event a journal-playback hook played.
    pub fn post_played_input(&mut self, ev: InputEvent) { self.queue_input(ev, false); }

    /// Queue `ev`; `no_record` keeps it from the journal-record hooks.
    pub(super) fn queue_input(&mut self, ev: InputEvent, no_record: bool) {
        // A text program's window without a message queue in the process:
        // nobody would ever read it, and a desktop server waiting for that
        // held the next programs' clicks and keys for up to 5 s (its token,
        // not taken, is acknowledged at once).
        if self.vio_frame != 0 && self.msg_queues.is_empty() { return; }
        let ev = self.journalled.mapped(ev);
        if self.input.len() >= MAX_INPUT_EVENTS && !self.make_input_room(&ev) {
            log::warn!("system input queue full: event dropped");
            return;
        }
        let pos = self.key_state.pointer.get();
        // Input from the desktop server (ADR-0052) carries its token, which
        // is acknowledged once the program has read the event (ADR-0160).
        let token = self.input_tag;
        if token.is_some() { self.input_tag_used = true; }
        let time = super::stubs::ms_count();
        self.input_seq += 1;
        let seq = self.input_seq;
        // A move right behind a move not yet routed replaces it (not the
        // head while its window is being asked WM_HITTEST).
        if let InputEvent::Pointer { msg: WM_MOUSEMOVE, mp2, .. } = ev
            && (self.input.len() > 1 || self.hit_ask.is_none())
            && let Some(last) = self.input.back_mut()
            && last.no_record == no_record
            && matches!(last.ev, InputEvent::Pointer { msg: WM_MOUSEMOVE, mp2: m, .. } if m == mp2)
        {
            let old = std::mem::replace(last, QueuedInput { ev, time, pos, token, seq, no_record, ..QueuedInput::default() });
            if let Some(t) = old.token && Some(t) != token && !self.input.iter().any(|q| q.token == Some(t)) {
                self.ack_input(t);
            }
            self.wake_input_reader();
            return;
        }
        self.input.push_back(QueuedInput { ev, time, pos, token, seq, no_record, ..QueuedInput::default() });
        self.wake_input_reader();
    }

    /// Room for `ev` in a full input queue: the oldest move goes, which the
    /// next one makes good; and what goes up again is always taken, up to
    /// as many again, so that no key or button stays down for a program
    /// that did not read for long. Whether there is room.
    fn make_input_room(&mut self, ev: &InputEvent) -> bool {
        let is_move = |ev: &InputEvent| matches!(ev, InputEvent::Pointer { msg: WM_MOUSEMOVE, .. });
        // (The head may be the event its window is asked about.)
        if let Some(i) = self.input.iter().skip(1).position(|q| is_move(&q.ev)).map(|i| i + 1) {
            let gone = self.input.remove(i);
            if let Some(t) = gone.and_then(|q| q.token) && !self.input.iter().any(|q| q.token == Some(t)) { self.ack_input(t); }
            return true;
        }
        let goes_up = matches!(ev, InputEvent::Key { mp1, .. } | InputEvent::Typed { mp1, .. } if mp1 & KC_KEYUP != 0)
            || matches!(ev, InputEvent::Pointer { msg: WM_BUTTON1UP | WM_BUTTON2UP | WM_BUTTON3UP, .. });
        goes_up && self.input.len() < 2 * MAX_INPUT_EVENTS
    }

    /// Remove the oldest input event. When it is the last one of a desktop
    /// server event still waiting, the server hears that it was taken, with
    /// this process's active frame now (ADR-0052).
    fn pop_input(&mut self) {
        let Some(gone) = self.input.pop_front() else { return };
        self.hit_ask = None;
        if let Some(token) = gone.token
            && !self.input.iter().any(|q| q.token == Some(token)) {
            self.ack_input(token);
        }
    }

    /// A drag starts (`DrgDrag`): its loop takes the pointer input from
    /// here on, so pointer messages still waiting are not delivered (the
    /// drag channel has them already). Keys stay. Desktop server events
    /// whose input all went are acknowledged.
    pub fn drop_pointer_input(&mut self) {
        let is_pointer = |q: &QueuedInput| match q.ev {
            InputEvent::Pointer { .. } | InputEvent::Chrome { .. } => true,
            InputEvent::Window { msg, .. } => is_pointer_message(msg),
            _ => false,
        };
        let gone: Vec<u64> = self.input.iter().filter(|q| is_pointer(q)).filter_map(|q| q.token).collect();
        self.input.retain(|q| !is_pointer(q));
        let mut acked = Vec::new();
        for token in gone {
            if !acked.contains(&token) && !self.input.iter().any(|q| q.token == Some(token)) {
                acked.push(token);
                self.ack_input(token);
            }
        }
    }

    /// Whether the program is done with all input it was given: none waits,
    /// and each thread that read some has come back for more.
    pub fn input_done(&self) -> bool { self.input.is_empty() && self.handling.is_empty() }

    /// Tell the desktop server that its input event `token` was taken.
    pub fn ack_input(&mut self, token: u64) {
        if self.input_ack.is_none() { return; }
        let active = self.activation_report();
        if let Some(ack) = &self.input_ack {
            ack(token, active);
        }
    }

    /// Fix the target of every key still waiting to the window that would
    /// get it now: called before the GUI thread itself moves the focus (a
    /// click), since those keys were typed before that.
    pub fn pin_pending_input(&mut self) {
        let pending = std::mem::take(&mut self.input);
        for queued in pending {
            let ev = match queued.ev {
                // Pointer events are hit-tested when read anyway.
                InputEvent::Window { .. } | InputEvent::Pointer { .. } | InputEvent::Chrome { .. } => queued.ev.clone(),
                InputEvent::Compose { hwnd: 0, ref what } => InputEvent::Compose { hwnd: self.key_target(), what: what.clone() },
                InputEvent::Result { hwnd: 0, ref text } => InputEvent::Result { hwnd: self.key_target(), text: text.clone() },
                InputEvent::Compose { .. } | InputEvent::Result { .. } => queued.ev.clone(),
                _ => match self.resolve_input(&queued) {
                    // A character of several UTF-8 bytes: each its message.
                    Head::Deliver { hmq, msg } if let Some(ch) = self.utf8_multibyte(&queued.ev, hmq) => {
                        // Each byte's message its own sequence number, as
                        // `split_utf8_char` gives them (code review
                        // 2026-12-11: WinQueryQueueStatus tells events apart
                        // by it).
                        for (i, (mp1, mp2)) in utf8_char_messages(ch).into_iter().enumerate() {
                            let ev = InputEvent::Window { hwnd: msg.hwnd, msg: WM_CHAR, mp1, mp2 };
                            let seq = if i == 0 { queued.seq } else { self.input_seq += 1; self.input_seq };
                            self.input.push_back(QueuedInput { ev, skip: Vec::new(), seq, ..queued.clone() });
                        }
                        continue;
                    }
                    Head::Deliver { msg, .. } =>
                        InputEvent::Window { hwnd: msg.hwnd, msg: msg.msg, mp1: msg.mp1, mp2: msg.mp2 },
                    Head::Drop => continue,
                    Head::TakeUp { .. } => unreachable!("only pointer events and compositions are taken up"),
                },
            };
            self.input.push_back(QueuedInput { ev, ..queued });
        }
    }

    /// The oldest input event as a message for queue `hmq`, if it is meant
    /// for that queue and passes `pass`; removed from the input queue when
    /// `remove` is set. Undeliverable events at the head are dropped on the
    /// way; an event for another queue stays and wakes that queue's thread.
    pub fn next_input(&mut self, hmq: u32, remove: bool, pass: impl Fn(&OS2Message) -> bool)
        -> Option<OS2Message>
    {
        self.take_up_input(hmq);
        loop {
            let head = self.resolve_input(self.input.front()?);
            match head {
                Head::Drop => self.pop_input(),
                Head::TakeUp { hmq: target } => {
                    if target != hmq {
                        self.wake_queue(target);
                        return None;
                    }
                    self.take_up_input(hmq);
                    // Still a pointer event: its window is to be asked
                    // WM_HITTEST first; a chrome press is only asked.
                    if matches!(self.input.front().map(|q| &q.ev), Some(InputEvent::Pointer { .. } | InputEvent::Chrome { .. })) {
                        return None;
                    }
                    // What an input method did: its messages go first.
                    if self.has_sent(hmq) { return None; }
                }
                Head::Deliver { hmq: target, msg } => {
                    if target != hmq {
                        self.wake_queue(target);
                        return None;
                    }
                    if self.split_utf8_char(target, &msg) { continue; }
                    if !pass(&msg) {
                        return None;
                    }
                    if remove {
                        if self.input.front().is_some_and(|q| q.no_record) && let Some(mq) = self.get_mq(hmq) {
                            mq.lock_or_recover().last_no_record = true;
                        }
                        self.pop_input();
                        // WinGetKeyState answers as of the input read last.
                        self.key_state.read_input(hmq, &msg);
                        self.wake_input_reader();
                    }
                    return Some(msg);
                }
            }
        }
    }

    /// `WinQueryQueueStatus`: the `QS_*` kinds of what waits for the thread
    /// of queue `hmq` — its queued messages, the input it is to read and
    /// messages other programs sent it — in the high word; in the low word
    /// those of them that came since its last call (the PM Reference: "the
    /// types of messages added since the last call"). 0 without the queue.
    pub fn queue_status(&mut self, hmq: u32) -> u32 {
        let Some(mq) = self.get_mq(hmq) else { return 0 };
        let mut now: Vec<StatusKey> = Vec::new();
        for q in &self.input {
            let flag = match &q.ev {
                InputEvent::Key { .. } | InputEvent::Char(_) | InputEvent::Typed { .. } => QS_KEY,
                InputEvent::Window { msg, .. } | InputEvent::Pointer { msg, .. } => status_flag(*msg),
                InputEvent::Chrome { .. } => status_flag(WM_BUTTON1DOWN),
                InputEvent::Compose { .. } | InputEvent::Result { .. } => QS_SENDMSG,
            };
            let reader = match self.resolve_input(q) {
                Head::Deliver { hmq, .. } | Head::TakeUp { hmq } => Some(hmq),
                Head::Drop => None,
            };
            if reader == Some(hmq) { now.push(StatusKey::Input { flag, seq: q.seq }); }
        }
        let mut q = mq.lock_or_recover();
        now.extend(q.messages.iter().map(|m| StatusKey::Message {
            // Input a program posted is a posted message, not input.
            flag: match status_flag(m.msg) { QS_KEY | QS_MOUSEBUTTON | QS_MOUSEMOVE => QS_POSTMSG, flag => flag },
            hwnd: m.hwnd, msg: m.msg, mp1: m.mp1, mp2: m.mp2,
        }));
        now.extend(q.sent.iter().map(|s| StatusKey::Sent { hwnd: s.hwnd, id: s.id, kind: s.kind }));
        let current = now.iter().fold(0, |acc, k| acc | k.flag());
        let added = now.iter().filter(|k| !q.status_seen.contains(k)).fold(0, |acc, k| acc | k.flag());
        q.status_seen = now.into_iter().collect();
        (current << 16) | added
    }

    /// Number of events in the system input queue.
    pub fn pending_input(&self) -> usize {
        self.input.len()
    }

    /// Where event `ev` goes if it is read now. A frame stands for its
    /// client, as for every message the GUI thread sends.
    fn resolve_input(&self, queued: &QueuedInput) -> Head {
        let ev = &queued.ev;
        if let InputEvent::Compose { hwnd, .. } | InputEvent::Result { hwnd, .. } = *ev {
            return match self.input_queue_of(if hwnd != 0 { hwnd } else { self.key_target() }) {
                Some(hmq) => Head::TakeUp { hmq },
                None => Head::Drop,
            };
        }
        if let InputEvent::Chrome { frame, .. } = *ev {
            return match self.input_queue_of(frame) {
                Some(hmq) => Head::TakeUp { hmq },
                None => Head::Drop,
            };
        }
        if let InputEvent::Pointer { msg, x, y, .. } = *ev {
            return match self.pointer_target_skipping(msg, x, y, &queued.skip).and_then(|t| self.pointer_queue(t.hwnd)) {
                Some(hmq) => Head::TakeUp { hmq },
                None => Head::Drop,
            };
        }
        let (hwnd, msg, mp1, mp2) = match *ev {
            // A key the system values assign (Shift+F10 for the pop-up
            // menu, the others none at first) asks for its message, for the
            // focus window and not from the pointer: no point.
            InputEvent::Key { mp1, mp2 } | InputEvent::Typed { mp1, mp2, .. } => match self.asked_by_key(mp1, mp2) {
                Some(WM_CONTEXTMENU) => (self.key_target(), WM_CONTEXTMENU, 0, MENU_BY_KEY),
                Some(msg) => (self.key_target(), msg, 0, 0),
                None => (self.key_target(), WM_CHAR, mp1, mp2),
            },
            InputEvent::Char(_) => (self.key_target(), WM_CHAR, 0, 0),
            InputEvent::Window { hwnd, msg, mp1, mp2 } => (hwnd, msg, mp1, mp2),
            InputEvent::Pointer { .. } | InputEvent::Chrome { .. } | InputEvent::Compose { .. } | InputEvent::Result { .. } => unreachable!("resolved above"),
        };
        let target = self.frame_to_client.get(&hwnd).copied().unwrap_or(hwnd);
        let (x, y) = queued.pos;
        if hwnd == 0 && matches!(ev, InputEvent::Window { .. }) {
            // The thread's that captured the pointer, if it still does.
            return match self.capture.thread_queue() {
                Some(hmq) => Head::Deliver { hmq, msg: OS2Message { hwnd, msg, mp1, mp2, time: queued.time, x, y, wide: None } },
                None => Head::Drop,
            };
        }
        // The window may have been destroyed since the event arrived.
        if self.get_window(target).is_none() {
            return Head::Drop;
        }
        let Some(hmq) = self.find_hmq_for_hwnd(target).or_else(|| self.find_hmq_for_hwnd(hwnd))
            .filter(|h| self.msg_queues.contains_key(h))
        else {
            return Head::Drop;
        };
        // In UTF-8 the first of the character's byte messages
        // (`split_utf8_char` makes the others).
        let message = |ch: char| {
            let cp = self.get_mq(hmq).map_or(0, |mq| mq.lock_or_recover().codepage);
            if cp == super::codepage::CP_UTF8 { utf8_char_messages(ch).first().copied() } else { char_message(ch, cp) }
        };
        let (mp1, mp2) = match *ev {
            InputEvent::Char(ch) => match message(ch) {
                Some(m) => m,
                None => return Head::Drop,
            },
            // The key goes on without a character the codepage lacks.
            InputEvent::Typed { ch, .. } if msg == WM_CHAR => match message(ch) {
                // (A release has no room for a character of several messages.)
                Some(_) if mp1 & KC_KEYUP != 0 && self.utf8_multibyte(ev, hmq).is_some() => (mp1, mp2),
                Some((_, chr)) if mp1 & KC_KEYUP != 0 => (mp1, mp2 | chr),
                Some((_, chr)) => (mp1 | KC_CHAR, mp2 | chr),
                None => (mp1, mp2),
            },
            _ => (mp1, mp2),
        };
        Head::Deliver { hmq, msg: OS2Message { hwnd: target, msg, mp1, mp2, time: queued.time, x, y, wide: None } }
    }

    /// `ev` as a character of several UTF-8 bytes for queue `hmq` in
    /// codepage 1208: the character.
    fn utf8_multibyte(&self, ev: &InputEvent, hmq: u32) -> Option<char> {
        let (InputEvent::Char(ch) | InputEvent::Typed { ch, .. }) = *ev else { return None };
        let cp = self.get_mq(hmq).map(|mq| mq.lock_or_recover().codepage)?;
        (cp == super::codepage::CP_UTF8 && ch.len_utf8() > 1).then_some(ch)
    }

    /// The head of the input queue as a character of several UTF-8 bytes
    /// for queue `hmq` in codepage 1208 (ADR-0184 step 5): it becomes that
    /// many `WM_CHAR` messages, a byte each, for `msg`'s window, as the
    /// keyboard gives a VIO program the bytes (`KbdCharIn`). Whether it did.
    fn split_utf8_char(&mut self, hmq: u32, msg: &OS2Message) -> bool {
        let Some(front) = self.input.front() else { return false };
        // (A release tells of the key only.)
        if msg.msg != WM_CHAR || msg.mp1 & KC_KEYUP != 0 { return false; }
        let Some(ch) = self.utf8_multibyte(&front.ev, hmq) else { return false };
        let Some(front) = self.input.pop_front() else { return false };
        for (i, (mp1, mp2)) in utf8_char_messages(ch).into_iter().enumerate().rev() {
            // The first is the key's message, if one typed it.
            let (mp1, mp2) = if i == 0 { (msg.mp1, msg.mp2) } else { (mp1, mp2) };
            let seq = if i == 0 { front.seq } else { self.input_seq += 1; self.input_seq };
            let ev = InputEvent::Window { hwnd: msg.hwnd, msg: WM_CHAR, mp1, mp2 };
            self.input.push_front(QueuedInput { ev, skip: Vec::new(), seq, ..front.clone() });
        }
        true
    }

    /// Wake the thread that is to read the oldest input event.
    fn wake_input_reader(&self) {
        if let Some(Head::Deliver { hmq, .. } | Head::TakeUp { hmq }) =
            self.input.front().map(|ev| self.resolve_input(ev))
        {
            self.wake_queue(hmq);
        }
    }

    /// The queue that reads input for window `hwnd` (a frame stands for its
    /// client), if it has one.
    pub(super) fn input_queue_of(&self, hwnd: u32) -> Option<u32> {
        let target = self.frame_to_client.get(&hwnd).copied().unwrap_or(hwnd);
        self.get_window(target)?;
        self.find_hmq_for_hwnd(target).or_else(|| self.find_hmq_for_hwnd(hwnd))
            .filter(|h| self.msg_queues.contains_key(h))
    }

    /// The queue of a pointer message for `hwnd`, 0 for the thread that
    /// captured the pointer.
    fn pointer_queue(&self, hwnd: u32) -> Option<u32> {
        if hwnd == 0 { self.capture.thread_queue() } else { self.input_queue_of(hwnd) }
    }

    /// Take up the pointer event at the head of the input queue for the
    /// thread of queue `hmq`: undeliverable events at the head are dropped;
    /// a pointer event for that queue is hit-tested now, has its effects (a
    /// press activates its frame, a button-1 press beside the focused
    /// control takes the focus away) and becomes a message for its window.
    /// An event for another queue is left for that queue's thread.
    pub fn take_up_input(&mut self, hmq: u32) {
        while let Some(front) = self.input.front() {
            // What an input method did becomes messages sent to the window.
            if let InputEvent::Compose { hwnd, .. } | InputEvent::Result { hwnd, .. } = front.ev {
                let hwnd = if hwnd != 0 { hwnd } else { self.key_target() };
                match self.input_queue_of(hwnd) {
                    None => { self.pop_input(); continue; }
                    Some(q) if q != hmq => return,
                    // One at a time: the window finds what its messages tell.
                    Some(_) => if self.has_sent(hmq) { return; },
                }
                // Its messages are not done with the event's end.
                self.handling.insert(hmq);
                let ev = front.ev.clone();
                self.pop_input();
                let target = self.frame_to_client.get(&hwnd).copied().unwrap_or(hwnd);
                match ev {
                    InputEvent::Compose { what, .. } => self.im_input(target, Ok(*what)),
                    InputEvent::Result { text, .. } => self.im_input(target, Err(text)),
                    _ => {}
                }
                if self.has_sent(hmq) { return; }
                continue;
            }
            // A chrome press: its frame's thread asks WM_HITTEST.
            if let InputEvent::Chrome { frame, x, y, .. } = front.ev {
                match self.input_queue_of(frame) {
                    None => { self.pop_input(); continue; }
                    Some(q) if q != hmq => return,
                    Some(_) => {
                        // Frame coordinates: the press is on its chrome.
                        let (fx, fy) = self.get_window(frame).map_or((0, 0), |w| (x - w.x, y - w.y));
                        self.hit_ask = Some(HitAsk { hmq, hwnd: frame, mp1: pack_point(fx, fy) });
                        return;
                    }
                }
            }
            let InputEvent::Pointer { msg, x, y, mp2 } = front.ev else { return };
            let target = self.pointer_target_skipping(msg, x, y, &front.skip);
            let asked = front.asked;
            let Some(t) = target.filter(|t| self.pointer_queue(t.hwnd).is_some()) else {
                self.pop_input();
                continue;
            };
            if self.pointer_queue(t.hwnd) != Some(hmq) {
                return;
            }
            // A CS_HITTEST window is asked first (by the reading thread).
            if !t.held && asked != t.hwnd && self.asks_hit_test(t.hwnd) {
                self.hit_ask = Some(HitAsk { hmq, hwnd: t.hwnd, mp1: pack_point(t.x, t.y) });
                return;
            }
            if is_press(msg) && !t.held {
                self.activate_by_click(t.frame);
                if msg == WM_BUTTON1DOWN || msg == WM_BUTTON1DBLCLK {
                    self.click_beside_focus(t.frame, t.hwnd);
                }
            }
            // The wheel (WM_VSCROLL, its tilt WM_HSCROLL): the window under
            // the pointer, or for a scroll bar its owner, with the id of
            // the scroll bar it scrolls by (0: none) rather than a point.
            let (hwnd, mp1) = if msg == WM_VSCROLL || msg == WM_HSCROLL {
                let over_bar = self.get_window(t.hwnd).is_some_and(|w| w.class_name == "WC_SCROLLBAR");
                let vertical = msg == WM_VSCROLL;
                if over_bar {
                    let id = self.get_window(t.hwnd).filter(|w| (w.style & SBS_VERT != 0) == vertical).map_or(0, |w| w.id);
                    (self.notify_target(t.hwnd), id)
                } else {
                    (t.hwnd, self.bar_of(t.hwnd, vertical, (t.x, t.y)))
                }
            } else {
                (t.hwnd, pack_point(t.x, t.y))
            };
            let (mp1, mp2) = pointer_params(msg, mp1, mp2);
            if let Some(front) = self.input.front_mut() {
                front.ev = InputEvent::Window { hwnd, msg, mp1, mp2 };
            }
            return;
        }
    }

    /// Where pointer message `msg` at desktop point `(x, y)` goes if it is
    /// read now: the capture window; for a move or a button-1 release the
    /// built-in control held with button 1; else the frame under the pointer
    /// unless it is disabled — a button-1 message there goes to the built-in
    /// control under the pointer, if any. `None`: no window takes it.
    pub fn pointer_target(&self, msg: u32, x: i32, y: i32) -> Option<PointerTarget> {
        self.pointer_target_skipping(msg, x, y, &[])
    }

    /// [`Self::pointer_target`] passing over the windows in `skip` (they
    /// answered `HT_TRANSPARENT`).
    pub fn pointer_target_skipping(&self, msg: u32, x: i32, y: i32, skip: &[u32]) -> Option<PointerTarget> {
        self.pointer_target_at(msg, x, y, skip).filter(|t| t.hwnd == 0 || self.takes_input(t.hwnd))
    }

    fn pointer_target_at(&self, msg: u32, x: i32, y: i32, skip: &[u32]) -> Option<PointerTarget> {
        if self.capture.thread_queue().is_some() {
            // The thread has it, not a window: the screen's coordinates.
            return Some(PointerTarget { hwnd: 0, x, y, frame: 0, held: true });
        }
        // One the system-modal window keeps from input has it in vain.
        if self.capture.hwnd() != 0 && self.takes_input(self.capture.hwnd()) {
            let hwnd = self.capture.hwnd();
            let (lx, ly) = self.pointer_local(hwnd, x, y);
            let frame = self.find_frame_for_hwnd(hwnd);
            return Some(PointerTarget { hwnd, x: lx, y: ly, frame, held: true });
        }
        if matches!(msg, WM_MOUSEMOVE | WM_BUTTON1UP)
            && let Some((hwnd, lx, ly)) = self.pressed_control_point(x, y)
            && self.takes_input(hwnd)
        {
            let frame = self.find_frame_for_hwnd(hwnd);
            return Some(PointerTarget { hwnd, x: lx, y: ly, frame, held: true });
        }
        let frame = self.z_hit_test(x, y)?;
        // The owner of a modal dialog is disabled: it takes no clicks (the
        // PM Guide: "disabled windows do not receive mouse messages").
        if self.frame_inert(self.find_frame_for_hwnd(frame)) {
            return None;
        }
        let (lx, ly) = self.pointer_local(frame, x, y);
        // The pointer on the frame's menu bar, or anywhere in the frame
        // while a pull-down is open, is the menu's: neither the client nor a
        // control under the pull-down takes its clicks.
        if let Some((menu, mx, my)) = self.menu_under_pointer(frame, lx, ly) && !skip.contains(&menu) {
            return Some(PointerTarget { hwnd: menu, x: mx, y: my, frame, held: false });
        }
        let (hwnd, lx, ly) = self.window_under_pointer(frame, lx, ly, skip).unwrap_or((frame, lx, ly));
        let _ = msg;
        Some(PointerTarget { hwnd, x: lx, y: ly, frame, held: false })
    }

    /// The menu bar of `frame` when point `(x, y)` in message coordinates
    /// is on it, or a pull-down of it is open; the point relative to it.
    fn menu_under_pointer(&self, frame: u32, x: i32, y: i32) -> Option<(u32, i32, i32)> {
        let menu = self.get_window(frame)?.menu_hwnd;
        self.get_window(menu).filter(|_| self.input_queue_of(menu).is_some())?;
        let (sx, sy) = self.frame_surface_point(frame, x, y);
        let (mx, my, cx, cy) = self.get_abs_rect_in_frame(menu);
        let on_bar = (mx..mx.saturating_add(cx)).contains(&sx) && (my..my.saturating_add(cy)).contains(&sy);
        (on_bar || self.pulldown_open(frame)).then_some((menu, sx - mx, sy - my))
    }

    /// Whether `frame`'s menu bar has a pull-down open.
    pub fn pulldown_open(&self, frame: u32) -> bool {
        let menu = self.get_window(frame).map_or(0, |w| w.menu_hwnd);
        self.get_window(menu).and_then(|m| m.control_state.get(&super::pm_menubar::OPEN_ITEM_KEY))
            .is_some_and(|&open| open != 0)
    }

    /// The deepest visible window of `frame` under point `(x, y)` in message
    /// coordinates (`pointer_local`), with the point relative to it: the
    /// topmost child there, then its topmost child there, and so on. Static
    /// controls let the pointer through, a disabled window takes nothing (a
    /// `CS_HITTEST` one is asked instead), windows in `skip` and the menu bar
    /// are passed over. `None`: the frame itself (its client).
    pub fn window_under_pointer(&self, frame: u32, x: i32, y: i32, skip: &[u32]) -> Option<(u32, i32, i32)> {
        let (sx, sy) = self.frame_surface_point(frame, x, y);
        let client = self.frame_to_client.get(&frame).copied();
        let mut at = frame;
        let mut found = None;
        'down: for _ in 0..MAX_HIT_DEPTH {
            let kids: Vec<u32> = self.get_window(at).map(|w| w.children.clone()).unwrap_or_default();
            for &h in kids.iter().rev() {
                let Some(w) = self.get_window(h) else { continue };
                // A standard frame's client counts as shown with its frame.
                if (!w.visible && Some(h) != client) || skip.contains(&h) || w.class_name == "#Menu"
                    || w.class_name == "WC_STATIC" {
                    continue;
                }
                let (ax, ay, cx, cy) = self.get_abs_rect_in_frame(h);
                // A combination box itself is only its entry row; below it
                // lies its list, or what is under the box.
                let bottom = if w.combo.is_some() { ay + cy - super::pm_combo::COMBO_ENTRY_H } else { ay };
                if !(sx >= ax && sx < ax + cx && sy >= bottom && sy < ay + cy) { continue; }
                if w.style & WS_DISABLED != 0 && !self.asks_hit_test(h) { break 'down; }
                at = h;
                if Some(h) != client { found = Some((h, sx - ax, sy - ay)); }
                continue 'down;
            }
            break;
        }
        // Dropped lists of combination boxes lie over their neighbours.
        if let Some(hit) = self.control_at(frame, sx, sy)
            && self.get_window(hit.0).is_some_and(|w| w.class_name == super::pm_controls::CLASS_LISTBOX)
            && self.get_window(hit.0).and_then(|w| self.get_window(w.parent)).is_some_and(|p| p.combo.is_some())
            && !skip.contains(&hit.0) {
            return Some(hit);
        }
        found
    }

    /// Message coordinates of `frame` (`pointer_local`) in its surface: a
    /// standard frame's client lies at its place there; a dialog's surface
    /// starts inside its left border.
    pub(super) fn frame_surface_point(&self, frame: u32, x: i32, y: i32) -> (i32, i32) {
        match self.get_window(frame) {
            Some(w) if !self.frame_to_client.contains_key(&frame) =>
                (x - super::constants::frame_border_width(w.frame_flags), y),
            _ => {
                let (cx, cy, _, _) = self.client_view(frame).unwrap_or_default();
                (x.saturating_add(cx), y.saturating_add(cy))
            }
        }
    }

    /// Whether a press on `frame`'s chrome is to ask it `WM_HITTEST` first:
    /// a standard frame whose procedure the program subclassed (ADR-0058
    /// addendum 2026-12-11; the built-in one would answer `HT_NORMAL`).
    pub fn asks_chrome_hit_test(&self, frame: u32) -> bool {
        self.frame_to_client.contains_key(&frame) && !self.is_vio_window(frame)
            && self.get_window(frame).is_some_and(|w| w.pfn_wp != 0)
    }

    /// The chrome press `id` no longer waits for its answer (the GUI thread
    /// gave up on it): out of the input queue, and its question withdrawn.
    pub fn take_chrome_input(&mut self, id: u32) {
        let frame = self.input.iter().find_map(|q| match q.ev {
            InputEvent::Chrome { frame, id: i, .. } if i == id => Some(frame),
            _ => None,
        });
        let Some(frame) = frame else { return };
        self.input.retain(|q| !matches!(q.ev, InputEvent::Chrome { id: i, .. } if i == id));
        if self.hit_ask.is_some_and(|a| a.hwnd == frame) { self.hit_ask = None; }
        self.wake_input_reader();
    }

    /// Whether `hwnd`'s class has `CS_HITTEST` and a window procedure to
    /// answer `WM_HITTEST`.
    pub fn asks_hit_test(&self, hwnd: u32) -> bool {
        self.get_window(hwnd).is_some_and(|w| w.pfn_wp != 0
            && self.get_class(&w.class_name).is_some_and(|c| c.style & CS_HITTEST != 0))
    }

    /// The `WM_HITTEST` waiting to be asked by the thread of queue `hmq`.
    pub fn take_hit_ask(&mut self, hmq: u32) -> Option<HitAsk> {
        self.hit_ask.filter(|a| a.hmq == hmq)
    }

    /// Window `hwnd` answered `WM_HITTEST` with `answer` for the pointer
    /// event at the head of the input queue.
    /// Whether an alarm is to sound for it: a press answered `HT_ERROR`.
    pub fn hit_test_answered(&mut self, hwnd: u32, answer: i32) -> bool {
        let press = self.input.front().is_some_and(|front| match front.ev {
            InputEvent::Chrome { .. } => true,
            InputEvent::Pointer { msg, .. } => is_press(msg),
            _ => false,
        });
        if self.hit_ask.is_none_or(|a| a.hwnd != hwnd) { return false; }
        self.hit_test_taken(hwnd, answer);
        press && answer == HT_ERROR
    }

    fn hit_test_taken(&mut self, hwnd: u32, answer: i32) {
        self.hit_ask = None;
        let Some(front) = self.input.front_mut() else { return };
        // A chrome press: the GUI thread carries it out on HT_NORMAL (any
        // answer but the three below), drops it otherwise; HT_ERROR still
        // brings the frame forward.
        if let InputEvent::Chrome { frame, id, .. } = front.ev {
            let act = !matches!(answer, HT_TRANSPARENT | HT_DISCARD | HT_ERROR);
            if answer == HT_ERROR { self.activate_by_click(frame); }
            self.pop_input();
            if let Some(tx) = &self.gui_tx {
                let _ = tx.send(crate::gui::message::GUIMessage::ChromeAnswer { id, act });
            }
            self.wake_input_reader();
            return;
        }
        let InputEvent::Pointer { msg, x, y, .. } = front.ev else { return };
        match answer {
            HT_TRANSPARENT if front.skip.len() < MAX_HIT_SKIPS => front.skip.push(hwnd),
            HT_DISCARD | HT_TRANSPARENT => self.pop_input(),
            HT_ERROR => {
                // A press still brings its frame forward.
                if is_press(msg) && let Some(t) = self.pointer_target(msg, x, y) && !t.held {
                    self.activate_by_click(t.frame);
                }
                self.pop_input();
            }
            _ => front.asked = hwnd,
        }
        self.wake_input_reader();
    }

    /// Desktop point `(x, y)` (bottom-left origin) in the coordinates of the
    /// window that gets the pointer messages addressed to `hwnd`: a standard
    /// frame's client (inside the frame's left border), else `hwnd` itself
    /// (a dialog, a window holding the capture).
    pub fn pointer_local(&self, hwnd: u32, x: i32, y: i32) -> (i32, i32) {
        let target = self.frame_to_client.get(&hwnd).copied().unwrap_or(hwnd);
        let (ox, oy) = self.window_origin(target).unwrap_or((0, 0));
        (x - ox, y - oy)
    }

    /// The built-in control held down with mouse button 1, if any, and the
    /// desktop point `(x, y)` (bottom-left origin) relative to that control.
    pub fn pressed_control_point(&self, x: i32, y: i32) -> Option<(u32, i32, i32)> {
        let control = self.pressed_control;
        if control == 0 { return None; }
        let frame = self.find_frame_for_hwnd(control);
        let f = self.get_window(frame)?;
        // Frame-relative, then relative to the frame's surface, then to the control.
        let (sx, sy) = (x - f.x - super::constants::frame_border_width(f.frame_flags), y - f.y);
        let (bx, by, _, _) = self.get_abs_rect_in_frame(control);
        Some((control, sx - bx, sy - by))
    }

    /// The built-in control (or embedded dialog, ADR-0042) of `frame` under
    /// point `(x, y)` in message coordinates (`pointer_local`), with the
    /// point relative to it.
    pub fn control_under(&self, frame: u32, x: i32, y: i32) -> Option<(u32, i32, i32)> {
        // A standard frame's client lies at its place in the frame's surface
        // (above a horizontal frame scroll bar); a dialog's surface starts
        // inside its left border.
        let (sx, sy) = match self.get_window(frame) {
            Some(w) if !self.frame_to_client.contains_key(&frame) =>
                (x - super::constants::frame_border_width(w.frame_flags), y),
            _ => {
                let (cx, cy, _, _) = self.client_view(frame).unwrap_or_default();
                (x.saturating_add(cx), y.saturating_add(cy))
            }
        };
        self.control_at(frame, sx, sy).or_else(|| {
            let root = self.control_root(frame)?;
            self.embedded_dialog_at(root, sx, sy)
        })
    }

    /// A press on `frame` makes it the active window, on top of the others.
    fn activate_by_click(&mut self, frame: u32) {
        if self.is_frame(frame) { self.activate_frame(frame, self.focused_hwnd() != frame); }
    }

    /// A button-1 press on `hwnd` in `frame` that is not on a built-in
    /// control takes the keyboard focus from the control of that frame that
    /// has it (repainted without its caret).
    fn click_beside_focus(&mut self, frame: u32, hwnd: u32) {
        let focus = self.focus_hwnd();
        if hwnd != frame || focus == 0 || !self.frame_to_client.contains_key(&frame)
            || self.find_frame_for_hwnd(focus) != frame
        {
            return;
        }
        self.drop_focus_of(frame);
        self.invalidate_window_only(focus);
    }

    pub(super) fn wake_queue(&self, hmq: u32) {
        if let Some(mq) = self.get_mq(hmq) {
            mq.lock_or_recover().cond.notify_all();
        }
    }
}

/// An event of the system input queue with when it arrived and where the
/// pointer was then (`QMSG.time` / `QMSG.ptl` of its message).
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedInput {
    pub ev: InputEvent,
    pub time: u32,
    pub pos: (i32, i32),
    /// The desktop server's event this came from, acknowledged once read.
    pub token: Option<u64>,
    /// A pointer event: the windows that answered `HT_TRANSPARENT`, and the
    /// one that answered `HT_NORMAL` (0: none yet).
    pub skip: Vec<u32>,
    pub asked: u32,
    /// Its serial number (`WinQueryQueueStatus` tells events apart by it).
    pub seq: u64,
    /// Simulated input the journal-record hooks do not see
    /// (`pm_msginput.rs`).
    pub no_record: bool,
}

impl Default for QueuedInput {
    fn default() -> Self {
        QueuedInput { ev: InputEvent::Char('\0'), time: 0, pos: (0, 0), token: None, skip: Vec::new(), asked: 0, seq: 0, no_record: false }
    }
}

/// How a process acknowledges the desktop server's input: `(token, active
/// frame)`. Called with the window manager locked.
pub type InputAck = std::sync::Arc<dyn Fn(u64, crate::desktop::proto::Activation) + Send + Sync>;

/// The system input queue itself (a field of `WindowManager`).
pub type InputQueue = VecDeque<QueuedInput>;

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::constants::{WM_BUTTON1MOTIONSTART, SV_BEGINDRAGKB, SV_CONTEXTMENUKB, VK_F10, WM_ACTIVATE};
    use crate::desktop::proto::Activation;

    fn act(frame: u32, seq: u32) -> Activation {
        Activation { frame, seq }
    }

    /// Two frames with clients on two queues, and an entry field in the
    /// first client. Returns `(wm, [hmq1, hmq2], [f1, c1, f2, c2], entry)`.
    fn two_frames() -> (WindowManager, [u32; 2], [u32; 4], u32) {
        let mut wm = WindowManager::new();
        let q1 = wm.create_mq(437);
        let q2 = wm.create_mq(850);
        let f1 = wm.create_window("App".into(), 0, q1);
        let c1 = wm.create_window("App".into(), f1, q1);
        wm.frame_to_client.insert(f1, c1);
        let f2 = wm.create_window("App".into(), 0, q2);
        let c2 = wm.create_window("App".into(), f2, q2);
        wm.frame_to_client.insert(f2, c2);
        let entry = wm.create_window("WC_ENTRYFIELD".into(), c1, q1);
        wm.get_window_mut(entry).unwrap().visible = true;
        wm.start_active(f1);
        (wm, [q1, q2], [f1, c1, f2, c2], entry)
    }

    fn take(wm: &mut WindowManager, hmq: u32) -> Option<(u32, u32, u32, u32)> {
        wm.next_input(hmq, true, |_| true).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2))
    }

    #[test]
    fn input_nobody_can_read_is_not_kept() {
        let mut wm = WindowManager::new();
        wm.create_vio_frame("CMD.EXE", 80, 25);
        wm.input_tag = Some(7);
        wm.post_input(InputEvent::Pointer { msg: WM_BUTTON1DOWN, x: 40, y: 40, mp2: 0 });
        assert_eq!((wm.pending_input(), wm.input_tag_used), (0, false), "acknowledged at once");
        // A text program that makes a message queue reads it.
        wm.create_mq(1);
        wm.post_input(InputEvent::Key { mp1: 1, mp2: 2 });
        assert_eq!((wm.pending_input(), wm.input_tag_used), (1, true));
    }

    #[test]
    fn a_key_goes_to_the_focus_window_when_it_is_read() {
        let (mut wm, [q1, _], [_, c1, ..], entry) = two_frames();
        wm.post_input(InputEvent::Key { mp1: 1, mp2: 2 });
        wm.post_input(InputEvent::Key { mp1: 3, mp2: 4 });
        // The first key goes to the client (no focus window yet); handling
        // it gives the entry field the focus, so the second goes there.
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 1, 2)));
        wm.start_focus(entry);
        assert_eq!(take(&mut wm, q1), Some((entry, WM_CHAR, 3, 4)));
        assert_eq!(take(&mut wm, q1), None);
    }

    #[test]
    fn input_for_another_queue_waits_for_that_queue_and_blocks_later_input() {
        let (mut wm, [q1, q2], [_, c1, f2, c2], _) = two_frames();
        wm.start_active(f2);
        wm.post_input(InputEvent::Key { mp1: 1, mp2: 0 });
        wm.post_input(InputEvent::Window { hwnd: c1, msg: WM_BUTTON1DOWN, mp1: 0, mp2: 0 });
        assert_eq!(take(&mut wm, q1), None, "the oldest event belongs to the other queue");
        assert_eq!(take(&mut wm, q2), Some((c2, WM_CHAR, 1, 0)));
        assert_eq!(take(&mut wm, q1), Some((c1, WM_BUTTON1DOWN, 0, 0)));
        assert_eq!(wm.pending_input(), 0);
    }

    #[test]
    fn peeking_leaves_the_event_and_a_failing_filter_takes_nothing() {
        let (mut wm, [q1, _], [_, c1, ..], _) = two_frames();
        wm.post_input(InputEvent::Key { mp1: 7, mp2: 0 });
        assert_eq!(wm.next_input(q1, false, |_| true).map(|m| m.hwnd), Some(c1));
        assert_eq!(wm.next_input(q1, true, |m| m.msg != WM_CHAR), None);
        assert_eq!(wm.pending_input(), 1);
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 7, 0)));
    }

    /// ADR-0184 step 5: in a queue of codepage 1208 a character of several
    /// UTF-8 bytes is as many WM_CHAR messages, a byte each, in order and
    /// for the same window — also when pinned before it is read.
    #[test]
    fn a_utf8_character_comes_as_a_wm_char_a_byte() {
        let (mut wm, [q1, _], [_, c1, ..], entry) = two_frames();
        wm.get_mq(q1).unwrap().lock_or_recover().codepage = super::super::codepage::CP_UTF8;
        let one = KC_CHAR | (1 << WM_CHAR_REPEAT_SHIFT);
        wm.post_input(InputEvent::Char('日'));
        wm.post_input(InputEvent::Char('a'));
        assert_eq!(wm.next_input(q1, false, |_| true).map(|m| m.mp2), Some(0xE6), "a peek sees the first byte");
        for b in [0xE6, 0x97, 0xA5, b'a' as u32] {
            assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, one, b)));
        }
        assert_eq!(wm.pending_input(), 0);
        wm.start_focus(entry);
        wm.post_input(InputEvent::Char('é'));
        wm.pin_pending_input();
        // Each byte's message its own sequence number (code review
        // 2026-12-11), as when split unpinned.
        let seqs: Vec<u64> = wm.input.iter().map(|q| q.seq).collect();
        assert!(seqs.len() == 2 && seqs[0] != seqs[1], "{seqs:?}");
        wm.start_focus(0);
        assert_eq!(take(&mut wm, q1), Some((entry, WM_CHAR, one, 0xC3)));
        assert_eq!(take(&mut wm, q1), Some((entry, WM_CHAR, one, 0xA9)), "pinned whole");
    }

    #[test]
    fn a_character_is_encoded_in_the_reading_queue_codepage() {
        let (mut wm, [q1, q2], [_, c1, f2, c2], _) = two_frames();
        // é: 0x82 in CP437 and in CP850.
        wm.post_input(InputEvent::Char('é'));
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, KC_CHAR | (1 << WM_CHAR_REPEAT_SHIFT), 0x82)));
        // Ø exists in CP850 (0x9D) only: dropped for a CP437 queue.
        wm.post_input(InputEvent::Char('Ø'));
        assert_eq!(take(&mut wm, q1), None);
        assert_eq!(wm.pending_input(), 0);
        wm.start_active(f2);
        wm.post_input(InputEvent::Char('Ø'));
        assert_eq!(take(&mut wm, q2).map(|m| (m.0, m.3)), Some((c2, 0x9D)));
    }

    #[test]
    fn pinning_keeps_waiting_keys_for_the_window_they_were_typed_for() {
        let (mut wm, [q1, q2], [_, _, f2, c2], entry) = two_frames();
        wm.start_focus(entry);
        wm.post_input(InputEvent::Char('a'));
        wm.post_input(InputEvent::Key { mp1: 5, mp2: 0 });
        // A click activates the other frame: the waiting keys were typed
        // for the entry field and still go there.
        wm.pin_pending_input();
        wm.start_active(f2);
        wm.post_input(InputEvent::Key { mp1: 6, mp2: 0 });
        assert_eq!(take(&mut wm, q1).map(|m| (m.0, m.3)), Some((entry, b'a' as u32)));
        assert_eq!(take(&mut wm, q1), Some((entry, WM_CHAR, 5, 0)));
        assert_eq!(take(&mut wm, q2), Some((c2, WM_CHAR, 6, 0)));
    }

    #[test]
    fn input_for_a_destroyed_window_or_without_a_target_is_dropped() {
        let (mut wm, [q1, _], [_, c1, ..], entry) = two_frames();
        wm.post_input(InputEvent::Window { hwnd: entry, msg: WM_BUTTON1DOWN, mp1: 0, mp2: 0 });
        wm.destroy_window(entry);
        wm.start_active(0);
        wm.post_input(InputEvent::Key { mp1: 1, mp2: 0 });
        wm.post_input(InputEvent::Window { hwnd: c1, msg: WM_BUTTON1DOWN, mp1: 0, mp2: 0 });
        assert_eq!(take(&mut wm, q1), Some((c1, WM_BUTTON1DOWN, 0, 0)));
        assert_eq!(wm.pending_input(), 0);
    }

    fn post(wm: &WindowManager, hmq: u32, hwnd: u32, msg: u32) {
        wm.get_mq(hmq).unwrap().lock_or_recover().messages.push_back(
            OS2Message { hwnd, msg, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
    }

    fn next_msg(wm: &mut WindowManager, hmq: u32) -> Option<u32> {
        wm.next_queued(hmq, true, |_, _| true).map(|m| m.msg)
    }

    #[test]
    fn posted_messages_then_input_then_paint_then_timer() {
        use crate::loader::constants::{WM_COMMAND, WM_SIZE};
        let (mut wm, [q1, _], [_, c1, ..], _) = two_frames();
        post(&wm, q1, c1, WM_TIMER);
        post(&wm, q1, c1, WM_PAINT);
        post(&wm, q1, c1, WM_SIZE);
        wm.post_input(InputEvent::Key { mp1: 0, mp2: 0 });
        post(&wm, q1, c1, WM_COMMAND);
        assert_eq!(next_msg(&mut wm, q1), Some(WM_SIZE));
        assert_eq!(next_msg(&mut wm, q1), Some(WM_COMMAND), "posted messages in posting order");
        assert_eq!(next_msg(&mut wm, q1), Some(WM_CHAR), "input after posted messages");
        assert_eq!(next_msg(&mut wm, q1), Some(WM_PAINT));
        assert_eq!(next_msg(&mut wm, q1), Some(WM_TIMER), "WM_TIMER last");
        assert_eq!(next_msg(&mut wm, q1), None);
    }

    #[test]
    fn a_filter_reaches_past_messages_of_higher_rank() {
        let (mut wm, [q1, _], [_, c1, ..], entry) = two_frames();
        post(&wm, q1, c1, WM_PAINT);
        post(&wm, q1, entry, WM_TIMER);
        wm.post_input(InputEvent::Key { mp1: 0, mp2: 0 });
        // Only the entry field's messages: the key (for the client) and the
        // client's WM_PAINT stay.
        let m = wm.next_queued(q1, true, |wm, m| wm.is_same_or_descendant(m.hwnd, entry));
        assert_eq!(m.map(|m| (m.hwnd, m.msg)), Some((entry, WM_TIMER)));
        // Peeking leaves the message.
        assert_eq!(wm.next_queued(q1, false, |_, _| true).map(|m| m.msg), Some(WM_CHAR));
        assert_eq!(next_msg(&mut wm, q1), Some(WM_CHAR));
        assert_eq!(next_msg(&mut wm, q1), Some(WM_PAINT));
    }

    #[test]
    fn the_input_queue_is_bounded() {
        let (mut wm, ..) = two_frames();
        for _ in 0..MAX_INPUT_EVENTS + 10 {
            wm.post_input(InputEvent::Key { mp1: 0, mp2: 0 });
        }
        assert_eq!(wm.pending_input(), MAX_INPUT_EVENTS);
    }

    /// `two_frames` with the frames on the desktop side by side — f1 at
    /// x 0, f2 at x 400, both 300 × 300 and visible, f2 on top — and the
    /// entry field at (10, 200) in c1, 200 × 25.
    fn placed_frames() -> (WindowManager, [u32; 2], [u32; 4], u32) {
        let (mut wm, qs, [f1, c1, f2, c2], entry) = two_frames();
        for (f, c, x) in [(f1, c1, 0), (f2, c2, 400)] {
            let w = wm.get_window_mut(f).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (x, 0, 300, 300, true);
            let w = wm.get_window_mut(c).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (0, 0, 300, 280, true);
            wm.z_push_top(f);
        }
        let w = wm.get_window_mut(entry).unwrap();
        (w.x, w.y, w.cx, w.cy) = (10, 200, 200, 25);
        (wm, qs, [f1, c1, f2, c2], entry)
    }

    fn pointer(wm: &mut WindowManager, msg: u32, x: i32, y: i32) {
        wm.post_input(InputEvent::Pointer { msg, x, y, mp2: 0 });
    }

    #[test]
    fn a_pointer_message_goes_to_the_window_under_the_pointer_when_read() {
        let (mut wm, [q1, q2], [f1, c1, f2, c2], _) = placed_frames();
        pointer(&mut wm, WM_MOUSEMOVE, 450, 100);
        // The frames swap places before the move is read: it goes to f1.
        wm.get_window_mut(f2).unwrap().x = 0;
        wm.get_window_mut(f1).unwrap().x = 400;
        assert_eq!(take(&mut wm, q2), None);
        let (hwnd, msg, mp1, _) = take(&mut wm, q1).unwrap();
        assert_eq!((hwnd, msg), (c1, WM_MOUSEMOVE));
        assert_eq!(mp1, pack_point(wm.pointer_local(f1, 450, 100).0, wm.pointer_local(f1, 450, 100).1));
        // Over no window at all, the event is dropped.
        pointer(&mut wm, WM_MOUSEMOVE, 900, 900);
        assert_eq!(take(&mut wm, q1), None);
        assert_eq!(wm.pending_input(), 0);
        let _ = c2;
    }

    #[test]
    fn a_click_activates_its_frame_when_read_and_later_keys_follow_it() {
        let (mut wm, [q1, q2], [f1, c1, f2, c2], _) = placed_frames();
        wm.start_active(f2);
        // The PM Guide's example: a key, a click on another window, a key.
        wm.post_input(InputEvent::Key { mp1: 1, mp2: 0 });
        pointer(&mut wm, WM_BUTTON1DOWN, 100, 100);
        wm.post_input(InputEvent::Key { mp1: 2, mp2: 0 });
        // Nothing changed on arrival.
        assert_eq!(wm.focused_hwnd(), f2);
        assert_eq!(next_msg(&mut wm, q1), None, "the first key is f2's");
        assert_eq!(next_msg(&mut wm, q2), Some(WM_CHAR));
        // Reading the click activates f1: WM_ACTIVATE FALSE to c2, TRUE to
        // c1 — read before the click — and the next key goes to c1.
        assert_eq!(next_msg(&mut wm, q1), Some(WM_ACTIVATE));
        assert_eq!(wm.focused_hwnd(), f1);
        assert_eq!(wm.z_order.last(), Some(&f1));
        let m = wm.next_queued(q1, true, |_, _| true).unwrap();
        assert_eq!((m.hwnd, m.msg), (c1, WM_BUTTON1DOWN));
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 2, 0)));
        let deact = wm.next_queued(q2, true, |_, _| true).unwrap();
        assert_eq!((deact.hwnd, deact.msg, deact.mp1, deact.mp2), (c2, WM_ACTIVATE, 0, f2));
    }

    #[test]
    fn button1_is_routed_to_a_control_and_a_press_beside_it_takes_its_focus() {
        let (mut wm, [q1, _], [f1, c1, ..], entry) = placed_frames();
        wm.start_active(f1);
        let (ex, ey) = {
            let (ox, oy) = wm.window_origin(c1).unwrap();
            (ox + 15, oy + 210)
        };
        pointer(&mut wm, WM_BUTTON1DOWN, ex, ey);
        let (hwnd, msg, mp1, _) = take(&mut wm, q1).unwrap();
        assert_eq!((hwnd, msg, mp1), (entry, WM_BUTTON1DOWN, pack_point(5, 10)));
        // Every button and the moves go to the window under the pointer.
        pointer(&mut wm, WM_BUTTON2DOWN, ex, ey);
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(entry));
        // A press beside the control takes the focus when it is read.
        wm.start_focus(entry);
        pointer(&mut wm, WM_BUTTON1DOWN, 250, 50);
        assert_eq!(wm.focus_hwnd(), entry, "not on arrival");
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(c1));
        assert_eq!(wm.focus_hwnd(), 0);
        // A release beside it does not.
        wm.start_focus(entry);
        pointer(&mut wm, WM_BUTTON1UP, 250, 50);
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(c1));
        assert_eq!(wm.focus_hwnd(), entry);
    }

    /// A child window of the program's own class under the pointer: placed
    /// at (20, 20) in c1, 60×40, with a static over its left half and a
    /// grandchild at (40, 10), 10×10.
    fn with_child(wm: &mut WindowManager, c1: u32, q1: u32, class_style: u32) -> (u32, u32, u32) {
        wm.register_class("Kid".into(), 0x5000, class_style);
        let kid = wm.create_window("Kid".into(), c1, q1);
        let w = wm.get_window_mut(kid).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible, w.pfn_wp) = (20, 20, 60, 40, true, 0x5000);
        let grand = wm.create_window("Kid".into(), kid, q1);
        let w = wm.get_window_mut(grand).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible, w.pfn_wp) = (40, 10, 10, 10, true, 0x5000);
        let label = wm.create_window("WC_STATIC".into(), kid, q1);
        let w = wm.get_window_mut(label).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible) = (0, 0, 30, 40, true);
        (kid, grand, label)
    }

    #[test]
    fn pointer_input_goes_to_the_deepest_window_under_it() {
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        let (kid, grand, _) = with_child(&mut wm, c1, q1, 0);
        // A standard frame's client need not carry WS_VISIBLE itself.
        wm.get_window_mut(c1).unwrap().visible = false;
        let (ox, oy) = wm.window_origin(c1).unwrap();
        pointer(&mut wm, WM_MOUSEMOVE, ox + 25, oy + 25);
        assert_eq!(take(&mut wm, q1).map(|m| (m.0, m.2)), Some((kid, pack_point(5, 5))), "through the static");
        pointer(&mut wm, WM_BUTTON2DOWN, ox + 65, oy + 35);
        assert_eq!(take(&mut wm, q1).map(|m| (m.0, m.2)), Some((grand, pack_point(5, 5))));
        pointer(&mut wm, WM_BUTTON1DOWN, ox + 150, oy + 100);
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(c1), "beside them: the client");
        // A disabled window takes nothing: its parent does.
        wm.get_window_mut(grand).unwrap().style |= WS_DISABLED;
        pointer(&mut wm, WM_BUTTON1DOWN, ox + 65, oy + 35);
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(kid));
    }

    #[test]
    fn a_cs_hittest_window_is_asked_when_the_event_is_read() {
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        let (kid, grand, _) = with_child(&mut wm, c1, q1, CS_HITTEST);
        let (ox, oy) = wm.window_origin(c1).unwrap();
        // HT_TRANSPARENT: the window beneath (here its parent) is asked next.
        pointer(&mut wm, WM_BUTTON1DOWN, ox + 65, oy + 35);
        assert_eq!(take(&mut wm, q1), None, "waits for the answer");
        assert_eq!(wm.next_queued(q1, true, |_, _| true), None, "paint and timers wait too");
        assert_eq!(wm.take_hit_ask(q1), Some(HitAsk { hmq: q1, hwnd: grand, mp1: pack_point(5, 5) }));
        wm.hit_test_answered(grand, HT_TRANSPARENT);
        assert_eq!(take(&mut wm, q1), None);
        assert_eq!(wm.take_hit_ask(q1).map(|a| a.hwnd), Some(kid));
        wm.hit_test_answered(kid, HT_NORMAL);
        assert_eq!(take(&mut wm, q1).map(|m| (m.0, m.2)), Some((kid, pack_point(45, 15))));
        assert_eq!(wm.take_hit_ask(q1), None);
        // HT_DISCARD drops the event; the next one is asked again.
        pointer(&mut wm, WM_MOUSEMOVE, ox + 25, oy + 25);
        assert_eq!(take(&mut wm, q1), None);
        wm.hit_test_answered(kid, HT_DISCARD);
        assert_eq!(wm.pending_input(), 0);
        // HT_ERROR drops it too.
        pointer(&mut wm, WM_BUTTON1DOWN, ox + 25, oy + 25);
        assert_eq!(take(&mut wm, q1), None);
        wm.hit_test_answered(kid, HT_ERROR);
        assert_eq!(wm.pending_input(), 0);
        // An answer for a window not asked changes nothing.
        pointer(&mut wm, WM_MOUSEMOVE, ox + 25, oy + 25);
        assert_eq!(take(&mut wm, q1), None);
        wm.hit_test_answered(grand, HT_DISCARD);
        assert_eq!(wm.pending_input(), 1);
    }

    /// A press on a subclassed frame's chrome (ADR-0058 addendum
    /// 2026-12-11) is asked of the frame when its thread reads input, in
    /// frame coordinates; HT_NORMAL tells the GUI thread to carry it out,
    /// HT_DISCARD to drop it, and a press the GUI thread gave up waiting for
    /// is withdrawn with its question. A frame not subclassed is not asked.
    #[test]
    fn a_subclassed_frames_chrome_press_asks_it_first() {
        use crate::gui::GUIMessage;
        let (mut wm, [q1, _], [f1, ..], _) = placed_frames();
        let (tx, rx) = crate::gui::create_gui_channel();
        wm.gui_tx = Some(tx);
        assert!(!wm.asks_chrome_hit_test(f1), "the built-in frame procedure");
        wm.get_window_mut(f1).unwrap().pfn_wp = 0x1234;
        assert!(wm.asks_chrome_hit_test(f1));
        let (fx, fy) = { let w = wm.get_window(f1).unwrap(); (w.x, w.y) };
        let press = |wm: &mut WindowManager, id| wm.post_input(InputEvent::Chrome { frame: f1, x: fx + 10, y: fy + 290, id });
        press(&mut wm, 1);
        assert_eq!(take(&mut wm, q1), None, "never delivered as a message");
        assert_eq!(wm.take_hit_ask(q1), Some(HitAsk { hmq: q1, hwnd: f1, mp1: pack_point(10, 290) }));
        wm.hit_test_answered(f1, HT_NORMAL);
        assert_eq!(wm.pending_input(), 0);
        assert!(matches!(rx.try_recv(), Ok(GUIMessage::ChromeAnswer { id: 1, act: true })));
        press(&mut wm, 2);
        assert_eq!(take(&mut wm, q1), None);
        wm.hit_test_answered(f1, HT_DISCARD);
        assert!(matches!(rx.try_recv(), Ok(GUIMessage::ChromeAnswer { id: 2, act: false })));
        // Given up on: out of the queue, its question withdrawn, and a late
        // answer changes nothing.
        press(&mut wm, 3);
        assert_eq!(take(&mut wm, q1), None);
        wm.take_chrome_input(3);
        assert_eq!((wm.pending_input(), wm.take_hit_ask(q1)), (0, None));
        wm.hit_test_answered(f1, HT_NORMAL);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn mouse_moves_are_coalesced() {
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        let (ox, oy) = wm.window_origin(c1).unwrap();
        for i in 0..5 { pointer(&mut wm, WM_MOUSEMOVE, ox + 100 + i, oy + 100); }
        assert_eq!(wm.pending_input(), 1, "one move");
        pointer(&mut wm, WM_BUTTON1DOWN, ox + 104, oy + 100);
        pointer(&mut wm, WM_MOUSEMOVE, ox + 110, oy + 100);
        assert_eq!(wm.pending_input(), 3, "not across a click");
        assert_eq!(take(&mut wm, q1).map(|m| (m.1, m.2)), Some((WM_MOUSEMOVE, pack_point(104, 100))), "the last position");
    }

    #[test]
    fn queue_status_reports_what_waits_and_what_came_since_the_last_call() {
        let (mut wm, [q1, q2], [_, c1, _, c2], _) = placed_frames();
        assert_eq!(wm.queue_status(q1), 0);
        wm.post_input(InputEvent::Key { mp1: 0, mp2: 0 });
        post(&wm, q1, c1, WM_TIMER);
        assert_eq!(wm.queue_status(q1), ((QS_KEY | QS_TIMER) << 16) | QS_KEY | QS_TIMER);
        assert_eq!(wm.queue_status(q1), (QS_KEY | QS_TIMER) << 16, "nothing new");
        let (ox, oy) = wm.window_origin(c1).unwrap();
        pointer(&mut wm, WM_BUTTON1DOWN, ox + 150, oy + 100);
        post(&wm, q1, c1, 0x0025);
        assert_eq!(wm.queue_status(q1), ((QS_KEY | QS_TIMER | QS_MOUSEBUTTON | QS_SEM1) << 16) | QS_MOUSEBUTTON | QS_SEM1);
        assert_eq!(wm.queue_status(q2), 0, "the other queue's input is not its own");
        post(&wm, q2, c2, WM_PAINT);
        assert_eq!(wm.queue_status(q2), (QS_PAINT << 16) | QS_PAINT);
        assert_eq!(wm.queue_status(999), 0);
    }

    #[test]
    fn a_disabled_frame_takes_no_pointer_input() {
        let (mut wm, [q1, _], [f1, _, f2, _], _) = placed_frames();
        wm.start_active(f2);
        wm.get_window_mut(f1).unwrap().style |= crate::loader::constants::WS_DISABLED;
        pointer(&mut wm, WM_BUTTON1DOWN, 100, 100);
        assert_eq!(take(&mut wm, q1), None);
        assert_eq!(wm.pending_input(), 0);
        assert_eq!(wm.focused_hwnd(), f2);
    }

    #[test]
    fn the_capture_and_a_held_control_take_the_pointer_without_activation() {
        let (mut wm, [q1, q2], [f1, c1, f2, c2], entry) = placed_frames();
        wm.start_active(f2);
        // The capture window gets a press anywhere, in its own coordinates,
        // and nothing is activated.
        wm.set_capture(c2);
        pointer(&mut wm, WM_BUTTON1DOWN, 100, 100);
        let (hwnd, msg, mp1, _) = take(&mut wm, q2).unwrap();
        let (lx, ly) = wm.pointer_local(c2, 100, 100);
        assert_eq!((hwnd, msg, mp1), (c2, WM_BUTTON1DOWN, pack_point(lx, ly)));
        assert_eq!(wm.focused_hwnd(), f2);
        // A control held with button 1 gets moves and the release.
        wm.set_capture(0);
        wm.pressed_control = entry;
        pointer(&mut wm, WM_MOUSEMOVE, 600, 100);
        pointer(&mut wm, WM_BUTTON1UP, 600, 100);
        assert_eq!(take(&mut wm, q1).map(|m| (m.0, m.1)), Some((entry, WM_MOUSEMOVE)));
        assert_eq!(take(&mut wm, q1).map(|m| (m.0, m.1)), Some((entry, WM_BUTTON1UP)));
        // Button 2 is not the held button's: hit-tested as usual.
        pointer(&mut wm, WM_BUTTON2UP, 100, 100);
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(c1));
        let _ = (f1, q2);
    }

    /// While a frame's menu bar has a pull-down open, a press over a control
    /// under it is the menu's.
    #[test]
    fn an_open_pulldown_takes_the_pointer_over_controls() {
        let (mut wm, [q1, _], [f1, ..], entry) = placed_frames();
        // A desktop point over the entry field.
        let (x, y) = (0..300).flat_map(|y| (0..300).map(move |x| (x, y)))
            .find(|&(x, y)| wm.pointer_target(WM_BUTTON1DOWN, x, y).is_some_and(|t| t.hwnd == entry))
            .expect("the entry field is under some point");
        let hit = |wm: &WindowManager| wm.pointer_target(WM_BUTTON1DOWN, x, y).map(|t| t.hwnd);
        let menu = wm.create_window("#Menu".to_string(), f1, q1);
        wm.get_window_mut(menu).unwrap().id = super::super::constants::FID_MENU;
        wm.get_window_mut(f1).unwrap().menu_hwnd = menu;
        assert_eq!(hit(&wm), Some(entry), "the control, with the pull-downs closed");
        wm.get_window_mut(menu).unwrap().control_state.insert(super::super::pm_menubar::OPEN_ITEM_KEY, 1);
        assert_eq!(hit(&wm), Some(menu), "the menu, with a pull-down open");
    }

    #[test]
    fn pinning_leaves_pointer_events_to_be_hit_tested_when_read() {
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        pointer(&mut wm, WM_MOUSEMOVE, 100, 100);
        wm.pin_pending_input();
        assert!(matches!(wm.input.front().map(|q| &q.ev), Some(InputEvent::Pointer { .. })));
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(c1));
    }

    #[test]
    fn server_input_is_acknowledged_when_its_last_event_is_taken() {
        use std::sync::{Arc, Mutex};
        let (mut wm, [q1, _], [f1, c1, ..], _) = placed_frames();
        wm.start_active(f1);
        let acks = Arc::new(Mutex::new(Vec::new()));
        let sink = acks.clone();
        wm.input_ack = Some(Arc::new(move |t, active| sink.lock().unwrap().push((t, active))));
        // One server event giving two input events (as a key and its text).
        wm.input_tag = Some(7);
        wm.post_input(InputEvent::Key { mp1: 1, mp2: 0 });
        wm.post_input(InputEvent::Char('a'));
        wm.input_tag = None;
        assert!(wm.input_tag_used);
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(c1));
        assert!(acks.lock().unwrap().is_empty(), "one of its events still waits");
        assert_eq!(take(&mut wm, q1).map(|m| m.0), Some(c1));
        assert_eq!(*acks.lock().unwrap(), vec![(7, act(f1, 1))], "its first report of the active frame");
        // Peeking does not acknowledge; a dropped event does.
        wm.input_tag = Some(8);
        wm.post_input(InputEvent::Key { mp1: 2, mp2: 0 });
        wm.input_tag = Some(9);
        wm.post_input(InputEvent::Pointer { msg: WM_MOUSEMOVE, x: 5000, y: 5000, mp2: 0 });
        wm.input_tag = None;
        assert!(wm.next_input(q1, false, |_| true).is_some());
        assert_eq!(acks.lock().unwrap().len(), 1);
        assert!(take(&mut wm, q1).is_some());
        assert_eq!(take(&mut wm, q1), None, "the move over no window is dropped");
        assert_eq!(acks.lock().unwrap()[1..], [(8, act(f1, 1)), (9, act(f1, 1))], "repeated");
    }

    /// The desktop asks what the focused window takes once the program is
    /// done with its input (ADR-0215): read, handled, and what that posted
    /// too.
    #[test]
    fn a_program_is_done_with_its_input_when_it_comes_back_for_more() {
        let (mut wm, [q1, q2], [_, c1, ..], _) = two_frames();
        let next = |wm: &mut WindowManager, q| wm.next_queued(q, true, |_, _| true).map(|m| m.msg);
        assert!(wm.input_done());
        wm.post_input(InputEvent::Key { mp1: 1, mp2: 0 });
        assert!(!wm.input_done(), "it waits");
        assert_eq!(wm.next_queued(q1, false, |_, _| true).map(|m| m.msg), Some(WM_CHAR));
        assert_eq!(next(&mut wm, q1), Some(WM_CHAR));
        assert!(!wm.input_done(), "being handled");
        // Handling it posts a message, which may move the focus.
        const WM_USER: u32 = 0x1000;
        let posted = OS2Message { hwnd: c1, msg: WM_USER, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None };
        assert!(wm.get_mq(q1).unwrap().lock_or_recover().post(posted));
        assert_eq!(next(&mut wm, q2), None);
        assert!(!wm.input_done(), "another thread's loop says nothing of this one's");
        assert!(wm.next_queued(q1, false, |_, m| m.msg == WM_CHAR).is_none());
        assert!(!wm.input_done(), "nor does a look for keys only");
        assert_eq!(next(&mut wm, q1), Some(WM_USER));
        assert!(!wm.input_done());
        assert_eq!(next(&mut wm, q1), None);
        assert!(wm.input_done());
    }

    #[test]
    fn a_drag_drops_waiting_pointer_input_but_keeps_keys() {
        use std::sync::{Arc, Mutex};
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        let acks = Arc::new(Mutex::new(Vec::new()));
        let sink = acks.clone();
        wm.input_ack = Some(Arc::new(move |t, _| sink.lock().unwrap().push(t)));
        wm.input_tag = Some(1);
        pointer(&mut wm, WM_MOUSEMOVE, 100, 100);
        wm.post_input(InputEvent::Window { hwnd: c1, msg: WM_BUTTON2DOWN, mp1: 0, mp2: 0 });
        wm.input_tag = Some(2);
        wm.post_input(InputEvent::Key { mp1: 5, mp2: 0 });
        wm.input_tag = None;
        wm.drop_pointer_input();
        assert_eq!(*acks.lock().unwrap(), vec![1]);
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 5, 0)));
        assert_eq!(*acks.lock().unwrap(), vec![1, 2]);
    }

    #[test]
    fn char_message_encodes_one_character() {
        assert_eq!(char_message('é', 850), Some((KC_CHAR | (1 << WM_CHAR_REPEAT_SHIFT), 0x82)));
        // 日 in CP932: lead byte low, trail byte high.
        assert_eq!(char_message('日', 932).map(|m| m.1), Some(0xFA93));
        // Unrepresentable characters are dropped, not sent as '?'; a real
        // '?' is kept. Control characters never come through as text.
        assert_eq!(char_message('日', 437), None);
        assert_eq!(char_message('?', 437).map(|m| m.1), Some(b'?' as u32));
        assert_eq!(char_message('\r', 437), None);
    }

    /// A key and its character are one WM_CHAR, in the codepage of the queue
    /// that reads it; a release has the character without KC_CHAR.
    #[test]
    fn a_key_carries_the_character_it_typed() {
        let (mut wm, [q1, _], [_, c1, ..], _) = two_frames();
        let rep = 1 << WM_CHAR_REPEAT_SHIFT;
        let typed = |wm: &mut WindowManager, up: u32, ch| {
            wm.post_input(InputEvent::Typed { mp1: 0x1E00_0004 | rep | up, mp2: 0, ch });
        };
        wm.get_mq(q1).unwrap().lock().unwrap().codepage = 850;
        typed(&mut wm, 0, 'é');
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 0x1E00_0004 | rep | KC_CHAR, 0x82)));
        typed(&mut wm, KC_KEYUP, 'é');
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 0x1E00_0004 | rep | KC_KEYUP, 0x82)));
        // One the codepage lacks: the key alone.
        typed(&mut wm, 0, '日');
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 0x1E00_0004 | rep, 0)));
        // UTF-8: the first byte with the key, the others after it.
        wm.get_mq(q1).unwrap().lock().unwrap().codepage = super::super::codepage::CP_UTF8;
        typed(&mut wm, 0, 'é');
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 0x1E00_0004 | rep | KC_CHAR, 0xC3)));
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, rep | KC_CHAR, 0xA9)));
        typed(&mut wm, KC_KEYUP, 'é');
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CHAR, 0x1E00_0004 | rep | KC_KEYUP, 0)));
        assert_eq!(take(&mut wm, q1), None);
    }

    /// WM_OPEN and WM_TEXTEDIT have the pointer flag first and the point
    /// second, by their pages; the other asked-for messages the point first.
    #[test]
    fn open_and_text_edit_have_their_parameters_the_other_way_round() {
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        pointer(&mut wm, WM_MOUSEMOVE, 100, 100);
        let point = take(&mut wm, q1).unwrap().2;
        assert_ne!(point, 0);
        for (msg, params) in [(WM_OPEN, (1, point)), (WM_TEXTEDIT, (1, point)), (WM_SINGLESELECT, (point, 1)),
                              (WM_CONTEXTMENU, (point, 0)), (WM_BUTTON1CLICK, (point, KC_CTRL << 16))] {
            wm.post_input(InputEvent::Pointer { msg, x: 100, y: 100, mp2: gesture_mp2(msg, KC_CTRL) });
            assert_eq!(take(&mut wm, q1), Some((c1, msg, params.0, params.1)), "{msg:#x}");
        }
    }

    /// A thread that reads the mouse's own messages only, in a loop of its
    /// own, is not held up by a motion between them; it is read after.
    #[test]
    fn a_made_message_holds_no_filtered_reader_up() {
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        for (msg, x) in [(WM_BUTTON1MOTIONSTART, 100), (WM_BEGINSELECT, 100), (WM_MOUSEMOVE, 110), (WM_BUTTON1UP, 110)] {
            wm.post_input(InputEvent::Pointer { msg, x, y: 100, mp2: 0 });
        }
        let mouse = |_: &WindowManager, m: &OS2Message| (WM_MOUSEMOVE..=WM_BUTTON3DBLCLK).contains(&m.msg);
        let mut read = Vec::new();
        while let Some(m) = wm.next_queued(q1, true, mouse) { read.push((m.hwnd, m.msg)); }
        while let Some(m) = wm.next_queued(q1, true, |_, _| true) { read.push((m.hwnd, m.msg)); }
        assert_eq!(read, [WM_MOUSEMOVE, WM_BUTTON1UP, WM_BUTTON1MOTIONSTART, WM_BEGINSELECT].map(|m| (c1, m)));
    }

    /// A full input queue lets the oldest move go, and always takes what
    /// comes up again.
    #[test]
    fn a_full_input_queue_keeps_releases() {
        let (mut wm, _, [_, c1, ..], _) = placed_frames();
        let key = |mp1| InputEvent::Key { mp1, mp2: 0 };
        wm.post_input(key(1));
        pointer(&mut wm, WM_MOUSEMOVE, 100, 100);
        while wm.input.len() < MAX_INPUT_EVENTS { wm.post_input(key(1)); }
        wm.post_input(key(2));
        assert_eq!((wm.input.len(), &wm.input.back().unwrap().ev), (MAX_INPUT_EVENTS, &key(2)), "the move went");
        wm.post_input(key(3));
        assert_eq!(wm.input.back().unwrap().ev, key(2), "no room");
        wm.post_input(key(KC_KEYUP));
        pointer(&mut wm, WM_BUTTON1UP, 100, 100);
        assert_eq!(wm.input.len(), MAX_INPUT_EVENTS + 2);
        for _ in 0..2 * MAX_INPUT_EVENTS { wm.post_input(key(KC_KEYUP)); }
        assert_eq!(wm.input.len(), 2 * MAX_INPUT_EVENTS);
        assert!(wm.is_window(c1));
    }

    #[test]
    fn shift_f10_is_the_context_menu_key() {
        let (mut wm, [q1, _], [_, c1, ..], _) = two_frames();
        let f10 = VK_F10 << WM_CHAR_VKEY_SHIFT;
        assert!(is_system_key(wm.sys_value(SV_CONTEXTMENUKB), KC_VIRTUALKEY | KC_SHIFT, f10));
        assert!(!is_system_key(wm.sys_value(SV_CONTEXTMENUKB), KC_VIRTUALKEY, f10), "F10 alone is the menu key");
        assert!(!is_system_key(wm.sys_value(SV_CONTEXTMENUKB), KC_VIRTUALKEY | KC_SHIFT | KC_KEYUP, f10));
        assert!(!is_system_key(wm.sys_value(SV_CONTEXTMENUKB), KC_VIRTUALKEY | KC_SHIFT | KC_CTRL, f10));
        wm.post_input(InputEvent::Key { mp1: KC_VIRTUALKEY | KC_SHIFT, mp2: f10 });
        assert_eq!(take(&mut wm, q1), Some((c1, WM_CONTEXTMENU, 0, MENU_BY_KEY)), "from the keyboard");
    }

    /// SV_BEGINDRAGKB names no key at first; once set, its key is
    /// WM_BEGINDRAG for the focus window with fPointer FALSE, and the
    /// context-menu key follows SV_CONTEXTMENUKB.
    #[test]
    fn the_begin_drag_key_follows_its_system_value() {
        let (mut wm, [q1, _], [_, c1, ..], _) = two_frames();
        use super::super::constants::{VK_F8, VK_F9};
        let f8 = VK_F8 << WM_CHAR_VKEY_SHIFT;
        assert_eq!(wm.sys_value(SV_BEGINDRAGKB), 0);
        wm.post_input(InputEvent::Key { mp1: KC_VIRTUALKEY | KC_ALT, mp2: f8 });
        assert_eq!(take(&mut wm, q1).map(|m| m.1), Some(WM_CHAR), "no drag key yet");
        wm.sys_values.insert(SV_BEGINDRAGKB, (VK_F8 | (KC_ALT << 16)) as i32);
        wm.post_input(InputEvent::Key { mp1: KC_VIRTUALKEY | KC_ALT, mp2: f8 });
        assert_eq!(take(&mut wm, q1), Some((c1, super::super::pm_drag::WM_BEGINDRAG, 0, 0)));
        wm.post_input(InputEvent::Key { mp1: KC_VIRTUALKEY | KC_ALT | KC_SHIFT, mp2: f8 });
        assert_eq!(take(&mut wm, q1).map(|m| m.1), Some(WM_CHAR), "other shift keys");
        assert!(!is_system_key(0, KC_VIRTUALKEY, 0), "0 names no key");
        // Another pop-up menu key: Shift+F10 is then a key like others.
        wm.sys_values.insert(SV_CONTEXTMENUKB, (VK_F9 | (KC_CTRL << 16)) as i32);
        wm.post_input(InputEvent::Key { mp1: KC_VIRTUALKEY | KC_CTRL, mp2: VK_F9 << WM_CHAR_VKEY_SHIFT });
        assert_eq!(take(&mut wm, q1).map(|m| m.1), Some(WM_CONTEXTMENU));
        wm.post_input(InputEvent::Key { mp1: KC_VIRTUALKEY | KC_SHIFT, mp2: VK_F10 << WM_CHAR_VKEY_SHIFT });
        assert_eq!(take(&mut wm, q1).map(|m| m.1), Some(WM_CHAR));
    }

    #[test]
    fn the_wheel_scrolls_the_window_under_the_pointer_or_a_scroll_bars_owner() {
        let (mut wm, [q1, _], [_, c1, ..], _) = placed_frames();
        let down = crate::loader::constants::SB_LINEDOWN << 16;
        wm.post_input(InputEvent::Pointer { msg: WM_VSCROLL, x: 100, y: 100, mp2: down });
        assert_eq!(take(&mut wm, q1), Some((c1, WM_VSCROLL, 0, down)), "no scroll bar, and no point");
        // Over a scroll bar: its owner scrolls.
        let bar = wm.create_window("WC_SCROLLBAR".into(), c1, q1);
        let w = wm.get_window_mut(bar).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible, w.owner) = (0, 0, 300, 280, true, c1);
        wm.post_input(InputEvent::Pointer { msg: WM_VSCROLL, x: 100, y: 100, mp2: down });
        assert_eq!(take(&mut wm, q1), Some((c1, WM_VSCROLL, 0, down)), "a horizontal one's id is not its");
        let w = wm.get_window_mut(bar).unwrap();
        (w.style, w.id) = (SBS_VERT, 7);
        wm.post_input(InputEvent::Pointer { msg: WM_VSCROLL, x: 100, y: 100, mp2: down });
        assert_eq!(take(&mut wm, q1), Some((c1, WM_VSCROLL, 7, down)));
        // Round six: its tilt (WM_HSCROLL) goes the same way.
        let right = crate::loader::constants::SB_LINERIGHT << 16;
        wm.post_input(InputEvent::Pointer { msg: WM_HSCROLL, x: 100, y: 100, mp2: right });
        assert_eq!(take(&mut wm, q1), Some((c1, WM_HSCROLL, 0, right)), "the scroll bar's owner, mp1 0");
        // The context-menu click: the point, mp2 TRUE.
        wm.post_input(InputEvent::Pointer { msg: WM_CONTEXTMENU, x: 100, y: 100, mp2: 1 });
        let (hwnd, msg, _, mp2) = take(&mut wm, q1).unwrap();
        assert_eq!((msg, mp2), (WM_CONTEXTMENU, 1));
        assert!(hwnd == bar || hwnd == c1);
    }
}
