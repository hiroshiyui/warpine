// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The login session's shared segments handed to independent programs
//! (ADR-0049 / ADR-0050 addenda 2026-12-11).
//!
//! A Warpine child inherits the session's shared-memory arena and its
//! shared semaphores as descriptors (`WARPINE_ARENA_FD`, `WARPINE_SEM_FD`).
//! A program started on its own, outside any Warpine process tree, joins the
//! login's thread directory (`warpine-threads-<uid>`) and gets them here,
//! from a process that holds them:
//!
//! - **The server.** One process of the login holds an exclusive `flock` on
//!   `segments.lock` in the thread directory's services directory
//!   (`warpine-threads-<uid>-services`) and listens on `segments.sock`
//!   there. It sends each peer of its own user the two descriptors, as two
//!   packets (`TAG_ARENA`, `TAG_SEMS`) of a `SOCK_SEQPACKET` connection.
//! - **Taking over.** Every other process holding the segments waits for
//!   the lock in a thread of its own; when the server ends, the kernel
//!   drops its lock and one of them serves.
//! - **A new process** connects first. When nobody answers it tries the
//!   lock: held, a server is starting, so it waits; free, it serves itself,
//!   with new segments, unless other processes of the login live, in which
//!   case one of them may be about to take over, so it gives them
//!   `TAKE_OVER_GRACE` first.
//! - **What is checked.** The peer's uid both ways (`SO_PEERCRED`); what
//!   arrives goes through the checks an inherited descriptor does
//!   (`Arena::from_fd`, `SharedSems::from_fd`: sealed memfds of their size,
//!   the semaphores' magic and version), and the arena's table is told
//!   apart by the memfd's device and inode, as before. A hostile process of
//!   the same user can only hand over other valid segments, which it could
//!   already do by starting the program itself.
//! - **Packages** receive but never serve: their processes are confined and
//!   their network filter may refuse `listen`.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::desktop::transport::{own_uid, Conn, Listener};

use super::mutex_ext::MutexExt;

/// The lock its server holds, in the services directory.
pub const LOCK_NAME: &str = "segments.lock";
/// The socket it listens on there.
pub const SOCKET_NAME: &str = "segments.sock";
/// The packet carrying the arena's descriptor: magic, version, kind.
const TAG_ARENA: &[u8] = b"WSEG\x01A";
/// The packet carrying the semaphores' descriptor.
const TAG_SEMS: &[u8] = b"WSEG\x01S";
/// How long a new process looks for the segments before making its own.
const OBTAIN_DEADLINE: Duration = Duration::from_secs(2);
/// How long it leaves to a live member that may be taking over.
const TAKE_OVER_GRACE: Duration = Duration::from_millis(500);
/// How often it looks again.
const POLL: Duration = Duration::from_millis(5);
/// How long it waits for a server's packets.
const RECV_TIMEOUT: Duration = Duration::from_secs(2);

/// What a process without inherited segments does.
#[derive(Debug)]
pub enum Obtained {
    /// Another process of the login handed them over.
    Received { arena: OwnedFd, sems: OwnedFd },
    /// Nobody serves: this process makes them and serves, holding `lock`.
    Serve(File),
    /// Nobody answered and this process may not, or cannot, serve: it
    /// makes segments of its own and does not serve them.
    Alone,
}

/// Get the segments from the server in `services` or become it.
/// `may_serve`: false for a package's process. `others_live`: whether
/// another process of the login lives (one that may be taking over).
pub fn obtain(services: &Path, may_serve: bool, others_live: &dyn Fn() -> bool) -> Obtained {
    let started = Instant::now();
    let lock = if may_serve { open_lock(services).ok() } else { None };
    loop {
        match fetch(services) {
            Ok((arena, sems)) => return Obtained::Received { arena, sems },
            Err(e) => log::debug!("segments: none handed over yet: {e}"),
        }
        let Some(lock) = &lock else { return Obtained::Alone };
        if lock.try_lock().is_ok() {
            // Nobody serves. Give a member that may be taking over its
            // chance first (releasing the lock wakes it).
            if started.elapsed() >= TAKE_OVER_GRACE || !others_live() {
                // Still nobody: a server may have bound between the fetch
                // and the lock, and released it since.
                if let Ok((arena, sems)) = fetch(services) {
                    let _ = lock.unlock();
                    return Obtained::Received { arena, sems };
                }
                return match lock.try_clone() {
                    Ok(f) => Obtained::Serve(f),
                    Err(_) => Obtained::Alone,
                };
            }
            let _ = lock.unlock();
        }
        if started.elapsed() >= OBTAIN_DEADLINE {
            log::warn!("segments: nobody in {} handed them over; this program's are its own", services.display());
            return Obtained::Alone;
        }
        std::thread::sleep(POLL);
    }
}

/// The lock file, made when missing (mode 0600, no link followed).
fn open_lock(services: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).create(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(services.join(LOCK_NAME))
}

/// Connect to the server in `services` and receive the two descriptors.
pub fn fetch(services: &Path) -> std::io::Result<(OwnedFd, OwnedFd)> {
    let conn = Conn::connect_named(services, SOCKET_NAME)?;
    if conn.peer_uid()? != own_uid() {
        return Err(std::io::Error::other("the segments' server is another user's"));
    }
    conn.set_recv_timeout(Some(RECV_TIMEOUT))?;
    let take = |tag: &[u8]| -> std::io::Result<OwnedFd> {
        match conn.recv()? {
            Some((bytes, Some(fd))) if bytes == tag => Ok(fd),
            _ => Err(std::io::Error::other("the segments' server sent something else")),
        }
    };
    let arena = take(TAG_ARENA)?;
    let sems = take(TAG_SEMS)?;
    Ok((arena, sems))
}

/// This process stopped serving (it ends), and its waiting thread must
/// not start.
static STOPPED: AtomicBool = AtomicBool::new(false);
/// The listener of a serving thread, so that `stop_serving` can wake it.
static LISTENER: Mutex<Option<Arc<Listener>>> = Mutex::new(None);

/// Serve the segments `arena` and `sems` from `services` on a thread of
/// their own: at once with `lock` held (`Obtained::Serve`), or once this
/// process takes the lock over (`None`: it holds the segments already).
pub fn serve(services: PathBuf, lock: Option<File>, arena: OwnedFd, sems: OwnedFd) {
    let started = std::thread::Builder::new().name("segment-share".into()).spawn(move || {
        let lock = match lock {
            Some(l) => l,
            None => {
                let Ok(l) = open_lock(&services) else { return };
                // Blocks until the server ends.
                if l.lock().is_err() { return; }
                l
            }
        };
        if STOPPED.load(Ordering::SeqCst) { return; }
        let listener = match Listener::bind_named(&services, SOCKET_NAME) {
            Ok(l) => Arc::new(l),
            Err(e) => { log::warn!("segments: cannot serve them: {e}"); return; }
        };
        *LISTENER.lock_or_recover() = Some(Arc::clone(&listener));
        if STOPPED.load(Ordering::SeqCst) { return; }
        log::debug!("segments: serving them in {}", services.display());
        while let Ok(conn) = listener.accept() {
            if STOPPED.load(Ordering::SeqCst) { break; }
            if conn.peer_uid().ok() != Some(own_uid()) { continue; }
            let sent = conn.send(TAG_ARENA, Some(arena.as_fd()))
                .and_then(|()| conn.send(TAG_SEMS, Some(sems.as_fd())));
            if let Err(e) = sent { log::debug!("segments: a peer did not take them: {e}"); }
        }
        drop(lock);
    });
    if let Err(e) = started { log::warn!("segments: no thread to serve them: {e}"); }
}

/// The session ends (its last member leaves, under the thread directory's
/// lock): the files in `services` go, and the directory once empty. No
/// process holds the segments any more, so no waiter is left on the lock.
pub fn remove_files(services: &Path) {
    for name in [LOCK_NAME, SOCKET_NAME] {
        let _ = std::fs::remove_file(services.join(name));
    }
    let _ = std::fs::remove_dir(services);
}

/// This process ends: it serves no more, so another holder takes over.
pub fn stop_serving() {
    STOPPED.store(true, Ordering::SeqCst);
    if let Some(l) = LISTENER.lock_or_recover().take() { l.shutdown(); }
}

impl super::SharedState {
    /// Attach the session's arena and semaphores: inherited from a Warpine
    /// parent, handed over by another process of the login, or new. In the
    /// login's session a process outside packages then serves them, at
    /// once or when the server ends.
    pub fn attach_session_segments(&self) {
        let services = {
            let slots = self.thread_slots.lock_or_recover();
            slots.session().filter(|s| s.dir().is_login_session())
                .and_then(|s| super::npipe::ensure_services_dir(s.dir_path()).ok())
        };
        let Some(services) = services else {
            // A private session's processes all inherit them.
            self.attach_shared_arena(None);
            self.attach_shared_sems(None);
            return;
        };
        let may_serve = super::inherit::confining_package().is_none();
        let inherited = std::env::var_os(super::shared_arena::ARENA_FD_ENV).is_some()
            || std::env::var_os(super::shared_sem::SEM_FD_ENV).is_some();
        let obtained = if inherited {
            Obtained::Alone
        } else {
            let others = || self.thread_slots.lock_or_recover().session().is_some_and(|s| s.has_other_members());
            obtain(&services, may_serve, &others)
        };
        let lock = match obtained {
            Obtained::Received { arena, sems } => {
                self.attach_shared_arena(Some(arena));
                self.attach_shared_sems(Some(sems));
                None
            }
            Obtained::Serve(lock) => {
                self.attach_shared_arena(None);
                self.attach_shared_sems(None);
                Some(lock)
            }
            Obtained::Alone => {
                self.attach_shared_arena(None);
                self.attach_shared_sems(None);
                // Made here (not inherited): no other process has them.
                if !inherited { return; }
                None
            }
        };
        if !may_serve { return; }
        let (Some(arena), Some(sems)) = (self.arena.get(), self.shared_sems.get()) else { return };
        let (Ok(arena), Ok(sems)) = (arena.fd().try_clone_to_owned(), sems.fd().try_clone_to_owned()) else { return };
        serve(services, lock, arena, sems);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    fn memfd() -> OwnedFd {
        OwnedFd::from(tempfile::tempfile().unwrap())
    }

    fn same_file(a: &OwnedFd, b: &OwnedFd) -> bool {
        use std::os::unix::fs::MetadataExt;
        let m = |f: &OwnedFd| File::from(f.try_clone().unwrap()).metadata().unwrap();
        let (x, y) = (m(a), m(b));
        x.dev() == y.dev() && x.ino() == y.ino()
    }

    /// A new process with nobody serving and nobody else alive serves;
    /// the next one receives the server's descriptors; a package's process
    /// with nobody to ask makes its own.
    #[test]
    fn the_first_process_serves_and_the_next_receives() {
        let dir = tempfile::tempdir().unwrap();
        let services = dir.path().to_path_buf();
        assert!(matches!(obtain(&services, false, &|| false), Obtained::Alone));
        let Obtained::Serve(lock) = obtain(&services, true, &|| false) else { panic!("nobody serves") };
        let (arena, sems) = (memfd(), memfd());
        serve(services.clone(), Some(lock), arena.try_clone().unwrap(), sems.try_clone().unwrap());
        let started = Instant::now();
        let got = loop {
            if let Obtained::Received { arena: a, sems: s } = obtain(&services, true, &|| true) { break (a, s); }
            assert!(started.elapsed() < Duration::from_secs(10), "the server never answered");
        };
        assert!(same_file(&got.0, &arena) && same_file(&got.1, &sems));
        assert_ne!(got.0.as_raw_fd(), arena.as_raw_fd(), "a descriptor of its own");
        // A package's process receives too.
        assert!(matches!(obtain(&services, false, &|| true), Obtained::Received { .. }));
    }

    /// Something else on the socket is refused.
    #[test]
    fn a_server_sending_other_packets_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let listener = Listener::bind_named(dir.path(), SOCKET_NAME).unwrap();
        let t = std::thread::spawn(move || {
            let c = listener.accept().unwrap();
            // The client may refuse the first packet and close before the
            // second goes (a broken pipe then): either way it is refused.
            let _ = c.send(b"WSEG\x01S", Some(memfd().as_fd()));
            let _ = c.send(TAG_ARENA, Some(memfd().as_fd()));
            std::thread::sleep(Duration::from_millis(100));
        });
        assert!(fetch(dir.path()).is_err(), "packets out of order");
        t.join().unwrap();
    }
}
