// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop server (ADR-0052): `warpine --desktop-server <session dir>`.
//!
//! One process per session owns the SDL desktop window. Every Warpine
//! process of the session that runs a PM program connects to it
//! (`desktop::client`), draws its frames — chrome included, as PM frame
//! controls belong to the program — into shared pixmaps and sends what it
//! shows; the server stacks the pictures of all clients (`desktop::model`)
//! and composites them (`PixmapCompositor`).
//!
//! Input is handed out in order: a pointer event to the client whose
//! picture is under the pointer (or that holds it), a key to the client of
//! the active frame. Events for a client that is still reading earlier ones
//! go to it at once, up to `MAX_IN_FLIGHT` (its own queue keeps their
//! order); an event for another client waits only while an event that can
//! move the input elsewhere — a button, a key, typed text, a drop — has not
//! been *read* (`Ack`), so a key typed after a click goes to the program
//! that click activated, as PM's strictly ordered input requires, while a
//! program that is slow to read its pointer moves and wheel turns holds up
//! no one (ADR-0160). A client that does not read its input within
//! `INPUT_STALL` is marked unresponsive and input goes past it until it
//! answers again.
//!
//! The server runs no guest code and treats every client message as
//! hostile: packets are decoded strictly (`desktop::proto`), pixmaps must be
//! sealed memfds of the announced size, a client names only its own frames,
//! and anything malformed ends that client's connection only. No client can
//! stall it (ADR-0156): it never waits to send (a client that leaves more
//! than `MAX_OUTBOX_BYTES` unread is disconnected), a connection has
//! `HANDSHAKE_TIMEOUT` to say `Hello` on a thread of its own, and a client's
//! reader stops reading while `MAX_QUEUED_MESSAGES` of its messages wait.
//!
//! Programs make calls on each other's windows through the server (phase
//! B): `Call` names a window, the server forwards it to the program the
//! window's slot names and passes the answer back (`desktop::calls`). The
//! server tells every program which frame of the session is active
//! (`Active`).
//!
//! **Packages** (code review 2026-12-08): the server knows a package's
//! processes itself, not only by their word. A client sends a descriptor
//! of its mount namespace with `Hello` (as the bus's clients do, ADR-0169
//! step 2): one other than the server's own, or none, is a package's
//! process in a namespace of its own; `Confine` marks one for good (a
//! package run without namespaces, which the server cannot tell from an
//! unconfined program). A confined client gets the rules its link keeps
//! (`client::call_allowed_when_confined`) here too: no calls that would
//! make another program act for it, no host notifications, no system
//! colours; the clipboard only while it is active; its atoms and string
//! handles bounded and its own (`desktop::services`). The pointer capture
//! goes, for every client, only to the active one or the one holding a
//! button. A confined client becomes active only by the user's press or
//! key, when another program asks it to (`WinSetActiveWindow`,
//! `SWP_ACTIVATE`, forwarded here), or once as it starts, and its capture and pop-up overlay go
//! once it is neither active nor holding a button (`desktop::model`, code
//! review of c390ac8f).
//!
//! It ends when the desktop window is closed, a GUI script says `quit` or
//! it gets SIGTERM, SIGINT or SIGHUP (every client is told to end first;
//! after a signal, at once if it has not ended within `SIGNAL_GRACE`,
//! `desktop::shutdown`), when no client connects within
//! `FIRST_CLIENT_TIMEOUT`, or `DESKTOP_LINGER` after its last client left.

mod effects;
mod overlays;
mod processes;
pub mod screen_keyboard;
mod typing;
pub(crate) use typing::FIELD_LIMIT;

use std::collections::{HashMap, HashSet, VecDeque};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use log::{info, warn};
use sdl3::event::{Event, WindowEvent};

use crate::desktop::calls::{random_start, server_answer, CallRouter, DragsUnderWay, Refusal, Route};
use crate::desktop::client::{call_allowed_when_confined, DesktopLock};
use crate::desktop::model::{DesktopModel, Effects};
use crate::desktop::services::{Namespace, Services};
use crate::desktop::pixmap::SharedPixmap;
use crate::desktop::proto::{Area, ClientMsg, Input, InputWant, Pointer, ServerMsg, WinCall, WinReply, PROTOCOL_VERSION, SERVER_ADDRESS};
use crate::desktop::state::{HeldBy, Known, SessionState};
use crate::desktop::transport::{own_uid, Conn, Listener, SOCKET_NAME};
use crate::loader::pm_types::{handle_in_slot, MAX_HANDLE_SLOTS};
use crate::loader::session_threads::{may_run, proc_start_time, Identity};
use crate::loader::kbd_layout::Layout;
use crate::loader::locale::Os2Locale;
use crate::settings::locale_names::{Said, MAX_SAID};
use crate::loader::MutexExt;

use super::damage::{Damage, Rect};
use crate::input::proto::{Bar, ChoiceMsg, Methods};
use super::desktop_events::{is_mouse, is_touch, to_input, SYSTEM_POINTERS};
use super::gui_script::{self, GuiScript};
use super::message::GuiWake;
use super::pointer::{HostPointer, PointerImage, PointerShape, SystemPointer};
use super::sdl_renderer::compositor::{CompositorKind, PixmapCompositor, Placed};
use super::sdl_renderer::{driver_can_wait, is_host_input, is_wake_event, script_input_to_event, WakeEvent};

/// How long the server stays after its last client left (a parent that ends
/// right after starting a child must not take the desktop down).
pub const DESKTOP_LINGER: Duration = Duration::from_secs(2);
/// How long a new server waits for its first client.
pub const FIRST_CLIENT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a client may take to read an input event before input goes
/// past it (Warpine's choice, ADR-0052).
pub const INPUT_STALL: Duration = Duration::from_secs(5);
/// How long a click, key or text a client once found stalled has not read
/// yet holds up the input of the others (ADR-0160 addendum, round four):
/// past it the others' input goes on while that client catches up, rather
/// than all of them waiting for `INPUT_STALL` again at each of its clicks.
/// A client never found stalled keeps the strict order. Warpine's choice,
/// unverified.
pub const ORDER_HOLD: Duration = Duration::from_secs(1);
/// The most calls about input methods one client may have unanswered.
const MAX_INPUT_CALLS: usize = 4;
/// Most input events one client may have unread before more for it wait
/// (ADR-0160).
const MAX_IN_FLIGHT: usize = 64;
/// How long a script waits for the first engine, which has as long to start
/// (ADR-0215).
const ENGINE_START: Duration = Duration::from_secs(20);
/// How long clients have to end after `Quit`.
const QUIT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a server has after SIGTERM / SIGINT / SIGHUP to end by itself
/// (its clients told to end, `QUIT_TIMEOUT`) before it is ended at once,
/// as when it is blocked in SDL (`desktop::shutdown`).
pub const SIGNAL_GRACE: Duration = Duration::from_secs(7);
/// How long a scripted `dump` waits for input to be read and pictures sent.
const DUMP_TIMEOUT: Duration = Duration::from_secs(3);
/// Most pixmaps one client may hold.
const MAX_CLIENT_PIXMAPS: usize = 1024;
/// Most bytes of pixmaps one client may have mapped in the server (code
/// review 2026-12-04: 1024 of the largest were 256 GB of address space).
const MAX_CLIENT_PIXMAP_BYTES: u64 = 4 << 30;
/// Longest wait without anything to do.
const IDLE_WAIT: Duration = Duration::from_millis(100);
/// How long a new connection has to send `Hello` (ADR-0156).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Most connections in their handshake at once (ADR-0156).
const MAX_HANDSHAKES: usize = 16;
/// Most bytes of messages a client may leave unread before it is
/// disconnected (ADR-0156).
const MAX_OUTBOX_BYTES: usize = 8 << 20;
/// Most messages of one client waiting for the main thread; its reader
/// stops reading until they are handled (ADR-0156).
const MAX_QUEUED_MESSAGES: usize = 256;
/// How often to retry sending to a client whose queue was full.
const OUTBOX_RETRY: Duration = Duration::from_millis(5);
/// How long the acceptor pauses after `accept` ran out of resources.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// Most client messages handled in one pass of the main loop, so that
/// clients keeping their queues full cannot stop input, compositing and
/// the other clients' outboxes (code review 2026-12-04).
const MAX_MESSAGES_PER_PASS: usize = 512;
/// Most damaged areas kept for the next composite; past this the whole
/// desktop is redrawn instead.
const MAX_PENDING_DAMAGE: usize = 256;

/// How often the server's record may be written (ADR-0224), but for a
/// client's coming or going and a new handle, which are in it at once. A
/// change made just after a write waits for the next pass of the loop, at
/// most `IDLE_WAIT`.
const STATE_PERIOD: Duration = Duration::from_millis(20);
/// The most of its time a server spends on its record, but for quick ones
/// (`STATE_QUICK`): one part in this.
const STATE_SHARE: u32 = 20;
/// A record that took no longer to write is written before a handle is
/// given out; a larger one keeps to its pace.
const STATE_QUICK: Duration = Duration::from_millis(1);
/// How often a server looks whether the programs it waits for still run.
const RETURNING_PERIOD: Duration = Duration::from_secs(1);

/// The clock of the server's record: milliseconds since the host started,
/// time asleep counted (`/proc/uptime`), which nobody sets.
fn state_clock() -> u64 {
    std::fs::read_to_string("/proc/uptime").ok()
        .and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok())
        .map_or(0, |s| (s * 1000.0) as u64)
}

/// The slots in use, and those that wait for the programs of a server that
/// died (ADR-0224).
#[derive(Debug, Default)]
struct Slots {
    used: std::collections::BTreeSet<u32>,
    returning: HashMap<u32, Known>,
    /// Back, but not among the server's clients yet: in its record still.
    arriving: HashMap<u32, Known>,
}

impl Slots {
    /// The slot of a client that says `Hello`: the lowest free one, or for
    /// a program that comes back its own, if it is the process that had it.
    fn give(&mut self, rejoin: Option<u32>, who: Option<Identity>) -> Option<(u32, Option<Known>)> {
        let known = match rejoin {
            Some(slot) => {
                let k = *self.returning.get(&slot)?;
                if who != Some(Identity { pid: k.pid, start: k.start }) { return None; }
                self.returning.remove(&slot);
                self.arriving.insert(slot, k);
                Some(k)
            }
            None => None,
        };
        let slot = match known {
            Some(k) => k.slot,
            None => (0..MAX_HANDLE_SLOTS).find(|s| !self.used.contains(s) && !self.returning.contains_key(s))?,
        };
        self.used.insert(slot);
        Some((slot, known))
    }
}

/// Who a client is, as its handshake told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Peer {
    slot: u32,
    /// Its mount namespace, when it sent a descriptor of it.
    namespace: Option<Namespace>,
    /// Its process.
    process: Option<Identity>,
    /// What the record knew of it, when it came back.
    known: Option<Known>,
}

/// What the connection threads tell the main thread.
enum Incoming {
    /// A client said `Hello`.
    Connected { peer: Peer, conn: Arc<Conn> },
    /// A message; `credit` goes back to the reader once it is handled.
    Message { slot: u32, msg: ClientMsg, fd: Option<OwnedFd>, credit: Arc<Credit> },
    /// The reader ended. Its slot is free again only after this, so a new
    /// client never takes a slot an old reader still reports for.
    Gone { slot: u32 },
    /// The host's notification service answered client `slot`'s
    /// `HostNotify` call `id` with return code `rc` (ADR-0171); `watch`:
    /// the host's id for it, with the window, value and action keys its
    /// events go to (ADR-0171 addendum).
    Notified { slot: u32, id: u32, rc: u32, watch: Option<(u32, NoteTarget, Vec<String>)> },
    /// An event of a notification on the host (ADR-0171 addendum).
    HostEvent(crate::hostbus::NoteEvent),
    /// The link to the input service, a new one for each (ADR-0215).
    InputLink(u32, Arc<crate::input::client::Link>),
    InputSays(u32, crate::input::proto::ServiceMsg),
    InputGone(u32),
    /// The launcher tells of the user's input methods (stage 5).
    InputChoice(crate::input::proto::ChoiceMsg),
    /// Their launcher ended: none until the next desktop.
    InputOver,
    /// Process keeper number so listed the processes, or ended (ADR-0231).
    Processes(u32, Option<Vec<crate::keeper::proto::Row>>),
    /// The package starter has another process keeper, or none.
    Keeper(Option<crate::keeper::client::Keeper>),
}

/// Where a notification's events go: the client's slot, its window and
/// its value (ADR-0171 addendum).
type NoteTarget = (u32, u32, u64);
/// A `HostNotify` call the worker carries out: the client's slot and call
/// id, where its events go (window 0: nowhere) and its action keys.
type NoteJob = (u32, u32, NoteTarget, Vec<String>);

/// How old the server's copy of the host clipboard may be before a
/// program's `ClipboardGet` reads it again, once the host sends clipboard
/// events (Warpine's own; round eight R4).
const CLIPBOARD_REREAD: Duration = Duration::from_secs(1);

/// How soon after the server set the host clipboard a clipboard event is
/// taken for that set's echo, not an outside change (Warpine's own;
/// round nine P4).
const CLIPBOARD_ECHO: Duration = Duration::from_millis(500);

/// At most this many of the server's own sets wait for their echo.
const MAX_CLIPBOARD_ECHOES: u32 = 4;

/// What the server knows of the host's clipboard events (round nine P4):
/// its own sets come back as events too, so only an event no set of its
/// own explains shows that the host reports outside changes; until one
/// has, every program's `ClipboardGet` reads the host again.
#[derive(Debug)]
struct ClipboardWatch {
    /// The last read of the host's text.
    read: Instant,
    /// Whether the host has reported a change that was not the server's.
    outside: bool,
    /// The server's own sets whose echo has not come, and the last one's
    /// time.
    echoes: u32,
    last_set: Instant,
    /// The text that was on the clipboard when a program emptied it.
    emptied: Option<String>,
}

impl ClipboardWatch {
    fn new(now: Instant) -> Self {
        ClipboardWatch { read: now, outside: false, echoes: 0, last_set: now, emptied: None }
    }

    /// The server set the host's clipboard.
    fn set_by_us(&mut self, now: Instant) {
        self.echoes = (self.echoes + 1).min(MAX_CLIPBOARD_ECHOES);
        self.last_set = now;
    }

    /// A program put `new` where `old` was.
    fn replaced(&mut self, old: String, new: &str) {
        if !new.is_empty() { self.emptied = None; } else if !old.is_empty() { self.emptied = Some(old); }
    }

    /// Whether the host's `text` is the one a program took away: a clipboard
    /// manager that suffers no empty clipboard puts it back. That is nobody's
    /// new copy, and what the program put there besides stays (release review
    /// of 0.8.0).
    fn is_put_back(&mut self, text: &str) -> bool { self.emptied.take().is_some_and(|t| t == text) }

    /// The host sent a clipboard event: an echo of the server's own set,
    /// when one is due, else an outside change.
    fn event(&mut self, now: Instant) {
        if self.echoes > 0 && now.duration_since(self.last_set) < CLIPBOARD_ECHO {
            self.echoes -= 1;
        } else {
            self.echoes = 0;
            self.outside = true;
        }
    }

    /// The host's text was read.
    fn was_read(&mut self, now: Instant) { self.read = now; }

    /// Whether a program's `ClipboardGet` reads the host again: always
    /// until the host has reported an outside change, then only when the
    /// last read is older than [`CLIPBOARD_REREAD`].
    fn reread(&self, now: Instant) -> bool {
        !self.outside || now.duration_since(self.read) >= CLIPBOARD_REREAD
    }
}

/// How often the session's clipboard text and metafile have changed (round
/// ten K2): a program reads a format again only when its serial is not
/// the one it last set or read. Never 0, which a program's "never read"
/// is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClipboardSerials {
    text: u32,
    metafile: u32,
}

impl Default for ClipboardSerials {
    fn default() -> Self { ClipboardSerials { text: 1, metafile: 1 } }
}

impl ClipboardSerials {
    fn reply(&self) -> WinReply { WinReply::Serials { text: self.text, metafile: self.metafile } }
}

/// The serial after `s`: one more, past `u32::MAX` back to 1, never 0.
fn next_serial(s: u32) -> u32 {
    s.checked_add(1).unwrap_or(1)
}

/// How many of one client's messages wait for the main thread: its reader
/// stops at `MAX_QUEUED_MESSAGES` until the main thread catches up.
#[derive(Default)]
struct Credit {
    queued: Mutex<usize>,
    freed: Condvar,
}

impl Credit {
    /// Wait for room for one more message.
    fn take(&self) {
        let mut n = self.queued.lock_or_recover();
        while *n >= MAX_QUEUED_MESSAGES {
            n = self.freed.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
    }

    /// One message was handled.
    fn give(&self) {
        let mut n = self.queued.lock_or_recover();
        *n = n.saturating_sub(1);
        self.freed.notify_one();
    }
}

struct Client {
    conn: Arc<Conn>,
    /// Its mount namespace, when it sent one.
    namespace: Option<Namespace>,
    /// Its process, for the record (ADR-0224).
    process: Option<Identity>,
    /// Came back from a server that died (ADR-0224): it was sent that
    /// one's colours and locale, so it is told its own change of them too,
    /// which may have been made before.
    returned: bool,
    /// A package's process (module comment).
    confined: bool,
    /// Shared with the effects, which keep a closed frame's a while longer.
    pixmaps: HashMap<u32, Arc<SharedPixmap>>,
    /// Did not read an input event within `INPUT_STALL`.
    unresponsive: bool,
    /// What its focused control takes (`ClientMsg::TextKind`).
    text_kind: crate::desktop::proto::TextKind,
    /// It makes input method calls: what it was told last of the input
    /// method (engine, on, mode), if anything.
    input_mode: Option<Option<(bool, bool, String)>>,
    /// How long it had left messages unread when it said last, and since
    /// when it is asked and has not said (ADR-0231).
    unread: Duration,
    unread_asked: Option<Instant>,
    /// Messages the client's queue had no room for yet, oldest first.
    outbox: RefCell<Outbox>,
}

#[derive(Default)]
struct Outbox {
    packets: VecDeque<Vec<u8>>,
    bytes: usize,
    /// Left more than `MAX_OUTBOX_BYTES` unread, or the connection failed.
    dead: bool,
}

impl Client {
    fn new(conn: Arc<Conn>, peer: Peer, confined: bool) -> Client {
        Client { conn, namespace: peer.namespace, process: peer.process, returned: peer.known.is_some(), confined, pixmaps: HashMap::new(), unresponsive: false, outbox: Default::default(),
                 text_kind: Default::default(), input_mode: None, unread: Duration::ZERO, unread_asked: None }
    }

    /// Send `m` without waiting (ADR-0156): what the client's queue has no
    /// room for waits in the outbox; a client that leaves too much unread
    /// is disconnected.
    fn send(&self, m: &ServerMsg) {
        let packet = m.encode();
        let mut ob = self.outbox.borrow_mut();
        if ob.dead { return; }
        if ob.packets.is_empty() {
            match self.conn.try_send(&packet) {
                Ok(true) => return,
                Ok(false) => {}
                Err(_) => { drop(ob); self.kill(); return; }
            }
        }
        ob.bytes += packet.len();
        ob.packets.push_back(packet);
        if ob.bytes > MAX_OUTBOX_BYTES {
            warn!("[desktop] a client left {} bytes unread; disconnecting it", ob.bytes);
            drop(ob);
            self.kill();
        }
    }

    /// Send what waits in the outbox, as far as the client's queue takes it.
    fn flush(&self) {
        let mut ob = self.outbox.borrow_mut();
        while let Some(p) = ob.packets.front() {
            match self.conn.try_send(p) {
                Ok(true) => {
                    let n = p.len();
                    ob.packets.pop_front();
                    ob.bytes -= n;
                }
                Ok(false) => return,
                Err(_) => { drop(ob); self.kill(); return; }
            }
        }
    }

    fn pending(&self) -> bool {
        let ob = self.outbox.borrow();
        !ob.dead && !ob.packets.is_empty()
    }

    /// End the connection: its reader sees the end and reports `Gone`.
    fn kill(&self) {
        let mut ob = self.outbox.borrow_mut();
        ob.dead = true;
        ob.packets.clear();
        ob.bytes = 0;
        self.conn.shutdown();
    }
}

/// A scripted `dump` in progress.
struct Dump {
    path: PathBuf,
    /// `pdump`: the pointer drawn in at this place.
    pointer: Option<(i32, i32)>,
    deadline: Instant,
    /// The flush sent once input is drained: its token and the clients
    /// that have not answered.
    flush: Option<(u64, HashSet<u32>)>,
}

/// The service the desktop server offers on the session's bus, its object
/// and its signal when the system colours change (ADR-0166 step 4,
/// `sdk/include/wrpsvc.idl`).
const SETTINGS_SERVICE: &str = "org.warpine.Settings";
const SETTINGS_PATH: &str = "/org/warpine/Settings";
const SETTINGS_COLORS_CHANGED: &str = "ColorsChanged";
const SETTINGS_COUNTRY_CHANGED: &str = "CountryChanged";
const SETTINGS_LOCALE_CHANGED: &str = "LocaleChanged";
const _: () = assert!(MAX_SAID <= crate::desktop::proto::MAX_NAME, "a locale's text is sent whole");

/// Run the desktop server for session directory `dir`; returns the exit code.
/// `input`: the input methods' launcher, started before this process was
/// confined (ADR-0215), and `keeper`: the process keeper, as well (ADR-0231). `locale`: the
/// session's as drive C has it, read before that too.
pub fn run(dir: &Path, input: Option<crate::input::client::Launched>, keeper: Option<crate::keeper::client::Keeper>, locale: Os2Locale, layout: &'static Layout) -> i32 {
    match Server::start(dir, input, locale, layout) {
        Ok(mut s) => {
            s.set_keeper(keeper);
            s.run()
        }
        Err(e) => {
            eprintln!("warpine: desktop server cannot start: {e}");
            1
        }
    }
}

struct Server {
    dir: PathBuf,
    listener: Arc<Listener>,
    rx: Receiver<Incoming>,
    wake: Arc<GuiWake>,
    native_wait: bool,
    video: sdl3::VideoSubsystem,
    pump: sdl3::EventPump,
    mouse: sdl3::mouse::MouseUtil,
    pointer: HostPointer,
    /// Each client's pointer, and the client the pointer is with.
    owners: PointerOwners,
    comp: PixmapCompositor,
    /// Timing of composites, presents and input (`RUST_LOG=warpine::gui=debug`).
    stats: crate::gui::frame_stats::FrameStats,
    clients: HashMap<u32, Client>,
    model: DesktopModel,
    /// Calls on other programs' windows in flight.
    calls: CallRouter,
    /// The drags between programs, ended here for a program that goes.
    drags: DragsUnderWay,
    /// The session's switch list and system atom table (ADR-0056).
    services: Services,
    /// The active frame last announced to the clients.
    announced_active: u32,
    /// The system-modal window the programs were told of.
    announced_modal: u32,
    /// What the host's input method was last told the focused control
    /// takes: the active client's (ADR-0197 addendum 2026-12-16).
    text_kind: crate::desktop::proto::TextKind,
    /// The fingers on the screen (ADR-0240).
    touch: super::touch::Touch,
    /// Keys through the input service, and the link to it (ADR-0215).
    typing: typing::Typing,
    overlays: overlays::Overlays,
    processes: processes::serve::Processes,
    /// The on-screen keyboard (ADR-0215 stage 7), and what the engine's keys
    /// are labelled with.
    screen_keyboard: screen_keyboard::Panel,
    /// The text cursor's line on the desktop and where it is in it, where
    /// the host's input method shows its list.
    hosts_list_at: Option<(Area, i32)>,
    engine_labels: String,
    /// With its number: what an earlier one said still comes after it.
    input_service: Option<(u32, Arc<crate::input::client::Link>)>,
    /// The launcher, the user's input methods, and the programs' calls about
    /// them that it has not answered: (slot, call id) by its number.
    input_launcher: Option<crate::input::client::Asker>,
    /// The one the last desktop server left in use, until the launcher has
    /// said what is: the record names it, should this server die too.
    method_left: Option<String>,
    methods: crate::input::proto::Methods,
    input_calls: HashMap<u32, (u32, u32)>,
    /// Until when the first engine may take to start: a script waits for it.
    engine_due: Option<Instant>,
    /// The last input after which a program is asked what it takes, for
    /// the input bar: program, token.
    look_after: Option<(u32, u64)>,
    /// The work area last told the clients (ADR-0192).
    work_area: Option<((i32, i32, u32, u32), u32)>,
    queue: VecDeque<Input>,
    /// Where the pointer last was (desktop coordinates): host files are
    /// dropped there (SDL's drop events carry no position here).
    last_pointer: (i32, i32),
    /// Host files of a drop not complete yet (`DropFile` … `DropComplete`).
    dropped: Vec<String>,
    /// Input events sent and not read yet (ADR-0160).
    in_flight: InFlight,
    next_token: u64,
    damage: Vec<Area>,
    full: bool,
    /// What darkens the desktop under a system-modal box, while one shows.
    veil: Option<overlays::Veil>,
    /// And the box it lies under.
    veiled_for: Option<(u32, u32)>,
    /// The windows' effects (ADR-0216); `None` when they are off.
    effects: Option<effects::ServerEffects>,
    /// Whether they are to be on, while the host is asked.
    motion: super::motion::Motion,
    /// Client messages were left for the next pass.
    backlog: bool,
    /// When the next composite is due, and the display's frame period that
    /// paces them.
    next_frame: Instant,
    frame_period: Duration,
    clipboard: String,
    /// The session's clipboard metafile in its stored form, as a program
    /// gave it (ADR-0212 step 4); empty for none. Never on the host's
    /// clipboard: no host program reads Warpine's metafiles.
    clipboard_metafile: Vec<u8>,
    /// How often the session's clipboard text and metafile changed
    /// (round ten K2), each raised by its own sets and by an empty.
    clipboard_serials: ClipboardSerials,
    /// The host clipboard's reads and events (`ClipboardWatch`): once the
    /// host has reported an outside change, a program's `ClipboardGet`
    /// reads the host's text again only when the last read is older than
    /// [`CLIPBOARD_REREAD`] (round eight R4: X11 can make the read wait,
    /// on the server's main loop).
    clipboard_watch: ClipboardWatch,
    /// The session's system colours (ADR-0154): what programs set with
    /// `WinSetSysColors`; the desktop is drawn in `SYSCLR_BACKGROUND`.
    sys_colors: crate::loader::pm_syscolor::SysColorTable,
    /// The session's locale, once a program changed it
    /// (`WrpSetSessionLocale`, ADR-0233): given to every program that
    /// connects after.
    locale: Option<Said>,
    /// What it was as this server started.
    first_locale: Os2Locale,
    /// The link that owns `org.warpine.Settings` on the session's bus
    /// (ADR-0166 step 4), made when a setting first changes while a
    /// broker runs.
    settings_bus: Option<std::sync::Arc<crate::bus::client::BusLink>>,
    /// Where the notifications worker reports (ADR-0171).
    tx: Sender<Incoming>,
    /// Shows notifications on the host's desktop, started at the first.
    notifier: Option<crate::hostbus::notifier::Notifier<NoteJob>>,
    /// The `HostNotify` calls it has not answered: (slot, call id).
    notifying: HashSet<(u32, u32)>,
    /// The notifications whose events clients wait for, and whether the
    /// thread hearing the host's events runs (ADR-0171 addendum).
    watched: crate::hostbus::notifier::Watched<NoteTarget>,
    hearing: bool,
    script: Option<GuiScript>,
    /// Scripted input due while a dump waits.
    script_backlog: VecDeque<gui_script::Input>,
    dump: Option<Dump>,
    quitting: Option<Instant>,
    started: Instant,
    ever_connected: bool,
    last_gone: Option<Instant>,
    slots: Arc<Mutex<Slots>>,
    /// When the record is looked at again, and as it was last written
    /// (`None`: there is none).
    state_due: Instant,
    /// How long that took last.
    state_took: Duration,
    state: Option<Vec<u8>>,
    /// The deaths it remembers, and when the GUI script began.
    deaths: Vec<u64>,
    script_began: u64,
    /// When to look again whether the programs waited for still run.
    returning_due: Instant,
}

impl Server {
    /// Signal `member` of `org.warpine.Settings` on the session's bus
    /// (ADR-0166 step 4): joined at the first change while a broker runs
    /// (this process starts none: its seccomp role refuses `exec`), owning
    /// the service's name; nothing when no broker runs, as then nobody
    /// listens.
    fn settings_signal(&mut self, member: &str) {
        use crate::bus::{client::{BusLink, Outcome}, proto::{self, Args, ClientMsg}};
        if self.settings_bus.as_ref().is_none_or(|l| l.lost()) {
            self.settings_bus = BusLink::join(&self.dir).ok().filter(|l| {
                l.request(|serial| ClientMsg::RequestName { serial, name: SETTINGS_SERVICE.into() }) == Outcome::Done(proto::DONE_OK)
            });
        }
        if let Some(l) = &self.settings_bus {
            l.send(&ClientMsg::Emit { path: SETTINGS_PATH.into(), interface: SETTINGS_SERVICE.into(), member: member.into(), args: Args::none() });
        }
    }

    fn start(dir: &Path, input: Option<crate::input::client::Launched>, first_locale: Os2Locale, layout: &'static Layout) -> std::io::Result<Server> {
        // A server that died left what its programs need (ADR-0224). This one
        // is started under the desktop lock, so no other writes it.
        let clock = state_clock();
        let left = SessionState::left_in(dir, clock, |k| may_run(Identity { pid: k.pid, start: k.start }));
        // That death is written down before anything can end this server
        // too, else servers that die as they start are never counted.
        if !left.as_ref().is_some_and(|s| SessionState::keep_in(dir, &s.encode()).is_ok()) {
            SessionState::remove_from(dir);
        }
        let listener = Arc::new(Listener::bind(dir)?);
        crate::desktop::shutdown::own_socket(&dir.join(SOCKET_NAME));
        // The end signals are Warpine's (`desktop::shutdown`): SDL's handlers
        // would only queue a quit event.
        sdl3::hint::set("SDL_NO_SIGNAL_HANDLERS", "1");
        super::desktop_events::take_fingers_from_sdl();
        let opens = screen_keyboard::Opens::from_env();
        // One keyboard on the screen is enough.
        if opens != screen_keyboard::Opens::Never { sdl3::hint::set("SDL_ENABLE_SCREEN_KEYBOARD", "0"); }
        let sdl = sdl3::init().map_err(std::io::Error::other)?;
        let video = sdl.video().map_err(std::io::Error::other)?;
        info!("desktop server: SDL video driver {}", video.current_video_driver());
        let event = sdl.event().map_err(std::io::Error::other)?;
        let pump = sdl.event_pump().map_err(std::io::Error::other)?;
        let (w, h) = left.as_ref().map(|s| s.size).filter(|s| *s != (0, 0))
            .unwrap_or_else(crate::loader::constants::desktop_size);
        // On a real display, the pixmaps' textures drawn on the GPU
        // (ADR-0161), presents synchronised with it; on the headless
        // drivers, or with WARPINE_COMPOSITOR=software, the CPU path
        // (`layered` asks for textures there too, as the tests do).
        let real_display = driver_can_wait(video.current_video_driver());
        let requested = std::env::var(crate::gui::sdl_renderer::compositor::COMPOSITOR_ENV).ok();
        let kind = CompositorKind::choose(requested.as_deref(), real_display);
        let vsync = real_display && kind == CompositorKind::Layered;
        // The session's scales (ADR-0159), from the display the server starts
        // on, fixed before its window is made at that scale.
        let content = video.get_primary_display().and_then(|d| d.get_content_scale()).ok();
        // (a dead server's: the programs' pictures are drawn at it).
        let scale = left.as_ref().and_then(|s| crate::gui::scale::SessionScale::from_milli(s.scale.0, s.scale.1))
            .unwrap_or_else(|| crate::gui::scale::SessionScale::from_env(content));
        crate::gui::scale::set_active(scale);
        let (dp, sp) = scale.to_milli();
        SCALE_MILLI.store(dp, Ordering::Relaxed);
        TEXT_SCALE_MILLI.store(sp, Ordering::Relaxed);
        info!("desktop server: session scale {}x, text {}x (the desktop presented at it; ADR-0159)", scale.dp, scale.sp);
        let comp = PixmapCompositor::new(&video, w, h, kind, vsync);
        video.text_input().start(comp.window());
        let native_wait = driver_can_wait(video.current_video_driver())
            && event.register_custom_event::<WakeEvent>().is_ok();
        let wake = Arc::new(GuiWake::default());
        if native_wait {
            let sender = event.event_sender();
            wake.set_hook(Box::new(move || { let _ = sender.push_custom_event(WakeEvent); }));
        }
        let on_signal = wake.clone();
        crate::desktop::shutdown::set_wake(Box::new(move || on_signal.wake()));
        // The desktop mode of the window's display (a window not in full
        // screen has no mode of its own). Stored before any client is
        // welcomed, as `Welcome` carries it (code review 2026-12-04).
        let refresh = comp.window().get_display().and_then(|d| d.get_mode()).ok().map(|m| m.refresh_rate);
        let frame_period = crate::gui::pacing::frame_period(refresh);
        FRAME_NS.store(crate::gui::pacing::period_ns(frame_period), Ordering::Relaxed);
        info!("desktop server: display refresh {refresh:?} Hz, a composite every {frame_period:?}");

        let (tx, rx) = std::sync::mpsc::channel();
        let slots = Arc::new(Mutex::new(Slots::default()));
        if let Some(s) = &left {
            slots.lock_or_recover().returning = s.clients.iter().map(|k| (k.slot, *k)).collect();
        }
        // Known before any client is (module comment).
        if own_namespace().is_none() {
            warn!("[desktop] this process's mount namespace cannot be read: packages are known only by `Confine`");
        }
        let mut script = GuiScript::from_env();
        let script_began = left.as_ref().map_or(0, |s| s.script_began);
        if let Some(s) = script.as_mut().filter(|_| script_began != 0) {
            s.go_on(Duration::from_millis(clock.saturating_sub(script_began)));
        }
        if script.is_some() {
            info!("[desktop] GUI script active: host mouse and keyboard input is ignored");
        }
        let mut motion = super::motion::Motion::from_env();
        let animated = motion.decided() == Some(true);
        let stepped = script.as_ref().is_some_and(GuiScript::steps_effects);
        let now = Instant::now();
        let mut stats = crate::gui::frame_stats::FrameStats::new(now);
        stats.set_refresh_rate(refresh);
        let mut model = DesktopModel::new();
        model.set_screen(w, h);
        let mut services = Services::new();
        let mut serials = ClipboardSerials::default();
        if let Some(s) = &left {
            warn!("[desktop] the last server died: its {} programs may come back", s.clients.len());
            model.restore(&s.stacking, s.active);
            for k in s.clients.iter().filter(|k| k.confined) { model.confine(k.slot); }
            let own = own_namespace();
            services = Services::restored(&s.tables, s.clients.iter().filter(|k| k.confined)
                .map(|k| (k.slot, k.namespace.filter(|_| peer_confined(own, k.namespace)))));
            // What was on the clipboard went with it: every reader looks
            // again.
            serials = ClipboardSerials { text: next_serial(s.clipboard.0), metafile: next_serial(s.clipboard.1) };
        }
        let mut screen_keyboard = screen_keyboard::Panel::new(opens, layout);
        screen_keyboard.resized((w as i32, h as i32));
        let mut typing = typing::Typing::default();
        // Its lower half is as random.
        typing.number_from(random_start() as u32);
        if let Some(s) = &left { typing.restore(s.input_off, &s.input_on); typing.restore_bar(s.input_bar); }
        spawn_acceptor(listener.clone(), tx.clone(), slots.clone(), wake.clone())?;
        let mut server = Server {
            dir: dir.to_path_buf(), listener, rx, wake, native_wait,
            mouse: sdl.mouse(), pointer: HostPointer::new(sdl.mouse()), owners: PointerOwners::default(),
            video, pump, comp, stats,
            clients: HashMap::new(), model, calls: CallRouter::new(), drags: Default::default(), services, announced_active: left.as_ref().map_or(0, |s| s.active), announced_modal: 0, text_kind: Default::default(), typing, touch: Default::default(), overlays: Default::default(), processes: Default::default(), screen_keyboard, hosts_list_at: None, engine_labels: String::new(), input_service: None, engine_due: None, look_after: None, input_launcher: None, method_left: None, methods: Default::default(), input_calls: HashMap::new(), work_area: None,
            queue: VecDeque::new(), last_pointer: (0, 0), dropped: Vec::new(), in_flight: InFlight::default(),
            next_token: random_start(), damage: Vec::new(), full: true, veil: None, veiled_for: None, effects: animated.then(|| effects::ServerEffects::new(stepped)), motion, backlog: false,
            next_frame: now, frame_period,
            clipboard: String::new(), clipboard_metafile: Vec::new(), clipboard_serials: serials, clipboard_watch: ClipboardWatch::new(now), sys_colors: Default::default(), first_locale, locale: left.as_ref().and_then(|s| Said::parse(s.locale.as_ref()?)), settings_bus: None, tx, notifier: None, notifying: HashSet::new(), watched: Default::default(), hearing: false, script, script_backlog: VecDeque::new(), dump: None, quitting: None,
            started: now, ever_connected: false, last_gone: None,
            slots, state_due: now, state_took: Duration::ZERO, state: None, deaths: left.as_ref().map(|s| s.deaths.clone()).unwrap_or_default(),
            script_began, returning_due: now,
        };
        if let Some(launched) = input {
            server.set_methods(launched.methods().clone());
            let asker = launched.asker();
            // The one the last desktop server left in use (ADR-0224).
            if let Some(id) = left.as_ref().map(|s| &s.input_method).filter(|id| !id.is_empty()) {
                let _ = asker.ask(&ChoiceMsg::Use { id: id.clone() });
                server.method_left = Some(id.clone());
            }
            server.input_launcher = Some(asker);
            spawn_input_reader(launched, server.tx.clone(), server.wake.clone())?;
        }
        server.speak();
        match left {
            Some(s) => if let Some(colors) = s.colors { server.set_colors(&colors); },
            None => server.take_starting_colors(),
        }
        Ok(server)
    }

    /// Show the server's own texts in the session's languages (ADR-0237).
    fn speak(&mut self) {
        let now = self.locale.clone().map(|said| self.first_locale.with_session(said));
        let locale = now.as_ref().unwrap_or(&self.first_locale);
        crate::gui::font::set_user_region(locale.han_region());
        crate::texts::speak(locale.languages());
        self.processes.manager.dirty = true;
    }

    /// The session's system colours at the start.
    fn set_colors(&mut self, colors: &[u32]) {
        self.sys_colors.set_all(colors);
        let background = self.sys_colors.get(crate::loader::constants::SYSCLR_BACKGROUND);
        if background.is_some_and(super::sdl_renderer::set_desktop_bg) { self.full = true; }
    }

    /// What the next server needs, should this one die (ADR-0224).
    fn session_state(&self) -> SessionState {
        // The programs that have not come back yet are still its clients.
        let mut clients: Vec<Known> = {
            let slots = self.slots.lock_or_recover();
            slots.returning.values().chain(slots.arriving.values()).filter(|k| !self.clients.contains_key(&k.slot)).copied().collect()
        };
        clients.extend(self.clients.iter().filter_map(|(&slot, c)| {
            c.process.map(|p| Known { slot, pid: p.pid, start: p.start, confined: c.confined, namespace: c.namespace })
        }));
        clients.sort_unstable_by_key(|k| k.slot);
        let known = |slot: u32| clients.binary_search_by_key(&slot, |k| k.slot).is_ok();
        let framed = |f: &u32| crate::loader::pm_types::handle_slot(*f).is_some_and(known);
        let mut tables = self.services.tables();
        tables.switches.retain(|(owner, ..)| known(*owner));
        tables.held.retain(|h| clients.iter().any(|c| c.confined && match h.by {
            HeldBy::Package(ns) => c.namespace == Some(ns),
            HeldBy::Client(slot) => c.slot == slot,
        }));
        let mut stacking = self.model.stacking();
        stacking.reverse();
        stacking.retain(framed);
        let (input_off, mut input_on) = self.typing.switches();
        input_on.retain(|(slot, _)| known(*slot));
        SessionState {
            input_method: self.method_left.clone().or_else(|| self.methods.list.get(self.methods.current).map(|m| m.id.clone())).unwrap_or_default(),
            input_bar: self.typing.dragged(),
            input_off, input_on, deaths: self.deaths.clone(), script_began: self.script_began,
            scale: (SCALE_MILLI.load(Ordering::Relaxed), TEXT_SCALE_MILLI.load(Ordering::Relaxed)),
            size: self.comp.size(), locale: self.locale.as_ref().map(Said::to_string), colors: (!self.sys_colors.is_default()).then(|| self.sys_colors.snapshot()),
            clipboard: (self.clipboard_serials.text, self.clipboard_serials.metafile),
            stacking, active: self.model.active().map(|(_, f)| f).filter(framed).unwrap_or(0),
            tables, clients,
        }
    }

    /// Bring the record up to date, when it is time to (ADR-0224). A server
    /// that is ending on purpose has none.
    fn keep_state(&mut self) {
        let began = Instant::now();
        if self.quitting.is_some() || began < self.state_due { return; }
        if self.script_began == 0 && let Some(e) = self.script.as_ref().and_then(GuiScript::elapsed) {
            self.script_began = state_clock().saturating_sub(e.as_millis() as u64);
        }
        let bytes = self.session_state().encode();
        if self.state.as_ref() != Some(&bytes) {
            let kept = bytes.len() <= crate::desktop::state::MAX_STATE
                && SessionState::keep_in(&self.dir, &bytes).inspect_err(|e| warn!("[desktop] cannot keep its record: {e}")).is_ok();
            // An old record would bring back what is no more.
            if !kept { SessionState::remove_from(&self.dir); }
            // One that failed is tried again.
            self.state = (kept || bytes.len() > crate::desktop::state::MAX_STATE).then_some(bytes);
        }
        let now = Instant::now();
        self.state_took = now - began;
        self.state_due = now + STATE_PERIOD.max(self.state_took * STATE_SHARE);
    }

    /// The record with what a program is about to be told, so that no
    /// server's death in between makes a handle another's.
    fn keep_before_answer(&mut self) {
        if self.state_took > STATE_QUICK { return; }
        self.state_due = Instant::now();
        self.keep_state();
    }

    /// The programs waited for that ended meanwhile are gone as any that
    /// leaves (ADR-0224).
    fn look_after_returning(&mut self) {
        if Instant::now() < self.returning_due { return; }
        self.returning_due = Instant::now() + RETURNING_PERIOD;
        let ended: Vec<u32> = {
            let mut slots = self.slots.lock_or_recover();
            let ended: Vec<u32> = slots.returning.values().filter(|k| !may_run(Identity { pid: k.pid, start: k.start })).map(|k| k.slot).collect();
            for s in &ended { slots.returning.remove(s); }
            ended
        };
        for slot in ended { self.forget_program(slot); }
    }

    /// The colours its starter passed (`DESKTOP_COLORS_ENV`: the user
    /// profile's saved ones, round nine follow-ups), the session's from
    /// the start, so they hold without the Workplace Shell's desktop.
    fn take_starting_colors(&mut self) {
        let given = std::env::var(crate::desktop::client::DESKTOP_COLORS_ENV).ok()
            .and_then(|t| crate::loader::pm_syscolor::colors_from_text(&t));
        if let Some(colors) = given {
            info!("desktop server: the session's system colours from its starter (the user profile's saved ones)");
            self.set_colors(&colors);
        }
    }

    fn run(&mut self) -> i32 {
        self.sync_clipboard();
        loop {
            self.wait();
            self.wake.rearm();
            // Before this pass's messages: what they show is animated.
            self.hear_of_motion();
            // A signal asked the server to end: as when its window closes.
            if crate::desktop::shutdown::requested() { self.begin_quit(); }
            let events: Vec<Event> = self.pump.poll_iter().collect();
            let scripted = self.script.is_some();
            for mut e in events {
                if is_wake_event(&e) || (scripted && is_host_input(&e)) { continue; }
                // Host pixels to pels (ADR-0159 addendum).
                self.comp.to_pels(&mut e);
                self.on_sdl(e);
            }
            self.backlog = false;
            for _ in 0..MAX_MESSAGES_PER_PASS {
                let Ok(m) = self.rx.try_recv() else { break };
                self.on_incoming(m);
            }
            // More waiting: the next pass comes without sleeping.
            if let Ok(m) = self.rx.try_recv() {
                self.on_incoming(m);
                self.backlog = true;
            }
            for c in self.clients.values() { c.flush(); }
            self.run_script();
            self.rested();
            self.keep_screen_keyboard();
            self.typing.tick(&mut self.queue, Instant::now());
            self.dispatch_input();
            self.check_stall();
            self.look_at_processes();
            self.look_after_returning();
            self.keep_state();
            self.advance_dump();
            if Instant::now() >= self.next_frame {
                self.compose();
            }
            if self.should_exit() && self.try_exit() {
                return 0;
            }
        }
    }

    /// Sleep until input, a client message, a scripted step, a composite or
    /// a deadline is due.
    fn wait(&mut self) {
        let now = Instant::now();
        let mut timeout = IDLE_WAIT;
        if self.full || !self.damage.is_empty() || self.processes.manager.dirty || self.effects_due() {
            timeout = timeout.min(self.next_frame.saturating_duration_since(now));
        }
        // A script that waits for the engine has no step due.
        if let Some(next) = self.engine_due.filter(|&at| at > now).or_else(|| self.script.as_ref().and_then(GuiScript::next_due)) {
            timeout = timeout.min(next.saturating_duration_since(now));
        }
        // The animated wait pointer's next frame.
        self.pointer.settle(super::pointer::CursorScale::of(super::scale::active_dp(), self.comp.window().pixel_density()));
        if let Some(next) = self.pointer.tick(now) {
            timeout = timeout.min(next.saturating_duration_since(now));
        }
        if !self.script_backlog.is_empty() || self.dump.is_some() {
            timeout = timeout.min(Duration::from_millis(5));
        }
        if self.clients.values().any(Client::pending) {
            timeout = timeout.min(OUTBOX_RETRY);
        }
        if let Some(at) = self.processes.deadline() {
            timeout = timeout.min(at.saturating_duration_since(now));
        }
        if let Some(at) = self.touch.deadline().into_iter().chain(self.screen_keyboard.deadline()).min() {
            timeout = timeout.min(at.saturating_duration_since(now));
        }
        if let Some(at) = self.typing.deadline() {
            timeout = timeout.min(at.saturating_duration_since(now));
        }
        if timeout.is_zero() || self.backlog { return; }
        if self.native_wait {
            if let Some(e) = self.pump.wait_event_timeout(timeout.max(Duration::from_millis(1))) {
                self.pump_back(e);
            }
        } else {
            self.wake.wait(timeout);
        }
    }

    /// An event taken by the wait is handled with the rest of the pass.
    fn pump_back(&mut self, mut e: Event) {
        if is_wake_event(&e) || (self.script.is_some() && is_host_input(&e)) { return; }
        self.comp.to_pels(&mut e);
        self.on_sdl(e);
    }

    fn on_sdl(&mut self, e: Event) {
        match e {
            Event::Quit { .. } => self.begin_quit(),
            Event::Window { window_id, .. } if window_id != self.comp.window().id() => {}
            Event::Window { win_event, .. } => match win_event {
                WindowEvent::CloseRequested => self.begin_quit(),
                WindowEvent::Resized(w, h) => {
                    // The window's points as pels.
                    let k = crate::gui::scale::points_per_pel(crate::gui::scale::active_dp(), self.comp.window().pixel_density());
                    let (w, h) = crate::gui::scale::to_pels(w.max(1) as u32, h.max(1) as u32, k);
                    self.comp.resize(w, h);
                    self.model.set_screen(w, h);
                    self.screen_keyboard.resized((w as i32, h as i32));
                    if let Some(p) = self.processes.manager.window_mut() { p.resized((w as i32, h as i32)); self.processes.manager.dirty = true; }
                    self.full = true;
                    self.broadcast(&ServerMsg::Resized { width: w, height: h });
                    self.announce_work_area();
                }
                WindowEvent::Exposed => self.full = true,
                WindowEvent::FocusGained => self.sync_clipboard(),
                WindowEvent::FocusLost => {
                    self.typing.focus_lost();
                    let acts = self.touch.forget(Instant::now());
                    self.act(acts);
                    for i in self.screen_keyboard.forget() { self.queue_input(i); }
                }
                _ => {}
            },
            Event::RenderTargetsReset { .. } | Event::RenderDeviceReset { .. } => self.full = true,
            Event::ClipboardUpdate { .. } => {
                self.clipboard_watch.event(Instant::now());
                self.sync_clipboard();
            }
            // Host files dropped on the desktop: one drop of them all, at
            // the pointer, for the program under it (ADR-0068).
            Event::DropBegin { .. } => self.dropped.clear(),
            Event::DropFile { filename, .. } => {
                if self.dropped.len() < crate::desktop::proto::MAX_DROP_FILES { self.dropped.push(filename); }
            }
            Event::DropComplete { .. } => {
                let (x, y) = self.last_pointer;
                if let Some(input) = super::desktop_events::drop_input(x, y, std::mem::take(&mut self.dropped)) {
                    self.queue_input(input);
                }
            }
            e => {
                if let Some(f) = super::desktop_events::finger(&e, self.comp.size()) {
                    return self.on_finger(f, Instant::now());
                }
                if is_mouse(&e) { self.pointer.moved_by_touch(is_touch(&e)); }
                if matches!(e, Event::KeyDown { .. }) { self.screen_keyboard.keyboard_used(); }
                if let Some(input) = to_input(&e) {
                    if let Input::Motion { x, y, .. } | Input::Button { x, y, .. } | Input::Wheel { x, y, .. } = input {
                        self.last_pointer = (x, y);
                    }
                    self.queue_input(input);
                }
            }
        }
    }

    /// Tell the host's input method where the text cursor is on the screen.
    fn place_hosts_list(&mut self) {
        let Some((area, cursor)) = self.hosts_list_at else { return };
        // The window's points (ADR-0159 addendum).
        let k = crate::gui::scale::points_per_pel(crate::gui::scale::active_dp(), self.comp.window().pixel_density());
        let px = |v: i32| (v as f32 * k).round() as i32;
        let y = area.y.saturating_sub(self.screen_keyboard.pan());
        let rect = sdl3::rect::Rect::new(px(area.x), px(y), px(area.w.max(1)) as u32, px(area.h.max(1)) as u32);
        self.video.text_input().set_rect(self.comp.window(), rect, (cursor as f32 * k).round() as i32);
    }

    fn on_finger(&mut self, finger: super::touch::Finger, now: Instant) {
        if self.finger_on_screen_keyboard(&finger, now) { return; }
        let acts = self.touch.finger(finger, now);
        self.act(acts);
    }

    /// A finger that has rested long enough.
    fn rested(&mut self) {
        let acts = self.touch.tick(Instant::now());
        self.act(acts);
    }

    fn act(&mut self, acts: Vec<super::touch::Act>) {
        for a in acts { self.on_sdl(super::desktop_events::touch_event(a)); }
    }

    /// Queue `input`, unless it is the process manager's (ADR-0231) or the
    /// on-screen keyboard's; pointer moves waiting next to each other become
    /// one. It comes at a point of the screen, and goes on at the desktop's.
    fn queue_input(&mut self, mut input: Input) {
        if self.manage(&input) || self.on_screen_keyboard(&input) { return; }
        if let Input::Motion { y, .. } | Input::Button { y, .. } | Input::Wheel { y, .. } | Input::Drop { y, .. } = &mut input {
            *y = y.saturating_add(self.screen_keyboard.pan()).min(crate::desktop::proto::MAX_COORD);
        }
        if let (Some(Input::Motion { x, y, dx, dy, buttons, touch }), Input::Motion { x: nx, y: ny, dx: ndx, dy: ndy, buttons: nb, touch: nt })
            = (self.queue.back_mut(), &input) && touch == nt {
            (*x, *y, *buttons) = (*nx, *ny, *nb);
            *dx = dx.saturating_add(*ndx);
            *dy = dy.saturating_add(*ndy);
            return;
        }
        self.stats.record_input(Instant::now());
        self.queue.push_back(input);
        self.typing.queued();
    }

    fn run_script(&mut self) {
        // A script begins once the engine it types with is there.
        if self.engine_due.is_some_and(|at| Instant::now() < at) { return; }
        if let Some(s) = self.script.as_mut() {
            self.script_backlog.extend(s.due());
        }
        while self.dump.is_none() {
            let Some(step) = self.script_backlog.pop_front() else { break };
            match step {
                gui_script::Input::Dump(path, pointer) => {
                    self.dump = Some(Dump { path, pointer, deadline: Instant::now() + DUMP_TIMEOUT, flush: None });
                }
                gui_script::Input::Quit => self.begin_quit(),
                gui_script::Input::Drop { x, y, path } => {
                    self.last_pointer = (x, y);
                    if let Some(input) = super::desktop_events::drop_input(x, y, vec![path]) {
                        self.queue_input(input);
                    }
                }
                gui_script::Input::Effects(ms) => {
                    // A frame that appeared before this line starts its
                    // effect before the clock moves.
                    self.compose();
                    if let Some(e) = &mut self.effects { e.step(Duration::from_millis(ms)); }
                }
                gui_script::Input::Finger { at, id, phase, x, y } => {
                    let now = self.script.as_ref().map_or_else(Instant::now, |s| s.moment(at));
                    self.on_finger(super::touch::Finger { id: (0, id), phase, x: x as f32, y: y as f32 }, now);
                }
                step => {
                    if let Some(e) = script_input_to_event(&step) {
                        self.on_sdl(e);
                    }
                }
            }
        }
    }

    /// Hand out queued input, in order, as far as ADR-0160's rule lets it
    /// go: the first event that must wait holds back those behind it.
    fn dispatch_input(&mut self) {
        self.show_input_method();
        let dragged = self.typing.dragged();
        let captured = self.model.capture();
        while let Some((input, target)) = next_input(&mut self.queue, &mut self.model, &self.in_flight, &mut self.typing) {
            let pointer_input = matches!(input, Input::Motion { .. } | Input::Button { .. } | Input::Wheel { .. });
            let Some(slot) = target else {
                // Over no program's picture: the arrow.
                if pointer_input && let Some(shape) = self.owners.left() { self.pointer.apply(shape); }
                continue;
            };
            let Some(client) = self.clients.get(&slot) else { continue };
            let token = self.next_token;
            self.next_token += 1;
            let moves_focus = moves_input(&input);
            if matches!(input, Input::Button { .. } | Input::Key { .. }) { self.processes.given_to(slot); }
            if matches!(input, Input::Button { .. } | Input::Key { down: false, .. }) { self.look_after = Some((slot, token)); }
            // The pointer moving to another program shows that program's
            // pointer.
            if pointer_input && let Some(shape) = self.owners.entered(slot) {
                self.pointer.apply(shape);
            }
            self.screen_keyboard.saw(slot, &input, Instant::now());
            client.send(&ServerMsg::Input { token, input });
            if !client.unresponsive {
                self.in_flight.sent(token, slot, moves_focus, Instant::now());
            }
        }
        // It is where the pointer is by now.
        if self.typing.dragged() != dragged { self.show_input_method(); }
        self.ask_about_keys();
        self.tell_input_mode();
        // The user may have ended the system-modal window's hold, or a
        // capture.
        self.tell_system_modal();
        if self.model.capture() != captured { self.mouse.capture(self.model.capture().is_some()); }
        // A button released may leave a confined client neither active nor
        // holding one: it loses its capture and its overlay.
        let fx = self.model.revoke_confined();
        if fx.capture_lost || !fx.damage.is_empty() { self.apply(fx); }
    }

    /// Show the engine's mode, and what it offers beside the cursor of the
    /// program that composes, while it is the one typed into (ADR-0215).
    fn show_input_method(&mut self) {
        let typed_into = self.model.system_modal().or_else(|| self.model.key_target());
        let offer = self.typing.offer().filter(|o| typed_into == Some(o.slot));
        let (w, h) = self.comp.size();
        let colors = super::popup_menu::MenuColors::of(&self.sys_colors);
        let view = self.screen_keyboard.view((w as i32, h as i32));
        if let Some((damage, place)) = self.overlays.list(offer, &colors, view) {
            self.damage.extend(damage);
            self.typing.placed(place);
        }
        // A password takes no input method, whatever its mode.
        let password = self.model.active().and_then(|(s, _)| self.clients.get(&s)).is_some_and(|c| c.text_kind == crate::desktop::proto::TextKind::Password);
        let mode = self.typing.mode().map(|m| if password { overlays::OFF } else { m });
        let wanted = mode.and_then(|m| self.bar_home().map(|home| {
            let floats = !matches!(home, overlays::Home::Docked(_));
            let name = floats.then(|| if self.methods.engine { self.methods.list.get(self.methods.current).map_or("", |n| &n.name) } else { overlays::HOST.shown() });
            (overlays::Look { name: name.map(String::from), mode: (!floats || self.methods.engine).then(|| m.to_string()) }, home)
        }));
        // Under an open menu, it is not seen.
        let model = &self.model;
        let free = model.work_area().map(|(x, y, w, h)| Rect::at(x, y, w as i32, h as i32));
        let screen = overlays::Screen { size: (w as i32, h as i32), view, free: free.map_or(view, |f| f.intersect(&view)) };
        let (damage, place) = self.overlays.bar(wanted, &colors, screen, |r| model.menu_over(&Area::new(r.x0, r.y0, r.width(), r.height())));
        self.damage.extend(damage);
        self.typing.bar_is(place);
    }

    /// Where the input bar is to be, if it is to show (ADR-0215 addendum).
    fn bar_home(&self) -> Option<overlays::Home> {
        let rect = |a: &Area| Rect::at(a.x, a.y, a.w, a.h);
        match self.methods.bar {
            Bar::Hidden => None,
            // The Task Bar names a place for it as its own frame's button.
            Bar::Docked => {
                let bar = self.model.session_taskbar();
                let (shown, buttons) = self.model.minimized_homes();
                Some(overlays::Home::Docked(shown.and_then(|s| buttons.iter().find(|(f, _)| *f == bar).map(|(_, a)| rect(a).intersect(&rect(&s))))))
            }
            Bar::Floating => {
                let (slot, frame) = self.model.active().filter(|(s, _)| self.typing.bar_floats_for(*s))?;
                if let Some(at) = self.typing.dragged() { return Some(overlays::Home::Dragged(at)); }
                let items = self.model.draw_list();
                let extent = items.iter().find(|(_, i)| i.frame == frame).map(|(_, i)| crate::desktop::model::item_extent(i))?;
                let window = extent.iter().map(rect).reduce(|a, b| a.union(&b))?;
                Some(overlays::Home::Beside { slot, frame, window })
            }
        }
    }

    /// Send what a key's questions need (ADR-0215).
    fn ask_about_keys(&mut self) {
        for ask in self.typing.asks() {
            match ask {
                typing::Ask::Field { slot, id } => if let Some(c) = self.clients.get(&slot) { c.send(&ServerMsg::FieldAsk { id }); },
                // A service that just ended is told by its reader.
                typing::Ask::Service(request) => if let Some((_, l)) = &self.input_service { let _ = l.send(request); },
                typing::Ask::Bar(bar) => if let Some(l) = &self.input_launcher { let _ = l.ask(&ChoiceMsg::Bar(bar)); },
                typing::Ask::Next => if let Some(l) = &self.input_launcher { let _ = l.ask(&ChoiceMsg::Next); },
                typing::Ask::Switch { slot, window, on } => if let Some(c) = self.clients.get(&slot) { c.send(&ServerMsg::InputSwitch { window, on }); },
            }
        }
    }

    /// Tell the programs that make input method calls what has changed of the
    /// input method (ADR-0215 stage 4).
    fn tell_input_mode(&mut self) {
        let (engine, on, mode) = self.typing.state();
        // One that is starting counts: a program asks once, when it starts.
        let engine = engine || self.engine_due.is_some_and(|at| Instant::now() < at);
        let active = self.model.active().map(|(slot, _)| slot);
        for (slot, c) in &mut self.clients {
            let Some(told) = &mut c.input_mode else { continue };
            // The mode's name follows what is typed, which is no other
            // program's to watch.
            let mode = if active == Some(*slot) { mode } else { "" };
            if told.as_ref().is_some_and(|(e, o, m)| (*e, *o, m.as_str()) == (engine, on, mode)) { continue; }
            *told = Some((engine, on, mode.to_string()));
            c.send(&ServerMsg::InputMode { engine, on, mode: mode.to_string() });
        }
    }

    /// An engine came or went (ADR-0215): the host's own input method stays
    /// out of the way of Warpine's.
    fn set_engine(&mut self, ready: bool) {
        if ready == self.typing.engine() && !ready { return; }
        info!("[desktop] input method engine: {}", if ready { "ready" } else { "none" });
        if ready { self.engine_due = None; }
        self.typing.set_engine(ready, &mut self.queue);
        if ready { self.typing.moved(self.model.active().map(|(slot, _)| slot)); }
        self.follow_text_kind();
    }

    /// The user's input methods, or another of them in use (ADR-0215 stage
    /// 5): its engine starts now, if it has one.
    fn set_methods(&mut self, methods: Methods) {
        if methods.starts { self.engine_due = methods.engine.then(|| Instant::now() + ENGINE_START); }
        self.typing.set_methods(&methods);
        self.methods = methods;
        if let Some((slot, _)) = self.model.active() { self.typing.look_again(slot); }
        self.state_due = Instant::now();
    }

    /// Ask the launcher for `what` on behalf of call `id` of program `slot`,
    /// answered when it is done.
    fn input_call(&mut self, slot: u32, id: u32, clear: String) {
        // Few are open at once, so its lower half tells them apart.
        let call = self.next_token as u32;
        self.next_token += 1;
        self.input_calls.insert(call, (slot, id));
        let what = if clear.is_empty() { ChoiceMsg::Apply { call } } else { ChoiceMsg::Clear { call, id: clear } };
        if self.input_launcher.as_ref().is_none_or(|l| l.ask(&what).is_err()) { self.input_done(call, false); }
    }

    fn input_done(&mut self, call: u32, ok: bool) {
        use crate::loader::constants::{ERROR_NOT_SUPPORTED, NO_ERROR};
        let Some((slot, id)) = self.input_calls.remove(&call) else { return };
        if let Some(c) = self.clients.get(&slot) {
            c.send(&ServerMsg::Answered { id, reply: WinReply::Value(if ok { NO_ERROR } else { ERROR_NOT_SUPPORTED }) });
        }
    }

    fn check_stall(&mut self) {
        let late = self.calls.expire(Instant::now());
        self.refuse(late);
        while let Some(slot) = self.in_flight.stalled(Instant::now(), INPUT_STALL) {
            warn!("[desktop] client {slot} does not read its input: input goes past it");
            if let Some(c) = self.clients.get_mut(&slot) { c.unresponsive = true; }
            self.in_flight.forget(slot);
            self.in_flight.mark_slow(slot);
        }
    }

    /// A scripted dump: once the queued input has been read, ask every
    /// client for its current pictures, then capture the desktop.
    fn advance_dump(&mut self) {
        let Some(dump) = self.dump.as_mut() else { return };
        let late = Instant::now() >= dump.deadline;
        if dump.flush.is_none() {
            if (!self.queue.is_empty() || !self.in_flight.is_empty() || self.typing.waits()) && !late {
                return;
            }
            let token = self.next_token;
            self.next_token += 1;
            let waiting: HashSet<u32> = self.clients.keys().copied().collect();
            for c in self.clients.values() {
                c.send(&ServerMsg::Flush { token });
            }
            dump.flush = Some((token, waiting));
            if !late { return; }
        }
        if dump.flush.as_ref().is_some_and(|(_, w)| !w.is_empty()) && !late {
            return;
        }
        let (path, pointer) = self.dump.take().map(|d| (d.path, d.pointer)).expect("dump in progress");
        self.full = true;
        self.compose();
        let (mut pixels, w, h) = self.comp.snapshot();
        if let (Some(at), Some(img)) = (pointer, self.pointer.current_image()) {
            super::pointer::draw_pointer_into(&mut pixels, w, h, &img, at);
        }
        if let Err(e) = gui_script::write_ppm(&path, &pixels, w, h)
            .and_then(|()| gui_script::write_input_record(&path, self.text_kind, self.typing.tally())) {
            eprintln!("warpine: cannot write {}: {e}", path.display());
        }
    }

    /// Tell the host's input method what the active client's focused control
    /// takes. While an engine of Warpine's is there it is always told a
    /// password, for which one composes nothing: two would answer the same
    /// keys. SDL's text input stays on, as the characters of the keyboard's
    /// layout and its dead keys come with it (ADR-0215 addendum).
    fn follow_text_kind(&mut self) {
        let kind = self.model.active().and_then(|(s, _)| self.clients.get(&s)).map_or_else(Default::default, |c| c.text_kind);
        self.set_text_kind(if self.typing.engine() { crate::desktop::proto::TextKind::Password } else { kind });
    }

    /// Tell the host's input method `kind`, when it changed.
    fn set_text_kind(&mut self, kind: crate::desktop::proto::TextKind) {
        if kind == self.text_kind { return; }
        self.text_kind = kind;
        if let Err(e) = self.video.text_input().start_with_options(self.comp.window(), super::sdl_renderer::text_input_options(kind)) {
            warn!("[desktop] cannot tell the input method: {e}");
        }
    }

    fn on_incoming(&mut self, m: Incoming) {
        match m {
            Incoming::Connected { peer, conn } => {
                let Peer { slot, known, .. } = peer;
                self.slots.lock_or_recover().arriving.remove(&slot);
                // One that came back is of the package it was of, whether
                // it said so again or not.
                let namespace = peer.namespace.or(known.and_then(|k| k.namespace));
                let peer = Peer { namespace, ..peer };
                // One marked by `Confine` stays so.
                let confined = peer_confined(own_namespace(), namespace) || known.is_some_and(|k| k.confined);
                if confined {
                    self.services.confine(slot, namespace);
                    self.model.confine(slot);
                }
                let c = Client::new(conn, peer, confined);
                // A confined client gets the clipboard once it is active.
                // One that came back keeps the text it has while the
                // server has none.
                if !confined && (known.is_none() || !self.clipboard.is_empty()) {
                    c.send(&ServerMsg::Clipboard(self.clipboard.clone()));
                }
                if !self.sys_colors.is_default() {
                    c.send(&ServerMsg::SysColors { options: 0, colors: self.sys_colors.snapshot() });
                }
                if let Some(said) = &self.locale { c.send(&ServerMsg::Locale { said: said.to_string() }); }
                // The desktop window may have been resized since Welcome.
                let (w, h) = self.comp.size();
                if (w, h) != crate::loader::constants::desktop_size() || known.is_some() {
                    c.send(&ServerMsg::Resized { width: w, height: h });
                }
                if self.announced_modal != 0 || known.is_some() { c.send(&ServerMsg::SystemModal { window: self.announced_modal }); }
                if self.announced_active != 0 { c.send(&ServerMsg::Active { frame: self.announced_active }); }
                if let Some(((x, y, width, height), taskbar)) = self.work_area {
                    c.send(&ServerMsg::WorkArea { x, y, width, height, taskbar });
                }
                // Its switch list may be of before the last server's end.
                if known.is_some() { c.send(&ServerMsg::SwitchChanged); }
                if self.quitting.is_some() { c.send(&ServerMsg::Quit); }
                // Its first window may become active as it starts.
                if known.is_none() { self.model.connected(slot, Instant::now() + crate::desktop::model::STARTUP_ACTIVATION); }
                self.clients.insert(slot, c);
                self.state_due = Instant::now();
                self.ever_connected = true;
                self.last_gone = None;
            }
            // The reader frees the slot itself, after sending this (code
            // review 2026-12-04: freeing it here again took it from a new
            // client that had got it meanwhile).
            Incoming::InputOver => {
                (self.engine_due, self.input_launcher) = (None, None);
                self.set_methods(Default::default());
                for call in self.input_calls.keys().copied().collect::<Vec<_>>() { self.input_done(call, false); }
            }
            Incoming::InputLink(n, link) => {
                // The end of the one before may be heard of only later.
                if self.input_service.replace((n, link)).is_some() { self.set_engine(false); }
            }
            Incoming::InputGone(n) => if self.input_service.take_if(|(m, _)| *m == n).is_some() { self.set_engine(false); },
            Incoming::InputChoice(ChoiceMsg::Methods(methods)) => {
                self.method_left = None;
                self.set_methods(methods);
            }
            Incoming::InputChoice(ChoiceMsg::Done { call, ok }) => self.input_done(call, ok),
            Incoming::InputChoice(_) => {}
            Incoming::InputSays(n, _) if self.input_service.as_ref().is_none_or(|(m, _)| *m != n) => {}
            Incoming::InputSays(_, crate::input::proto::ServiceMsg::Engine { ready, labels }) => {
                self.engine_labels = labels;
                self.set_engine(ready);
            }
            Incoming::InputSays(_, crate::input::proto::ServiceMsg::Answer { seq, answer }) => {
                self.typing.answer(seq, answer, &mut self.queue, Instant::now());
            }
            Incoming::Processes(n, rows) => self.processes_heard(n, rows),
            Incoming::Keeper(keeper) => self.set_keeper(keeper),
            Incoming::Gone { slot } => {
                self.watched.forget(|t| t.0 == slot);
                self.remove_client(slot);
            }
            Incoming::Notified { slot, id, rc, watch } => {
                if let Some((host_id, target, keys)) = watch && self.clients.contains_key(&slot) {
                    // Events the server reported before this answer came.
                    for ((slot, hwnd, user), kind, value) in self.watched.watch(host_id, target, keys) {
                        if let Some(c) = self.clients.get(&slot) {
                            c.send(&ServerMsg::HostNote { hwnd, user, kind, value });
                        }
                    }
                }
                if self.notifying.remove(&(slot, id))
                    && let Some(c) = self.clients.get(&slot) {
                    c.send(&ServerMsg::Answered { id, reply: WinReply::Value(rc) });
                }
            }
            Incoming::HostEvent(ev) => {
                if let Some(((slot, hwnd, user), kind, value)) = self.watched.event(&ev)
                    && let Some(c) = self.clients.get(&slot) {
                    c.send(&ServerMsg::HostNote { hwnd, user, kind, value });
                }
            }
            Incoming::Message { slot, msg, fd, credit } => {
                credit.give();
                if !self.clients.contains_key(&slot) { return; }
                if let Err(why) = self.on_message(slot, msg, fd) {
                    warn!("[desktop] client {slot}: {why}; disconnecting it");
                    if let Some(c) = self.clients.get(&slot) { c.kill(); }
                    self.remove_client(slot);
                }
            }
        }
    }

    fn on_message(&mut self, slot: u32, msg: ClientMsg, fd: Option<OwnedFd>) -> Result<(), String> {
        let owns = |f: u32| handle_in_slot(f, slot);
        match msg {
            ClientMsg::Hello { .. } | ClientMsg::Rejoin { .. } => return Err("a second Hello".into()),
            ClientMsg::NewPixmap { id, width, height } => {
                let fd = fd.ok_or("a pixmap without its memfd")?;
                let pix = SharedPixmap::open(fd, width, height).map_err(|e| format!("bad pixmap: {e}"))?;
                let c = self.clients.get_mut(&slot).expect("checked");
                if c.pixmaps.len() >= MAX_CLIENT_PIXMAPS && !c.pixmaps.contains_key(&id) {
                    return Err("too many pixmaps".into());
                }
                let bytes = |p: &SharedPixmap| u64::from(p.width()) * u64::from(p.height()) * 4;
                let held: u64 = c.pixmaps.iter().filter(|(k, _)| **k != id).map(|(_, p)| bytes(p)).sum();
                if held + bytes(&pix) > MAX_CLIENT_PIXMAP_BYTES {
                    return Err("too many bytes of pixmaps".into());
                }
                c.pixmaps.insert(id, Arc::new(pix));
                // A new pixmap under an id: any texture of the old one goes.
                self.comp.forget((slot, id));
                return Ok(());
            }
            _ if fd.is_some() => return Err("an unexpected descriptor".into()),
            ClientMsg::DropPixmap { id } => {
                self.clients.get_mut(&slot).expect("checked").pixmaps.remove(&id);
                self.comp.forget((slot, id));
            }
            ClientMsg::Update(u) => {
                // The changed areas go to the pixmaps' textures (ADR-0161),
                // only for pixmaps the client holds.
                let held = &self.clients[&slot].pixmaps;
                for &(id, area) in u.damage.iter().filter(|(id, _)| held.contains_key(id)) {
                    self.comp.changed((slot, id), area);
                }
                // What it showed with the server before this one is on the
                // screen again, not opened.
                if self.model.is_returning(slot) && let Some(e) = &mut self.effects {
                    for it in u.items.iter().filter(|it| owns(it.frame)) { e.settle(it.frame); }
                }
                let fx = self.model.update(slot, &u, owns);
                self.apply(fx);
                self.announce_work_area();
            }
            ClientMsg::Ack { token, active } => {
                if let Some(c) = self.clients.get_mut(&slot) { c.unresponsive = false; }
                self.in_flight.read(token, slot);
                // It may have moved the focus to or from a text field.
                if self.look_after.take_if(|l| l.0 == slot && l.1 <= token).is_some() && self.is_active(slot) { self.typing.look_again(slot); }
                let fx = self.model.acknowledged(slot, active, owns);
                self.apply(fx);
            }
            // The first program with a text to give back, and only for a
            // server that found none on the host (ADR-0224).
            ClientMsg::KeptClipboard(text) => {
                if self.clipboard.is_empty() && !text.is_empty() && !self.is_confined(slot) { self.take_clipboard(slot, text); }
            }
            // A confined client sets it only while it is active.
            ClientMsg::Clipboard(_) if self.is_confined(slot) && !self.is_active(slot) => {}
            ClientMsg::Clipboard(text) => self.take_clipboard(slot, text),
            // The active client's focused control is the one typed into.
            ClientMsg::TextKind(kind) => {
                if let Some(c) = self.clients.get_mut(&slot) { c.text_kind = kind; }
                if self.is_active(slot) { self.follow_text_kind(); }
            }
            ClientMsg::Field { id, window, takes, composing, codepage, on, area } => {
                // (No window: its keys are a menu's for now.)
                if self.is_active(slot) && (window != 0 || takes.is_some()) {
                    let area = Rect::at(area.x, area.y, area.w, area.h);
                    self.screen_keyboard.takes(slot, takes.map(|kind| screen_keyboard::Takes { slot, window, kind, area }));
                }
                self.typing.field(slot, typing::FieldAnswer { id, window, takes, composing, codepage, on }, &mut self.queue, Instant::now());
            }
            ClientMsg::Unread { ms } => if let Some(c) = self.clients.get_mut(&slot) {
                (c.unread, c.unread_asked) = (Duration::from_millis(ms.into()), None);
            },
            ClientMsg::ShowProcesses => self.processes_chosen(slot),
            // Of what this program composes itself only (`typing.rs`).
            ClientMsg::InputMethod(want) => {
                match want {
                    InputWant::Join => if let Some(c) = self.clients.get_mut(&slot) { c.input_mode.get_or_insert(None); },
                    InputWant::Look if self.is_active(slot) => self.typing.moved(Some(slot)),
                    _ => {}
                }
                self.typing.want(slot, want);
            }
            // A package keeps the session's colours (ADR-0165 addendum).
            ClientMsg::SysColors { .. } if self.is_confined(slot) => {}
            ClientMsg::SysColors { options, pairs } => {
                use crate::loader::constants::{LCOL_RESET, SYSCLR_BACKGROUND};
                use crate::loader::pm_syscolor::sys_color_slot;
                if pairs.iter().any(|&(clr, _)| sys_color_slot(clr).is_none()) {
                    return Err("a system colour index out of range".into());
                }
                if options & LCOL_RESET != 0 { self.sys_colors.reset(); }
                self.damage.extend(self.overlays.redraw());
                let keyboard = self.screen_keyboard.redraw();
                self.damage_screen(keyboard);
                self.processes.manager.dirty = true;
                for (clr, rgb) in pairs {
                    self.sys_colors.set(clr, rgb);
                }
                if self.sys_colors.get(SYSCLR_BACKGROUND).is_some_and(super::sdl_renderer::set_desktop_bg) {
                    self.full = true;
                }
                let colors = self.sys_colors.snapshot();
                for (s, c) in &self.clients {
                    if *s != slot || c.returned { c.send(&ServerMsg::SysColors { options, colors: colors.clone() }); }
                }
                self.state_due = Instant::now();
                self.settings_signal(SETTINGS_COLORS_CHANGED);
            }
            // A package keeps the session's locale too.
            ClientMsg::Locale { .. } if self.is_confined(slot) => {}
            ClientMsg::Locale { said } => {
                let said = Said::parse(&said).ok_or("no locale")?;
                for (s, c) in &self.clients {
                    if *s != slot || c.returned { c.send(&ServerMsg::Locale { said: said.to_string() }); }
                }
                self.locale = Some(said);
                self.speak();
                self.state_due = Instant::now();
                self.settings_signal(SETTINGS_LOCALE_CHANGED);
                self.settings_signal(SETTINGS_COUNTRY_CHANGED);
            }
            ClientMsg::Capture(on) => {
                // Only the holder's release ends the host capture (code
                // review 2026-12-04); only the active client or the one
                // holding a button takes it (code review 2026-12-08).
                if on && !self.may_take_pointer(slot) { return Ok(()); }
                let released = self.model.set_capture(slot, on);
                self.mouse.capture(self.model.capture().is_some());
                // A move where the pointer is, so that what lies under it
                // may change the pointer's shape (the PM Reference).
                if released {
                    let (x, y) = self.last_pointer;
                    self.queue_input(Input::Motion { x, y, dx: 0, dy: 0, buttons: self.model.held_buttons(), touch: false });
                }
            }
            ClientMsg::Pointer(p) => {
                let shape = match p {
                    Pointer::Hidden => None,
                    Pointer::System(i) => Some(PointerShape::System(
                        *SYSTEM_POINTERS.get(i as usize).ok_or("unknown system pointer")?)),
                    Pointer::Image { width, height, hot_x, hot_y, rgba } => Some(PointerShape::Image(
                        Arc::new(PointerImage { width, height, hot_x, hot_y, rgba, hi: None }))),
                };
                let confined = self.is_confined(slot);
                if let Some(shape) = self.owners.asked(slot, confined, shape) { self.pointer.ask(shape); }
            }
            ClientMsg::WarpPointer { .. } if self.is_confined(slot) && !self.may_take_pointer(slot) => {}
            // Nor onto a button of the process manager's (ADR-0231).
            ClientMsg::WarpPointer { .. } if self.processes.manager.window().is_some() => {}
            ClientMsg::WarpPointer { x, y } => {
                if self.script.is_none() {
                    let k = crate::gui::scale::points_per_pel(crate::gui::scale::active_dp(), self.comp.window().pixel_density());
                    let y = y.saturating_sub(self.screen_keyboard.pan());
                    self.mouse.warp_mouse_in_window(self.comp.window(), x as f32 * k, y as f32 * k);
                }
            }
            ClientMsg::TextArea { area, cursor, composing } => {
                self.overlays.cursor(slot, area, cursor, composing);
                if self.is_active(slot) { self.typing.cursor_moved(slot); }
                self.hosts_list_at = Some((area, cursor));
                self.place_hosts_list();
            }
            // A package reaches the host's desktop only through the
            // Workplace Shell (ADR-0171).
            ClientMsg::Call { id, hwnd, call: WinCall::HostNotify { .. } } if hwnd == SERVER_ADDRESS && self.is_confined(slot) => {
                if let Some(c) = self.clients.get(&slot) {
                    c.send(&ServerMsg::Answered { id, reply: WinReply::Value(crate::loader::constants::ERROR_ACCESS_DENIED) });
                }
            }
            ClientMsg::Call { id, hwnd, call: WinCall::HostNotify { summary, body, image, actions, hwnd: to, user } }
                if hwnd == SERVER_ADDRESS => {
                // Answered when the host has (ADR-0171).
                if let Err(rc) = self.host_notify(slot, id, summary, body, image, actions, to, user)
                    && let Some(c) = self.clients.get(&slot) {
                    c.send(&ServerMsg::Answered { id, reply: WinReply::Value(rc) });
                }
            }
            ClientMsg::Call { id, hwnd, call: WinCall::InputMethods { clear } } if hwnd == SERVER_ADDRESS => {
                if self.is_confined(slot) {
                    if let Some(c) = self.clients.get(&slot) {
                        c.send(&ServerMsg::Answered { id, reply: WinReply::Value(crate::loader::constants::ERROR_ACCESS_DENIED) });
                    }
                } else if self.input_calls.values().filter(|(s, _)| *s == slot).count() >= MAX_INPUT_CALLS {
                    return Err("too many calls about input methods".into());
                } else if !clear.is_empty() && crate::wap::manifest::check_id(&clear).is_err() {
                    if let Some(c) = self.clients.get(&slot) {
                        c.send(&ServerMsg::Answered { id, reply: WinReply::Value(crate::loader::constants::ERROR_INVALID_PARAMETER) });
                    }
                } else {
                    self.input_call(slot, id, clear);
                }
            }
            ClientMsg::Call { id, hwnd, call } if hwnd == SERVER_ADDRESS => {
                // About the session: answered here (calls.rs).
                let reply = match call {
                    // The caller's active frame changed (ADR-0108).
                    WinCall::Report { active, ref raised, ref lowered } => {
                        let fx = self.model.reported(slot, active, raised, lowered, owns);
                        self.apply(fx);
                        WinReply::Value(self.model.active().map_or(0, |(_, f)| f))
                    }
                    WinCall::Clients | WinCall::Stacking =>
                        server_answer(&call, self.clients.keys().copied(), self.model.stacking()),
                    // The clipboard between programs, taken and read by
                    // the callers' API calls (ADR-0108 addendum 2026-12-15);
                    // a confined client only while it is active, as below.
                    WinCall::ClipboardSet { .. } | WinCall::ClipboardGet
                    | WinCall::ClipboardSetMetafile { .. } | WinCall::ClipboardGetMetafile
                    | WinCall::ClipboardSerials | WinCall::ClipboardEmpty
                        if self.is_confined(slot) && !self.is_active(slot) => WinReply::Failed,
                    // A reader that knows both serials reads neither
                    // format again (round ten K2).
                    WinCall::ClipboardSerials => {
                        if self.clipboard_watch.reread(Instant::now()) {
                            self.sync_clipboard();
                        }
                        self.clipboard_serials.reply()
                    }
                    WinCall::ClipboardEmpty => {
                        self.clipboard_metafile.clear();
                        self.clipboard_serials.metafile = next_serial(self.clipboard_serials.metafile);
                        self.take_clipboard(slot, String::new());
                        self.clipboard_serials.reply()
                    }
                    // A metafile on the clipboard (ADR-0212 step 4): kept
                    // as given, within the protocol's bound, for the next
                    // program that opens the clipboard.
                    WinCall::ClipboardSetMetafile { bits } => {
                        self.clipboard_metafile = bits;
                        self.clipboard_serials.metafile = next_serial(self.clipboard_serials.metafile);
                        WinReply::Value(self.clipboard_serials.metafile)
                    }
                    WinCall::ClipboardGetMetafile => WinReply::Bytes(self.clipboard_metafile.clone()),
                    WinCall::ClipboardSet { text } => {
                        self.take_clipboard(slot, text);
                        WinReply::Value(self.clipboard_serials.text)
                    }
                    // The host's text, should it have changed since its
                    // last event: read again only while the host sends
                    // none, or after a while.
                    WinCall::ClipboardGet => {
                        if self.clipboard_watch.reread(Instant::now()) {
                            self.sync_clipboard();
                        }
                        WinReply::Clipboard(self.clipboard.clone())
                    }
                    // PM coordinates (bottom-left origin) to the desktop's.
                    WinCall::FrameAt { x, y } => {
                        let y = self.comp.size().1 as i32 - 1 - y;
                        // No drop on what cannot be seen.
                        let pan = self.screen_keyboard.pan();
                        let covered = self.screen_keyboard.is_at((x, y - pan)) || self.processes.manager.is_at(x, y - pan);
                        WinReply::Value(self.model.frame_at(x, y).filter(|_| !covered).unwrap_or(0))
                    }
                    _ => {
                        let switch_gen = self.services.switch_generation();
                        let reply = self.services.answer(slot, &call);
                        // In the record before the program has the handle.
                        if crate::desktop::services::changes_tables(&call) { self.keep_before_answer(); }
                        if self.services.switch_generation() != switch_gen { self.broadcast(&ServerMsg::SwitchChanged); }
                        reply
                    }
                };
                if let Some(c) = self.clients.get(&slot) {
                    c.send(&ServerMsg::Answered { id, reply });
                }
            }
            // What would make another program act for a confined one is
            // refused here too, whatever its link let go.
            ClientMsg::Call { id, call, .. } if self.is_confined(slot) && !call_allowed_when_confined(&call) => {
                self.refuse(vec![(slot, id)]);
            }
            ClientMsg::Call { id, hwnd, call } => {
                let clients = &self.clients;
                let expires = call.expires();
                match self.calls.call(slot, id, hwnd, Instant::now(), expires, |c| clients.contains_key(&c)) {
                    Route::Forward { callee, id } => {
                        // A confined callee may answer an activation asked
                        // of it by taking it (code review of c390ac8f).
                        if asks_activation(&call) { self.model.activation_asked(callee); }
                        self.drags.passed(slot, hwnd, &call);
                        self.clients[&callee].send(&ServerMsg::Called { id, hwnd, call });
                    }
                    Route::Refuse => self.refuse(vec![(slot, id)]),
                }
            }
            ClientMsg::Answer { id, reply } => {
                // An answer that is not this client's to give (late, or for
                // another client's call) is dropped.
                if let Some((caller, id)) = self.calls.answer(slot, id)
                    && let Some(c) = self.clients.get(&caller) {
                    c.send(&ServerMsg::Answered { id, reply });
                }
            }
            ClientMsg::Confine => {
                let own = own_namespace();
                let c = self.clients.get_mut(&slot).expect("checked");
                c.confined = true;
                self.model.confine(slot);
                // Its namespace names its package only when it is not the
                // server's own (a package run without namespaces).
                let namespace = c.namespace.filter(|_| peer_confined(own, c.namespace));
                self.services.confine(slot, namespace);
                self.state_due = Instant::now();
            }
            // The session's input to this program only, while the window is
            // drawn; refused, it stays modal within its own program.
            ClientMsg::SystemModal { frame, window } => {
                let own = |h: u32| h == 0 || handle_in_slot(h, slot);
                if !own(frame) || !own(window) || !self.model.set_system_modal(slot, frame, window) {
                    warn!("[desktop] client {slot} may not have the system-modal window: refused");
                }
                self.tell_system_modal();
            }
            ClientMsg::FlushDone { token } => {
                if let Some(Dump { flush: Some((t, waiting)), .. }) = self.dump.as_mut()
                    && *t == token {
                    waiting.remove(&slot);
                }
            }
        }
        Ok(())
    }

    /// Tell the programs of a new system-modal window, or that it is over,
    /// and one whose hold the user ended of that.
    fn tell_system_modal(&mut self) {
        if let Some(c) = self.model.take_newly_let_go().and_then(|c| self.clients.get(&c)) { c.send(&ServerMsg::SystemModalEnded); }
        let window = self.model.modal_window();
        if window != self.announced_modal {
            self.announced_modal = window;
            self.broadcast(&ServerMsg::SystemModal { window });
        }
    }

    fn apply(&mut self, fx: Effects) {
        self.tell_system_modal();
        if fx.capture_lost { self.mouse.capture(self.model.capture().is_some()); }
        if let Some((client, frame, new_active, seq)) = fx.deactivate
            && let Some(c) = self.clients.get(&client) {
            c.send(&ServerMsg::Deactivate { frame, new_active, seq });
        }
        if !self.full {
            self.damage.extend(fx.damage);
            if self.damage.len() > MAX_PENDING_DAMAGE {
                self.damage.clear();
                self.full = true;
            }
        }
        let active = self.model.active().map_or(0, |(_, f)| f);
        if active != self.announced_active {
            self.announced_active = active;
            // In the record at once: a package's word for it, which is all
            // the next server could have otherwise, does not count.
            self.state_due = Instant::now();
            self.broadcast(&ServerMsg::Active { frame: active });
            // A confined client gets the clipboard as it becomes active.
            if let Some((slot, _)) = self.model.active()
                && let Some(c) = self.clients.get(&slot).filter(|c| c.confined) {
                c.send(&ServerMsg::Clipboard(self.clipboard.clone()));
            }
            self.typing.moved(self.model.active().map(|(slot, _)| slot));
            // The input method follows the newly active client's control.
            self.follow_text_kind();
        }
    }

    /// Whether client `slot` is a package's process (module comment).
    fn is_confined(&self, slot: u32) -> bool {
        self.clients.get(&slot).is_some_and(|c| c.confined)
    }

    /// Whether client `slot` has the session's active frame.
    fn is_active(&self, slot: u32) -> bool {
        self.model.active().is_some_and(|(c, _)| c == slot)
    }

    fn may_take_pointer(&self, slot: u32) -> bool {
        self.model.may_take_pointer(slot)
    }

    /// Client `slot`'s text is the session's clipboard: on the host's, and
    /// sent to the other clients.
    fn take_clipboard(&mut self, slot: u32, text: String) {
        match self.video.clipboard().set_clipboard_text(&text) {
            Ok(()) => self.clipboard_watch.set_by_us(Instant::now()),
            Err(e) => warn!("[desktop] cannot set the host clipboard: {e}"),
        }
        let old = std::mem::replace(&mut self.clipboard, text);
        self.clipboard_watch.replaced(old, &self.clipboard);
        self.clipboard_serials.text = next_serial(self.clipboard_serials.text);
        self.send_clipboard(Some(slot));
    }

    /// Send the session's clipboard to every client but `except`, and to a
    /// confined one only while it is active.
    fn send_clipboard(&self, except: Option<u32>) {
        let active = self.model.active().map(|(c, _)| c);
        for (s, c) in &self.clients {
            if Some(*s) == except || (c.confined && active != Some(*s)) { continue; }
            c.send(&ServerMsg::Clipboard(self.clipboard.clone()));
        }
    }

    /// Show client `slot`'s notification (its call `id`) on the host's
    /// desktop (ADR-0171): on the worker, so that the main loop never
    /// waits on the host's bus; `Err` with the return code when it is
    /// refused at once (the session's limit).
    #[allow(clippy::too_many_arguments)]
    fn host_notify(&mut self, slot: u32, id: u32, summary: String, body: String, image: Option<crate::desktop::proto::NoteImage>,
                   actions: Vec<(String, String)>, hwnd: u32, user: u64) -> Result<(), u32> {
        use crate::hostbus::notifier::{self, HostNotifications, Notifier};
        if self.notifier.is_none() {
            let (tx, wake) = (self.tx.clone(), self.wake.clone());
            let notifier = Notifier::spawn(HostNotifications::session(), move |(slot, id, target, keys): NoteJob, rc, host_id| {
                let watch = host_id.filter(|_| target.1 != 0).map(|h| (h, target, keys));
                let _ = tx.send(Incoming::Notified { slot, id, rc, watch });
                wake.wake();
            });
            match notifier {
                Ok(n) => self.notifier = Some(n),
                Err(e) => {
                    warn!("[desktop] cannot start the host notifications' worker: {e}");
                    return Err(crate::loader::constants::ERROR_NOT_SUPPORTED);
                }
            }
        }
        // Its events are heard from before it is shown, so none is missed.
        if hwnd != 0 && !self.hearing {
            let (tx, wake) = (self.tx.clone(), self.wake.clone());
            match notifier::listen(crate::hostbus::HostBus::session, move |ev| {
                let _ = tx.send(Incoming::HostEvent(ev));
                wake.wake();
            }) {
                Ok(()) => self.hearing = true,
                Err(e) => warn!("[desktop] cannot hear the host notifications' events: {e}"),
            }
        }
        let keys = actions.iter().map(|(k, _)| k.clone()).collect();
        let n = self.notifier.as_mut().expect("started above");
        // Checked again as the host's image (the packet's was when read).
        let image = image.and_then(|i| crate::hostbus::Image::new(i.width, i.height, i.rgba));
        n.submit((slot, id, (slot, hwnd, user), keys), summary, body, image, actions, Instant::now())?;
        self.notifying.insert((slot, id));
        Ok(())
    }

    /// Tell the callers of `calls` that they failed.
    fn refuse(&self, calls: Vec<Refusal>) {
        for (caller, id) in calls {
            if let Some(c) = self.clients.get(&caller) {
                c.send(&ServerMsg::Answered { id, reply: WinReply::Failed });
            }
        }
    }

    /// Forget client `slot` (its slot is freed when its reader reports
    /// `Gone`).
    fn remove_client(&mut self, slot: u32) {
        let Some(c) = self.clients.remove(&slot) else { return };
        self.owners.gone(slot);
        self.notifying.retain(|&(s, _)| s != slot);
        self.input_calls.retain(|_, (s, _)| *s != slot);
        c.kill();
        self.comp.forget_client(slot);
        self.forget_program(slot);
        let refused = self.calls.client_gone(slot);
        self.refuse(refused);
        // Nobody waits for the answer: it goes under id 0, no call's.
        if let Some((callee, hwnd, call)) = self.drags.client_gone(slot)
            && let Some(c) = self.clients.get(&callee) {
            c.send(&ServerMsg::Called { id: 0, hwnd, call });
        }
        self.in_flight.gone(slot);
        self.typing.gone(slot, &mut self.queue);
        self.overlays.gone(slot);
        if let Some(Dump { flush: Some((_, waiting)), .. }) = self.dump.as_mut() {
            waiting.remove(&slot);
        }
        if self.clients.is_empty() {
            self.last_gone = Some(Instant::now());
        }
    }

    /// Nothing of the program in `slot` is left in the session's tables.
    fn forget_program(&mut self, slot: u32) {
        let fx = self.model.remove_client(slot);
        // A capture it held ends with it (code review 2026-12-03: the host
        // pointer stayed captured), or is the next one's.
        self.mouse.capture(self.model.capture().is_some());
        self.apply(fx);
        self.announce_work_area();
        let switch_gen = self.services.switch_generation();
        self.services.client_gone(slot);
        if self.services.switch_generation() != switch_gen { self.broadcast(&ServerMsg::SwitchChanged); }
        self.state_due = Instant::now();
    }

    /// Tell every client the session's work area when it changed (a Task
    /// Bar came, went or moved, or the desktop was resized; ADR-0192).
    fn announce_work_area(&mut self) {
        let now = self.model.work_area().map(|a| (a, self.model.session_taskbar()));
        if now != self.work_area {
            self.work_area = now;
            if let Some(((x, y, width, height), taskbar)) = now {
                self.broadcast(&ServerMsg::WorkArea { x, y, width, height, taskbar });
            }
        }
    }

    fn broadcast(&self, m: &ServerMsg) {
        for c in self.clients.values() {
            c.send(m);
        }
    }

    fn begin_quit(&mut self) {
        if self.quitting.is_none() {
            self.quitting = Some(Instant::now());
            // On purpose: its programs end, none comes back (ADR-0224).
            SessionState::remove_from(&self.dir);
            self.broadcast(&ServerMsg::Quit);
        }
    }

    fn sync_clipboard(&mut self) {
        self.clipboard_watch.was_read(Instant::now());
        if let Ok(text) = self.video.clipboard().clipboard_text()
            && text != self.clipboard {
            if !self.clipboard_watch.is_put_back(&text) { self.clipboard_serials.text = next_serial(self.clipboard_serials.text); }
            self.clipboard = text;
            self.send_clipboard(None);
        }
    }

    /// The effects are switched on by the host's answer (ADR-0216): what is
    /// on the desktop already neither opens nor fades in again.
    fn hear_of_motion(&mut self) {
        if self.motion.decided() != Some(true) { return; }
        let mut e = effects::ServerEffects::new(self.script.as_ref().is_some_and(GuiScript::steps_effects));
        e.settle_all(&self.model.draw_list());
        self.effects = Some(e);
    }

    /// Whether a window effect's next picture is due (ADR-0216).
    fn effects_due(&self) -> bool { self.effects.as_ref().is_some_and(effects::ServerEffects::due) }

    fn compose(&mut self) {
        self.draw_processes();
        let (w, h) = self.comp.size();
        // A system-modal box darkens the rest of the desktop, the Task Bar
        // too: what no window of a package can do, so it cannot pass its
        // own for one of Warpine's questions (ADR-0226 addendum).
        let modal = self.model.modal_frame();
        if modal != self.veiled_for {
            self.veiled_for = modal;
            self.veil = modal.and_then(|_| overlays::Veil::new((w as i32, h as i32)));
            self.full = true;
        }
        let mut damage = Damage::new(w as i32, h as i32);
        let full = std::mem::take(&mut self.full);
        if full {
            damage.add_all();
        }
        // The desktop is seen from where the on-screen keyboard moved it to.
        let pan = self.screen_keyboard.pan();
        for a in self.damage.drain(..) {
            damage.add(Rect::at(a.x, a.y.saturating_sub(pan), a.w, a.h));
        }
        if damage.is_empty() && !self.effects_due() { return; }
        let list = self.model.draw_list();
        if let Some(e) = &mut self.effects {
            let pixmap = |slot: u32, id: u32| self.clients.get(&slot)?.pixmaps.get(&id).cloned();
            let rect = |a: &Area| Rect::at(a.x, a.y, a.w, a.h);
            let (bar, buttons) = self.model.minimized_homes();
            let homes = super::window_effects::Homes {
                bar: bar.as_ref().map(rect).unwrap_or_default(),
                buttons: buttons.iter().map(|(f, a)| (*f, rect(a))).collect(),
            };
            for r in e.update(&list, &pixmap, (w as i32, h as i32), &homes) { damage.add(r.offset(0, -pan)); }
        }
        if damage.is_empty() {
            // An effect seen nowhere is paced all the same.
            self.next_frame = crate::gui::pacing::next_deadline(self.next_frame, Instant::now(), self.frame_period);
            return;
        }
        let items: Vec<Placed> = list.iter().filter_map(|(slot, it)| {
            let pixmap = self.clients.get(slot)?.pixmaps.get(&it.pixmap)?;
            Some(Placed { key: (*slot, it.pixmap), pixmap, x: it.x, y: it.y, parts: &it.parts, shadow: it.shadow, frame: it.frame, pose: None, opacity: super::effects::OPAQUE })
        }).collect();
        let mut items = match &self.effects { Some(e) => e.place(items), None => items };
        let mut overlays: Vec<Placed> = self.overlays.placed().collect();
        if let (Some(veil), Some((c, frame))) = (&self.veil, modal)
            && let Some(at) = items.iter().position(|p| p.key.0 == c && p.frame == frame) {
            // The input method's bar lies under it, as the whole desktop
            // does, but for the list of what is typed into the box itself.
            let own = self.overlays.list_of(c);
            let under = overlays.drain(..overlays.len() - usize::from(own)).chain([veil.placed()]).collect::<Vec<_>>();
            items.splice(at..at, under);
        }
        items.extend(overlays);
        for i in &mut items { i.y = i.y.saturating_sub(pan); }
        items.extend(self.screen_keyboard.placed());
        // Over everything, a system-modal box and its veil too (ADR-0231).
        items.extend(self.processes.placed());
        let started = Instant::now();
        self.comp.compose(&items, &damage, full);
        let now = Instant::now();
        let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
        let area: f64 = damage.rects().iter().map(|r| f64::from(r.width()) * f64::from(r.height())).sum();
        self.stats.record_composite(now - started, Duration::ZERO, (area / (w * h)).min(1.0));
        self.stats.record_present(now);
        if let Some(report) = self.stats.take_report(now) {
            log::debug!("desktop server: {report}");
        }
        self.next_frame = crate::gui::pacing::next_deadline(self.next_frame, now, self.frame_period);
    }

    fn should_exit(&self) -> bool {
        if let Some(q) = self.quitting {
            return self.clients.is_empty() || q.elapsed() >= QUIT_TIMEOUT;
        }
        // The user is at the process manager, where programs without a
        // window may be left (ADR-0231).
        if self.processes.manager.window().is_some() { return false; }
        // Programs that still run may come back.
        {
            let slots = self.slots.lock_or_recover();
            if !slots.returning.is_empty() || !slots.arriving.is_empty() { return false; }
        }
        if !self.ever_connected {
            return self.started.elapsed() >= FIRST_CLIENT_TIMEOUT;
        }
        self.clients.is_empty() && self.last_gone.is_some_and(|t| t.elapsed() >= DESKTOP_LINGER)
    }

    /// Stop listening and remove the socket, unless a client connected
    /// meanwhile. Under the desktop lock, which a starting client holds
    /// until its handshake is done, so none can be left connecting.
    fn try_exit(&mut self) -> bool {
        let lock = DesktopLock::take(&self.dir).ok();
        for _ in 0..MAX_MESSAGES_PER_PASS {
            let Ok(m) = self.rx.try_recv() else { break };
            self.on_incoming(m);
        }
        if self.quitting.is_none() && !self.clients.is_empty() {
            return false;
        }
        self.listener.shutdown();
        SessionState::remove_from(&self.dir);
        let _ = std::fs::remove_file(self.dir.join(SOCKET_NAME));
        let _ = std::fs::remove_file(self.dir.join(crate::desktop::client::LOCK_NAME));
        drop(lock);
        // Empty once the session's last process left (ADR-0032).
        let _ = std::fs::remove_dir(&self.dir);
        true
    }
}

/// Hear the input services, one after another, until their launcher ends
/// (ADR-0215).
fn spawn_input_reader(launched: crate::input::client::Launched, tx: Sender<Incoming>, wake: Arc<GuiWake>) -> std::io::Result<()> {
    std::thread::Builder::new().name("input-service".into()).spawn(move || {
        let tell = |m| {
            let heard = tx.send(m).is_ok();
            wake.wake();
            heard
        };
        let mut number = 0u32;
        while let Ok(heard) = launched.hear() {
            let link = match heard {
                crate::input::client::Heard::Choice(said) => if tell(Incoming::InputChoice(said)) { continue } else { return },
                crate::input::client::Heard::Link(link) => Arc::new(link),
            };
            number = number.wrapping_add(1);
            let n = number;
            if !tell(Incoming::InputLink(n, link.clone())) { return; }
            // Each service's words by a thread that ends with it: the
            // launcher has more to say meanwhile.
            let (tx, wake) = (tx.clone(), wake.clone());
            let reads = std::thread::Builder::new().name("input-link".into()).spawn(move || {
                while let Ok(said) = link.receive() {
                    if tx.send(Incoming::InputSays(n, said)).is_err() { return; }
                    wake.wake();
                }
                let _ = tx.send(Incoming::InputGone(n));
                wake.wake();
            });
            if let Err(e) = reads {
                warn!("[desktop] nothing reads the input service: {e}");
                if !tell(Incoming::InputGone(n)) { return; }
            }
        }
        warn!("[desktop] the input methods' launcher ended: none until the next desktop");
        tell(Incoming::InputOver);
    })?;
    Ok(())
}

/// Accept connections; each gets a thread of its own that checks the peer,
/// does the handshake (at most `HANDSHAKE_TIMEOUT`) and reads the client's
/// messages. The acceptor itself never waits for a client (ADR-0156).
fn spawn_acceptor(listener: Arc<Listener>, tx: Sender<Incoming>, slots: Arc<Mutex<Slots>>,
                  wake: Arc<GuiWake>) -> std::io::Result<()> {
    std::thread::Builder::new().name("desktop-accept".into()).spawn(move || {
        let me = own_uid();
        let handshakes = Arc::new(AtomicUsize::new(0));
        loop {
            let conn = match listener.accept() {
                Ok(c) => c,
                // Out of descriptors or memory: try again later (code review
                // 2026-12-03: one EMFILE ended accepting for good).
                Err(e) if matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS
                                                         | libc::ENOMEM | libc::ECONNABORTED)) => {
                    warn!("[desktop] accept: {e}");
                    std::thread::sleep(ACCEPT_BACKOFF);
                    continue;
                }
                Err(_) => return, // the listener was shut down
            };
            if conn.peer_uid().ok() != Some(me) {
                warn!("[desktop] refused a connection from another user");
                continue;
            }
            if handshakes.fetch_add(1, Ordering::AcqRel) >= MAX_HANDSHAKES {
                handshakes.fetch_sub(1, Ordering::AcqRel);
                warn!("[desktop] too many connections in their handshake; refused one");
                continue;
            }
            let (tx, wake, slots, handshakes) = (tx.clone(), wake.clone(), slots.clone(), handshakes.clone());
            let spawned = std::thread::Builder::new().name("desktop-client".into()).spawn(move || {
                client_thread(conn, &slots, HANDSHAKE_TIMEOUT, &tx, &wake, || {
                    handshakes.fetch_sub(1, Ordering::AcqRel);
                });
            });
            if spawned.is_err() {
                warn!("[desktop] cannot start a client thread");
            }
        }
    })?;
    Ok(())
}

/// One connection: its handshake (`handshake_done` runs after it), its
/// messages, then its slot freed. Only here: `Gone` is in the channel before
/// any `Connected` of a client that takes the slot again, and the main
/// thread never frees slots itself (code review 2026-12-04: it freed them
/// a second time, taking one from the client that had it next).
fn client_thread(conn: Conn, slots: &Mutex<Slots>, timeout: Duration, tx: &Sender<Incoming>,
                 wake: &GuiWake, handshake_done: impl FnOnce()) {
    let said = handshake(&conn, slots, timeout);
    handshake_done();
    let Some(peer) = said else { return };
    serve_client(Arc::new(conn), peer, tx, wake);
    slots.lock_or_recover().used.remove(&peer.slot);
}

/// Read client `slot`'s messages until its connection ends, then report
/// `Gone`. Stops reading while `MAX_QUEUED_MESSAGES` of them wait.
fn serve_client(conn: Arc<Conn>, peer: Peer, tx: &Sender<Incoming>, wake: &GuiWake) {
    let slot = peer.slot;
    let _ = tx.send(Incoming::Connected { peer, conn: conn.clone() });
    wake.wake();
    let credit = Arc::new(Credit::default());
    loop {
        let msg = match conn.recv() {
            Ok(Some((packet, fd))) => ClientMsg::decode(&packet).map(|m| (m, fd)).ok(),
            _ => None,
        };
        let Some((msg, fd)) = msg else { break };
        credit.take();
        if tx.send(Incoming::Message { slot, msg, fd, credit: credit.clone() }).is_err() { break; }
        wake.wake();
    }
    conn.shutdown();
    let _ = tx.send(Incoming::Gone { slot });
    wake.wake();
}

/// The desktop's frame period in nanoseconds, which `Welcome` tells each
/// client: set once by the server from its display's refresh rate before
/// it accepts connections (one server per process).
static FRAME_NS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(16_666_667);
/// The session's dp and sp scales in thousandths (ADR-0159), which
/// `Welcome` tells each client: fixed once by the server when it starts.
static SCALE_MILLI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1000);
static TEXT_SCALE_MILLI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1000);

/// Whether a call forwarded to another program asks it to activate one of
/// its frames: `WinSetActiveWindow` (the switch list's too) or
/// `WinSetWindowPos` with `SWP_ACTIVATE`.
fn asks_activation(call: &WinCall) -> bool {
    match call {
        WinCall::Activate => true,
        WinCall::SetPos { fl, .. } => fl & crate::loader::constants::SWP_ACTIVATE != 0,
        _ => false,
    }
}

/// This process's mount namespace, read once (`Server::start`, before
/// any client connects).
static OWN_NAMESPACE: std::sync::OnceLock<Option<Namespace>> = std::sync::OnceLock::new();

fn own_namespace() -> Option<Namespace> {
    *OWN_NAMESPACE.get_or_init(|| crate::bus::server::namespace_of(std::process::id()))
}

/// Whether a client of mount namespace `peer` (`None`: it sent none, or
/// not one) is a package's process, the server being in `own`: one in
/// another namespace, or one that did not say. Without its own the server
/// cannot tell, and confines none by namespace (`Confine` still does).
fn peer_confined(own: Option<Namespace>, peer: Option<Namespace>) -> bool {
    own.is_some() && peer != own
}

/// Read `Hello` (waiting at most `timeout`), give a slot ([`Slots::give`];
/// a program that asks for one not its own gets none) and
/// send `Welcome`: the slot and the mount namespace of the descriptor the
/// `Hello` carried (ADR-0169 step 2's way).
fn handshake(conn: &Conn, slots: &Mutex<Slots>, timeout: Duration) -> Option<Peer> {
    conn.set_recv_timeout(Some(timeout)).ok()?;
    let (packet, fd) = conn.recv().ok()??;
    conn.set_recv_timeout(None).ok()?;
    let (version, rejoin) = match ClientMsg::decode(&packet).ok()? {
        ClientMsg::Hello { version } => (version, None),
        ClientMsg::Rejoin { version, slot } => (version, Some(slot)),
        _ => return None,
    };
    let namespace = fd.as_ref().and_then(crate::bus::server::namespace_of_fd);
    let frame_ns = FRAME_NS.load(Ordering::Relaxed);
    let (scale, text_scale) = (SCALE_MILLI.load(Ordering::Relaxed), TEXT_SCALE_MILLI.load(Ordering::Relaxed));
    let (w, h) = crate::loader::constants::desktop_size();
    if version != PROTOCOL_VERSION {
        let _ = conn.try_send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 0, width: w, height: h, frame_ns, scale, text_scale }.encode());
        return None;
    }
    // The process at the other end, as the kernel knows it.
    let process = conn.peer_pid().ok().and_then(|pid| proc_start_time(pid).map(|start| Identity { pid, start }));
    let (slot, known) = slots.lock_or_recover().give(rejoin, process)?;
    if !matches!(conn.try_send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot, width: w, height: h, frame_ns, scale, text_scale }.encode()), Ok(true)) {
        let mut s = slots.lock_or_recover();
        s.used.remove(&slot);
        if let Some(k) = s.arriving.remove(&slot) { s.returning.insert(slot, k); }
        return None;
    }
    Some(Peer { slot, namespace, process, known })
}

/// Whether `input` can move where later input goes (another active frame,
/// a capture, a focus change): a button, a key, typed text or a drop.
/// Pointer moves and wheel turns cannot (ADR-0160).
fn moves_input(input: &Input) -> bool {
    !matches!(input, Input::Motion { .. } | Input::Wheel { .. })
}

/// The next input event to hand out, and the client it goes to (`None`:
/// no client takes it, and it is dropped), taken off `queue`; `None` when
/// the queue is empty or its first event must wait (ADR-0160), which holds
/// back those behind it. The target is looked up without routing first; a
/// button is routed (who holds the pointer) only once it goes.
fn next_input(queue: &mut VecDeque<Input>, model: &mut DesktopModel, in_flight: &InFlight, typing: &mut typing::Typing)
    -> Option<(Input, Option<u32>)> {
    // A system-modal message box (MB_SYSTEMMODAL, round six): its program
    // takes the keys, and pointer input for any other is dropped (a
    // button's release still counted); Ctrl+Alt+Esc lets go of its hold,
    // and without one of a capture.
    let modal = model.system_modal();
    if let (Some(m), Some(Input::Key { down: true, scancode, mods, .. })) = (modal, queue.front())
        && is_modal_escape(*scancode, *mods) && model.release_system_modal() {
        warn!("[desktop] the user let go of client {m}'s system-modal hold");
        let input = queue.pop_front()?;
        return Some((input, None));
    }
    if let (None, Some(Input::Key { down: true, scancode, mods, .. })) = (modal, queue.front())
        && is_modal_escape(*scancode, *mods) && let Some(c) = model.release_capture() {
        warn!("[desktop] the user took the pointer from client {c}, which had captured it");
        return Some((queue.pop_front()?, None));
    }
    let typed_into = modal.or_else(|| model.key_target());
    typing.do_wants(queue, typed_into, Instant::now());
    if queue.is_empty() { typing.idle(); }
    if typing.waits() { return None; }
    let taken = model.pointer_taken();
    // A click on another window decides first which one is typed into.
    if queue.front().is_some_and(|i| typing.presses_overlay(i, queue.len(), taken)) && in_flight.may_move(typed_into, Instant::now()) { return None; }
    if let Some(input) = typing.on_overlay(queue, typed_into, taken, Instant::now()) { return Some((input, None)); }
    let target = match (queue.front()?, modal) {
        (Input::Motion { x, y, .. } | Input::Wheel { x, y, .. } | Input::Drop { x, y, .. }
         | Input::Button { x, y, .. }, Some(m)) => model.modal_pointer_target(m, *x, *y),
        (Input::Motion { x, y, .. } | Input::Wheel { x, y, .. } | Input::Drop { x, y, .. }
         | Input::Button { x, y, .. }, None) => model.pointer_target(*x, *y),
        (Input::Key { .. } | Input::Text(_) | Input::Compose { .. }, Some(m)) => Some(m),
        (Input::Key { down: true, scancode, mods, .. }, None) if is_window_list_key(*scancode, *mods) =>
            model.window_list_key_target(),
        (Input::Key { .. } | Input::Text(_) | Input::Compose { .. }, None) => model.key_target(),
    };
    if modal.is_some() && target.is_none() {
        let input = queue.pop_front()?;
        typing.went();
        if let Input::Button { button, down, .. } = input { model.dropped_button(button, down); }
        return Some((input, None));
    }
    if let Some(slot) = target && !in_flight.may_send(slot, Instant::now()) {
        return None;
    }
    match typing.head(queue, target, Instant::now()) {
        typing::Head::Goes => {}
        typing::Head::Waits => return None,
        typing::Head::Gone => return next_input(queue, model, in_flight, typing),
    }
    let input = queue.pop_front()?;
    typing.went();
    typing.saw(&input, queue);
    match &input {
        Input::Button { down, button, x, y, .. } => {
            model.route_pointer(*x, *y, down.then_some(*button), (!down).then_some(*button));
        }
        // A release that goes nowhere is no choice of the user's: the
        // client Ctrl+Esc went to keeps the input for its window list
        // (round nine C4).
        Input::Key { down, .. } if *down || target.is_some() => model.key_routed(target),
        _ => {}
    }
    Some((input, target))
}

/// Whether a key press is Ctrl+Esc (without Alt), the window list's key.
fn is_window_list_key(scancode: i32, mods: u16) -> bool {
    let mods = sdl3::keyboard::Mod::from_bits_truncate(mods);
    scancode == sdl3::keyboard::Scancode::Escape as i32
        && mods.intersects(sdl3::keyboard::Mod::LCTRLMOD | sdl3::keyboard::Mod::RCTRLMOD)
        && !mods.intersects(sdl3::keyboard::Mod::LALTMOD | sdl3::keyboard::Mod::RALTMOD)
}

/// Whether a key press is Ctrl+Alt+Esc, the user's way out of a
/// system-modal box's hold on the session (Warpine's own choice,
/// unverified: OS/2 documents none).
fn is_modal_escape(scancode: i32, mods: u16) -> bool {
    let mods = sdl3::keyboard::Mod::from_bits_truncate(mods);
    scancode == sdl3::keyboard::Scancode::Escape as i32
        && mods.intersects(sdl3::keyboard::Mod::LCTRLMOD | sdl3::keyboard::Mod::RCTRLMOD)
        && mods.intersects(sdl3::keyboard::Mod::LALTMOD | sdl3::keyboard::Mod::RALTMOD)
}

/// One input event sent and not read yet.
#[derive(Debug, Clone, Copy)]
struct Sent {
    token: u64,
    slot: u32,
    moves_input: bool,
    at: Instant,
}

/// Input events sent to clients and not read yet, oldest first (ADR-0160),
/// and the clients once found stalled, whose unread events hold the
/// others up for `ORDER_HOLD` only.
#[derive(Debug, Default)]
struct InFlight(VecDeque<Sent>, HashSet<u32>);

impl InFlight {
    /// Whether an event for client `slot` may go at `now`: the client has
    /// fewer than `MAX_IN_FLIGHT` unread, and no other client has an
    /// unread event that may move where input goes (one once found
    /// stalled: for less than `ORDER_HOLD`).
    fn may_send(&self, slot: u32, now: Instant) -> bool {
        let mine = self.0.iter().filter(|s| s.slot == slot).count();
        mine < MAX_IN_FLIGHT && !self.may_move(Some(slot), now)
    }

    /// Whether a client other than `target`, where input goes at `now`, has
    /// an unread event that may move it elsewhere.
    fn may_move(&self, target: Option<u32>, now: Instant) -> bool {
        self.0.iter().any(|s| Some(s.slot) != target && s.moves_input
            && (!self.1.contains(&s.slot) || now.saturating_duration_since(s.at) < ORDER_HOLD))
    }

    /// Client `slot` was found stalled: from now on its unread events hold
    /// the others up for `ORDER_HOLD` only.
    fn mark_slow(&mut self, slot: u32) {
        self.1.insert(slot);
    }

    /// Client `slot` is gone: its slot may be another client's next.
    fn gone(&mut self, slot: u32) {
        self.forget(slot);
        self.1.remove(&slot);
    }

    fn sent(&mut self, token: u64, slot: u32, moves_input: bool, at: Instant) {
        self.0.push_back(Sent { token, slot, moves_input, at });
    }

    /// Client `slot` read event `token`. Only that one: a client takes an
    /// event that queued nothing (a frame drag its renderer handles) at
    /// once, before earlier ones its program has not read yet.
    fn read(&mut self, token: u64, slot: u32) {
        self.0.retain(|s| s.token != token || s.slot != slot);
    }

    /// Client `slot` is gone or unresponsive: its unread events no longer count.
    fn forget(&mut self, slot: u32) {
        self.0.retain(|s| s.slot != slot);
    }

    /// A client with an event unread for `limit` or longer.
    fn stalled(&self, now: Instant, limit: Duration) -> Option<u32> {
        self.0.iter().find(|s| now.saturating_duration_since(s.at) >= limit).map(|s| s.slot)
    }

    fn is_empty(&self) -> bool { self.0.is_empty() }
}

/// The session's one host pointer among its programs: each client sets
/// the pointer of its own process (`WinSetPointer`, and the controls'
/// pointers), and sends it only when that changes, so the server keeps
/// each client's last one and shows the pointer of the client the pointer
/// is with, the one its moves and buttons go to (a program's text cursor
/// stayed over another program's windows, 2026-12-14).
#[derive(Default)]
struct PointerOwners {
    /// Each client's last pointer (`None`: hidden).
    shapes: HashMap<u32, Option<PointerShape>>,
    /// The client the pointer's input last went to.
    current: Option<u32>,
}

impl PointerOwners {
    /// Client `slot` (`confined`: a package's process) asks for `shape`:
    /// kept, and the shape to show now when the pointer is with it, or
    /// with no client yet and it is not confined (code review 2026-12-14:
    /// a package's process set the host pointer before the first input
    /// and after the current client went).
    fn asked(&mut self, slot: u32, confined: bool, shape: Option<PointerShape>) -> Option<Option<PointerShape>> {
        self.shapes.insert(slot, shape.clone());
        match self.current {
            Some(c) => (c == slot).then_some(shape),
            None => (!confined).then_some(shape),
        }
    }

    /// The pointer's input goes to no client (bare desktop): the arrow,
    /// when it was with one.
    fn left(&mut self) -> Option<Option<PointerShape>> {
        self.current.take().map(|_| Some(PointerShape::System(SystemPointer::Arrow)))
    }

    /// The pointer's input goes to client `slot`: the shape to show when it
    /// came from another client, the arrow for one that never asked.
    fn entered(&mut self, slot: u32) -> Option<Option<PointerShape>> {
        if self.current == Some(slot) { return None; }
        self.current = Some(slot);
        Some(self.shapes.get(&slot).cloned().unwrap_or(Some(PointerShape::System(SystemPointer::Arrow))))
    }

    /// Client `slot` is gone.
    fn gone(&mut self, slot: u32) {
        self.shapes.remove(&slot);
        if self.current == Some(slot) { self.current = None; }
    }
}

#[cfg(test)]
mod tests {
    //! Hostile peers (ADR-0156): none of them can stall the server.
    use super::*;

    /// Round ten K2: the clipboard's serials start at 1 and never come
    /// back to 0, which a program's "never read" is.
    #[test]
    fn the_clipboard_serials_are_never_0() {
        assert_eq!(ClipboardSerials::default(), ClipboardSerials { text: 1, metafile: 1 });
        assert_eq!(next_serial(1), 2);
        assert_eq!(next_serial(u32::MAX), 1, "past the last, back to 1: 0 is a program's never read");
        assert_eq!(ClipboardSerials { text: 3, metafile: 9 }.reply(), WinReply::Serials { text: 3, metafile: 9 });
    }

    /// Round nine P4: the server's own sets come back as events, which
    /// do not count as the host reporting changes; until an outside one
    /// comes, every read goes to the host.
    #[test]
    fn the_clipboard_watch_tells_its_own_sets_from_outside_changes() {
        use super::{ClipboardWatch, CLIPBOARD_ECHO, CLIPBOARD_REREAD};
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut w = ClipboardWatch::new(t0);
        assert!(w.reread(ms(10)), "no event yet: every read");
        // A host that echoes only the server's own sets.
        w.set_by_us(ms(20));
        w.event(ms(30));
        w.was_read(ms(30));
        assert!(w.reread(ms(40)), "its echo is no outside change");
        w.set_by_us(ms(100));
        w.set_by_us(ms(110));
        w.event(ms(120));
        w.event(ms(130));
        assert!(w.reread(ms(140)), "two sets, two echoes");
        // An outside change: from then on, reads only after a while.
        w.event(ms(200));
        w.was_read(ms(200));
        assert!(!w.reread(ms(300)));
        assert!(w.reread(ms(200) + CLIPBOARD_REREAD));
        // An echo that never came does not swallow a later outside event.
        let mut w = ClipboardWatch::new(t0);
        w.set_by_us(ms(0));
        w.event(ms(0) + CLIPBOARD_ECHO + Duration::from_millis(1));
        w.was_read(ms(600));
        assert!(!w.reread(ms(700)), "a late event is the host's");
    }

    #[test]
    fn a_text_the_clipboard_manager_puts_back_is_no_new_copy() {
        let mut w = super::ClipboardWatch::new(std::time::Instant::now());
        assert!(!w.is_put_back(""));
        w.replaced("old".into(), "");
        w.replaced(String::new(), "");
        assert!(w.is_put_back("old"));
        assert!(!w.is_put_back("old"), "once");
        w.replaced("old".into(), "");
        assert!(!w.is_put_back("new") && !w.is_put_back("old"));
        w.replaced("old".into(), "");
        w.replaced(String::new(), "new");
        assert!(!w.is_put_back("old"), "the program copied a text of its own");
    }

    /// The host pointer follows the program the pointer is with: a
    /// program's pointer is shown while its input goes to it, kept while
    /// another's shows, and shown again when the pointer comes back; a
    /// program that never asked shows the arrow (2026-12-14: an editor's
    /// text cursor stayed over the Workplace Shell's windows).
    #[test]
    fn the_host_pointer_follows_the_program_the_pointer_is_with() {
        let text = || Some(PointerShape::System(SystemPointer::Text));
        let arrow = || Some(PointerShape::System(SystemPointer::Arrow));
        let (editor, shell) = (1, 2);
        let mut o = PointerOwners::default();
        assert_eq!(o.entered(editor), Some(arrow()), "a program that never asked: the arrow");
        assert_eq!(o.entered(editor), None, "still with it: nothing to change");
        assert_eq!(o.asked(editor, false, text()), Some(text()), "its own pointer, shown at once");
        assert_eq!(o.entered(shell), Some(arrow()), "another program: its pointer, not the editor's");
        assert_eq!(o.asked(editor, false, text()), None, "the editor's ask waits while the pointer is elsewhere");
        assert_eq!(o.asked(shell, false, None), Some(None), "the shell hides its pointer");
        assert_eq!(o.entered(editor), Some(text()), "back at the editor: its kept pointer");
        o.gone(editor);
        assert_eq!(o.entered(shell), Some(None), "the shell's kept (hidden) pointer");
        assert_eq!(o.entered(editor), Some(arrow()), "a slot used again starts with the arrow");
        // Over the bare desktop: the arrow, and then nobody has the pointer.
        assert_eq!(o.left(), Some(arrow()));
        assert_eq!(o.left(), None, "already shown");
        let package = 3;
        assert_eq!(o.asked(package, true, text()), None, "a package's process sets no pointer while nobody has it");
        assert_eq!(o.asked(shell, false, None), Some(None), "a program outside packages does");
        assert_eq!(o.entered(package), Some(text()), "the package's own pointer, once the pointer is with it");
    }

    #[test]
    fn input_goes_ahead_to_a_slow_reader_and_waits_only_behind_focus_moves() {
        let t0 = Instant::now();
        let mut f = InFlight::default();
        assert!(f.may_send(1, t0) && f.may_send(2, t0) && f.is_empty());
        // Pointer moves and wheel turns unread by client 1 hold up no one.
        f.sent(1, 1, false, t0);
        f.sent(2, 1, false, t0);
        assert!(f.may_send(1, t0) && f.may_send(2, t0));
        // A click unread by client 1: more for client 1 goes ahead, input
        // for client 2 waits (the click may make client 1 active).
        f.sent(3, 1, true, t0);
        assert!(f.may_send(1, t0));
        assert!(!f.may_send(2, t0));
        // Read out of order: only the event named counts as read.
        f.read(1, 1);
        assert!(!f.may_send(2, t0));
        f.read(3, 1);
        assert!(f.may_send(2, t0), "the click was read");
        // A token of another client is not this one's.
        f.read(2, 9);
        assert!(!f.is_empty());
        f.read(2, 1);
        assert!(f.is_empty());
        // At most MAX_IN_FLIGHT unread for one client.
        for t in 0..MAX_IN_FLIGHT as u64 { f.sent(100 + t, 1, false, t0); }
        assert!(!f.may_send(1, t0) && f.may_send(2, t0));
    }

    /// A client never found stalled keeps the strict order however long it
    /// takes; one found stalled once holds the others up for `ORDER_HOLD`
    /// only at its later clicks (round four: each stalled them for
    /// `INPUT_STALL`), until its slot is another client's.
    #[test]
    fn a_client_found_stalled_holds_the_others_up_for_a_moment_only() {
        let t0 = Instant::now();
        let mut f = InFlight::default();
        f.sent(1, 1, true, t0);
        assert!(!f.may_send(2, t0 + ORDER_HOLD * 3), "a slow but answering client keeps the order");
        f.forget(1);
        f.mark_slow(1);
        f.sent(2, 1, true, t0);
        assert!(!f.may_send(2, t0 + ORDER_HOLD - Duration::from_millis(1)));
        assert!(f.may_send(2, t0 + ORDER_HOLD), "past the hold, input goes on");
        f.gone(1);
        f.sent(3, 1, true, t0);
        assert!(!f.may_send(2, t0 + ORDER_HOLD * 3), "a new client in the slot keeps the order");
    }

    #[test]
    fn a_client_that_does_not_read_is_found_and_forgotten() {
        let t0 = Instant::now();
        let mut f = InFlight::default();
        f.sent(1, 1, true, t0);
        f.sent(2, 2, false, t0 + Duration::from_secs(1));
        assert_eq!(f.stalled(t0 + Duration::from_millis(4999), INPUT_STALL), None);
        assert_eq!(f.stalled(t0 + INPUT_STALL, INPUT_STALL), Some(1));
        f.forget(1);
        assert!(f.may_send(2, t0) && f.may_send(3, t0), "its click no longer holds input up");
        assert_eq!(f.stalled(t0 + INPUT_STALL, INPUT_STALL), None);
        assert_eq!(f.stalled(t0 + Duration::from_secs(6), INPUT_STALL), Some(2));
    }

    #[test]
    fn only_pointer_moves_and_wheel_turns_leave_the_input_where_it_is() {
        assert!(!moves_input(&Input::Motion { x: 0, y: 0, dx: 1, dy: 1, buttons: 0, touch: false }));
        assert!(!moves_input(&Input::Wheel { x: 0, y: 0, steps: 1, h_steps: 0, touch: false }));
        assert!(moves_input(&Input::Button { down: true, button: 1, clicks: 1, x: 0, y: 0, touch: false }));
        assert!(moves_input(&Input::Key { down: true, scancode: 4, keycode: 97, mods: 0, repeat: false }));
        assert!(moves_input(&Input::Text("a".into())));
        assert!(moves_input(&Input::Drop { x: 0, y: 0, paths: vec![] }));
    }

    /// A program comes back to its own slot, no process to another's; the
    /// slots waited for are given to nobody else (ADR-0224).
    #[test]
    fn a_slot_goes_back_only_to_the_process_that_had_it() {
        let me = |c: &Conn| { let pid = c.peer_pid().unwrap(); (pid, proc_start_time(pid).unwrap()) };
        let (server, client) = Conn::pair().unwrap();
        let (pid, start) = me(&server);
        let known = |slot, pid, start| (slot, Known { slot, pid, start, confined: true, namespace: None });
        let slots = Mutex::new(Slots { returning: [known(0, pid, start + 1), known(1, pid, start)].into(), ..Slots::default() });
        let ask = |server: &Conn, client: &Conn, rejoin| {
            let hello = match rejoin {
                None => ClientMsg::Hello { version: PROTOCOL_VERSION },
                Some(slot) => ClientMsg::Rejoin { version: PROTOCOL_VERSION, slot },
            };
            client.send(&hello.encode(), None).unwrap();
            handshake(server, &slots, Duration::from_secs(5)).map(|p| (p.slot, p.known.is_some()))
        };
        assert_eq!(ask(&server, &client, Some(0)), None, "an earlier process of the same ID");
        assert_eq!(ask(&server, &client, Some(7)), None, "a slot nobody had");
        assert_eq!(ask(&server, &client, None), Some((2, false)), "a new program: past those waited for");
        assert_eq!(ask(&server, &client, Some(1)), Some((1, true)));
        assert_eq!(ask(&server, &client, Some(1)), None, "once");
        assert_eq!(slots.lock_or_recover().returning.len(), 1, "the other still waited for");
        assert!(slots.lock_or_recover().arriving.contains_key(&1), "in the record until the server has it as a client");
    }

    #[test]
    fn a_silent_connection_times_out_in_its_handshake() {
        let (server, _client) = Conn::pair().unwrap();
        let slots = Mutex::new(Slots::default());
        let t = Instant::now();
        assert_eq!(handshake(&server, &slots, Duration::from_millis(100)), None);
        assert!(t.elapsed() < Duration::from_secs(5), "gave up");
        assert!(slots.lock_or_recover().used.is_empty(), "no slot taken");
    }

    #[test]
    fn a_hello_gets_the_lowest_free_slot() {
        let (server, client) = Conn::pair().unwrap();
        let slots = Mutex::new(Slots { used: [0].into(), ..Slots::default() });
        client.send(&ClientMsg::Hello { version: PROTOCOL_VERSION }.encode(), None).unwrap();
        assert_eq!(handshake(&server, &slots, Duration::from_secs(5)).map(|p| (p.slot, p.namespace)), Some((1, None)));
        let (p, _) = client.recv().unwrap().unwrap();
        let Ok(ServerMsg::Welcome { slot: 1, frame_ns, .. }) = ServerMsg::decode(&p) else { panic!("no Welcome") };
        assert_eq!(frame_ns, FRAME_NS.load(Ordering::Relaxed), "the desktop's frame period");
    }

    /// `dispatch_input`'s order (ADR-0160): events for a client reading
    /// slowly go ahead, a key for another client waits behind an unread
    /// click and holds back what follows it, and a button held is routed
    /// only once it goes.
    #[test]
    fn input_is_handed_out_in_order_and_held_behind_an_unread_click() {
        use crate::desktop::proto::{Activation, Area, Item, Update};
        let frame = |c: u32| c << 20 | 1;
        let update = |c: u32, x: i32, active: u32| Update {
            active: Activation { frame: active, seq: 1 }, raised: vec![], lowered: vec![], damage: vec![], overlay: None, overlay_takes_input: false, desktop: 0, taskbar: 0, taskbar_strip: 0, taskbar_buttons: vec![],
            items: vec![Item { effect: 0, shadow: 0, frame: frame(c), pixmap: 1, x, y: 0, parts: vec![Area::new(0, 0, 100, 100)] }],
        };
        let mut model = DesktopModel::new();
        model.update(1, &update(1, 0, frame(1)), |f| f >> 20 == 1);
        model.update(2, &update(2, 200, 0), |f| f >> 20 == 2);
        assert_eq!(model.key_target(), Some(1));
        let motion = |x| Input::Motion { x, y: 10, dx: 1, dy: 0, buttons: 0, touch: false };
        let press = |down, x| Input::Button { down, button: 1, clicks: 1, x, y: 10, touch: false };
        let key = Input::Key { down: true, scancode: 4, keycode: 97, mods: 0, repeat: false };
        let mut queue = VecDeque::from([motion(10), motion(250), press(true, 250), key.clone(), motion(20)]);
        let mut flight = InFlight::default();
        let t0 = Instant::now();
        let mut token = 0;
        let mut send = |q: &mut VecDeque<Input>, m: &mut DesktopModel, f: &mut InFlight| {
            let (input, target) = next_input(q, m, f, &mut Default::default())?;
            token += 1;
            if let Some(slot) = target { f.sent(token, slot, moves_input(&input), t0); }
            Some((token, input, target))
        };
        // Client 1 has not read its move: client 2's move and click go anyway.
        assert_eq!(send(&mut queue, &mut model, &mut flight), Some((1, motion(10), Some(1))));
        assert_eq!(send(&mut queue, &mut model, &mut flight), Some((2, motion(250), Some(2))));
        assert_eq!(model.pointer_target(10, 10), Some(1), "no button routed yet");
        assert_eq!(send(&mut queue, &mut model, &mut flight), Some((3, press(true, 250), Some(2))));
        assert_eq!(model.pointer_target(10, 10), Some(2), "client 2 holds the pointer");
        // The key is client 1's (its frame is active) but waits for the
        // click to be read; the move behind it waits too.
        assert_eq!(send(&mut queue, &mut model, &mut flight), None);
        assert_eq!(queue.len(), 2);
        flight.read(3, 2);
        assert_eq!(send(&mut queue, &mut model, &mut flight), Some((4, key, Some(1))));
        // The move goes to client 2, which holds the pointer (its button is
        // down), so it waits until client 1 has read the key.
        assert_eq!(send(&mut queue, &mut model, &mut flight), None);
        flight.read(4, 1);
        assert_eq!(send(&mut queue, &mut model, &mut flight), Some((5, motion(20), Some(2))));
        assert_eq!(send(&mut queue, &mut model, &mut flight), None, "empty");
    }

    /// The mode indicator lies over every window, but not over an open menu
    /// or a capture, and a click on it waits until the click before it has
    /// said which window is typed into (review of round fifty-six).
    #[test]
    fn a_click_on_the_indicator_switches_the_right_program() {
        use crate::desktop::proto::{Activation, Area, Item, Update};
        let frame = |c: u32| c << 20 | 1;
        let item = |c: u32, x: i32| Item { effect: 0, shadow: 0, frame: frame(c), pixmap: 1, x, y: 0, parts: vec![Area::new(0, 0, 100, 100)] };
        let update = |c: u32, x: i32, active: u32, seq: u32, menu: bool|
            Update { active: Activation { frame: active, seq }, raised: vec![], lowered: vec![], damage: vec![], overlay: menu.then(|| item(c, x)),
                     overlay_takes_input: menu, desktop: 0, taskbar: 0, taskbar_strip: 0, taskbar_buttons: vec![], items: vec![item(c, x)] };
        let owner = |c: u32| move |f: u32| f >> 20 == c;
        let mut model = DesktopModel::new();
        model.set_screen(640, 480);
        model.update(1, &update(1, 0, frame(1), 1, false), owner(1));
        model.update(2, &update(2, 200, 0, 0, false), owner(2));
        let mut t = typing::Typing::default();
        t.set_engine(true, &mut VecDeque::new());
        let place = Rect::at(50, 50, 20, 20);
        t.bar_is(Some(typing::BarPlace { area: place, cells: vec![(place, typing::Cell::Mode)] }));
        let click = |down| Input::Button { down, button: 1, clicks: 1, x: 55, y: 55, touch: false };
        let (mut q, mut flight) = (VecDeque::from([click(true), click(false)]), InFlight::default());
        for _ in 0..2 { t.queued(); }
        flight.sent(1, 2, true, Instant::now());
        assert_eq!(next_input(&mut q, &mut model, &flight, &mut t), None, "client 2 may become active yet");
        model.update(1, &update(1, 0, 0, 2, false), owner(1));
        model.update(2, &update(2, 200, frame(2), 1, false), owner(2));
        flight.read(1, 2);
        assert_eq!(next_input(&mut q, &mut model, &flight, &mut t), Some((click(true), None)));
        assert!(matches!(t.asks()[..], [typing::Ask::Field { slot: 2, .. }]));
        t.gone(2, &mut q);
        assert_eq!(next_input(&mut q, &mut model, &flight, &mut t), Some((click(false), None)));
        // Client 2's menu there gets the click.
        assert!(!model.menu_over(&Area::new(50, 50, 20, 20)));
        model.update(2, &update(2, 0, frame(2), 1, true), owner(2));
        assert!(model.menu_over(&Area::new(50, 50, 20, 20)) && !model.menu_over(&Area::new(100, 50, 20, 20)));
        q.extend([click(true), click(false)]);
        assert_eq!(next_input(&mut q, &mut model, &flight, &mut t), Some((click(true), Some(2))));
        assert_eq!(next_input(&mut q, &mut model, &flight, &mut t), Some((click(false), Some(2))));
        // And so does a capture without a button down.
        model.update(2, &update(2, 200, frame(2), 1, false), owner(2));
        model.set_capture(2, true);
        q.push_back(click(true));
        assert_eq!(next_input(&mut q, &mut model, &flight, &mut t), Some((click(true), Some(2))));
    }

    /// MB_SYSTEMMODAL across programs (round six): while client 2's
    /// system-modal box is drawn, a click on client 1 is dropped unrouted
    /// and keys go to client 2; once the box ends, or its frame is no
    /// longer drawn, or client 2 is gone, input goes where it went before.
    /// A confined client is refused.
    #[test]
    fn a_system_modal_box_takes_the_sessions_input() {
        use crate::desktop::proto::{Activation, Area, Item, Update};
        let frame = |c: u32| c << 20 | 1;
        let boxed = |c: u32| c << 20 | 2;
        let update = |c: u32, x: i32, active: u32, with_box: bool| {
            let mut items = vec![Item { effect: 0, shadow: 0, frame: frame(c), pixmap: 1, x, y: 0, parts: vec![Area::new(0, 0, 100, 100)] }];
            if with_box {
                items.push(Item { effect: 0, shadow: 0, frame: boxed(c), pixmap: 2, x: x + 10, y: 10, parts: vec![Area::new(0, 0, 50, 30)] });
            }
            Update { active: Activation { frame: active, seq: 1 }, raised: vec![], lowered: vec![], damage: vec![], overlay: None, overlay_takes_input: false,
                     desktop: 0, taskbar: 0, taskbar_strip: 0, taskbar_buttons: vec![], items }
        };
        let mut model = DesktopModel::new();
        model.update(1, &update(1, 0, frame(1), false), |f| f >> 20 == 1);
        model.update(2, &update(2, 200, 0, true), |f| f >> 20 == 2);
        let press = |x| Input::Button { down: true, button: 1, clicks: 1, x, y: 50, touch: false };
        let key = Input::Key { down: true, scancode: 4, keycode: 97, mods: 0, repeat: false };
        let flight = InFlight::default();
        let go = |m: &mut DesktopModel, input: Input| {
            let mut q = VecDeque::from([input]);
            next_input(&mut q, m, &flight, &mut Default::default()).map(|(_, t)| t)
        };
        assert!(model.set_system_modal(2, boxed(2), boxed(2)));
        assert_eq!(model.system_modal(), Some(2));
        assert_eq!(go(&mut model, press(50)), Some(None), "a click on client 1 is dropped");
        assert_eq!(model.held_by(), None, "and not routed");
        assert_eq!(go(&mut model, key.clone()), Some(Some(2)), "keys go to the box's program");
        assert_eq!(go(&mut model, press(250)), Some(Some(2)), "its own windows take clicks");
        go(&mut model, Input::Button { down: false, button: 1, clicks: 1, x: 250, y: 50, touch: false });
        // Its frame no longer drawn: it holds nothing.
        model.update(2, &update(2, 200, 0, false), |f| f >> 20 == 2);
        assert_eq!(model.system_modal(), None);
        assert_eq!(go(&mut model, press(50)), Some(Some(1)));
        go(&mut model, Input::Button { down: false, button: 1, clicks: 1, x: 50, y: 50, touch: false });
        // Ended by its program.
        model.update(2, &update(2, 200, 0, true), |f| f >> 20 == 2);
        assert!(model.set_system_modal(2, boxed(2), boxed(2)));
        assert!(model.set_system_modal(1, 0, 0), "another program's end changes nothing");
        assert_eq!(model.system_modal(), Some(2));
        assert!(model.set_system_modal(2, 0, 0));
        assert_eq!(model.system_modal(), None);
        // Its program gone (crashed): input returns.
        assert!(model.set_system_modal(2, boxed(2), boxed(2)));
        model.remove_client(2);
        assert_eq!(model.system_modal(), None);
        assert_eq!(go(&mut model, press(50)), Some(Some(1)));
        go(&mut model, Input::Button { down: false, button: 1, clicks: 1, x: 50, y: 50, touch: false });
        // The user ended a program's hold: it gets none again.
        model.update(2, &update(2, 200, 0, true), |f| f >> 20 == 2);
        assert!(model.set_system_modal(2, boxed(2), boxed(2)) && model.release_system_modal());
        assert!(!model.set_system_modal(2, boxed(2), boxed(2)));
        assert!(model.set_system_modal(2, 0, 0), "to end it is no wish");
        assert_eq!((model.system_modal(), model.modal_window()), (None, 0));
        // A package's process is refused.
        model.update(3, &update(3, 400, 0, true), |f| f >> 20 == 3);
        model.confine(3);
        assert!(!model.set_system_modal(3, boxed(3), boxed(3)));
    }

    /// A program holding a button or the capture as another program's
    /// system-modal box comes up keeps neither the box's clicks nor its
    /// hold after the box (code review 2026-12-14), and Ctrl+Alt+Esc lets
    /// go of the box's hold on the session.
    #[test]
    fn a_system_modal_box_takes_clicks_from_a_program_holding_the_pointer() {
        use crate::desktop::proto::{Activation, Area, Item, Update};
        let frame = |c: u32| c << 20 | 1;
        let boxed = |c: u32| c << 20 | 2;
        let update = |c: u32, x: i32, with_box: bool| {
            let mut items = vec![Item { effect: 0, shadow: 0, frame: frame(c), pixmap: 1, x, y: 0, parts: vec![Area::new(0, 0, 100, 100)] }];
            if with_box {
                items.push(Item { effect: 0, shadow: 0, frame: boxed(c), pixmap: 2, x: x + 10, y: 10, parts: vec![Area::new(0, 0, 50, 30)] });
            }
            Update { active: Activation { frame: if c == 1 { frame(1) } else { 0 }, seq: 1 }, raised: vec![], lowered: vec![],
                     damage: vec![], overlay: None, overlay_takes_input: false, desktop: 0, taskbar: 0, taskbar_strip: 0, taskbar_buttons: vec![], items }
        };
        let mut model = DesktopModel::new();
        model.update(1, &update(1, 0, false), |f| f >> 20 == 1);
        model.update(2, &update(2, 200, true), |f| f >> 20 == 2);
        let button = |down, x| Input::Button { down, button: 1, clicks: 1, x, y: 50, touch: false };
        let flight = InFlight::default();
        let go = |m: &mut DesktopModel, input: Input| {
            let mut q = VecDeque::from([input]);
            next_input(&mut q, m, &flight, &mut Default::default()).map(|(_, t)| t)
        };
        // Client 1 presses, then client 2's box comes up.
        assert_eq!(go(&mut model, button(true, 50)), Some(Some(1)));
        assert_eq!(model.held_by(), Some(1));
        assert!(model.set_system_modal(2, boxed(2), boxed(2)));
        assert_eq!(go(&mut model, button(false, 50)), Some(None), "client 1's release is dropped ...");
        assert_eq!(model.held_by(), None, "... but counted");
        // Client 1 keeps the capture: the box's clicks still reach it.
        model.set_capture(1, true);
        assert_eq!(go(&mut model, button(true, 250)), Some(Some(2)), "the box's program takes its click");
        assert_eq!(go(&mut model, button(false, 250)), Some(Some(2)));
        assert_eq!(go(&mut model, button(true, 50)), Some(None), "client 1's window, captured or not, gets nothing");
        go(&mut model, button(false, 50));
        // Ctrl+Alt+Esc: the session's input is free again, the box shown.
        let escape = Input::Key { down: true, scancode: sdl3::keyboard::Scancode::Escape as i32, keycode: 27,
            mods: (sdl3::keyboard::Mod::LCTRLMOD | sdl3::keyboard::Mod::LALTMOD).bits(), repeat: false };
        let plain_escape = Input::Key { down: true, scancode: sdl3::keyboard::Scancode::Escape as i32, keycode: 27, mods: 0, repeat: false };
        assert_eq!(go(&mut model, plain_escape), Some(Some(2)), "Esc alone goes to the box");
        assert_eq!(model.system_modal(), Some(2));
        assert_eq!(go(&mut model, escape.clone()), Some(None), "Ctrl+Alt+Esc is the server's own");
        assert_eq!(model.system_modal(), None);
        model.set_capture(1, false);
        assert_eq!((model.take_newly_let_go(), model.take_newly_let_go()), (Some(2), None), "it is told once");
        assert_eq!(go(&mut model, button(true, 50)), Some(Some(1)), "clicks reach other programs again");
        // Without such a box it ends a capture; with none it is a key.
        go(&mut model, button(false, 50));
        model.set_capture(1, true);
        assert_eq!(go(&mut model, escape.clone()), Some(None));
        assert_eq!(model.capture(), None);
        assert!(matches!(go(&mut model, escape), Some(Some(_))));
        assert_eq!(model.system_modal(), None);
    }

    #[test]
    fn a_client_that_stops_reading_is_disconnected_not_waited_for() {
        let (server, client) = Conn::pair().unwrap();
        let c = Client::new(Arc::new(server), Peer { slot: 0, namespace: None, process: None, known: None }, false);
        let msg = ServerMsg::Clipboard("x".repeat(60_000));
        let t = Instant::now();
        let mut sent = 0;
        while !c.outbox.borrow().dead {
            c.send(&msg);
            sent += 1;
            assert!(sent < 10_000, "never disconnected");
        }
        assert!(t.elapsed() < Duration::from_secs(5), "never waited");
        assert!(!c.pending(), "the outbox is dropped");
        // The client sees the end of the connection after what it was sent.
        let mut n = 0;
        while let Ok(Some(_)) = client.recv() { n += 1; }
        assert!(n > 0);
    }

    #[test]
    fn a_client_slow_to_read_gets_its_messages_in_order() {
        let (server, client) = Conn::pair().unwrap();
        let c = Client::new(Arc::new(server), Peer { slot: 0, namespace: None, process: None, known: None }, false);
        let count = 200u32;
        for i in 0..count { c.send(&ServerMsg::Clipboard(format!("{i:05}{}", "y".repeat(20_000)))); }
        assert!(!c.outbox.borrow().dead);
        let mut got = 0;
        while got < count {
            c.flush();
            while let Some((p, _)) = { client.set_recv_timeout(Some(Duration::from_millis(10))).unwrap(); client.recv().ok().flatten() } {
                let Ok(ServerMsg::Clipboard(text)) = ServerMsg::decode(&p) else { panic!("clipboard") };
                assert_eq!(text[..5].parse::<u32>().unwrap(), got);
                got += 1;
            }
        }
        assert!(!c.pending());
    }

    #[test]
    fn a_slot_is_freed_once_after_its_reader_reports_gone() {
        let slots = Arc::new(Mutex::new(Slots::default()));
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = GuiWake::default();
        let (server, client) = Conn::pair().unwrap();
        client.send(&ClientMsg::Hello { version: PROTOCOL_VERSION }.encode(), None).unwrap();
        let s2 = slots.clone();
        let t = std::thread::spawn(move || client_thread(server, &s2, Duration::from_secs(5), &tx, &wake, || {}));
        assert!(matches!(rx.recv().unwrap(), Incoming::Connected { peer: Peer { slot: 0, .. }, .. }));
        assert!(slots.lock_or_recover().used.contains(&0), "held while connected");
        drop(client);
        assert!(matches!(rx.recv().unwrap(), Incoming::Gone { slot: 0 }));
        t.join().unwrap();
        assert!(slots.lock_or_recover().used.is_empty(), "the reader freed it");
        // A new client now takes slot 0; nothing else frees it again.
        let (server, client) = Conn::pair().unwrap();
        client.send(&ClientMsg::Hello { version: PROTOCOL_VERSION }.encode(), None).unwrap();
        assert_eq!(handshake(&server, &slots, Duration::from_secs(5)).map(|p| (p.slot, p.namespace)), Some((0, None)));
    }

    /// Code review 2026-12-08: the server knows a package's process by
    /// the mount namespace its `Hello` carries (ADR-0169 step 2's way): a
    /// client of the server's own is not confined, one of another or none
    /// is; without its own the server confines none by namespace.
    #[test]
    fn a_hello_tells_the_clients_mount_namespace() {
        let own = crate::bus::server::namespace_of(std::process::id());
        let (server, client) = Conn::pair().unwrap();
        let slots = Mutex::new(Slots::default());
        let ns = std::fs::File::open("/proc/self/ns/mnt").unwrap();
        client.send(&ClientMsg::Hello { version: PROTOCOL_VERSION }.encode(), Some(std::os::fd::AsFd::as_fd(&ns))).unwrap();
        assert_eq!(handshake(&server, &slots, Duration::from_secs(5)).map(|p| (p.slot, p.namespace)), Some((0, own)));
        // A descriptor of something else names no namespace.
        let (server, client) = Conn::pair().unwrap();
        let file = std::fs::File::open("/proc/self/stat").unwrap();
        client.send(&ClientMsg::Hello { version: PROTOCOL_VERSION }.encode(), Some(std::os::fd::AsFd::as_fd(&file))).unwrap();
        assert_eq!(handshake(&server, &slots, Duration::from_secs(5)).map(|p| (p.slot, p.namespace)), Some((1, None)));
        let (a, b) = ((1, 2), (1, 3));
        assert!(!peer_confined(Some(a), Some(a)), "the server's own");
        assert!(peer_confined(Some(a), Some(b)), "another namespace");
        assert!(peer_confined(Some(a), None), "none said");
        assert!(!peer_confined(None, Some(b)) && !peer_confined(None, None), "the server cannot tell");
    }

    /// Code review 2026-12-08: any client could take the session's pointer
    /// capture; only the active one or the one holding a button may.
    #[test]
    fn the_window_list_key_is_ctrl_esc_without_alt() {
        use sdl3::keyboard::{Mod, Scancode};
        let esc = Scancode::Escape as i32;
        assert!(is_window_list_key(esc, Mod::LCTRLMOD.bits()));
        assert!(!is_window_list_key(esc, (Mod::LCTRLMOD | Mod::LALTMOD).bits()), "Ctrl+Alt+Esc is the modal escape");
        assert!(!is_window_list_key(esc, 0));
        assert!(!is_window_list_key(Scancode::A as i32, Mod::RCTRLMOD.bits()));
    }

    #[test]
    fn only_the_active_client_or_a_buttons_holder_takes_the_pointer() {
        use crate::desktop::proto::{Activation, Item, Update};
        let mut m = DesktopModel::new();
        m.set_screen(800, 600);
        let frame = |slot: u32| ((slot + 1) << crate::loader::pm_types::HWND_SLOT_SHIFT) | 1;
        for slot in [1u32, 2] {
            let item = Item { effect: 0, shadow: 0, frame: frame(slot), pixmap: 1, x: 100 * slot as i32, y: 0, parts: vec![Area::new(0, 0, 50, 50)] };
            let u = Update { active: Activation { frame: frame(slot), seq: 1 }, items: vec![item], ..Default::default() };
            m.update(slot, &u, |f| handle_in_slot(f, slot));
        }
        let (active, other) = match m.active() { Some((c, _)) => (c, 3 - c), None => panic!("no active client") };
        assert!(m.may_take_pointer(active));
        assert!(!m.may_take_pointer(other), "neither active nor holding a button");
        // A press on the other's picture: it holds the pointer until the release.
        let x = 100 * other as i32 + 10;
        m.route_pointer(x, 10, Some(1), None);
        assert!(m.may_take_pointer(other));
        m.route_pointer(x, 10, None, Some(1));
        assert!(!m.may_take_pointer(other));
        assert!(!m.may_take_pointer(9), "a client with no picture");
    }

    /// Code review of c390ac8f: the calls that ask another program to
    /// activate a frame, which let a confined callee take activation.
    #[test]
    fn activating_calls_are_told_apart() {
        use crate::loader::constants::{SWP_ACTIVATE, SWP_MOVE};
        assert!(asks_activation(&WinCall::Activate));
        let pos = |fl| WinCall::SetPos { behind: 0, x: 0, y: 0, cx: 0, cy: 0, fl };
        assert!(asks_activation(&pos(SWP_ACTIVATE | SWP_MOVE)));
        assert!(!asks_activation(&pos(SWP_MOVE)));
        assert!(!asks_activation(&WinCall::Show { show: true }));
    }

    #[test]
    fn a_flooding_reader_waits_for_credit() {
        let credit = Arc::new(Credit::default());
        for _ in 0..MAX_QUEUED_MESSAGES { credit.take(); }
        let c2 = credit.clone();
        let t = std::thread::spawn(move || { c2.take(); });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!t.is_finished(), "the reader waits at the limit");
        credit.give();
        t.join().unwrap();
    }
}
