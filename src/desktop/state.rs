// SPDX-License-Identifier: GPL-3.0-or-later

//! What a desktop server leaves for the next one (ADR-0224): the record
//! `desktop.state` in the services directory, there while a server runs and
//! removed when it ends on purpose. One found by a new server means the
//! last one died: the programs that were its clients come back to their
//! slots, and the tables whose handles they keep are as they were.
//!
//! It never holds what a clipboard holds. It is read as untrusted: every
//! count, handle and text is checked, and a record that is not wholly
//! right is none at all, as half a session's handles would be wrong ones.

use std::collections::HashSet;
use std::path::Path;

use super::proto::{ControlColor, DecodeError, Reader, SwitchEntry, Writer, MAX_NAME, MAX_SWITCHES, SYS_COLORS};
use crate::loader::pm_types::{handle_slot, MAX_HANDLE_SLOTS};

/// The record's file in the services directory.
pub const STATE_NAME: &str = "desktop.state";
/// So many deaths within [`DEATHS_WITHIN_MS`], and the last is not
/// recovered from: what the programs show may be what ends the servers
/// (Warpine's own).
pub const TOO_MANY_DEATHS: usize = 3;
pub const DEATHS_WITHIN_MS: u64 = 60_000;
/// The longest side of a desktop a record may name, in pels.
const MAX_SIDE: u32 = 16_384;
/// `O_NOFOLLOW | O_NONBLOCK` (Linux, x86-64): the file itself, and no
/// wait should it be a pipe.
const NO_FOLLOW: i32 = 0o400000 | 0o4000;
/// First bytes of a record, its layout's version in the last.
const MAGIC: u32 = 0x5344_5708;
/// The largest record kept or read; a session with more in its tables has
/// none, and its programs end with the server (Warpine's own).
pub const MAX_STATE: usize = 8 * 1024 * 1024;
/// The most deaths remembered.
pub const MAX_DEATHS: usize = 8;
/// The most frames in the stacking order.
const MAX_STACK: usize = 65536;
/// The bounds of `pm_atom` and `pm_drag` (tests hold them equal).
const FIRST_ATOM: u32 = 0xC000;
const LAST_ATOM: u32 = 0xFFFF;
const MAX_ATOM_NAME: usize = 255;
const MAX_USAGE: u32 = 0xFFFF;
const MAX_STRINGS: usize = 65536;
const MAX_STRING: usize = 4096;
/// The most windows of single keys with the input method switched on, as
/// many as the server keeps (`typing.rs`).
pub const MAX_INPUT_ON: usize = 64;
/// The most names packages' processes hold, all together.
const MAX_HELD: usize = 65536;

/// A client of the server that died.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub slot: u32,
    /// Its host process and when that started (`proc_pid_stat(5)`), which
    /// together name one process.
    pub pid: u32,
    pub start: u64,
    pub confined: bool,
    /// Its mount namespace, when it sent one.
    pub namespace: Option<(u64, u64)>,
}

/// Who holds a name a package's process added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeldBy {
    Package((u64, u64)),
    /// Clients whose namespace is not known.
    Unnamed,
}

/// One such name: an atom, or a drag string (`string`), added `count` times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    pub by: HeldBy,
    pub string: bool,
    pub handle: u32,
    pub count: u32,
}

/// The session's tables (`services.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tables {
    pub next_switch: u32,
    /// Owner's slot, whether it goes with its frame, the entry.
    pub switches: Vec<(u32, bool, SwitchEntry)>,
    /// Atom, usage, name.
    pub atoms: Vec<(u32, u32, Vec<u8>)>,
    pub next_string: u32,
    /// Handle, count, text.
    pub strings: Vec<(u32, u32, Vec<u8>)>,
    pub held: Vec<Held>,
}

/// The record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionState {
    /// When servers of this session died, in milliseconds since the host
    /// started (time asleep counted), oldest first.
    pub deaths: Vec<u64>,
    /// When the server's GUI script began, on the same clock (0: none).
    pub script_began: u64,
    /// The dp and sp scales in thousandths (ADR-0159): the programs drew
    /// their pictures at them.
    pub scale: (u32, u32),
    /// The desktop's size (0, 0: the default one): its window may have been
    /// resized, and the programs' windows are where it had room.
    pub size: (u32, u32),
    /// The session's locale, once a program changed it (`Said`'s text).
    pub locale: Option<String>,
    /// The system colours, when not the default ones.
    pub colors: Option<Vec<u32>>,
    /// The control colours set.
    pub control_colors: Vec<ControlColor>,
    /// The last serial of the clipboard's data.
    pub clipboard: u32,
    pub clients: Vec<Known>,
    /// The frames, bottom first.
    pub stacking: Vec<u32>,
    /// The active frame (0: none).
    pub active: u32,
    /// Whether the user switched the input method off (ADR-0215), and the
    /// windows of single keys it is on for: client's slot, window.
    pub input_off: bool,
    pub input_on: Vec<(u32, u32)>,
    /// The ID of the input method in use, empty for the first.
    pub input_method: String,
    /// Where the user dragged the input bar.
    pub input_bar: Option<(i32, i32)>,
    pub tables: Tables,
}

impl SessionState {
    /// The record the last server left in `dir`, that server having died by
    /// `now` (the clock of `deaths`): `None` when it ended on purpose, what
    /// it left cannot be read, servers die too often, or none of its
    /// programs still `runs` (their session is over).
    pub fn left_in(dir: &Path, now: u64, runs: impl Fn(&Known) -> bool) -> Option<SessionState> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new().read(true).custom_flags(NO_FOLLOW).open(dir.join(STATE_NAME)).ok()?;
        if !f.metadata().ok()?.is_file() { return None; }
        let mut bytes = Vec::new();
        f.take(MAX_STATE as u64 + 1).read_to_end(&mut bytes).ok()?;
        let mut s = SessionState::decode(&bytes).ok()?;
        if !s.clients.iter().any(runs) { return None; }
        s.deaths.retain(|d| *d <= now && now - d < DEATHS_WITHIN_MS);
        s.deaths.push(now);
        (s.deaths.len() < TOO_MANY_DEATHS).then_some(s)
    }

    /// Keep `bytes` (an encoded record) in `dir`, in place of the one
    /// there: written beside it and moved, so that nobody finds half.
    pub fn keep_in(dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let new = dir.join(format!("{STATE_NAME}.new"));
        let _ = std::fs::remove_file(&new);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(NO_FOLLOW).open(&new)?
            .write_all(bytes)?;
        std::fs::rename(&new, dir.join(STATE_NAME))
    }

    /// No record in `dir` any more: the server ends on purpose.
    pub fn remove_from(dir: &Path) {
        let _ = std::fs::remove_file(dir.join(STATE_NAME));
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer(Vec::with_capacity(4096));
        w.u32(MAGIC);
        w.u32(self.deaths.len() as u32);
        for d in &self.deaths { w.u64(*d); }
        w.u64(self.script_began);
        w.u32(self.scale.0);
        w.u32(self.scale.1);
        w.u32(self.size.0);
        w.u32(self.size.1);
        // One that says nothing is a choice too.
        w.bool(self.locale.is_some());
        if let Some(l) = &self.locale { w.text_max(l, MAX_NAME); }
        w.bool(self.colors.is_some());
        for c in self.colors.iter().flatten() { w.u32(*c); }
        w.control_colors(&self.control_colors);
        w.u32(self.clipboard);
        w.u32(self.clients.len() as u32);
        for c in &self.clients {
            w.u32(c.slot);
            w.u32(c.pid);
            w.u64(c.start);
            w.bool(c.confined);
            w.bool(c.namespace.is_some());
            if let Some((dev, ino)) = c.namespace { w.u64(dev); w.u64(ino); }
        }
        // Past what a reader takes, the rest is left out: a record refused
        // would end every program with the server.
        let stacking = &self.stacking[self.stacking.len().saturating_sub(MAX_STACK)..];
        w.u32(stacking.len() as u32);
        for f in stacking { w.u32(*f); }
        w.u32(self.active);
        w.bool(self.input_off);
        w.u32(self.input_on.len() as u32);
        for (slot, window) in &self.input_on { w.u32(*slot); w.u32(*window); }
        w.text_max(&self.input_method, super::proto::MAX_PACKAGE_ID);
        w.bool(self.input_bar.is_some());
        if let Some((x, y)) = self.input_bar { w.u32(x as u32); w.u32(y as u32); }
        let t = &self.tables;
        w.u32(t.next_switch);
        w.u32(t.switches.len() as u32);
        for (owner, auto, e) in &t.switches { w.u32(*owner); w.bool(*auto); w.switch_entry(e); }
        w.u32(t.atoms.len() as u32);
        for (h, n, name) in &t.atoms { w.u32(*h); w.u32(*n); w.bytes_max(name, MAX_ATOM_NAME); }
        w.u32(t.next_string);
        let strings = &t.strings[..t.strings.len().min(MAX_STRINGS)];
        w.u32(strings.len() as u32);
        for (h, n, text) in strings { w.u32(*h); w.u32(*n); w.bytes_max(text, MAX_STRING); }
        let kept: std::collections::HashSet<u32> = strings.iter().map(|(h, ..)| *h).collect();
        let held: Vec<&Held> = t.held.iter().filter(|h| !h.string || kept.contains(&h.handle)).take(MAX_HELD).collect();
        w.u32(held.len() as u32);
        for h in held {
            match h.by {
                HeldBy::Package((dev, ino)) => { w.bool(true); w.u64(dev); w.u64(ino); }
                HeldBy::Unnamed => w.bool(false),
            }
            w.bool(h.string);
            w.u32(h.handle);
            w.u32(h.count);
        }
        w.0
    }

    pub fn decode(buf: &[u8]) -> Result<SessionState, DecodeError> {
        let bad = DecodeError::BadValue;
        if buf.len() > MAX_STATE { return Err(DecodeError::TooLarge); }
        let mut r = Reader { buf, pos: 0 };
        // A count, checked before anything is kept for it.
        fn count(r: &mut Reader<'_>, max: usize) -> Result<usize, DecodeError> {
            let n = r.u32()? as usize;
            if n > max { Err(DecodeError::TooMany) } else { Ok(n) }
        }
        if r.u32()? != MAGIC { return Err(bad); }
        let mut s = SessionState::default();
        for _ in 0..count(&mut r, MAX_DEATHS)? { s.deaths.push(r.u64()?); }
        s.script_began = r.u64()?;
        s.scale = (r.u32()?, r.u32()?);
        s.size = (r.u32()?, r.u32()?);
        if s.size != (0, 0) && !(1..=MAX_SIDE).contains(&s.size.0.min(s.size.1)) || s.size.0.max(s.size.1) > MAX_SIDE { return Err(bad); }
        if r.bool()? { s.locale = Some(r.text_max(MAX_NAME)?); }
        if r.bool()? {
            s.colors = Some((0..SYS_COLORS).map(|_| r.u32()).collect::<Result<_, _>>()?);
        }
        s.control_colors = r.control_colors()?;
        s.clipboard = r.u32()?;
        let mut slots = HashSet::new();
        for _ in 0..count(&mut r, MAX_HANDLE_SLOTS as usize)? {
            let mut k = Known { slot: r.u32()?, pid: r.u32()?, start: r.u64()?, confined: r.bool()?, namespace: None };
            if r.bool()? { k.namespace = Some((r.u64()?, r.u64()?)); }
            if k.slot >= MAX_HANDLE_SLOTS || k.pid == 0 || !slots.insert(k.slot) { return Err(bad); }
            s.clients.push(k);
        }
        // A frame is one of a client's.
        let known = |f: u32| handle_slot(f).is_some_and(|c| slots.contains(&c));
        let mut frames = HashSet::new();
        for _ in 0..count(&mut r, MAX_STACK)? {
            let f = r.u32()?;
            if !known(f) || !frames.insert(f) { return Err(bad); }
            s.stacking.push(f);
        }
        s.active = r.u32()?;
        if s.active != 0 && !known(s.active) { return Err(bad); }
        s.input_off = r.bool()?;
        for _ in 0..count(&mut r, MAX_INPUT_ON)? {
            let on = (r.u32()?, r.u32()?);
            if !slots.contains(&on.0) || s.input_on.contains(&on) { return Err(bad); }
            s.input_on.push(on);
        }
        s.input_method = r.text_max(super::proto::MAX_PACKAGE_ID)?;
        if r.bool()? { s.input_bar = Some((r.u32()? as i32, r.u32()? as i32)); }
        let t = &mut s.tables;
        t.next_switch = r.u32()?;
        let mut seen = HashSet::new();
        for _ in 0..count(&mut r, MAX_SWITCHES)? {
            let (owner, auto, e) = (r.u32()?, r.bool()?, r.switch_entry()?);
            if !slots.contains(&owner) || e.handle == 0 || !seen.insert(e.handle)
                || (e.hwnd != 0 && handle_slot(e.hwnd) != Some(owner)) { return Err(bad); }
            t.switches.push((owner, auto, e));
        }
        let (mut atoms, mut names) = (HashSet::new(), HashSet::new());
        for _ in 0..count(&mut r, (LAST_ATOM - FIRST_ATOM + 1) as usize)? {
            let (h, n, name) = (r.u32()?, r.u32()?, r.bytes_max(MAX_ATOM_NAME)?);
            if !(FIRST_ATOM..=LAST_ATOM).contains(&h) || n == 0 || n > MAX_USAGE || name.is_empty()
                || !atoms.insert(h) || !names.insert(name.to_ascii_lowercase()) { return Err(bad); }
            t.atoms.push((h, n, name));
        }
        t.next_string = r.u32()?;
        let (mut strings, mut texts) = (HashSet::new(), HashSet::new());
        for _ in 0..count(&mut r, MAX_STRINGS)? {
            let (h, n, text) = (r.u32()?, r.u32()?, r.bytes_max(MAX_STRING)?);
            if h == 0 || n == 0 || !strings.insert(h) || !texts.insert(text.clone()) { return Err(bad); }
            t.strings.push((h, n, text));
        }
        let mut held = HashSet::new();
        for _ in 0..count(&mut r, MAX_HELD)? {
            let by = if r.bool()? { HeldBy::Package((r.u64()?, r.u64()?)) } else { HeldBy::Unnamed };
            let h = Held { by, string: r.bool()?, handle: r.u32()?, count: r.u32()? };
            let there = if h.string { strings.contains(&h.handle) } else { atoms.contains(&h.handle) };
            let holder = s.clients.iter().any(|c| c.confined && match by {
                HeldBy::Package(ns) => c.namespace == Some(ns),
                HeldBy::Unnamed => c.namespace.is_none(),
            });
            if !there || !holder || h.count == 0 || !held.insert((by, h.string, h.handle)) { return Err(bad); }
            t.held.push(h);
        }
        if r.pos != buf.len() { return Err(DecodeError::Trailing); }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample() -> SessionState {
        let frame = |slot: u32, n: u32| super::super::proto::slot_address(slot) | n;
        SessionState {
            deaths: vec![5_000, 9_000], script_began: 4_000, scale: (1500, 1000), size: (1280, 900), locale: Some("COUNTRY=JP;LANG=zh_TW".into()),
            colors: Some((0..SYS_COLORS as u32).collect()), control_colors: vec![(4, 3, 7)], clipboard: 7,
            clients: vec![Known { slot: 0, pid: 100, start: 77, confined: false, namespace: Some((4, 1)) },
                          Known { slot: 3, pid: 101, start: 78, confined: true, namespace: Some((4, 9)) },
                          Known { slot: 5, pid: 102, start: 79, confined: true, namespace: None }],
            stacking: vec![frame(3, 0x1000), frame(0, 0x1000), frame(0, 0x1005)], active: frame(0, 0x1005),
            input_off: true, input_on: vec![(0, frame(0, 0x1005)), (3, 7)], input_method: "org.example.engine".into(), input_bar: Some((-3, 40)),
            tables: Tables {
                next_switch: 0x10009,
                switches: vec![(0, true, SwitchEntry { handle: 0x10001, hwnd: frame(0, 0x1000), title: "日本".into(), ..Default::default() })],
                atoms: vec![(0xC000, 2, b"One".to_vec()), (0xC005, 1, b"Two".to_vec())],
                next_string: 9, strings: vec![(4, 1, b"DRM_OBJECT".to_vec())],
                held: vec![Held { by: HeldBy::Package((4, 9)), string: false, handle: 0xC005, count: 1 },
                           Held { by: HeldBy::Unnamed, string: true, handle: 4, count: 1 }],
            },
        }
    }

    #[test]
    fn a_record_reads_back_as_written_and_a_cut_one_is_none() {
        let s = sample();
        let bytes = s.encode();
        assert_eq!(SessionState::decode(&bytes), Ok(s));
        for n in 0..bytes.len() { assert!(SessionState::decode(&bytes[..n]).is_err(), "cut at {n}"); }
        assert_eq!(SessionState::decode(&[bytes, vec![0]].concat()), Err(DecodeError::Trailing));
        assert_eq!(SessionState::decode(&SessionState::default().encode()), Ok(SessionState::default()));
    }

    /// More than a reader takes is left out: the record stays one.
    #[test]
    fn a_record_of_too_much_still_reads_back() {
        let mut s = sample();
        let n = MAX_STRINGS as u32 + 10;
        s.tables.strings = (1..=n).map(|h| (h, 1, format!("s{h}").into_bytes())).collect();
        s.tables.next_string = n + 1;
        s.tables.held = [1, n].map(|handle| Held { by: HeldBy::Unnamed, string: true, handle, count: 1 }).into();
        let back = SessionState::decode(&s.encode()).unwrap();
        assert_eq!(back.tables.strings.len(), MAX_STRINGS);
        assert_eq!(back.tables.held.len(), 1, "one of a string that was left out goes too");
    }

    /// Each thing a record may not say makes it none.
    #[test]
    fn a_record_that_contradicts_itself_is_none() {
        let wrong = |what: &str, change: &dyn Fn(&mut SessionState)| {
            let mut s = sample();
            change(&mut s);
            assert!(SessionState::decode(&s.encode()).is_err(), "{what}");
        };
        wrong("a slot twice", &|s| s.clients[1].slot = 0);
        wrong("a slot out of range", &|s| s.clients[2].slot = MAX_HANDLE_SLOTS);
        wrong("a frame of nobody", &|s| s.stacking[0] = super::super::proto::slot_address(9));
        wrong("a frame twice", &|s| s.stacking[1] = s.stacking[0]);
        wrong("an active frame of nobody", &|s| s.active = 1);
        wrong("an input method on for nobody's window", &|s| s.input_on[0].0 = 9);
        wrong("one on twice", &|s| s.input_on[1] = s.input_on[0]);
        wrong("another client's window in a switch entry", &|s| s.tables.switches[0].0 = 3);
        wrong("an integer atom", &|s| s.tables.atoms[0].0 = 0xBFFF);
        wrong("a name twice", &|s| s.tables.atoms[1].2 = b"ONE".to_vec());
        wrong("a string without a count", &|s| s.tables.strings[0].1 = 0);
        wrong("a name held that is not there", &|s| s.tables.held[0].handle = 0xC001);
        wrong("a holder outside packages", &|s| s.clients[2].namespace = Some((4, 2)));
        wrong("a desktop without height", &|s| s.size.1 = 0);
        wrong("a desktop too wide", &|s| s.size.0 = MAX_SIDE + 1);
        wrong("too many deaths", &|s| s.deaths = vec![1; MAX_DEATHS + 1]);
    }

    /// Found by the next server unless removed, twice within a minute and
    /// no third time.
    #[test]
    fn a_record_left_is_taken_until_servers_die_too_often() {
        assert_eq!(NO_FOLLOW, libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert_eq!(SessionState::left_in(d, 1, |_| true), None, "none left");
        let mut s = SessionState { deaths: Vec::new(), ..sample() };
        SessionState::keep_in(d, &s.encode()).unwrap();
        SessionState::keep_in(d, &s.encode()).expect("in place of the last");
        for now in [100_000, 101_000] {
            s = SessionState::left_in(d, now, |_| true).expect("recovered from");
            assert_eq!(s.deaths.last(), Some(&now));
            SessionState::keep_in(d, &s.encode()).unwrap();
        }
        assert_eq!(SessionState::left_in(d, 159_999, |_| true), None, "a third death within a minute");
        assert_eq!(SessionState::left_in(d, 160_000, |_| true).map(|s| s.deaths), Some(vec![101_000, 160_000]), "the first is a minute ago");
        assert_eq!(SessionState::left_in(d, 160_000, |_| false), None, "its programs all ended");
        assert!(SessionState::left_in(d, 160_000, |k| k.pid == 102).is_some(), "one still runs");
        SessionState::remove_from(d);
        assert_eq!(SessionState::left_in(d, 200_000, |_| true), None);
        std::fs::write(d.join("real"), s.encode()).unwrap();
        std::os::unix::fs::symlink(d.join("real"), d.join(STATE_NAME)).unwrap();
        assert_eq!(SessionState::left_in(d, 200_000, |_| true), None, "not through a link");
    }

    #[test]
    fn its_bounds_are_the_tables() {
        use crate::loader::{pm_atom, pm_drag};
        assert_eq!((FIRST_ATOM, LAST_ATOM, MAX_ATOM_NAME, MAX_USAGE),
                   (pm_atom::FIRST_STRING_ATOM, pm_atom::LAST_STRING_ATOM, pm_atom::MAX_ATOM_NAME, pm_atom::MAX_USAGE));
        assert_eq!((MAX_STRINGS, MAX_STRING), (pm_drag::MAX_STR_HANDLES, pm_drag::MAX_STR_LEN));
    }
}
