// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's clipboard at the desktop server (ADR-0249, decision 5):
//! [`crate::desktop::clipboard`] has the rules; this asks who may call
//! (a package's process only while it is active), passes messages on to the
//! owner and the viewer, and keeps the host's clipboard text the same as
//! the session's.
//!
//! The host gets a text once the clipboard is closed, not while a program
//! empties and fills it. A promised text reaches the host when a program
//! has read it. A text longer than [`MAX_HOST_TEXT`] stays in the session.

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use log::warn;

use super::Server;
use crate::desktop::calls::Route;
use crate::desktop::clipboard::{Blob, Clipboard, Outcome};
use crate::desktop::proto::{cut_text, ClipCall, ClipReply, ServerMsg, WinCall, WinReply, MAX_TEXT};
use crate::loader::pm_types::handle_slot;

/// The longest text the host's clipboard gets, in bytes (Warpine's own).
const MAX_HOST_TEXT: usize = 16 << 20;

/// How often the host's clipboard gets a text (Warpine's own): a program
/// that copies without end gave the host each of up to [`MAX_HOST_TEXT`].
/// The last one is what it has in the end.
const HOST_TEXT_PERIOD: Duration = Duration::from_millis(100);

/// How old the server's copy of the host clipboard may be before a
/// program's `WinOpenClipbrd` reads it again, once the host sends clipboard
/// events (Warpine's own; round eight R4).
const CLIPBOARD_REREAD: Duration = Duration::from_secs(1);

/// How soon after the server set the host clipboard a clipboard event is
/// taken for that set's echo, not an outside change (Warpine's own;
/// round nine P4).
const CLIPBOARD_ECHO: Duration = Duration::from_millis(500);

/// At most this many of the server's own sets wait for their echo.
const MAX_CLIPBOARD_ECHOES: u32 = 4;

/// What the server knows of the host's clipboard events (round nine P4):
/// its own sets come back as events too, so only an event no set of its
/// own explains shows that the host reports outside changes; until one
/// has, every program's `WinOpenClipbrd` reads the host again.
#[derive(Debug)]
struct ClipboardWatch {
    /// The last read of the host's text.
    read: Instant,
    /// Whether the host has reported a change that was not the server's.
    outside: bool,
    /// The server's own sets whose echo has not come, and the last one's
    /// time.
    echoes: u32,
    last_set: Instant,
    /// The text that was on the clipboard when a program emptied it.
    emptied: Option<String>,
}

impl ClipboardWatch {
    fn new(now: Instant) -> Self {
        ClipboardWatch { read: now, outside: false, echoes: 0, last_set: now, emptied: None }
    }

    /// The server set the host's clipboard.
    fn set_by_us(&mut self, now: Instant) {
        self.echoes = (self.echoes + 1).min(MAX_CLIPBOARD_ECHOES);
        self.last_set = now;
    }

    /// A program put `new` where `old` was.
    fn replaced(&mut self, old: String, new: &str) {
        if !new.is_empty() { self.emptied = None; } else if !old.is_empty() { self.emptied = Some(old); }
    }

    /// Whether the host's `text` is the one a program took away: a clipboard
    /// manager that suffers no empty clipboard puts it back. That is nobody's
    /// new copy, and what the program put there besides stays (release review
    /// of 0.8.0).
    fn is_put_back(&mut self, text: &str) -> bool { self.emptied.take().is_some_and(|t| t == text) }

    /// The host sent a clipboard event: an echo of the server's own set,
    /// when one is due, else an outside change.
    fn event(&mut self, now: Instant) {
        if self.echoes > 0 && now.duration_since(self.last_set) < CLIPBOARD_ECHO {
            self.echoes -= 1;
        } else {
            self.echoes = 0;
            self.outside = true;
        }
    }

    /// The host's text was read.
    fn was_read(&mut self, now: Instant) { self.read = now; }

    /// Whether a program's `WinOpenClipbrd` reads the host again: always
    /// until the host has reported an outside change, then only when the
    /// last read is older than [`CLIPBOARD_REREAD`].
    fn reread(&self, now: Instant) -> bool {
        !self.outside || now.duration_since(self.read) >= CLIPBOARD_REREAD
    }
}

/// The session's clipboard and what the server knows of the host's.
#[derive(Debug)]
pub(super) struct SessionClipboard {
    rules: Clipboard,
    watch: ClipboardWatch,
    /// The host's text, as last read or set.
    host: String,
    /// The host is to get the session's text once the clipboard is closed.
    host_due: bool,
    /// Not before.
    host_next: Instant,
    /// The host's text is to be read once the clipboard is closed.
    read_due: bool,
}

impl SessionClipboard {
    /// `serial`: the last one the server before this one gave out.
    pub fn new(serial: u32, now: Instant) -> SessionClipboard {
        SessionClipboard { rules: Clipboard::after(serial), watch: ClipboardWatch::new(now), host: String::new(), host_due: false, host_next: now, read_due: false }
    }

    pub fn serial(&self) -> u32 { self.rules.serial() }

    pub fn is_empty(&self) -> bool { self.rules.is_empty() }

    pub fn text(&self) -> &str { &self.host }

    /// The text for what a program shows of it.
    pub fn shown(&self) -> ServerMsg {
        let text = cut_text(&self.host, MAX_TEXT);
        ServerMsg::Clipboard { whole: text.len() == self.host.len(), text: text.to_string() }
    }
}

impl Server {
    /// Client `slot`'s call `id` about the clipboard, with a format's data
    /// in `fd`.
    pub(super) fn clipboard_call(&mut self, slot: u32, id: u32, call: ClipCall, fd: Option<OwnedFd>) -> Result<(), String> {
        let now = Instant::now();
        let blob = fd.map(Blob::from_fd).transpose().map_err(|e| format!("bad clipboard data: {e}"))?;
        if self.is_confined(slot) && !self.is_active(slot) && !self.clipboard.rules.always_allowed(slot, &call, now) {
            self.refuse(vec![(slot, id)]);
            return Ok(());
        }
        match call {
            ClipCall::Tell { hwnd, msg, fmt } => {
                self.pass_clipboard_message(slot, id, (hwnd, msg, fmt), now);
                return Ok(());
            }
            // A package names its own windows only.
            ClipCall::SetOwner { hwnd } | ClipCall::SetViewer { hwnd }
                if hwnd != 0 && self.is_confined(slot) && handle_slot(hwnd) != Some(slot) => {
                self.refuse(vec![(slot, id)]);
                return Ok(());
            }
            // The host's text, should it have changed since its last event:
            // read again only while the host sends none, or after a while.
            ClipCall::Open { .. } | ClipCall::Get { .. } if self.clipboard.watch.reread(now) => self.sync_clipboard(),
            _ => {}
        }
        let (reply, data, done) = self.clipboard.rules.serve(slot, &call, blob, now);
        // A package's viewer hears of changes only while it is active.
        let reply = match reply {
            ClipReply::Tell { hwnd } if self.told_nothing(hwnd) => ClipReply::Done,
            r => r,
        };
        if let Some(c) = self.clients.get(&slot).filter(|_| id != 0) {
            c.send_with(&ServerMsg::Answered { id, reply: WinReply::Clip(reply) }, data.as_ref().map(Blob::fd));
        }
        self.clipboard_done(done);
        Ok(())
    }

    /// Whether window `hwnd` is one of a package's that is not active.
    fn told_nothing(&self, hwnd: u32) -> bool {
        handle_slot(hwnd).is_some_and(|s| self.is_confined(s) && !self.is_active(s))
    }

    /// Client `slot` sends the owner or the viewer `message` (window,
    /// message, format), for which an answer asked it.
    fn pass_clipboard_message(&mut self, slot: u32, id: u32, message: (u32, u32, u32), now: Instant) {
        let (hwnd, msg, fmt) = message;
        let route = if self.clipboard.rules.may_tell(slot, hwnd, msg, fmt) {
            let clients = &self.clients;
            self.calls.call_any(slot, id, hwnd, now, true, |c| clients.contains_key(&c))
        } else {
            Route::Refuse
        };
        match route {
            Route::Forward { callee, id } => {
                self.clients[&callee].send(&ServerMsg::Called { id, hwnd, call: WinCall::Send { msg, mp1: fmt.into(), mp2: 0 } });
            }
            Route::Refuse => self.refuse(vec![(slot, id)]),
        }
    }

    /// What a change of the clipboard leads to.
    fn clipboard_done(&mut self, done: Outcome) {
        for (hwnd, msg) in done.told {
            if self.told_nothing(hwnd) { continue; }
            // Nobody waits for the answer: it goes under id 0, no call's.
            if let Some(c) = handle_slot(hwnd).and_then(|s| self.clients.get(&s)) {
                c.send(&ServerMsg::Called { id: 0, hwnd, call: WinCall::Send { msg, mp1: 0, mp2: 0 } });
            }
        }
        self.clipboard.host_due |= done.text_changed;
        self.give_host_text();
    }

    /// Give the host and the programs the session's text, when it has
    /// changed and nobody has the clipboard open.
    pub(super) fn give_host_text(&mut self) {
        if self.clipboard.rules.opener().is_some() { return; }
        if self.clipboard.host_due && Instant::now() < self.clipboard.host_next { return; }
        let read_due = std::mem::take(&mut self.clipboard.read_due);
        if !std::mem::take(&mut self.clipboard.host_due) {
            if read_due { self.sync_clipboard(); }
            return;
        }
        // Reading a long one takes its time too, the same one or not.
        self.clipboard.host_next = Instant::now() + HOST_TEXT_PERIOD;
        let mut text = self.clipboard.rules.text(MAX_HOST_TEXT).unwrap_or_default();
        text.truncate(crate::sdl_clipboard::up_to_nul(&text).len());
        if text == self.clipboard.host { return; }
        match crate::sdl_clipboard::set_text(&self.video, &text) {
            Ok(()) => self.clipboard.watch.set_by_us(Instant::now()),
            Err(e) => warn!("[desktop] cannot set the host clipboard: {e}"),
        }
        let old = std::mem::replace(&mut self.clipboard.host, text);
        self.clipboard.watch.replaced(old, &self.clipboard.host);
        self.show_clipboard();
    }

    /// Client `slot`'s `text` in place of all there is (a VIO window's
    /// Copy, or what a program that came back had).
    pub(super) fn put_text(&mut self, slot: u32, text: &str) {
        if self.is_confined(slot) && !self.is_active(slot) { return; }
        let Ok(blob) = Blob::new(text.as_bytes()) else { return };
        let (_, _, done) = self.clipboard.rules.serve(slot, &ClipCall::Put { tid: 0 }, Some(blob), Instant::now());
        self.clipboard_done(done);
    }

    /// Tell every client the text there is, a confined one only while it is
    /// active.
    fn show_clipboard(&self) {
        let shown = self.clipboard.shown();
        for (&s, c) in &self.clients {
            if !c.confined || self.is_active(s) { c.send(&shown); }
        }
    }

    pub(super) fn host_clipboard_changed(&mut self) {
        self.clipboard.watch.event(Instant::now());
        self.sync_clipboard();
    }

    /// Read the host's text: another one than the server knows is a new
    /// copy, or what its clipboard manager put back.
    pub(super) fn sync_clipboard(&mut self) {
        // (It is to get the session's text, which it does not have yet.)
        if self.clipboard.host_due { return; }
        // What a program is just putting there stays until it is done.
        if self.clipboard.rules.opener().is_some() { self.clipboard.read_due = true; return; }
        self.clipboard.watch.was_read(Instant::now());
        let Some(text) = crate::sdl_clipboard::text(&self.video) else { return };
        if text == self.clipboard.host { return; }
        let back = self.clipboard.watch.is_put_back(&text);
        let done = self.clipboard.rules.from_host(&text, back);
        self.clipboard.host = text;
        self.show_clipboard();
        self.clipboard_done(Outcome { text_changed: false, ..done });
    }

    /// The active program is another one: a package's may not keep the
    /// clipboard open.
    pub(super) fn clipboard_follows_activation(&mut self) {
        if let Some(slot) = self.clipboard.rules.opener().filter(|&s| self.is_confined(s) && !self.is_active(s)) {
            let done = self.clipboard.rules.release(slot);
            self.clipboard_done(done);
        }
    }

    pub(super) fn clipboard_program_gone(&mut self, slot: u32) {
        let done = self.clipboard.rules.program_gone(slot);
        self.clipboard_done(done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round nine P4: the server's own sets come back as events, which
    /// do not count as the host reporting changes; until an outside one
    /// comes, every read goes to the host.
    #[test]
    fn the_clipboard_watch_tells_its_own_sets_from_outside_changes() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut w = ClipboardWatch::new(t0);
        assert!(w.reread(ms(10)), "no event yet: every read");
        // A host that echoes only the server's own sets.
        w.set_by_us(ms(20));
        w.event(ms(30));
        w.was_read(ms(30));
        assert!(w.reread(ms(40)), "its echo is no outside change");
        w.set_by_us(ms(100));
        w.set_by_us(ms(110));
        w.event(ms(120));
        w.event(ms(130));
        assert!(w.reread(ms(140)), "two sets, two echoes");
        // An outside change: from then on, reads only after a while.
        w.event(ms(200));
        w.was_read(ms(200));
        assert!(!w.reread(ms(300)));
        assert!(w.reread(ms(200) + CLIPBOARD_REREAD));
        // An echo that never came does not swallow a later outside event.
        let mut w = ClipboardWatch::new(t0);
        w.set_by_us(ms(0));
        w.event(ms(0) + CLIPBOARD_ECHO + Duration::from_millis(1));
        w.was_read(ms(600));
        assert!(!w.reread(ms(700)), "a late event is the host's");
    }

    #[test]
    fn a_text_the_clipboard_manager_puts_back_is_no_new_copy() {
        let mut w = ClipboardWatch::new(Instant::now());
        assert!(!w.is_put_back(""));
        w.replaced("old".into(), "");
        w.replaced(String::new(), "");
        assert!(w.is_put_back("old"));
        assert!(!w.is_put_back("old"), "once");
        w.replaced("old".into(), "");
        assert!(!w.is_put_back("new") && !w.is_put_back("old"));
        w.replaced("old".into(), "");
        w.replaced(String::new(), "new");
        assert!(!w.is_put_back("old"), "the program copied a text of its own");
    }
}
