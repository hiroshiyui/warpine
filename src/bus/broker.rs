// SPDX-License-Identifier: GPL-3.0-or-later

//! The bus broker's rules (ADR-0166), without sockets: who owns which
//! name, who hears which signal, where a call's reply goes, and what a
//! package's process may do. [`super::server`] feeds it the clients'
//! messages and sends what it returns.
//!
//! - **Names.** A client owns well-known names it asks for, while no other
//!   owns them; they go when it leaves. Every client also has a unique
//!   name, `:<n>`, never given twice in a broker's life.
//! - **Calls.** The broker gives each call an id of its own, delivers it
//!   with that id, and sends the callee's reply or error to the caller
//!   under the caller's serial. A callee that leaves with calls unanswered
//!   answers them with [`ERROR_NO_REPLY`]; a call unanswered for
//!   [`CALL_LIFETIME`] is forgotten (the caller gave up long before).
//! - **Policy** (decision 4): a program outside packages may own any free
//!   name and call anyone; a package's process owns only names under its
//!   ID, calls only what its `talk` lists and Warpine's safe services, and
//!   is called only by programs outside packages and the packages its
//!   `allow` names ([`Broker::may_own`], [`Broker::may_call`],
//!   [`Broker::may_hear`]), and emits no signal on Warpine's interfaces
//!   (`org.warpine.*`, [`Broker::may_emit`]).
//! - **Activation** (ADR-0167, decision 4): with a launcher, a call to a
//!   well-known name nobody owns, from a caller that may call it, is held
//!   (`DONE_STARTING` tells the caller), the launcher is asked to start
//!   its provider ([`Effects::start`]), and the call is delivered once a
//!   client owns the name, or answered "no such name" when the launcher
//!   says nothing provides it, refuses, or [`proto::ACTIVATION_HOLD`]
//!   passes.
//! - **Limits:** [`MAX_NAMES`] names, [`MAX_SUBSCRIPTIONS`] subscriptions
//!   and [`MAX_PENDING`] unanswered calls per client.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::proto::{self, Args, ClientMsg, Delivery, Kind, Policy, ServerMsg};

/// A client's number, the server's.
pub type ClientId = u64;

/// The most well-known names one client owns (ADR-0166: 64).
pub const MAX_NAMES: usize = 64;
/// The most subscriptions one client has.
pub const MAX_SUBSCRIPTIONS: usize = 256;
/// The most calls one client waits for at once.
pub const MAX_PENDING: usize = 64;
/// How long an unanswered call is remembered: past the longest its caller
/// may wait ([`proto::MAX_CALL_WAIT`]), so no reply a caller still waits
/// for is dropped. A client's unanswered calls stay bounded by
/// [`MAX_PENDING`].
pub const CALL_LIFETIME: Duration = proto::MAX_CALL_WAIT.saturating_add(Duration::from_secs(10));
/// The same for a call that waits for the user ([`proto::MAX_USER_WAIT`]):
/// one of a program outside packages (Warpine's own questions among
/// them), and a package's [`USER_CALL`]. A package's other calls keep
/// [`CALL_LIFETIME`], so calls nobody answers do not hold its
/// [`MAX_PENDING`] places a quarter of an hour (code review of ADR-0211's
/// group A).
pub const USER_CALL_LIFETIME: Duration = proto::MAX_USER_WAIT.saturating_add(Duration::from_secs(10));
/// The one call of a package's process that waits for the user: the
/// Workplace Shell's file dialog (ADR-0211 decision 3).
pub const USER_CALL: (&str, &str) = ("org.warpine.Shell", "ChooseFile");
/// The error a call gets when its callee leaves without answering.
pub const ERROR_NO_REPLY: &str = "org.warpine.Error.NoReply";
/// The names kept for Warpine's own services.
pub const WARPINE_NAMES: &str = "org.warpine";
/// Warpine's services every package may call and hear (decision 6).
pub const SAFE_FOR_PACKAGES: [&str; 3] = ["org.warpine.Settings", "org.warpine.Notifications", "org.warpine.Shell"];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Subscription {
    sender: String,
    interface: String,
    member: String,
}

#[derive(Debug)]
struct Client {
    unique: String,
    names: HashSet<String>,
    subscriptions: Vec<Subscription>,
    /// `None` until its `Hello`.
    hello: Option<Option<Policy>>,
    /// A link the broker made for another client's child (`adopt`): its
    /// policy is that client's, and its one `Hello` is answered without
    /// being read (ADR-0167 amendment).
    adopted: bool,
    /// The mount namespace of the process that connected (ADR-0169 step
    /// 2), when the server could read it; `None` for a link the broker
    /// made.
    namespace: Option<Namespace>,
}

/// A mount namespace, as `server::namespace_of_fd` tells it.
pub type Namespace = (u64, u64);

/// The most namespaces one client registers.
const MAX_NAMESPACES: usize = 16;

/// A call held while its destination's provider starts.
#[derive(Debug)]
struct Held {
    caller: ClientId,
    serial: u32,
    destination: String,
    path: String,
    interface: String,
    member: String,
    args: Args,
    since: Instant,
}

#[derive(Debug)]
struct Pending {
    caller: ClientId,
    caller_serial: u32,
    callee: ClientId,
    since: Instant,
    /// [`CALL_LIFETIME`] or [`USER_CALL_LIFETIME`].
    lifetime: Duration,
}

/// What a message did: messages to send, and clients to drop (a protocol
/// error, a wrong version).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub send: Vec<(ClientId, ServerMsg)>,
    pub drop: Vec<ClientId>,
    /// Names whose provider the launcher is to start.
    pub start: Vec<String>,
}

/// The broker's state.
#[derive(Debug, Default)]
pub struct Broker {
    clients: HashMap<ClientId, Client>,
    owners: HashMap<String, ClientId>,
    next_unique: u64,
    pending: HashMap<u32, Pending>,
    next_call: u32,
    /// Whether a launcher starts providers (ADR-0167 step 2).
    activates: bool,
    /// Whether it had one that is gone (ADR-0223).
    launcher_gone: bool,
    /// Calls held while their destination's provider starts.
    held: Vec<Held>,
    /// The names the launcher was asked to start and has not answered.
    starting: HashSet<String>,
    /// What the launcher was asked and has not answered: the name, and the
    /// package that asked (empty: a program outside packages).
    asked: Vec<(String, String)>,
    /// The broker's own mount namespace (ADR-0169 step 2): its peers'
    /// there are programs outside packages; `None` turns the check off
    /// (it could not be read, or unit tests).
    own_namespace: Option<Namespace>,
    /// Packages' namespaces, registered by their anchors: who registered
    /// each, with the policy its connections get.
    registered: HashMap<Namespace, (ClientId, Policy)>,
}

/// Whether `name` matches `pattern`: the same name, or `prefix.*` and a
/// name below `prefix`.
pub fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix(".*") {
        Some(prefix) => name.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('.')),
        None => pattern == name,
    }
}

/// Whether `name` is `id` or below it.
fn under(id: &str, name: &str) -> bool {
    name == id || matches(&format!("{id}.*"), name)
}

/// The starts the launcher is asked for at once: all, and one package's. It
/// reads every installed package for each, one after another, so that a
/// package calling names nobody provides held up everybody's.
const MAX_STARTS: usize = 32;
const MAX_PACKAGE_STARTS: usize = 4;

/// The most clients one package's processes are at once.
const MAX_PACKAGE_CLIENTS: usize = 256;
/// The most all packages' are: half of the bus's (`server::MAX_CLIENTS`).
const MAX_ALL_PACKAGES_CLIENTS: usize = 512;

impl Broker {
    pub fn new() -> Broker { Broker::default() }

    /// A broker whose launcher starts providers.
    pub fn with_launcher() -> Broker { Broker { activates: true, ..Broker::default() } }

    /// Whether the broker starts providers.
    pub fn activates(&self) -> bool { self.activates }

    /// Number clients and calls from `seed` on (ADR-0223): a call taken
    /// from an earlier broker, or a unique name it gave, names nothing here.
    pub fn number_from(&mut self, seed: u64) {
        self.next_unique = seed >> 32;
        self.next_call = seed as u32;
    }

    /// The launcher is gone: the calls held, and every later one to a name
    /// nobody owns, answer so (`DONE_NO_LAUNCHER`); none is held again.
    pub fn launcher_lost(&mut self) -> Effects {
        self.activates = false;
        self.launcher_gone = true;
        let mut fx = Effects::default();
        self.starting.clear();
        self.asked.clear();
        for h in std::mem::take(&mut self.held) {
            fx.send.push((h.caller, ServerMsg::Done { serial: h.serial, code: proto::DONE_NO_LAUNCHER }));
        }
        fx
    }

    /// The launcher answered the start of `name`'s provider: unless it
    /// started (or runs), the calls held for `name` answer "no such name"
    /// when nothing provides it, and else "not started";
    /// else they wait for it to own the name.
    pub fn launched(&mut self, name: &str, code: u32) -> Effects {
        let mut fx = Effects::default();
        // A provider ended: asked for again while calls wait for the name
        // (within the launcher's limits).
        if code == proto::LAUNCH_ENDED {
            if self.activates && self.held.iter().any(|h| h.destination == name) && self.starting.insert(name.to_string()) {
                fx.start.push(name.to_string());
                self.asked.push((name.to_string(), String::new()));
            }
            return fx;
        }
        if let Some(i) = self.asked.iter().position(|(n, _)| n == name) { self.asked.remove(i); }
        self.starting.remove(name);
        if code != proto::LAUNCH_STARTED {
            let code = if code == proto::LAUNCH_NONE { proto::DONE_NO_SUCH_NAME } else { proto::DONE_NOT_STARTED };
            self.release_held(|h| h.destination == name, code, &mut fx);
        }
        fx
    }

    /// Answer the held calls `which` picks with `code`.
    fn release_held(&mut self, which: impl Fn(&Held) -> bool, code: u32, fx: &mut Effects) {
        let (gone, kept): (Vec<Held>, Vec<Held>) = std::mem::take(&mut self.held).into_iter().partition(|h| which(h));
        self.held = kept;
        for h in gone {
            fx.send.push((h.caller, ServerMsg::Done { serial: h.serial, code }));
        }
    }

    /// Whether `caller` may call `dest` at all, whoever owns it: its side
    /// of [`Broker::may_call`].
    fn may_ask(&self, caller: ClientId, dest: &str) -> bool {
        match self.policy(caller) {
            None => true,
            Some(p) => !dest.starts_with(':')
                && (p.talk.iter().any(|t| matches(t, dest)) || SAFE_FOR_PACKAGES.iter().any(|s| under(s, dest))),
        }
    }

    /// Whether a call of `caller` has the provider of `dest` started, were
    /// it missing: one of Warpine's own only by its very name.
    fn may_start(&self, caller: ClientId, dest: &str) -> bool {
        self.policy(caller).is_none_or(|p| SAFE_FOR_PACKAGES.contains(&dest) || p.talk.iter().any(|t| matches(t, dest)))
    }

    /// Whether the launcher may be asked for one more name for `package`.
    fn start_has_room(&self, package: &str) -> bool {
        self.asked.len() < MAX_STARTS
            && (package.is_empty() || self.asked.iter().filter(|(_, p)| p == package).count() < MAX_PACKAGE_STARTS)
    }

    /// A client connected; it is heard once it says `Hello`.
    pub fn connect(&mut self, id: ClientId) {
        self.connect_from(id, None);
    }

    /// A client connected from a process in mount namespace `namespace`
    /// (ADR-0169 step 2): at its `Hello`, the broker's own namespace is a
    /// program outside packages, a registered one that package whatever
    /// its `Hello` says, and any other is dropped.
    pub fn connect_from(&mut self, id: ClientId, namespace: Option<Namespace>) {
        self.next_unique += 1;
        let unique = format!(":{}", self.next_unique);
        self.clients.insert(id, Client { unique, names: HashSet::new(), subscriptions: Vec::new(), hello: None, adopted: false,
                                         namespace });
    }

    /// The mount namespace client `id` showed with its `Hello` (a
    /// descriptor of it, ADR-0169 step 2), before the `Hello` is handled.
    pub fn set_namespace(&mut self, id: ClientId, namespace: Option<Namespace>) {
        if let Some(c) = self.clients.get_mut(&id) && c.hello.is_none() { c.namespace = namespace; }
    }

    /// Know the broker's own mount namespace, which turns on the peers'
    /// check.
    pub fn set_own_namespace(&mut self, namespace: Namespace) {
        self.own_namespace = Some(namespace);
    }

    /// Client `id`, a package's anchor, registers `namespace`, its child's:
    /// connections from it get its policy. No parentage is checked: the
    /// server reads the namespace from a descriptor the client sent, which
    /// it could open only for a process its Landlock domain reaches, and
    /// the broker's own namespace and one another client holds are refused. `Done`'s code: refused to a program outside packages, for
    /// the broker's own namespace or one another client holds, past
    /// [`MAX_NAMESPACES`].
    pub fn register(&mut self, id: ClientId, namespace: Namespace) -> u32 {
        let Some(policy) = self.policy(id).cloned() else { return proto::DONE_DENIED };
        if Some(namespace) == self.own_namespace { return proto::DONE_INVALID; }
        match self.registered.get(&namespace) {
            Some((owner, _)) if *owner == id => return proto::DONE_OK,
            Some(_) => return proto::DONE_INVALID,
            None => {}
        }
        if self.registered.values().filter(|(owner, _)| *owner == id).count() >= MAX_NAMESPACES { return proto::DONE_FULL; }
        self.registered.insert(namespace, (id, policy));
        proto::DONE_OK
    }

    /// The policy a client's `Hello` is taken with: `Ok(None)` outside
    /// packages; `Err(())` when it must be dropped (ADR-0169 step 2).
    fn hello_policy(&self, namespace: Option<Namespace>, said: Option<Policy>) -> Result<Option<Policy>, ()> {
        let Some(own) = self.own_namespace else { return Ok(said) };
        match namespace {
            Some(ns) if ns == own => Ok(said),
            Some(ns) => self.registered.get(&ns).map(|(_, p)| Some(p.clone())).ok_or(()),
            None => Err(()),
        }
    }

    /// Client `id` is a link the server made for a process client `from`
    /// starts (`NewLink`, ADR-0167 amendment): it has `from`'s policy, fixed
    /// now, whatever its own `Hello` will say. `Done`'s code: not when `from`
    /// has said no `Hello` yet, or packages have too many
    /// ([`MAX_PACKAGE_CLIENTS`], [`MAX_ALL_PACKAGES_CLIENTS`]).
    pub fn adopt(&mut self, id: ClientId, from: ClientId) -> u32 {
        let Some(policy) = self.clients.get(&from).and_then(|c| c.hello.clone()) else { return proto::DONE_INVALID };
        // Packages never take all of the session's.
        if let Some(p) = &policy {
            let of_packages = || self.clients.keys().filter_map(|c| self.policy(*c));
            if of_packages().count() >= MAX_ALL_PACKAGES_CLIENTS
                || of_packages().filter(|o| o.package == p.package).count() >= MAX_PACKAGE_CLIENTS { return proto::DONE_FULL; }
        }
        self.connect(id);
        let c = self.clients.get_mut(&id).expect("just connected");
        c.hello = Some(policy);
        c.adopted = true;
        proto::DONE_OK
    }

    /// Clients connected.
    pub fn client_count(&self) -> usize { self.clients.len() }

    /// Client `id`'s package ID; empty outside packages.
    /// Whether client `id` is a package's process.
    pub fn is_package(&self, id: ClientId) -> bool { self.policy(id).is_some() }

    fn package_of(&self, id: ClientId) -> String {
        self.policy(id).map(|p| p.package.clone()).unwrap_or_default()
    }

    fn policy(&self, id: ClientId) -> Option<&Policy> {
        self.clients.get(&id).and_then(|c| c.hello.as_ref()).and_then(|p| p.as_ref())
    }

    /// Whether client `id` may own `name`: no package owns a name outside
    /// its ID and its `own` list; nobody but a program outside packages
    /// owns `org.warpine.*` (Warpine's own services run as such programs).
    /// Whether client `id` may emit a signal on `interface`: Warpine's
    /// interfaces (`org.warpine.*`, such as `org.warpine.Settings`'s
    /// `ColorsChanged`) only from programs outside packages, so a package
    /// cannot speak for Warpine's services to those who hear them.
    pub fn may_emit(&self, id: ClientId, interface: &str) -> bool {
        self.policy(id).is_none() || !under(WARPINE_NAMES, interface)
    }

    pub fn may_own(&self, id: ClientId, name: &str) -> bool {
        match self.policy(id) {
            None => true,
            Some(p) => !under(WARPINE_NAMES, name)
                && (under(&p.package, name) || p.own.iter().any(|o| under(&p.package, o.trim_end_matches(".*")) && matches(o, name))),
        }
    }

    /// Whether client `caller` may call client `callee` at name `dest`:
    /// a package calls only names its `talk` lists and Warpine's safe
    /// services, never a unique name; a package is called only by
    /// programs outside packages and the packages its `allow` names.
    pub fn may_call(&self, caller: ClientId, callee: ClientId, dest: &str) -> bool {
        if let Some(p) = self.policy(caller) {
            let listed = p.talk.iter().any(|t| matches(t, dest)) || SAFE_FOR_PACKAGES.iter().any(|s| under(s, dest));
            if dest.starts_with(':') || !listed { return false; }
        }
        match (self.policy(callee), self.policy(caller)) {
            (Some(target), Some(from)) => from.package == target.package || target.allow.iter().any(|a| matches(a, &from.package)),
            _ => true,
        }
    }

    /// Whether `subscriber` hears a signal of `emitter`: as if it called
    /// one of the emitter's names (a package hears only those it may talk
    /// to, and a package's signals reach only the packages it allows).
    pub fn may_hear(&self, subscriber: ClientId, emitter: ClientId) -> bool {
        if subscriber == emitter { return true; }
        let Some(c) = self.clients.get(&emitter) else { return false };
        if self.policy(subscriber).is_none() {
            return true;
        }
        c.names.iter().any(|n| self.may_call(subscriber, emitter, n))
    }

    /// Client `id` sent `msg`.
    pub fn handle(&mut self, id: ClientId, msg: ClientMsg) -> Effects {
        let mut fx = Effects::default();
        let Some(client) = self.clients.get_mut(&id) else { return fx };
        let done = |serial: u32, code: u32| (id, ServerMsg::Done { serial, code });
        // Hello first, once.
        match (&client.hello, msg) {
            (None, ClientMsg::Hello { version, policy }) => {
                if version != proto::PROTOCOL_VERSION || policy.as_ref().is_some_and(|p| !proto::valid_bus_name(&p.package)) {
                    fx.drop.push(id);
                    return fx;
                }
                let namespace = client.namespace;
                let Ok(policy) = self.hello_policy(namespace, policy) else {
                    log::warn!("[bus] a client from a mount namespace nobody registered: dropped");
                    fx.drop.push(id);
                    return fx;
                };
                let client = self.clients.get_mut(&id).expect("connected");
                client.hello = Some(policy);
                fx.send.push((id, ServerMsg::Welcome { version: proto::PROTOCOL_VERSION, unique: client.unique.clone(),
                                                        activates: self.activates }));
            }
            // An adopted link's one Hello: welcomed, its policy kept.
            (Some(_), ClientMsg::Hello { version, .. }) if client.adopted && version == proto::PROTOCOL_VERSION => {
                client.adopted = false;
                fx.send.push((id, ServerMsg::Welcome { version: proto::PROTOCOL_VERSION, unique: client.unique.clone(),
                                                        activates: self.activates }));
            }
            (None, _) | (Some(_), ClientMsg::Hello { .. }) => fx.drop.push(id),
            // Links are made by the server, which takes NewLink first.
            (Some(_), ClientMsg::NewLink { serial }) | (Some(_), ClientMsg::RegisterNamespace { serial, .. }) =>
                fx.send.push(done(serial, proto::DONE_INVALID)),
            (Some(_), ClientMsg::RequestName { serial, name }) => {
                let mut owned = None;
                let code = if !proto::valid_bus_name(&name) { proto::DONE_INVALID }
                    else if !self.may_own(id, &name) { proto::DONE_DENIED }
                    else {
                        match self.owners.get(&name) {
                            Some(&o) if o == id => proto::DONE_OK,
                            Some(_) => proto::DONE_NAME_TAKEN,
                            None if self.clients[&id].names.len() >= MAX_NAMES => proto::DONE_FULL,
                            None => {
                                self.owners.insert(name.clone(), id);
                                self.clients.get_mut(&id).expect("checked").names.insert(name.clone());
                                owned = Some(name);
                                proto::DONE_OK
                            }
                        }
                    };
                fx.send.push(done(serial, code));
                // The calls held for it go to their new owner now.
                if let Some(name) = owned { self.deliver_held(&name, &mut fx); }
            }
            (Some(_), ClientMsg::ReleaseName { serial, name }) => {
                let code = if self.owners.get(&name) == Some(&id) {
                    self.owners.remove(&name);
                    self.clients.get_mut(&id).expect("checked").names.remove(&name);
                    proto::DONE_OK
                } else { proto::DONE_NOT_OWNER };
                fx.send.push(done(serial, code));
            }
            (Some(_), ClientMsg::Subscribe { serial, sender, interface, member }) => {
                let fine = (sender.is_empty() || sender.starts_with(':') || proto::valid_bus_name(&sender))
                    && proto::valid_interface(&interface) && (member.is_empty() || proto::valid_member(&member));
                let subs = &mut self.clients.get_mut(&id).expect("checked").subscriptions;
                let code = if !fine { proto::DONE_INVALID }
                    else if subs.len() >= MAX_SUBSCRIPTIONS { proto::DONE_FULL }
                    else { subs.push(Subscription { sender, interface, member }); proto::DONE_OK };
                fx.send.push(done(serial, code));
            }
            (Some(_), ClientMsg::Unsubscribe { serial, sender, interface, member }) => {
                let subs = &mut self.clients.get_mut(&id).expect("checked").subscriptions;
                let s = Subscription { sender, interface, member };
                let code = match subs.iter().position(|x| *x == s) {
                    Some(i) => { subs.remove(i); proto::DONE_OK }
                    None => proto::DONE_INVALID,
                };
                fx.send.push(done(serial, code));
            }
            (Some(_), ClientMsg::Call { serial, destination, path, interface, member, args }) => {
                let callee = if destination.starts_with(':') {
                    self.clients.iter().find(|(_, c)| c.unique == destination).map(|(&k, _)| k)
                } else { self.owners.get(&destination).copied() };
                let waiting = self.pending.values().filter(|p| p.caller == id).count()
                    + self.held.iter().filter(|h| h.caller == id).count();
                let code = if !proto::valid_path(&path) || !proto::valid_interface(&interface)
                    || !proto::valid_member(&member) || !args.well_formed() { Some(proto::DONE_INVALID) }
                    else {
                        match callee {
                            // Held while the launcher starts its provider.
                            None if self.activates && !destination.starts_with(':') && self.may_start(id, &destination) => {
                                let package = self.package_of(id);
                                let known = self.starting.contains(&destination);
                                if waiting >= MAX_PENDING || (!known && !self.start_has_room(&package)) { Some(proto::DONE_FULL) } else {
                                    if self.starting.insert(destination.clone()) {
                                        fx.start.push(destination.clone());
                                        self.asked.push((destination.clone(), package));
                                    }
                                    self.held.push(Held { caller: id, serial, destination: destination.clone(), path: path.clone(),
                                                          interface: interface.clone(), member: member.clone(), args: args.clone(),
                                                          since: Instant::now() });
                                    Some(proto::DONE_STARTING)
                                }
                            }
                            None if self.launcher_gone && self.may_ask(id, &destination) => Some(proto::DONE_NO_LAUNCHER),
                            None => Some(proto::DONE_NO_SUCH_NAME),
                            Some(c) if !self.may_call(id, c, &destination) => Some(proto::DONE_DENIED),
                            Some(_) if waiting >= MAX_PENDING => Some(proto::DONE_FULL),
                            Some(_) => None,
                        }
                    };
                match (code, callee) {
                    (Some(code), _) => fx.send.push(done(serial, code)),
                    (None, Some(callee)) => {
                        self.next_call = self.next_call.wrapping_add(1).max(1);
                        while self.pending.contains_key(&self.next_call) { self.next_call = self.next_call.wrapping_add(1).max(1); }
                        let call = self.next_call;
                        let lifetime = if self.policy(id).is_none() || (destination.as_str(), member.as_str()) == USER_CALL {
                            USER_CALL_LIFETIME
                        } else { CALL_LIFETIME };
                        self.pending.insert(call, Pending { caller: id, caller_serial: serial, callee, since: Instant::now(), lifetime });
                        let sender = self.clients[&id].unique.clone();
                        let package = self.package_of(id);
                        fx.send.push((callee, ServerMsg::Deliver(Delivery {
                            kind: Kind::Call, serial: call, sender, path, interface, member, error: String::new(), package, args,
                        })));
                    }
                    (None, None) => {}
                }
            }
            (Some(_), msg @ (ClientMsg::Emit { .. } | ClientMsg::EmitTo { .. })) => {
                // A directed signal (ADR-0171 addendum) reaches only the
                // client owning its destination; one nobody owns, nobody.
                let (only, path, interface, member, args) = match msg {
                    ClientMsg::EmitTo { destination, path, interface, member, args } => {
                        let to = if destination.starts_with(':') {
                            self.clients.iter().find(|(_, c)| c.unique == destination).map(|(&k, _)| k)
                        } else { self.owners.get(&destination).copied() };
                        let Some(to) = to else { return fx };
                        (Some(to), path, interface, member, args)
                    }
                    ClientMsg::Emit { path, interface, member, args } => (None, path, interface, member, args),
                    _ => return fx,
                };
                if !proto::valid_path(&path) || !proto::valid_interface(&interface) || !proto::valid_member(&member)
                    || !args.well_formed() || !self.may_emit(id, &interface) {
                    return fx;
                }
                let me = &self.clients[&id];
                let (unique, names, package) = (me.unique.clone(), me.names.clone(), self.package_of(id));
                let hears = |s: &Subscription| s.interface == interface
                    && (s.member.is_empty() || s.member == member)
                    && (s.sender.is_empty() || s.sender == unique || names.contains(&s.sender));
                let to: Vec<ClientId> = self.clients.iter()
                    .filter(|(k, c)| only.is_none_or(|o| o == **k) && c.hello.is_some() && c.subscriptions.iter().any(hears))
                    .map(|(&k, _)| k).collect();
                for k in to {
                    if self.may_hear(k, id) {
                        fx.send.push((k, ServerMsg::Deliver(Delivery {
                            kind: Kind::Signal, serial: 0, sender: unique.clone(), path: path.clone(),
                            interface: interface.clone(), member: member.clone(), error: String::new(), package: package.clone(),
                            args: args.clone(),
                        })));
                    }
                }
            }
            // ADR-0167 step 3: a service outside packages asks about the
            // caller of a call it was delivered and has not answered.
            (Some(_), ClientMsg::NameHasOwner { serial, name }) => {
                let code = if self.policy(id).is_some() { proto::DONE_DENIED }
                    else if self.owners.contains_key(&name) { proto::DONE_OK } else { proto::DONE_NO_SUCH_NAME };
                fx.send.push(done(serial, code));
            }
            (Some(_), ClientMsg::QueryCaller { serial, call }) => {
                let callee_of_call = self.pending.get(&call).filter(|p| p.callee == id).map(|p| p.caller);
                match callee_of_call {
                    _ if self.policy(id).is_some() => fx.send.push(done(serial, proto::DONE_DENIED)),
                    None => fx.send.push(done(serial, proto::DONE_INVALID)),
                    Some(caller) => {
                        let (package, grants) = self.policy(caller).map(|p| (p.package.clone(), p.grants.clone())).unwrap_or_default();
                        fx.send.push((id, ServerMsg::Caller { serial, package, grants }));
                    }
                }
            }
            (Some(_), ClientMsg::Reply { call, args }) => self.answer(id, call, Kind::Reply, String::new(), args, &mut fx),
            (Some(_), ClientMsg::Error { call, name, text }) => {
                let name = if proto::valid_interface(&name) { name } else { "org.warpine.Error.Failed".into() };
                let mut w = super::types::CdrWriter::default();
                w.string(text.as_bytes());
                let mut signature = Vec::new();
                super::types::encode_type(&super::types::Type::String(0), &mut signature);
                self.answer(id, call, Kind::Error, name, Args { signature, body: w.bytes }, &mut fx);
            }
        }
        fx
    }

    /// Deliver the calls held for `name`, which a client owns now: each as
    /// if just made (the callee's side of the policy checked now).
    fn deliver_held(&mut self, name: &str, fx: &mut Effects) {
        let (ready, kept): (Vec<Held>, Vec<Held>) = std::mem::take(&mut self.held).into_iter().partition(|h| h.destination == name);
        self.held = kept;
        for h in ready {
            let more = self.handle(h.caller, ClientMsg::Call { serial: h.serial, destination: h.destination, path: h.path,
                                                               interface: h.interface, member: h.member, args: h.args });
            fx.send.extend(more.send);
        }
    }

    /// Client `id` answers call `call`: to its caller, if `id` is its callee.
    fn answer(&mut self, id: ClientId, call: u32, kind: Kind, error: String, args: Args, fx: &mut Effects) {
        if kind == Kind::Reply && !args.well_formed() { return; }
        if !self.pending.get(&call).is_some_and(|p| p.callee == id) { return; }
        let p = self.pending.remove(&call).expect("found");
        let sender = self.clients[&id].unique.clone();
        fx.send.push((p.caller, ServerMsg::Deliver(Delivery {
            kind, serial: p.caller_serial, sender, path: String::new(), interface: String::new(),
            member: String::new(), error, package: String::new(), args,
        })));
    }

    /// Client `id` left: its names go, the calls waiting on it end with
    /// [`ERROR_NO_REPLY`], its own calls are forgotten.
    pub fn gone(&mut self, id: ClientId) -> Effects {
        let mut fx = Effects::default();
        let Some(c) = self.clients.remove(&id) else { return fx };
        self.held.retain(|h| h.caller != id);
        self.registered.retain(|_, (owner, _)| *owner != id);
        for n in c.names { self.owners.remove(&n); }
        let calls: Vec<u32> = self.pending.iter().filter(|(_, p)| p.callee == id || p.caller == id).map(|(&k, _)| k).collect();
        for call in calls {
            let p = self.pending.remove(&call).expect("listed");
            if p.callee == id && self.clients.contains_key(&p.caller) {
                fx.send.push((p.caller, ServerMsg::Deliver(Delivery {
                    kind: Kind::Error, serial: p.caller_serial, sender: c.unique.clone(), path: String::new(),
                    interface: String::new(), member: String::new(), error: ERROR_NO_REPLY.into(), package: String::new(),
                    args: Args::none(),
                })));
            }
        }
        fx
    }

    /// Forget calls unanswered for their lifetime; answer the calls
    /// held longer than [`proto::ACTIVATION_HOLD`] with "not started".
    pub fn expire(&mut self, now: Instant) -> Effects {
        self.pending.retain(|_, p| now.duration_since(p.since) < p.lifetime);
        let mut fx = Effects::default();
        self.release_held(|h| now.duration_since(h.since) >= proto::ACTIVATION_HOLD, proto::DONE_NOT_STARTED, &mut fx);
        // A start nobody waits for any more may be asked again.
        let held = &self.held;
        self.starting.retain(|n| held.iter().any(|h| &h.destination == n));
        fx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::types::{CdrWriter, Type, encode_type};

    fn long(v: u32) -> Args {
        let mut signature = Vec::new();
        encode_type(&Type::Long, &mut signature);
        let mut w = CdrWriter::default();
        w.u32(v);
        Args { signature, body: w.bytes }
    }

    fn hello(b: &mut Broker, id: ClientId, policy: Option<Policy>) -> String {
        b.connect(id);
        match b.handle(id, ClientMsg::Hello { version: proto::PROTOCOL_VERSION, policy }).send.as_slice() {
            [(_, ServerMsg::Welcome { unique, .. })] => unique.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn code(fx: &Effects) -> u32 {
        match fx.send.as_slice() { [(_, ServerMsg::Done { code, .. })] => *code, other => panic!("{other:?}") }
    }

    fn package(id: &str, talk: &[&str], allow: &[&str]) -> Option<Policy> {
        Some(Policy { package: id.into(), own: vec![], talk: talk.iter().map(|s| s.to_string()).collect(),
                      allow: allow.iter().map(|s| s.to_string()).collect(), grants: Default::default() })
    }

    fn call(dest: &str) -> ClientMsg {
        ClientMsg::Call { serial: 5, destination: dest.into(), path: "/".into(), interface: "org.example.Calc".into(),
                          member: "Twice".into(), args: long(21) }
    }

    #[test]
    fn a_call_reaches_its_callee_and_the_reply_its_caller() {
        let mut b = Broker::new();
        let caller = hello(&mut b, 1, None);
        hello(&mut b, 2, None);
        assert_eq!(code(&b.handle(2, ClientMsg::RequestName { serial: 1, name: "org.example.calc".into() })), proto::DONE_OK);
        assert_eq!(code(&b.handle(1, ClientMsg::RequestName { serial: 1, name: "org.example.calc".into() })), proto::DONE_NAME_TAKEN);
        let fx = b.handle(1, call("org.example.calc"));
        let [(2, ServerMsg::Deliver(d))] = fx.send.as_slice() else { panic!("{fx:?}") };
        assert_eq!((d.kind, d.sender.as_str(), d.args.clone()), (Kind::Call, caller.as_str(), long(21)));
        assert!(b.handle(1, ClientMsg::Reply { call: d.serial, args: long(1) }).send.is_empty(), "only the callee answers");
        let fx = b.handle(2, ClientMsg::Reply { call: d.serial, args: long(42) });
        let [(1, ServerMsg::Deliver(r))] = fx.send.as_slice() else { panic!("{fx:?}") };
        assert_eq!((r.kind, r.serial, r.args.clone()), (Kind::Reply, 5, long(42)));
        assert_eq!(code(&b.handle(1, call("org.example.none"))), proto::DONE_NO_SUCH_NAME);
        let mut bad = call("org.example.calc");
        if let ClientMsg::Call { args, .. } = &mut bad { args.body.push(0); }
        assert_eq!(code(&b.handle(1, bad)), proto::DONE_INVALID, "arguments not of their type");
        // The callee leaves: an unanswered call ends with an error, and its
        // name is free again.
        let fx = b.handle(1, call("org.example.calc"));
        assert_eq!(fx.send.len(), 1);
        let fx = b.gone(2);
        assert!(matches!(fx.send.as_slice(), [(1, ServerMsg::Deliver(Delivery { kind: Kind::Error, serial: 5, error, .. }))] if error == ERROR_NO_REPLY));
        assert_eq!(code(&b.handle(1, ClientMsg::RequestName { serial: 2, name: "org.example.calc".into() })), proto::DONE_OK);
    }

    #[test]
    fn signals_reach_their_subscribers() {
        let mut b = Broker::new();
        for id in 1..=3 { hello(&mut b, id, None); }
        b.handle(1, ClientMsg::RequestName { serial: 1, name: "org.example.src".into() });
        let sub = |member: &str, sender: &str| ClientMsg::Subscribe {
            serial: 1, sender: sender.into(), interface: "org.example.Events".into(), member: member.into() };
        assert_eq!(code(&b.handle(2, sub("", ""))), proto::DONE_OK);
        assert_eq!(code(&b.handle(3, sub("Other", "org.example.src"))), proto::DONE_OK);
        let emit = |member: &str| ClientMsg::Emit { path: "/".into(), interface: "org.example.Events".into(), member: member.into(), args: long(1) };
        let to = |fx: Effects| fx.send.iter().map(|(k, _)| *k).collect::<Vec<_>>();
        assert_eq!(to(b.handle(1, emit("Changed"))), vec![2]);
        let mut both = to(b.handle(1, emit("Other")));
        both.sort();
        assert_eq!(both, vec![2, 3]);
        assert_eq!(code(&b.handle(3, ClientMsg::Unsubscribe { serial: 1, sender: "org.example.src".into(),
                                                             interface: "org.example.Events".into(), member: "Other".into() })), proto::DONE_OK);
        assert_eq!(to(b.handle(1, emit("Other"))), vec![2]);
    }

    /// ADR-0171 addendum (round seven S2): a directed signal reaches only
    /// the client owning its destination, by unique or owned name, and
    /// only when it subscribes and may hear the sender; one to a name
    /// nobody owns reaches nobody.
    #[test]
    fn directed_signals_reach_only_their_destination() {
        let mut b = Broker::new();
        for id in 1..=3 { hello(&mut b, id, None); }
        b.handle(2, ClientMsg::RequestName { serial: 1, name: "org.example.two".into() });
        let sub = ClientMsg::Subscribe { serial: 1, sender: String::new(), interface: "org.example.Events".into(), member: String::new() };
        for id in 2..=3 { assert_eq!(code(&b.handle(id, sub.clone())), proto::DONE_OK); }
        let emit_to = |destination: &str| ClientMsg::EmitTo { destination: destination.into(), path: "/".into(),
                                                             interface: "org.example.Events".into(), member: "Chosen".into(), args: long(1) };
        let to = |fx: Effects| fx.send.iter().map(|(k, _)| *k).collect::<Vec<_>>();
        let unique2 = b.clients[&2].unique.clone();
        assert_eq!(to(b.handle(1, emit_to(&unique2))), vec![2], "by its unique name");
        assert_eq!(to(b.handle(1, emit_to("org.example.two"))), vec![2], "by a name it owns");
        assert!(to(b.handle(1, emit_to("org.example.nobody"))).is_empty(), "a name nobody owns");
        assert!(to(b.handle(1, emit_to(":99"))).is_empty(), "a unique name nobody has");
        // Not subscribed: not told, even as the destination.
        b.handle(2, ClientMsg::Unsubscribe { serial: 1, sender: String::new(), interface: "org.example.Events".into(), member: String::new() });
        assert!(to(b.handle(1, emit_to(&unique2))).is_empty(), "the destination does not subscribe");
        // It is delivered as a signal from the sender.
        let unique3 = b.clients[&3].unique.clone();
        match b.handle(1, emit_to(&unique3)).send.as_slice() {
            [(3, ServerMsg::Deliver(d))] => assert_eq!((d.kind, d.member.as_str(), d.sender.as_str()), (Kind::Signal, "Chosen", b.clients[&1].unique.as_str())),
            other => panic!("{other:?}"),
        }
    }

    /// ADR-0167 step 3: a service outside packages learns a call's
    /// caller's package and grants, only for a call it holds unanswered; a
    /// package serving others learns nothing more than the ID.
    #[test]
    fn a_service_asks_who_called_it() {
        let mut b = Broker::new();
        let mut pkg = package("org.example.app", &["org.warpine.Shell", "org.example.svc"], &[]).unwrap();
        pkg.grants = proto::Grants { read: vec!["C:\\DOCS".into()], write: vec!["C:\\OUT".into()] };
        hello(&mut b, 1, Some(pkg.clone()));
        hello(&mut b, 2, None);
        hello(&mut b, 3, package("org.example.svc", &[], &["org.example.app"]));
        hello(&mut b, 4, None);
        assert_eq!(code(&b.handle(2, ClientMsg::RequestName { serial: 1, name: "org.warpine.Shell".into() })), proto::DONE_OK);
        assert_eq!(code(&b.handle(3, ClientMsg::RequestName { serial: 1, name: "org.example.svc".into() })), proto::DONE_OK);
        let fx = b.handle(1, call("org.warpine.Shell"));
        let [(2, ServerMsg::Deliver(d))] = fx.send.as_slice() else { panic!("{fx:?}") };
        let fx = b.handle(2, ClientMsg::QueryCaller { serial: 7, call: d.serial });
        assert_eq!(fx.send, vec![(2, ServerMsg::Caller { serial: 7, package: "org.example.app".into(), grants: pkg.grants.clone() })]);
        assert_eq!(code(&b.handle(4, ClientMsg::QueryCaller { serial: 8, call: d.serial })), proto::DONE_INVALID, "not its call");
        assert_eq!(code(&b.handle(2, ClientMsg::QueryCaller { serial: 9, call: d.serial + 100 })), proto::DONE_INVALID, "no such call");
        b.handle(2, ClientMsg::Reply { call: d.serial, args: long(1) });
        assert_eq!(code(&b.handle(2, ClientMsg::QueryCaller { serial: 10, call: d.serial })), proto::DONE_INVALID, "answered");
        // A package serving another gets no grants.
        let fx = b.handle(1, call("org.example.svc"));
        let [(3, ServerMsg::Deliver(d))] = fx.send.as_slice() else { panic!("{fx:?}") };
        assert_eq!(d.package, "org.example.app");
        assert_eq!(code(&b.handle(3, ClientMsg::QueryCaller { serial: 11, call: d.serial })), proto::DONE_DENIED);
        // A caller outside packages: no package, no grants.
        let fx = b.handle(4, call("org.warpine.Shell"));
        let [(2, ServerMsg::Deliver(d))] = fx.send.as_slice() else { panic!("{fx:?}") };
        let fx = b.handle(2, ClientMsg::QueryCaller { serial: 12, call: d.serial });
        assert_eq!(fx.send, vec![(2, ServerMsg::Caller { serial: 12, package: String::new(), grants: proto::Grants::default() })]);
    }

    /// ADR-0169 step 2: with its own namespace known, the broker takes a
    /// peer of that namespace at its word, gives one of a registered
    /// namespace that package's policy whatever it says, and drops any
    /// other; only a package registers, never the broker's own namespace
    /// nor another's, and a registration ends with its anchor.
    #[test]
    fn peers_are_known_by_their_mount_namespace() {
        const OWN: Namespace = (1, 100);
        const PKG: Namespace = (1, 200);
        let welcomed = |fx: &Effects| matches!(fx.send.as_slice(), [(_, ServerMsg::Welcome { .. })]);
        let mut b = Broker::new();
        b.set_own_namespace(OWN);
        let say = |b: &mut Broker, id, ns, policy| { b.connect_from(id, ns); b.handle(id, ClientMsg::Hello { version: proto::PROTOCOL_VERSION, policy }) };
        assert!(welcomed(&say(&mut b, 1, Some(OWN), None)), "a program outside packages");
        assert!(welcomed(&say(&mut b, 2, Some(OWN), package("org.example.app", &[], &[]))), "a package's anchor");
        assert_eq!(say(&mut b, 3, Some(PKG), None).drop, vec![3], "a namespace nobody registered");
        assert_eq!(say(&mut b, 4, None, None).drop, vec![4], "a peer whose namespace could not be read");
        assert_eq!(b.register(1, PKG), proto::DONE_DENIED, "a program outside packages registers nothing");
        assert_eq!(b.register(2, OWN), proto::DONE_INVALID, "never the broker's own namespace");
        assert_eq!(b.register(2, PKG), proto::DONE_OK);
        assert!(welcomed(&say(&mut b, 5, Some(PKG), None)));
        assert_eq!(b.package_of(5), "org.example.app", "the package's, whatever its Hello said");
        assert!(welcomed(&say(&mut b, 6, Some(OWN), package("org.example.other", &[], &[]))));
        assert_eq!(b.register(6, PKG), proto::DONE_INVALID, "another's");
        b.gone(2);
        assert_eq!(say(&mut b, 7, Some(PKG), None).drop, vec![7], "the registration ended with its anchor");
    }

    #[test]
    fn a_package_keeps_to_its_policy() {
        let mut b = Broker::new();
        hello(&mut b, 1, package("org.example.viewer", &["org.example.editor"], &[]));
        hello(&mut b, 2, package("org.example.editor", &[], &["org.example.viewer"]));
        hello(&mut b, 3, package("org.other.app", &["org.example.editor"], &[]));
        hello(&mut b, 4, None);
        let own = |b: &mut Broker, id, name: &str| code(&b.handle(id, ClientMsg::RequestName { serial: 1, name: name.into() }));
        assert_eq!(own(&mut b, 1, "org.example.viewer.service"), proto::DONE_OK, "under its ID");
        assert_eq!(own(&mut b, 1, "org.example.editor2"), proto::DONE_DENIED, "another's");
        assert_eq!(own(&mut b, 1, "org.warpine.Shell"), proto::DONE_DENIED, "Warpine's");
        assert_eq!(own(&mut b, 2, "org.example.editor"), proto::DONE_OK);
        assert_eq!(own(&mut b, 4, "org.warpine.Shell"), proto::DONE_OK, "a program outside packages");
        // Both ends consent: viewer may call editor; other.app lists the
        // editor but is not allowed by it.
        assert_eq!(b.handle(1, call("org.example.editor")).send.len(), 1);
        assert_eq!(code(&b.handle(3, call("org.example.editor"))), proto::DONE_DENIED);
        // Without listing it, only the safe services; never a unique name.
        // The callee learns the caller's package from the broker (step 4).
        let fx = b.handle(3, call("org.warpine.Shell"));
        assert!(matches!(fx.send.as_slice(), [(4, ServerMsg::Deliver(Delivery { package, .. }))] if package == "org.other.app"),
                "a safe service, told the caller's package: {fx:?}");
        assert_eq!(code(&b.handle(2, call("org.example.viewer.service"))), proto::DONE_DENIED, "not in its talk");
        assert_eq!(code(&b.handle(1, call(":4"))), proto::DONE_DENIED, "a unique name");
        let fx = b.handle(4, call("org.example.viewer.service"));
        assert!(matches!(fx.send.as_slice(), [(1, ServerMsg::Deliver(Delivery { package, .. }))] if package.is_empty()),
                "an unconfined caller, no package: {fx:?}");
        // Signals: a package hears only those it may talk to.
        for id in [1, 3] {
            b.handle(id, ClientMsg::Subscribe { serial: 1, sender: String::new(), interface: "org.example.Ev".into(), member: String::new() });
        }
        let fx = b.handle(2, ClientMsg::Emit { path: "/".into(), interface: "org.example.Ev".into(), member: "X".into(), args: long(1) });
        assert_eq!(fx.send.iter().map(|(k, _)| *k).collect::<Vec<_>>(), vec![1], "the editor allows the viewer only");
        assert!(matches!(fx.send.as_slice(), [(_, ServerMsg::Deliver(Delivery { package, .. }))] if package == "org.example.editor"));
        // Warpine's interfaces: a package's signals on them reach nobody
        // (review finding 13b); a program outside packages' do.
        let settings = |member: &str| ClientMsg::Emit { path: "/".into(), interface: "org.warpine.Settings".into(),
                                                         member: member.into(), args: long(1) };
        b.handle(4, ClientMsg::Subscribe { serial: 1, sender: String::new(), interface: "org.warpine.Settings".into(), member: String::new() });
        b.handle(1, ClientMsg::Subscribe { serial: 1, sender: String::new(), interface: "org.warpine.Settings".into(), member: String::new() });
        assert!(b.handle(2, settings("ColorsChanged")).send.is_empty(), "a package speaking for Warpine");
        assert!(!b.may_emit(2, "org.warpine") && b.may_emit(2, "org.warpineX.Ev") && b.may_emit(4, "org.warpine.Settings"));
        assert_eq!(b.handle(4, settings("ColorsChanged")).send.len(), 2, "Warpine's own, to both");
    }

    #[test]
    fn hello_comes_first_and_limits_hold() {
        let mut b = Broker::new();
        b.connect(1);
        assert_eq!(b.handle(1, ClientMsg::RequestName { serial: 1, name: "a.b".into() }).drop, vec![1], "before Hello");
        b.connect(2);
        assert_eq!(b.handle(2, ClientMsg::Hello { version: 99, policy: None }).drop, vec![2], "another version");
        hello(&mut b, 3, None);
        assert_eq!(b.handle(3, ClientMsg::Hello { version: proto::PROTOCOL_VERSION, policy: None }).drop, vec![3], "twice");
        hello(&mut b, 4, None);
        for i in 0..MAX_NAMES {
            assert_eq!(code(&b.handle(4, ClientMsg::RequestName { serial: 1, name: format!("org.n{i}.x") })), proto::DONE_OK);
        }
        assert_eq!(code(&b.handle(4, ClientMsg::RequestName { serial: 1, name: "org.last.x".into() })), proto::DONE_FULL);
        hello(&mut b, 5, None);
        for _ in 0..MAX_PENDING { assert_eq!(b.handle(5, call("org.n0.x")).send.len(), 1); }
        assert_eq!(code(&b.handle(5, call("org.n0.x"))), proto::DONE_FULL);
        // A call is remembered for as long as its caller may wait.
        assert!(CALL_LIFETIME > proto::MAX_CALL_WAIT);
        b.expire(Instant::now() + proto::MAX_CALL_WAIT);
        assert_eq!(code(&b.handle(5, call("org.n0.x"))), proto::DONE_FULL, "still remembered at the caller's longest wait");
        // A program outside packages may wait for the user.
        b.expire(Instant::now() + proto::MAX_USER_WAIT);
        assert_eq!(code(&b.handle(5, call("org.n0.x"))), proto::DONE_FULL, "still remembered while the user may answer");
        b.expire(Instant::now() + USER_CALL_LIFETIME);
        assert_eq!(b.handle(5, call("org.n0.x")).send.len(), 1, "forgotten calls make room");
        // A package's calls are forgotten at the short lifetime, but its
        // file dialog's.
        hello(&mut b, 6, package("org.example.app", &["org.n0.x"], &[]));
        hello(&mut b, 7, None);
        assert_eq!(code(&b.handle(7, ClientMsg::RequestName { serial: 1, name: USER_CALL.0.into() })), proto::DONE_OK);
        let choose = ClientMsg::Call { serial: 6, destination: USER_CALL.0.into(), path: "/".into(),
                                       interface: "org.warpine.Shell".into(), member: USER_CALL.1.into(), args: long(1) };
        assert_eq!(b.handle(6, choose).send.len(), 1);
        for _ in 1..MAX_PENDING { assert_eq!(b.handle(6, call("org.n0.x")).send.len(), 1); }
        assert_eq!(code(&b.handle(6, call("org.n0.x"))), proto::DONE_FULL);
        b.expire(Instant::now() + CALL_LIFETIME);
        for _ in 1..MAX_PENDING { assert_eq!(b.handle(6, call("org.n0.x")).send.len(), 1, "a package's unanswered calls make room"); }
        assert_eq!(code(&b.handle(6, call("org.n0.x"))), proto::DONE_FULL, "its file dialog's call is still held");
    }

    #[test]
    fn patterns_match_names_below_them() {
        assert!(matches("org.example.*", "org.example.a") && matches("org.example.*", "org.example.a.b"));
        assert!(!matches("org.example.*", "org.example") && !matches("org.example.*", "org.exampleX.a"));
        assert!(matches("org.x", "org.x") && !matches("org.x", "org.x.y"));
    }

    /// With a launcher, a call to a name nobody owns is held and its
    /// provider asked for once; it reaches the provider when that owns
    /// the name. One nothing provides, and a package's call outside its
    /// `talk`, answer "no such name"; a refused start and a call held too
    /// long "not started".
    #[test]
    fn a_call_waits_for_its_provider_to_start() {
        let mut b = Broker::with_launcher();
        b.connect(1);
        let fx = b.handle(1, ClientMsg::Hello { version: proto::PROTOCOL_VERSION, policy: None });
        assert!(matches!(fx.send.as_slice(), [(1, ServerMsg::Welcome { activates: true, .. })]), "{fx:?}");
        let fx = b.handle(1, call("org.example.calc"));
        assert_eq!((code(&fx), fx.start.clone()), (proto::DONE_STARTING, vec!["org.example.calc".to_string()]));
        let fx = b.handle(1, ClientMsg::Call { serial: 6, destination: "org.example.calc".into(), path: "/".into(),
                                               interface: "org.example.Calc".into(), member: "Twice".into(), args: long(1) });
        assert!(fx.start.is_empty(), "asked for once");
        assert!(b.launched("org.example.calc", proto::LAUNCH_STARTED).send.is_empty(), "still held");
        // The provider ended before it owned the name: asked for again.
        let fx = b.launched("org.example.calc", proto::LAUNCH_ENDED);
        assert_eq!((fx.send.len(), fx.start.clone()), (0, vec!["org.example.calc".to_string()]));
        assert!(b.launched("org.example.calc", proto::LAUNCH_STARTED).send.is_empty());
        hello(&mut b, 2, None);
        let fx = b.handle(2, ClientMsg::RequestName { serial: 1, name: "org.example.calc".into() });
        let delivered: Vec<u32> = fx.send.iter().filter_map(|(to, m)| match m {
            ServerMsg::Deliver(d) if *to == 2 && d.kind == Kind::Call => Some(d.serial), _ => None }).collect();
        assert_eq!(delivered.len(), 2, "both held calls reach the new owner: {fx:?}");
        // Nothing provides it.
        let fx = b.handle(1, call("org.example.none"));
        assert_eq!(code(&fx), proto::DONE_STARTING);
        assert_eq!(code(&b.launched("org.example.none", proto::LAUNCH_NONE)), proto::DONE_NO_SUCH_NAME);
        // A package may not ask for a name outside its talk.
        hello(&mut b, 3, package("org.example.pkg", &["org.example.calc2"], &[]));
        let fx = b.handle(3, call("org.example.other"));
        assert_eq!((code(&fx), fx.start.len()), (proto::DONE_NO_SUCH_NAME, 0));
        let fx = b.handle(3, call("org.example.calc2"));
        assert_eq!((code(&fx), fx.start.len()), (proto::DONE_STARTING, 1), "a package's call starts a provider");
        assert_eq!(code(&b.expire(Instant::now() + proto::ACTIVATION_HOLD)), proto::DONE_NOT_STARTED, "held too long");
        // Something provides it, but it did not start: not the same as
        // nothing, which lets a package run unasked (ADR-0226 item 5).
        for why in [proto::LAUNCH_LIMIT, proto::LAUNCH_FAILED] {
            assert_eq!(code(&b.handle(1, call("org.example.calc2"))), proto::DONE_STARTING);
            assert_eq!(code(&b.launched("org.example.calc2", why)), proto::DONE_NOT_STARTED);
        }
        // Asked whether it is owned, nothing starts.
        let has = |b: &mut Broker, id, name: &str| { let fx = b.handle(id, ClientMsg::NameHasOwner { serial: 5, name: name.into() }); (code(&fx), fx.start.len()) };
        assert_eq!([has(&mut b, 1, "org.example.calc"), has(&mut b, 1, "org.example.calc2"), has(&mut b, 3, "org.example.calc")],
                   [(proto::DONE_OK, 0), (proto::DONE_NO_SUCH_NAME, 0), (proto::DONE_DENIED, 0)]);
        // The launcher gone: nothing is held any more.
        assert_eq!(code(&b.handle(1, call("org.example.x"))), proto::DONE_STARTING);
        assert_eq!(code(&b.launcher_lost()), proto::DONE_NO_LAUNCHER);
        assert_eq!(code(&b.handle(1, call("org.example.x"))), proto::DONE_NO_LAUNCHER);
        assert_eq!(code(&b.handle(3, call("org.example.other"))), proto::DONE_NO_SUCH_NAME, "not said of what it may not ask for");
    }

    /// The launcher looks for one name after another: a package keeps it
    /// busy with a few at most, and with none below Warpine's own names.
    #[test]
    fn a_package_has_only_so_many_starts_under_way() {
        let mut b = Broker::with_launcher();
        hello(&mut b, 1, None);
        hello(&mut b, 2, package("org.example.pkg", &["org.example.s.*"], &[]));
        assert_eq!(code(&b.handle(2, call("org.warpine.Settings.x1"))), proto::DONE_NO_SUCH_NAME);
        assert_eq!(code(&b.handle(2, call("org.warpine.Settings"))), proto::DONE_STARTING);
        for i in 1..MAX_PACKAGE_STARTS { assert_eq!(code(&b.handle(2, call(&format!("org.example.s.n{i}")))), proto::DONE_STARTING); }
        assert_eq!(code(&b.handle(2, call("org.example.s.more"))), proto::DONE_FULL);
        // Gone and back, its starts are still under way.
        b.gone(2);
        b.expire(Instant::now());
        hello(&mut b, 3, package("org.example.pkg", &["org.example.s.*"], &[]));
        assert_eq!(code(&b.handle(3, call("org.example.s.more"))), proto::DONE_FULL);
        assert_eq!(code(&b.handle(1, call("org.example.other"))), proto::DONE_STARTING, "others have theirs");
        b.launched("org.example.s.n1", proto::LAUNCH_NONE);
        assert_eq!(code(&b.handle(3, call("org.example.s.more"))), proto::DONE_STARTING, "one was answered");
    }

    /// Code review of round 64: a package's processes take a part of the
    /// bus's clients, never all.
    #[test]
    fn a_package_has_only_so_many_clients() {
        let mut b = Broker::new();
        hello(&mut b, 1, package("org.example.pkg", &[], &[]));
        hello(&mut b, 2, None);
        let taken = (10..).take_while(|&id| b.adopt(id, 1) == proto::DONE_OK).count();
        assert_eq!(taken + 1, MAX_PACKAGE_CLIENTS);
        assert!((5000..).take(2 * MAX_PACKAGE_CLIENTS).all(|id| b.adopt(id, 2) == proto::DONE_OK), "programs outside packages");
        b.gone(10);
        assert_eq!(b.adopt(4000, 1), proto::DONE_OK, "one ended");
        // Two more packages: together they have half of the bus's.
        hello(&mut b, 3, package("org.example.b", &[], &[]));
        hello(&mut b, 4, package("org.example.c", &[], &[]));
        let more = [(3, 6000), (4, 7000)].map(|(from, first)| (first..).take_while(|&id| b.adopt(id, from) == proto::DONE_OK).count());
        assert_eq!((MAX_PACKAGE_CLIENTS + 2 + more[0] + more[1], b.adopt(9000, 4)), (MAX_ALL_PACKAGES_CLIENTS, proto::DONE_FULL));
    }

    /// A broker's calls and clients are numbered from its seed (ADR-0223):
    /// the answer to a call an earlier broker delivered reaches nobody.
    #[test]
    fn an_earlier_brokers_call_is_not_answered() {
        // One caller's call to a service, by a broker numbered from `seed`:
        // the broker, and the call's number as the service sees it.
        let called = |seed: u64| {
            let mut b = Broker::new();
            b.number_from(seed);
            hello(&mut b, 1, None);
            hello(&mut b, 2, None);
            assert_eq!(code(&b.handle(2, ClientMsg::RequestName { serial: 1, name: "org.example.calc".into() })), proto::DONE_OK);
            let fx = b.handle(1, call("org.example.calc"));
            let number = fx.send.iter().find_map(|(to, m)| match m {
                ServerMsg::Deliver(d) if *to == 2 => Some(d.serial), _ => None }).expect("delivered");
            (b, number)
        };
        let (_, old) = called(0x1111_2222_3333_4444);
        let (mut b, new) = called(0x5555_6666_7777_8888);
        assert_ne!(old, new);
        let fx = b.handle(2, ClientMsg::Reply { call: old, args: long(1) });
        assert!(!fx.send.iter().any(|(to, _)| *to == 1), "the caller is not given it: {fx:?}");
        let fx = b.handle(2, ClientMsg::Reply { call: new, args: long(1) });
        assert!(fx.send.iter().any(|(to, _)| *to == 1), "but its own answer: {fx:?}");
        assert_eq!(b.clients[&1].unique, format!(":{}", 0x5555_6666u64 + 1));
    }

}
