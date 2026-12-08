// SPDX-License-Identifier: GPL-3.0-or-later
//
// Notifications on the host's desktop (ADR-0171 step 2): a connection to
// the host's notification service kept between notifications, the rate
// limits, and the desktop server's worker that shows them without ever
// making its main loop wait on the host's bus.

use super::{escape_markup, HostBus, Image, NoteEvent, NOTIFY_TIMEOUT_MS};
use crate::loader::constants::{ERROR_BUSY, ERROR_GEN_FAILURE, ERROR_NOT_SUPPORTED, NO_ERROR};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The application name every notification carries (ADR-0171 decision 4).
pub const APP_NAME: &str = "Warpine";
/// How many notifications a session shows within [`LIMIT_WINDOW`]
/// (TODO(unverified): Warpine's own limit, ADR-0171).
pub const SESSION_LIMIT: usize = 20;
/// The window the rate limits count in.
pub const LIMIT_WINDOW: Duration = Duration::from_secs(10);
/// The longest summary or body, in characters, as on Warpine's desktop.
pub const MAX_CHARS: usize = 255;

/// `WARPINE_NOTIFICATIONS`: where notifications show (ADR-0171 decision 5).
pub const TARGET_ENV: &str = "WARPINE_NOTIFICATIONS";

/// Where a program's notifications show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// On the host when its notification service answers, else on
    /// Warpine's desktop (the default).
    Auto,
    /// Only on the host: none when it fails.
    Host,
    /// Only on Warpine's desktop: the host is never asked.
    Desktop,
}

impl Target {
    /// The setting a value of [`TARGET_ENV`] names; unset or unknown is
    /// `Auto` (an unknown one logged).
    pub fn parse(value: Option<&str>) -> Target {
        match value {
            None | Some("") | Some("auto") => Target::Auto,
            Some("host") => Target::Host,
            Some("desktop") => Target::Desktop,
            Some(other) => {
                log::warn!("{TARGET_ENV}={other:?} is not auto, host or desktop: auto");
                Target::Auto
            }
        }
    }

    /// This process's setting.
    pub fn from_env() -> Target {
        Target::parse(std::env::var(TARGET_ENV).ok().as_deref())
    }

    /// The return code a caller gets for `rc`, the host's answer: under
    /// `Host`, a failure there is `ERROR_GEN_FAILURE`, so that the caller
    /// shows it nowhere else (TODO(unverified): Warpine's own code).
    pub fn answer(self, rc: u32) -> u32 {
        match (self, rc) {
            (Target::Host, ERROR_NOT_SUPPORTED) => ERROR_GEN_FAILURE,
            _ => rc,
        }
    }
}

/// At most `max` events within `window`.
#[derive(Debug)]
pub struct RateLimit {
    max: usize,
    window: Duration,
    times: VecDeque<Instant>,
}

impl RateLimit {
    pub fn new(max: usize, window: Duration) -> RateLimit {
        RateLimit { max, window, times: VecDeque::new() }
    }

    /// Count an event at `now`: false (and not counted) when `max` were
    /// already counted within the window before it.
    pub fn admit(&mut self, now: Instant) -> bool {
        while self.times.front().is_some_and(|&t| now.saturating_duration_since(t) >= self.window) {
            self.times.pop_front();
        }
        if self.times.len() >= self.max { return false; }
        self.times.push_back(now);
        true
    }
}

/// A text fit for a notification: at most [`MAX_CHARS`] characters, no
/// NUL (a D-Bus string has none).
pub fn fit(text: &str) -> String {
    text.chars().filter(|&c| c != '\0').take(MAX_CHARS).collect()
}

type Connect = Box<dyn FnMut() -> io::Result<HostBus> + Send>;

/// A connection to the host's notification service, made when first
/// needed and again after it fails.
pub struct HostNotifications {
    bus: Option<HostBus>,
    /// The server reads markup in a body (`body-markup`).
    markup: bool,
    connect: Connect,
}

impl HostNotifications {
    /// Through the session bus the environment names.
    pub fn session() -> HostNotifications {
        HostNotifications::with(Box::new(HostBus::session))
    }

    pub fn with(connect: Connect) -> HostNotifications {
        HostNotifications { bus: None, markup: false, connect }
    }

    /// Show a notification, with `image` when given: the host's id for it.
    /// A failure on a kept connection is tried once more on a new one (the
    /// bus may have restarted since).
    pub fn show(&mut self, summary: &str, body: &str, image: Option<&Image>, actions: &[(String, String)]) -> io::Result<u32> {
        let (summary, body) = (fit(summary), fit(body));
        let fresh = self.bus.is_none();
        match self.show_once(&summary, &body, image, actions) {
            Err(_) if !fresh => self.show_once(&summary, &body, image, actions),
            r => r,
        }
    }

    fn show_once(&mut self, summary: &str, body: &str, image: Option<&Image>, actions: &[(String, String)]) -> io::Result<u32> {
        if self.bus.is_none() {
            let mut bus = (self.connect)()?;
            self.markup = bus.notification_capabilities()?.iter().any(|c| c == "body-markup");
            self.bus = Some(bus);
        }
        let body = if self.markup { escape_markup(body) } else { body.to_string() };
        let bus = self.bus.as_mut().expect("connected above");
        let shown = bus.notify(APP_NAME, summary, &body, image, actions, NOTIFY_TIMEOUT_MS);
        if shown.is_err() { self.bus = None; }
        shown
    }
}

/// An OS/2 return code for what happened: `NO_ERROR` when shown,
/// `ERROR_NOT_SUPPORTED` when the host has no notification service or
/// it failed (TODO(unverified): Warpine's own codes).
pub fn return_code(shown: &io::Result<u32>) -> u32 {
    match shown {
        Ok(_) => NO_ERROR,
        Err(e) => {
            log::info!("[hostbus] no notification shown on the host: {e}");
            ERROR_NOT_SUPPORTED
        }
    }
}

/// How many notifications wait for the worker at most; more are refused
/// as over the limit (the session's limit keeps far fewer waiting).
const MAX_WAITING: usize = SESSION_LIMIT;

struct Job<T> {
    token: T,
    summary: String,
    body: String,
    image: Option<Image>,
    actions: Vec<(String, String)>,
}

/// The desktop server's worker: shows the notifications it is given, one
/// at a time, on a thread of its own, and reports each one's return code
/// with its token. The session's limit is checked as it is given one.
pub struct Notifier<T: Send + 'static> {
    tx: SyncSender<Job<T>>,
    limit: RateLimit,
}

impl<T: Send + 'static> Notifier<T> {
    /// Start the worker; `done` runs on its thread with each token, its
    /// return code and the host's id for it when shown.
    pub fn spawn(mut host: HostNotifications, done: impl Fn(T, u32, Option<u32>) + Send + 'static) -> io::Result<Notifier<T>> {
        let (tx, rx) = sync_channel::<Job<T>>(MAX_WAITING);
        std::thread::Builder::new().name("host-notifications".into()).spawn(move || {
            for job in rx {
                let shown = host.show(&job.summary, &job.body, job.image.as_ref(), &job.actions);
                done(job.token, return_code(&shown), shown.ok());
            }
        })?;
        Ok(Notifier { tx, limit: RateLimit::new(SESSION_LIMIT, LIMIT_WINDOW) })
    }

    /// Show a notification for `token`, with `image` when given: `Err`
    /// with the return code at once when the session is over its limit
    /// (`ERROR_BUSY`), else its code comes later through `done`.
    pub fn submit(&mut self, token: T, summary: String, body: String, image: Option<Image>, actions: Vec<(String, String)>,
                  now: Instant) -> Result<(), u32> {
        if !self.limit.admit(now) { return Err(ERROR_BUSY); }
        match self.tx.try_send(Job { token, summary, body, image, actions }) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(ERROR_BUSY),
            Err(TrySendError::Disconnected(_)) => Err(ERROR_NOT_SUPPORTED),
        }
    }
}

/// A program's own notifications when it has no desktop server
/// (`WARPINE_DESKTOP=local`): shown from its own process, under the same
/// limit as a session's.
static LOCAL: Mutex<Option<(HostNotifications, RateLimit)>> = Mutex::new(None);

/// Show a notification from this process: its return code, and the
/// host's id for it when shown.
pub fn show_here(summary: &str, body: &str, image: Option<&Image>, actions: &[(String, String)]) -> (u32, Option<u32>) {
    use crate::loader::mutex_ext::MutexExt;
    let mut local = LOCAL.lock_or_recover();
    let (host, limit) = local.get_or_insert_with(|| (HostNotifications::session(), RateLimit::new(SESSION_LIMIT, LIMIT_WINDOW)));
    if !limit.admit(Instant::now()) { return (ERROR_BUSY, None); }
    let shown = host.show(summary, body, image, actions);
    (return_code(&shown), shown.ok())
}

/// The most actions a notification offers (ADR-0171 addendum,
/// TODO(unverified): Warpine's own bound).
pub const MAX_ACTIONS: usize = 4;
/// The longest action key and label, in bytes.
pub const MAX_ACTION_TEXT: usize = 64;
/// How many notifications' events are waited for at once; past it the
/// oldest is forgotten.
pub const MAX_WATCHED: usize = 64;
/// How many events of notifications not watched yet are kept: the server
/// may report an event before the program has recorded the notification's
/// id (the reply to `Notify` and the signal travel apart), and the signals
/// of other programs' notifications arrive too.
pub const MAX_EARLY_EVENTS: usize = 16;

/// `WM_WRPHOSTNOTE` (ADR-0171 addendum): an event of a notification shown
/// by `WrpShowHostNotificationEx`; `mp1` its `ulUser`, `mp2` its kind and
/// value. Warpine's own message number, beside `WM_WRPBUS`.
pub const WM_WRPHOSTNOTE: u32 = 0x0FB1;

/// `WM_WRPHOSTNOTE`'s `mp2`: MPFROM2SHORT(kind, value).
pub fn host_note_mp2(kind: u16, value: u16) -> u32 {
    u32::from(kind) | (u32::from(value) << 16)
}

/// `WM_WRPHOSTNOTE`'s kinds (`mp2`'s low word; its high word the value).
pub const WRPNOTE_ACTION: u16 = 1;
pub const WRPNOTE_CLOSED: u16 = 2;
/// The specification's reasons a notification closed, 1 to 4; another is
/// reported as 4 (undefined).
const REASON_UNDEFINED: u32 = 4;

/// The notifications whose events a program waits for, by the host's id:
/// the program's token and its actions' keys (an action is reported by its
/// number, 1 on). At most [`MAX_WATCHED`]; a closed one is forgotten.
pub struct Watched<T> {
    order: VecDeque<u32>,
    by_id: HashMap<u32, (T, Vec<String>)>,
    /// Events of notifications not watched (yet), the newest
    /// [`MAX_EARLY_EVENTS`].
    early: VecDeque<NoteEvent>,
}

impl<T: Clone> Default for Watched<T> {
    fn default() -> Self { Watched { order: VecDeque::new(), by_id: HashMap::new(), early: VecDeque::new() } }
}

impl<T: Clone> Watched<T> {
    /// Wait for the events of notification `id`; those heard already
    /// (before its id was known here) are returned, as [`Self::event`]
    /// gives them.
    pub fn watch(&mut self, id: u32, token: T, keys: Vec<String>) -> Vec<(T, u16, u16)> {
        if self.by_id.insert(id, (token, keys)).is_none() { self.order.push_back(id); }
        while self.order.len() > MAX_WATCHED {
            if let Some(old) = self.order.pop_front() { self.by_id.remove(&old); }
        }
        let (mine, others): (VecDeque<NoteEvent>, VecDeque<NoteEvent>) =
            std::mem::take(&mut self.early).into_iter().partition(|ev| event_id(ev) == id);
        self.early = others;
        mine.iter().filter_map(|ev| self.event(ev)).collect()
    }

    /// Forget the notifications whose token `gone` names (a program that
    /// ended).
    pub fn forget(&mut self, gone: impl Fn(&T) -> bool) {
        self.by_id.retain(|_, (t, _)| !gone(t));
        let by_id = &self.by_id;
        self.order.retain(|id| by_id.contains_key(id));
    }

    /// The token, kind and value of an event of a watched notification;
    /// an event of another is kept for a while ([`Self::watch`]).
    pub fn event(&mut self, ev: &NoteEvent) -> Option<(T, u16, u16)> {
        if !self.by_id.contains_key(&event_id(ev)) {
            if self.early.len() >= MAX_EARLY_EVENTS { self.early.pop_front(); }
            self.early.push_back(ev.clone());
            return None;
        }
        match ev {
            NoteEvent::Action { id, key } => {
                let (token, keys) = self.by_id.get(id)?;
                let n = keys.iter().position(|k| k == key)?;
                Some((token.clone(), WRPNOTE_ACTION, n as u16 + 1))
            }
            NoteEvent::Closed { id, reason } => {
                let (token, _) = self.by_id.remove(id)?;
                self.order.retain(|o| o != id);
                let reason = if (1..=REASON_UNDEFINED).contains(reason) { *reason } else { REASON_UNDEFINED };
                Some((token, WRPNOTE_CLOSED, reason as u16))
            }
        }
    }
}

/// The notification an event is of.
fn event_id(ev: &NoteEvent) -> u32 {
    match ev {
        NoteEvent::Action { id, .. } | NoteEvent::Closed { id, .. } => *id,
    }
}

/// Hear the notification server's events on a connection and a thread of
/// their own, each given to `on`; the thread ends when the connection
/// fails (logged).
pub fn listen(connect: impl FnOnce() -> io::Result<HostBus> + Send + 'static, on: impl Fn(NoteEvent) + Send + 'static)
              -> io::Result<()> {
    std::thread::Builder::new().name("host-note-events".into()).spawn(move || {
        let heard = connect().and_then(|mut bus| -> io::Result<()> {
            let owner = bus.listen_notifications()?;
            loop { on(bus.next_note_event(&owner)?); }
        });
        if let Err(e) = heard { log::info!("[hostbus] no longer hearing the notifications' events: {e}"); }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hostbus::message::{self, Message, Writer};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    /// A watched notification's action is reported by its number, its
    /// closing with its reason (an unknown one as 4) and then forgotten;
    /// an unknown key or notification is nothing; past the bound the
    /// oldest goes; a program that ended takes its own along.
    #[test]
    fn watched_notifications_report_their_events() {
        let mut w: Watched<u32> = Watched::default();
        w.watch(7, 70, vec!["ok".into(), "later".into()]);
        assert_eq!(w.event(&NoteEvent::Action { id: 7, key: "later".into() }), Some((70, WRPNOTE_ACTION, 2)));
        assert_eq!(w.event(&NoteEvent::Action { id: 7, key: "none".into() }), None);
        assert_eq!(w.event(&NoteEvent::Action { id: 8, key: "ok".into() }), None);
        assert_eq!(w.event(&NoteEvent::Closed { id: 7, reason: 99 }), Some((70, WRPNOTE_CLOSED, 4)));
        assert_eq!(w.event(&NoteEvent::Closed { id: 7, reason: 2 }), None, "forgotten once closed");
        // The host never gives an id twice: new ones from 10.
        for id in 10..MAX_WATCHED as u32 + 11 { w.watch(id, id, Vec::new()); }
        assert_eq!(w.event(&NoteEvent::Closed { id: 10, reason: 1 }), None, "the oldest went");
        assert_eq!(w.event(&NoteEvent::Closed { id: 11, reason: 1 }), Some((11, WRPNOTE_CLOSED, 1)));
        w.forget(|t| *t == 12);
        assert_eq!(w.event(&NoteEvent::Closed { id: 12, reason: 1 }), None);
        assert_eq!(w.event(&NoteEvent::Closed { id: 13, reason: 3 }), Some((13, WRPNOTE_CLOSED, 3)));
        assert_eq!(host_note_mp2(WRPNOTE_CLOSED, 3), 0x0003_0002);
    }

    /// Events heard before their notification is watched (the signal came
    /// before the reply to `Notify` was handled) are given once it is, in
    /// order; only the newest few are kept.
    #[test]
    fn events_before_the_watch_are_kept_for_it() {
        let mut w: Watched<u32> = Watched::default();
        assert_eq!(w.event(&NoteEvent::Action { id: 100, key: "ok".into() }), None);
        assert_eq!(w.event(&NoteEvent::Closed { id: 100, reason: 2 }), None);
        assert_eq!(w.event(&NoteEvent::Closed { id: 101, reason: 1 }), None, "another program's");
        assert_eq!(w.watch(100, 5, vec!["ok".into()]), [(5, WRPNOTE_ACTION, 1), (5, WRPNOTE_CLOSED, 2)]);
        assert_eq!(w.event(&NoteEvent::Closed { id: 100, reason: 2 }), None, "closed: forgotten");
        for n in 0..MAX_EARLY_EVENTS as u32 { w.event(&NoteEvent::Closed { id: 200 + n, reason: 1 }); }
        assert!(w.watch(101, 6, Vec::new()).is_empty(), "pushed out by newer ones");
        assert_eq!(w.watch(200 + MAX_EARLY_EVENTS as u32 - 1, 7, Vec::new()), [(7, WRPNOTE_CLOSED, 1)]);
    }

    #[test]
    fn a_rate_limit_counts_within_its_window() {
        let t0 = Instant::now();
        let mut l = RateLimit::new(2, Duration::from_secs(10));
        assert!(l.admit(t0));
        assert!(l.admit(t0 + Duration::from_secs(1)));
        assert!(!l.admit(t0 + Duration::from_secs(2)), "a third within the window");
        assert!(!l.admit(t0 + Duration::from_secs(9)), "a refused one is not counted, but the window holds");
        assert!(l.admit(t0 + Duration::from_secs(10)), "the first has left the window");
        assert!(!l.admit(t0 + Duration::from_secs(10)));
        assert!(l.admit(t0 + Duration::from_secs(11)));
    }

    #[test]
    fn the_target_is_read_and_shapes_the_answer() {
        assert_eq!(Target::parse(None), Target::Auto);
        assert_eq!(Target::parse(Some("auto")), Target::Auto);
        assert_eq!(Target::parse(Some("host")), Target::Host);
        assert_eq!(Target::parse(Some("desktop")), Target::Desktop);
        assert_eq!(Target::parse(Some("HOST")), Target::Auto, "values are lower case");
        assert_eq!(Target::Auto.answer(ERROR_NOT_SUPPORTED), ERROR_NOT_SUPPORTED, "the caller may show it itself");
        assert_eq!(Target::Host.answer(ERROR_NOT_SUPPORTED), ERROR_GEN_FAILURE, "the caller shows it nowhere");
        assert_eq!(Target::Host.answer(NO_ERROR), NO_ERROR);
        assert_eq!(Target::Host.answer(ERROR_BUSY), ERROR_BUSY);
    }

    #[test]
    fn texts_are_cut_and_lose_nul() {
        assert_eq!(fit("a\0b"), "ab");
        let long: String = "ä".repeat(300);
        assert_eq!(fit(&long).chars().count(), MAX_CHARS);
    }

    /// A fake notification service on a socket pair: the login, `Hello`,
    /// `GetCapabilities` (offering `caps`), then `notifies` notifications;
    /// the `Notify` calls it took.
    fn fake_service(caps: &'static [&'static str], notifies: usize) -> (UnixStream, std::thread::JoinHandle<Vec<Message>>) {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let t = std::thread::spawn(move || {
            let mut s = theirs;
            let mut b = [0u8];
            let mut line = Vec::new();
            while !line.ends_with(b"\r\n") { s.read_exact(&mut b).unwrap(); line.push(b[0]); }
            s.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n").unwrap();
            let mut begin = [0u8; 7];
            s.read_exact(&mut begin).unwrap();
            let mut taken = Vec::new();
            for n in 0..2 + notifies {
                let mut head = [0u8; 16];
                s.read_exact(&mut head).unwrap();
                let mut buf = head.to_vec();
                buf.resize(message::message_length(&head).unwrap(), 0);
                s.read_exact(&mut buf[16..]).unwrap();
                let m = message::decode(&buf).unwrap();
                let mut w = Writer::default();
                let sig = match n {
                    0 => { w.string(":1.7"); "s" }
                    1 => { w.array(4, |w| for c in caps { w.string(c) }); "as" }
                    _ => { w.u32(40 + n as u32); taken.push(m.clone()); "u" }
                };
                s.write_all(&message::test_reply(message::METHOD_RETURN, 50 + n as u32, m.serial, None, sig, &w.buf)).unwrap();
            }
            taken
        });
        (ours, t)
    }

    fn connect_once(stream: UnixStream) -> Connect {
        let mut stream = Some(stream);
        Box::new(move || stream.take().map_or_else(|| Err(io::Error::other("no more connections")), HostBus::open))
    }

    #[test]
    fn notifications_keep_their_connection_and_escape_markup() {
        let (ours, service) = fake_service(&["body", "body-markup"], 2);
        let mut host = HostNotifications::with(connect_once(ours));
        assert_eq!(host.show("Größe", "<a href=x>&</a>", None, &[]).unwrap(), 42);
        assert_eq!(host.show("second", "plain", None, &[]).unwrap(), 43);
        let taken = service.join().unwrap();
        assert_eq!(taken[0].body[0].as_str(), Some(APP_NAME));
        assert_eq!(taken[0].body[3].as_str(), Some("Größe"));
        assert_eq!(taken[0].body[4].as_str(), Some("&lt;a href=x&gt;&amp;&lt;/a&gt;"));
        assert_eq!(taken[1].body[4].as_str(), Some("plain"));
    }

    #[test]
    fn without_markup_a_body_is_kept() {
        let (ours, service) = fake_service(&["body"], 1);
        let mut host = HostNotifications::with(connect_once(ours));
        host.show("s", "a < b", None, &[]).unwrap();
        assert_eq!(service.join().unwrap()[0].body[4].as_str(), Some("a < b"));
    }

    #[test]
    fn a_lost_connection_is_made_again_once() {
        let (ours, service) = fake_service(&["body"], 1);
        let mut streams = vec![ours];
        let mut host = HostNotifications::with(Box::new(move || streams.pop().map_or_else(|| Err(io::Error::other("none")), HostBus::open)));
        assert_eq!(host.show("s", "b", None, &[]).unwrap(), 42);
        service.join().unwrap();
        // The kept connection is gone now; the next one cannot be made.
        assert!(host.show("s", "b", None, &[]).is_err());
        assert!(host.bus.is_none());
    }

    #[test]
    fn the_worker_reports_and_the_session_limit_refuses() {
        let (ours, service) = fake_service(&["body"], 1);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut n = Notifier::spawn(HostNotifications::with(connect_once(ours)), move |t: u32, rc, _id| tx.send((t, rc)).unwrap()).unwrap();
        let now = Instant::now();
        assert_eq!(n.submit(7, "s".into(), "b".into(), None, Vec::new(), now), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), (7, NO_ERROR));
        service.join().unwrap();
        // The service is gone: the next one fails as not supported.
        assert_eq!(n.submit(8, "s".into(), "b".into(), None, Vec::new(), now), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), (8, ERROR_NOT_SUPPORTED));
        for _ in 2..SESSION_LIMIT { n.limit.admit(now); }
        assert_eq!(n.submit(9, "s".into(), "b".into(), None, Vec::new(), now), Err(ERROR_BUSY));
    }
}
