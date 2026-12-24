// SPDX-License-Identifier: GPL-3.0-or-later
//
// How a text program reads its keyboard now (ADR-0215 stage 2), for the
// input methods: a line, a line that is not echoed (a password), or single
// keys. And whether it waits for a key with none left for it, so that it is
// done with all that was typed before.
//
// A window's program tells its `Reading` in `SharedState`. A child that gets
// the window's keys (`key_relay.rs`) is another process: it tells its
// parent through a report they share, two words in a sealed memfd whose
// descriptor `WARPINE_KBD_REPORT` names. The child of a child writes into the
// same one. A child without it (one started for a package) reads single
// keys, as far as its parent knows.
//
// Warpine's own (unverified): that the way of reading says what is typed.

use std::os::fd::{AsRawFd, BorrowedFd};
use std::sync::atomic::{AtomicU32, Ordering};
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

/// The report's two words: the state, and how many keys were taken.
const REPORT_WORDS: u32 = 2;

struct Child {
    report: SharedPixmap,
    /// How many keys it was given.
    given: AtomicU32,
}

/// The state of a window's program, and its child that gets the keys.
#[derive(Default)]
pub struct Reading {
    state: AtomicU32,
    child: Mutex<Option<Arc<Child>>>,
}

/// In a child: the report, and how it reads now.
static REPORT: OnceLock<(SharedPixmap, i32)> = OnceLock::new();
static HOW: AtomicU32 = AtomicU32::new(How::Keys as u32);

/// The program reads its keyboard as `how` from now on.
pub fn reads(shared: &SharedState, how: How) {
    HOW.store(how as u32, Ordering::Relaxed);
    let s = &shared.kbd_reading.state;
    // One that waits still does: another call takes over.
    if s.load(Ordering::Relaxed) & !WAITS != how as u32 { s.store(how as u32, Ordering::Release); }
}

/// The window's queue was looked at for its own program: a key was there,
/// or none was. Under the queue's lock.
pub fn looked(shared: &SharedState, found: bool) {
    let how = match shared.kbd_reading.state.load(Ordering::Relaxed) & !WAITS { 0 => How::Keys as u32, how => how };
    shared.kbd_reading.state.store(if found { how } else { how | WAITS }, Ordering::Release);
}

/// In a child: it looks for a key and finds none, or took one.
pub fn child_looked(found: bool) {
    let Some((report, _)) = REPORT.get() else { return };
    let mut words = [0; REPORT_WORDS as usize];
    if !report.read_row(0, 0, &mut words) { return; }
    let how = HOW.load(Ordering::Relaxed);
    let words = if found { [how, words[1].wrapping_add(1)] } else { [how | WAITS, words[1]] };
    let _ = report.write_row(0, 0, &words);
}

/// How the program in the window waits for a key, itself or its child, with
/// every key typed so far taken; `None` while it does something else.
pub fn waits(shared: &SharedState) -> Option<How> {
    let queue = shared.kbd_queue.lock_or_recover();
    if !queue.is_empty() { return None; }
    if !super::key_relay::relaying(shared) { return waiting(shared.kbd_reading.state.load(Ordering::Acquire)); }
    let child = shared.kbd_reading.child.lock_or_recover().clone();
    let Some(child) = child else { return Some(How::Keys) };
    let mut words = [0; REPORT_WORDS as usize];
    if !child.report.read_row(0, 0, &mut words) || words == [0, 0] { return Some(How::Keys); }
    (words[1] == child.given.load(Ordering::Acquire)).then(|| waiting(words[0])).flatten()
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
    cmd.env(KBD_REPORT_ENV, fd.to_string());
    // SAFETY: the hook runs in the forked child before `exec` and only
    // calls fcntl (async-signal-safe), on a descriptor `child`, which it
    // owns, keeps open.
    unsafe {
        cmd.pre_exec(move || {
            let _open = &child;
            if libc::fcntl(fd, libc::F_SETFD, 0) != 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
}

/// Give the child that `cmd` starts this process's own report, with its own
/// keys: the descriptor is passed on to every child.
pub fn pass_on(cmd: &mut std::process::Command) {
    if let Some((_, fd)) = REPORT.get() { cmd.env(KBD_REPORT_ENV, fd.to_string()); }
}

/// In a child: take the report the variable names, if it is one.
pub fn from_env() {
    let Some(fd) = std::env::var(KBD_REPORT_ENV).ok().and_then(|v| v.parse::<i32>().ok()).filter(|&fd| fd > libc::STDERR_FILENO) else { return };
    // SAFETY: F_GETFD on a descriptor number; it fails when not open.
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 { return; }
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

    fn key(ch: u8) -> KbdKeyInfo { KbdKeyInfo { ch, scan: 0, state: 0 } }

    #[test]
    fn a_program_waits_once_it_took_every_key() {
        let l = super::super::Loader::new_mock();
        let s = &l.shared;
        let take = || super::super::key_relay::take_key(s, &mut s.kbd_queue.lock_or_recover());
        assert_eq!(waits(s), None, "it has read nothing yet");
        reads(s, How::Line);
        assert_eq!(waits(s), None);
        assert!(take().is_none());
        assert_eq!(waits(s), Some(How::Line));
        s.kbd_queue.lock_or_recover().push_back(key(b'a'));
        assert_eq!(waits(s), None, "a key is there");
        assert!(take().is_some());
        assert_eq!(waits(s), None, "it does something with the key");
        reads(s, How::Hidden);
        assert_eq!(waits(s), None, "it has not looked yet");
        assert!(take().is_none());
        assert_eq!(waits(s), Some(How::Hidden));
        assert!(super::super::key_relay::peek_key(s, &s.kbd_queue.lock_or_recover()).is_none());
        assert_eq!(waits(s), Some(How::Hidden), "a look by KbdPeek says how itself");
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
        let report = {
            let c = s.kbd_reading.child.lock_or_recover();
            let fd = c.as_ref().unwrap().report.fd().unwrap().try_clone_to_owned().unwrap();
            SharedPixmap::open_writable(fd, REPORT_WORDS, 1).unwrap()
        };
        let tells = |state, taken| assert!(report.write_row(0, 0, &[state, taken]));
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
