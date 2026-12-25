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
//! - **The address** (ADR-0167 amendment) is an abstract socket name with
//!   128 random bits, in the services directory's `bus.address`; the
//!   process that starts the broker chooses it. A package's process cannot
//!   read the file nor, by its Landlock scope, connect to the address: it
//!   uses the link it opened before its sandbox closed, and the processes
//!   it starts use links the broker made for them (`new_link`, the
//!   descriptor in [`LINK_FD_ENV`]).
//! - A hook runs when a message arrives ([`BusLink::set_notify`]): a PM
//!   program has `WM_WRPBUS` posted to its window.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::proto::{self, ClientMsg, Delivery, Kind, Policy, ServerMsg};
use super::server::{ADDRESS_NAME, LOCK_NAME};
use crate::desktop::transport::{Conn, join_running};
use crate::loader::MutexExt;

/// The switch that runs the broker.
pub const SERVER_SWITCH: &str = "--bus-server";
/// The variable naming the descriptor of a link the broker made for this
/// process (ADR-0167 amendment): a process a package started.
pub const LINK_FD_ENV: &str = "WARPINE_BUS_FD";
/// The prefix of the bus's abstract address.
const ADDRESS_PREFIX: &str = "warpine-bus-";

/// The most delivered messages waiting to be read.
pub const MAX_INBOX: usize = 256;
/// How long a new broker may take to listen.
const START_TIMEOUT: Duration = Duration::from_secs(10);
const START_POLL: Duration = Duration::from_millis(10);
/// How long a request waits for its `Done`.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest a sender whose broker is gone waits for the reader to have
/// taken in what it had sent.
const END_TIME: Duration = Duration::from_secs(2);
/// How long past the broker's hold a held call is waited for.
const STARTING_MARGIN: Duration = Duration::from_secs(1);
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
    /// The answer to `QueryCaller`: the caller's package and grants.
    Caller { package: String, grants: proto::Grants },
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
    /// Descriptors that came with an answer (a new link's end).
    fds: HashMap<u32, std::os::fd::OwnedFd>,
    /// The serials waited for (answers to others are dropped).
    waiting: std::collections::HashSet<u32>,
    /// Calls the broker holds while their provider starts
    /// (`DONE_STARTING`): their wait is stretched.
    starting: std::collections::HashSet<u32>,
}

type Notify = Box<dyn Fn() + Send + Sync>;

/// The link to the session's bus.
pub struct BusLink {
    conn: Arc<Conn>,
    /// This client's unique name.
    pub unique: String,
    /// Whether the broker starts providers itself (a launcher runs), so
    /// this process must not (ADR-0167 step 2).
    pub activates: bool,
    state: Arc<(Mutex<Inner>, Condvar)>,
    lost: Arc<AtomicBool>,
    next_serial: AtomicU32,
    notify: Arc<Mutex<Option<Notify>>>,
}

impl BusLink {
    /// Connect to the bus of services directory `dir`, starting the broker
    /// if none listens; `policy` is the package's, if this process is one
    /// (its process opens the link before its sandbox closes).
    pub fn open(dir: &Path, policy: Option<Policy>) -> std::io::Result<Arc<BusLink>> {
        // A running broker is joined without the lock. A broker stopping
        // meanwhile fails the handshake, and the lock's way is taken then.
        if let Ok(link) = Self::join_with(dir, policy.clone()) {
            return Ok(link);
        }
        let _lock = BusLock::take(dir)?;
        let running = || read_address(dir).and_then(|a| Conn::connect_abstract(&a));
        if let Some(joined) = join_running(running, |c| Self::handshake(c, policy.clone())) { return joined; }
        let address = new_address()?;
        write_address(dir, &address)?;
        start_broker(dir, &address)?;
        let deadline = Instant::now() + START_TIMEOUT;
        let conn = loop {
            match Conn::connect_abstract(&address) {
                Ok(c) => break c,
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(START_POLL),
            }
        };
        Self::handshake(conn, policy)
    }

    /// Connect to the bus of services directory `dir` only if its broker
    /// runs, never starting one: for Warpine's own services in processes
    /// that may not start programs (the desktop server's `Settings`,
    /// ADR-0166 step 4), whose signals nobody hears without a broker.
    pub fn join(dir: &Path) -> std::io::Result<Arc<BusLink>> {
        Self::join_with(dir, None)
    }

    fn join_with(dir: &Path, policy: Option<Policy>) -> std::io::Result<Arc<BusLink>> {
        Self::handshake(Conn::connect_abstract(&read_address(dir)?)?, policy)
    }

    /// The link the broker made for this process (`LINK_FD_ENV`, a process
    /// a package started): its policy is the package's, fixed by the
    /// broker; the `Hello` here says nothing of it.
    pub fn from_fd(fd: std::os::fd::OwnedFd) -> std::io::Result<Arc<BusLink>> {
        Self::handshake(Conn::from_fd(fd), None)
    }

    /// Say hello on `conn` and start reading.
    pub fn handshake(conn: Conn, policy: Option<Policy>) -> std::io::Result<Arc<BusLink>> {
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
        // With a descriptor of this process's mount namespace: the broker
        // knows its peers by it (ADR-0169 step 2).
        let namespace = std::fs::File::open("/proc/self/ns/mnt").ok();
        conn.send(&ClientMsg::Hello { version: proto::PROTOCOL_VERSION, policy }.encode(),
                  namespace.as_ref().map(std::os::fd::AsFd::as_fd))?;
        conn.set_recv_timeout(Some(START_TIMEOUT))?;
        let (packet, _) = conn.recv()?
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::ConnectionReset, "the bus closed the connection"))?;
        let ServerMsg::Welcome { unique, activates, .. } = ServerMsg::decode(&packet).map_err(|e| bad(&e.to_string()))?
            else { return Err(bad("no Welcome from the bus")) };
        conn.set_recv_timeout(None)?;
        let link = Arc::new(BusLink {
            conn: Arc::new(conn), unique, activates, state: Arc::default(), lost: Arc::default(),
            next_serial: AtomicU32::new(1), notify: Arc::default(),
        });
        let (conn, state, lost, notify) = (link.conn.clone(), link.state.clone(), link.lost.clone(), link.notify.clone());
        std::thread::Builder::new().name("bus-link".into()).spawn(move || {
            loop {
                let (msg, fd) = match conn.recv() {
                    Ok(Some((packet, fd))) => (ServerMsg::decode(&packet).ok(), fd),
                    _ => (None, None),
                };
                let Some(msg) = msg else { break };
                let (lock, cond) = &*state;
                let mut inner = lock.lock_or_recover();
                let arrived = match msg {
                    ServerMsg::Done { serial, code: proto::DONE_STARTING } => {
                        if inner.waiting.contains(&serial) { inner.starting.insert(serial); }
                        false
                    }
                    ServerMsg::Done { serial, code } => {
                        if inner.waiting.contains(&serial) {
                            inner.answers.insert(serial, Outcome::Done(code));
                            // Only a `Done` brings a descriptor (a link);
                            // any other is closed as it drops.
                            if let Some(fd) = fd { inner.fds.insert(serial, fd); }
                        }
                        false
                    }
                    ServerMsg::Deliver(d) if matches!(d.kind, Kind::Reply | Kind::Error) => {
                        if inner.waiting.contains(&d.serial) { inner.answers.insert(d.serial, Outcome::Answer(d)); }
                        false
                    }
                    ServerMsg::Deliver(d) => {
                        if inner.inbox.len() < MAX_INBOX { inner.inbox.push_back(d); true } else { false }
                    }
                    ServerMsg::Caller { serial, package, grants } => {
                        if inner.waiting.contains(&serial) { inner.answers.insert(serial, Outcome::Caller { package, grants }); }
                        false
                    }
                    ServerMsg::Welcome { .. } => false,
                };
                drop(inner);
                cond.notify_all();
                if arrived && let Some(f) = notify.lock_or_recover().as_ref() { f(); }
            }
            // Under the lock, so that a thread about to wait for it hears it.
            let inner = state.0.lock_or_recover();
            lost.store(true, Ordering::Release);
            drop(inner);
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
        self.exchange_with(make, None, timeout, stop)
    }

    /// [`Self::exchange`], with a descriptor sent along.
    fn exchange_with(&self, make: impl FnOnce(u32) -> ClientMsg, fd: Option<std::os::fd::BorrowedFd<'_>>, timeout: Duration,
                     stop: Stop) -> Outcome {
        let serial = self.serial();
        let (lock, cond) = &*self.state;
        lock.lock_or_recover().waiting.insert(serial);
        if !self.send_packet(&make(serial), fd) {
            lock.lock_or_recover().waiting.remove(&serial);
            return Outcome::Lost;
        }
        let mut deadline = Instant::now() + timeout;
        let mut inner = lock.lock_or_recover();
        loop {
            if let Some(o) = inner.answers.remove(&serial) {
                inner.waiting.remove(&serial);
                inner.starting.remove(&serial);
                return o;
            }
            // Held while its provider starts: the broker answers within its
            // hold, which may outlast the caller's own timeout.
            if inner.starting.remove(&serial) {
                deadline = deadline.max(Instant::now() + proto::ACTIVATION_HOLD + STARTING_MARGIN);
            }
            let now = Instant::now();
            if self.lost() || now >= deadline || stop() {
                inner.waiting.remove(&serial);
                inner.starting.remove(&serial);
                return if self.lost() { Outcome::Lost } else if now >= deadline { Outcome::TimedOut } else { Outcome::Stopped };
            }
            inner = cond.wait_timeout(inner, (deadline - now).min(STOP_POLL)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
    }

    /// A link for a process this one starts (ADR-0167 amendment): its
    /// descriptor, bound by the broker to this link's policy.
    pub fn new_link(&self) -> std::io::Result<std::os::fd::OwnedFd> {
        let mut serial = 0;
        let outcome = self.exchange(|s| { serial = s; ClientMsg::NewLink { serial: s } }, REQUEST_TIMEOUT, &never);
        let fd = self.state.0.lock_or_recover().fds.remove(&serial);
        match (outcome, fd) {
            (Outcome::Done(proto::DONE_OK), Some(fd)) => Ok(fd),
            (o, _) => Err(std::io::Error::other(format!("no link from the bus: {o:?}"))),
        }
    }

    /// Who made call `call`, which this link was delivered and has not
    /// answered (ADR-0167 step 3): its package (empty outside packages)
    /// and grants, or the outcome that stood in (the broker's
    /// `DONE_DENIED` to a package, `DONE_INVALID` for a call not its to
    /// answer).
    pub fn query_caller(&self, call: u32) -> Result<(String, proto::Grants), Box<Outcome>> {
        match self.exchange(|serial| ClientMsg::QueryCaller { serial, call }, REQUEST_TIMEOUT, &never) {
            Outcome::Caller { package, grants } => Ok((package, grants)),
            o => Err(Box::new(o)),
        }
    }

    /// Whether a client owns `name` now; its provider is not started.
    pub fn has_owner(&self, name: &str) -> bool {
        matches!(self.request(|serial| ClientMsg::NameHasOwner { serial, name: name.into() }), Outcome::Done(proto::DONE_OK))
    }

    /// Register the mount namespace `namespace` (a descriptor of it, the
    /// package's process's) as this link's package (ADR-0169 step 2).
    pub fn register_namespace(&self, namespace: std::os::fd::BorrowedFd<'_>) -> Outcome {
        self.exchange_with(|serial| ClientMsg::RegisterNamespace { serial }, Some(namespace), REQUEST_TIMEOUT, &never)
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
        self.send_packet(msg, None)
    }

    /// Send `msg`, or say that it was not sent. A broker that is gone is
    /// told of only once the link's reader has seen the end too: until then
    /// `lost` said no, and opening the bus again gave back this dead link.
    /// What the broker sent before its end is taken in meanwhile.
    fn send_packet(&self, msg: &ClientMsg, fd: Option<std::os::fd::BorrowedFd<'_>>) -> bool {
        use std::io::ErrorKind::{BrokenPipe, ConnectionReset, NotConnected};
        if self.lost() { return false; }
        let Err(e) = self.conn.send(&msg.encode(), fd) else { return true };
        if matches!(e.kind(), BrokenPipe | ConnectionReset | NotConnected) {
            let (lock, cond) = &*self.state;
            let _ = cond.wait_timeout_while(lock.lock_or_recover(), END_TIME, |_| !self.lost());
        }
        false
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

/// A new address: the prefix and 128 random bits, in hex.
fn new_address() -> std::io::Result<String> {
    use std::io::Read;
    let mut bits = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bits)?;
    Ok(format!("{ADDRESS_PREFIX}{}", bits.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

/// The address in `dir`'s `bus.address`, checked to be one of ours.
fn read_address(dir: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(dir.join(ADDRESS_NAME))?;
    let a = text.trim();
    let ok = a.strip_prefix(ADDRESS_PREFIX).is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    if !ok { return Err(std::io::Error::other("a bad bus address")); }
    Ok(a.to_string())
}

/// Write `address` to `dir`'s `bus.address` (mode 0600, whole: written
/// aside, then renamed).
fn write_address(dir: &Path, address: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = dir.join(format!("{ADDRESS_NAME}.{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
    f.write_all(address.as_bytes())?;
    std::fs::rename(&tmp, dir.join(ADDRESS_NAME))
}

/// Start `warpine --bus-server <dir> <address>` and the session's
/// launcher, `warpine --bus-launcher <dir>` (ADR-0167 step 2), each given
/// one end of their private pair; reaped by threads of ours. Without a
/// launcher (`WARPINE_BUS_LAUNCHER=off`, or one that cannot start) the
/// broker runs alone and callers start providers themselves.
fn start_broker(dir: &Path, address: &str) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};
    use super::launcher::{LAUNCH_FD_ENV, LAUNCHER_ENV, LAUNCHER_SWITCH, PROCESS_ENV};
    let exe = std::env::current_exe()?;
    let launch = std::env::var_os(LAUNCHER_ENV).is_none_or(|v| v != "off");
    let pair = if launch { Conn::pair().map_err(|e| log::warn!("[bus] no launcher: {e}")).ok() } else { None };
    let (ours, theirs) = match pair { Some((a, b)) => (Some(a.into_fd()), Some(b.into_fd())), None => (None, None) };
    let command = |switch: &str, end: Option<&std::os::fd::OwnedFd>| {
        let mut cmd = Command::new(&exe);
        cmd.arg(switch).arg(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        for var in PROCESS_ENV { cmd.env_remove(var); }
        cmd.env_remove(LAUNCH_FD_ENV);
        // Started by a Warpine process, whose seccomp filter the launcher
        // and what it starts inherit (ADR-0169 addendum).
        cmd.env(crate::namespace::STARTED_CONFINED_ENV, "1");
        // The launcher and its services cannot read the settings file when
        // this process, confined, starts it (code review 2026-12-23).
        crate::settings::pass_to_child(&mut cmd);
        crate::settings::start::without_run_only(&mut cmd);
        if let Some(fd) = end { pass_fd(&mut cmd, fd.as_raw_fd()); }
        cmd
    };
    let mut broker = command(SERVER_SWITCH, ours.as_ref());
    broker.arg(address);
    let mut children = vec![broker.spawn()?];
    if theirs.is_some() {
        match command(LAUNCHER_SWITCH, theirs.as_ref()).spawn() {
            Ok(c) => children.push(c),
            Err(e) => log::warn!("[bus] the launcher did not start: {e}"),
        }
    }
    // Our copies of the ends close here: only the two processes hold them.
    drop((ours, theirs));
    for mut child in children {
        std::thread::Builder::new().name("bus-reaper".into()).spawn(move || { let _ = child.wait(); })?;
    }
    Ok(())
}

/// Pass descriptor `raw` to the process `cmd` starts, named in
/// `LAUNCH_FD_ENV` with this process's PID; it stays close-on-exec here.
fn pass_fd(cmd: &mut std::process::Command, raw: i32) {
    use std::os::unix::process::CommandExt;
    cmd.env(super::launcher::LAUNCH_FD_ENV, format!("{raw}:{}", std::process::id()));
    // SAFETY: the hook runs in the forked child before `exec` and only
    // calls fcntl (async-signal-safe) on a descriptor this process keeps
    // open until the child started.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(raw, libc::F_SETFD, 0) != 0 { return Err(std::io::Error::last_os_error()); }
            Ok(())
        });
    }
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
        let address = new_address().unwrap();
        let a2 = address.clone();
        std::thread::spawn(move || super::super::server::run(&d, &a2, None));
        let reach = || (0..500).find_map(|_| Conn::connect_abstract(&address).ok().or_else(|| { std::thread::sleep(START_POLL); None }));
        let connect = || BusLink::handshake(reach().expect("the broker listens"), None).unwrap();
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

    /// A request that finds the broker gone ends once the link counts as
    /// lost, so that opening the bus again makes a new one (CI run
    /// 51753338452: `WrpBusOpen` gave back the dead link).
    #[test]
    fn a_request_to_a_gone_broker_leaves_the_link_lost() {
        let (ours, broker) = Conn::pair().unwrap();
        broker.send(&ServerMsg::Welcome { version: proto::PROTOCOL_VERSION, unique: ":1".into(), activates: false }.encode(), None).unwrap();
        let link = BusLink::handshake(ours, None).unwrap();
        let call = ServerMsg::Deliver(Delivery {
            kind: Kind::Call, serial: 1, sender: ":2".into(), path: "/".into(), interface: "org.example.Any".into(), member: "Do".into(),
            error: String::new(), package: String::new(), args: proto::Args::none(),
        });
        // The reader is busy with a call as the broker ends.
        let (busy, is_busy) = std::sync::mpsc::channel();
        link.set_notify(Some(Box::new(move || { let _ = busy.send(()); std::thread::sleep(Duration::from_millis(300)); })));
        let _ = (broker.recv().unwrap(), broker.send(&call.encode(), None).unwrap());
        is_busy.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(broker);
        assert_eq!(link.request(|serial| ClientMsg::NameHasOwner { serial, name: "org.example.any".into() }), Outcome::Lost);
        assert!(link.lost());
        assert!(link.receive(Duration::ZERO, &never).is_some(), "what came before the end is kept");
    }

    /// A link the broker makes for a package's child (ADR-0167 amendment)
    /// has the package's policy, whatever the child's Hello says; the
    /// address file names the broker and is refused when malformed.
    #[test]
    fn a_new_link_keeps_its_packages_policy() {
        let dir = tempfile::tempdir().unwrap();
        let address = new_address().unwrap();
        write_address(dir.path(), &address).unwrap();
        assert_eq!(read_address(dir.path()).unwrap(), address);
        let (d, a2) = (dir.path().to_path_buf(), address.clone());
        std::thread::spawn(move || super::super::server::run(&d, &a2, None));
        // Joined, never opened: `open` would start a broker of its own (the
        // test binary) and rewrite the address if this ran before `run` binds.
        let mut parent = None;
        for _ in 0..500 {
            let policy = Policy { package: "org.example.pkg".into(), own: vec![], talk: vec![], allow: vec![], grants: Default::default() };
            if let Ok(l) = BusLink::join_with(dir.path(), Some(policy)) { parent = Some(l); break; }
            std::thread::sleep(START_POLL);
        }
        let parent = parent.expect("the package's link");
        let child = BusLink::from_fd(parent.new_link().unwrap()).unwrap();
        assert_ne!(child.unique, parent.unique);
        let own = |l: &BusLink, name: &str| l.request(|serial| ClientMsg::RequestName { serial, name: name.into() });
        assert_eq!(own(&child, "org.example.pkg.child"), Outcome::Done(proto::DONE_OK), "under the package's ID");
        assert_eq!(own(&child, "org.example.free"), Outcome::Done(proto::DONE_DENIED), "the package's policy, not none");
        std::fs::write(dir.path().join(ADDRESS_NAME), "warpine-bus-nothex").unwrap();
        assert!(read_address(dir.path()).is_err());
    }
}
