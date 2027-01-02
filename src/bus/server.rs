// SPDX-License-Identifier: GPL-3.0-or-later

//! The bus broker's process (ADR-0166, decision 1): `warpine --bus-server
//! <session dir>`, started on demand by the first client and ending
//! [`IDLE_GRACE`] after the last one left.
//!
//! - **Threads.** One accepts connections; one per client reads its
//!   packets; one per client writes what the broker sends it, from a queue
//!   of at most [`MAX_QUEUED`] packets — a client that lets it fill is
//!   dropped, so one slow reader cannot stall the bus. The main thread owns
//!   the [`Broker`] and handles the events in order, from a queue of at
//!   most [`MAX_EVENTS`]: a reader waits while it is full, so a client
//!   that floods the bus is read no faster than the broker handles it.
//! - **Where:** an abstract socket address with 128 random bits, chosen by
//!   the process that starts the broker and written in the session's
//!   services directory (`bus.address`, ADR-0167 amendment): only processes
//!   outside packages can read it, and a package's Landlock scope keeps its
//!   processes from connecting to an abstract socket outside its domain.
//!   Peers must be of this process's user (`SO_PEERCRED`).
//! - **Links:** `NewLink` from a client makes a socket pair: one end is a
//!   new client with the asking client's policy (`Broker::adopt`), the
//!   other goes back to it as a descriptor, for a process it starts.
//! - **The launcher** (ADR-0167 step 2): the other end of a socket pair
//!   the starter gave this process and the launcher; the broker sends it
//!   `Start` for a held call and hears how it went. Without one (the
//!   fallback), callers outside packages start providers themselves.
//! - **Stopping** takes the bus lock first, as a starting client holds it
//!   while it connects, and stops only if no connection came meanwhile.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use super::broker::{Broker, ClientId, Effects, Namespace};
use super::proto::{ClientMsg, LaunchMsg};
use crate::desktop::transport::{Conn, Listener, own_uid};

/// The file in the services directory that names the bus's address.
pub const ADDRESS_NAME: &str = "bus.address";
/// The lock taken while the broker starts or stops.
pub const LOCK_NAME: &str = "bus.lock";
/// The packets queued for one client at most (ADR-0166: 256).
pub const MAX_QUEUED: usize = 256;
/// How long the broker waits after its last client before it stops.
pub const IDLE_GRACE: Duration = Duration::from_secs(10);
/// The most clients at once.
pub const MAX_CLIENTS: usize = 1024;
/// The bytes queued for one client at most: a program's outside packages,
/// and a package's (Warpine's own; the session's memory is shared).
const MAX_QUEUED_BYTES: usize = 8 << 20;
const MAX_PACKAGE_QUEUED_BYTES: usize = 1 << 20;
/// The pause after a failed accept.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// The events waiting for the broker at most; past it, the readers wait.
pub const MAX_EVENTS: usize = 4096;

/// A packet for a client, with a descriptor to pass (a new link's end).
type Out = (Vec<u8>, Option<std::os::fd::OwnedFd>);

enum Event {
    Connected(ClientId, Arc<Conn>, Outbox),
    /// A message, and the mount namespace whose descriptor came with it
    /// (`Hello`, `RegisterNamespace`; ADR-0169 step 2).
    Message(ClientId, ClientMsg, Option<Namespace>),
    Gone(ClientId),
    /// The launcher answered a start.
    Launched(String, u32),
    /// The launcher's end closed.
    LauncherGone,
}

/// Run the broker in session directory `dir` until it is idle; the
/// process's exit code.
pub fn run(dir: &Path, address: &str, launcher: Option<Conn>) -> i32 {
    let listener = match Listener::bind_abstract(address) {
        Ok(l) => Arc::new(l),
        Err(e) => {
            log::warn!("[bus] cannot listen at the session's address: {e}");
            return 1;
        }
    };
    let (tx, rx) = mpsc::sync_channel(MAX_EVENTS);
    let ids = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let accept = listener.clone();
    let (accept_tx, accept_ids) = (tx.clone(), ids.clone());
    let _ = std::thread::Builder::new().name("bus-accept".into()).spawn(move || accept_loop(&accept, accept_tx, &accept_ids));
    let launcher = launcher.map(Arc::new);
    if let Some(l) = &launcher { spawn_launcher_reader(l.clone(), tx.clone()); }
    serve(dir, rx, tx, &ids, launcher.as_deref());
    listener.shutdown();
    0
}

fn accept_loop(listener: &Listener, tx: SyncSender<Event>, ids: &std::sync::atomic::AtomicU64) {
    let uid = own_uid();
    loop {
        let conn = match listener.accept() {
            Ok(c) => c,
            // Out of descriptors for now, say, or a client that went at once:
            // the session's bus goes on.
            Err(e) if [libc::EMFILE, libc::ENFILE, libc::ENOBUFS, libc::ENOMEM, libc::ECONNABORTED, libc::EINTR].contains(&e.raw_os_error().unwrap_or(0)) => {
                std::thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
            Err(_) => return,
        };
        if conn.peer_uid().ok() != Some(uid) { continue; }
        let id = ids.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let (conn, out) = spawn_client(conn);
        // The broker must know the client before its first message: the
        // reader starts only once `Connected` is queued, as a `Hello` read
        // earlier would reach the broker first and be dropped.
        if tx.send(Event::Connected(id, conn.clone(), out)).is_err() { return; }
        spawn_reader(conn, id, &tx);
    }
}

/// What waits to be written to one client.
struct Outbox {
    queue: SyncSender<Out>,
    /// The bytes waiting, which the writer counts down.
    bytes: Arc<AtomicUsize>,
}

impl Outbox {
    /// Queue `packet`, of which at most `max` bytes may wait; false when
    /// there is no room, or nobody writes any more.
    fn push(&self, packet: Vec<u8>, fd: Option<std::os::fd::OwnedFd>, max: usize) -> bool {
        let len = packet.len();
        if self.bytes.fetch_add(len, Ordering::AcqRel).saturating_add(len) > max || self.queue.try_send((packet, fd)).is_err() {
            self.bytes.fetch_sub(len, Ordering::AcqRel);
            return false;
        }
        true
    }
}

/// A client's writer thread; its connection and its queue. Its reader
/// starts with `spawn_reader` once the broker knows the client.
fn spawn_client(conn: Conn) -> (Arc<Conn>, Outbox) {
    let conn = Arc::new(conn);
    let (out_tx, out_rx) = mpsc::sync_channel::<Out>(MAX_QUEUED);
    let (writer, bytes) = (conn.clone(), Arc::new(AtomicUsize::new(0)));
    let sent = bytes.clone();
    let _ = std::thread::Builder::new().name("bus-write".into()).spawn(move || {
        use std::os::fd::AsFd;
        for (packet, fd) in out_rx {
            if writer.send(&packet, fd.as_ref().map(|f| f.as_fd())).is_err() { writer.shutdown(); return; }
            sent.fetch_sub(packet.len(), Ordering::AcqRel);
        }
    });
    (conn, Outbox { queue: out_tx, bytes })
}

/// A client's reader thread, passing its messages to the broker.
fn spawn_reader(reader: Arc<Conn>, id: ClientId, tx: &SyncSender<Event>) {
    let (reader_tx, failed) = (tx.clone(), (tx.clone(), reader.clone()));
    let started = std::thread::Builder::new().name("bus-read".into()).spawn(move || {
        loop {
            // Only `Hello` and `RegisterNamespace` carry a descriptor: a
            // mount namespace's (ADR-0169 step 2).
            let msg = match reader.recv() {
                Ok(Some((packet, fd))) => ClientMsg::decode(&packet).ok().and_then(|m| match (&m, fd) {
                    (_, None) => Some((m, None)),
                    (ClientMsg::Hello { .. } | ClientMsg::RegisterNamespace { .. }, Some(fd)) => {
                        let ns = namespace_of_fd(&fd);
                        Some((m, ns))
                    }
                    _ => None,
                }),
                _ => None,
            };
            match msg {
                Some((m, ns)) => if reader_tx.send(Event::Message(id, m, ns)).is_err() { return; },
                None => { let _ = reader_tx.send(Event::Gone(id)); return; }
            }
        }
    });
    // No thread to be had: the client cannot be served, and finds out.
    if let Err(e) = started {
        log::warn!("[bus] nothing reads client {id}: {e}");
        failed.1.shutdown();
        let _ = failed.0.try_send(Event::Gone(id));
    }
}

/// Read the launcher's answers; anything else ends the pair.
fn spawn_launcher_reader(conn: Arc<Conn>, tx: SyncSender<Event>) {
    let _ = std::thread::Builder::new().name("bus-launcher".into()).spawn(move || {
        loop {
            let msg = match conn.recv() {
                Ok(Some((packet, None))) => LaunchMsg::decode(&packet).ok(),
                _ => None,
            };
            let event = match msg {
                Some(LaunchMsg::Result { name, code }) => Event::Launched(name, code),
                _ => { conn.shutdown(); let _ = tx.send(Event::LauncherGone); return; }
            };
            if tx.send(event).is_err() { return; }
        }
    });
}

struct Peer {
    conn: Arc<Conn>,
    out: Outbox,
}

/// `NS_GET_NSTYPE` (`_IO(0xb7, 0x3)`): a namespace descriptor's kind.
const NS_GET_NSTYPE: libc::c_ulong = 0xb703;
/// `NS_GET_MNTNS_ID` (`_IOR(0xb7, 0x5, __u64)`, `<linux/nsfs.h>`): a mount
/// namespace's number, which no other ever has.
const NS_GET_MNTNS_ID: libc::c_ulong = 0x8008_b705;
/// The device in the [`Namespace`] of one known by that number: no file
/// system's.
const BY_NUMBER: u64 = 0;

/// Whether the host gave `namespace` a number of its own; else the inode
/// names it, which a later namespace may get again.
pub fn is_numbered(namespace: Namespace) -> bool { namespace.0 == BY_NUMBER }

/// The mount namespace a descriptor names (ADR-0169 step 2): its number
/// (Linux 6.11), else its device and inode, when it is a mount namespace's (`NS_GET_NSTYPE`). A client
/// sends its own (`/proc/self/ns/mnt`); a process can send only one it
/// may open, which Landlock limits to its own domain's processes, so a
/// package's cannot show the broker's namespace.
pub fn namespace_of_fd(fd: &std::os::fd::OwnedFd) -> Option<Namespace> {
    use std::os::fd::AsRawFd;
    // SAFETY: an ioctl without argument on an open descriptor; one that
    // writes a u64 into `number`; fstat writes one stat into `st`.
    unsafe {
        if libc::ioctl(fd.as_raw_fd(), NS_GET_NSTYPE as _) != libc::CLONE_NEWNS { return None; }
        let mut number = 0u64;
        if libc::ioctl(fd.as_raw_fd(), NS_GET_MNTNS_ID as _, &raw mut number) == 0 { return Some((BY_NUMBER, number)); }
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstat(fd.as_raw_fd(), &mut st) != 0 { return None; }
        Some((st.st_dev, st.st_ino))
    }
}

/// The mount namespace of process `pid`, by a descriptor of it.
pub fn namespace_of(pid: u32) -> Option<Namespace> {
    let file = std::fs::File::open(format!("/proc/{pid}/ns/mnt")).ok()?;
    namespace_of_fd(&file.into())
}

/// A number no earlier broker of the session started from: the keys std
/// draws from the host's random source for its hash tables.
fn random_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::hash::RandomState::new().build_hasher().finish()
}

fn serve(dir: &Path, rx: Receiver<Event>, tx: SyncSender<Event>, ids: &std::sync::atomic::AtomicU64, launcher: Option<&Conn>) {
    let mut broker = if launcher.is_some() { Broker::with_launcher() } else { Broker::new() };
    broker.number_from(random_seed());
    if let Some(own) = namespace_of(std::process::id()) { broker.set_own_namespace(own); }
    let mut peers: HashMap<ClientId, Peer> = HashMap::new();
    let mut idle_since = Some(Instant::now());
    let home = Home::open(dir);
    loop {
        let event = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut fx = Effects::default();
        match event {
            Some(Event::Connected(id, conn, out)) => {
                if peers.len() >= MAX_CLIENTS { conn.shutdown(); continue; }
                broker.connect(id);
                peers.insert(id, Peer { conn, out });
            }
            // A link for a process the client starts (ADR-0167 amendment).
            Some(Event::Message(id, ClientMsg::NewLink { serial }, _)) => {
                let link = (peers.len() < MAX_CLIENTS).then(Conn::pair).and_then(Result::ok);
                let code = match link {
                    Some((ours, theirs)) => {
                        let new = ids.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        let code = broker.adopt(new, id);
                        if code == super::proto::DONE_OK {
                            let (conn, out) = spawn_client(ours);
                            peers.insert(new, Peer { conn: conn.clone(), out });
                            spawn_reader(conn, new, &tx);
                            if let Some(p) = peers.get(&id) {
                                p.out.push(super::proto::ServerMsg::Done { serial, code: super::proto::DONE_OK }.encode(),
                                           Some(theirs.into_fd()), MAX_QUEUED_BYTES);
                            }
                            None
                        } else { Some(code) }
                    }
                    None => Some(super::proto::DONE_FULL),
                };
                if let Some(code) = code {
                    fx.send.push((id, super::proto::ServerMsg::Done { serial, code }));
                }
            }
            // A package's anchor registers its process's namespace, by a
            // descriptor of it (ADR-0169 step 2).
            Some(Event::Message(id, ClientMsg::RegisterNamespace { serial }, ns)) => {
                let code = ns.map_or(super::proto::DONE_INVALID, |ns| broker.register(id, ns));
                fx.send.push((id, super::proto::ServerMsg::Done { serial, code }));
            }
            Some(Event::Message(id, m, ns)) => {
                if matches!(m, ClientMsg::Hello { .. }) { broker.set_namespace(id, ns); }
                fx = broker.handle(id, m);
            }
            Some(Event::Gone(id)) => {
                peers.remove(&id);
                fx = broker.gone(id);
            }
            Some(Event::Launched(name, code)) => fx = broker.launched(&name, code),
            Some(Event::LauncherGone) => fx = broker.launcher_lost(),
            None => {}
        }
        let expired = broker.expire(Instant::now());
        fx.send.extend(expired.send);
        // Ask the launcher for the providers of the calls held now.
        for name in std::mem::take(&mut fx.start) {
            let sent = launcher.is_some_and(|l| l.send(&LaunchMsg::Start { name: name.clone() }.encode(), None).is_ok());
            if !sent { let more = broker.launched(&name, super::proto::LAUNCH_FAILED); fx.send.extend(more.send); }
        }
        deliver(&mut broker, &mut peers, fx);
        if peers.is_empty() {
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= IDLE_GRACE && stop(dir, home.as_ref(), &rx) { return; }
        } else {
            idle_since = None;
        }
    }
}

/// Send what the broker wants sent; drop the clients it names, and those
/// whose queue is full.
fn deliver(broker: &mut Broker, peers: &mut HashMap<ClientId, Peer>, mut fx: Effects) {
    loop {
        let mut dropped = std::mem::take(&mut fx.drop);
        for (id, m) in fx.send.drain(..) {
            let Some(p) = peers.get(&id) else { continue };
            let max = if broker.is_package(id) { MAX_PACKAGE_QUEUED_BYTES } else { MAX_QUEUED_BYTES };
            if !p.out.push(m.encode(), None, max) { dropped.push(id); }
        }
        if dropped.is_empty() { return; }
        let mut more = Effects::default();
        for id in dropped {
            if let Some(p) = peers.remove(&id) {
                p.conn.shutdown();
                let gone = broker.gone(id);
                more.send.extend(gone.send);
            }
        }
        fx = more;
    }
}

/// The session directory a broker started in, held open so that no other
/// directory gets its inode number.
struct Home(std::fs::File);

impl Home {
    fn open(dir: &Path) -> Option<Home> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW).open(dir).ok().map(Home)
    }

    /// Whether `dir` is this directory still, not removed or made anew.
    fn is(&self, dir: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let (Ok(own), Ok(there)) = (self.0.metadata(), std::fs::symlink_metadata(dir)) else { return false };
        (own.dev(), own.ino()) == (there.dev(), there.ino())
    }
}

/// Stop if no client is connecting: under the bus lock (a client
/// connecting holds it), with no event waiting, remove the socket.
fn stop(dir: &Path, home: Option<&Home>, rx: &Receiver<Event>) -> bool {
    // A session directory removed (a test's, a private session's) can take
    // no client again: stop at once. So can one made anew at its path,
    // which is another broker's: Landlock lets this one take no lock there,
    // and it waited for that for ever.
    let ours = || home.is_some_and(|h| h.is(dir));
    if !ours() { return true; }
    let Ok(_lock) = super::client::BusLock::take(dir) else { return false };
    if !ours() { return true; }
    if let Ok(Event::Connected(_, conn, _)) = rx.try_recv() {
        // A client came after all: refuse it rather than lose it; it
        // starts a new broker.
        conn.shutdown();
        return false;
    }
    let _ = std::fs::remove_file(dir.join(ADDRESS_NAME));
    let _ = std::fs::remove_file(dir.join(LOCK_NAME));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mount_namespace_is_read_from_its_descriptor() {
        let me = std::process::id();
        let own = namespace_of(me).expect("this process's namespace");
        assert_eq!(namespace_of(u32::MAX), None);
        // A descriptor of something else is no mount namespace.
        let file: std::os::fd::OwnedFd = std::fs::File::open("/proc/self/ns/net").unwrap().into();
        assert_eq!(namespace_of_fd(&file), None);
        let file: std::os::fd::OwnedFd = std::fs::File::open("/proc/self/ns/mnt").unwrap().into();
        assert_eq!(namespace_of_fd(&file), Some(own));
    }

    /// A broker whose directory was removed, or removed and made again,
    /// ends, and leaves the new directory's broker alone.
    #[test]
    fn a_broker_ends_with_its_own_directory() {
        let parent = tempfile::tempdir().unwrap();
        let dir = parent.path().join("services");
        std::fs::create_dir(&dir).unwrap();
        let home = Home::open(&dir);
        let (_tx, rx) = mpsc::sync_channel(1);
        std::fs::remove_dir(&dir).unwrap();
        assert!(stop(&dir, home.as_ref(), &rx), "removed");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(ADDRESS_NAME), "another").unwrap();
        assert!(stop(&dir, home.as_ref(), &rx), "made anew");
        assert!(dir.join(ADDRESS_NAME).exists() && !dir.join(LOCK_NAME).exists(), "nothing touched there");
        // Its own directory: it stops and takes its address away.
        assert!(stop(&dir, Home::open(&dir).as_ref(), &rx) && !dir.join(ADDRESS_NAME).exists());
    }

    /// A client's first message reaches the broker after the client: a
    /// `Hello` sent at once never comes before `Connected` (it was dropped
    /// when its reader won the race, and the client waited for nothing).
    /// The old order failed only when the accept thread was preempted
    /// between the two (a loaded CI runner), so this rarely catches a
    /// regression on an idle machine.
    #[test]
    fn what_waits_for_a_client_is_bounded_in_bytes() {
        let (queue, waiting) = mpsc::sync_channel(8);
        let out = Outbox { queue, bytes: Arc::default() };
        assert!(out.push(vec![0; 60], None, 100));
        assert!(!out.push(vec![0; 60], None, 100), "no room");
        assert!(out.push(vec![0; 40], None, 100), "the refused one does not count");
        assert_eq!(waiting.try_iter().count(), 2);
        drop(waiting);
        assert!(!out.push(vec![], None, 100), "nobody writes");
    }

    #[test]
    fn a_client_is_known_before_its_first_message() {
        let name = format!("warpine-bus-test-{}-{:?}", std::process::id(), std::time::Instant::now());
        let listener = Arc::new(Listener::bind_abstract(&name).unwrap());
        let (tx, rx) = mpsc::sync_channel(MAX_EVENTS);
        let l2 = listener.clone();
        std::thread::spawn(move || accept_loop(&l2, tx, &std::sync::atomic::AtomicU64::new(0)));
        let hello = ClientMsg::Hello { version: super::super::proto::PROTOCOL_VERSION, policy: None }.encode();
        let mut clients = Vec::new();
        for _ in 0..32 {
            let c = Conn::connect_abstract(&name).unwrap();
            c.send(&hello, None).unwrap();
            clients.push(c);
        }
        let mut known = std::collections::HashSet::new();
        for _ in 0..64 {
            match rx.recv_timeout(Duration::from_secs(10)).expect("an event") {
                Event::Connected(id, ..) => { known.insert(id); }
                Event::Message(id, ClientMsg::Hello { .. }, _) => assert!(known.contains(&id), "a Hello before its client"),
                _ => panic!("an unexpected event"),
            }
        }
        listener.shutdown();
    }
}
