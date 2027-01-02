// SPDX-License-Identifier: GPL-3.0-or-later
//
// The host's session bus (ADR-0171): a minimal D-Bus client, Warpine's
// own, for the few calls Warpine makes to the host's desktop: its
// reduced-motion preference (`appearance`), and notifications through the freedesktop Desktop Notifications
// Specification (https://specifications.freedesktop.org/notification-spec/latest/).
//
// It connects to `DBUS_SESSION_BUS_ADDRESS` (`unix:path=` or
// `unix:abstract=`), authenticates with `EXTERNAL` (the D-Bus
// Specification's "Authentication Protocol": the process's user id, in
// hex of its decimal digits), says `Hello`, then makes method calls and
// waits for their replies, skipping signals. Only host code uses it, never
// on a guest's behalf without Warpine's own checks (ADR-0066).

pub mod appearance;
pub mod message;
pub mod notifier;

use message::{Call, Message, Value, Writer};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// The environment variable naming the session bus.
pub const ADDRESS_ENV: &str = "DBUS_SESSION_BUS_ADDRESS";
/// How long a reply may take.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest line of the authentication exchange.
const MAX_AUTH_LINE: usize = 512;

const DBUS_NAME: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";

/// The freedesktop notification service.
pub const NOTIFICATIONS_NAME: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

/// The largest side of a notification's image, in pixels (ADR-0171
/// addendum): the size of a pointer image (`desktop::proto::MAX_POINTER_SIDE`).
pub const MAX_IMAGE_SIDE: u32 = 128;

/// A notification's image (ADR-0171 addendum): RGBA rows top down, 8 bits
/// a sample, as the specification's `image-data` hint carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    /// An image of `width` × `height` pixels with `rgba`, when its sides
    /// are 1 to [`MAX_IMAGE_SIDE`] and `rgba` holds exactly its pixels.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Image> {
        let fits = |n: u32| (1..=MAX_IMAGE_SIDE).contains(&n);
        (fits(width) && fits(height) && rgba.len() == (width * height * 4) as usize)
            .then_some(Image { width, height, rgba })
    }
}

/// A connection to the host's session bus.
pub struct HostBus {
    stream: UnixStream,
    next_serial: u32,
    /// This connection's unique name, from `Hello`.
    pub unique: String,
}

/// The Unix socket addresses of a D-Bus address list, in order:
/// `(abstract, name)`. Other transports are skipped.
pub fn unix_addresses(address: &str) -> Vec<(bool, String)> {
    address.split(';').filter_map(|one| {
        let rest = one.strip_prefix("unix:")?;
        rest.split(',').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            let v = unescape(v)?;
            match k { "path" => Some((false, v)), "abstract" => Some((true, v)), _ => None }
        })
    }).collect()
}

/// The socket files among the addresses of `address`, a session bus's.
pub fn socket_files(address: Option<&str>) -> Vec<std::path::PathBuf> {
    unix_addresses(address.unwrap_or_default()).into_iter().filter(|(is_abstract, _)| !is_abstract).map(|(_, name)| name.into()).collect()
}

/// An address value's `%xx` escapes undone.
fn unescape(v: &str) -> Option<String> {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn invalid(what: impl Into<String>) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, what.into()) }

impl HostBus {
    /// Connect to the session bus the environment names.
    pub fn session() -> io::Result<HostBus> {
        let address = std::env::var(ADDRESS_ENV).map_err(|_| io::Error::new(io::ErrorKind::NotFound, "no session bus"))?;
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no Unix address for the session bus");
        for (is_abstract, name) in unix_addresses(&address) {
            let stream = if is_abstract {
                use std::os::linux::net::SocketAddrExt;
                std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).and_then(|a| UnixStream::connect_addr(&a))
            } else {
                UnixStream::connect(&name)
            };
            match stream.and_then(HostBus::open) {
                Ok(bus) => return Ok(bus),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Authenticate on `stream` and say `Hello`.
    pub fn open(stream: UnixStream) -> io::Result<HostBus> {
        stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
        stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
        let mut bus = HostBus { stream, next_serial: 1, unique: String::new() };
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let hex: String = uid.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        bus.stream.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let line = bus.auth_line()?;
        if !line.starts_with("OK ") { return Err(invalid(format!("the bus refused the login: {line}"))); }
        bus.stream.write_all(b"BEGIN\r\n")?;
        let reply = bus.call(DBUS_NAME, DBUS_PATH, DBUS_NAME, "Hello", "", &[])?;
        bus.unique = reply.body.first().and_then(Value::as_str).ok_or_else(|| invalid("Hello gave no name"))?.to_string();
        Ok(bus)
    }

    /// One line of the authentication exchange, read a byte at a time so
    /// nothing of the messages after it is taken.
    fn auth_line(&mut self) -> io::Result<String> {
        let mut line = Vec::new();
        let mut byte = [0u8];
        while !line.ends_with(b"\r\n") {
            if line.len() >= MAX_AUTH_LINE { return Err(invalid("an authentication line too long")); }
            self.stream.read_exact(&mut byte)?;
            line.push(byte[0]);
        }
        line.truncate(line.len() - 2);
        String::from_utf8(line).map_err(|_| invalid("an authentication line that is not text"))
    }

    /// Read one whole message.
    fn read_message(&mut self) -> io::Result<Message> {
        let mut head = [0u8; message::FIXED_HEADER + 4];
        self.stream.read_exact(&mut head)?;
        let total = message::message_length(&head).map_err(|e| invalid(e.0))?;
        let mut buf = head.to_vec();
        buf.resize(total, 0);
        self.stream.read_exact(&mut buf[head.len()..])?;
        message::decode(&buf).map_err(|e| invalid(e.0))
    }

    /// Call `member` and wait for its reply; an error reply is an `Err`
    /// naming it. Signals and other messages meanwhile are skipped.
    pub fn call(&mut self, destination: &str, path: &str, interface: &str, member: &str, signature: &str, body: &[u8])
                -> io::Result<Message> {
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.stream.write_all(&Call { serial, destination, path, interface, member, signature, body }.encode())?;
        loop {
            let m = self.read_message()?;
            if m.reply_serial != Some(serial) { continue; }
            return match m.kind {
                message::METHOD_RETURN => Ok(m),
                _ => {
                    let text = m.body.first().and_then(Value::as_str).unwrap_or("");
                    Err(io::Error::other(format!("{}: {text}", m.error_name.unwrap_or_default())))
                }
            };
        }
    }

    /// Hear the notification server's signals (`AddMatch` for its
    /// interface, from its name only); the server's unique name, which
    /// [`NoteEvent::of`] checks each signal's sender against.
    pub fn listen_notifications(&mut self) -> io::Result<String> {
        let mut w = Writer::default();
        w.string(&format!("type='signal',sender='{NOTIFICATIONS_NAME}',interface='{NOTIFICATIONS_NAME}',path='{NOTIFICATIONS_PATH}'"));
        self.call(DBUS_NAME, DBUS_PATH, DBUS_NAME, "AddMatch", "s", &w.buf)?;
        let mut w = Writer::default();
        w.string(NOTIFICATIONS_NAME);
        let reply = self.call(DBUS_NAME, DBUS_PATH, DBUS_NAME, "GetNameOwner", "s", &w.buf)?;
        reply.body.first().and_then(Value::as_str).map(str::to_string).ok_or_else(|| invalid("GetNameOwner gave no name"))
    }

    /// The next of the notification server's events, waiting as long as it
    /// takes; other messages are skipped.
    pub fn next_note_event(&mut self, owner: &str) -> io::Result<NoteEvent> {
        self.stream.set_read_timeout(None)?;
        loop {
            if let Some(ev) = NoteEvent::of(&self.read_message()?, owner) { return Ok(ev); }
        }
    }

    /// The notification server's capabilities (`GetCapabilities`), such as
    /// `body`, `body-markup` or `actions`.
    pub fn notification_capabilities(&mut self) -> io::Result<Vec<String>> {
        let reply = self.call(NOTIFICATIONS_NAME, NOTIFICATIONS_PATH, NOTIFICATIONS_NAME, "GetCapabilities", "", &[])?;
        match reply.body.first() {
            Some(Value::Array(items)) => Ok(items.iter().filter_map(Value::as_str).map(str::to_string).collect()),
            _ => Err(invalid("GetCapabilities gave no list")),
        }
    }

    /// Show a notification (`Notify`): from application `app`, no icon
    /// name, `actions` (key, label) as its buttons, normal urgency, `image`
    /// as its `image-data` hint when given, for `timeout_ms` (-1: the
    /// server's choice); the body as given (escape it first where the
    /// server reads markup, `escape_markup`). The server's id for it.
    pub fn notify(&mut self, app: &str, summary: &str, body: &str, image: Option<&Image>, actions: &[(String, String)],
                  timeout_ms: i32) -> io::Result<u32> {
        let mut w = Writer::default();
        w.string(app);
        w.u32(0); // replaces_id: a new notification
        w.string(""); // app_icon
        w.string(summary);
        w.string(body);
        w.array(4, |w| for (key, label) in actions { w.string(key); w.string(label); });
        w.array(8, |w| {
            w.open_struct();
            w.string("urgency");
            w.variant("y", |w| w.byte(NORMAL_URGENCY));
            if let Some(image) = image {
                w.open_struct();
                w.string(IMAGE_HINT);
                w.variant(IMAGE_SIGNATURE, |w| write_image(w, image));
            }
        });
        w.i32(timeout_ms);
        let reply = self.call(NOTIFICATIONS_NAME, NOTIFICATIONS_PATH, NOTIFICATIONS_NAME, "Notify", "susssasa{sv}i", &w.buf)?;
        reply.body.first().and_then(Value::as_u32).ok_or_else(|| invalid("Notify gave no id"))
    }
}

/// The specification's normal urgency.
const NORMAL_URGENCY: u8 = 1;

/// What the notification server reports of a notification (ADR-0171
/// addendum): the user chose one of its actions, or it closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteEvent {
    /// `ActionInvoked(u id, s action_key)`.
    Action { id: u32, key: String },
    /// `NotificationClosed(u id, u reason)`: 1 expired, 2 dismissed by the
    /// user, 3 closed by a call, 4 undefined.
    Closed { id: u32, reason: u32 },
}

impl NoteEvent {
    /// The event a signal carries, when `m` is one of the notification
    /// server's (`owner` its unique name) with the arguments the
    /// specification gives it.
    pub fn of(m: &Message, owner: &str) -> Option<NoteEvent> {
        if m.kind != message::SIGNAL || m.sender.as_deref() != Some(owner)
            || m.interface.as_deref() != Some(NOTIFICATIONS_NAME) || m.path.as_deref() != Some(NOTIFICATIONS_PATH) {
            return None;
        }
        match (m.member.as_deref()?, m.body.as_slice()) {
            ("ActionInvoked", [Value::U32(id), Value::Str(key)]) => Some(NoteEvent::Action { id: *id, key: key.clone() }),
            ("NotificationClosed", [Value::U32(id), Value::U32(reason)]) => Some(NoteEvent::Closed { id: *id, reason: *reason }),
            _ => None,
        }
    }
}

/// The specification's hint for raw image data (version 1.2; `image_data`
/// and `icon_data` before), and its type: width, height, rowstride, has
/// alpha, bits per sample, channels, the bytes.
const IMAGE_HINT: &str = "image-data";
const IMAGE_SIGNATURE: &str = "(iiibiiay)";

fn write_image(w: &mut Writer, image: &Image) {
    w.open_struct();
    w.i32(image.width as i32);
    w.i32(image.height as i32);
    w.i32(image.width as i32 * 4);
    w.bool(true);
    w.i32(8);
    w.i32(4);
    w.array(1, |w| w.buf.extend_from_slice(&image.rgba));
}

/// Text for a server that reads markup in a body (`body-markup`): `&`, `<`
/// and `>` as entities, so no markup or link passes through.
pub fn escape_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// `warpine --host-notification SUMMARY [BODY]`: show one notification
/// through the host's session bus as Warpine's desktop server would
/// (ADR-0171), confined as it is, and say what happened. For trying it on
/// a desktop, and `ci/check_desktop.sh`.
pub const NOTIFY_SWITCH: &str = "--host-notification";

/// How long a notification shows on the host: as on Warpine's desktop.
pub const NOTIFY_TIMEOUT_MS: i32 = 8000;

/// The diagnostic's work: 0 when the host showed it.
pub fn notify_once(summary: &str, body: &str) -> i32 {
    let shown = HostBus::session().and_then(|mut bus| {
        let caps = bus.notification_capabilities()?;
        let body = if caps.iter().any(|c| c == "body-markup") { escape_markup(body) } else { body.to_string() };
        let id = bus.notify("Warpine", summary, &body, None, &[], NOTIFY_TIMEOUT_MS)?;
        Ok((id, caps))
    });
    match shown {
        Ok((id, caps)) => {
            println!("warpine: notification {id} shown (the server offers {})", caps.join(", "));
            0
        }
        Err(e) => {
            println!("warpine: no notification shown: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use message::test_reply;

    #[test]
    fn addresses_name_unix_sockets_in_order() {
        assert_eq!(unix_addresses("unix:path=/run/user/1000/bus"), vec![(false, "/run/user/1000/bus".to_string())]);
        assert_eq!(unix_addresses("tcp:host=x,port=1;unix:abstract=/tmp/dbus-a%2cb,guid=00;unix:path=/x"),
                   vec![(true, "/tmp/dbus-a,b".to_string()), (false, "/x".to_string())]);
        assert!(unix_addresses("unix:path=%zz").is_empty() && unix_addresses("").is_empty());
    }

    #[test]
    fn markup_is_escaped() {
        assert_eq!(escape_markup("<a href=\"x\">tea & cake</a>"), "&lt;a href=\"x\"&gt;tea &amp; cake&lt;/a&gt;");
    }

    /// The calls a fake bus expects, by member, and its answer to each
    /// (given the call's serial).
    type Answers = Vec<(&'static str, Box<dyn Fn(u32) -> Vec<u8> + Send>)>;

    /// A fake bus on a socket pair: the login, `Hello`, then the calls,
    /// answered as `answer` says; its replies written a byte at a time
    /// where `split`.
    fn fake_bus(answers: Answers, split: bool) -> (UnixStream, std::thread::JoinHandle<Vec<Message>>) {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let server = std::thread::spawn(move || {
            let mut s = theirs;
            let mut auth = Vec::new();
            let mut b = [0u8];
            while !auth.ends_with(b"\r\n") { s.read_exact(&mut b).unwrap(); auth.push(b[0]); }
            assert!(auth.starts_with(b"\0AUTH EXTERNAL "), "{auth:?}");
            s.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n").unwrap();
            let mut begin = [0u8; 7];
            s.read_exact(&mut begin).unwrap();
            assert_eq!(&begin, b"BEGIN\r\n");
            let mut calls = Vec::new();
            for (member, answer) in answers {
                let mut head = [0u8; 16];
                s.read_exact(&mut head).unwrap();
                let mut buf = head.to_vec();
                buf.resize(message::message_length(&head).unwrap(), 0);
                s.read_exact(&mut buf[16..]).unwrap();
                let m = message::decode(&buf).unwrap();
                assert_eq!(m.member.as_deref(), Some(member));
                // A reply to some other call first, which the client skips.
                let mut bytes = test_reply(message::METHOD_RETURN, 90, m.serial + 1000, None, "", &[]);
                bytes.extend(answer(m.serial));
                if split { for b in bytes { s.write_all(&[b]).unwrap(); } } else { s.write_all(&bytes).unwrap(); }
                calls.push(m);
            }
            calls
        });
        (ours, server)
    }

    fn string_body(s: &str) -> Vec<u8> { let mut w = Writer::default(); w.string(s); w.buf }

    #[test]
    fn a_notification_goes_through_a_bus() {
        for split in [false, true] {
            let answers: Answers = vec![
                ("Hello", Box::new(|serial| test_reply(message::METHOD_RETURN, 1, serial, None, "s", &string_body(":1.42")))),
                ("GetCapabilities", Box::new(|serial| {
                    let mut w = Writer::default();
                    w.array(4, |w| { w.string("body"); w.string("body-markup"); });
                    test_reply(message::METHOD_RETURN, 2, serial, None, "as", &w.buf)
                })),
                ("Notify", Box::new(|serial| test_reply(message::METHOD_RETURN, 3, serial, None, "u", &7u32.to_le_bytes()))),
            ];
            let (ours, server) = fake_bus(answers, split);
            let mut bus = HostBus::open(ours).expect("open");
            assert_eq!(bus.unique, ":1.42");
            assert_eq!(bus.notification_capabilities().expect("caps"), vec!["body", "body-markup"]);
            assert_eq!(bus.notify("Warpine", "Title", "a &amp; b", None, &[], 8000).expect("notify"), 7);
            let calls = server.join().expect("server");
            let n = &calls[2];
            assert_eq!((n.destination.as_deref(), n.interface.as_deref(), n.signature.as_str()),
                       (Some(NOTIFICATIONS_NAME), Some(NOTIFICATIONS_NAME), "susssasa{sv}i"));
            assert_eq!(n.body[0], Value::Str("Warpine".into()));
            assert_eq!((n.body[3].as_str(), n.body[4].as_str()), (Some("Title"), Some("a &amp; b")));
            assert_eq!(n.body[7], Value::I32(8000));
        }
    }

    /// The host's reduced-motion preference (ADR-0216): the portal's own
    /// key, else GNOME's, in either version of the Settings interface; an
    /// answer of another type is none, and a bus that breaks is an error.
    #[test]
    fn the_reduced_motion_preference_is_read_from_the_portal() {
        let value = |sig: &'static str, v: u32, nested: bool| move |serial: u32| {
            let mut w = Writer::default();
            let one = |w: &mut Writer| w.variant(sig, |w| w.u32(v));
            if nested { w.variant("v", one) } else { one(&mut w) }
            test_reply(message::METHOD_RETURN, 2, serial, None, "v", &w.buf)
        };
        let none = |serial: u32| test_reply(message::ERROR, 2, serial, Some("org.freedesktop.portal.Error.NotFound"), "s", &string_body("no such key"));
        type One = (&'static str, Box<dyn Fn(u32) -> Vec<u8> + Send>);
        let missing = || -> [One; 2] { [("ReadOne", Box::new(none)), ("Read", Box::new(none))] };
        let ask = |answers: Vec<One>| {
            let mut all: Answers = vec![("Hello", Box::new(|serial| test_reply(message::METHOD_RETURN, 1, serial, None, "s", &string_body(":1.42"))))];
            all.extend(answers);
            let (ours, server) = fake_bus(all, false);
            let got = appearance::reduced_motion(&mut HostBus::open(ours).expect("open"));
            (got, server.join().expect("server"))
        };
        for (v, reduced) in [(0, false), (1, true), (2, false)] {
            let (got, calls) = ask(vec![("ReadOne", Box::new(value("u", v, false)))]);
            assert_eq!(got.unwrap(), Some(reduced), "{v}");
            assert_eq!(calls[1].destination.as_deref(), Some("org.freedesktop.portal.Desktop"));
            assert_eq!(calls[1].body, ["org.freedesktop.appearance", "reduced-motion"].map(|s| Value::Str(s.into())));
        }
        // An older interface, then one that has GNOME's key alone.
        let old = |v: u32| -> Vec<One> { vec![("ReadOne", Box::new(none)), ("Read", Box::new(value("u", v, true)))] };
        assert_eq!(ask(old(1)).0.unwrap(), Some(true));
        for (on, reduced) in [(1, false), (0, true)] {
            let (got, calls) = ask(missing().into_iter().chain([("ReadOne", Box::new(value("b", on, false)) as _)]).collect());
            assert_eq!(got.unwrap(), Some(reduced));
            assert_eq!(calls[3].body, ["org.gnome.desktop.interface", "enable-animations"].map(|s| Value::Str(s.into())));
        }
        assert_eq!(ask(missing().into_iter().chain(missing()).collect()).0.unwrap(), None);
        // Of another type: not said by this key.
        assert_eq!(ask([("ReadOne", Box::new(value("i", 1, false)) as _)].into_iter().chain(missing()).collect()).0.unwrap(), None);
        assert!(ask(vec![]).0.is_err(), "the bus went away");
    }

    /// A notification's image goes as the specification's `image-data`
    /// hint (ADR-0171 addendum): `(iiibiiay)`, RGBA with alpha, 8 bits a
    /// sample, 4 channels, rows of 4 × width bytes, read back as written.
    #[test]
    fn an_image_goes_as_the_image_data_hint() {
        let answers: Answers = vec![
            ("Hello", Box::new(|serial| test_reply(message::METHOD_RETURN, 1, serial, None, "s", &string_body(":1.42")))),
            ("Notify", Box::new(|serial| test_reply(message::METHOD_RETURN, 3, serial, None, "u", &9u32.to_le_bytes()))),
        ];
        let (ours, server) = fake_bus(answers, false);
        let mut bus = HostBus::open(ours).expect("open");
        let rgba: Vec<u8> = (0..2 * 3 * 4).collect();
        let image = Image::new(2, 3, rgba.clone()).expect("an image");
        assert_eq!(bus.notify("Warpine", "Title", "", Some(&image), &[], 8000).expect("notify"), 9);
        let calls = server.join().expect("server");
        let Value::Array(hints) = &calls[1].body[6] else { panic!("no hints: {:?}", calls[1].body) };
        let hint = |name: &str| hints.iter().find_map(|h| match h {
            Value::DictEntry(k, v) if k.as_str() == Some(name) => Some((**v).clone()),
            _ => None,
        });
        assert_eq!(hint("urgency"), Some(Value::Variant(Box::new(Value::Byte(NORMAL_URGENCY)))));
        let bytes = Value::Array(rgba.iter().map(|&b| Value::Byte(b)).collect());
        assert_eq!(hint("image-data"), Some(Value::Variant(Box::new(Value::Struct(vec![
            Value::I32(2), Value::I32(3), Value::I32(8), Value::Bool(true), Value::I32(8), Value::I32(4), bytes])))));
    }

    /// The notification server's two signals (ADR-0171 addendum) are its
    /// events only from its own unique name, on its path and interface,
    /// with the arguments the specification gives them.
    #[test]
    fn note_events_come_only_from_the_notification_server() {
        let signal = |sender: &str, member: &str, body: Vec<Value>| Message {
            kind: message::SIGNAL, flags: 0, serial: 5, reply_serial: None, path: Some(NOTIFICATIONS_PATH.into()),
            interface: Some(NOTIFICATIONS_NAME.into()), member: Some(member.into()), error_name: None, destination: None,
            sender: Some(sender.into()), signature: String::new(), body,
        };
        let action = signal(":1.9", "ActionInvoked", vec![Value::U32(7), Value::Str("ok".into())]);
        assert_eq!(NoteEvent::of(&action, ":1.9"), Some(NoteEvent::Action { id: 7, key: "ok".into() }));
        let closed = signal(":1.9", "NotificationClosed", vec![Value::U32(7), Value::U32(2)]);
        assert_eq!(NoteEvent::of(&closed, ":1.9"), Some(NoteEvent::Closed { id: 7, reason: 2 }));
        assert_eq!(NoteEvent::of(&action, ":1.10"), None, "another sender");
        assert_eq!(NoteEvent::of(&signal(":1.9", "ActionInvoked", vec![Value::U32(7)]), ":1.9"), None, "too few arguments");
        assert_eq!(NoteEvent::of(&signal(":1.9", "NotificationClosed", vec![Value::U32(7), Value::Str("2".into())]), ":1.9"), None);
        assert_eq!(NoteEvent::of(&signal(":1.9", "ActivationToken", vec![Value::U32(7), Value::Str("t".into())]), ":1.9"), None);
        let mut elsewhere = action.clone();
        elsewhere.path = Some("/other".into());
        assert_eq!(NoteEvent::of(&elsewhere, ":1.9"), None, "another path");
        let mut call = action;
        call.kind = message::METHOD_CALL;
        assert_eq!(NoteEvent::of(&call, ":1.9"), None, "not a signal");
    }

    /// A notification's actions go as `as`, key then label.
    #[test]
    fn actions_go_as_keys_and_labels() {
        let answers: Answers = vec![
            ("Hello", Box::new(|serial| test_reply(message::METHOD_RETURN, 1, serial, None, "s", &string_body(":1.42")))),
            ("Notify", Box::new(|serial| test_reply(message::METHOD_RETURN, 3, serial, None, "u", &9u32.to_le_bytes()))),
        ];
        let (ours, server) = fake_bus(answers, false);
        let mut bus = HostBus::open(ours).expect("open");
        let actions = [("ok".to_string(), "Open".to_string()), ("later".to_string(), "Later".to_string())];
        bus.notify("Warpine", "Title", "", None, &actions, 8000).expect("notify");
        let calls = server.join().expect("server");
        assert_eq!(calls[1].body[5], Value::Array(["ok", "Open", "later", "Later"].iter().map(|s| Value::Str(s.to_string())).collect()));
    }

    #[test]
    fn images_are_bounded() {
        assert_eq!(MAX_IMAGE_SIDE, crate::desktop::proto::MAX_NOTE_IMAGE_SIDE, "the desktop protocol carries them whole");
        assert_eq!((notifier::MAX_ACTIONS, notifier::MAX_ACTION_TEXT),
                   (crate::desktop::proto::MAX_NOTE_ACTIONS, crate::desktop::proto::MAX_NOTE_ACTION_TEXT));
        assert!(Image::new(MAX_IMAGE_SIDE, 1, vec![0; MAX_IMAGE_SIDE as usize * 4]).is_some());
        assert!(Image::new(MAX_IMAGE_SIDE + 1, 1, vec![0; (MAX_IMAGE_SIDE as usize + 1) * 4]).is_none());
        assert!(Image::new(0, 1, Vec::new()).is_none());
        assert!(Image::new(2, 2, vec![0; 15]).is_none(), "not its pixels");
    }

    #[test]
    fn an_error_reply_is_an_error() {
        let answers: Answers = vec![
            ("Hello", Box::new(|serial| test_reply(message::METHOD_RETURN, 1, serial, None, "s", &string_body(":1.1")))),
            ("GetCapabilities", Box::new(|serial| test_reply(message::ERROR, 2, serial, Some("org.freedesktop.DBus.Error.ServiceUnknown"),
                                                                "s", &string_body("no notifications")))),
        ];
        let (ours, server) = fake_bus(answers, false);
        let mut bus = HostBus::open(ours).expect("open");
        let e = bus.notification_capabilities().expect_err("refused");
        assert!(e.to_string().contains("ServiceUnknown: no notifications"), "{e}");
        server.join().expect("server");
    }

    #[test]
    fn a_refused_login_is_an_error() {
        let (ours, mut theirs) = UnixStream::pair().expect("pair");
        let t = std::thread::spawn(move || {
            let mut b = [0u8; 64];
            let _ = theirs.read(&mut b);
            theirs.write_all(b"REJECTED EXTERNAL\r\n").unwrap();
        });
        assert!(HostBus::open(ours).err().is_some_and(|e| e.to_string().contains("refused the login")));
        t.join().unwrap();
    }
}
