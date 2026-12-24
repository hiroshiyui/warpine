// SPDX-License-Identifier: GPL-3.0-or-later

//! Which input methods the user chose (ADR-0215 stage 5): the engines in
//! their order, the host's input method among them if wanted, and the keys
//! that go to the next. System Setup keeps it in the user profile, where
//! settings of programs are (ADR-0204); the launcher reads it, outside
//! any program's sandbox, so the profile is input no program is trusted with. A
//! package named there that is no engine or not installed is left out.
//! `input.engine`, a host setting, stands above it.

use std::path::{Path, PathBuf};

use super::proto::{Bar, Methods, Named, NextKey, MAX_ENTRIES};
use crate::loader::{pmshapi::USER_PROFILE_PATH, profile, vfs::DriveManager, vfs_hostdir::HostDirBackend};

/// The profile's application and keys.
pub const APP: &str = "Warpine_Input";
pub const ENGINES: &str = "Engines";
pub const NEXT_KEY: &str = "NextKey";
pub const BAR: &str = "Bar";
/// What stands for the host's input method among the IDs, and its name.
/// No package ID is one word.
pub const HOST: &str = "host";
pub const HOST_NAME: &str = "The host's input method";
/// Between two IDs.
const SEPARATOR: char = ';';

/// Gives the file and the name of those IDs that are installed engines.
type Find<'a> = &'a dyn Fn(&[&str]) -> Vec<(PathBuf, Named)>;

/// One of the input methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub named: Named,
    /// The engine's file; `None` for the host's input method.
    pub file: Option<PathBuf>,
}

/// The input methods in their order, never none, the key, and where the
/// input bar is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub entries: Vec<Entry>,
    pub next: NextKey,
    pub bar: Bar,
}

fn host() -> Entry { Entry { named: Named { id: HOST.into(), name: HOST_NAME.into() }, file: None } }

impl Default for Choice {
    fn default() -> Choice { Choice { entries: vec![host()], next: NextKey::default(), bar: Bar::default() } }
}

impl Choice {
    /// The user's.
    pub fn load() -> Choice { Choice::on_drive_c(DriveManager::default_drive_c_path(), &crate::installed_engines) }

    /// The user's whose drive C is in `dir`; the host's input method alone
    /// where there is none yet.
    fn on_drive_c(dir: PathBuf, find: Find) -> Choice {
        let Some(dm) = drive_c(dir) else { return Choice::default() };
        let profile = match profile::load(&dm, USER_PROFILE_PATH) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("[input] the user profile is not read: {e:?}");
                return Choice::default();
            }
        };
        let value = |key: &str| profile.get(APP.as_bytes(), key.as_bytes())
            .map(|v| String::from_utf8_lossy(v).trim_end_matches('\0').to_string()).unwrap_or_default();
        Choice { bar: Bar::named(&value(BAR)), ..Choice::of(&value(ENGINES), &value(NEXT_KEY), find) }
    }

    /// `engines` and `key` as the profile has them; `find` gives the file
    /// and the name of those that are installed.
    fn of(engines: &str, key: &str, find: Find) -> Choice {
        let mut ids: Vec<&str> = Vec::new();
        for id in engines.split(SEPARATOR).map(str::trim).filter(|i| !i.is_empty()) {
            if ids.len() < MAX_ENTRIES && !ids.contains(&id) { ids.push(id); }
        }
        let wanted: Vec<&str> = ids.iter().copied().filter(|i| *i != HOST && crate::wap::manifest::check_id(i).is_ok()).collect();
        let found = if wanted.is_empty() { Vec::new() } else { find(&wanted) };
        let entries: Vec<Entry> = ids.into_iter().filter_map(|id| {
            if id == HOST { return Some(host()); }
            let entry = found.iter().find(|(_, n)| n.id == id).map(|(file, named)| Entry { named: named.clone(), file: Some(file.clone()) });
            if entry.is_none() { log::warn!("[input] {id:?} is no installed input method engine"); }
            entry
        }).collect();
        Choice { entries: if entries.is_empty() { vec![host()] } else { entries }, next: NextKey::named(key), bar: Bar::default() }
    }

    /// The engine `file` alone, which the host's settings name; the bar is
    /// where the user has it.
    pub fn only(file: &Path) -> Choice {
        Choice { bar: Choice::on_drive_c(DriveManager::default_drive_c_path(), &|_| Vec::new()).bar, ..Choice::alone(file) }
    }

    fn alone(file: &Path) -> Choice {
        let id = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy().into_owned();
        let named = crate::read_package(file).map_or_else(|| Named { name: id.clone(), id }, |(m, _)| Named { id: m.id, name: m.name });
        Choice { entries: vec![Entry { named: named.fit(), file: Some(file.into()) }], next: NextKey::None, bar: Bar::default() }
    }

    /// As the desktop is told of them, number `current` in use, whose
    /// engine starts now or does not.
    pub fn methods(&self, current: usize, starts: bool) -> Methods {
        Methods { list: self.entries.iter().map(|e| e.named.clone()).collect(), current, next: self.next, bar: self.bar, starts,
                  engine: self.entries.get(current).is_some_and(|e| e.file.is_some()) }
    }
}

/// The user profile's drive, whose host folder is `dir`; `None` where there
/// is none yet.
fn drive_c(dir: PathBuf) -> Option<DriveManager> {
    const DRIVE_C: u8 = 2;
    let files = HostDirBackend::new(dir).ok()?;
    let mut dm = DriveManager::new();
    dm.mount(DRIVE_C, Box::new(files));
    Some(dm)
}

/// Keep in the user profile where the user put the input bar.
pub fn keep_bar(bar: Bar) { keep_bar_in(DriveManager::default_drive_c_path(), bar); }

fn keep_bar_in(dir: PathBuf, bar: Bar) {
    let Some(dm) = drive_c(dir) else { return };
    profile::make_parent(&dm, USER_PROFILE_PATH, true);
    // Other programs write it too.
    let lock = profile::lock(&dm, USER_PROFILE_PATH);
    let kept = profile::load(&dm, USER_PROFILE_PATH).and_then(|mut p| {
        p.set(APP.as_bytes(), BAR.as_bytes(), format!("{}\0", bar.name()).as_bytes());
        profile::save(&dm, USER_PROFILE_PATH, &p, true)
    });
    if let Err(e) = kept { log::warn!("[input] where the input bar is, is not kept: {e:?}"); }
    if let Some(lock) = lock { profile::unlock(lock); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(ids: &[&str]) -> Vec<(PathBuf, Named)> {
        ["org.example.a", "org.example.b"].iter().filter(|i| ids.contains(i))
            .map(|i| (PathBuf::from(format!("/{i}.WAP")), Named { id: i.to_string(), name: format!("Engine {i}") })).collect()
    }
    fn ids(engines: &str) -> Vec<String> { Choice::of(engines, "", &installed).entries.into_iter().map(|e| e.named.id).collect() }

    #[test]
    fn the_order_is_the_users_and_what_is_not_installed_is_left_out() {
        assert_eq!(ids("org.example.b;host; org.example.a ;"), ["org.example.b", HOST, "org.example.a"]);
        assert_eq!(ids("org.example.b;org.example.b;org.example.gone;../x;A B"), ["org.example.b"]);
        for none in ["", ";;", "org.example.gone", "host"] { assert_eq!(Choice::of(none, "", &installed), Choice::default(), "{none:?}"); }
        let many: Vec<String> = (0..100).map(|n| format!("org.example.n{n}")).collect();
        assert!(Choice::of(&many.join(";"), "", &|ids| ids.iter().map(|i| (PathBuf::new(), Named { id: i.to_string(), name: String::new() })).collect()).entries.len() <= MAX_ENTRIES);
    }

    /// Read from the file System Setup writes, by the calls it writes with.
    #[test]
    fn it_is_in_the_user_profile() {
        let dir = tempfile::tempdir().unwrap();
        let load = || Choice::on_drive_c(dir.path().into(), &installed);
        assert_eq!(load(), Choice::default());
        let mut dm = DriveManager::new();
        dm.mount(2, Box::new(HostDirBackend::new(dir.path().into()).unwrap()));
        let mut p = profile::Profile::default();
        p.set(APP.as_bytes(), ENGINES.as_bytes(), b"org.example.b;host\0");
        p.set(APP.as_bytes(), NEXT_KEY.as_bytes(), b"NONE\0");
        profile::save(&dm, USER_PROFILE_PATH, &p, true).unwrap();
        let c = load();
        assert_eq!((c.entries.len(), c.entries[0].named.id.as_str(), c.next), (2, "org.example.b", NextKey::None));
        std::fs::write(dir.path().join("OS2/OS2.INI"), b"\xFF no profile").unwrap();
        assert_eq!(load(), Choice::default(), "a damaged one is as none");
        assert_eq!(Choice::on_drive_c(dir.path().join("none"), &installed), Choice::default());
    }

    /// Moving the bar leaves the rest of the profile, and one that cannot be
    /// read is not written over.
    #[test]
    fn where_the_bar_is_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let load = || Choice::on_drive_c(dir.path().into(), &installed);
        assert_eq!(load().bar, Bar::Floating);
        keep_bar_in(dir.path().into(), Bar::Docked);
        assert_eq!(load().bar, Bar::Docked, "there was no profile yet");
        let dm = drive_c(dir.path().into()).unwrap();
        let mut p = profile::load(&dm, USER_PROFILE_PATH).unwrap();
        p.set(APP.as_bytes(), ENGINES.as_bytes(), b"org.example.b\0");
        profile::save(&dm, USER_PROFILE_PATH, &p, true).unwrap();
        keep_bar_in(dir.path().into(), Bar::Hidden);
        assert_eq!((load().bar, load().entries[0].named.id.as_str()), (Bar::Hidden, "org.example.b"));
        let file = dir.path().join("OS2/OS2.INI");
        std::fs::write(&file, b"\xFF no profile").unwrap();
        keep_bar_in(dir.path().into(), Bar::Docked);
        assert_eq!(std::fs::read(&file).unwrap(), b"\xFF no profile");
        for b in [Bar::Floating, Bar::Docked, Bar::Hidden] { assert_eq!(Bar::named(b.name()), b); }
        assert_eq!(Bar::named("nonsense"), Bar::Floating);
    }

    #[test]
    fn the_first_is_what_a_session_begins_with() {
        let first = |c: Choice| c.methods(0, true).engine;
        assert!(first(Choice::of("org.example.a;host", "", &installed)));
        assert!(!first(Choice::of("host;org.example.a", "", &installed)) && !first(Choice::default()));
    }

    #[test]
    fn the_key_is_named_or_ctrl_shift() {
        let key = |k: &str| Choice::of("", k, &installed).next;
        assert_eq!((key(""), key("CTRL+SHIFT"), key("nonsense")), (NextKey::CtrlShift, NextKey::CtrlShift, NextKey::CtrlShift));
        assert_eq!((key("CTRL+SHIFT+SPACE"), key("NONE")), (NextKey::CtrlShiftSpace, NextKey::None));
    }

    #[test]
    fn a_file_the_host_names_is_the_only_one() {
        let c = Choice::alone(Path::new("/somewhere/ENGINE.DLL"));
        assert_eq!((c.entries.len(), c.entries[0].named.id.as_str(), c.next, c.methods(0, true).engine), (1, "ENGINE.DLL", NextKey::None, true));
    }
}
