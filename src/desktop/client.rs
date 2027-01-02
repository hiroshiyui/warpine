// SPDX-License-Identifier: GPL-3.0-or-later

//! A Warpine process's link to the session's desktop server (ADR-0052).
//!
//! [`DesktopLink::open`] connects to the server listening in the session
//! directory, or starts it first (`warpine --desktop-server <dir>`) under
//! the directory's desktop lock, so that two processes starting together
//! start one server. After the handshake (`Hello` / `Welcome`: the slot that
//! prefixes this process's window handles, the desktop size) a reader
//! thread decodes the server's messages into an inbox and wakes the GUI
//! loop. When the server ends the session (`Quit`) the process ends its PM
//! program.
//!
//! When the connection ends otherwise, the server died (ADR-0224): the
//! reader thread goes back to a new one, which the first program to notice
//! starts, and takes this process's slot again. The link stays the same
//! object; meanwhile what is sent is dropped, but for the few messages in
//! [`kept_while_down`], and waiting calls end. [`DesktopLink::generation`]
//! counts the servers, so that the renderer knows to send its pictures
//! again. Only when that fails is the link lost and the program ended.
//!
//! Calls on other programs' windows (phase B) go through the link too: an
//! API thread's [`DesktopLink::call`] waits for its answer at most
//! `CALL_TIMEOUT`, and the reader thread answers the calls other programs
//! make on this program's windows through the [`Responder`] — without
//! waiting for anything but the window manager's lock, which no thread
//! holds while it waits for an answer. A sent message is the exception on
//! both sides: the sender starts it with [`DesktopLink::begin_call`] and
//! comes back for the answer between the messages sent to itself, and the
//! receiver answers it with [`DesktopLink::answer`] once the window's
//! thread has run the window procedure.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::clipboard::Blob;
use super::proto::{ClientMsg, ClipCall, ClipReply, ServerMsg, WinCall, WinReply, PROTOCOL_VERSION};
use super::transport::{Conn, join_running};
use crate::loader::MutexExt;

/// `WARPINE_DESKTOP=local` keeps the desktop in this process (no server).
pub const DESKTOP_ENV: &str = "WARPINE_DESKTOP";
/// Where the server writes its log (default: nowhere).
pub const DESKTOP_LOG_ENV: &str = "WARPINE_DESKTOP_LOG";
/// Command-line switch that runs the desktop server.
pub const SERVER_SWITCH: &str = "--desktop-server";
/// The lock taken while the server is started or stops.
pub const LOCK_NAME: &str = "desktop.lock";
/// How long a new server may take to listen.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Pause between connection attempts while it starts.
const START_POLL: Duration = Duration::from_millis(10);
/// How long a call on another program's window waits for its answer
/// (Warpine's choice, as `INPUT_STALL`).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a process that ends waits for the answer it is giving.
const ANSWER_TIME: Duration = Duration::from_secs(2);
/// How long a program waits for the host to show a notification: the
/// server's connection, the capabilities and the notification each wait
/// up to `hostbus::REPLY_TIMEOUT` (TODO(unverified): Warpine's own).
pub const HOST_NOTIFY_TIMEOUT: Duration = Duration::from_secs(16);
/// How long another input method may take: the engine that runs has two
/// seconds to end, and the packages are read.
const INPUT_METHODS_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a program that starts waits for the session's state
/// ([`DesktopLink::await_greeting`]).
const GREETING_TIMEOUT: Duration = Duration::from_secs(1);

/// How long one wait for the server's end takes; then it is waited for again.
const WATCH_STEP: Duration = Duration::from_secs(60);

/// Answers the calls other programs make on this program's windows.
pub trait Responder: Send + Sync {
    /// Make `call` (the server's call `id`) on window `hwnd` of this
    /// program: the reply, or `None` when it is given later through
    /// [`DesktopLink::answer`] (a sent message, run by the window's thread).
    fn answer(&self, id: u64, hwnd: u32, call: &WinCall) -> Option<WinReply>;

    /// Take the server's word on the session's activation (`Deactivate`,
    /// `Active`) at once, in the order it came in with the answers to this
    /// program's calls (ADR-0108): a program whose call activated another
    /// program's window is no longer active when the call returns. False
    /// when not taken here: the message then waits in the inbox.
    fn take_activation(&self, _msg: &ServerMsg) -> bool {
        false
    }
}

/// Called when the answer to a call arrives (or the link is lost).
pub type CallWaker = Arc<dyn Fn() + Send + Sync>;

/// A call waiting for its answer.
struct Waiting {
    reply: Option<WinReply>,
    wake: Option<CallWaker>,
}

/// This program's calls waiting for their answers.
#[derive(Default)]
struct Calls {
    waiting: HashMap<u32, Waiting>,
    /// The descriptors of answers to [`DesktopLink::clip_call`].
    fds: HashMap<u32, OwnedFd>,
    next: u32,
}

/// Where a call started with [`DesktopLink::begin_call`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallState {
    /// No answer yet.
    Waiting,
    Answered(WinReply),
    /// The link is lost, or the call is unknown: no answer will come.
    Gone,
}

/// The desktop lock: an exclusive `flock` on `desktop.lock` in the session
/// directory, held while the file at the path is the one locked (the
/// server removes it when it stops).
pub struct DesktopLock {
    _file: File,
}

impl DesktopLock {
    pub fn take(dir: &Path) -> std::io::Result<DesktopLock> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let path = dir.join(LOCK_NAME);
        for _ in 0..100 {
            let file = std::fs::OpenOptions::new().read(true).write(true).create(true)
                .mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path)?;
            file.lock()?;
            let held = file.metadata()?;
            let same = std::fs::symlink_metadata(&path).is_ok_and(|p| p.ino() == held.ino() && p.dev() == held.dev());
            if same {
                return Ok(DesktopLock { _file: file });
            }
        }
        Err(std::io::Error::other("desktop lock keeps disappearing"))
    }
}

/// Whether this process should use a desktop server: not with
/// `WARPINE_DESKTOP=local`.
pub fn server_wanted() -> bool {
    std::env::var(DESKTOP_ENV).map_or(true, |v| v != "local")
}

type Waker = Box<dyn Fn() + Send + Sync>;

/// How long a program tries to reach a new server after its own died
/// (Warpine's own).
const REJOIN_TIMEOUT: Duration = Duration::from_secs(15);
/// A connection the new server closes on this program's `Hello` is tried
/// again so often: the first may have been to a server just dying.
const REJOIN_REFUSALS: usize = 2;
/// The most messages kept for the next server.
const MAX_HELD: usize = 256;

/// Whether `msg` waits for the next server while there is none: what the
/// session would not learn otherwise and nobody waits for the answer to
/// (a call without a number is a note to the server itself).
fn kept_while_down(msg: &ClientMsg) -> bool {
    matches!(msg, ClientMsg::Call { id: 0, .. } | ClientMsg::SysColors { .. } | ClientMsg::ControlColors(_) | ClientMsg::Locale { .. })
}

/// The connection of the moment.
struct Wire {
    conn: Arc<Conn>,
    /// Counts the servers this link had, from 1.
    generation: u32,
    /// The connection is thought to stand.
    up: bool,
    held: Vec<ClientMsg>,
}

/// The connection to the desktop server.
pub struct DesktopLink {
    wire: Arc<Mutex<Wire>>,
    /// The link's end was asked for ([`Drop`]).
    closed: Arc<AtomicBool>,
    /// This process's slot: the prefix of its window handles.
    pub slot: u32,
    /// Desktop size announced in `Welcome`.
    pub size: (u32, u32),
    /// The desktop's frame period announced in `Welcome`: this program's
    /// renderer paces its updates by it.
    pub frame_period: std::time::Duration,
    /// The session's HiDPI scales (ADR-0159).
    pub scale: crate::gui::scale::SessionScale,
    inbox: Arc<Mutex<VecDeque<ServerMsg>>>,
    lost: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
    calls: Arc<(Mutex<Calls>, Condvar)>,
    responder: Arc<Mutex<Option<Arc<dyn Responder>>>>,
    /// Whether the reader thread is answering another program's call
    /// ([`Self::finish_answer`]).
    answering: Arc<(Mutex<bool>, Condvar)>,
    /// A package's process, or one it started (ADR-0165 addendum): its
    /// messages reach no other program's windows.
    confined: Arc<AtomicBool>,
    /// A confined program's own system atoms, with how often it added each:
    /// the only ones it may delete (code review 2026-12-06). Which drag
    /// string handles are its own the server alone knows: a drop gives it
    /// some (`WinCall::StrGive`).
    own_atoms: Mutex<HashMap<u32, u32>>,
}

/// Whether a confined program may make `call` on another program's
/// window (ADR-0165 addendum): no message that would make an unconfined
/// program act for it — sent, posted or broadcast (the Workplace Shell's
/// requests, a command, keys), a drag (`DM_DROP` hands the target file
/// names it copies or moves with its own rights), new window text — but
/// for the DDE messages, `WM_DDE_FIRST`..`WM_DDE_LAST`: a program takes
/// part in a DDE conversation only by choice, as it opens a pipe. Nor
/// may it show, hide, activate, minimize, maximize or restore another
/// program's windows (code review 2026-12-06), only move and size them.
/// Queries and the like stay open.
pub fn call_allowed_when_confined(call: &WinCall) -> bool {
    use crate::loader::constants::{SWP_ACTIVATE, SWP_DEACTIVATE, SWP_HIDE, SWP_MAXIMIZE, SWP_MINIMIZE, SWP_RESTORE, SWP_SHOW};
    const STATE: u32 = SWP_SHOW | SWP_HIDE | SWP_ACTIVATE | SWP_DEACTIVATE | SWP_MINIMIZE | SWP_MAXIMIZE | SWP_RESTORE;
    match call {
        WinCall::Send { msg, .. } | WinCall::Post { msg, .. } | WinCall::Broadcast { msg, .. }
        | WinCall::PostQueue { msg, .. } => is_dde_message(*msg),
        WinCall::Drag { .. } | WinCall::SetText { .. } | WinCall::Show { .. } | WinCall::Activate => false,
        // A package reaches the host's desktop only through the Workplace
        // Shell, which names it (ADR-0171).
        WinCall::HostNotify { .. } => false,
        // The session's input methods are the user's.
        WinCall::InputMethods { .. } => false,
        WinCall::SetPos { fl, .. } => fl & STATE == 0,
        _ => true,
    }
}

/// Why a handshake failed when the server closed the connection on the
/// `Hello`.
const CLOSED_IN_HANDSHAKE: &str = "the desktop server closed the connection on this program's Hello: \
    it may be an older Warpine's; end that session's programs so that it stops, or restart it";

/// Why a handshake failed when the server speaks protocol `theirs`.
fn version_mismatch(theirs: u32) -> String {
    let older = if theirs < PROTOCOL_VERSION { "an older" } else { "a newer" };
    format!("desktop protocol version mismatch: the desktop server speaks {theirs}, this program {PROTOCOL_VERSION}; \
             it is {older} Warpine's and must be restarted")
}

/// The system atom `call` deletes, or that it adds one (`None` in it).
/// Integer atoms are no table's, and every program's to delete (code
/// review of c390ac8f: a package could not delete them).
fn session_atom(call: &WinCall) -> Option<Option<u32>> {
    use crate::loader::pm_atom::MAX_INTEGER_ATOM;
    match *call {
        WinCall::AtomDelete { atom } if atom <= MAX_INTEGER_ATOM => None,
        WinCall::AtomDelete { atom } => Some(Some(atom)),
        WinCall::AtomAdd { .. } => Some(None),
        _ => None,
    }
}

/// `WM_DDE_FIRST` (0x00A0) to `WM_DDE_LAST` (0x00AF), PM Programming
/// Reference, "Dynamic Data Exchange".
fn is_dde_message(msg: u32) -> bool {
    use crate::loader::pm_dde::{WM_DDE_FIRST, WM_DDE_LAST};
    (WM_DDE_FIRST..=WM_DDE_LAST).contains(&msg)
}

impl DesktopLink {
    /// Keep this program's messages from other programs' windows from now
    /// on (a package's process, ADR-0165 addendum).
    /// The server is told too, and holds this program to the same rules
    /// for good (code review 2026-12-08); a package's process in a
    /// namespace of its own it knows as one already, by its `Hello`.
    pub fn confine(&self) {
        self.confined.store(true, Ordering::Release);
        self.send(&ClientMsg::Confine, None);
    }

    /// Whether this is a package's process.
    pub fn is_confined(&self) -> bool { self.confined.load(Ordering::Acquire) }

    /// Connect to the server of session directory `dir`, starting it if
    /// none listens.
    pub fn open(dir: &Path) -> std::io::Result<Arc<DesktopLink>> {
        Self::open_with_colors(dir, || None)
    }

    /// [`Self::open`]; a server it starts takes the session's system
    /// colours from `colors` (the user profile's saved ones, round nine
    /// follow-ups), asked only then.
    pub fn open_with_colors(dir: &Path, colors: impl FnOnce() -> Option<Vec<u32>>) -> std::io::Result<Arc<DesktopLink>> {
        // Held through the handshake: a server about to stop takes this
        // lock first, so it cannot leave this process connecting to it. A
        // package's process may not open it (the services directory is out
        // of its Landlock rules, ADR-0167 amendment, and mounted read only
        // in its namespace, ADR-0169): it joins a running server without
        // it, and starts none.
        let _lock = match DesktopLock::take(dir) {
            Ok(lock) => lock,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem) =>
                return Self::handshake_in(Conn::connect(dir)?, Some(dir)),
            Err(e) => return Err(e),
        };
        if let Some(joined) = join_running(|| Conn::connect(dir), |c| Self::handshake_in(c, Some(dir))) { return joined; }
        start_server(dir, colors())?;
        let deadline = Instant::now() + START_TIMEOUT;
        let conn = loop {
            match Conn::connect(dir) {
                Ok(c) => break c,
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(START_POLL),
            }
        };
        Self::handshake_in(conn, Some(dir))
    }

    /// Say hello on `conn` and start reading; a link that ends with its
    /// connection.
    pub fn handshake(conn: Conn) -> std::io::Result<Arc<DesktopLink>> {
        Self::handshake_in(conn, None)
    }

    /// Say hello on `conn`, for slot `rejoin` again if given: the server's
    /// `Welcome`.
    fn hello(conn: &Conn, rejoin: Option<u32>) -> std::io::Result<ServerMsg> {
        // With a descriptor of this process's mount namespace: the server
        // knows a package's processes by it (ADR-0169 step 2, as the bus
        // does; code review 2026-12-08).
        let namespace = std::fs::File::open("/proc/self/ns/mnt").ok();
        let hello = match rejoin {
            None => ClientMsg::Hello { version: PROTOCOL_VERSION },
            Some(slot) => ClientMsg::Rejoin { version: PROTOCOL_VERSION, slot },
        };
        conn.send(&hello.encode(),
                  namespace.as_ref().map(std::os::fd::AsFd::as_fd))?;
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
        // A server of protocol 17 or older drops a Hello that carries a
        // descriptor before it reads the version (code review of
        // c390ac8f): the closed connection then says that much.
        let (packet, _) = conn.recv().ok().flatten()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::ConnectionReset, CLOSED_IN_HANDSHAKE))?;
        let welcome = ServerMsg::decode(&packet).map_err(|e| bad(&e.to_string()))?;
        match welcome {
            ServerMsg::Welcome { version, .. } if version != PROTOCOL_VERSION => Err(bad(&version_mismatch(version))),
            ServerMsg::Welcome { .. } => Ok(welcome),
            _ => Err(bad("no Welcome from the desktop server")),
        }
    }

    /// A connection to the server after the one that died, this process in
    /// slot `slot` again (ADR-0224): the first program to come starts it, if
    /// the last left its record. `None`: the session's desktop is over.
    fn rejoin(dir: &Path, slot: u32) -> Option<Conn> {
        // As in `open_with_colors`: held through the handshake; a package's
        // process has none, and waits for the server another starts.
        let lock = DesktopLock::take(dir).ok();
        // From here on: others had the lock while they started one.
        let deadline = Instant::now() + REJOIN_TIMEOUT;
        // The server started here, true once it ended too: then the next
        // is started, as long as a record is left (a server that finds too
        // many deaths leaves none).
        let mut started: Option<Arc<AtomicBool>> = None;
        let mut refused = 0;
        while Instant::now() < deadline {
            let Ok(conn) = Conn::connect(dir) else {
                if lock.is_some() && started.as_ref().is_none_or(|ended| ended.load(Ordering::Acquire)) {
                    if !dir.join(super::state::STATE_NAME).exists() { return None; }
                    started = Some(start_server(dir, None).ok()?);
                }
                std::thread::sleep(START_POLL);
                continue;
            };
            conn.set_recv_timeout(Some(deadline.saturating_duration_since(Instant::now()).max(START_POLL))).ok()?;
            match Self::hello(&conn, Some(slot)) {
                Ok(ServerMsg::Welcome { slot: given, .. }) if given == slot => {
                    conn.set_recv_timeout(None).ok()?;
                    return Some(conn);
                }
                _ => refused += 1,
            }
            if refused >= REJOIN_REFUSALS { return None; }
            std::thread::sleep(START_POLL);
        }
        None
    }

    fn handshake_in(conn: Conn, dir: Option<&Path>) -> std::io::Result<Arc<DesktopLink>> {
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
        let ServerMsg::Welcome { slot, width, height, frame_ns, scale, text_scale, .. } = Self::hello(&conn, None)?
            else { return Err(bad("no Welcome from the desktop server")) };
        let scale = crate::gui::scale::SessionScale::from_milli(scale, text_scale)
            .ok_or_else(|| bad("the desktop server's scale is out of bounds"))?;
        let home = dir.map(Path::to_path_buf);
        let link = Arc::new(DesktopLink {
            wire: Arc::new(Mutex::new(Wire { conn: Arc::new(conn), generation: 1, up: true, held: Vec::new() })),
            closed: Arc::default(), slot, size: (width, height),
            frame_period: crate::gui::pacing::period_from_ns(frame_ns), scale,
            inbox: Arc::default(), lost: Arc::default(), waker: Arc::default(),
            calls: Arc::default(), responder: Arc::default(), answering: Arc::default(), confined: Arc::default(),
            own_atoms: Mutex::default(),
        });
        let (wire, closed, confined) = (link.wire.clone(), link.closed.clone(), link.confined.clone());
        let (inbox, lost, waker) = (link.inbox.clone(), link.lost.clone(), link.waker.clone());
        let (calls, responder, answering) = (link.calls.clone(), link.responder.clone(), link.answering.clone());
        std::thread::Builder::new().name("desktop-link".into()).spawn(move || {
            let dir = home;
            let mut conn = wire.lock_or_recover().conn.clone();
            let mut told_to_end = false;
            loop {
                let msg = match conn.recv() {
                    Ok(Some((packet, None))) => ServerMsg::decode(&packet).ok(),
                    Ok(Some((packet, Some(fd)))) => match ServerMsg::decode(&packet) {
                        Ok(m @ ServerMsg::Answered { id, reply: WinReply::Clip(ClipReply::Data { .. }) }) => {
                            let mut c = calls.0.lock_or_recover();
                            if c.waiting.contains_key(&id) { c.fds.insert(id, fd); }
                            Some(m)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                match msg {
                    Some(ServerMsg::Answered { id, reply }) => {
                        let (lock, cond) = &*calls;
                        // An answer nobody waits for any more is dropped.
                        let wake = lock.lock_or_recover().waiting.get_mut(&id).and_then(|w| {
                            w.reply = Some(reply);
                            cond.notify_all();
                            w.wake.clone()
                        });
                        if let Some(w) = wake { w(); }
                        continue;
                    }
                    Some(ServerMsg::Called { id, hwnd, call }) => {
                        *answering.0.lock_or_recover() = true;
                        let r = responder.lock_or_recover().clone();
                        let reply = match r {
                            Some(r) => r.answer(id, hwnd, &call),
                            None => Some(WinReply::Failed),
                        };
                        if let Some(reply) = reply
                            && conn.send(&ClientMsg::Answer { id, reply }.encode(), None).is_err() {
                            conn.shutdown();
                        }
                        *answering.0.lock_or_recover() = false;
                        answering.1.notify_all();
                        continue;
                    }
                    Some(m @ (ServerMsg::Deactivate { .. } | ServerMsg::Active { .. } | ServerMsg::SystemModal { .. }
                                | ServerMsg::SystemModalEnded)) => {
                        let r = responder.lock_or_recover().clone();
                        if !r.is_some_and(|r| r.take_activation(&m)) {
                            inbox.lock_or_recover().push_back(m);
                        }
                    }
                    Some(m) => {
                        told_to_end |= m == ServerMsg::Quit;
                        inbox.lock_or_recover().push_back(m);
                    }
                    None => {
                        // Nothing goes to this server any more.
                        wire.lock_or_recover().up = false;
                        conn.shutdown();
                        let over = told_to_end || closed.load(Ordering::Acquire);
                        // Callers waiting for answers give up: a new server
                        // knows nothing of their calls, and nothing is sent
                        // twice (ADR-0223).
                        let (lock, cond) = &*calls;
                        let wakes: Vec<CallWaker> = {
                            let mut c = lock.lock_or_recover();
                            let wakes = c.waiting.values().filter_map(|w| w.wake.clone()).collect();
                            c.waiting.retain(|_, w| w.reply.is_some());
                            wakes
                        };
                        cond.notify_all();
                        for w in wakes { w(); }
                        let next = dir.as_deref().filter(|_| !over).and_then(|d| Self::rejoin(d, slot));
                        match next {
                            Some(c) => {
                                log::warn!("the desktop server died; this program is on a new one");
                                conn = Arc::new(c);
                                // Input of the old server's: a release it
                                // sent is made up for (`send_again`), and a
                                // press must not come after that. Its
                                // questions are nobody's any more.
                                inbox.lock_or_recover().retain(|m| !of_its_server_only(m));
                                let mut w = wire.lock_or_recover();
                                // The rules first, then what was kept.
                                if confined.load(Ordering::Acquire) { let _ = conn.send(&ClientMsg::Confine.encode(), None); }
                                for m in std::mem::take(&mut w.held) { let _ = conn.send(&m.encode(), None); }
                                (w.conn, w.generation, w.up) = (conn.clone(), w.generation.wrapping_add(1), true);
                                // The link was dropped meanwhile.
                                if closed.load(Ordering::Acquire) { conn.shutdown(); }
                            }
                            None => {
                                lost.store(true, Ordering::Release);
                                if let Some(w) = waker.lock_or_recover().as_ref() { w(); }
                                return;
                            }
                        }
                    }
                }
                if let Some(w) = waker.lock_or_recover().as_ref() { w(); }
            }
        })?;
        Ok(link)
    }

    /// Call `wake` whenever a message arrives or the link is lost.
    pub fn set_waker(&self, wake: Waker) {
        *self.waker.lock_or_recover() = Some(wake);
    }

    /// Send `msg`, with descriptor `fd` if given: whether it went out. It
    /// does not while the server is gone; a few messages then wait for the
    /// next one ([`kept_while_down`]) and count as sent.
    pub fn send(&self, msg: &ClientMsg, fd: Option<BorrowedFd<'_>>) -> bool {
        self.send_if(None, msg, fd)
    }

    /// [`Self::send`], but only to the server of `generation`: a picture's
    /// messages, which mean nothing to another.
    pub fn send_to(&self, generation: u32, msg: &ClientMsg, fd: Option<BorrowedFd<'_>>) -> bool {
        self.send_if(Some(generation), msg, fd)
    }

    fn send_if(&self, generation: Option<u32>, msg: &ClientMsg, fd: Option<BorrowedFd<'_>>) -> bool {
        loop {
            // Sent without the lock: a server slow to read holds up this
            // message only.
            let (conn, sent_to) = {
                let mut w = self.wire.lock_or_recover();
                if generation.is_some_and(|g| g != w.generation) { return false; }
                if !w.up {
                    // Kept under the lock that found no server: the next
                    // one is given what is kept under it too.
                    if !kept_while_down(msg) || self.lost.load(Ordering::Acquire) || w.held.len() >= MAX_HELD { return false; }
                    w.held.push(msg.clone());
                    return true;
                }
                (w.conn.clone(), w.generation)
            };
            if conn.send(&msg.encode(), fd).is_ok() { return true; }
            // The reader sees the end and looks for a new server.
            conn.shutdown();
            if !kept_while_down(msg) { return false; }
            // Kept, or sent to the next server if it is there already.
            let mut w = self.wire.lock_or_recover();
            if w.generation == sent_to { w.up = false; }
        }
    }

    /// Which server this link is with, counted from 1: another number than
    /// before, and the program's pictures are to be sent again (ADR-0224).
    pub fn generation(&self) -> u32 {
        self.wire.lock_or_recover().generation
    }

    /// The messages received since the last call.
    pub fn take(&self) -> Vec<ServerMsg> {
        self.inbox.lock_or_recover().drain(..).collect()
    }

    /// The server is gone or misbehaved.
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire) && self.inbox.lock_or_recover().is_empty()
    }

    /// Answer other programs' calls on this program's windows with
    /// `responder` (until then they fail).
    pub fn set_responder(&self, responder: Arc<dyn Responder>) {
        *self.responder.lock_or_recover() = Some(responder);
    }

    /// Make `call` on window `hwnd` of another program and wait for the
    /// answer: `None` when none came within `CALL_TIMEOUT` or the link is
    /// lost. Never call it while holding the window manager's lock: the
    /// other program may be calling this one meanwhile.
    pub fn call(&self, hwnd: u32, call: WinCall) -> Option<WinReply> {
        // A confined program deletes only the atoms it added: the session's
        // table is every program's.
        let atom = session_atom(&call).filter(|_| self.confined.load(Ordering::Acquire));
        if let Some(Some(atom)) = atom {
            let mut own = self.own_atoms.lock_or_recover();
            match own.get_mut(&atom) {
                Some(n) if *n > 1 => *n -= 1,
                Some(_) => { own.remove(&atom); }
                None => return None,
            }
        }
        let reply = self.call_unchecked(hwnd, call, CALL_TIMEOUT)?;
        if let (Some(None), WinReply::Value(h)) = (atom, &reply) && *h > crate::loader::pm_atom::MAX_INTEGER_ATOM {
            *self.own_atoms.lock_or_recover().entry(*h).or_default() += 1;
        }
        Some(reply)
    }

    /// Show a notification on the host's desktop through the server
    /// (ADR-0171): its return code, `None` when the link is lost, the
    /// call refused (a confined program) or no answer came within
    /// [`HOST_NOTIFY_TIMEOUT`]. `note` is a `WinCall::HostNotify`.
    pub fn host_notify(&self, note: WinCall) -> Option<u32> {
        match self.call_unchecked(super::proto::SERVER_ADDRESS, note, HOST_NOTIFY_TIMEOUT)? {
            WinReply::Value(rc) => Some(rc),
            _ => None,
        }
    }

    /// The user's input methods have changed, or what engine `clear` learned
    /// is to go (ADR-0215 stage 5): the return code, `None` as for
    /// [`Self::host_notify`].
    pub fn input_methods(&self, clear: String) -> Option<u32> {
        match self.call_unchecked(super::proto::SERVER_ADDRESS, WinCall::InputMethods { clear }, INPUT_METHODS_TIMEOUT)? {
            WinReply::Value(rc) => Some(rc),
            _ => None,
        }
    }

    /// Wait until what the server had to say to this program as it connected
    /// is there to [`Self::take`]: it answers in order. At most
    /// [`GREETING_TIMEOUT`], should the server be busy.
    pub fn await_greeting(&self) {
        let _ = self.call_unchecked(super::proto::SERVER_ADDRESS, WinCall::Clients, GREETING_TIMEOUT);
    }

    /// Make `call` about the session's clipboard, a format's data in
    /// `blob`: the answer and its data. `None` when the server refuses (a
    /// package's process that is not active) or does not answer.
    pub fn clip_call(&self, call: ClipCall, blob: Option<&Blob>) -> Option<(ClipReply, Option<Blob>)> {
        // An owner may take as long as the server gives it.
        let timeout = if matches!(call, ClipCall::Tell { .. }) { super::clipboard::RENDER_TIME + CALL_TIMEOUT } else { CALL_TIMEOUT };
        let id = self.begin_call_with(super::proto::SERVER_ADDRESS, WinCall::Clip(call), None, blob.map(Blob::fd))?;
        let reply = self.await_call(id, timeout);
        let fd = self.calls.0.lock_or_recover().fds.remove(&id);
        match reply? {
            WinReply::Clip(ClipReply::Data { form, serial }) => Some((ClipReply::Data { form, serial }, Some(Blob::from_fd(fd?).ok()?))),
            WinReply::Clip(r) => Some((r, None)),
            WinReply::Failed => None,
            // The window's own answer to `Tell`.
            _ => Some((ClipReply::Done, None)),
        }
    }

    /// Send the clipboard's window `hwnd` `msg`, waiting for no answer.
    pub fn clip_tell_later(&self, hwnd: u32, msg: u32) {
        self.send(&ClientMsg::Call { id: 0, hwnd: super::proto::SERVER_ADDRESS, call: WinCall::Clip(ClipCall::Tell { hwnd, msg, fmt: 0 }) }, None);
    }

    fn call_unchecked(&self, hwnd: u32, call: WinCall, timeout: Duration) -> Option<WinReply> {
        self.await_call(self.begin_call(hwnd, call, None)?, timeout)
    }

    fn await_call(&self, id: u32, timeout: Duration) -> Option<WinReply> {
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            match self.wait_call(id, deadline.saturating_duration_since(now)) {
                CallState::Answered(r) => return Some(r),
                CallState::Gone => return None,
                CallState::Waiting if now >= deadline => {
                    self.abandon_call(id);
                    return None;
                }
                CallState::Waiting => {}
            }
        }
    }

    /// Send `call` on window `hwnd` of another program without waiting:
    /// its id for [`Self::poll_call`] / [`Self::wait_call`], `None` when it
    /// could not be sent. `wake` is called when the answer arrives or the
    /// link is lost.
    pub fn begin_call(&self, hwnd: u32, call: WinCall, wake: Option<CallWaker>) -> Option<u32> {
        self.begin_call_with(hwnd, call, wake, None)
    }

    fn begin_call_with(&self, hwnd: u32, call: WinCall, wake: Option<CallWaker>, fd: Option<BorrowedFd<'_>>) -> Option<u32> {
        debug_assert!(!crate::loader::mutex_ext::holds_level(crate::loader::LOCK_LEVEL_WINDOW_MGR),
                      "a desktop call under the window manager's lock (ADR-0191)");
        if self.confined.load(Ordering::Acquire) && !call_allowed_when_confined(&call) { return None; }
        let id = {
            let mut c = self.calls.0.lock_or_recover();
            c.next = c.next.wrapping_add(1).max(1); // 0 is `notify`'s
            let id = c.next;
            c.waiting.insert(id, Waiting { reply: None, wake });
            id
        };
        if self.send(&ClientMsg::Call { id, hwnd, call }, fd) {
            Some(id)
        } else {
            self.abandon_call(id);
            None
        }
    }

    /// Where call `id` is; an answered or gone call is forgotten.
    pub fn poll_call(&self, id: u32) -> CallState {
        let mut c = self.calls.0.lock_or_recover();
        self.call_state(&mut c, id)
    }

    /// [`Self::poll_call`] after waiting at most `timeout` for the answer.
    pub fn wait_call(&self, id: u32, timeout: Duration) -> CallState {
        debug_assert!(!crate::loader::mutex_ext::holds_level(crate::loader::LOCK_LEVEL_WINDOW_MGR),
                      "a wait for the desktop under the window manager's lock (ADR-0191)");
        let (lock, cond) = &*self.calls;
        let mut c = lock.lock_or_recover();
        let state = self.call_state(&mut c, id);
        if state != CallState::Waiting || timeout.is_zero() {
            return state;
        }
        c = cond.wait_timeout(c, timeout).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        self.call_state(&mut c, id)
    }

    fn call_state(&self, c: &mut Calls, id: u32) -> CallState {
        match c.waiting.get(&id) {
            Some(Waiting { reply: Some(_), .. }) => {
                c.waiting.remove(&id).and_then(|w| w.reply).map_or(CallState::Gone, CallState::Answered)
            }
            Some(_) if !self.lost.load(Ordering::Acquire) => CallState::Waiting,
            Some(_) => {
                c.waiting.remove(&id);
                CallState::Gone
            }
            None => CallState::Gone,
        }
    }

    /// Make `call` on `hwnd` without waiting for, or wanting, an answer
    /// (id 0, which no waiting call has): safe under any lock.
    pub fn notify(&self, hwnd: u32, call: WinCall) -> bool {
        if self.confined.load(Ordering::Acquire) && !call_allowed_when_confined(&call) { return false; }
        self.send(&ClientMsg::Call { id: 0, hwnd, call }, None)
    }

    /// Stop waiting for call `id`: a late answer is dropped.
    pub fn abandon_call(&self, id: u32) {
        let mut c = self.calls.0.lock_or_recover();
        c.waiting.remove(&id);
        c.fds.remove(&id);
    }

    /// Answer call `id` that another program made on this program's
    /// window (one the [`Responder`] left for later).
    pub fn answer(&self, id: u64, reply: WinReply) -> bool {
        self.send(&ClientMsg::Answer { id, reply }, None)
    }

    /// Wait until the call of another program that is being answered, if
    /// any, has its answer sent, at most [`ANSWER_TIME`]: for a process
    /// about to end. The call may be what ends it (a posted message its
    /// window takes as its last), and its caller would be told that it
    /// failed. The caller holds no lock an answer needs.
    pub fn finish_answer(&self) {
        let (lock, cond) = &*self.answering;
        let done = cond.wait_timeout_while(lock.lock_or_recover(), ANSWER_TIME, |answering| *answering);
        if done.is_ok_and(|(_, waited)| waited.timed_out()) {
            log::warn!("this program ends without its answer to another's call");
        }
    }

    /// Whether frame handle `hwnd` is this process's.
    pub fn owns(&self, hwnd: u32) -> bool {
        crate::loader::pm_types::handle_in_slot(hwnd, self.slot)
    }
}

impl Drop for DesktopLink {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.wire.lock_or_recover().conn.shutdown();
    }
}

/// The session's starting system colours, from the program that starts the
/// desktop server ([`DesktopLink::open_with_colors`]).
pub const DESKTOP_COLORS_ENV: &str = "WARPINE_DESKTOP_COLORS";

/// Start `warpine --desktop-server <dir>`: the same program, in the same
/// environment (display, scripts, desktop size), without this process's
/// standard handles; its log goes to `WARPINE_DESKTOP_LOG` if set. It
/// starts with `colors` as the session's system colours, if given.
///
/// The session's starter starts it, so that it is in no program's sandbox
/// (ADR-0111 addendum 2027-01-02); without one this process does.
///
/// What is returned becomes true when that process has ended.
fn start_server(dir: &Path, colors: Option<Vec<u32>>) -> std::io::Result<Arc<AtomicBool>> {
    use std::process::{Command, Stdio};
    if crate::package_starter::serves() {
        let pid = crate::package_starter::start_desktop(colors.as_deref().map(crate::loader::pm_syscolor::colors_to_text).as_deref())
            .ok_or_else(|| std::io::Error::other("the session's starter started none"))?;
        let Some(server) = crate::loader::host_signal::ProcessHandle::open(pid) else { return Ok(Arc::new(AtomicBool::new(true))) };
        let ended = Arc::new(AtomicBool::new(false));
        std::thread::Builder::new().name("desktop-watch".into()).spawn({
            let ended = ended.clone();
            move || { while !server.wait_exit(WATCH_STEP) {} ended.store(true, Ordering::Release); }
        })?;
        return Ok(ended);
    }
    let exe = std::env::current_exe()?;
    let log = match std::env::var_os(DESKTOP_LOG_ENV) {
        Some(p) => Stdio::from(File::options().create(true).append(true).open(PathBuf::from(p))?),
        None => Stdio::null(),
    };
    let mut command = Command::new(exe);
    command.arg(SERVER_SWITCH).arg(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    crate::settings::start::without_run_only(&mut command);
    crate::keeper::client::Keeper::name_session(&mut command);
    match colors {
        Some(c) => command.env(DESKTOP_COLORS_ENV, crate::loader::pm_syscolor::colors_to_text(&c)),
        None => command.env_remove(DESKTOP_COLORS_ENV),
    };
    let mut child = command.spawn()?;
    let ended = Arc::new(AtomicBool::new(false));
    // Reap it whenever it ends, so it never lingers as a zombie of ours.
    std::thread::Builder::new().name("desktop-reaper".into()).spawn({
        let ended = ended.clone();
        move || { let _ = child.wait(); ended.store(true, Ordering::Release); }
    })?;
    Ok(ended)
}

/// Whether `m` means nothing once the server that sent it is gone.
fn of_its_server_only(m: &ServerMsg) -> bool {
    matches!(m, ServerMsg::Input { .. } | ServerMsg::FieldAsk { .. } | ServerMsg::InputSwitch { .. } | ServerMsg::UnreadAsk
             | ServerMsg::CloseWindows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package's process (ADR-0165 addendum): no message reaches another
    /// program's windows, sent, posted or broadcast, but for DDE's; no
    /// drag and no window text either; a confined link refuses them before
    /// anything is sent, and other calls still go.
    #[test]
    fn a_confined_link_sends_no_messages_to_other_programs() {
        const WM_USER: u32 = 0x1000;
        for msg in [1, WM_USER, 0x009F, 0x00B0] {
            for call in [WinCall::Send { msg, mp1: 0, mp2: 0 }, WinCall::Post { msg, mp1: 0, mp2: 0 },
                         WinCall::Broadcast { msg, mp1: 0, mp2: 0, fl: 0 }] {
                assert!(!call_allowed_when_confined(&call), "{call:?}");
            }
        }
        for msg in [0x00A0, 0x00A8, 0x00AF] {
            for call in [WinCall::Send { msg, mp1: 0, mp2: 0 }, WinCall::Post { msg, mp1: 0, mp2: 0 },
                         WinCall::Broadcast { msg, mp1: 0, mp2: 0, fl: 0 }] {
                assert!(call_allowed_when_confined(&call), "DDE: {call:?}");
            }
        }
        for msg in [0x032e, 0x032f, 0x032d] { // DM_DRAGOVER, DM_DROP, DM_DRAGLEAVE
            assert!(!call_allowed_when_confined(&WinCall::Drag { msg, pdinfo: 0, x: 0, y: 0 }));
        }
        assert!(!call_allowed_when_confined(&WinCall::SetText { text: "x".into() }));
        assert!(!call_allowed_when_confined(&WinCall::PostQueue { hmq: 0x3000, msg: 0x1001, mp1: 0, mp2: 0 }));
        // Code review 2026-12-06: no showing, hiding, activating,
        // minimizing, maximizing or restoring; moving and sizing stay.
        use crate::loader::constants::{SWP_HIDE, SWP_MINIMIZE, SWP_MOVE, SWP_RESTORE, SWP_SIZE};
        let pos = |fl| WinCall::SetPos { behind: 0, x: 0, y: 0, cx: 10, cy: 10, fl };
        for call in [WinCall::Show { show: false }, WinCall::Show { show: true }, WinCall::Activate,
                     pos(SWP_HIDE), pos(SWP_MINIMIZE | SWP_MOVE), pos(SWP_RESTORE)] {
            assert!(!call_allowed_when_confined(&call), "{call:?}");
        }
        assert!(call_allowed_when_confined(&pos(SWP_MOVE | SWP_SIZE)));
        assert!(call_allowed_when_confined(&WinCall::Describe) && call_allowed_when_confined(&WinCall::Children)
                && call_allowed_when_confined(&WinCall::DragTarget { x: 0, y: 0 }));
        // A package reaches the host's desktop only through the Shell (ADR-0171).
        assert!(!call_allowed_when_confined(&WinCall::InputMethods { clear: String::new() }));
        assert!(!call_allowed_when_confined(&WinCall::HostNotify { summary: "s".into(), body: String::new(), image: None, actions: Vec::new(), hwnd: 0, user: 0 }));
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let (p, _) = server.recv().unwrap().unwrap();
            assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Hello { version: PROTOCOL_VERSION }));
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 4, width: 800, height: 600, frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(),
                        None).unwrap();
            // The server is told first; the first call to arrive is the one
            // the confined link let go.
            let (p, _) = server.recv().unwrap().unwrap();
            assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Confine));
            let (p, _) = server.recv().unwrap().unwrap();
            matches!(ClientMsg::decode(&p), Ok(ClientMsg::Call { call: WinCall::Describe, .. }))
        });
        let link = DesktopLink::handshake(client).unwrap();
        link.confine();
        assert_eq!(link.begin_call(0x2_0001, WinCall::Post { msg: 1, mp1: 0, mp2: 0 }, None), None, "refused");
        // Another program's atom is not this one's to delete: refused before
        // anything is sent.
        assert_eq!(link.call(0, WinCall::AtomDelete { atom: 0xC001 }), None);
        assert!(link.begin_call(0x2_0001, WinCall::Describe, None).is_some());
        assert!(t.join().unwrap(), "only the query was sent");
    }

    #[test]
    fn the_handshake_gives_the_slot_and_messages_arrive_in_the_inbox() {
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let (p, _) = server.recv().unwrap().unwrap();
            assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Hello { version: PROTOCOL_VERSION }));
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 4, width: 800, height: 600, frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(),
                        None).unwrap();
            server.send(&ServerMsg::Flush { token: 1 }.encode(), None).unwrap();
            let (p, _) = server.recv().unwrap().unwrap();
            assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::FlushDone { token: 1 }));
            server.send(&[0xFF, 0xFF], None).unwrap(); // garbage: the link is lost
            server
        });
        let link = DesktopLink::handshake(client).unwrap();
        assert_eq!((link.slot, link.size), (4, (800, 600)));
        assert!(link.owns(5 << 20 | 0x1000) && !link.owns(0x1000));
        let deadline = Instant::now() + Duration::from_secs(5);
        while link.inbox.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(link.take(), vec![ServerMsg::Flush { token: 1 }]);
        assert!(link.send(&ClientMsg::FlushDone { token: 1 }, None));
        let _server = t.join().unwrap();
        while !link.lost() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(link.lost());
    }

    /// Code review of c390ac8f: a server of protocol 17 drops a Hello with
    /// a descriptor; the client says it may be an older Warpine's.
    #[test]
    fn a_server_closing_on_the_hello_is_named_an_older_warpines() {
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv();
            drop(server);
        });
        let err = DesktopLink::handshake(client).err().expect("no link");
        t.join().unwrap();
        assert!(err.to_string().contains("older Warpine"), "{err}");
        assert!(version_mismatch(PROTOCOL_VERSION - 1).contains("an older Warpine's"));
        assert!(version_mismatch(PROTOCOL_VERSION + 1).contains("a newer Warpine's"));
    }

    /// Code review of c390ac8f: integer atoms are no table's, so a
    /// confined program deletes them as any other does.
    #[test]
    fn integer_atoms_are_no_session_atoms() {
        use crate::loader::pm_atom::MAX_INTEGER_ATOM;
        assert_eq!(session_atom(&WinCall::AtomDelete { atom: 5 }), None);
        assert_eq!(session_atom(&WinCall::AtomDelete { atom: MAX_INTEGER_ATOM }), None);
        assert_eq!(session_atom(&WinCall::AtomDelete { atom: MAX_INTEGER_ATOM + 1 }), Some(Some(MAX_INTEGER_ATOM + 1)));
    }

    struct Echo;

    impl Responder for Echo {
        fn answer(&self, _id: u64, hwnd: u32, call: &WinCall) -> Option<WinReply> {
            match call {
                WinCall::Post { msg, .. } => Some(WinReply::Value(hwnd ^ msg)),
                WinCall::Send { .. } => None, // answered later
                _ => Some(WinReply::Failed),
            }
        }
    }

    #[test]
    fn calls_wait_for_their_answers_and_calls_made_here_are_answered() {
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 0, width: 1, height: 1, frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(),
                        None).unwrap();
            // This one calls; meanwhile another program calls this one.
            let (p, _) = server.recv().unwrap().unwrap();
            let Ok(ClientMsg::Call { id, hwnd: 0x20_1000, call: WinCall::Describe }) = ClientMsg::decode(&p) else {
                panic!("{p:?}")
            };
            server.send(&ServerMsg::Called { id: 77, hwnd: 0x10_1000, call: WinCall::Post { msg: 1, mp1: 0, mp2: 0 } }
                        .encode(), None).unwrap();
            let (p, _) = server.recv().unwrap().unwrap();
            assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Answer { id: 77, reply: WinReply::Value(0x10_1001) }));
            // A stray answer first, then the right one.
            server.send(&ServerMsg::Answered { id: id + 100, reply: WinReply::Value(1) }.encode(), None).unwrap();
            server.send(&ServerMsg::Answered { id, reply: WinReply::Value(2) }.encode(), None).unwrap();
            // A second call is not answered: the server goes away.
            let _ = server.recv().unwrap().unwrap();
            drop(server);
        });
        let link = DesktopLink::handshake(client).unwrap();
        link.set_responder(Arc::new(Echo));
        assert_eq!(link.call(0x20_1000, WinCall::Describe), Some(WinReply::Value(2)));
        let started = Instant::now();
        assert_eq!(link.call(0x20_1000, WinCall::Describe), None);
        assert!(started.elapsed() < CALL_TIMEOUT, "a lost link ends the wait at once");
        t.join().unwrap();
        assert!(link.calls.0.lock().unwrap().waiting.is_empty());
    }

    /// Answers a posted message only when told to.
    struct Slow(Mutex<std::sync::mpsc::Receiver<()>>, std::sync::mpsc::Sender<()>);

    impl Responder for Slow {
        fn answer(&self, _id: u64, _hwnd: u32, _call: &WinCall) -> Option<WinReply> {
            self.1.send(()).unwrap();
            self.0.lock().unwrap().recv().unwrap();
            Some(WinReply::Value(1))
        }
    }

    /// A program that ends because of a message another posted to it first
    /// gives its answer: the post did not fail.
    #[test]
    fn an_answer_being_given_is_sent_before_the_process_ends() {
        use std::sync::mpsc::channel;
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 0, width: 1, height: 1, frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(),
                        None).unwrap();
            server
        });
        let link = DesktopLink::handshake(client).unwrap();
        let server = t.join().unwrap();
        link.finish_answer(); // Nothing to answer: at once.
        let ((go, told), (began, begun)) = (channel(), channel());
        link.set_responder(Arc::new(Slow(Mutex::new(told), began)));
        server.send(&ServerMsg::Called { id: 7, hwnd: 0x10_1000, call: WinCall::Post { msg: 1, mp1: 0, mp2: 0 } }.encode(), None).unwrap();
        begun.recv().unwrap();
        let ends = std::thread::spawn(move || { link.finish_answer(); link });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!ends.is_finished(), "it waits for its answer");
        go.send(()).unwrap();
        let link = ends.join().unwrap();
        server.set_recv_timeout(Some(Duration::from_millis(1))).unwrap();
        let (p, _) = server.recv().expect("sent already").unwrap();
        assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Answer { id: 7, reply: WinReply::Value(1) }));
        drop(link);
    }

    /// Takes activation messages, recording them.
    struct Activations(Mutex<Vec<ServerMsg>>);

    impl Responder for Activations {
        fn answer(&self, _id: u64, _hwnd: u32, _call: &WinCall) -> Option<WinReply> {
            Some(WinReply::Failed)
        }
        fn take_activation(&self, msg: &ServerMsg) -> bool {
            self.0.lock().unwrap().push(msg.clone());
            true
        }
    }

    /// ADR-0108: Deactivate and Active, sent before the answer to a call,
    /// are taken by the time the call returns; without a responder taking
    /// them they wait in the inbox.
    #[test]
    fn activation_is_taken_before_the_answer_after_it() {
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 0, width: 1, height: 1, frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(),
                        None).unwrap();
            for _ in 0..2 {
                let (p, _) = server.recv().unwrap().unwrap();
                let Ok(ClientMsg::Call { id, call: WinCall::Activate, .. }) = ClientMsg::decode(&p) else { panic!("{p:?}") };
                server.send(&ServerMsg::Deactivate { frame: 0x10_1000, new_active: 0x20_1000, seq: 3 }.encode(), None)
                    .unwrap();
                server.send(&ServerMsg::Active { frame: 0x20_1000 }.encode(), None).unwrap();
                server.send(&ServerMsg::Answered { id, reply: WinReply::Value(1) }.encode(), None).unwrap();
            }
            server
        });
        let link = DesktopLink::handshake(client).unwrap();
        let taken = Arc::new(Activations(Mutex::new(Vec::new())));
        link.set_responder(taken.clone());
        assert_eq!(link.call(0x20_1000, WinCall::Activate), Some(WinReply::Value(1)));
        assert_eq!(*taken.0.lock().unwrap(), vec![
            ServerMsg::Deactivate { frame: 0x10_1000, new_active: 0x20_1000, seq: 3 },
            ServerMsg::Active { frame: 0x20_1000 }]);
        assert!(link.take().is_empty(), "not in the inbox as well");
        link.set_responder(Arc::new(Echo));
        assert_eq!(link.call(0x20_1000, WinCall::Activate), Some(WinReply::Value(1)));
        assert_eq!(link.take().len(), 2, "Echo takes none: the GUI thread does");
        drop(t.join().unwrap());
    }

    #[test]
    fn a_sent_message_is_answered_later_and_its_sender_woken() {
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv().unwrap(); // Hello
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 0, width: 1, height: 1, frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(),
                        None).unwrap();
            let (p, _) = server.recv().unwrap().unwrap();
            let Ok(ClientMsg::Call { id, call: WinCall::Send { msg: 5, .. }, .. }) = ClientMsg::decode(&p) else {
                panic!("{p:?}")
            };
            // Another program sends to this one: no answer from the reader.
            server.send(&ServerMsg::Called { id: 9, hwnd: 0x10_1000, call: WinCall::Send { msg: 1, mp1: 0, mp2: 0 } }
                        .encode(), None).unwrap();
            // The answer the program gives later.
            let (p, _) = server.recv().unwrap().unwrap();
            assert_eq!(ClientMsg::decode(&p), Ok(ClientMsg::Answer { id: 9, reply: WinReply::Value(42) }));
            server.send(&ServerMsg::Answered { id, reply: WinReply::Value(7) }.encode(), None).unwrap();
            server
        });
        let link = DesktopLink::handshake(client).unwrap();
        link.set_responder(Arc::new(Echo));
        let woken = Arc::new(AtomicBool::new(false));
        let w = woken.clone();
        let id = link.begin_call(0x20_1000, WinCall::Send { msg: 5, mp1: 0, mp2: 0 },
                                 Some(Arc::new(move || w.store(true, Ordering::SeqCst)))).unwrap();
        assert_eq!(link.poll_call(id), CallState::Waiting);
        assert!(link.answer(9, WinReply::Value(42)));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = CallState::Waiting;
        while state == CallState::Waiting && Instant::now() < deadline {
            state = link.wait_call(id, Duration::from_millis(100));
        }
        assert_eq!(state, CallState::Answered(WinReply::Value(7)));
        // The reader calls the waker after it has stored the answer and let
        // go of the lock, so the answer can be seen first: wait for it.
        while !woken.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(woken.load(Ordering::SeqCst), "the waker ran");
        assert_eq!(link.poll_call(id), CallState::Gone, "answered once");
        drop(t.join().unwrap());
    }

    #[test]
    fn a_wrong_version_is_refused() {
        let (client, server) = Conn::pair().unwrap();
        let t = std::thread::spawn(move || {
            let _ = server.recv();
            server.send(&ServerMsg::Welcome { version: 99, slot: 0, width: 1, height: 1, frame_ns: 16_666_667, scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
            server
        });
        assert!(DesktopLink::handshake(client).is_err());
        drop(t.join());
    }

    #[test]
    fn the_desktop_lock_is_exclusive_and_survives_removal_of_its_file() {
        let dir = std::env::temp_dir().join(format!("warpine-desk-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let held = DesktopLock::take(&dir).unwrap();
        let d2 = dir.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            let l = DesktopLock::take(&d2).unwrap();
            tx.send(()).unwrap();
            l
        });
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "waits while held");
        // The holder removes the file (as a stopping server does) and lets go.
        std::fs::remove_file(dir.join(LOCK_NAME)).unwrap();
        drop(held);
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        drop(t.join());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dead_servers_questions_are_not_answered_to_the_next() {
        assert!(of_its_server_only(&ServerMsg::FieldAsk { id: 7 }));
        assert!(of_its_server_only(&ServerMsg::InputSwitch { window: 1, on: true }));
        assert!(of_its_server_only(&ServerMsg::UnreadAsk) && of_its_server_only(&ServerMsg::CloseWindows));
        assert!(!of_its_server_only(&ServerMsg::InputMode { engine: true, on: true, mode: String::new() }), "the state, until the next says its own");
    }
}
