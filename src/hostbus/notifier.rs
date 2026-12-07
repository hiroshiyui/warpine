// SPDX-License-Identifier: GPL-3.0-or-later
//
// Notifications on the host's desktop (ADR-0171 step 2): a connection to
// the host's notification service kept between notifications, the rate
// limits, and the desktop server's worker that shows them without ever
// making its main loop wait on the host's bus.

use super::{escape_markup, HostBus, Image, NOTIFY_TIMEOUT_MS};
use crate::loader::constants::{ERROR_BUSY, ERROR_GEN_FAILURE, ERROR_NOT_SUPPORTED, NO_ERROR};
use std::collections::VecDeque;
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
    pub fn show(&mut self, summary: &str, body: &str, image: Option<&Image>) -> io::Result<u32> {
        let (summary, body) = (fit(summary), fit(body));
        let fresh = self.bus.is_none();
        match self.show_once(&summary, &body, image) {
            Err(_) if !fresh => self.show_once(&summary, &body, image),
            r => r,
        }
    }

    fn show_once(&mut self, summary: &str, body: &str, image: Option<&Image>) -> io::Result<u32> {
        if self.bus.is_none() {
            let mut bus = (self.connect)()?;
            self.markup = bus.notification_capabilities()?.iter().any(|c| c == "body-markup");
            self.bus = Some(bus);
        }
        let body = if self.markup { escape_markup(body) } else { body.to_string() };
        let bus = self.bus.as_mut().expect("connected above");
        let shown = bus.notify(APP_NAME, summary, &body, image, NOTIFY_TIMEOUT_MS);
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
}

/// The desktop server's worker: shows the notifications it is given, one
/// at a time, on a thread of its own, and reports each one's return code
/// with its token. The session's limit is checked as it is given one.
pub struct Notifier<T: Send + 'static> {
    tx: SyncSender<Job<T>>,
    limit: RateLimit,
}

impl<T: Send + 'static> Notifier<T> {
    /// Start the worker; `done` runs on its thread with each token and its
    /// return code.
    pub fn spawn(mut host: HostNotifications, done: impl Fn(T, u32) + Send + 'static) -> io::Result<Notifier<T>> {
        let (tx, rx) = sync_channel::<Job<T>>(MAX_WAITING);
        std::thread::Builder::new().name("host-notifications".into()).spawn(move || {
            for job in rx {
                let rc = return_code(&host.show(&job.summary, &job.body, job.image.as_ref()));
                done(job.token, rc);
            }
        })?;
        Ok(Notifier { tx, limit: RateLimit::new(SESSION_LIMIT, LIMIT_WINDOW) })
    }

    /// Show a notification for `token`, with `image` when given: `Err`
    /// with the return code at once when the session is over its limit
    /// (`ERROR_BUSY`), else its code comes later through `done`.
    pub fn submit(&mut self, token: T, summary: String, body: String, image: Option<Image>, now: Instant) -> Result<(), u32> {
        if !self.limit.admit(now) { return Err(ERROR_BUSY); }
        match self.tx.try_send(Job { token, summary, body, image }) {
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

/// Show a notification from this process: its return code.
pub fn show_here(summary: &str, body: &str, image: Option<&Image>) -> u32 {
    use crate::loader::mutex_ext::MutexExt;
    let mut local = LOCAL.lock_or_recover();
    let (host, limit) = local.get_or_insert_with(|| (HostNotifications::session(), RateLimit::new(SESSION_LIMIT, LIMIT_WINDOW)));
    if !limit.admit(Instant::now()) { return ERROR_BUSY; }
    return_code(&host.show(summary, body, image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hostbus::message::{self, Message, Writer};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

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
        assert_eq!(host.show("Größe", "<a href=x>&</a>", None).unwrap(), 42);
        assert_eq!(host.show("second", "plain", None).unwrap(), 43);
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
        host.show("s", "a < b", None).unwrap();
        assert_eq!(service.join().unwrap()[0].body[4].as_str(), Some("a < b"));
    }

    #[test]
    fn a_lost_connection_is_made_again_once() {
        let (ours, service) = fake_service(&["body"], 1);
        let mut streams = vec![ours];
        let mut host = HostNotifications::with(Box::new(move || streams.pop().map_or_else(|| Err(io::Error::other("none")), HostBus::open)));
        assert_eq!(host.show("s", "b", None).unwrap(), 42);
        service.join().unwrap();
        // The kept connection is gone now; the next one cannot be made.
        assert!(host.show("s", "b", None).is_err());
        assert!(host.bus.is_none());
    }

    #[test]
    fn the_worker_reports_and_the_session_limit_refuses() {
        let (ours, service) = fake_service(&["body"], 1);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut n = Notifier::spawn(HostNotifications::with(connect_once(ours)), move |t: u32, rc| tx.send((t, rc)).unwrap()).unwrap();
        let now = Instant::now();
        assert_eq!(n.submit(7, "s".into(), "b".into(), None, now), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), (7, NO_ERROR));
        service.join().unwrap();
        // The service is gone: the next one fails as not supported.
        assert_eq!(n.submit(8, "s".into(), "b".into(), None, now), Ok(()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), (8, ERROR_NOT_SUPPORTED));
        for _ in 2..SESSION_LIMIT { n.limit.admit(now); }
        assert_eq!(n.submit(9, "s".into(), "b".into(), None, now), Err(ERROR_BUSY));
    }
}
