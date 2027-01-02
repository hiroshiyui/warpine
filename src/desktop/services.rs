// SPDX-License-Identifier: GPL-3.0-or-later

//! The session's shell services, kept by the desktop server (ADR-0056):
//! the switch list (the window list's entries) and the system atom table.
//! Pure bookkeeping, without sockets, so the rules can be tested on their
//! own.
//!
//! - **Switch list.** Every program of the session adds, changes and
//!   removes its own entries and sees everyone's. An entry belongs to the
//!   program that added it: only that program may change or remove it, and
//!   its entries go when it leaves. A `FCF_TASKLIST` frame's entry (`auto`)
//!   also goes with the frame. At most [`MAX_SWITCHES`] entries in all and
//!   [`MAX_SWITCHES_PER_CLIENT`] per program (`PMERR_NO_SPACE`), so one
//!   program cannot fill the session's list.
//! - **System atom table.** One table for the session; names are text,
//!   compared without regard to ASCII case (`pm_atom::AtomTable`). Atoms
//!   stay when the program that added them leaves, as in PM, where the
//!   system atom table lives as long as the system.
//!
//! - **Drag string handles** (`HSTR`, ADR-0057): one table for the
//!   session, so a drop target reads the source's names. Reference
//!   counted, a string added again gets its handle back; handles stay when
//!   the program that added them leaves, as system atoms do.
//!
//! - **Confined programs** (a package's processes, code review
//!   2026-12-08): the atoms and string handles they add are counted per
//!   package (its mount namespace; a confined client without one, per
//!   client), at most [`MAX_CONFINED_ATOMS`] atoms and
//!   [`MAX_CONFINED_STRINGS`] string handles each, so a package cannot
//!   fill the session's tables. They delete only what they added, and
//!   what they hold goes when the package's last client leaves.
//!
//! Warpine's choices (unverified against OS/2): only an entry's own program
//! may change or remove it (`PMERR_INVALID_SWITCH_HANDLE` for another);
//! the limits above; string handles outliving their program; a package's
//! names going with it.

use std::collections::{BTreeMap, HashMap};

use super::model::ClientId;
use super::state::{Held, HeldBy, Tables};
use super::proto::{SwitchEntry, WinCall, WinReply, MAX_SWITCHES};
use crate::loader::pm_atom::{AtomName, AtomTable, MAX_INTEGER_ATOM, PMERR_INVALID_ATOM};
use crate::loader::pm_drag::StrHandles;
use crate::loader::constants::{PMERR_HEAP_OUT_OF_MEMORY, PMERR_INSUFFICIENT_MEMORY};
use crate::loader::pm_switch::{PMERR_INVALID_SWITCH_HANDLE, PMERR_INVALID_WINDOW, PMERR_NO_HANDLE, PMERR_NO_SPACE};

/// Most switch-list entries one program may have.
pub const MAX_SWITCHES_PER_CLIENT: usize = 64;
/// Most system atoms one package may hold (of the table's 16384).
pub const MAX_CONFINED_ATOMS: usize = 1024;
/// Most drag string handles one package may hold (of the table's 65536).
pub const MAX_CONFINED_STRINGS: usize = 8192;
/// The most bytes of names a package may hold: one alone must not make the
/// session's record (ADR-0224) too long to be kept.
const MAX_CONFINED_NAME_BYTES: usize = 1024 * 1024;

/// A mount namespace: its device and inode (as the bus knows it).
pub type Namespace = crate::bus::broker::Namespace;

/// Whom a confined client's session-wide names are counted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Holder {
    /// A package's processes, by their mount namespace.
    Package(Namespace),
    /// Every confined client whose namespace is not known, together: one
    /// that left it out would have bounds of its own at each connection.
    Unnamed,
}

/// A session-wide name: a system atom, or a drag string handle (`true`).
type NameKey = (bool, u32);
/// The first switch handle handed out.
const FIRST_SWITCH_HANDLE: u32 = 0x0001_0001;

/// A switch-list entry and the program it belongs to.
#[derive(Debug, Clone)]
struct Owned {
    owner: ClientId,
    /// A `FCF_TASKLIST` frame's entry, removed with the frame.
    auto: bool,
    entry: SwitchEntry,
}

/// The session's switch list and system atom table.
#[derive(Debug)]
pub struct Services {
    switches: BTreeMap<u32, Owned>,
    next: u32,
    atoms: AtomTable,
    strings: StrHandles,
    /// The confined clients, with whom their names are counted for.
    confined: HashMap<ClientId, Holder>,
    /// What each holder added and has not deleted: how often each name,
    /// and the name's text, to tell the handle still names it.
    held: HashMap<Holder, HashMap<NameKey, (u32, Vec<u8>)>>,
    /// Changes to the switch list so far ([`Services::switch_generation`]).
    switch_gen: u64,
}

/// Whether `call` may change the tables, and so what a program holds.
pub fn changes_tables(call: &WinCall) -> bool {
    matches!(call, WinCall::SwitchAdd { .. } | WinCall::SwitchChange { .. } | WinCall::SwitchRemove { .. }
        | WinCall::SwitchForget { .. } | WinCall::SwitchRetitle { .. } | WinCall::AtomAdd { .. }
        | WinCall::AtomDelete { .. } | WinCall::StrAdd { .. } | WinCall::StrDelete { .. }
        | WinCall::StrGive { .. })
}

impl Default for Services {
    fn default() -> Self {
        Services { switches: BTreeMap::new(), next: FIRST_SWITCH_HANDLE, atoms: AtomTable::default(),
                   strings: StrHandles::default(), confined: HashMap::new(), held: HashMap::new(), switch_gen: 0 }
    }
}

impl Services {
    pub fn new() -> Services {
        Services::default()
    }

    /// The tables, for the server's record (ADR-0224).
    pub fn tables(&self) -> Tables {
        let (next_string, strings) = self.strings.all();
        let mut held: Vec<Held> = self.held.iter().flat_map(|(holder, names)| {
            let by = match *holder { Holder::Package(ns) => HeldBy::Package(ns), Holder::Unnamed => HeldBy::Unnamed };
            // A name gone, or another's by now, is held by nobody.
            names.iter().filter(|((string, h), (_, text))| {
                let now = if *string { self.strings.get(*h).map(<[u8]>::to_vec) } else { self.atoms.name(*h).ok() };
                now.as_ref() == Some(text)
            }).map(move |(&(string, handle), &(count, _))| Held { by, string, handle, count })
        }).collect();
        held.sort_unstable_by_key(|h| (h.string, h.handle));
        Tables { next_switch: self.next, switches: self.switches.values().map(|o| (o.owner, o.auto, o.entry.clone())).collect(),
                 atoms: self.atoms.all(), next_string, strings, held }
    }

    /// The tables a record told of, with the package's processes among its
    /// clients (`confined`).
    pub fn restored(t: &Tables, confined: impl Iterator<Item = (ClientId, Option<Namespace>)>) -> Services {
        let mut s = Services { next: t.next_switch, atoms: AtomTable::restored(&t.atoms),
                               strings: StrHandles::restored(t.next_string, &t.strings), ..Services::default() };
        s.switches = t.switches.iter().map(|(owner, auto, e)| (e.handle, Owned { owner: *owner, auto: *auto, entry: e.clone() })).collect();
        for (c, ns) in confined { s.confine(c, ns); }
        for h in &t.held {
            let text = if h.string { s.strings.get(h.handle).map(<[u8]>::to_vec) } else { s.atoms.name(h.handle).ok() };
            let holder = match h.by { HeldBy::Package(ns) => Holder::Package(ns), HeldBy::Unnamed => Holder::Unnamed };
            s.held.entry(holder).or_default().insert((h.string, h.handle), (h.count, text.unwrap_or_default()));
        }
        s
    }

    /// Client `c` is confined from now on, a process of the package of
    /// mount namespace `namespace` when it is known.
    pub fn confine(&mut self, c: ClientId, namespace: Option<Namespace>) {
        self.confined.entry(c).or_insert(namespace.map_or(Holder::Unnamed, Holder::Package));
    }

    /// Answer client `caller`'s `call` on the session's services; `Failed`
    /// for a call that is not about them.
    pub fn answer(&mut self, caller: ClientId, call: &WinCall) -> WinReply {
        match self.confined.get(&caller).copied() {
            Some(holder) => self.answer_confined(holder, caller, call),
            None => self.answer_open(caller, call),
        }
    }

    /// A confined client's call: the names it adds are counted for its
    /// holder, within the bounds; it deletes only names it holds.
    fn answer_confined(&mut self, holder: Holder, caller: ClientId, call: &WinCall) -> WinReply {
        let (kind, limit) = match call {
            WinCall::AtomAdd { .. } => (false, MAX_CONFINED_ATOMS),
            WinCall::StrAdd { .. } => (true, MAX_CONFINED_STRINGS),
            // Integer atoms are no table's, and anyone's to delete (code
            // review of c390ac8f).
            WinCall::AtomDelete { atom } if *atom <= MAX_INTEGER_ATOM => return self.answer_open(caller, call),
            WinCall::AtomDelete { atom } => {
                if !self.release(holder, (false, *atom)) { return WinReply::Error(PMERR_INVALID_ATOM); }
                return self.answer_open(caller, call);
            }
            WinCall::StrDelete { handle } => {
                if !self.release(holder, (true, *handle)) { return WinReply::Value(0); }
                return self.answer_open(caller, call);
            }
            // It drops nothing on another program's windows.
            WinCall::StrGive { .. } => return WinReply::Failed,
            _ => return self.answer_open(caller, call),
        };
        let reply = self.answer_open(caller, call);
        // Integer atoms are no table's.
        let WinReply::Value(h) = reply else { return reply };
        if !kind && h <= MAX_INTEGER_ATOM { return reply; }
        let names = self.held.entry(holder).or_default();
        let text = if kind { self.strings.get(h).map(<[u8]>::to_vec) } else { self.atoms.name(h).ok() }.unwrap_or_default();
        if !has_room(names, (kind, h), text.len(), limit) {
            // Over its bound: the use just added is taken back.
            if kind { self.strings.delete(h); } else { let _ = self.atoms.delete(h); }
            return if kind { WinReply::Error(PMERR_INSUFFICIENT_MEMORY) } else { WinReply::Error(PMERR_HEAP_OUT_OF_MEMORY) };
        }
        names.entry((kind, h)).or_insert((0, text)).0 += 1;
        reply
    }

    /// Strings `handles` of a drop become window `target`'s program's: a
    /// package holds them as if it had added them (any other program may
    /// delete every string anyway); `back`: no longer. What is past a
    /// package's bounds goes at once, for it could never be let go.
    fn give_strings(&mut self, target: u32, handles: &[u32], back: bool) {
        let client = crate::loader::pm_types::handle_slot(target);
        let Some(holder) = client.and_then(|c| self.confined.get(&c)).copied() else { return };
        for &h in handles {
            if back { self.release(holder, (true, h)); continue; }
            let Some(text) = self.strings.get(h).map(<[u8]>::to_vec) else { continue };
            let names = self.held.entry(holder).or_default();
            if has_room(names, (true, h), text.len(), MAX_CONFINED_STRINGS) {
                names.entry((true, h)).or_insert((0, text)).0 += 1;
            } else {
                self.strings.delete(h);
            }
        }
    }

    /// One use of `name` that `holder` added, given back: false when it
    /// holds none.
    fn release(&mut self, holder: Holder, name: NameKey) -> bool {
        let Some(names) = self.held.get_mut(&holder) else { return false };
        match names.get_mut(&name) {
            Some((n, _)) if *n > 1 => *n -= 1,
            Some(_) => { names.remove(&name); }
            None => return false,
        }
        true
    }

    /// How many times the switch list changed (ADR-0192): the server tells
    /// the clients when it moves.
    pub fn switch_generation(&self) -> u64 { self.switch_gen }

    fn answer_open(&mut self, caller: ClientId, call: &WinCall) -> WinReply {
        let value = |r: Result<u32, u32>| r.map_or_else(WinReply::Error, WinReply::Value);
        match call {
            // An entry names one of the caller's own windows, or none (code
            // review 2026-12-06: an entry under another program's window
            // stood in for that program's own in `WinQuerySwitchHandle`).
            WinCall::SwitchAdd { entry, .. } if !names_own_window(caller, entry) => WinReply::Error(PMERR_INVALID_WINDOW),
            WinCall::SwitchAdd { entry, auto } => {
                let r = self.add(caller, entry.clone(), *auto);
                if r.is_ok() { self.switch_gen += 1; }
                value(r)
            }
            WinCall::SwitchChange { entry } => {
                let r = self.owned_mut(caller, entry.handle).and_then(|o| {
                    if !names_own_window(caller, entry) { return Err(PMERR_INVALID_WINDOW); }
                    o.entry = SwitchEntry { handle: entry.handle, ..entry.clone() };
                    Ok(0)
                });
                if r.is_ok() { self.switch_gen += 1; }
                value(r)
            }
            WinCall::SwitchRemove { handle } => value(self.owned_mut(caller, *handle).map(|_| 0).inspect(|_| {
                self.switches.remove(handle);
                self.switch_gen += 1;
            })),
            WinCall::SwitchQuery { handle } => match self.switches.get(handle) {
                Some(o) => WinReply::Switches(vec![o.entry.clone()]),
                None => WinReply::Error(PMERR_INVALID_SWITCH_HANDLE),
            },
            WinCall::SwitchList => WinReply::Switches(self.switches.values().map(|o| o.entry.clone()).collect()),
            WinCall::SwitchHandle { hwnds, pid } => value(self.handle_for(hwnds, *pid).ok_or(PMERR_NO_HANDLE)),
            WinCall::SwitchForget { hwnds } => {
                let before = self.switches.len();
                self.switches.retain(|_, o| !(o.owner == caller && o.auto && hwnds.contains(&o.entry.hwnd)));
                if self.switches.len() != before { self.switch_gen += 1; }
                WinReply::Value(1)
            }
            // Only the caller's own FCF_TASKLIST entry of that frame
            // (protocol 25).
            WinCall::SwitchRetitle { hwnd, title } => {
                let mut changed = false;
                for o in self.switches.values_mut().filter(|o| o.owner == caller && o.auto && o.entry.hwnd == *hwnd) {
                    if o.entry.title != *title { o.entry.title = title.clone(); changed = true; }
                }
                if changed { self.switch_gen += 1; }
                WinReply::Value(1)
            }
            WinCall::AtomAdd { name } => value(self.atoms.add(&AtomName::from_bytes(name.as_bytes()))),
            WinCall::AtomFind { name } => value(self.atoms.find(&AtomName::from_bytes(name.as_bytes()))),
            WinCall::AtomDelete { atom } => value(self.atoms.delete(*atom).map(|()| 0)),
            WinCall::AtomUsage { atom } => value(self.atoms.usage(*atom)),
            WinCall::AtomName { atom } => match self.atoms.name(*atom) {
                Ok(n) => WinReply::Text(String::from_utf8_lossy(&n).into_owned()),
                Err(code) => WinReply::Error(code),
            },
            WinCall::StrAdd { text } => value(self.strings.add(text.as_bytes()).ok_or(PMERR_INSUFFICIENT_MEMORY)),
            WinCall::StrDelete { handle } => WinReply::Value(self.strings.delete(*handle) as u32),
            WinCall::StrGive { target, handles, back } => {
                self.give_strings(*target, handles, *back);
                WinReply::Value(1)
            }
            WinCall::StrName { handle } => match self.strings.get(*handle) {
                Some(b) => WinReply::Text(String::from_utf8_lossy(b).into_owned()),
                None => WinReply::Failed,
            },
            _ => WinReply::Failed,
        }
    }

    /// Client `c` left: its switch entries go; with a package's last
    /// client, the atoms and string handles the package holds: each use it
    /// counted, at most the name's current usage, and only while the
    /// handle still names what it added (code review of c390ac8f: other
    /// programs may have deleted those uses, and the handle may name
    /// another's since).
    pub fn client_gone(&mut self, c: ClientId) {
        let before = self.switches.len();
        self.switches.retain(|_, o| o.owner != c);
        if self.switches.len() != before { self.switch_gen += 1; }
        let Some(holder) = self.confined.remove(&c) else { return };
        if self.confined.values().any(|h| *h == holder) { return; }
        for ((kind, h), (n, text)) in self.held.remove(&holder).unwrap_or_default() {
            for _ in 0..n {
                if kind {
                    if self.strings.get(h) != Some(text.as_slice()) { break; }
                    self.strings.delete(h);
                } else {
                    if self.atoms.name(h).ok().as_deref() != Some(text.as_slice()) { break; }
                    // A locked atom (its usage at the maximum) stays.
                    if self.atoms.delete(h).is_err() { break; }
                }
            }
        }
    }

    /// Entries in the list.
    pub fn switch_count(&self) -> usize {
        self.switches.len()
    }

    fn add(&mut self, caller: ClientId, mut entry: SwitchEntry, auto: bool) -> Result<u32, u32> {
        let own = self.switches.values().filter(|o| o.owner == caller).count();
        if self.switches.len() >= MAX_SWITCHES || own >= MAX_SWITCHES_PER_CLIENT {
            return Err(PMERR_NO_SPACE);
        }
        while self.next == 0 || self.switches.contains_key(&self.next) {
            self.next = self.next.wrapping_add(1);
        }
        let h = self.next;
        self.next = self.next.wrapping_add(1);
        entry.handle = h;
        self.switches.insert(h, Owned { owner: caller, auto, entry });
        Ok(h)
    }

    /// Entry `h`, when it belongs to `caller`.
    fn owned_mut(&mut self, caller: ClientId, h: u32) -> Result<&mut Owned, u32> {
        self.switches.get_mut(&h).filter(|o| o.owner == caller).ok_or(PMERR_INVALID_SWITCH_HANDLE)
    }

    /// The entry of the first of `hwnds` that has one, or with no windows
    /// the first entry of process `pid`: one with a window first, as a
    /// window shows whose entry it is (the server cannot check `pid`).
    fn handle_for(&self, hwnds: &[u32], pid: u32) -> Option<u32> {
        if hwnds.is_empty() {
            let of_pid = || self.switches.values().filter(|o| o.entry.process == pid);
            return of_pid().find(|o| o.entry.hwnd != 0).or_else(|| of_pid().next()).map(|o| o.entry.handle);
        }
        hwnds.iter().find_map(|&w| self.switches.values().find(|o| o.entry.hwnd == w).map(|o| o.entry.handle))
    }
}

/// Whether a package that holds `names` may hold `name` too, a text of
/// `len` bytes, `limit` the most of its kind.
fn has_room(names: &HashMap<NameKey, (u32, Vec<u8>)>, name: NameKey, len: usize, limit: usize) -> bool {
    let distinct = names.keys().filter(|(kind, _)| *kind == name.0).count();
    let bytes = names.values().map(|(_, t)| t.len()).sum::<usize>() + len;
    names.contains_key(&name) || (distinct < limit && bytes <= MAX_CONFINED_NAME_BYTES)
}

/// Whether switch entry `entry` names a window of client `caller`'s, or
/// none.
fn names_own_window(caller: ClientId, entry: &SwitchEntry) -> bool {
    entry.hwnd == 0 || crate::loader::pm_types::handle_in_slot(entry.hwnd, caller)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(hwnd: u32, process: u32, title: &str) -> SwitchEntry {
        SwitchEntry { hwnd, process, title: title.into(), ..Default::default() }
    }

    fn handle(r: WinReply) -> u32 {
        match r {
            WinReply::Value(h) => h,
            other => panic!("a value, got {other:?}"),
        }
    }

    /// A server's tables come back from its record (ADR-0224): the handles
    /// name what they named, a new one is new, a package's names still go
    /// with it, and nobody else's do.
    #[test]
    fn the_tables_come_back_from_a_record() {
        let mut s = Services::new();
        let pack = Some((4, 9));
        s.confine(3, pack);
        let a = handle(s.answer(1, &WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "A"), auto: true }));
        let kept = handle(s.answer(1, &WinCall::AtomAdd { name: "Kept".into() }));
        let gone = handle(s.answer(1, &WinCall::AtomAdd { name: "Gone".into() }));
        let packs = handle(s.answer(3, &WinCall::AtomAdd { name: "Pack".into() }));
        handle(s.answer(3, &WinCall::AtomAdd { name: "kept".into() }));
        handle(s.answer(1, &WinCall::AtomDelete { atom: gone }));
        let text = handle(s.answer(3, &WinCall::StrAdd { text: "DRM_OS2FILE".into() }));
        let t = s.tables();
        let mut n = Services::restored(&t, [(3, pack)].into_iter());
        assert_eq!(n.tables(), t, "nothing lost");
        assert_eq!(handle(n.answer(2, &WinCall::AtomFind { name: "KEPT".into() })), kept);
        assert_eq!(n.answer(2, &WinCall::AtomUsage { atom: kept }), WinReply::Value(2));
        assert_eq!(n.answer(2, &WinCall::StrName { handle: text }), WinReply::Text("DRM_OS2FILE".into()));
        assert_eq!(handle(n.answer(2, &WinCall::AtomAdd { name: "New".into() })), gone, "the free number");
        assert_ne!(handle(n.answer(2, &WinCall::SwitchAdd { entry: entry(0x30_1000, 8, "B"), auto: false })), a);
        n.client_gone(3);
        assert_eq!(n.answer(2, &WinCall::AtomUsage { atom: kept }), WinReply::Value(1), "the package's use gone");
        assert!(matches!(n.answer(2, &WinCall::AtomName { atom: packs }), WinReply::Error(_)));
        assert_eq!(n.answer(2, &WinCall::StrName { handle: text }), WinReply::Failed);
        assert_eq!(n.answer(3, &WinCall::SwitchRemove { handle: a }), WinReply::Error(PMERR_INVALID_SWITCH_HANDLE));
        assert_eq!(n.answer(1, &WinCall::SwitchRemove { handle: a }), WinReply::Value(0), "still its owner's");
    }

    #[test]
    fn every_program_sees_the_entries_but_changes_only_its_own() {
        let mut s = Services::new();
        let g0 = s.switch_generation();
        let a = handle(s.answer(1, &WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "Program A"), auto: false }));
        assert_eq!(s.switch_generation(), g0 + 1, "a change is counted (ADR-0192)");
        let b = handle(s.answer(2, &WinCall::SwitchAdd { entry: entry(0x30_1000, 8, "Program B"), auto: true }));
        let WinReply::Switches(all) = s.answer(3, &WinCall::SwitchList) else { panic!() };
        assert_eq!(all.iter().map(|e| (e.handle, e.title.as_str())).collect::<Vec<_>>(),
                   vec![(a, "Program A"), (b, "Program B")]);
        let change = WinCall::SwitchChange { entry: SwitchEntry { handle: b, ..entry(0x30_1000, 8, "B2") } };
        assert_eq!(s.answer(1, &change), WinReply::Error(PMERR_INVALID_SWITCH_HANDLE), "not its entry");
        assert_eq!(s.answer(2, &change), WinReply::Value(0));
        let WinReply::Switches(q) = s.answer(1, &WinCall::SwitchQuery { handle: b }) else { panic!() };
        assert_eq!((q[0].handle, q[0].title.as_str()), (b, "B2"));
        assert_eq!(s.answer(1, &WinCall::SwitchRemove { handle: b }), WinReply::Error(PMERR_INVALID_SWITCH_HANDLE));
        assert_eq!(s.answer(1, &WinCall::SwitchHandle { hwnds: vec![9, 0x30_1000], pid: 0 }), WinReply::Value(b));
        assert_eq!(s.answer(1, &WinCall::SwitchHandle { hwnds: vec![], pid: 7 }), WinReply::Value(a));
        assert_eq!(s.answer(1, &WinCall::SwitchHandle { hwnds: vec![], pid: 99 }), WinReply::Error(PMERR_NO_HANDLE));
        assert_eq!(s.answer(1, &WinCall::SwitchRemove { handle: a }), WinReply::Value(0));
        assert_eq!(s.switch_count(), 1);
    }

    /// Code review 2026-12-06: an entry under another program's window
    /// is refused; for a process, an entry with a window is found first.
    #[test]
    fn an_entry_names_only_its_programs_own_windows() {
        let mut s = Services::new();
        let forged = WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "not mine"), auto: false };
        assert_eq!(s.answer(2, &forged), WinReply::Error(PMERR_INVALID_WINDOW));
        let none = handle(s.answer(2, &WinCall::SwitchAdd { entry: entry(0, 7, "no window"), auto: false }));
        let own = handle(s.answer(1, &WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "mine"), auto: false }));
        assert!(none < own);
        assert_eq!(s.answer(1, &WinCall::SwitchHandle { hwnds: vec![], pid: 7 }), WinReply::Value(own));
        let moved = WinCall::SwitchChange { entry: SwitchEntry { handle: none, ..entry(0x20_1000, 7, "x") } };
        assert_eq!(s.answer(2, &moved), WinReply::Error(PMERR_INVALID_WINDOW));
        assert_eq!(s.answer(1, &moved), WinReply::Error(PMERR_INVALID_SWITCH_HANDLE), "another's entry comes first");
    }

    #[test]
    fn a_frames_entry_goes_with_the_frame_and_a_programs_with_the_program() {
        let mut s = Services::new();
        s.answer(1, &WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "auto"), auto: true });
        s.answer(1, &WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "added"), auto: false });
        s.answer(2, &WinCall::SwitchAdd { entry: entry(0x30_1000, 8, "another's"), auto: true });
        s.answer(1, &WinCall::SwitchForget { hwnds: vec![0x20_1000] });
        let WinReply::Switches(left) = s.answer(1, &WinCall::SwitchList) else { panic!() };
        assert_eq!(left.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), vec!["added", "another's"]);
        s.client_gone(1);
        assert_eq!(s.switch_count(), 1);
    }

    /// Code review, round five: a frame's entry is retitled by a notify
    /// the server resolves by the frame (protocol 25), only the caller's
    /// own FCF_TASKLIST entry of it.
    #[test]
    fn a_frames_entry_is_retitled_by_its_frame() {
        let mut s = Services::new();
        s.answer(1, &WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "auto"), auto: true });
        s.answer(1, &WinCall::SwitchAdd { entry: entry(0x20_1000, 7, "added"), auto: false });
        s.answer(2, &WinCall::SwitchAdd { entry: entry(0x30_1000, 8, "another's"), auto: true });
        let before = s.switch_generation();
        s.answer(1, &WinCall::SwitchRetitle { hwnd: 0x20_1000, title: "Renamed".into() });
        s.answer(1, &WinCall::SwitchRetitle { hwnd: 0x30_1000, title: "not mine".into() });
        let WinReply::Switches(all) = s.answer(1, &WinCall::SwitchList) else { panic!() };
        assert_eq!(all.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), vec!["Renamed", "added", "another's"]);
        assert_eq!(s.switch_generation(), before + 1, "the clients are told once");
    }

    #[test]
    fn the_list_is_bounded_per_program_and_in_all() {
        let mut s = Services::new();
        for _ in 0..MAX_SWITCHES_PER_CLIENT {
            handle(s.answer(1, &WinCall::SwitchAdd { entry: SwitchEntry::default(), auto: false }));
        }
        assert_eq!(s.answer(1, &WinCall::SwitchAdd { entry: SwitchEntry::default(), auto: false }),
                   WinReply::Error(PMERR_NO_SPACE));
        let mut c = 2;
        while s.switch_count() < MAX_SWITCHES {
            s.answer(c, &WinCall::SwitchAdd { entry: SwitchEntry::default(), auto: false });
            if s.switch_count().is_multiple_of(MAX_SWITCHES_PER_CLIENT) { c += 1; }
        }
        assert_eq!(s.answer(99, &WinCall::SwitchAdd { entry: SwitchEntry::default(), auto: false }),
                   WinReply::Error(PMERR_NO_SPACE));
    }

    #[test]
    fn the_system_atom_table_is_shared_and_outlives_programs() {
        let mut s = Services::new();
        let atom = handle(s.answer(1, &WinCall::AtomAdd { name: "Warpine Größe".into() }));
        s.client_gone(1);
        assert_eq!(s.answer(2, &WinCall::AtomFind { name: "WARPINE Größe".into() }), WinReply::Value(atom),
                   "ASCII case ignored");
        assert_eq!(s.answer(2, &WinCall::AtomAdd { name: "warpine Größe".into() }), WinReply::Value(atom));
        assert_eq!(s.answer(2, &WinCall::AtomUsage { atom }), WinReply::Value(2));
        assert_eq!(s.answer(3, &WinCall::AtomName { atom }), WinReply::Text("Warpine Größe".into()));
        assert_eq!(s.answer(3, &WinCall::AtomName { atom: 5 }), WinReply::Text("#5".into()), "an integer atom");
        s.answer(2, &WinCall::AtomDelete { atom });
        s.answer(2, &WinCall::AtomDelete { atom });
        assert_eq!(s.answer(2, &WinCall::AtomUsage { atom }), WinReply::Error(PMERR_INVALID_ATOM));
        assert_eq!(s.answer(2, &WinCall::Describe), WinReply::Failed);
    }

    /// The strings of a drop on a package's window are the package's: it
    /// may delete them, and what it does not delete goes with it; given
    /// back, they are not. Past its bound they go at once. A package gives
    /// nobody anything, and others need no permission.
    #[test]
    fn the_strings_of_a_drop_on_a_package_are_the_packages() {
        const PACKAGE_WINDOW: u32 = 0x20_1000; // of client 1
        let mut s = Services::new();
        s.confine(1, Some((1, 2)));
        let add = |s: &mut Services, text: &str| handle(s.answer(9, &WinCall::StrAdd { text: text.into() }));
        let give = |s: &mut Services, target: u32, handles: &[u32], back: bool| {
            s.answer(9, &WinCall::StrGive { target, handles: handles.to_vec(), back })
        };
        let gone = |s: &mut Services, h: u32| s.answer(9, &WinCall::StrName { handle: h }) == WinReply::Failed;
        let (a, b, c) = (add(&mut s, "a"), add(&mut s, "b"), add(&mut s, "c"));
        give(&mut s, PACKAGE_WINDOW, &[a, b, 0xFFFF], false);
        assert_eq!(s.answer(1, &WinCall::StrDelete { handle: a }), WinReply::Value(1));
        assert_eq!(s.answer(1, &WinCall::StrDelete { handle: a }), WinReply::Value(0), "once");
        give(&mut s, PACKAGE_WINDOW, &[c], false);
        give(&mut s, PACKAGE_WINDOW, &[c], true);
        assert_eq!(s.answer(1, &WinCall::StrDelete { handle: c }), WinReply::Value(0), "given back");
        assert_eq!(s.answer(1, &WinCall::StrGive { target: PACKAGE_WINDOW, handles: vec![c], back: false }), WinReply::Failed);
        assert_eq!(s.answer(1, &WinCall::StrDelete { handle: c }), WinReply::Value(0), "it cannot give itself one");
        give(&mut s, 0x30_1000, &[c], false);
        for i in 0..MAX_CONFINED_STRINGS { s.answer(1, &WinCall::StrAdd { text: format!("s{i}") }); }
        let d = add(&mut s, "d");
        give(&mut s, PACKAGE_WINDOW, &[d], false);
        assert!(gone(&mut s, d), "nobody could delete it");
        s.client_gone(1);
        assert!(gone(&mut s, b), "it went with the package");
        assert!(!gone(&mut s, c), "never the package's");
    }

    /// Code review 2026-12-08: a package could fill the session's atom and
    /// string tables and delete other programs' names. Its names are
    /// counted per package (by namespace, over its clients), bounded, its
    /// own to delete, and go with its last client.
    #[test]
    fn a_packages_names_are_bounded_and_its_own() {
        use crate::loader::constants::PMERR_ATOM_NAME_NOT_FOUND;
        let mut s = Services::new();
        let ns = (1, 2);
        s.confine(1, Some(ns));
        s.confine(2, Some(ns)); // another process of the same package
        let others = handle(s.answer(9, &WinCall::AtomAdd { name: "shared".into() }));
        assert_eq!(s.answer(1, &WinCall::AtomDelete { atom: others }), WinReply::Error(PMERR_INVALID_ATOM),
                   "not its atom");
        assert_eq!(s.answer(9, &WinCall::AtomUsage { atom: others }), WinReply::Value(1));
        let other_str = handle(s.answer(9, &WinCall::StrAdd { text: "another's".into() }));
        assert_eq!(s.answer(1, &WinCall::StrDelete { handle: other_str }), WinReply::Value(0));
        // Its bound, over both of its clients.
        for i in 0..MAX_CONFINED_ATOMS {
            handle(s.answer(1 + (i % 2) as u32, &WinCall::AtomAdd { name: format!("a{i}") }));
        }
        assert_eq!(s.answer(2, &WinCall::AtomAdd { name: "one more".into() }), WinReply::Error(PMERR_HEAP_OUT_OF_MEMORY));
        assert_eq!(s.answer(9, &WinCall::AtomFind { name: "one more".into() }),
                   WinReply::Error(PMERR_ATOM_NAME_NOT_FOUND), "taken back");
        assert!(matches!(s.answer(2, &WinCall::AtomAdd { name: "a0".into() }), WinReply::Value(_)), "one it holds");
        assert_eq!(s.answer(1, &WinCall::AtomAdd { name: "#5".into() }), WinReply::Value(5), "integer atoms are free");
        let mine = handle(s.answer(2, &WinCall::StrAdd { text: "mine".into() }));
        assert_eq!(s.answer(1, &WinCall::StrDelete { handle: mine }), WinReply::Value(1), "the package's own");
        let mine = handle(s.answer(2, &WinCall::StrAdd { text: "mine".into() }));
        // Its last client leaves: its names go, the others' stay.
        s.client_gone(1);
        assert_eq!(s.answer(9, &WinCall::StrName { handle: mine }), WinReply::Text("mine".into()), "one client left");
        s.client_gone(2);
        assert_eq!(s.answer(9, &WinCall::StrName { handle: mine }), WinReply::Failed);
        assert_eq!(s.answer(9, &WinCall::AtomFind { name: "a7".into() }), WinReply::Error(PMERR_ATOM_NAME_NOT_FOUND));
        assert_eq!(s.answer(9, &WinCall::AtomUsage { atom: others }), WinReply::Value(1));
        assert_eq!(s.answer(9, &WinCall::StrName { handle: other_str }), WinReply::Text("another's".into()));
    }

    /// Code review of c390ac8f: a package's integer atoms are anyone's to
    /// delete; when it leaves, it deletes at most each name's current
    /// usage, and only while the handle still names what it added.
    /// Review of round fifty-three: a package's long strings took the
    /// session's record past what is kept, for every program.
    #[test]
    fn a_package_holds_only_so_many_bytes_of_names() {
        let mut s = Services::new();
        s.confine(1, Some((1, 2)));
        let long = |i: usize| WinCall::StrAdd { text: format!("{i:05}{}", "x".repeat(2043)) };
        let most = MAX_CONFINED_NAME_BYTES / 2048;
        let first = handle(s.answer(1, &long(0)));
        for i in 1..most { handle(s.answer(1, &long(i))); }
        assert_eq!(s.answer(1, &long(most)), WinReply::Error(PMERR_INSUFFICIENT_MEMORY));
        assert_eq!(handle(s.answer(1, &long(0))), first, "one it has, again");
        handle(s.answer(9, &long(most)));
        assert_eq!(s.strings.len(), most + 1, "the refused one is not kept");
    }

    #[test]
    fn a_leaving_package_deletes_only_what_is_still_its_own() {
        let mut s = Services::new();
        s.confine(1, Some((1, 2)));
        assert_eq!(s.answer(1, &WinCall::AtomDelete { atom: 5 }), WinReply::Value(0), "an integer atom");
        // Added twice by the package; another program deletes both uses
        // and adds the same atom number for a name of its own.
        let atom = handle(s.answer(1, &WinCall::AtomAdd { name: "pkg".into() }));
        s.answer(1, &WinCall::AtomAdd { name: "pkg".into() });
        s.answer(9, &WinCall::AtomDelete { atom });
        s.answer(9, &WinCall::AtomDelete { atom });
        assert_eq!(handle(s.answer(9, &WinCall::AtomAdd { name: "another's".into() })), atom, "the number again");
        // A string the package added twice, of which others deleted one
        // use: one left of the two it counted.
        let text = handle(s.answer(1, &WinCall::StrAdd { text: "shared".into() }));
        s.answer(1, &WinCall::StrAdd { text: "shared".into() });
        s.answer(9, &WinCall::StrDelete { handle: text });
        s.client_gone(1);
        assert_eq!(s.answer(9, &WinCall::AtomUsage { atom }), WinReply::Value(1), "another's atom stays");
        assert_eq!(s.answer(9, &WinCall::AtomName { atom }), WinReply::Text("another's".into()));
        assert_eq!(s.answer(9, &WinCall::StrName { handle: text }), WinReply::Failed, "its last use went, once");
        // A string of the same handle added afterwards is not touched.
        let again = handle(s.answer(9, &WinCall::StrAdd { text: "later".into() }));
        assert_eq!(s.answer(9, &WinCall::StrName { handle: again }), WinReply::Text("later".into()));
    }

    #[test]
    fn drag_strings_are_the_sessions_and_counted() {
        let mut s = Services::new();
        let h = handle(s.answer(1, &WinCall::StrAdd { text: "Plain Text".into() }));
        assert_eq!(s.answer(2, &WinCall::StrAdd { text: "Plain Text".into() }), WinReply::Value(h), "the same handle");
        s.client_gone(1);
        assert_eq!(s.answer(3, &WinCall::StrName { handle: h }), WinReply::Text("Plain Text".into()));
        assert_eq!(s.answer(3, &WinCall::StrDelete { handle: h }), WinReply::Value(1));
        assert_eq!(s.answer(3, &WinCall::StrName { handle: h }), WinReply::Text("Plain Text".into()), "one left");
        assert_eq!(s.answer(3, &WinCall::StrDelete { handle: h }), WinReply::Value(1));
        assert_eq!(s.answer(3, &WinCall::StrName { handle: h }), WinReply::Failed);
        assert_eq!(s.answer(3, &WinCall::StrDelete { handle: h }), WinReply::Value(0));
    }
}
