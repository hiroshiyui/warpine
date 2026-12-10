// SPDX-License-Identifier: GPL-3.0-or-later
//
// A child's keyboard input from its parent's window (ADR-0014 addendum,
// 2026-12-10).
//
// A program in an SDL window (a VIO window, the full-screen window, the
// built-in CMD.EXE's window) reads its keys from the window's queue
// (`SharedState::kbd_queue`); a child it starts and waits for is a host
// process of its own, whose standard input used to be the host's. While
// such a child runs with the console as its handle 0, its standard input is
// a pipe instead, announced by `WARPINE_KBD_RELAY=0`, and the parent moves
// the keys of its window into it, one record a key: `KBDKEYINFO`'s
// character, scan code, status and shift state, which terminal bytes would
// lose. The parent's own keyboard reads wait meanwhile (`take_key`). The
// child's `KbdCharIn`, `KbdStringIn` and console reads take those records
// in place of terminal bytes; the end of the pipe is the end of input.
//
// Warpine's own (unverified): the record, the variable.

use std::io::Write;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::mutex_ext::MutexExt;
use super::{KbdKeyInfo, SharedState};

/// The variable telling a child that its standard input carries key records.
pub const KBD_RELAY_ENV: &str = "WARPINE_KBD_RELAY";
/// Its value: the records come on handle 0.
pub const KBD_RELAY_STDIN: &str = "0";
/// A record's size.
pub const RECORD_SIZE: usize = 8;
/// `fbStatus` of a character key, and of an extended one (as the SDL
/// windows report them, `kbdcalls.rs`).
const STATUS_CHAR: u8 = 0x40;
const STATUS_EXTENDED: u8 = 0x02;
/// How long the relay thread sleeps between looks at its stop flag, at most.
const RELAY_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// The record of key `ki`: `chChar`, `chScan`, `fbStatus`, `bNlsShift` (0),
/// `fsState` (little-endian), two reserved zero bytes.
pub fn encode(ki: &KbdKeyInfo) -> [u8; RECORD_SIZE] {
    let status = if super::kbd_line::is_extended(ki.ch, ki.scan) { STATUS_EXTENDED } else { STATUS_CHAR };
    let [lo, hi] = ki.state.to_le_bytes();
    [ki.ch, ki.scan, status, 0, lo, hi, 0, 0]
}

/// The key of record `rec`.
pub fn decode(rec: &[u8; RECORD_SIZE]) -> super::term_keys::Key {
    super::term_keys::Key { ch: rec[0], scan: rec[1], state: u16::from_le_bytes([rec[4], rec[5]]) }
}

/// The next key of the window's queue for this process's own reads: none
/// while a child gets the window's keys.
pub fn take_key(shared: &SharedState, queue: &mut std::collections::VecDeque<KbdKeyInfo>) -> Option<KbdKeyInfo> {
    if relaying(shared) { None } else { queue.pop_front() }
}

/// The next key of the window's queue without taking it (`KbdPeek`): none
/// while a child gets the window's keys.
pub fn peek_key(shared: &SharedState, queue: &std::collections::VecDeque<KbdKeyInfo>) -> Option<KbdKeyInfo> {
    if relaying(shared) { None } else { queue.front().cloned() }
}

/// Whether a child gets this process's window keys now.
pub fn relaying(shared: &SharedState) -> bool {
    shared.kbd_relays.load(Ordering::Relaxed) > 0
}

/// Whether a child started now with the console as its handle 0 is to get
/// the window's keys: this process reads them from an SDL window.
pub fn wanted(shared: &SharedState) -> bool {
    shared.use_sdl_text.load(Ordering::Relaxed)
}

/// The window's keys going to a child: stops (and the parent's reads take
/// keys again) when dropped, which the parent does once the child ended.
pub struct Relay {
    shared: Arc<SharedState>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.shared.kbd_cond.notify_all();
        if let Some(t) = self.thread.take() { let _ = t.join(); }
        self.shared.kbd_relays.fetch_sub(1, Ordering::Relaxed);
        // The parent's own readers may take keys again.
        self.shared.kbd_cond.notify_all();
    }
}

/// Start moving the window's keys into a new pipe for a child: its read
/// end, to be the child's standard input, and the relay. `None` when the
/// pipe or the thread cannot be made (the child then gets the host's
/// standard input, as before).
pub fn start(shared: &Arc<SharedState>) -> Option<(OwnedFd, Relay)> {
    let mut fds = [0; 2];
    // SAFETY: `pipe2` writes two descriptors into the two-element array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 { return None; }
    // SAFETY: both descriptors were just made and are owned here only.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    // The relay's end does not block (code review 2026-12-11): a child
    // that reads no keys filled the pipe, the relay waited in its write for
    // good, and the parent's wait for the relay after the child's end hung.
    // The child's end, its standard input, still blocks.
    // SAFETY: F_SETFL on a descriptor just made and owned here.
    if unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&write), libc::F_SETFL, libc::O_NONBLOCK) } != 0 { return None; }
    let mut pipe = std::fs::File::from(write);
    let stop = Arc::new(AtomicBool::new(false));
    shared.kbd_relays.fetch_add(1, Ordering::Relaxed);
    let (thread_shared, thread_stop) = (Arc::clone(shared), Arc::clone(&stop));
    let thread = std::thread::Builder::new().name("kbd-relay".into()).spawn(move || {
        loop {
            let keys: Vec<KbdKeyInfo> = {
                let mut queue = thread_shared.kbd_queue.lock_or_recover();
                while queue.is_empty() && !thread_stop.load(Ordering::Relaxed) {
                    queue = match thread_shared.kbd_cond.wait_timeout(queue, RELAY_WAIT) {
                        Ok((q, _)) => q,
                        Err(poisoned) => poisoned.into_inner().0,
                    };
                }
                if thread_stop.load(Ordering::Relaxed) { return; }
                queue.drain(..).collect()
            };
            for ki in &keys {
                // The child closed its input (or ended), or the relay is
                // to stop: stop.
                if !write_record(&mut pipe, &encode(ki), &thread_stop) { return; }
            }
        }
    });
    match thread {
        Ok(t) => Some((read, Relay { shared: Arc::clone(shared), stop, thread: Some(t) })),
        Err(e) => {
            log::warn!("no thread to give a child the window's keys: {e}");
            shared.kbd_relays.fetch_sub(1, Ordering::Relaxed);
            None
        }
    }
}

/// Whether this process was started with key records on its standard
/// input.
/// Write one record (smaller than `PIPE_BUF`: all of it or nothing) to the
/// relay's non-blocking end, waiting for room in slices that look at
/// `stop`; false when the pipe is gone or the relay stops.
fn write_record(pipe: &mut std::fs::File, rec: &[u8; RECORD_SIZE], stop: &AtomicBool) -> bool {
    use std::os::fd::AsRawFd;
    loop {
        match pipe.write(rec) {
            Ok(n) if n == rec.len() => return true,
            Ok(_) => return false,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if stop.load(Ordering::Relaxed) { return false; }
                let mut p = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
                // SAFETY: one valid pollfd for the duration of the call.
                unsafe { libc::poll(&mut p, 1, RELAY_WAIT.as_millis() as i32) };
            }
            Err(_) => return false,
        }
    }
}

pub fn from_env() -> bool {
    std::env::var(KBD_RELAY_ENV).is_ok_and(|v| v == KBD_RELAY_STDIN)
}

/// Child side: the next key record of standard input, waiting at most
/// `wait_ms` for one.
pub fn read_record(wait_ms: i32) -> super::console::KeyInput {
    use super::console::KeyInput;
    let mut poll = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd for the duration of the call.
    let ready = unsafe { libc::poll(&mut poll, 1, wait_ms) };
    if ready <= 0 { return KeyInput::Empty; }
    let mut rec = [0u8; RECORD_SIZE];
    let mut got = 0;
    while got < RECORD_SIZE {
        // SAFETY: reads at most the record's remaining bytes into it.
        let n = unsafe { libc::read(libc::STDIN_FILENO, rec[got..].as_mut_ptr().cast(), RECORD_SIZE - got) };
        match n {
            0 => return KeyInput::End,
            n if n < 0 => {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted { continue; }
                return KeyInput::End;
            }
            n => got += n as usize,
        }
    }
    KeyInput::Key(decode(&rec))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_keep_the_character_scan_code_and_shift_state() {
        let ki = KbdKeyInfo { ch: b'a', scan: 0x1E, state: 0x0102 };
        let rec = encode(&ki);
        assert_eq!(rec, [b'a', 0x1E, STATUS_CHAR, 0, 0x02, 0x01, 0, 0]);
        let key = decode(&rec);
        assert_eq!((key.ch, key.scan, key.state), (b'a', 0x1E, 0x0102));
        assert_eq!(encode(&KbdKeyInfo { ch: 0xE0, scan: 0x48, state: 0 })[2], STATUS_EXTENDED, "↑");
        assert_eq!(encode(&KbdKeyInfo { ch: 0xE0, scan: 0, state: 0 })[2], STATUS_CHAR, "a character byte 0xE0");
    }

    /// While a relay runs the parent's own reads find no key; the keys go
    /// into the pipe as records, in order; the relay ending gives the
    /// window's keys back.
    #[test]
    fn a_relay_takes_the_windows_keys_until_it_ends() {
        use std::io::Read;
        let loader = super::super::Loader::new_mock();
        let shared = Arc::clone(&loader.shared);
        let (read, relay) = start(&shared).expect("relay");
        {
            let mut q = shared.kbd_queue.lock_or_recover();
            q.push_back(KbdKeyInfo { ch: b'x', scan: 0x2D, state: 0 });
            q.push_back(KbdKeyInfo { ch: 0, scan: 0x3B, state: 0 });
            assert_eq!(take_key(&shared, &mut q), None, "the parent waits");
            assert_eq!(peek_key(&shared, &q), None);
        }
        shared.kbd_cond.notify_all();
        let mut pipe = std::fs::File::from(read);
        let mut recs = [0u8; 2 * RECORD_SIZE];
        pipe.read_exact(&mut recs).unwrap();
        assert_eq!(decode(recs[..RECORD_SIZE].try_into().unwrap()).ch, b'x');
        assert_eq!(decode(recs[RECORD_SIZE..].try_into().unwrap()).scan, 0x3B);
        drop(relay);
        let mut rest = Vec::new();
        pipe.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty(), "the pipe ends with the relay");
        let mut q = shared.kbd_queue.lock_or_recover();
        q.push_back(KbdKeyInfo { ch: b'y', scan: 0x15, state: 0 });
        assert_eq!(take_key(&shared, &mut q).map(|k| k.ch), Some(b'y'), "the parent's again");
    }

    /// A child that reads no keys does not hold the relay (code review
    /// 2026-12-11): with its pipe full, the relay still ends when asked,
    /// and the child's end still blocks.
    #[test]
    fn a_relay_ends_with_its_pipe_full() {
        let loader = super::super::Loader::new_mock();
        let shared = Arc::clone(&loader.shared);
        let (read, relay) = start(&shared).expect("relay");
        {
            // More records than a pipe holds (64 KB).
            let mut q = shared.kbd_queue.lock_or_recover();
            for _ in 0..20_000 { q.push_back(KbdKeyInfo { ch: b'k', scan: 0x25, state: 0 }); }
        }
        shared.kbd_cond.notify_all();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let started = std::time::Instant::now();
        drop(relay);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "the relay ended");
        // SAFETY: F_GETFL only reports the flags of a descriptor owned here.
        let flags = unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&read), libc::F_GETFL) };
        assert_eq!(flags & libc::O_NONBLOCK, 0, "the child's end blocks");
    }
}
