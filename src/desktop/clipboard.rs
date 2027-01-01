// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's clipboard (ADR-0249, decision 5): who has it open, the
//! owner's and the viewer's windows, and which formats there are. The
//! desktop server keeps the session's; a program without a server
//! (`WARPINE_DESKTOP=local`) keeps one of its own by the same rules.
//!
//! - It is open to one thread at a time; nobody else reads or changes it
//!   meanwhile.
//! - A format's data lies in a sealed memfd ([`Blob`]) which the program
//!   that put it there made and each reader copies; the server passes the
//!   descriptor on and never looks at the bytes, text apart.
//! - A format may be **promised**: its owner is asked for the data when
//!   somebody reads it (`WM_RENDERFMT`), and before it ends
//!   (`WM_RENDERALLFMTS`). While it is asked, the owner may put the data
//!   there although somebody else has the clipboard open, and its own
//!   `WinOpenClipbrd` and `WinCloseClipbrd` answer without doing anything.
//! - What belongs to a program that ends goes with it, but for the data.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::proto::{ClipCall, ClipFormat, ClipForm, ClipReply, ClipWhat, MAX_CLIP_FORMATS};
use crate::loader::constants::{CFI_POINTER, CF_TEXT, WM_DESTROYCLIPBOARD, WM_DRAWCLIPBOARD, WM_RENDERFMT};
use crate::loader::pm_types::handle_slot;

/// The longest data of one format, in bytes (Warpine's bound).
pub const MAX_CLIP_BYTES: u64 = 256 << 20;
/// The longest data of all formats together (Warpine's bound).
pub const MAX_CLIP_TOTAL: u64 = 512 << 20;
/// How long an owner has to answer `WM_RENDERFMT`.
pub const RENDER_TIME: Duration = super::calls::CALL_EXPIRY;
/// The slot of a program without a desktop server.
pub const LOCAL_SLOT: u32 = u32::MAX;

/// The data of a format: memory nobody can change.
#[derive(Debug, Clone)]
pub struct Blob {
    fd: Arc<OwnedFd>,
    len: usize,
}

impl Blob {
    pub fn new(bytes: &[u8]) -> std::io::Result<Blob> {
        if bytes.len() as u64 > MAX_CLIP_BYTES { return Err(std::io::ErrorKind::FileTooLarge.into()); }
        Ok(Blob { fd: Arc::new(super::pixmap::sealed_bytes(bytes)?), len: bytes.len() })
    }

    /// Another process's: refused unless its size and its bytes are sealed.
    pub fn from_fd(fd: OwnedFd) -> std::io::Result<Blob> {
        let len = super::pixmap::sealed_size(&fd)?;
        if !super::pixmap::sealed_against_writing(&fd) { return Err(std::io::ErrorKind::InvalidData.into()); }
        if len > MAX_CLIP_BYTES { return Err(std::io::ErrorKind::FileTooLarge.into()); }
        Ok(Blob { fd: Arc::new(fd), len: len as usize })
    }

    pub fn fd(&self) -> BorrowedFd<'_> { self.fd.as_fd() }

    pub fn read(&self) -> std::io::Result<Vec<u8>> {
        let mut bytes = vec![0; self.len];
        std::fs::File::from(self.fd.try_clone()?).read_exact_at(&mut bytes, 0)?;
        Ok(bytes)
    }
}

#[derive(Debug, Clone)]
enum Content {
    /// Its owner still has to give it; `asked` already since the clipboard
    /// was opened.
    Promised { asked: bool },
    Painted,
    Kept,
    Data(ClipForm, Blob),
}

#[derive(Debug, Clone)]
struct Entry {
    fmt: u32,
    flags: u32,
    serial: u32,
    /// The program that put it there.
    by: u32,
    content: Content,
}

/// What a call did besides its answer.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Windows to send a message without waiting for them.
    pub told: Vec<(u32, u32)>,
    /// `CF_TEXT` is another one now, or gone.
    pub text_changed: bool,
}

#[derive(Debug, Default)]
pub struct Clipboard {
    /// The formats, in the order of their numbers.
    entries: Vec<Entry>,
    /// The program and thread that have it open.
    opener: Option<(u32, u32)>,
    /// The program asked for a promised format, that format, and until when
    /// it may answer.
    rendering: Option<(u32, u32, Instant)>,
    owner: u32,
    viewer: u32,
    /// The formats changed since the viewer was told.
    changed: bool,
    /// The last serial given out.
    serial: u32,
    /// The program that is to send this message to this window (`Tell`).
    telling: Vec<(u32, u32, u32)>,
}

/// The program window `hwnd` belongs to.
fn slot_of(hwnd: u32) -> u32 { handle_slot(hwnd).unwrap_or(LOCAL_SLOT) }

impl Clipboard {
    /// One whose serials go on after `serial`, the last server's.
    pub fn after(serial: u32) -> Clipboard { Clipboard { serial, ..Clipboard::default() } }

    pub fn serial(&self) -> u32 { self.serial }

    pub fn opener(&self) -> Option<u32> { self.opener.map(|(slot, _)| slot) }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        self.serial
    }

    fn entry(&mut self, fmt: u32) -> Option<&mut Entry> { self.entries.iter_mut().find(|e| e.fmt == fmt) }

    /// Whether thread `tid` of `slot` may read and change it: it has it
    /// open, or nobody has.
    fn free_for(&self, slot: u32, tid: u32) -> bool { self.opener.is_none_or(|o| o == (slot, tid)) }

    fn is_rendering(&self, slot: u32, now: Instant) -> bool { self.rendering.is_some_and(|(s, _, until)| s == slot && now < until) }

    /// Whether a program that may not have the clipboard now (a package's
    /// that is not active) may make `call` all the same: to give up what it
    /// has, and to give what it promised.
    pub fn always_allowed(&self, slot: u32, call: &ClipCall, now: Instant) -> bool {
        match call {
            ClipCall::Close { .. } | ClipCall::Ended { .. } | ClipCall::Gone { .. } | ClipCall::Owes { .. } => true,
            ClipCall::Open { .. } => self.is_rendering(slot, now),
            ClipCall::Set { fmt, .. } => self.owes(slot, *fmt),
            _ => false,
        }
    }

    /// Whether `slot`'s window owns the clipboard and promised `fmt`.
    fn owes(&self, slot: u32, fmt: u32) -> bool {
        self.owner != 0 && slot_of(self.owner) == slot
            && self.entries.iter().any(|e| e.fmt == fmt && matches!(e.content, Content::Promised { .. }))
    }

    /// Whether `slot` was told to send `hwnd` message `msg` (about `fmt`),
    /// which it may do once.
    pub fn may_tell(&mut self, slot: u32, hwnd: u32, msg: u32, fmt: u32) -> bool {
        if msg == WM_RENDERFMT {
            return self.owner == hwnd && self.opener.is_none_or(|(s, _)| s == slot)
                && self.entries.iter().any(|e| e.fmt == fmt && matches!(e.content, Content::Promised { asked: true }));
        }
        let at = self.telling.iter().position(|&t| t == (slot, hwnd, msg));
        at.map(|i| self.telling.swap_remove(i)).is_some()
    }

    /// `hwnd`'s part is over: the reply tells `slot` to send it `msg`.
    fn tell(&mut self, slot: u32, hwnd: u32, msg: u32) -> ClipReply {
        if hwnd == 0 { return ClipReply::Done; }
        self.telling.retain(|&(s, _, m)| (s, m) != (slot, msg));
        self.telling.push((slot, hwnd, msg));
        ClipReply::Tell { hwnd }
    }

    /// Nobody has it open any more: the reply to program `slot`, which had.
    fn closed(&mut self, slot: u32) -> ClipReply {
        (self.opener, self.rendering) = (None, None);
        if std::mem::take(&mut self.changed) { self.tell(slot, self.viewer, WM_DRAWCLIPBOARD) } else { ClipReply::Done }
    }

    /// Program `slot` makes `call`, its data in `blob`.
    pub fn serve(&mut self, slot: u32, call: &ClipCall, blob: Option<Blob>, now: Instant) -> (ClipReply, Option<Blob>, Outcome) {
        let mut out = Outcome::default();
        let reply = match *call {
            ClipCall::Open { tid } => {
                if self.opener == Some((slot, tid)) || self.is_rendering(slot, now) {
                    ClipReply::Formats(self.formats())
                } else if self.opener.is_some() {
                    ClipReply::Busy
                } else {
                    self.opener = Some((slot, tid));
                    self.rendering = None;
                    for e in &mut self.entries {
                        if let Content::Promised { asked } = &mut e.content { *asked = false; }
                    }
                    ClipReply::Formats(self.formats())
                }
            }
            ClipCall::Close { tid } => {
                if self.is_rendering(slot, now) {
                    ClipReply::Done
                } else if self.opener != Some((slot, tid)) {
                    ClipReply::None
                } else {
                    self.closed(slot)
                }
            }
            ClipCall::Ended { tid } => if self.opener == Some((slot, tid)) { self.closed(slot) } else { ClipReply::None },
            ClipCall::Empty { tid } => {
                if !self.free_for(slot, tid) { return (ClipReply::Busy, None, out); }
                // An owner that empties it while it is asked for something is
                // asked no more all the same.
                let rendering = self.rendering.filter(|_| self.is_rendering(slot, now));
                out.text_changed = self.clear();
                self.rendering = rendering;
                let owner = std::mem::take(&mut self.owner);
                self.tell(slot, owner, WM_DESTROYCLIPBOARD)
            }
            ClipCall::Set { tid, fmt, flags, what } => {
                let owed = self.owes(slot, fmt);
                if !(owed || self.is_rendering(slot, now) || self.free_for(slot, tid)) { return (ClipReply::Busy, None, out); }
                let content = match (what, blob) {
                    // The answer to a question for it is no new promise: the
                    // reader would ask for ever.
                    (ClipWhat::Promised, _) => Content::Promised {
                        asked: self.is_rendering(slot, now)
                            || self.entry(fmt).is_some_and(|e| matches!(e.content, Content::Promised { asked: true })),
                    },
                    (ClipWhat::Painted, _) => Content::Painted,
                    (ClipWhat::Kept, _) => Content::Kept,
                    (ClipWhat::Data(form), Some(blob)) => Content::Data(form, blob),
                    (ClipWhat::Data(_), None) => return (ClipReply::None, None, out),
                };
                // Data that was promised is no change: a viewer that reads
                // it would be told of its own reading.
                let is_change = !(owed && what != ClipWhat::Promised);
                match self.put(slot, fmt, flags, content) {
                    Some(serial) => {
                        self.changed |= is_change;
                        out.text_changed = fmt == CF_TEXT;
                        ClipReply::Placed { serial }
                    }
                    None => ClipReply::None,
                }
            }
            ClipCall::Put { tid } => {
                if !self.free_for(slot, tid) { return (ClipReply::Busy, None, out); }
                let Some(blob) = blob else { return (ClipReply::None, None, out) };
                self.replace_with_text(slot, blob, &mut out);
                ClipReply::Placed { serial: self.serial }
            }
            ClipCall::Get { tid, fmt, known } => {
                if !self.free_for(slot, tid) { return (ClipReply::Busy, None, out); }
                let owner = self.owner;
                // Its owner was asked, and the answer is there or is none.
                if self.rendering.is_some_and(|(_, f, _)| f == fmt) { self.rendering = None; }
                let Some(e) = self.entry(fmt) else { return (ClipReply::None, None, out) };
                let serial = e.serial;
                match &mut e.content {
                    Content::Data(..) | Content::Kept if serial == known => ClipReply::Same,
                    Content::Data(form, blob) => return (ClipReply::Data { form: *form, serial }, Some(blob.clone()), out),
                    Content::Promised { asked: asked @ false } if owner != 0 => {
                        *asked = true;
                        self.rendering = Some((slot_of(owner), fmt, now + RENDER_TIME));
                        return (ClipReply::Promised { owner }, None, out);
                    }
                    Content::Promised { .. } | Content::Painted | Content::Kept => ClipReply::None,
                }
            }
            ClipCall::List { tid } => {
                if !self.free_for(slot, tid) { return (ClipReply::Busy, None, out); }
                ClipReply::Formats(self.formats())
            }
            ClipCall::Windows => ClipReply::Windows { owner: self.owner, viewer: self.viewer },
            ClipCall::SetOwner { hwnd } => { self.owner = hwnd; ClipReply::Done }
            ClipCall::SetViewer { hwnd } => { self.viewer = hwnd; ClipReply::Done }
            ClipCall::Gone { ref hwnds } => {
                for &h in hwnds.iter().filter(|&&h| h != 0 && slot_of(h) == slot) { self.window_gone(h, &mut out); }
                ClipReply::Done
            }
            ClipCall::Owes { hwnd } => {
                let mut owed = false;
                if hwnd != 0 && self.owner == hwnd && slot_of(hwnd) == slot {
                    for e in &mut self.entries {
                        if let Content::Promised { asked } = &mut e.content { owed |= !std::mem::replace(asked, true); }
                    }
                }
                if owed { ClipReply::Done } else { ClipReply::None }
            }
            // The caller passes it on ([`Self::may_tell`]).
            ClipCall::Tell { .. } => ClipReply::None,
        };
        (reply, None, out)
    }

    fn formats(&self) -> Vec<ClipFormat> {
        self.entries.iter().map(|e| ClipFormat { fmt: e.fmt, flags: e.flags, serial: e.serial }).collect()
    }

    /// `None` past [`MAX_CLIP_FORMATS`] and [`MAX_CLIP_TOTAL`], which leaves
    /// all as it was.
    fn put(&mut self, by: u32, fmt: u32, flags: u32, content: Content) -> Option<u32> {
        let bytes = |c: &Content| if let Content::Data(_, blob) = c { blob.len as u64 } else { 0 };
        let others: u64 = self.entries.iter().filter(|e| e.fmt != fmt).map(|e| bytes(&e.content)).sum();
        if others + bytes(&content) > MAX_CLIP_TOTAL { return None; }
        let at = match self.entries.binary_search_by_key(&fmt, |e| e.fmt) {
            Ok(i) => { self.entries.remove(i); i }
            Err(_) if self.entries.len() >= MAX_CLIP_FORMATS => return None,
            Err(i) => i,
        };
        let serial = self.next_serial();
        self.entries.insert(at, Entry { fmt, flags, serial, by, content });
        Some(serial)
    }

    /// Take every format away; whether there was a text.
    fn clear(&mut self) -> bool {
        let text = self.entry(CF_TEXT).is_some();
        self.changed |= !self.entries.is_empty();
        self.entries.clear();
        self.rendering = None;
        text
    }

    /// Text `blob` of `by` in place of all there is, the owner and the
    /// viewer told at once.
    fn replace_with_text(&mut self, by: u32, blob: Blob, out: &mut Outcome) {
        self.clear();
        self.put(by, CF_TEXT, CFI_POINTER, Content::Data(ClipForm::Text, blob));
        self.tell_all(out);
    }

    fn tell_all(&mut self, out: &mut Outcome) {
        self.changed = false;
        out.text_changed = true;
        let owner = std::mem::take(&mut self.owner);
        out.told.extend([(owner, WM_DESTROYCLIPBOARD), (self.viewer, WM_DRAWCLIPBOARD)].into_iter().filter(|&(h, _)| h != 0));
    }

    /// The host's clipboard holds `text` now, which no program put there:
    /// `back` when it is what a program just took away, which leaves the
    /// formats there are.
    pub fn from_host(&mut self, text: &str, back: bool) -> Outcome {
        let mut out = Outcome::default();
        if back && (text.is_empty() || self.entry(CF_TEXT).is_some()) { return out; }
        let blob = if text.is_empty() { None } else { Blob::new(text.as_bytes()).ok() };
        match blob {
            Some(blob) if back => {
                self.put(LOCAL_SLOT, CF_TEXT, CFI_POINTER, Content::Data(ClipForm::Text, blob));
                out.text_changed = true;
            }
            Some(blob) => self.replace_with_text(LOCAL_SLOT, blob, &mut out),
            None => { self.clear(); self.tell_all(&mut out); }
        }
        out
    }

    /// The text there is, if it is given and not promised, and has at most
    /// `max` bytes.
    pub fn text(&self, max: usize) -> Option<String> {
        self.entries.iter().find(|e| e.fmt == CF_TEXT).and_then(|e| match &e.content {
            Content::Data(ClipForm::Text, blob) if blob.len <= max => String::from_utf8(blob.read().ok()?).ok(),
            _ => None,
        })
    }

    pub fn is_empty(&self) -> bool { self.entries.is_empty() }

    /// What nobody can give any more goes, the viewer told of it.
    fn drop_entries(&mut self, gone: impl Fn(&Entry) -> bool, out: &mut Outcome) {
        let before = self.entries.len();
        out.text_changed |= self.entries.iter().any(|e| e.fmt == CF_TEXT && gone(e));
        self.entries.retain(|e| !gone(e));
        if self.entries.len() == before { return; }
        if self.opener.is_some() { self.changed = true; } else if self.viewer != 0 { out.told.push((self.viewer, WM_DRAWCLIPBOARD)); }
    }

    fn window_gone(&mut self, hwnd: u32, out: &mut Outcome) {
        if self.viewer == hwnd { self.viewer = 0; }
        self.telling.retain(|t| t.1 != hwnd);
        if self.owner == hwnd {
            (self.owner, self.rendering) = (0, None);
            self.drop_entries(|e| matches!(e.content, Content::Promised { .. } | Content::Painted), out);
        }
    }

    /// Program `slot` ended.
    pub fn program_gone(&mut self, slot: u32) -> Outcome {
        let mut out = Outcome::default();
        self.telling.retain(|t| t.0 != slot);
        if self.viewer != 0 && slot_of(self.viewer) == slot { self.window_gone(self.viewer, &mut out); }
        if self.owner != 0 && slot_of(self.owner) == slot { self.window_gone(self.owner, &mut out); }
        self.drop_entries(|e| e.by == slot && matches!(e.content, Content::Kept), &mut out);
        out.told.extend(self.release(slot).told);
        out
    }

    /// Program `slot` may not keep it open any longer. The viewer hears of
    /// what it changed, as if it had closed it.
    pub fn release(&mut self, slot: u32) -> Outcome {
        let mut out = Outcome::default();
        if self.opener.is_none_or(|(s, _)| s != slot) { return out; }
        (self.opener, self.rendering) = (None, None);
        if std::mem::take(&mut self.changed) && self.viewer != 0 { out.told.push((self.viewer, WM_DRAWCLIPBOARD)); }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{CFI_HANDLE, CF_BITMAP};

    const A: u32 = 1;
    const B: u32 = 2;
    const OWN_FORMAT: u32 = 0xC005;

    /// A window of the program in `slot`.
    fn window(slot: u32) -> u32 { super::super::proto::slot_address(slot) + 0x1001 }

    struct Fx { c: Clipboard, now: Instant }

    impl Fx {
        fn new() -> Fx { Fx { c: Clipboard::default(), now: Instant::now() } }
        fn call(&mut self, slot: u32, call: ClipCall) -> ClipReply { self.c.serve(slot, &call, None, self.now).0 }
        fn put(&mut self, slot: u32, fmt: u32, form: ClipForm, bytes: &[u8]) -> ClipReply {
            let call = ClipCall::Set { tid: 1, fmt, flags: CFI_POINTER, what: ClipWhat::Data(form) };
            self.c.serve(slot, &call, Some(Blob::new(bytes).unwrap()), self.now).0
        }
        fn promise(&mut self, slot: u32, fmt: u32) -> ClipReply {
            self.call(slot, ClipCall::Set { tid: 1, fmt, flags: CFI_POINTER, what: ClipWhat::Promised })
        }
        fn read(&mut self, slot: u32, fmt: u32) -> Option<Vec<u8>> {
            let (_, blob, _) = self.c.serve(slot, &ClipCall::Get { tid: 1, fmt, known: 0 }, None, self.now);
            blob.map(|b| b.read().unwrap())
        }
        fn formats(&self) -> Vec<u32> { self.c.formats().iter().map(|f| f.fmt).collect() }
    }

    /// A thread that ends while its program is asked for a format it
    /// promised leaves the clipboard closed: nobody else closes it.
    #[test]
    fn a_thread_that_ends_while_rendering_closes_it() {
        let mut f = Fx::new();
        f.call(A, ClipCall::Open { tid: 1 });
        f.call(A, ClipCall::SetOwner { hwnd: window(A) });
        f.promise(A, CF_TEXT);
        assert_eq!(f.call(A, ClipCall::Get { tid: 1, fmt: CF_TEXT, known: 0 }), ClipReply::Promised { owner: window(A) });
        assert_eq!(f.call(A, ClipCall::Close { tid: 1 }), ClipReply::Done);
        assert_eq!(f.call(B, ClipCall::Open { tid: 1 }), ClipReply::Busy, "the answering window's closing counts for nothing");
        assert_eq!(f.call(A, ClipCall::Ended { tid: 2 }), ClipReply::None, "another thread");
        assert_eq!(f.call(A, ClipCall::Ended { tid: 1 }), ClipReply::Done);
        assert!(matches!(f.call(B, ClipCall::Open { tid: 1 }), ClipReply::Formats(_)));
    }

    #[test]
    fn one_thread_has_it_open_and_the_others_wait() {
        let mut f = Fx::new();
        assert_eq!(f.call(A, ClipCall::Open { tid: 1 }), ClipReply::Formats(Vec::new()));
        assert_eq!(f.call(A, ClipCall::Open { tid: 1 }), ClipReply::Formats(Vec::new()), "open already");
        for (slot, tid) in [(A, 2), (B, 1)] {
            assert_eq!(f.call(slot, ClipCall::Open { tid }), ClipReply::Busy);
            assert_eq!(f.call(slot, ClipCall::Empty { tid }), ClipReply::Busy);
            assert_eq!(f.call(slot, ClipCall::Get { tid, fmt: CF_TEXT, known: 0 }), ClipReply::Busy);
            assert_eq!(f.call(slot, ClipCall::List { tid }), ClipReply::Busy);
            assert_eq!(f.call(slot, ClipCall::Set { tid, fmt: 1, flags: 0, what: ClipWhat::Kept }), ClipReply::Busy);
            assert_eq!(f.call(slot, ClipCall::Close { tid }), ClipReply::None, "not theirs to close");
        }
        assert_eq!(f.call(A, ClipCall::Close { tid: 1 }), ClipReply::Done);
        assert_eq!(f.call(B, ClipCall::Open { tid: 1 }), ClipReply::Formats(Vec::new()));
        // A program that ends with it open leaves it closed.
        f.c.program_gone(B);
        assert_eq!(f.call(A, ClipCall::Open { tid: 1 }), ClipReply::Formats(Vec::new()));
    }

    #[test]
    fn every_program_reads_every_format() {
        let mut f = Fx::new();
        f.call(A, ClipCall::Open { tid: 1 });
        let long = vec![b'x'; 200_000];
        assert!(matches!(f.put(A, OWN_FORMAT, ClipForm::Memory, &[1, 2, 3]), ClipReply::Placed { .. }));
        assert!(matches!(f.put(A, CF_TEXT, ClipForm::Text, &long), ClipReply::Placed { .. }));
        f.call(A, ClipCall::Close { tid: 1 });
        assert_eq!(f.formats(), [CF_TEXT, OWN_FORMAT]);
        assert_eq!(f.read(B, CF_TEXT), Some(long));
        assert_eq!(f.read(B, OWN_FORMAT), Some(vec![1, 2, 3]));
        assert_eq!(f.read(B, CF_BITMAP), None);
        // The data outlives the program; what only it could read does not.
        f.call(A, ClipCall::Set { tid: 1, fmt: CF_BITMAP, flags: CFI_HANDLE, what: ClipWhat::Kept });
        f.c.program_gone(A);
        assert_eq!(f.formats(), [CF_TEXT, OWN_FORMAT]);
    }

    /// Review of round 7b: an owner that answers a question for its data
    /// with another promise is asked once, also when it empties the
    /// clipboard first; a reader that asks again would never end.
    #[test]
    fn a_promise_made_again_is_asked_for_once() {
        for empties in [false, true] {
            let mut f = Fx::new();
            f.call(A, ClipCall::SetOwner { hwnd: window(A) });
            f.promise(A, CF_TEXT);
            let get = ClipCall::Get { tid: 1, fmt: CF_TEXT, known: 0 };
            assert_eq!(f.call(B, get.clone()), ClipReply::Promised { owner: window(A) });
            if empties {
                f.call(A, ClipCall::Empty { tid: 1 });
                f.call(A, ClipCall::SetOwner { hwnd: window(A) });
            }
            f.promise(A, CF_TEXT);
            assert_eq!(f.call(B, get.clone()), ClipReply::None, "empties {empties}");
            // As at its end.
            f.promise(A, OWN_FORMAT);
            assert_eq!(f.call(A, ClipCall::Owes { hwnd: window(A) }), ClipReply::Done);
            f.promise(A, OWN_FORMAT);
            assert_eq!(f.call(A, ClipCall::Owes { hwnd: window(A) }), ClipReply::None);
        }
    }

    /// Review of round 7b: once a reader has what it asked for, the owner's
    /// calls count as any program's again.
    #[test]
    fn an_owner_that_answered_is_no_longer_rendering() {
        let mut f = Fx::new();
        f.call(B, ClipCall::SetViewer { hwnd: window(B) });
        f.call(A, ClipCall::SetOwner { hwnd: window(A) });
        f.promise(A, CF_TEXT);
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: CF_TEXT, known: 0 }), ClipReply::Promised { owner: window(A) });
        f.put(A, CF_TEXT, ClipForm::Text, b"a");
        assert_eq!(f.read(B, CF_TEXT), Some(b"a".to_vec()));
        f.call(A, ClipCall::Open { tid: 1 });
        assert_eq!(f.call(B, ClipCall::Open { tid: 1 }), ClipReply::Busy, "A has it open");
        assert_eq!(f.call(A, ClipCall::Close { tid: 1 }), ClipReply::Tell { hwnd: window(B) });
    }

    /// Review of round 7b: all formats together have a bound; one past it
    /// changes nothing.
    #[test]
    fn all_formats_together_have_a_bound() {
        let mut f = Fx::new();
        let big = Blob { len: MAX_CLIP_BYTES as usize, ..Blob::new(b"x").unwrap() };
        let mut set = |fmt| f.c.serve(A, &ClipCall::Set { tid: 1, fmt, flags: 0, what: ClipWhat::Data(ClipForm::Memory) }, Some(big.clone()), f.now).0;
        for fmt in [OWN_FORMAT, OWN_FORMAT + 1, OWN_FORMAT] { assert!(matches!(set(fmt), ClipReply::Placed { .. })); }
        assert_eq!(set(OWN_FORMAT + 2), ClipReply::None);
        assert_eq!(f.formats(), [OWN_FORMAT, OWN_FORMAT + 1]);
    }

    /// Review of round 7b: the viewer hears what a program changed that went
    /// before it closed the clipboard, once.
    #[test]
    fn the_viewer_hears_of_a_program_that_went() {
        for other in [false, true] {
            let mut f = Fx::new();
            let viewer = window(B);
            f.call(B, ClipCall::SetViewer { hwnd: viewer });
            f.call(A, ClipCall::Open { tid: 1 });
            if other { f.call(A, ClipCall::Set { tid: 1, fmt: CF_BITMAP, flags: CFI_HANDLE, what: ClipWhat::Kept }); }
            f.put(A, CF_TEXT, ClipForm::Text, b"a");
            assert_eq!(f.c.program_gone(A).told, [(viewer, WM_DRAWCLIPBOARD)]);
            assert!(f.c.program_gone(A).told.is_empty());
        }
    }

    #[test]
    fn a_reader_that_has_the_data_is_told_so() {
        let mut f = Fx::new();
        let ClipReply::Placed { serial } = f.put(A, CF_TEXT, ClipForm::Text, b"a") else { panic!() };
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: CF_TEXT, known: serial }), ClipReply::Same);
        let ClipReply::Placed { serial: next } = f.put(A, CF_TEXT, ClipForm::Text, b"a") else { panic!() };
        assert_ne!(serial, next, "put there again");
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: CF_TEXT, known: serial }), ClipReply::Data { form: ClipForm::Text, serial: next });
    }

    #[test]
    fn the_viewer_is_told_once_it_is_closed_after_a_change() {
        let mut f = Fx::new();
        let viewer = window(B);
        f.call(B, ClipCall::SetViewer { hwnd: viewer });
        f.call(A, ClipCall::Open { tid: 1 });
        f.put(A, CF_TEXT, ClipForm::Text, b"a");
        assert!(!f.c.may_tell(A, viewer, WM_DRAWCLIPBOARD, 0), "not yet");
        assert_eq!(f.call(A, ClipCall::Close { tid: 1 }), ClipReply::Tell { hwnd: viewer });
        assert!(!f.c.may_tell(B, viewer, WM_DRAWCLIPBOARD, 0), "not B's to send");
        assert!(f.c.may_tell(A, viewer, WM_DRAWCLIPBOARD, 0) && !f.c.may_tell(A, viewer, WM_DRAWCLIPBOARD, 0), "once");
        f.call(B, ClipCall::Open { tid: 1 });
        assert_eq!(f.call(B, ClipCall::Close { tid: 1 }), ClipReply::Done, "nothing changed");
    }

    #[test]
    fn a_promised_format_is_asked_for_when_it_is_read() {
        let mut f = Fx::new();
        let (owner, viewer) = (window(A), window(B));
        f.call(A, ClipCall::Open { tid: 1 });
        f.promise(A, CF_TEXT);
        f.promise(A, OWN_FORMAT);
        f.call(A, ClipCall::SetOwner { hwnd: owner });
        f.call(A, ClipCall::Close { tid: 1 });
        f.call(B, ClipCall::SetViewer { hwnd: viewer });
        f.call(B, ClipCall::Open { tid: 1 });
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: CF_TEXT, known: 0 }), ClipReply::Promised { owner });
        assert!(f.c.may_tell(B, owner, WM_RENDERFMT, CF_TEXT) && !f.c.may_tell(B, owner, WM_RENDERFMT, OWN_FORMAT));
        // The owner's own opening and closing change nothing.
        assert!(matches!(f.call(A, ClipCall::Open { tid: 1 }), ClipReply::Formats(_)));
        assert!(matches!(f.put(A, CF_TEXT, ClipForm::Text, b"late"), ClipReply::Placed { .. }));
        assert_eq!(f.call(A, ClipCall::Close { tid: 1 }), ClipReply::Done);
        assert_eq!(f.c.opener(), Some(B));
        assert_eq!(f.read(B, CF_TEXT).as_deref(), Some(&b"late"[..]));
        // One the owner does not give counts as none until it is opened
        // the next time.
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: OWN_FORMAT, known: 0 }), ClipReply::Promised { owner });
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: OWN_FORMAT, known: 0 }), ClipReply::None);
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: OWN_FORMAT, known: 0 }), ClipReply::None);
        assert_eq!(f.call(B, ClipCall::Close { tid: 1 }), ClipReply::Done, "reading is no change");
        f.call(B, ClipCall::Open { tid: 1 });
        assert_eq!(f.call(B, ClipCall::Get { tid: 1, fmt: OWN_FORMAT, known: 0 }), ClipReply::Promised { owner });
    }

    #[test]
    fn what_an_owner_still_owes_goes_with_its_window() {
        let mut f = Fx::new();
        let owner = window(A);
        f.call(A, ClipCall::SetOwner { hwnd: owner });
        f.put(A, CF_TEXT, ClipForm::Text, b"a");
        f.promise(A, OWN_FORMAT);
        assert_eq!(f.call(B, ClipCall::Owes { hwnd: owner }), ClipReply::None, "not B's window");
        assert_eq!(f.call(A, ClipCall::Owes { hwnd: owner }), ClipReply::Done);
        assert_eq!(f.call(A, ClipCall::Owes { hwnd: owner }), ClipReply::None, "asked once");
        f.call(B, ClipCall::Gone { hwnds: vec![owner] });
        assert_eq!(f.formats(), [CF_TEXT, OWN_FORMAT], "not B's window");
        f.call(A, ClipCall::Gone { hwnds: vec![owner] });
        assert_eq!(f.formats(), [CF_TEXT]);
        assert_eq!(f.call(A, ClipCall::Windows), ClipReply::Windows { owner: 0, viewer: 0 });
    }

    #[test]
    fn emptied_it_has_no_owner_who_is_to_be_told() {
        let mut f = Fx::new();
        let owner = window(A);
        f.call(A, ClipCall::SetOwner { hwnd: owner });
        f.put(A, CF_TEXT, ClipForm::Text, b"a");
        assert_eq!(f.call(B, ClipCall::Empty { tid: 1 }), ClipReply::Tell { hwnd: owner });
        assert!(f.c.may_tell(B, owner, WM_DESTROYCLIPBOARD, 0));
        assert!(f.c.is_empty());
        assert_eq!(f.call(B, ClipCall::Empty { tid: 1 }), ClipReply::Done);
    }

    #[test]
    fn a_text_put_there_at_once_takes_the_place_of_all() {
        let mut f = Fx::new();
        let (owner, viewer) = (window(A), window(B));
        f.call(A, ClipCall::SetOwner { hwnd: owner });
        f.call(B, ClipCall::SetViewer { hwnd: viewer });
        f.promise(A, OWN_FORMAT);
        let (reply, _, out) = f.c.serve(B, &ClipCall::Put { tid: 9 }, Some(Blob::new("é".as_bytes()).unwrap()), f.now);
        assert!(matches!(reply, ClipReply::Placed { .. }) && out.text_changed);
        assert_eq!(out.told, [(owner, WM_DESTROYCLIPBOARD), (viewer, WM_DRAWCLIPBOARD)]);
        assert_eq!((f.formats(), f.c.text(2).as_deref()), (vec![CF_TEXT], Some("é")));
        assert_eq!(f.c.text(1), None, "too long for who asks");
        // The host's: the same; what a program took away and the host put
        // back leaves the rest.
        assert_eq!(f.c.from_host("host", false).told, [(viewer, WM_DRAWCLIPBOARD)]);
        f.call(A, ClipCall::Empty { tid: 1 });
        f.put(A, OWN_FORMAT, ClipForm::Memory, &[1]);
        assert!(f.c.from_host("host", true).told.is_empty());
        assert_eq!(f.formats(), [CF_TEXT, OWN_FORMAT]);
    }

    #[test]
    fn formats_and_memory_are_bounded() {
        let mut f = Fx::new();
        for fmt in 1..=MAX_CLIP_FORMATS as u32 { assert!(matches!(f.put(A, fmt, ClipForm::Memory, &[0]), ClipReply::Placed { .. })); }
        assert_eq!(f.put(A, 1000, ClipForm::Memory, &[0]), ClipReply::None);
        assert!(matches!(f.put(A, 1, ClipForm::Memory, &[0]), ClipReply::Placed { .. }), "one there is replaced");
        // Memory its maker could still change is refused.
        let open = super::super::pixmap::sealed_memory(8).unwrap();
        assert!(Blob::from_fd(open).is_err());
        let blob = Blob::new(b"abc").unwrap();
        assert_eq!(Blob::from_fd(blob.fd().try_clone_to_owned().unwrap()).unwrap().read().unwrap(), b"abc");
    }
}
