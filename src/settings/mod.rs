// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine's host settings (ADR-0204, 0225): drives D to Z, packages'
//! overrides and every setting of the table (`table.rs`) that may be kept,
//! in `$XDG_CONFIG_HOME/warpine/settings.toml`, read once by every
//! Warpine process before it confines itself, written only by
//! `warpine --settings` on the host. No guest reaches the file: it lies
//! outside every drive and every sandbox policy.

pub(crate) use crate::wap::manifest;

pub mod file;
pub mod start;
pub mod locale_names;
pub mod table;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use file::{DriveSetting, Settings};
use crate::wap::manifest::Value;

/// The host command that shows and changes the settings.
pub const SETTINGS_SWITCH: &str = "--settings";
/// A settings file of its own for a run (tests, scripts), in place of
/// `$XDG_CONFIG_HOME/warpine/settings.toml`.
pub const SETTINGS_FILE_ENV: &str = "WARPINE_SETTINGS_FILE";
/// The desktop size's variables.
pub const DESKTOP_W_ENV: &str = "WARPINE_DESKTOP_W";
pub const DESKTOP_H_ENV: &str = "WARPINE_DESKTOP_H";
/// The reservation area of a WE program's memory past 4 GB, as `64G`
/// (ADR-0210), and the memory behind it, as `8G`.
pub const HIGH_MEMORY_AREA_ENV: &str = "WARPINE_HIGH_MEMORY_AREA";
pub const HIGH_MEMORY_FRAMES_ENV: &str = "WARPINE_HIGH_MEMORY_FRAMES";
/// The drives a package's anchor passes its process inside (a settings
/// file's text), read only there.
const PASSED_DRIVES_ENV: &str = "WARPINE_PACKAGE_DRIVES";
/// The settings a confined process passes the programs it starts (a
/// settings file's text): Landlock keeps the file from them as from it.
/// Read only when the file itself is out of reach.
const PASSED_SETTINGS_ENV: &str = "WARPINE_PASSED_SETTINGS";
/// The longest text passed: Linux takes 128 KB for one variable.
const MAX_PASSED: usize = 96 * 1024;
/// The largest settings file read, in bytes.
const MAX_FILE: u64 = 64 * 1024;

/// The settings file: `WARPINE_SETTINGS_FILE`, else
/// `$XDG_CONFIG_HOME/warpine/settings.toml` (`~/.config` without it).
pub fn file_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(SETTINGS_FILE_ENV) { return Some(PathBuf::from(p)); }
    // Unit tests never read the settings of whoever runs them.
    if cfg!(test) { return None; }
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("warpine/settings.toml"))
}

/// Read the settings at `path`: `Ok(None)` without a file.
pub fn read(path: &Path) -> Result<Option<Settings>, String> { read_with(path, file::parse) }

/// [`read`], the file's text taken by `parse`.
fn read_with<T>(path: &Path, parse: impl Fn(&str) -> Result<T, String>) -> Result<Option<T>, String> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
        Ok(f) => f,
    };
    // Read through a bound, not whole after a look at its size: the file
    // may grow between the two (full review 2026-12-17).
    let mut data = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut data).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(why) = file::later_format(&data) { return Err(format!("{}: {why}", path.display())); }
    if data.len() as u64 > MAX_FILE { return Err(format!("{}: larger than {MAX_FILE} bytes", path.display())); }
    let text = String::from_utf8(data).map_err(|_| format!("{}: not UTF-8", path.display()))?;
    parse(&text).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

static CURRENT: OnceLock<Settings> = OnceLock::new();

/// This process's settings, read at the first call (before any
/// confinement): a missing file gives the defaults, a bad one the defaults
/// with a warning, so a broken file never keeps a program from starting
/// (a newer Warpine's does, in `start::take_settings`: ADR-0252).
/// Its `values` reach their readers as variables (`start.rs`); its drives
/// and packages are taken from here.
pub fn current() -> &'static Settings {
    CURRENT.get_or_init(|| find().unwrap_or_else(|e| {
        log::warn!("[settings] {e}; using the defaults");
        Settings::default()
    }))
}

/// The settings that hold for this process: the file's, or what its
/// parent passed it where the file is out of its reach.
fn find() -> Result<Settings, String> {
    let passed = |name: &str| std::env::var(name).ok().map(|t| file::parse(&t).unwrap_or_else(|e| {
        log::warn!("[settings] {name}: {e}; using the defaults");
        Settings::default()
    }));
    if crate::namespace::inside() { return Ok(passed(PASSED_DRIVES_ENV).unwrap_or_default()); }
    let Some(path) = file_path() else { return Ok(Settings::default()) };
    if out_of_reach(&path) && let Some(settings) = passed(PASSED_SETTINGS_ENV) { return Ok(settings); }
    let Some((settings, left_out)) = read_with(&path, file::parse_known)? else { return Ok(Settings::default()) };
    for why in left_out { log::warn!("[settings] {}: {why}; left out", path.display()); }
    Ok(settings)
}

/// Whether this process may not open the file at `path` (a program a
/// confined one started).
fn out_of_reach(path: &Path) -> bool {
    std::fs::File::open(path).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
}

/// Pass this process's settings to the program `cmd` starts, which may not
/// read the file: without them it had no drive but C (found 2026-12-23).
/// A package's process inside its namespaces passes on by inheriting what
/// its anchor gave it.
pub fn pass_to_child(cmd: &mut std::process::Command) {
    let text = file::render(current());
    if text.len() > MAX_PASSED { log::warn!("[settings] {} bytes are too many to pass on: a program started from here has the defaults", text.len()); }
    if crate::namespace::inside() || text.len() > MAX_PASSED { cmd.env_remove(PASSED_SETTINGS_ENV); } else { cmd.env(PASSED_SETTINGS_ENV, text); }
}

/// The reservation area of a WE program's memory past 4 GB, in bytes:
/// `WARPINE_HIGH_MEMORY_AREA` (`value`), else `default`; a value that is
/// no size is told and left out.
pub fn high_memory_area(value: Option<&str>, default: u64) -> u64 {
    let gb = match value {
        Some(v) => file::parse_area(v).or_else(|| {
            log::warn!("[settings] {HIGH_MEMORY_AREA_ENV}={v}: not gigabytes as 64G, {} to {}", file::MIN_AREA_GB, file::MAX_AREA_GB);
            None
        }),
        None => None,
    };
    gb.map_or(default, |gb| u64::from(gb) << 30)
}

/// How much memory may lie behind that area, in bytes:
/// `WARPINE_HIGH_MEMORY_FRAMES` (`value`), else `default`. More than the default only as far as `room` holds it, what
/// the session's memory limit (ADR-0116), a tighter cgroup and the
/// machine's memory leave one program (`cgroup::memory_bound`): a commit
/// is a promise, and memory past those would end programs when touched.
pub fn high_memory_frames(value: Option<&str>, default: u64, room: Option<u64>) -> u64 {
    let gb = match value {
        Some(v) => file::parse_frames(v).or_else(|| {
            log::warn!("[settings] {HIGH_MEMORY_FRAMES_ENV}={v}: not gigabytes as 8G, {} to {}", file::MIN_FRAMES_GB, file::MAX_FRAMES_GB);
            None
        }),
        None => None,
    };
    let Some(want) = gb.map(|gb| u64::from(gb) << 30) else { return default };
    let most = room.map_or(u64::MAX, |room| room.max(default));
    if want > most {
        log::warn!("[settings] high-memory frames: {} GB asked for, {} MB given: no more fits the session's memory limit ({} raises it) and the machine's memory",
                   want >> 30, most >> 20, crate::cgroup::MEMORY_MAX_ENV);
    }
    want.min(most)
}

/// What a process run again inside a package's namespaces (ADR-0169)
/// cannot read itself, the file being outside them: the drives its grants
/// lie on (`held`: the host paths it holds; code review 2026-12-17: a
/// grant on D: gave it nothing), as a settings file's text. The file's
/// other settings are variables already (`start.rs`), which it inherits.
pub fn pass_to(cmd: &mut std::process::Command, held: &[&Path]) {
    let s = current();
    cmd.env_remove(PASSED_DRIVES_ENV);
    cmd.env_remove(PASSED_SETTINGS_ENV);
    let drives = drives_of(s, held);
    // The overrides too (ADR-0211 decision 4): the process inside narrows
    // its own grants by them, as this one did for its namespaces.
    if !drives.is_empty() || !s.packages.is_empty() {
        cmd.env(PASSED_DRIVES_ENV, file::render(&Settings { drives, packages: s.packages.clone(), ..Settings::default() }));
    }
}

/// The drives of `s` that hold one of the host paths `held`.
fn drives_of(s: &Settings, held: &[&Path]) -> std::collections::BTreeMap<u8, DriveSetting> {
    s.drives.iter().filter(|(_, d)| {
        let Ok(dir) = Path::new(&d.path).canonicalize() else { return false };
        held.iter().any(|h| h.starts_with(&dir))
    }).map(|(&i, d)| (i, d.clone())).collect()
}

/// Whether host directory `a` is `b` or inside it, or `b` inside `a`.
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The drives the settings map that may be mounted, with their canonical
/// directories: those that exist, are directories, and overlap neither
/// drive C (`drive_c`) nor an earlier drive (refused with a warning, so a
/// hand-edited file cannot give one host folder two drives).
pub fn usable_drives<'a>(settings: &'a Settings, drive_c: &Path) -> Vec<(u8, PathBuf, &'a DriveSetting)> {
    let c = drive_c.canonicalize().unwrap_or_else(|_| drive_c.to_path_buf());
    let mut taken = vec![c];
    let mut out = Vec::new();
    for (&drive, d) in &settings.drives {
        let letter = file::letter(drive);
        let Ok(dir) = Path::new(&d.path).canonicalize() else {
            log::warn!("[settings] drive {letter}: {} does not exist; not mounted", d.path);
            continue;
        };
        if !dir.is_dir() {
            log::warn!("[settings] drive {letter}: {} is not a directory; not mounted", d.path);
            continue;
        }
        if taken.iter().any(|t| overlaps(&dir, t)) {
            log::warn!("[settings] drive {letter}: {} overlaps another drive; not mounted", d.path);
            continue;
        }
        if let Some(why) = warpines_own(&dir) {
            log::warn!("[settings] drive {letter}: {} {why}; not mounted", d.path);
            continue;
        }
        taken.push(dir.clone());
        out.push((drive, dir, d));
    }
    out
}

/// Why no drive may be mapped to host folder `dir` (canonical), if so: it
/// holds one of Warpine's own, or is inside one that programs must not
/// share: the crash reports', which every package may write in, the
/// packages' keys and allowed grants, or the engines' words (ADR-0227).
fn warpines_own(dir: &Path) -> Option<String> {
    if let Some(k) = kept_from_guests().iter().find(|k| k.starts_with(dir)) {
        return Some(format!("holds Warpine's own {}", k.display()));
    }
    let crash = crate::loader::crash_dump::crash_dir();
    crate::input::learned::dir_beside(&crash).into_iter()
        .chain(crate::permission_store::dir_beside(&crash)).chain(crate::loader::vfs_package::package_keys_dir()).chain([crash]).filter(|k| k.is_absolute())
        .map(|k| crate::loader::vfs::canonical_as_far_as_exists(&k)).find(|k| dir.starts_with(k))
        .map(|k| format!("is inside Warpine's own {}", k.display()))
}

/// Warpine's own host folders, which no drive may hold (a drive inside
/// one, where [`warpines_own`] allows it, gives its guests only that folder; code
/// review 2026-12-16: a drive is granted read-write to its guests, which
/// could then rewrite these settings, so map any host folder at the next
/// start, or the package keys and the session's sockets): this file's
/// folder, the state folder (crash dumps), the package keys, the grants
/// allowed and the engines' words beside it, and the session's runtime folder.
fn kept_from_guests() -> Vec<PathBuf> {
    let mut kept: Vec<PathBuf> = Vec::new();
    if let Some(dir) = file_path().as_deref().and_then(Path::parent) { kept.push(dir.to_path_buf()); }
    kept.push(crate::loader::crash_dump::crash_dir());
    if let Some(keys) = crate::loader::vfs_package::package_keys_dir() { kept.push(keys); }
    kept.extend(crate::permission_store::dir_beside(&crate::loader::crash_dump::crash_dir()));
    kept.extend(crate::input::learned::dir_beside(&crate::loader::crash_dump::crash_dir()));
    if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR") { kept.push(PathBuf::from(run)); }
    kept.into_iter().filter(|p| p.is_absolute()).map(|p| crate::loader::vfs::canonical_as_far_as_exists(&p)).collect()
}

/// Write `settings` to `path` whole: a temporary file beside it, renamed.
/// Nothing is written that [`read`] would refuse (a string the reader finds
/// too long, say): every setting would be lost at the next start.
pub fn write(path: &Path, settings: &Settings) -> Result<(), String> {
    let text = file::render(settings);
    if text.len() as u64 > MAX_FILE { return Err(format!("{}: not written, larger than {MAX_FILE} bytes", path.display())); }
    match file::parse(&text) {
        Ok(back) if back == *settings => {}
        Ok(_) => return Err(format!("{}: not written, it would read back otherwise", path.display())),
        Err(why) => return Err(format!("{}: not written: {why}", path.display())),
    }
    let dir = path.parent().ok_or("the settings file has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = path.with_extension(format!("toml.{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// A change `warpine --settings` makes.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    MapDrive { drive: u8, dir: PathBuf, label: Option<String>, read_only: bool },
    UnmapDrive(u8),
    /// A setting of the table, by its key.
    Set(&'static str, Value),
    Unset(&'static str),
    /// A package's override (ADR-0211 decision 4): `grant` denied or
    /// allowed to package `id`, or taken out of both lists (and, a file,
    /// out of what the user granted it through the file portal).
    DenyGrant { id: String, grant: String },
    AllowGrant { id: String, grant: String },
    ForgetGrant { id: String, grant: String },
}

const USAGE: &str = "usage: warpine --settings [set KEY VALUE | unset KEY | map-drive D: DIR [--read-only] [--label NAME] | unmap-drive D: \
                     | desktop-size WxH|default | sound on|off | high-memory-area NG|default | high-memory-frames NG|default \
                     | deny-grant ID GRANT | allow-grant ID GRANT | forget-grant ID GRANT]\n\
                     a KEY: desktop.scale and the others `warpine --settings` lists\n\
                     a GRANT: sound, network[:loopback|client|server], or a place (documents, D:\\DATA, D:) with :ro or :rw";

/// Commands of their own for some settings, and the keys they change.
const WORDS: [(&str, &str); 4] = [("desktop-size", "desktop.size"), ("sound", "sound.enabled"),
                                  ("high-memory-area", "high-memory.area"), ("high-memory-frames", "high-memory.frames")];

/// The setting `key` names, if the file may keep it.
fn setting(key: &str) -> Result<&'static table::Setting, String> {
    match table::by_key(key).or_else(|| table::by_option(key)) {
        Some(s) if s.kept() => Ok(s),
        Some(s) => Err(format!("{}: set for one run only, with `warpine --{} {} PROGRAM`", s.option, s.option, s.kind.placeholder())),
        None => Err(format!("{key}: no such setting (`warpine --settings` lists them)")),
    }
}

/// Parse `warpine --settings`'s arguments (after the switch): `Ok(None)`
/// shows the settings.
pub fn parse_command(args: &[String]) -> Result<Option<Change>, String> {
    let bad = |why: &str| Err(format!("{why}\n{USAGE}"));
    let drive = |s: &str| file::drive_of_letter(s).ok_or_else(|| format!("{s}: not a drive from D: to Z:\n{USAGE}"));
    match args {
        [] => Ok(None),
        [cmd, d, dir, rest @ ..] if cmd == "map-drive" => {
            let drive = drive(d)?;
            let (mut label, mut read_only) = (None, false);
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--read-only" => read_only = true,
                    "--label" => {
                        let Some(l) = it.next().filter(|l| file::is_label(l)) else { return bad("--label needs a volume label of 1 to 11 characters") };
                        label = Some(l.clone());
                    }
                    other => return bad(&format!("{other}: not an option of map-drive")),
                }
            }
            Ok(Some(Change::MapDrive { drive, dir: PathBuf::from(dir), label, read_only }))
        }
        [cmd, d] if cmd == "unmap-drive" => Ok(Some(Change::UnmapDrive(drive(d)?))),
        [cmd, key, value] if cmd == "set" => match (setting(key)?.kind.read(value), setting(key)?) {
            (Some(value), s) => Ok(Some(Change::Set(s.key, value))),
            (None, s) => bad(&format!("{value}: {} takes {}", s.key, s.kind.takes())),
        },
        [cmd, key] if cmd == "unset" => Ok(Some(Change::Unset(setting(key)?.key))),
        // The words ADR-0204 and 0210 gave some of them first.
        [cmd, value] if let Some((_, key)) = WORDS.iter().find(|(word, _)| cmd == word) => {
            let args = if value == "default" { vec!["unset".into(), key.to_string()] } else { vec!["set".into(), key.to_string(), value.clone()] };
            parse_command(&args)
        }
        [cmd, id, grant] if matches!(cmd.as_str(), "deny-grant" | "allow-grant" | "forget-grant") => {
            if crate::wap::manifest::check_id(id).is_err() { return bad(&format!("{id}: not a package ID")); }
            let (id, grant) = (id.clone(), grant.clone());
            let deny = cmd != "allow-grant";
            // Forgotten as written: an entry no longer understood goes too.
            if cmd != "forget-grant" && let Err(why) = file::parse_grant(&grant, deny) { return bad(&format!("{grant}: {why}")); }
            Ok(Some(match cmd.as_str() {
                "deny-grant" => Change::DenyGrant { id, grant },
                "allow-grant" => Change::AllowGrant { id, grant },
                _ => Change::ForgetGrant { id, grant },
            }))
        }
        _ => bad("unknown settings command"),
    }
}

/// Apply `change` to `settings`, checking a drive's directory against
/// drive C (`drive_c`) and the other drives.
pub fn apply(settings: &mut Settings, change: Change, drive_c: &Path) -> Result<String, String> {
    Ok(match change {
        Change::MapDrive { drive, dir, label, read_only } => {
            let dir = dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?;
            if !dir.is_dir() { return Err(format!("{}: not a directory", dir.display())); }
            let text = dir.to_str().filter(|t| file::is_host_dir(t))
                .ok_or_else(|| format!("{}: not a directory a drive can map", dir.display()))?.to_string();
            let mut others = settings.clone();
            others.drives.remove(&drive);
            let c = drive_c.canonicalize().unwrap_or_else(|_| drive_c.to_path_buf());
            if overlaps(&dir, &c) { return Err(format!("{}: drive C's folder, or inside or around it", dir.display())); }
            if let Some(why) = warpines_own(&dir) { return Err(format!("{}: {why}", dir.display())); }
            if let Some((d, _)) = others.drives.iter().find(|(_, o)| overlaps(&dir, Path::new(&o.path))) {
                return Err(format!("{}: drive {}:'s folder, or inside or around it", dir.display(), file::letter(*d)));
            }
            settings.drives.insert(drive, DriveSetting { path: text.clone(), label, read_only });
            format!("drive {}: maps {text}{}", file::letter(drive), if read_only { ", read-only" } else { "" })
        }
        Change::UnmapDrive(drive) => match settings.drives.remove(&drive) {
            Some(_) => format!("drive {}: unmapped", file::letter(drive)),
            None => return Err(format!("drive {}: is not mapped", file::letter(drive))),
        },
        Change::Set(key, value) => {
            let said = format!("{key} is {} from the next {} started on the host", table::text(&value), starts(key));
            settings.values.insert(key, value);
            said
        }
        Change::Unset(key) => match settings.values.remove(key) {
            Some(_) => format!("{key} is the default again from the next {} started on the host", starts(key)),
            None => format!("{key} was not set"),
        },
        Change::DenyGrant { id, grant } | Change::AllowGrant { id, grant } if !settings.packages.contains_key(&id)
            && settings.packages.len() >= file::MAX_OVERRIDES => {
            return Err(format!("{id}: {grant} not added, the file overrides {} packages already", file::MAX_OVERRIDES));
        }
        Change::DenyGrant { id, grant } => {
            let o = settings.packages.entry(id.clone()).or_default();
            add_entry(&mut o.deny, &grant)?;
            format!("{id}: {grant} is denied from its next start")
        }
        Change::AllowGrant { id, grant } => {
            let o = settings.packages.entry(id.clone()).or_default();
            add_entry(&mut o.allow, &grant)?;
            format!("{id}: {grant} is allowed from its next start{}",
                    if o.deny.is_empty() { "" } else { " (what is denied stays denied)" })
        }
        Change::ForgetGrant { id, grant } => {
            let before = settings.packages.get(&id).map_or(0, |o| o.deny.len() + o.allow.len());
            if let Some(o) = settings.packages.get_mut(&id) {
                o.deny.retain(|e| !e.eq_ignore_ascii_case(&grant));
                o.allow.retain(|e| !e.eq_ignore_ascii_case(&grant));
                if *o == file::PackageOverride::default() { settings.packages.remove(&id); }
            }
            let after = settings.packages.get(&id).map_or(0, |o| o.deny.len() + o.allow.len());
            // A file the user granted it through the portal goes too.
            let stored = crate::permission_store::dir_beside(&crate::loader::crash_dump::crash_dir())
                .filter(|_| crate::permission_store::is_file_path(&grant))
                .map_or(Ok(false), |dir| crate::permission_store::update(&dir, &id, |s| s.take(&grant)));
            // The override goes even where the files granted cannot be read.
            let stored = match stored {
                Err(e) if before != after => return Ok(format!("{id}: the override {grant} is forgotten; the files granted to it are not looked at ({e})")),
                stored => stored?,
            };
            match (before != after, stored) {
                (false, false) => return Err(format!("{id}: {grant} is neither an override nor a file granted to it")),
                (true, false) => format!("{id}: the override {grant} is forgotten"),
                (false, true) => format!("{id}: the file {grant} is no longer granted to it"),
                (true, true) => format!("{id}: the override {grant} is forgotten, and the file is no longer granted to it"),
            }
        }
    })
}

/// What has to start for a change of setting `key` to be seen.
fn starts(key: &str) -> &'static str {
    if table::by_key(key).is_some_and(|s| s.scope == table::Scope::Session) { "session" } else { "program" }
}

/// Add `grant` to an override's list, once.
fn add_entry(list: &mut Vec<String>, grant: &str) -> Result<(), String> {
    if list.iter().any(|e| e.eq_ignore_ascii_case(grant)) { return Ok(()); }
    if list.len() >= file::MAX_OVERRIDE_ENTRIES { return Err(format!("{grant}: the list holds {} entries already", file::MAX_OVERRIDE_ENTRIES)); }
    list.push(grant.to_string());
    Ok(())
}

/// The settings as `warpine --settings` shows them: each with its value
/// and where that comes from, the environment (`env`) before the file.
pub fn describe(settings: &Settings, path: &Path, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = format!("settings file: {}\n", path.display());
    out.push_str("drive C: Warpine's own drive C\n");
    for (drive, d) in &settings.drives {
        out.push_str(&format!("drive {}: {}{}{}\n", file::letter(*drive), d.path,
            d.label.as_ref().map(|l| format!(", label {l}")).unwrap_or_default(),
            if d.read_only { ", read-only" } else { "" }));
    }
    for s in table::SETTINGS.iter().filter(|s| s.kept()) {
        let given: Vec<String> = s.variables().iter().filter_map(|v| env(v).map(|x| format!("{v}={x}"))).collect();
        out.push_str(&match settings.values.get(s.key) {
            _ if !given.is_empty() => format!("{} = {} (the environment)\n", s.key, given.join(" ")),
            Some(v) => format!("{} = {} (the file)\n", s.key, table::text(v)),
            None => format!("{}: {} (not set)\n", s.key, s.default),
        });
    }
    for (id, o) in &settings.packages {
        for d in &o.deny { out.push_str(&format!("package {id}: deny {d}\n")); }
        for a in &o.allow { out.push_str(&format!("package {id}: allow {a}\n")); }
    }
    out
}

/// Whether the file at `path` has comments but for Warpine's own, which
/// writing it leaves out.
fn has_comments(path: &Path) -> bool {
    // A `#` outside a string, `"` or `'` around it.
    let commented = |line: &str| {
        let (mut quote, mut escaped) = (None, false);
        for c in line.chars() {
            match (quote, c) {
                _ if escaped => escaped = false,
                (Some('"'), '\\') => escaped = true,
                (Some(q), c) if c == q => quote = None,
                (None, '"' | '\'') => quote = Some(c),
                (None, '#') => return true,
                _ => {}
            }
        }
        false
    };
    std::fs::read_to_string(path).is_ok_and(|t| t.lines().any(|l| l != file::HEADER && commented(l)))
}

/// `warpine --settings [...]`: the exit code.
pub fn run_command(args: &[String], drive_c: &Path) -> i32 {
    let Some(path) = file_path() else {
        eprintln!("warpine: no configuration folder (set XDG_CONFIG_HOME or HOME)");
        return 1;
    };
    let change = match parse_command(args) {
        Ok(c) => c,
        Err(e) => { eprintln!("{e}"); return 2; }
    };
    let mut settings = match read(&path) {
        Ok(s) => s.unwrap_or_default(),
        // A broken file is shown, not overwritten.
        Err(e) => { eprintln!("warpine: {e}"); return 1; }
    };
    let Some(change) = change else {
        print!("{}", describe(&settings, &path, &|n| std::env::var(n).ok()));
        return 0;
    };
    let comments = has_comments(&path);
    match apply(&mut settings, change, drive_c).and_then(|said| write(&path, &settings).map(|()| said)) {
        Ok(said) => {
            println!("{said}");
            if comments { println!("the file's comments are gone: Warpine writes it whole"); }
            0
        }
        Err(e) => { eprintln!("warpine: {e}"); 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> { s.split_whitespace().map(str::to_string).collect() }

    /// Full review 2026-12-17: read through its bound, never whole.
    #[test]
    fn a_settings_file_past_its_bound_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        assert_eq!(read(&file), Ok(None), "no file");
        std::fs::write(&file, vec![b'#'; MAX_FILE as usize + 1]).unwrap();
        assert!(read(&file).unwrap_err().contains("larger than"));
        std::fs::write(&file, vec![b'#'; MAX_FILE as usize]).unwrap();
        assert!(read(&file).is_ok(), "at the bound");
    }

    fn shown(s: &Settings) -> String { describe(s, Path::new("/x/settings.toml"), &|_| None) }

    /// The area's size: the variable's value, a bad one left out; the
    /// change is kept in the settings and shown.
    #[test]
    fn the_high_memory_area_comes_from_the_variable_or_the_default() {
        const DEFAULT: u64 = 64 << 30;
        assert_eq!(high_memory_area(None, DEFAULT), DEFAULT, "unit tests read no file");
        assert_eq!(high_memory_area(Some("128G"), DEFAULT), 128 << 30);
        assert_eq!(high_memory_area(Some("2G"), DEFAULT), 2 << 30);
        assert_eq!(high_memory_area(Some("huge"), DEFAULT), DEFAULT);
        assert_eq!(high_memory_area(Some("4096G"), DEFAULT), DEFAULT);
        let mut s = Settings::default();
        let mut run = |c: &str| apply(&mut s, parse_command(&args(c)).unwrap().unwrap(), Path::new("/nonexistent")).map(|said| (said, shown(&s))).unwrap();
        let (said, all) = run("high-memory-area 256G");
        assert!(said.contains("256G from the next program") && all.contains("high-memory.area = 256G (the file)\n"), "{said}\n{all}");
        assert!(run("high-memory-area default").1.contains("high-memory.area: 64G (not set)\n"));
    }

    /// The memory behind it: as the area's size, and no more than the
    /// session's limit has room for, but never less than the default for it.
    #[test]
    fn the_high_memory_frames_stay_within_the_sessions_limit() {
        const GB: u64 = 1 << 30;
        let frames = |v: Option<&str>, room: Option<u64>| high_memory_frames(v, 3 * GB, room);
        assert_eq!(frames(None, None), 3 * GB);
        assert_eq!(frames(None, Some(GB)), 3 * GB, "the default as it always was");
        assert_eq!(frames(Some("8G"), None), 8 * GB, "a session without a limit");
        assert_eq!(frames(Some("8G"), Some(5 * GB)), 5 * GB);
        assert_eq!(frames(Some("8G"), Some(GB)), 3 * GB);
        assert_eq!(frames(Some("1G"), Some(5 * GB)), GB, "less may be asked for");
        assert_eq!((frames(Some("513G"), None), frames(Some("much"), None)), (3 * GB, 3 * GB));
    }

    #[test]
    fn the_commands_parse() {
        assert_eq!(parse_command(&[]).unwrap(), None);
        assert_eq!(parse_command(&args("map-drive e: /srv --read-only --label DATA")).unwrap(),
                   Some(Change::MapDrive { drive: 4, dir: "/srv".into(), label: Some("DATA".into()), read_only: true }));
        assert_eq!(parse_command(&args("unmap-drive Z:")).unwrap(), Some(Change::UnmapDrive(25)));
        let set = |key, v: Value| Some(Change::Set(key, v));
        for (command, change) in [
            ("desktop-size 1280x800", set("desktop.size", Value::Str("1280x800".into()))),
            ("set desktop.size 1280x800", set("desktop.size", Value::Str("1280x800".into()))),
            ("desktop-size default", Some(Change::Unset("desktop.size"))),
            ("unset desktop.size", Some(Change::Unset("desktop.size"))),
            ("sound off", set("sound.enabled", Value::Bool(false))),
            ("high-memory-area 128G", set("high-memory.area", Value::Str("128G".into()))),
            ("high-memory-frames default", Some(Change::Unset("high-memory.frames"))),
            ("set desktop.scale 1.5", set("desktop.scale", Value::Num("1.5".into()))),
            // An option's name will do too.
            ("set country 81", set("locale.country", Value::Num("81".into()))),
            ("set fonts.directories /a:/b", set("fonts.directories", Value::Array(vec!["/a".into(), "/b".into()]))),
        ] {
            assert_eq!(parse_command(&args(command)).unwrap(), change, "{command}");
        }
        let kept_out = parse_command(&args("set protection.sandbox off")).unwrap_err();
        assert!(kept_out.contains("one run only, with `warpine --sandbox on|off PROGRAM`"), "{kept_out}");
        for bad in ["map-drive C: /srv", "map-drive D: /srv --write", "desktop-size 10x10", "sound maybe", "volume 3",
                    "high-memory-area 1024G", "high-memory-area 64", "high-memory-frames 513G", "high-memory-frames 8",
                    "set desktop.scale 9", "set desktop.colour red", "unset nx", "set sound.enabled"] {
            assert!(parse_command(&args(bad)).is_err(), "{bad}");
        }
    }

    /// A package's overrides (ADR-0211 decision 4): added once, shown,
    /// and forgotten; a word that is no grant is refused before the file
    /// is touched.
    #[test]
    fn a_package_s_grants_are_denied_allowed_and_forgotten() {
        let c = Path::new("/nonexistent-drive-c");
        let change = |s: &str| parse_command(&args(s)).expect(s).expect("a change");
        assert_eq!(change("deny-grant org.example.app network"),
                   Change::DenyGrant { id: "org.example.app".into(), grant: "network".into() });
        for bad in ["deny-grant org.example.app", "deny-grant no/id sound", "allow-grant org.example.app network",
                    "allow-grant org.example.app C:\\OS2", "deny-grant org.example.app documents:create"] {
            assert!(parse_command(&args(bad)).is_err(), "{bad}");
        }
        let mut s = Settings::default();
        for cmd in ["deny-grant org.example.app network", "deny-grant org.example.app network", "deny-grant org.example.app documents",
                    "allow-grant org.example.app D:\\DATA:rw"] {
            apply(&mut s, change(cmd), c).expect(cmd);
        }
        let o = &s.packages["org.example.app"];
        assert_eq!((o.deny.as_slice(), o.allow.as_slice()), (&["network".to_string(), "documents".into()][..], &["D:\\DATA:rw".to_string()][..]));
        let shown = shown(&s);
        assert!(shown.contains("package org.example.app: deny documents\n") && shown.contains("package org.example.app: allow D:\\DATA:rw\n"), "{shown}");
        assert_eq!(file::parse(&file::render(&s)).unwrap(), s);
        for cmd in ["forget-grant org.example.app network", "forget-grant org.example.app documents", "forget-grant org.example.app D:\\DATA:rw"] {
            apply(&mut s, change(cmd), c).expect(cmd);
        }
        assert!(s.packages.is_empty(), "an emptied override leaves no table");
        assert!(apply(&mut s, change("forget-grant org.example.app sound"), c).unwrap_err().contains("neither"));
    }

    /// Each setting is shown with where it comes from; comments the next
    /// write drops are noticed, Warpine's own first line is none.
    #[test]
    fn a_setting_is_shown_with_its_source() {
        let s = file::parse("[desktop]\nscale = 1.5\n[sound]\nenabled = false\n").unwrap();
        let env = |n: &str| (n == "WARPINE_SCALE").then(|| "2".to_string());
        let text = describe(&s, Path::new("/x"), &env);
        for line in ["desktop.scale = WARPINE_SCALE=2 (the environment)\n", "sound.enabled = off (the file)\n", "desktop.size: 1024x768 (not set)\n"] {
            assert!(text.contains(line), "{line}{text}");
        }
        assert!(!text.contains("sandbox"), "one run's own are no part of the file");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        write(&path, &s).unwrap();
        assert!(!has_comments(&path));
        std::fs::write(&path, "[desktop]\n# mine\nscale = 2\n").unwrap();
        assert!(has_comments(&path));
        std::fs::write(&path, "[desktop]\nscale = 2  # for the laptop\n").unwrap();
        assert!(has_comments(&path));
        std::fs::write(&path, "[drive-D]\npath = \"/a \\\"# b\"\nlabel = 'c # d'\n").unwrap();
        assert!(!has_comments(&path), "within a string");
    }

    /// Code review 2026-12-23: a value the reader refuses would lose every
    /// setting at the next start.
    #[test]
    fn a_file_that_would_not_be_read_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let mut s = file::parse("[sound]\nenabled = false\n").unwrap();
        write(&path, &s).unwrap();
        s.values.insert("log.level", Value::Str(vec!["warpine::loader=debug"; 60].join(",")));
        assert!(write(&path, &s).unwrap_err().contains("not written"));
        assert_eq!(read(&path).unwrap().unwrap().values.len(), 1, "the old one stands");
    }

    #[test]
    fn a_drive_is_mapped_written_and_read_back() {
        let root = tempfile::tempdir().unwrap();
        let (c, d, inner) = (root.path().join("c"), root.path().join("d"), root.path().join("d/inner"));
        for p in [&c, &inner] { std::fs::create_dir_all(p).unwrap(); }
        let file = root.path().join("cfg/settings.toml");
        let mut s = Settings::default();
        apply(&mut s, Change::MapDrive { drive: 3, dir: d.clone(), label: None, read_only: true }, &c).unwrap();
        apply(&mut s, Change::Set("sound.enabled", Value::Bool(false)), &c).unwrap();
        write(&file, &s).unwrap();
        assert_eq!(read(&file).unwrap(), Some(s.clone()));
        // A folder inside another drive's, or drive C's, is refused.
        assert!(apply(&mut s, Change::MapDrive { drive: 4, dir: inner, label: None, read_only: false }, &c).is_err());
        assert!(apply(&mut s, Change::MapDrive { drive: 4, dir: c.clone(), label: None, read_only: false }, &c).is_err());
        // Mapping D: again replaces it.
        apply(&mut s, Change::MapDrive { drive: 3, dir: d.join("inner"), label: None, read_only: false }, &c).unwrap();
        assert_eq!(usable_drives(&s, &c).len(), 1);
        apply(&mut s, Change::UnmapDrive(3), &c).unwrap();
        assert!(apply(&mut s, Change::UnmapDrive(3), &c).is_err(), "not mapped");
        assert_eq!(read(&root.path().join("none.toml")).unwrap(), None, "no file: none");
    }

    /// Code review 2026-12-16: no drive holds Warpine's own
    /// host folders (the state folder under the home folder, the session's
    /// runtime folder), which its guests could otherwise write.
    #[test]
    fn a_drive_over_warpine_s_own_folders_is_refused() {
        // A drive C outside both (the temporary folders may lie in the
        // home folder).
        let c = PathBuf::from("/nonexistent-warpine-drive-c");
        let mut s = Settings::default();
        let mut refused = Vec::new();
        for var in ["HOME", "XDG_RUNTIME_DIR"] {
            let Some(dir) = std::env::var_os(var).map(PathBuf::from).filter(|d| d.is_dir()) else { continue };
            let r = apply(&mut s, Change::MapDrive { drive: 3, dir: dir.clone(), label: None, read_only: false }, &c);
            assert!(r.as_ref().is_err_and(|e| e.contains("Warpine's own")), "{var}: {r:?}");
            refused.push(dir);
        }
        // A hand-edited file mapping them: not mounted either.
        let text: String = refused.iter().enumerate()
            .map(|(i, d)| format!("[drive-{}]\npath = \"{}\"\n", (b'D' + i as u8) as char, d.display())).collect();
        if !text.is_empty() { assert!(usable_drives(&file::parse(&text).unwrap(), &c).is_empty()); }
    }

    #[test]
    fn a_hand_edited_overlap_or_missing_folder_is_not_mounted() {
        let root = tempfile::tempdir().unwrap();
        let c = root.path().join("c");
        std::fs::create_dir_all(c.join("os2")).unwrap();
        std::fs::create_dir_all(root.path().join("e")).unwrap();
        let s = file::parse(&format!("[drive-D]\npath = \"{}\"\n[drive-E]\npath = \"{}\"\n[drive-F]\npath = \"{}\"\n",
            c.join("os2").display(), root.path().join("e").display(), root.path().join("gone").display())).unwrap();
        let usable = usable_drives(&s, &c);
        assert_eq!(usable.iter().map(|u| u.0).collect::<Vec<_>>(), vec![4], "only E: (D: is inside C:, F: is missing)");
    }

    /// Code review 2026-12-17: a package's process is told only of the
    /// drives its grants lie on, read-only ones as such.
    #[test]
    fn a_package_is_told_of_its_grants_drives_alone() {
        let root = tempfile::tempdir().unwrap();
        for d in ["d/docs", "e"] { std::fs::create_dir_all(root.path().join(d)).unwrap(); }
        let dir = |d: &str| root.path().canonicalize().unwrap().join(d);
        let s = file::parse(&format!("[drive-D]\npath = \"{}\"\nread-only = true\n[drive-E]\npath = \"{}\"\n",
                                     dir("d").display(), dir("e").display())).unwrap();
        assert_eq!(s.drives.len(), 2);
        let docs = dir("d/docs");
        let got = drives_of(&s, &[&docs]);
        assert_eq!(got.keys().copied().collect::<Vec<_>>(), [3]);
        assert!(got[&3].read_only);
        assert!(drives_of(&s, &[&dir("elsewhere")]).is_empty());
        // As it is passed on and read back.
        let passed = file::render(&Settings { drives: got.clone(), ..Settings::default() });
        assert_eq!(file::parse(&passed).unwrap().drives, got);
    }
}
