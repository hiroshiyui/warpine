// SPDX-License-Identifier: GPL-3.0-or-later

//! The system message bus's protocol (ADR-0166): one message per packet
//! on the session's `bus.sock` (`SOCK_SEQPACKET`, as the desktop's,
//! ADR-0052), each a tag byte and its fields, little-endian. Strictly
//! decoded: every name is bounded and well formed, a message's arguments
//! are a [`Type`] signature and a CDR body the broker checks against it
//! ([`super::types::check`]), and nothing is left over.
//!
//! Shared with the fuzz target `bus_proto` through `#[path]`.

use super::types::{MAX_BODY, Type};

/// The protocol's version, in `Hello` and `Welcome`.
/// 2: `NewLink`, and an address in place of a socket file (ADR-0167
/// amendment); no release carried 1. 3: `EmitTo`, a directed signal
/// (ADR-0171 addendum, round seven S2). 4: `NameHasOwner`, and
/// [`DONE_NOT_STARTED`] (ADR-0226 stage 3).
pub const PROTOCOL_VERSION: u32 = 4;
/// The longest bus name, object path, interface, member or error name.
pub const MAX_NAME: usize = 255;
/// The longest signature.
pub const MAX_SIGNATURE: usize = 16 * 1024;
/// The longest error text.
pub const MAX_ERROR_TEXT: usize = 1024;

/// What a message is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Call = 1,
    Reply = 2,
    Error = 3,
    Signal = 4,
}

impl Kind {
    fn from_u8(v: u8) -> Option<Kind> {
        Some(match v { 1 => Kind::Call, 2 => Kind::Reply, 3 => Kind::Error, 4 => Kind::Signal, _ => return None })
    }
}

/// A message's arguments: their type's signature and their CDR body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    pub signature: Vec<u8>,
    pub body: Vec<u8>,
}

impl Args {
    /// No arguments (`void`).
    pub fn none() -> Args {
        let mut signature = Vec::new();
        super::types::encode_type(&Type::Void, &mut signature);
        Args { signature, body: Vec::new() }
    }

    /// Whether the body is one value of the signature's type.
    pub fn well_formed(&self) -> bool {
        super::types::decode_type(&self.signature).is_some_and(|t| super::types::check(&t, &self.body))
    }
}

/// A message as a client receives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub kind: Kind,
    /// A call's id, to reply with; a reply's or error's: the caller's
    /// serial of the call it answers; a signal's: 0.
    pub serial: u32,
    /// The sender's unique name (`:<n>`), set by the broker.
    pub sender: String,
    pub path: String,
    pub interface: String,
    pub member: String,
    /// An error's name (empty otherwise).
    pub error: String,
    /// A call's or signal's sender's package ID, set by the broker from
    /// its policy (empty outside packages; ADR-0166 step 4: a service
    /// such as the Shell decides by it).
    pub package: String,
    pub args: Args,
}

/// What a package's process may do on the bus (ADR-0166, decision 4),
/// told by Warpine's host code in the `Hello` it sends before the process
/// confines itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Policy {
    /// The package's ID: it owns this name and those under it.
    pub package: String,
    /// More names it may own (each under its ID; `name.*` for those below).
    pub own: Vec<String>,
    /// The names it may call and hear signals from.
    pub talk: Vec<String>,
    /// The packages that may call it (IDs, `prefix.*` for those below).
    pub allow: Vec<String>,
    /// Its manifest's folders (ADR-0167 step 3), which Warpine's services
    /// learn through `QueryCaller`.
    pub grants: Grants,
}

/// A package's folder grants (ADR-0167, decision 5): OS/2 paths as its
/// manifest's `[permissions]` lists them; its data folder,
/// `C:\WARPINE\DATA\<ID>`, follows from its ID.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grants {
    pub read: Vec<String>,
    pub write: Vec<String>,
}

/// The most names in one of a policy's lists.
pub const MAX_POLICY_NAMES: usize = 64;
/// The longest granted folder, or path asked about (an OS/2 path:
/// `CCHMAXPATH`).
pub const MAX_GRANT_PATH: usize = 260;
/// The most folders in one of a package's grant lists (a manifest's
/// arrays hold at most 256 strings).
pub const MAX_GRANTS: usize = 256;

/// From a client to the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMsg {
    /// The first message: the protocol's version, and a package's policy
    /// (`None`: a program outside packages).
    Hello { version: u32, policy: Option<Policy> },
    /// Own `name`; answered with `Done`.
    RequestName { serial: u32, name: String },
    ReleaseName { serial: u32, name: String },
    /// Signals from `sender` (empty: any), of `interface`, `member`
    /// (empty: any); answered with `Done`.
    Subscribe { serial: u32, sender: String, interface: String, member: String },
    Unsubscribe { serial: u32, sender: String, interface: String, member: String },
    /// A method call; answered with a reply or an error delivered under
    /// `serial`, or `Done` with an error code when it cannot be sent.
    Call { serial: u32, destination: String, path: String, interface: String, member: String, args: Args },
    /// A signal to every subscriber.
    Emit { path: String, interface: String, member: String, args: Args },
    /// A signal to the client owning `destination` alone (a unique name
    /// or one it owns), when it subscribes to it (ADR-0171 addendum,
    /// round seven S2): what one caller may hear, another must not.
    EmitTo { destination: String, path: String, interface: String, member: String, args: Args },
    /// The answer to the call delivered with id `call`.
    Reply { call: u32, args: Args },
    /// An error answering call `call`.
    Error { call: u32, name: String, text: String },
    /// A new link for a process this client starts (ADR-0167 amendment):
    /// answered with `Done` carrying the link's other end as a descriptor,
    /// bound to this client's policy whatever its `Hello` says.
    NewLink { serial: u32 },
    /// The package and grants of the caller of call `call`, which this
    /// client was delivered and has not answered (ADR-0167 step 3):
    /// answered with `Caller`, or `Done` with an error code. Only for a
    /// client outside packages (Warpine's own services).
    QueryCaller { serial: u32, call: u32 },
    /// Whether a client owns `name`, without starting its provider:
    /// answered with `Done` ([`DONE_OK`] or [`DONE_NO_SUCH_NAME`]). Only
    /// for a client outside packages.
    NameHasOwner { serial: u32, name: String },
    /// From a package's anchor (ADR-0169 step 2): the mount namespace whose
    /// descriptor comes with this message, its package's process's, is
    /// this client's package: every connection from it gets this client's
    /// policy. Answered with `Done`.
    RegisterNamespace { serial: u32 },
}

/// From the broker to a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMsg {
    /// The answer to `Hello`: this client's unique name, and whether the
    /// broker starts providers itself (a launcher runs, ADR-0167 step 2),
    /// so the client must not.
    Welcome { version: u32, unique: String, activates: bool },
    /// How request `serial` went: [`DONE_OK`] or an error code.
    Done { serial: u32, code: u32 },
    Deliver(Delivery),
    /// The answer to `QueryCaller`: the caller's package (empty, and no
    /// grants, outside packages).
    Caller { serial: u32, package: String, grants: Grants },
}

// The codes of `Done`.
pub const DONE_OK: u32 = 0;
/// The name is owned by another client.
pub const DONE_NAME_TAKEN: u32 = 1;
/// The client does not own the name.
pub const DONE_NOT_OWNER: u32 = 2;
/// No client owns the destination.
pub const DONE_NO_SUCH_NAME: u32 = 3;
/// The policy refuses it (ADR-0166, decision 4).
pub const DONE_DENIED: u32 = 4;
/// A limit was reached: names, subscriptions, queued messages.
pub const DONE_FULL: u32 = 5;
/// A malformed name, path or arguments.
pub const DONE_INVALID: u32 = 6;
/// Not an answer: nobody owns the destination yet, and the launcher is
/// starting its provider; the call is held for at most
/// [`ACTIVATION_HOLD`] and answered then (ADR-0167, decision 4).
pub const DONE_STARTING: u32 = 7;
/// No client owns the destination, and the broker lost its launcher
/// (ADR-0223): a caller outside packages may start the provider itself.
pub const DONE_NO_LAUNCHER: u32 = 8;
/// No client owns the destination: something provides it, but it did not
/// start, or did not own the name in time ([`ACTIVATION_HOLD`]).
pub const DONE_NOT_STARTED: u32 = 9;

/// How long the broker holds a call while its destination's provider
/// starts.
pub const ACTIVATION_HOLD: std::time::Duration = std::time::Duration::from_secs(15);

/// The longest a caller waits for a call's reply (`WrpBusCall`'s
/// timeout's bound); the broker remembers a call longer than that.
pub const MAX_CALL_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The longest Warpine's own calls wait for a user's answer in the
/// Workplace Shell (a package's file dialog, the question about its
/// dangerous grants; ADR-0211): the broker remembers a call that long.
pub const MAX_USER_WAIT: std::time::Duration = std::time::Duration::from_secs(900);

/// Between the broker and the launcher, on their private pair (ADR-0167,
/// decision 3): nothing else is said there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchMsg {
    /// From the broker: start the provider of `name`.
    Start { name: String },
    /// From the launcher: how the start of `name`'s provider went
    /// (`LAUNCH_*`).
    Result { name: String, code: u32 },
}

/// It started, or it runs already.
pub const LAUNCH_STARTED: u32 = 0;
/// Nothing provides the name.
pub const LAUNCH_NONE: u32 = 1;
/// A limit refuses another start for now.
pub const LAUNCH_LIMIT: u32 = 2;
/// Starting it failed.
pub const LAUNCH_FAILED: u32 = 3;
/// Not an answer: a provider the launcher started for the name has
/// ended (say, at once, as a second Workplace Shell does while the first
/// still runs); the broker asks again while calls are held for it.
pub const LAUNCH_ENDED: u32 = 4;

mod tag {
    pub const HELLO: u8 = 1;
    pub const REQUEST_NAME: u8 = 2;
    pub const RELEASE_NAME: u8 = 3;
    pub const SUBSCRIBE: u8 = 4;
    pub const UNSUBSCRIBE: u8 = 5;
    pub const CALL: u8 = 6;
    pub const EMIT: u8 = 7;
    pub const REPLY: u8 = 8;
    pub const ERROR: u8 = 9;
    pub const NEW_LINK: u8 = 10;
    pub const QUERY_CALLER: u8 = 11;
    pub const NAME_HAS_OWNER: u8 = 14;
    pub const REGISTER_NAMESPACE: u8 = 12;
    pub const EMIT_TO: u8 = 13;
    pub const WELCOME: u8 = 101;
    pub const DONE: u8 = 102;
    pub const DELIVER: u8 = 103;
    pub const CALLER: u8 = 104;
    pub const LAUNCH_START: u8 = 201;
    pub const LAUNCH_RESULT: u8 = 202;
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn new(tag: u8) -> Writer { Writer(vec![tag]) }
    fn u32(&mut self, v: u32) { self.0.extend(v.to_le_bytes()); }
    fn text(&mut self, s: &str) { self.bytes(s.as_bytes()); }
    fn bytes(&mut self, b: &[u8]) { self.u32(b.len() as u32); self.0.extend_from_slice(b); }
    fn args(&mut self, a: &Args) { self.bytes(&a.signature); self.bytes(&a.body); }
    fn list(&mut self, list: &[String]) { self.u32(list.len() as u32); for n in list { self.text(n); } }
    fn grants(&mut self, g: &Grants) { self.list(&g.read); self.list(&g.write); }
}

/// Why a packet was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError(pub &'static str);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.0) }
}

struct Reader<'a> { b: &'a [u8], at: usize }

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8, DecodeError> {
        let v = *self.b.get(self.at).ok_or(DecodeError("cut short"))?;
        self.at += 1;
        Ok(v)
    }
    fn u32(&mut self) -> Result<u32, DecodeError> {
        let v = self.b.get(self.at..self.at + 4).ok_or(DecodeError("cut short"))?;
        self.at += 4;
        Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }
    fn bytes(&mut self, max: usize) -> Result<&'a [u8], DecodeError> {
        let n = self.u32()? as usize;
        if n > max { return Err(DecodeError("a field too long")); }
        let v = self.b.get(self.at..self.at + n).ok_or(DecodeError("cut short"))?;
        self.at += n;
        Ok(v)
    }
    fn text(&mut self, max: usize) -> Result<String, DecodeError> {
        let b = self.bytes(max)?;
        let s = std::str::from_utf8(b).map_err(|_| DecodeError("text not UTF-8"))?;
        if s.chars().any(char::is_control) { return Err(DecodeError("a control character in text")); }
        Ok(s.to_string())
    }
    fn name(&mut self) -> Result<String, DecodeError> { self.text(MAX_NAME) }
    fn args(&mut self) -> Result<Args, DecodeError> {
        let signature = self.bytes(MAX_SIGNATURE)?.to_vec();
        let body = self.bytes(MAX_BODY)?.to_vec();
        Ok(Args { signature, body })
    }
    /// A list of at most `items` texts of at most `max` bytes.
    fn list(&mut self, items: usize, max: usize) -> Result<Vec<String>, DecodeError> {
        let n = self.u32()? as usize;
        if n > items { return Err(DecodeError("a policy list too long")); }
        (0..n).map(|_| self.text(max)).collect()
    }
    fn grants(&mut self) -> Result<Grants, DecodeError> {
        Ok(Grants { read: self.list(MAX_GRANTS, MAX_GRANT_PATH)?, write: self.list(MAX_GRANTS, MAX_GRANT_PATH)? })
    }
    fn end(&self) -> Result<(), DecodeError> {
        if self.at == self.b.len() { Ok(()) } else { Err(DecodeError("bytes left over")) }
    }
}

impl ClientMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w;
        match self {
            ClientMsg::Hello { version, policy } => {
                w = Writer::new(tag::HELLO);
                w.u32(*version);
                match policy {
                    None => w.0.push(0),
                    Some(p) => {
                        w.0.push(1);
                        w.text(&p.package);
                        for list in [&p.own, &p.talk, &p.allow] { w.list(list); }
                        w.grants(&p.grants);
                    }
                }
            }
            ClientMsg::RequestName { serial, name } => { w = Writer::new(tag::REQUEST_NAME); w.u32(*serial); w.text(name); }
            ClientMsg::ReleaseName { serial, name } => { w = Writer::new(tag::RELEASE_NAME); w.u32(*serial); w.text(name); }
            ClientMsg::Subscribe { serial, sender, interface, member } |
            ClientMsg::Unsubscribe { serial, sender, interface, member } => {
                w = Writer::new(if matches!(self, ClientMsg::Subscribe { .. }) { tag::SUBSCRIBE } else { tag::UNSUBSCRIBE });
                w.u32(*serial); w.text(sender); w.text(interface); w.text(member);
            }
            ClientMsg::Call { serial, destination, path, interface, member, args } => {
                w = Writer::new(tag::CALL);
                w.u32(*serial); w.text(destination); w.text(path); w.text(interface); w.text(member); w.args(args);
            }
            ClientMsg::Emit { path, interface, member, args } => {
                w = Writer::new(tag::EMIT);
                w.text(path); w.text(interface); w.text(member); w.args(args);
            }
            ClientMsg::EmitTo { destination, path, interface, member, args } => {
                w = Writer::new(tag::EMIT_TO);
                w.text(destination); w.text(path); w.text(interface); w.text(member); w.args(args);
            }
            ClientMsg::Reply { call, args } => { w = Writer::new(tag::REPLY); w.u32(*call); w.args(args); }
            ClientMsg::Error { call, name, text } => { w = Writer::new(tag::ERROR); w.u32(*call); w.text(name); w.text(text); }
            ClientMsg::NewLink { serial } => { w = Writer::new(tag::NEW_LINK); w.u32(*serial); }
            ClientMsg::NameHasOwner { serial, name } => { w = Writer::new(tag::NAME_HAS_OWNER); w.u32(*serial); w.text(name); }
            ClientMsg::QueryCaller { serial, call } => { w = Writer::new(tag::QUERY_CALLER); w.u32(*serial); w.u32(*call); }
            ClientMsg::RegisterNamespace { serial } => { w = Writer::new(tag::REGISTER_NAMESPACE); w.u32(*serial); }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Result<ClientMsg, DecodeError> {
        let mut r = Reader { b, at: 0 };
        let m = match r.u8()? {
            tag::HELLO => {
                let version = r.u32()?;
                let policy = match r.u8()? {
                    0 => None,
                    1 => {
                        let package = r.name()?;
                        let (own, talk, allow) = (r.list(MAX_POLICY_NAMES, MAX_NAME)?, r.list(MAX_POLICY_NAMES, MAX_NAME)?,
                                                  r.list(MAX_POLICY_NAMES, MAX_NAME)?);
                        Some(Policy { package, own, talk, allow, grants: r.grants()? })
                    }
                    _ => return Err(DecodeError("a bad policy flag")),
                };
                ClientMsg::Hello { version, policy }
            }
            tag::REQUEST_NAME => ClientMsg::RequestName { serial: r.u32()?, name: r.name()? },
            tag::RELEASE_NAME => ClientMsg::ReleaseName { serial: r.u32()?, name: r.name()? },
            t @ (tag::SUBSCRIBE | tag::UNSUBSCRIBE) => {
                let (serial, sender, interface, member) = (r.u32()?, r.name()?, r.name()?, r.name()?);
                if t == tag::SUBSCRIBE { ClientMsg::Subscribe { serial, sender, interface, member } }
                else { ClientMsg::Unsubscribe { serial, sender, interface, member } }
            }
            tag::CALL => ClientMsg::Call { serial: r.u32()?, destination: r.name()?, path: r.name()?,
                                           interface: r.name()?, member: r.name()?, args: r.args()? },
            tag::EMIT => ClientMsg::Emit { path: r.name()?, interface: r.name()?, member: r.name()?, args: r.args()? },
            tag::EMIT_TO => ClientMsg::EmitTo { destination: r.name()?, path: r.name()?, interface: r.name()?,
                                                member: r.name()?, args: r.args()? },
            tag::REPLY => ClientMsg::Reply { call: r.u32()?, args: r.args()? },
            tag::ERROR => ClientMsg::Error { call: r.u32()?, name: r.name()?, text: r.text(MAX_ERROR_TEXT)? },
            tag::NEW_LINK => ClientMsg::NewLink { serial: r.u32()? },
            tag::NAME_HAS_OWNER => ClientMsg::NameHasOwner { serial: r.u32()?, name: r.name()? },
            tag::QUERY_CALLER => ClientMsg::QueryCaller { serial: r.u32()?, call: r.u32()? },
            tag::REGISTER_NAMESPACE => ClientMsg::RegisterNamespace { serial: r.u32()? },
            _ => return Err(DecodeError("an unknown message")),
        };
        r.end()?;
        Ok(m)
    }
}

impl ServerMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w;
        match self {
            ServerMsg::Welcome { version, unique, activates } => {
                w = Writer::new(tag::WELCOME); w.u32(*version); w.text(unique); w.0.push(u8::from(*activates));
            }
            ServerMsg::Done { serial, code } => { w = Writer::new(tag::DONE); w.u32(*serial); w.u32(*code); }
            ServerMsg::Deliver(d) => {
                w = Writer::new(tag::DELIVER);
                w.0.push(d.kind as u8);
                w.u32(d.serial);
                for s in [&d.sender, &d.path, &d.interface, &d.member, &d.error, &d.package] { w.text(s); }
                w.args(&d.args);
            }
            ServerMsg::Caller { serial, package, grants } => {
                w = Writer::new(tag::CALLER); w.u32(*serial); w.text(package); w.grants(grants);
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Result<ServerMsg, DecodeError> {
        let mut r = Reader { b, at: 0 };
        let m = match r.u8()? {
            tag::WELCOME => ServerMsg::Welcome { version: r.u32()?, unique: r.name()?, activates: match r.u8()? {
                0 => false, 1 => true, _ => return Err(DecodeError("a bad flag")) } },
            tag::DONE => ServerMsg::Done { serial: r.u32()?, code: r.u32()? },
            tag::DELIVER => {
                let kind = Kind::from_u8(r.u8()?).ok_or(DecodeError("an unknown kind"))?;
                ServerMsg::Deliver(Delivery {
                    kind, serial: r.u32()?, sender: r.name()?, path: r.name()?, interface: r.name()?,
                    member: r.name()?, error: r.name()?, package: r.name()?, args: r.args()?,
                })
            }
            tag::CALLER => ServerMsg::Caller { serial: r.u32()?, package: r.name()?, grants: r.grants()? },
            _ => return Err(DecodeError("an unknown message")),
        };
        r.end()?;
        Ok(m)
    }
}

impl LaunchMsg {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            LaunchMsg::Start { name } => { let mut w = Writer::new(tag::LAUNCH_START); w.text(name); w.0 }
            LaunchMsg::Result { name, code } => { let mut w = Writer::new(tag::LAUNCH_RESULT); w.text(name); w.u32(*code); w.0 }
        }
    }

    pub fn decode(b: &[u8]) -> Result<LaunchMsg, DecodeError> {
        let mut r = Reader { b, at: 0 };
        let m = match r.u8()? {
            tag::LAUNCH_START => LaunchMsg::Start { name: r.name()? },
            tag::LAUNCH_RESULT => LaunchMsg::Result { name: r.name()?, code: r.u32()? },
            _ => return Err(DecodeError("an unknown message")),
        };
        r.end()?;
        Ok(m)
    }
}

/// Whether `name` is a well-known bus name: dot-separated parts of ASCII
/// letters, digits, `_` and `-`, at least two, none empty or starting
/// with a digit; at most [`MAX_NAME`] bytes. (Unique names, `:<n>`, are
/// the broker's.)
pub fn valid_bus_name(name: &str) -> bool {
    name.len() <= MAX_NAME && valid_dotted(name, true)
}

/// Whether `name` is a unique name as the broker gives them: `:` and a
/// decimal number.
pub fn valid_unique_name(name: &str) -> bool {
    name.len() <= MAX_NAME && name.strip_prefix(':').is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

/// Whether `name` is a well-formed interface name (as a bus name, `-`
/// not allowed) or an error name.
pub fn valid_interface(name: &str) -> bool {
    name.len() <= MAX_NAME && valid_dotted(name, false)
}

fn valid_dotted(name: &str, dash: bool) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() >= 2 && parts.iter().all(|p| {
        !p.is_empty() && !p.as_bytes()[0].is_ascii_digit()
            && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || (dash && c == b'-'))
    })
}

/// Whether `member` is a well-formed member name: letters, digits and
/// `_`, not starting with a digit.
pub fn valid_member(member: &str) -> bool {
    !member.is_empty() && member.len() <= MAX_NAME && !member.as_bytes()[0].is_ascii_digit()
        && member.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Whether `path` is a well-formed object path: `/`, or `/`-separated
/// parts of letters, digits and `_`, none empty, no trailing `/`.
pub fn valid_path(path: &str) -> bool {
    path == "/" || (path.len() <= MAX_NAME && path.starts_with('/')
        && path[1..].split('/').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_and_junk_is_refused() {
        let args = Args { signature: vec![6], body: 7u32.to_le_bytes().to_vec() };
        assert!(args.well_formed());
        let policy = Policy { package: "org.example.app".into(), own: vec!["org.example.app.viewer".into()],
                              talk: vec!["org.warpine.Shell".into()], allow: vec!["org.example.*".into()],
                              grants: Grants { read: vec!["C:\\DOCS".into()], write: vec!["D:\\OUT".into(), "E:".into()] } };
        assert!(valid_unique_name(":12") && !valid_unique_name(":") && !valid_unique_name("12") && !valid_unique_name(":1a"));
        for m in [ClientMsg::Hello { version: 1, policy: None },
                  ClientMsg::Hello { version: 1, policy: Some(policy) },
                  ClientMsg::RequestName { serial: 2, name: "org.example.app".into() },
                  ClientMsg::Subscribe { serial: 3, sender: String::new(), interface: "org.warpine.Settings".into(), member: "Changed".into() },
                  ClientMsg::Call { serial: 4, destination: "org.example.app".into(), path: "/".into(),
                                    interface: "org.example.Calc".into(), member: "Twice".into(), args: args.clone() },
                  ClientMsg::Emit { path: "/a/b".into(), interface: "org.x.Y".into(), member: "Z".into(), args: Args::none() },
                  ClientMsg::EmitTo { destination: ":4".into(), path: "/a/b".into(), interface: "org.x.Y".into(), member: "Z".into(),
                                      args: args.clone() },
                  ClientMsg::Reply { call: 9, args: args.clone() },
                  ClientMsg::Error { call: 9, name: "org.x.Failed".into(), text: "why".into() },
                  ClientMsg::NewLink { serial: 11 },
                  ClientMsg::QueryCaller { serial: 12, call: 9 },
                  ClientMsg::NameHasOwner { serial: 13, name: "org.example.calc".into() },
                  ClientMsg::RegisterNamespace { serial: 13 }] {
            assert_eq!(ClientMsg::decode(&m.encode()), Ok(m));
        }
        let c = ServerMsg::Caller { serial: 12, package: "org.example.app".into(),
                                    grants: Grants { read: vec!["C:\\DOCS".into()], write: Vec::new() } };
        assert_eq!(ServerMsg::decode(&c.encode()), Ok(c));
        // A granted folder longer than an OS/2 path is refused.
        let long_grant = ServerMsg::Caller { serial: 1, package: String::new(),
                                             grants: Grants { read: vec!["C:\\".to_string() + &"x".repeat(MAX_GRANT_PATH)], write: Vec::new() } };
        assert!(ServerMsg::decode(&long_grant.encode()).is_err(), "a grant too long");
        let d = ServerMsg::Deliver(Delivery { kind: Kind::Signal, serial: 0, sender: ":3".into(), path: "/".into(),
                                              interface: "org.x.Y".into(), member: "Z".into(), error: String::new(),
                                              package: "org.example.app".into(), args });
        assert_eq!(ServerMsg::decode(&d.encode()), Ok(d.clone()));
        let mut long = d.encode();
        long.push(0);
        assert!(ServerMsg::decode(&long).is_err(), "left over");
        assert!(ClientMsg::decode(&[tag::REQUEST_NAME, 0, 0, 0, 0, 255, 255, 255, 255]).is_err(), "a field too long");
        assert!(ClientMsg::decode(&[200]).is_err());
        // The launcher's messages, and only on its pair: neither side of a
        // client's connection decodes them.
        for m in [LaunchMsg::Start { name: "org.example.calc".into() },
                  LaunchMsg::Result { name: "org.example.calc".into(), code: LAUNCH_NONE }] {
            assert_eq!(LaunchMsg::decode(&m.encode()), Ok(m.clone()));
            assert!(ClientMsg::decode(&m.encode()).is_err() && ServerMsg::decode(&m.encode()).is_err());
        }
        assert!(LaunchMsg::decode(&ClientMsg::NewLink { serial: 1 }.encode()).is_err());
        let w = ServerMsg::Welcome { version: 2, unique: ":1".into(), activates: true };
        assert_eq!(ServerMsg::decode(&w.encode()), Ok(w));
        let mut ctl = ClientMsg::RequestName { serial: 1, name: "a.b".into() }.encode();
        let n = ctl.len();
        ctl[n - 1] = b'\n';
        assert!(ClientMsg::decode(&ctl).is_err(), "a control character");
    }

    #[test]
    fn names_and_paths_follow_their_rules() {
        assert!(valid_bus_name("org.example.my-app") && !valid_bus_name("org") && !valid_bus_name(":1")
                && !valid_bus_name("org..x") && !valid_bus_name("org.1x"));
        assert!(valid_interface("org.warpine.Settings") && !valid_interface("org.my-app.X"));
        assert!(valid_member("Changed") && !valid_member("1x") && !valid_member("a.b") && !valid_member(""));
        assert!(valid_path("/") && valid_path("/org/warpine/Settings") && !valid_path("/a/") && !valid_path("a")
                && !valid_path("//a"));
    }
}
