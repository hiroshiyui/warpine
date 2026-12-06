// SPDX-License-Identifier: GPL-3.0-or-later

//! A Warpine process's connection to the session's bus (ADR-0166): open
//! it, starting the broker when none listens; requests that wait for
//! `Done`, calls that wait for their reply, and an inbox of the calls and
//! signals delivered to this process.
//!
//! - **One link per process**, opened by the first `WrpBusOpen` (or by
//!   Warpine itself), with the package's policy in its `Hello` when the
//!   process is a package's (sent by this host code before the guest runs
//!   a call: the guest cannot change it).
//! - **The inbox** keeps at most [`MAX_INBOX`] messages; past that the
//!   newest is dropped (a call so dropped times out at its caller).
//! - A hook runs when a message arrives ([`BusLink::set_notify`]): a PM
//!   program has `WM_WRPBUS` posted to its window.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::proto::{self, ClientMsg, Delivery, Kind, Policy, ServerMsg};
use super::server::{LOCK_NAME, SOCKET_NAME};
use crate::desktop::transport::Conn;
use crate::loader::MutexExt;

/// The switch that runs the broker.
pub const SERVER_SWITCH: &str = "--bus-server";
/// The most delivered messages waiting to be read.
pub const MAX_INBOX: usize = 256;
/// How long a new broker may take to listen.
const START_TIMEOUT: Duration = Duration::from_secs(10);
const START_POLL: Duration = Duration::from_millis(10);
/// How long a request waits for its `Done`.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a wait looks at its `stop` (a killed thread, the process
/// ending).
const STOP_POLL: Duration = Duration::from_millis(100);

/// A wait's way out: true when the waiting thread must stop.
pub type Stop<'a> = &'a dyn Fn() -> bool;

/// Never stop.
pub fn never() -> bool { false }

/// The bus lock: an exclusive `flock` on `bus.lock`, held while a client
/// connects (starting the broker if need be) and while the broker stops.
pub struct BusLock {
    _file: std::fs::File,
}

impl BusLock {
    pub fn take(dir: &Path) -> std::io::Result<BusLock> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let path = dir.join(LOCK_NAME);
        for _ in 0..100 {
            let file = std::fs::OpenOptions::new().read(true).write(true).create(true)
                .mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path)?;
            file.lock()?;
            let held = file.metadata()?;
            if std::fs::symlink_metadata(&path).is_ok_and(|p| p.ino() == held.ino() && p.dev() == held.dev()) {
                return Ok(BusLock { _file: file });
            }
        }
        Err(std::io::Error::other("bus lock keeps disappearing"))
    }
}

/// What a method call names: the destination, the object, the
/// interface and the member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub destination: String,
    pub path: String,
    pub interface: String,
    pub member: String,
}

impl Target {
    pub fn new(destination: &str, path: &str, interface: &str, member: &str) -> Target {
        Target { destination: destination.into(), path: path.into(), interface: interface.into(), member: member.into() }
    }
}

/// What a request or call came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The broker's code (`proto::DONE_*`): a request's result, or a call
    /// the broker could not send.
    Done(u32),
    /// A call's reply or error.
    Answer(Delivery),
    /// No answer in time.
    TimedOut,
    /// The bus is gone.
    Lost,
    /// The waiting thread was told to stop.
    Stopped,
}

#[derive(Default)]
struct Inner {
    inbox: VecDeque<Delivery>,
    /// Answers by serial: `Done` codes and replies.
    answers: HashMap<u32, Outcome>,
    /// The serials waited for (answers to others are dropped).
    waiting: std::collections::HashSet<u32>,
}

type Notify = Box<dyn Fn() + Send + Sync>;

/// The link to the session's bus.
pub struct BusLink {
    conn: Arc<Conn>,
    /// This client's unique name.
    pub unique: String,
    state: Arc<(Mutex<Inner>, Condvar)>,
    lost: Arc<AtomicBool>,
    next_serial: AtomicU32,
    notify: Arc<Mutex<Option<Notify>>>,
}

impl BusLink {
    /// Connect to the bus of session directory `dir`, starting the broker
    /// if none listens; `policy` is the package's, if this process is one.
    pub fn open(dir: &Path, policy: Option<Policy>) -> std::io::Result<Arc<BusLink>> {
        // A running broker is joined without the lock: a package's process
        // may not open it (the services directory is out of its Landlock
        // rules, ADR-0167 amendment). A broker stopping meanwhile fails the
        // handshake, and the lock's way is taken then.
        if let Ok(conn) = Conn::connect_named(dir, SOCKET_NAME)
            && let Ok(link) = Self::handshake(conn, policy.clone()) {
            return Ok(link);
        }
        let _lock = BusLock::take(dir)?;
        let conn = match Conn::connect_named(dir, SOCKET_NAME) {
            Ok(c) => c,
            Err(_) => {
                start_broker(dir)?;
                let deadline = Instant::now() + START_TIMEOUT;
                loop {
                    match Conn::connect_named(dir, SOCKET_NAME) {
                        Ok(c) => break c,
                        Err(e) if Instant::now() >= deadline => return Err(e),
                        Err(_) => std::thread::sleep(START_POLL),
                    }
                }
            }
        };
        Self::handshake(conn, policy)
    }

    /// Connect to the bus of session directory `dir` only if its broker
    /// runs, never starting one: for Warpine's own services in processes
    /// that may not start programs (the desktop server's `Settings`,
    /// ADR-0166 step 4), whose signals nobody hears without a broker.
    pub fn join(dir: &Path) -> std::io::Result<Arc<BusLink>> {
        Self::handshake(Conn::connect_named(dir, SOCKET_NAME)?, None)
    }

    /// Say hello on `conn` and start reading.
    pub fn handshake(conn: Conn, policy: Option<Policy>) -> std::io::Result<Arc<BusLink>> {
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
        conn.send(&ClientMsg::Hello { version: proto::PROTOCOL_VERSION, policy }.encode(), None)?;
        conn.set_recv_timeout(Some(START_TIMEOUT))?;
        let (packet, _) = conn.recv()?.ok_or_else(|| bad("the bus closed the connection"))?;
        let ServerMsg::Welcome { unique, .. } = ServerMsg::decode(&packet).map_err(|e| bad(&e.to_string()))?
            else { return Err(bad("no Welcome from the bus")) };
        conn.set_recv_timeout(None)?;
        let link = Arc::new(BusLink {
            conn: Arc::new(conn), unique, state: Arc::default(), lost: Arc::default(),
            next_serial: AtomicU32::new(1), notify: Arc::default(),
        });
        let (conn, state, lost, notify) = (link.conn.clone(), link.state.clone(), link.lost.clone(), link.notify.clone());
        std::thread::Builder::new().name("bus-link".into()).spawn(move || {
            loop {
                let msg = match conn.recv() {
                    Ok(Some((packet, None))) => ServerMsg::decode(&packet).ok(),
                    _ => None,
                };
                let Some(msg) = msg else { break };
                let (lock, cond) = &*state;
                let mut inner = lock.lock_or_recover();
                let arrived = match msg {
                    ServerMsg::Done { serial, code } => {
                        if inner.waiting.contains(&serial) { inner.answers.insert(serial, Outcome::Done(code)); }
                        false
                    }
                    ServerMsg::Deliver(d) if matches!(d.kind, Kind::Reply | Kind::Error) => {
                        if inner.waiting.contains(&d.serial) { inner.answers.insert(d.serial, Outcome::Answer(d)); }
                        false
                    }
                    ServerMsg::Deliver(d) => {
                        if inner.inbox.len() < MAX_INBOX { inner.inbox.push_back(d); true } else { false }
                    }
                    ServerMsg::Welcome { .. } => false,
                };
                drop(inner);
                cond.notify_all();
                if arrived && let Some(f) = notify.lock_or_recover().as_ref() { f(); }
            }
            lost.store(true, Ordering::Release);
            state.1.notify_all();
            if let Some(f) = notify.lock_or_recover().as_ref() { f(); }
        })?;
        Ok(link)
    }

    /// Whether the bus is gone.
    pub fn lost(&self) -> bool { self.lost.load(Ordering::Acquire) }

    /// Run `f` whenever a call or signal arrives (and when the bus is lost).
    pub fn set_notify(&self, f: Option<Notify>) {
        *self.notify.lock_or_recover() = f;
    }

    fn serial(&self) -> u32 {
        self.next_serial.fetch_add(1, Ordering::Relaxed).max(1)
    }

    /// Send `msg` built with a new serial and wait up to `timeout` for its
    /// outcome.
    fn exchange(&self, make: impl FnOnce(u32) -> ClientMsg, timeout: Duration, stop: Stop) -> Outcome {
        let serial = self.serial();
        let (lock, cond) = &*self.state;
        lock.lock_or_recover().waiting.insert(serial);
        if self.lost() || self.conn.send(&make(serial).encode(), None).is_err() {
            lock.lock_or_recover().waiting.remove(&serial);
            return Outcome::Lost;
        }
        let deadline = Instant::now() + timeout;
        let mut inner = lock.lock_or_recover();
        loop {
            if let Some(o) = inner.answers.remove(&serial) {
                inner.waiting.remove(&serial);
                return o;
            }
            let now = Instant::now();
            if self.lost() || now >= deadline || stop() {
                inner.waiting.remove(&serial);
                return if self.lost() { Outcome::Lost } else if now >= deadline { Outcome::TimedOut } else { Outcome::Stopped };
            }
            inner = cond.wait_timeout(inner, (deadline - now).min(STOP_POLL)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
    }

    /// A request answered by `Done`: its code, or the outcome that stood in.
    pub fn request(&self, make: impl FnOnce(u32) -> ClientMsg) -> Outcome {
        self.exchange(make, REQUEST_TIMEOUT, &never)
    }

    /// A method call: its reply or error, `Done` when the broker refused
    /// it, or `TimedOut` after `timeout`.
    pub fn call(&self, to: &Target, args: proto::Args, timeout: Duration, stop: Stop) -> Outcome {
        self.exchange(|serial| ClientMsg::Call {
            serial, destination: to.destination.clone(), path: to.path.clone(), interface: to.interface.clone(),
            member: to.member.clone(), args,
        }, timeout, stop)
    }

    /// Send `msg` without waiting (a signal, a reply).
    pub fn send(&self, msg: &ClientMsg) -> bool {
        !self.lost() && self.conn.send(&msg.encode(), None).is_ok()
    }

    /// The next call or signal delivered, waiting up to `timeout` (or
    /// until `stop`).
    pub fn receive(&self, timeout: Duration, stop: Stop) -> Option<Delivery> {
        let (lock, cond) = &*self.state;
        let deadline = Instant::now().checked_add(timeout).unwrap_or_else(|| Instant::now() + Duration::from_secs(86_400 * 365));
        let mut inner = lock.lock_or_recover();
        loop {
            if let Some(d) = inner.inbox.pop_front() { return Some(d); }
            let now = Instant::now();
            if self.lost() || now >= deadline || stop() { return None; }
            inner = cond.wait_timeout(inner, (deadline - now).min(STOP_POLL)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
    }

    /// End the link.
    pub fn close(&self) {
        self.conn.shutdown();
    }
}

impl Drop for BusLink {
    fn drop(&mut self) {
        self.conn.shutdown();
    }
}

/// Start `warpine --bus-server <dir>`, reaped by a thread of ours.
fn start_broker(dir: &Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe()?;
    let mut child = Command::new(exe).arg(SERVER_SWITCH).arg(dir)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()?;
    std::thread::Builder::new().name("bus-reaper".into()).spawn(move || { let _ = child.wait(); })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::broker::Broker;

    /// A link against a broker run on this thread's pair of sockets:
    /// requests, a call answered by a second link, a signal, a timeout.
    #[test]
    fn links_talk_through_a_broker() {
        let dir = tempfile::tempdir().unwrap();
        // A broker on its own socket, run as the process would.
        let d = dir.path().to_path_buf();
        std::thread::spawn(move || super::super::server::run(&d));
        let wait_for = |p: &Path| { for _ in 0..500 { if p.exists() { return; } std::thread::sleep(START_POLL); } };
        wait_for(&dir.path().join(SOCKET_NAME));
        let connect = || BusLink::handshake(Conn::connect_named(dir.path(), SOCKET_NAME).unwrap(), None).unwrap();
        let (a, b) = (connect(), connect());
        assert_ne!(a.unique, b.unique);
        assert_eq!(b.request(|serial| ClientMsg::RequestName { serial, name: "org.example.calc".into() }), Outcome::Done(proto::DONE_OK));
        assert_eq!(a.request(|serial| ClientMsg::Subscribe { serial, sender: String::new(), interface: "org.example.Ev".into(),
                                                            member: String::new() }), Outcome::Done(proto::DONE_OK));
        // b answers a's call on its own thread.
        let b2 = b.clone();
        let server = std::thread::spawn(move || {
            let d = b2.receive(Duration::from_secs(5), &never).expect("a call");
            assert_eq!((d.kind, d.member.as_str()), (Kind::Call, "Twice"));
            b2.send(&ClientMsg::Reply { call: d.serial, args: d.args.clone() });
            b2.send(&ClientMsg::Emit { path: "/".into(), interface: "org.example.Ev".into(), member: "Done".into(),
                                       args: proto::Args::none() });
        });
        let args = proto::Args::none();
        match a.call(&Target::new("org.example.calc", "/", "org.example.Calc", "Twice"), args.clone(), Duration::from_secs(5), &never) {
            Outcome::Answer(d) => assert_eq!((d.kind, d.args), (Kind::Reply, args)),
            other => panic!("{other:?}"),
        }
        server.join().unwrap();
        let s = a.receive(Duration::from_secs(5), &never).expect("the signal");
        assert_eq!((s.kind, s.member.as_str(), s.sender.as_str()), (Kind::Signal, "Done", b.unique.as_str()));
        assert_eq!(a.call(&Target::new("org.example.none", "/", "org.example.Calc", "Twice"), proto::Args::none(), Duration::from_secs(5), &never),
                   Outcome::Done(proto::DONE_NO_SUCH_NAME));
        // Nobody answers: the caller gives up after its timeout.
        assert_eq!(a.call(&Target::new("org.example.calc", "/", "org.example.Calc", "Twice"), proto::Args::none(), Duration::from_millis(100), &never),
                   Outcome::TimedOut);
        let _ = Broker::new();
    }
}
