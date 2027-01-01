// SPDX-License-Identifier: GPL-3.0-or-later
//
// How a text program reads its keyboard now (ADR-0215 stage 2), for the
// input methods: a line, a line that is not echoed (a password), or single
// keys. And whether it waits for a key with none left for it, so that it is
// done with all that was typed before.
//
// A window's program tells its `Reading` in `SharedState`. A child that gets
// the window's keys (`key_relay.rs`) is another process: it tells its
// parent through a report they share, two halves of one atomic word in a
// sealed memfd whose descriptor `WARPINE_KBD_REPORT` names. The child of a child writes into the
// same one. A child without it (one started for a package) reads single
// keys, as far as its parent knows.
//
// Warpine's own (unverified): that the way of reading says what is typed.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::mutex_ext::MutexExt;
use super::SharedState;
use crate::desktop::pixmap::SharedPixmap;

/// The variable naming the descriptor of the report.
pub const KBD_REPORT_ENV: &str = "WARPINE_KBD_REPORT";

/// How keys are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum How {
    Line = 1,
    /// A line with echo off (`KbdSetStatus`).
    Hidden = 2,
    Keys = 3,
}

/// Added to a [`How`]: the program waits, and no key is there.
const WAITS: u32 = 0x100;

/// How `state` reads and waits: `None` while it does not wait.
fn waiting(state: u32) -> Option<How> {
    [How::Line, How::Hidden, How::Keys].into_iter().find(|h| state == *h as u32 | WAITS)
}

/// In a report: the child is to say how it reads, and has not read yet.
const STARTED: u32 = 0x200;

/// The report's size in pels: one atomic word, the state in its low half
/// and how many keys were taken in its high one.
const REPORT_WORDS: u32 = 2;
/// Where the count begins.
const TAKEN_SHIFT: u32 = 32;

struct Child {
    report: SharedPixmap,
    /// How many keys it was given.
    given: AtomicU32,
}

/// The state of a window's program, and its child that gets the keys.
#[derive(Default)]
pub struct Reading {
    state: AtomicU32,
    /// How many of its threads read a line now, and one without echo.
    lines: AtomicU32,
    hidden: AtomicU32,
    child: Mutex<Option<Arc<Child>>>,
}

impl Reading {
    /// How it reads, all its threads together: a password counts before a
    /// line, and a line before the thread that polls for a key beside it.
    fn how(&self) -> How {
        if self.hidden.load(Ordering::Acquire) > 0 { How::Hidden }
        else if self.lines.load(Ordering::Acquire) > 0 { How::Line }
        else { How::Keys }
    }

    fn under_way(&self, how: How) -> Option<&AtomicU32> {
        match how {
            How::Line => Some(&self.lines),
            How::Hidden => Some(&self.hidden),
            How::Keys => None,
        }
    }

    /// A read begins.
    fn begins(&self) {
        let how = self.how() as u32;
        HOW.store(how, Ordering::Relaxed);
        // One that waits still does: another call takes over.
        if self.state.load(Ordering::Relaxed) & !WAITS != how { self.state.store(how, Ordering::Release); }
    }
}

/// In a child: the report, and how it reads now.
static REPORT: OnceLock<(SharedPixmap, i32)> = OnceLock::new();
static HOW: AtomicU32 = AtomicU32::new(How::Keys as u32);

/// A thread of the program reads a single key now.
pub fn reads_key(shared: &SharedState) { shared.kbd_reading.begins(); }

/// A thread of the program reads a line as `how`, until this is dropped.
#[must_use]
pub struct LineRead(Arc<SharedState>, How);

pub fn reads_line(shared: &Arc<SharedState>, how: How) -> LineRead {
    if let Some(n) = shared.kbd_reading.under_way(how) { n.fetch_add(1, Ordering::AcqRel); }
    shared.kbd_reading.begins();
    LineRead(Arc::clone(shared), how)
}

impl Drop for LineRead {
    fn drop(&mut self) {
        let r = &self.0.kbd_reading;
        if let Some(n) = r.under_way(self.1) { n.fetch_sub(1, Ordering::AcqRel); }
        HOW.store(r.how() as u32, Ordering::Relaxed);
    }
}

/// The window's queue was looked at for its own program: a key was there,
/// or none was. Under the queue's lock.
pub fn looked(shared: &SharedState, found: bool) {
    let how = shared.kbd_reading.how() as u32;
    shared.kbd_reading.state.store(if found { how } else { how | WAITS }, Ordering::Release);
}

/// In a child: it looks for a key and finds none, or took one.
pub fn child_looked(found: bool) {
    if let Some(word) = REPORT.get().and_then(|(r, _)| r.atomic()) { tell(word, HOW.load(Ordering::Relaxed), found); }
}

/// Say it in the report, which several threads and processes may write.
fn tell(word: &AtomicU64, how: u32, found: bool) {
    let next = |w: u64| {
        let taken = (w >> TAKEN_SHIFT) as u32;
        let (state, taken) = if found { (how, taken.wrapping_add(1)) } else { (how | WAITS, taken) };
        Some(u64::from(taken) << TAKEN_SHIFT | u64::from(state))
    };
    let _ = word.try_update(Ordering::AcqRel, Ordering::Acquire, next);
}

/// How the program in the window waits for a key, itself or its child, with
/// every key typed so far taken; `None` while it does something else.
pub fn waits(shared: &SharedState) -> Option<How> {
    let queue = shared.kbd_queue.lock_or_recover();
    if !queue.is_empty() { return None; }
    if !super::key_relay::relaying(shared) { return waiting(shared.kbd_reading.state.load(Ordering::Acquire)); }
    let child = shared.kbd_reading.child.lock_or_recover().clone();
    let Some(child) = child else { return Some(How::Keys) };
    let word = child.report.atomic().map_or(0, |w| w.load(Ordering::Acquire));
    let (state, taken) = (word as u32, (word >> TAKEN_SHIFT) as u32);
    // It has no report.
    if state == 0 { return Some(How::Keys); }
    (taken == child.given.load(Ordering::Acquire)).then(|| waiting(state)).flatten()
}

/// `n` keys leave the window's queue for the child. Under the queue's lock.
pub fn gave(shared: &SharedState, n: usize) {
    if let Some(c) = &*shared.kbd_reading.child.lock_or_recover() { c.given.fetch_add(n as u32, Ordering::Release); }
}

/// A child gets the window's keys: its report, for [`pass_to`].
pub fn child_starts(shared: &SharedState) {
    let child = match SharedPixmap::create(REPORT_WORDS, 1) {
        Ok(report) => Some(Arc::new(Child { report, given: AtomicU32::new(0) })),
        Err(e) => {
            log::warn!("no report of how a child reads its keys: {e}");
            None
        }
    };
    *shared.kbd_reading.child.lock_or_recover() = child;
}

/// The window's keys are its own program's again.
pub fn child_ended(shared: &SharedState) { *shared.kbd_reading.child.lock_or_recover() = None; }

/// Give the child that `cmd` starts its report.
pub fn pass_to(shared: &SharedState, cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    let Some(child) = shared.kbd_reading.child.lock_or_recover().clone() else { return };
    let Some(fd) = child.report.fd().map(|fd| fd.as_raw_fd()) else { return };
    if let Some(word) = child.report.atomic() { word.store(STARTED.into(), Ordering::Release); }
    cmd.env(KBD_REPORT_ENV, fd.to_string());
    // SAFETY: the hook runs in the forked child before `exec` and only
    // calls fcntl (async-signal-safe), on a descriptor `child`, which it
    // owns, keeps open.
    unsafe {
        cmd.pre_exec(move || {
            let _open = &child;
            inherited(fd)
        });
    }
}

/// Let what this process becomes keep `fd`; async-signal-safe.
fn inherited(fd: i32) -> std::io::Result<()> {
    // SAFETY: F_SETFD on a descriptor number; it fails when not open.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } != 0 { return Err(std::io::Error::last_os_error()); }
    Ok(())
}

/// Give the child that `cmd` starts this process's own report, with its own
/// keys.
pub fn pass_on(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    let Some(&(_, fd)) = REPORT.get() else { return };
    cmd.env(KBD_REPORT_ENV, fd.to_string());
    // SAFETY: as in `pass_to`; nothing in this process closes the number.
    unsafe { cmd.pre_exec(move || inherited(fd)); }
}

/// In a child: take the report the variable names, if it is one.
pub fn from_env() {
    let Some(fd) = std::env::var(KBD_REPORT_ENV).ok().and_then(|v| v.parse::<i32>().ok()).filter(|&fd| fd > libc::STDERR_FILENO) else { return };
    // Of what this process starts, only `pass_on`'s get it.
    // SAFETY: F_SETFD on a descriptor number; it fails when not open.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 { return; }
    // SAFETY: open, as just seen, and nothing in this process closes the
    // number the parent chose: it is only copied here.
    let copy = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned();
    match copy.and_then(|fd| SharedPixmap::open_writable(fd, REPORT_WORDS, 1)) {
        Ok(report) => { let _ = REPORT.set((report, fd)); }
        Err(e) => log::warn!("no report of how the keys are read: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::KbdKeyInfo;

    fn key(ch: u8) -> KbdKeyInfo { KbdKeyInfo { ch, scan: 0, state: 0, time: 0 } }

    #[test]
    fn a_program_waits_once_it_took_every_key() {
        let l = super::super::Loader::new_mock();
        let s = &l.shared;
        let take = || super::super::key_relay::take_key(s, &mut s.kbd_queue.lock_or_recover());
        assert_eq!(waits(s), None, "it has read nothing yet");
        let line = reads_line(s, How::Line);
        assert_eq!(waits(s), None);
        assert!(take().is_none());
        assert_eq!(waits(s), Some(How::Line));
        s.kbd_queue.lock_or_recover().push_back(key(b'a'));
        assert_eq!(waits(s), None, "a key is there");
        assert!(take().is_some());
        assert_eq!(waits(s), None, "it does something with the key");
        drop(line);
        let hidden = reads_line(s, How::Hidden);
        assert_eq!(waits(s), None, "it has not looked yet");
        assert!(take().is_none());
        assert_eq!(waits(s), Some(How::Hidden));
        // Another thread polls for a key meanwhile (review of round
        // fifty-six: the password counted as single keys from then on).
        let line = reads_line(s, How::Line);
        reads_key(s);
        assert!(super::super::key_relay::peek_key(s, &s.kbd_queue.lock_or_recover()).is_none());
        assert_eq!(waits(s), Some(How::Hidden));
        drop(hidden);
        assert!(take().is_none());
        assert_eq!(waits(s), Some(How::Line));
        drop(line);
        reads_key(s);
        assert!(take().is_none());
        assert_eq!(waits(s), Some(How::Keys));
    }

    /// Several threads say what they took, and nothing of it is lost
    /// (review of round fifty-six).
    #[test]
    fn no_key_taken_goes_uncounted() {
        let report = SharedPixmap::create(REPORT_WORDS, 1).unwrap();
        let word = report.atomic().unwrap();
        std::thread::scope(|s| for found in [true, true, false] {
            s.spawn(move || for _ in 0..20_000 { tell(word, How::Line as u32, found); });
        });
        assert_eq!(word.load(Ordering::Acquire) >> TAKEN_SHIFT, 40_000);
    }

    /// A child says it through the report, and has all its keys only when it
    /// took as many as it was given; one that says nothing reads keys.
    #[test]
    fn a_child_tells_its_parent() {
        let l = super::super::Loader::new_mock();
        let s = &l.shared;
        s.kbd_relays.fetch_add(1, Ordering::Relaxed);
        assert_eq!(waits(s), Some(How::Keys), "no report");
        child_starts(s);
        assert_eq!(waits(s), Some(How::Keys), "nothing in it");
        pass_to(s, &mut std::process::Command::new("true"));
        assert_eq!(waits(s), None, "it is to say it, and has not read yet");
        let report = {
            let c = s.kbd_reading.child.lock_or_recover();
            let fd = c.as_ref().unwrap().report.fd().unwrap().try_clone_to_owned().unwrap();
            SharedPixmap::open_writable(fd, REPORT_WORDS, 1).unwrap()
        };
        let tells = |state: u32, taken: u64| report.atomic().unwrap().store(taken << TAKEN_SHIFT | u64::from(state), Ordering::Release);
        tells(How::Line as u32 | WAITS, 0);
        assert_eq!(waits(s), Some(How::Line));
        gave(s, 2);
        assert_eq!(waits(s), None, "two keys on their way");
        tells(How::Line as u32 | WAITS, 2);
        assert_eq!(waits(s), Some(How::Line));
        tells(How::Hidden as u32, 2);
        assert_eq!(waits(s), None, "at work");
        tells(0xFFFF_FFFF, 2);
        assert_eq!(waits(s), None, "nonsense is no way to read");
        child_ended(s);
        s.kbd_relays.fetch_sub(1, Ordering::Relaxed);
        assert_eq!(waits(s), None, "the parent's own again");
    }
}
