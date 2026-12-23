// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop server ending on SIGTERM, SIGINT or SIGHUP (ADR-0052
//! addendum 2026-12-05), even while its main thread is blocked.
//!
//! Seen 2026-12-04: servers whose sessions hung in SDL's X11 video set-up
//! (the screen was locked) ignored SIGTERM, as SDL's own signal handlers
//! only queue a quit event that nothing read. Now:
//!
//! - [`start`] blocks the three signals in the main thread before any other
//!   thread exists (every later thread, SDL's too, inherits the mask) and
//!   starts a thread that waits for them with `sigwaitinfo`;
//! - the first signal sets [`requested`] and calls the wake hook
//!   ([`set_wake`]): the server's loop then tells its clients to end and
//!   leaves as it does when its window is closed;
//! - if the process is still there after `grace`, or on a second signal,
//!   the watcher removes the server's socket (only the one this process
//!   bound, [`own_socket`]) and ends the process with `_exit`, which runs no
//!   exit handlers that could block too.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The signals that end a server.
pub const END_SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

/// A signal asked the server to end.
static REQUESTED: AtomicBool = AtomicBool::new(false);
/// Wakes the server's loop (set once it has one).
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// The socket this process bound: its path, device and inode.
static SOCKET: Mutex<Option<(PathBuf, u64, u64)>> = Mutex::new(None);

/// Whether a signal asked the server to end.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}

/// What wakes the server's loop when a signal arrives.
pub fn set_wake(wake: Box<dyn Fn() + Send + Sync>) {
    let _ = WAKE.set(wake);
}

/// Record the socket file this process bound, so a forced exit removes it
/// and no other server's.
pub fn own_socket(path: &Path) {
    use std::os::unix::fs::MetadataExt;
    if let Ok(m) = std::fs::symlink_metadata(path) {
        *SOCKET.lock().unwrap_or_else(|e| e.into_inner()) = Some((path.to_path_buf(), m.dev(), m.ino()));
    }
}

/// Remove the recorded socket if the file at its path is still that one.
fn remove_own_socket() {
    use std::os::unix::fs::MetadataExt;
    let owned = SOCKET.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some((path, dev, ino)) = owned
        && std::fs::symlink_metadata(&path).is_ok_and(|m| m.dev() == dev && m.ino() == ino) {
        let _ = std::fs::remove_file(&path);
        // Ended on purpose: nothing to recover (ADR-0224).
        if let Some(dir) = path.parent() { super::state::SessionState::remove_from(dir); }
    }
}

/// The signal set of [`END_SIGNALS`].
fn end_set() -> libc::sigset_t {
    // SAFETY: sigemptyset / sigaddset initialise and fill a local set.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in END_SIGNALS { libc::sigaddset(&mut set, s); }
        set
    }
}

/// Wait for one of the end signals, at most `timeout` (`None`: no limit).
/// Returns the signal, or `None` on a timeout.
fn wait_signal(set: &libc::sigset_t, timeout: Option<Duration>) -> Option<libc::c_int> {
    loop {
        // SAFETY: `set` is an initialised signal set; the info and timespec
        // are locals the call fills or reads.
        let got = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            match timeout {
                None => libc::sigwaitinfo(set, &mut info),
                Some(t) => {
                    let ts = libc::timespec {
                        tv_sec: t.as_secs().min(i64::MAX as u64) as libc::time_t,
                        tv_nsec: t.subsec_nanos() as libc::c_long,
                    };
                    libc::sigtimedwait(set, &mut info, &ts)
                }
            }
        };
        if got > 0 { return Some(got); }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => continue,
            _ => return None,
        }
    }
}

/// Block the end signals in this thread (call it before any other thread
/// starts) and start the watcher; `grace` is how long a server has to end
/// by itself after the first signal.
pub fn start(grace: Duration) -> std::io::Result<()> {
    let set = end_set();
    // SAFETY: pthread_sigmask on the calling thread with an initialised set.
    let rc = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) };
    if rc != 0 { return Err(std::io::Error::from_raw_os_error(rc)); }
    std::thread::Builder::new().name("desktop-signals".into()).spawn(move || {
        let Some(first) = wait_signal(&set, None) else { return };
        log::info!("desktop server: signal {first}; telling the clients to end");
        REQUESTED.store(true, Ordering::Relaxed);
        if let Some(wake) = WAKE.get() { wake(); }
        let second = wait_signal(&set, Some(grace));
        log::warn!("desktop server: {}; ending now",
                   if second.is_some() { "a second signal" } else { "still running after the grace period" });
        remove_own_socket();
        // SAFETY: _exit ends the process at once; nothing of it is used after.
        unsafe { libc::_exit(128 + second.unwrap_or(first)) }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The forced exit removes the socket this process bound, and not a
    /// file that has since taken its path (another server's).
    #[test]
    fn a_forced_exit_removes_only_its_own_socket() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("desktop.sock");
        std::fs::write(&path, b"").unwrap();
        own_socket(&path);
        remove_own_socket();
        assert!(!path.exists(), "its own file is removed");
        std::fs::write(&path, b"").unwrap();
        own_socket(&path);
        // Made while the first still exists, so it cannot reuse its inode.
        std::fs::write(dir.path().join("other"), b"").unwrap();
        std::fs::rename(dir.path().join("other"), &path).unwrap();
        remove_own_socket();
        assert!(path.exists(), "another server's file stays");
        *SOCKET.lock().unwrap() = None;
    }

    /// The three signals are in the waited set.
    #[test]
    fn the_end_signals_are_waited_for() {
        let set = end_set();
        for s in END_SIGNALS {
            // SAFETY: sigismember reads an initialised set.
            assert_eq!(unsafe { libc::sigismember(&set, s) }, 1);
        }
        // SAFETY: as above.
        assert_eq!(unsafe { libc::sigismember(&set, libc::SIGKILL) }, 0);
    }
}
