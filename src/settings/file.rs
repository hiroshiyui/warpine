// SPDX-License-Identifier: GPL-3.0-or-later
//! The host settings file, `$XDG_CONFIG_HOME/warpine/settings.toml`
//! (ADR-0204): its schema over the TOML subset of package manifests
//! (`wap::manifest::parse_document`), and writing it back. Its drives and
//! packages are read here, every other key by the table of settings
//! (`table.rs`, ADR-0225). Pure, so
//! `fuzz/fuzz_targets/host_settings.rs` reads it through `#[path]`.
//!
//! ```toml
//! [settings]
//! format = "1"
//! [drive-D]                 # D to Z
//! path = "/home/me/os2data" # an absolute host directory
//! label = "DATA"            # optional, 1 to 11 characters
//! read-only = true          # optional
//! [desktop]
//! size = "1280x800"
//! [sound]
//! enabled = false
//! [high-memory]
//! area = "128G"             # a WE program's address space past 4 GB
//! frames = "8G"             # how much memory may lie behind it
//! [package-1]               # the user's overrides of one package's grants
//! id = "org.example.app"    # (ADR-0211 decision 4), numbered from 1
//! deny = ["network", "documents"]
//! allow = ["D:\\DATA:rw"]
//! ```
//!
//! Warpine's own (unverified): the file, its schema and its location.

use std::collections::BTreeMap;

use super::manifest::{self, Value};
use super::table::{self, Setting};

/// The settings file's format this Warpine reads and writes.
pub const FORMAT: &str = "1";
/// How the error for a later format ends.
pub const NEWER: &str = "needs a newer Warpine";
/// The longest volume label (`DosQueryFSInfo`'s `FSINFO.vol`).
pub const MAX_LABEL: usize = 11;
/// The smallest and largest desktop sides, in pels.
pub const MIN_DESKTOP_SIDE: u32 = 320;
pub const MAX_DESKTOP_SIDE: u32 = 8192;
/// The smallest and largest reservation area of a WE program's memory
/// past 4 GB, in gigabytes (ADR-0210: the largest is a whole PML4 entry).
pub const MIN_AREA_GB: u32 = 1;
pub const MAX_AREA_GB: u32 = 512;
/// The least and the most memory behind it, in gigabytes (ADR-0210
/// addendum 2026-12-22): the largest area's size (ADR-0242).
pub const MIN_FRAMES_GB: u32 = 1;
pub const MAX_FRAMES_GB: u32 = 512;
/// The longest host path of a drive, in bytes (Linux's `PATH_MAX`).
pub const MAX_HOST_PATH: usize = 4096;

/// A drive the file maps, D to Z.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveSetting {
    /// The host directory: absolute, without `..`.
    pub path: String,
    /// Its volume label; the drive letter when absent.
    pub label: Option<String>,
    pub read_only: bool,
}

/// The file's settings. Absent ones keep Warpine's defaults.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    /// By drive index, 3 (D) to 25 (Z).
    pub drives: BTreeMap<u8, DriveSetting>,
    /// The other settings the file gives, by their key in the table.
    pub values: BTreeMap<&'static str, Value>,
    /// The user's overrides of packages' grants, by package ID (ADR-0211
    /// decision 4).
    pub packages: BTreeMap<String, PackageOverride>,
}

/// The most packages the file overrides, and the most entries of one list.
pub const MAX_OVERRIDES: usize = 256;
pub const MAX_OVERRIDE_ENTRIES: usize = 64;

/// The user's overrides of one package's grants: each entry a grant word
/// ([`parse_grant`]) as the user wrote it. A denial wins over the
/// manifest, over a file kept through the portal, and over `allow`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackageOverride {
    pub deny: Vec<String>,
    pub allow: Vec<String>,
}

/// A grant word of an override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grant {
    /// `network:LEVEL`: allowed, at least that level; denied, that level
    /// and those above it. A bare `network` denies every level.
    Network(manifest::Network),
    /// `sound`, `gpu`: a device of the manifest's `devices`.
    Device(&'static str),
    /// A place as a manifest's `files` names one (a named folder, an OS/2
    /// folder, a drive). Allowed: read-only, or with `:rw` to write too.
    /// Denied: wholly, or with `:rw` only its writing.
    Files { path: String, write: bool },
}

/// Read a grant word, of a `deny` list or an `allow` one.
pub fn parse_grant(entry: &str, deny: bool) -> Result<Grant, String> {
    use manifest::Network;
    if let Some(d) = ["sound", manifest::GPU].into_iter().find(|&d| d == entry) { return Ok(Grant::Device(d)); }
    if entry == "network" {
        return if deny { Ok(Grant::Network(Network::Loopback)) } else { Err("network needs a level: network:loopback, network:client or network:server".into()) };
    }
    if let Some(level) = entry.strip_prefix("network:") {
        return match level {
            "loopback" => Ok(Grant::Network(Network::Loopback)),
            "client" => Ok(Grant::Network(Network::Client)),
            "server" => Ok(Grant::Network(Network::Server)),
            _ => Err(format!("{level:?} is no network level (loopback, client, server)")),
        };
    }
    match manifest::parse_file_grant(entry)? {
        (path, manifest::FileAccess::Read) => Ok(Grant::Files { path, write: false }),
        (path, manifest::FileAccess::Write) => Ok(Grant::Files { path, write: true }),
        (_, manifest::FileAccess::Create) => Err("an override makes no folder: `:ro` or `:rw`".into()),
    }
}

/// A network level's place in their order.
fn rank(n: manifest::Network) -> u8 {
    match n {
        manifest::Network::None => 0,
        manifest::Network::Loopback => 1,
        manifest::Network::Client => 2,
        manifest::Network::Server => 3,
    }
}

fn level(rank: u8) -> manifest::Network {
    match rank {
        0 => manifest::Network::None,
        1 => manifest::Network::Loopback,
        2 => manifest::Network::Client,
        _ => manifest::Network::Server,
    }
}

/// Whether OS/2 path `inner` is `outer` or beneath it, letters' case
/// aside (`D:` holds all of drive D).
pub fn within(inner: &str, outer: &str) -> bool {
    let outer = outer.trim_end_matches('\\');
    inner.len() >= outer.len() && inner.is_char_boundary(outer.len())
        && inner[..outer.len()].eq_ignore_ascii_case(outer)
        && matches!(inner.as_bytes().get(outer.len()), None | Some(b'\\'))
}

/// Whether the override keeps the package from `path`, or from writing it
/// (`write`): a denied place holds it. For the file portal, whose grants
/// are single files.
pub fn denies(o: &PackageOverride, path: &str, write: bool) -> bool {
    o.deny.iter().filter_map(|d| parse_grant(d, true).ok()).any(|g| match g {
        Grant::Files { path: place, write: only_writing } => within(path, &place) && (write || !only_writing),
        _ => false,
    })
}

/// A package's permissions with the user's overrides: what `allow` adds,
/// then what `deny` takes away. Landlock has no rule that takes a folder
/// out of a granted one, so a denied place also drops a grant that holds
/// it: the denial wins, whole.
pub fn apply_override(p: &mut manifest::Permissions, o: &PackageOverride) {
    for g in o.allow.iter().filter_map(|a| parse_grant(a, false).ok()) {
        match g {
            Grant::Network(n) => p.network = level(rank(p.network).max(rank(n))),
            Grant::Device(d) => if !p.devices.iter().any(|x| x == d) { p.devices.push(d.into()) },
            Grant::Files { path, write } => {
                let list = if write { &mut p.write } else { &mut p.read };
                if !list.iter().any(|x| x.eq_ignore_ascii_case(&path)) { list.push(path); }
            }
        }
    }
    for g in o.deny.iter().filter_map(|d| parse_grant(d, true).ok()) {
        match g {
            Grant::Network(n) => p.network = level(rank(p.network).min(rank(n) - 1)),
            Grant::Device(d) => p.devices.retain(|x| x != d),
            Grant::Files { path, write: only_writing } => {
                let touches = |x: &String| within(x, &path) || within(&path, x);
                p.create.retain(|x| !touches(x));
                let (taken, kept): (Vec<String>, Vec<String>) = std::mem::take(&mut p.write).into_iter().partition(touches);
                p.write = kept;
                if only_writing {
                    for x in taken {
                        if !p.read.iter().any(|r| r.eq_ignore_ascii_case(&x)) { p.read.push(x); }
                    }
                } else {
                    p.read.retain(|x| !touches(x));
                }
            }
        }
    }
}

/// A `[package-N]` table's number.
fn package_table(name: &str) -> Option<usize> {
    let digits = name.strip_prefix("package-")?;
    if digits.is_empty() || digits.len() > 4 || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
    digits.parse().ok()
}

/// The first drive the file may map (D:); C: is Warpine's own.
pub const FIRST_DRIVE: u8 = 3;

/// The drive index of a table name `drive-D` (case ignored), D to Z.
pub fn drive_of_table(name: &str) -> Option<u8> {
    let letter = name.strip_prefix("drive-")?;
    drive_of_letter(letter)
}

/// The drive index of `D`, `d` or `D:` (D to Z).
pub fn drive_of_letter(s: &str) -> Option<u8> {
    let s = s.strip_suffix(':').unwrap_or(s);
    let [b] = s.as_bytes() else { return None };
    let i = b.to_ascii_uppercase().checked_sub(b'A')?;
    (FIRST_DRIVE..26).contains(&i).then_some(i)
}

/// The letter of drive `index`.
pub fn letter(index: u8) -> char {
    char::from(b'A' + index)
}

/// Whether `s` is a host directory the file may name: absolute, no `.`
/// or `..` part, no NUL, at most [`MAX_HOST_PATH`] bytes, not `/` itself.
pub fn is_host_dir(s: &str) -> bool {
    s.starts_with('/') && s.len() > 1 && s.len() <= MAX_HOST_PATH && !s.contains('\0')
        && s.split('/').all(|part| part != "." && part != "..")
}

/// Whether `s` is a volume label: 1 to 11 printable ASCII characters none
/// of which a file name refuses.
pub fn is_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_LABEL
        && s.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        && !s.bytes().any(|b| b"\\/:*?\"<>|".contains(&b))
}

/// A desktop size `WxH`, each side within the limits.
pub fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once(['x', 'X'])?;
    let side = |v: &str| v.parse::<u32>().ok().filter(|n| (MIN_DESKTOP_SIDE..=MAX_DESKTOP_SIDE).contains(n));
    Some((side(w)?, side(h)?))
}

/// The error for a later format in the file's first bytes `data`, whatever
/// else they hold (ADR-0252): a later file may be larger, or of more of TOML
/// than is read here. Only a number after this one's is later; anything else
/// is a damaged file.
pub fn later_format(data: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    let own = text.lines().enumerate().skip_while(|(_, l)| l.trim() != "[settings]").skip(1).take_while(|(_, l)| !l.trim_start().starts_with('['));
    own.filter_map(|(n, l)| Some((n + 1, l.trim_start().strip_prefix("format")?.trim_start().strip_prefix('=')?))).find_map(|(n, value)| {
        let value = value.split('#').next()?.trim().trim_matches(['"', '\'']);
        let later = value.parse::<u32>().is_ok_and(|v| v > FORMAT.parse().expect("a number"));
        later.then(|| format!("line {n}: format {value:?} {NEWER}"))
    })
}

/// Parse the settings file, `Err` naming the first problem and its line.
pub fn parse(text: &str) -> Result<Settings, String> { parse_with(text, &mut |why| Err(why)) }

/// The same for a program's start: a table or key that is not known, a later
/// Warpine's most likely, is left out and told in the list, and the rest
/// holds (ADR-0252). Nothing read so may be written back.
pub fn parse_known(text: &str) -> Result<(Settings, Vec<String>), String> {
    let mut left_out = Vec::new();
    let settings = parse_with(text, &mut |why| { left_out.push(why); Ok(()) })?;
    Ok((settings, left_out))
}

/// [`parse`], where `unknown` says what becomes of a table or key that is
/// not known.
fn parse_with(text: &str, unknown: &mut dyn FnMut(String) -> Result<(), String>) -> Result<Settings, String> {
    if let Some(why) = later_format(text.as_bytes()) { return Err(why); }
    // The subset's errors name WAP.TOML: given here by line alone.
    let doc = manifest::parse_document(text).map_err(|e| match e.line {
        0 => e.message,
        line => format!("line {line}: {}", e.message),
    })?;
    let mut settings = Settings::default();
    for (table, keys) in &doc {
        let no_key = |key: &str, line: usize| format!("line {line}: [{table}] has no key {key:?}");
        if table == "settings" {
            for (key, (value, line)) in keys {
                match (key.as_str(), value) {
                    ("format", Value::Str(f)) if f == FORMAT => {}
                    ("format", _) => return Err(format!("line {line}: [settings] format is not {FORMAT:?}")),
                    _ => unknown(no_key(key, *line))?,
                }
            }
        } else if let Some(drive) = drive_of_table(table) {
            let mut path = None;
            let mut label = None;
            let mut read_only = false;
            for (key, (value, line)) in keys {
                match (key.as_str(), value) {
                    ("path", Value::Str(p)) if is_host_dir(p) => path = Some(p.clone()),
                    ("path", _) => return Err(format!("line {line}: [{table}] path is not an absolute host directory")),
                    ("label", Value::Str(l)) if is_label(l) => label = Some(l.clone()),
                    ("label", _) => return Err(format!("line {line}: [{table}] label is not a volume label")),
                    ("read-only", Value::Bool(b)) => read_only = *b,
                    ("read-only", _) => return Err(format!("line {line}: [{table}] read-only is not true or false")),
                    _ => unknown(no_key(key, *line))?,
                }
            }
            let Some(path) = path else { return Err(format!("[{table}] has no path")) };
            settings.drives.insert(drive, DriveSetting { path, label, read_only });
        } else if package_table(table).is_some() {
            let mut id = None;
            let mut over = PackageOverride::default();
            for (key, (value, line)) in keys {
                let deny = key == "deny";
                match (key.as_str(), value) {
                    ("id", Value::Str(i)) if manifest::check_id(i).is_ok() => id = Some(i.clone()),
                    ("id", _) => return Err(format!("line {line}: [{table}] id is not a package ID")),
                    ("deny" | "allow", Value::Array(entries)) => {
                        if entries.len() > MAX_OVERRIDE_ENTRIES {
                            return Err(format!("line {line}: [{table}] {key} has more than {MAX_OVERRIDE_ENTRIES} entries"));
                        }
                        for e in entries {
                            parse_grant(e, deny).map_err(|why| format!("line {line}: [{table}] {key} {e:?}: {why}"))?;
                        }
                        if deny { over.deny = entries.clone() } else { over.allow = entries.clone() }
                    }
                    ("deny" | "allow", _) => return Err(format!("line {line}: [{table}] {key} is not an array")),
                    _ => unknown(no_key(key, *line))?,
                }
            }
            let Some(id) = id else { return Err(format!("[{table}] has no id")) };
            if settings.packages.len() >= MAX_OVERRIDES { return Err(format!("more than {MAX_OVERRIDES} [package-N] tables")); }
            if settings.packages.contains_key(&id) { return Err(format!("[{table}]: package {id} has a table already")); }
            // A table that changes nothing is not kept (nor written back).
            if over != PackageOverride::default() { settings.packages.insert(id, over); }
        } else {
            let own = |s: &&Setting| s.kept() && s.table_and_key().0 == table;
            for (key, (value, line)) in keys {
                let Some(setting) = table::SETTINGS.iter().filter(own).find(|s| s.table_and_key().1 == key) else {
                    // A protection is not switched off for good (ADR-0225
                    // decision 4): the option that does it for a run.
                    if let Some(run) = table::SETTINGS.iter().find(|s| !s.kept() && (s.table_and_key().1 == key || s.option == key)) {
                        return Err(format!("line {line}: {key} is set for one run only, with --{} {}", run.option, run.kind.placeholder()));
                    }
                    unknown(if table::SETTINGS.iter().any(|s| own(&s)) { no_key(key, *line) } else { format!("line {line}: no table [{table}]") })?;
                    continue;
                };
                if !setting.kind.accepts(value) {
                    return Err(format!("line {line}: [{table}] {key} is not {}", in_the_file(setting)));
                }
                settings.values.insert(setting.key, value.clone());
            }
            if keys.is_empty() && !table::SETTINGS.iter().any(|s| own(&s)) { unknown(format!("no table [{table}]"))?; }
        }
    }
    Ok(settings)
}

/// What a setting takes, as the file writes it.
fn in_the_file(setting: &Setting) -> String {
    match setting.kind {
        table::Kind::Bool => "true or false".into(),
        table::Kind::Directories => "an array of absolute directories without a `:`".into(),
        kind => kind.takes(),
    }
}

/// A reservation area's size in gigabytes, from `64G` (or `64g`): digits
/// alone before the letter, [`MIN_AREA_GB`] to [`MAX_AREA_GB`].
pub fn parse_area(s: &str) -> Option<u32> {
    gigabytes(s, MIN_AREA_GB..=MAX_AREA_GB)
}

/// The memory behind it in gigabytes, written alike, [`MIN_FRAMES_GB`] to
/// [`MAX_FRAMES_GB`].
pub fn parse_frames(s: &str) -> Option<u32> {
    gigabytes(s, MIN_FRAMES_GB..=MAX_FRAMES_GB)
}

/// Gigabytes from `64G` or `64g` within `range`.
pub fn gigabytes(s: &str, range: std::ops::RangeInclusive<u32>) -> Option<u32> {
    let digits = s.strip_suffix(['G', 'g'])?;
    if digits.is_empty() || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
    digits.parse().ok().filter(|n| range.contains(n))
}

/// A basic TOML string of `s`.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            // Every control character the subset refuses in a string, C1's
            // too (the fuzz target found U+0080 written raw).
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The first line of a file Warpine writes.
pub const HEADER: &str = "# Warpine's host settings (ADR-0204), written by `warpine --settings`.";

/// The file's text for `settings`, which [`parse`] reads back alike.
pub fn render(settings: &Settings) -> String {
    let mut out = format!("{HEADER}\n");
    out.push_str(&format!("[settings]\nformat = \"{FORMAT}\"\n"));
    for (drive, d) in &settings.drives {
        out.push_str(&format!("\n[drive-{}]\npath = {}\n", letter(*drive), quoted(&d.path)));
        if let Some(l) = &d.label { out.push_str(&format!("label = {}\n", quoted(l))); }
        if d.read_only { out.push_str("read-only = true\n"); }
    }
    let list = |entries: &[String]| entries.iter().map(|e| quoted(e)).collect::<Vec<_>>().join(", ");
    let mut last = "";
    for s in table::SETTINGS {
        let Some(value) = settings.values.get(s.key) else { continue };
        let (table, key) = s.table_and_key();
        if table != last { out.push_str(&format!("\n[{table}]\n")); last = table; }
        out.push_str(&match value {
            Value::Str(v) => format!("{key} = {}\n", quoted(v)),
            Value::Bool(b) => format!("{key} = {b}\n"),
            Value::Num(n) => format!("{key} = {n}\n"),
            Value::Array(a) => format!("{key} = [{}]\n", list(a)),
        });
    }
    for (n, (id, o)) in settings.packages.iter().filter(|(_, o)| **o != PackageOverride::default()).enumerate() {
        out.push_str(&format!("\n[package-{}]\nid = {}\n", n + 1, quoted(id)));
        if !o.deny.is_empty() { out.push_str(&format!("deny = [{}]\n", list(&o.deny))); }
        if !o.allow.is_empty() { out.push_str(&format!("allow = [{}]\n", list(&o.allow))); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_file_parses_and_renders_back_alike() {
        let text = "[settings]\nformat = \"1\"\n[drive-D]\npath = \"/srv/os2 data\"\nlabel = \"DATA\"\nread-only = true\n\
                    [drive-z]\npath = '/tmp/z'\n[desktop]\nsize = \"1280x800\"\n[sound]\nenabled = false\n\
                    [high-memory]\narea = \"128G\"\nframes = \"8g\"\n";
        let s = parse(text).expect("parses");
        assert_eq!((&s.values["high-memory.area"], &s.values["high-memory.frames"]), (&Value::Str("128G".into()), &Value::Str("8g".into())));
        let alone = Settings { values: BTreeMap::from([("high-memory.frames", Value::Str("48G".into()))]), ..Settings::default() };
        assert_eq!(parse(&render(&alone)), Ok(alone), "one key without the other");
        assert_eq!(s.drives[&3], DriveSetting { path: "/srv/os2 data".into(), label: Some("DATA".into()), read_only: true });
        assert_eq!(s.drives[&25].path, "/tmp/z");
        assert_eq!((&s.values["desktop.size"], &s.values["sound.enabled"]), (&Value::Str("1280x800".into()), &Value::Bool(false)));
        assert_eq!(parse(&render(&s)).expect("its rendering parses"), s);
        assert_eq!(parse("").expect("empty"), Settings::default());
    }

    #[test]
    fn what_the_schema_does_not_name_is_refused_with_its_line() {
        for (text, what) in [
            ("[drive-C]\npath = \"/x\"\n", "no table"),
            ("[drive-D]\npath = \"relative\"\n", "absolute"),
            ("[drive-D]\npath = \"/a/../b\"\n", "absolute"),
            ("[drive-D]\npath = \"/\"\n", "absolute"),
            ("[drive-D]\nlabel = \"X\"\n", "no path"),
            ("[drive-D]\npath = \"/x\"\nlabel = \"TWELVE_CHARS\"\n", "volume label"),
            ("[drive-D]\npath = \"/x\"\nlabel = \"A:B\"\n", "volume label"),
            ("[desktop]\nsize = \"100x100\"\n", "WxH"),
            ("[desktop]\nsize = \"wide\"\n", "WxH"),
            ("[sound]\nenabled = \"no\"\n", "line 2: [sound] enabled is not true or false"),
            ("[sound]\nvolume = 3\n", "no key"),
            ("[desktop]\nscale = \"1.5\"\n", "a number from 1 to 4"),
            ("[desktop]\nscale = 9\n", "a number from 1 to 4"),
            ("[desktop]\nscale = 1.\n", "not a number"),
            ("[desktop]\nscale = 01\n", "not a number"),
            ("[locale]\ncountry = -1\n", "expected a string"),
            ("[locale]\ncodepage = 851\n", "a code page"),
            ("[fonts]\ndirectories = [\"/a:/b\"]\n", "without a `:`"),
            // Protections, whatever table they are looked for in.
            ("[protection]\nsandbox = false\n", "one run only, with --sandbox on|off"),
            ("[session]\ncgroup = false\n", "one run only, with --cgroup on|off"),
            ("[sandbox]\nnamespaces = false\n", "one run only"),
            ("[high-memory]\narea = \"0G\"\n", "gigabytes"),
            ("[high-memory]\narea = \"513G\"\n", "gigabytes"),
            ("[high-memory]\narea = \"64\"\n", "gigabytes"),
            ("[high-memory]\narea = \"+64G\"\n", "gigabytes"),
            ("[high-memory]\nframes = \"0G\"\n", "gigabytes"),
            ("[high-memory]\nframes = \"513G\"\n", "gigabytes"),
            ("[high-memory]\nsize = \"64G\"\n", "no key"),
            ("[settings]\nformat = \"2\"\n", "newer Warpine"),
            ("[desktop]\nlater = \"x\"\n[settings]\nformat = \"2\"\n", "newer Warpine"),
            ("[network]\nmode = \"x\"\n", "no table"),
        ] {
            let e = parse(text).expect_err(text);
            assert!(e.contains(what), "{text:?}: {e}");
        }
    }

    /// A later format is known whatever else the file holds, and nothing but
    /// a later number is one (ADR-0252).
    #[test]
    fn a_later_format_is_known_by_its_line_alone() {
        for text in ["[settings]\nformat = 2\n", "# x\n\n[settings]\nnew = 1\n  format='10' # later\n", "[[later]]\na.b = { c = -1 }\n[settings]\nformat = \"2\"\n",
                     "[settings]\r\nformat = \"2\"\r\n"] {
            assert!(parse(text).unwrap_err().ends_with(NEWER) && parse_known(text).unwrap_err().ends_with(NEWER), "{text:?}");
        }
        assert!(later_format(b"[settings]\nformat = \"2\"\n[x]\n\xFF\xFF").is_some(), "not UTF-8");
        for text in ["[settings]\nformat = \"0\"\n", "[settings]\nformat = \"\"\n", "[settings]\nformat = \"one\"\n", "[settings]\nformat = \"99999999999\"\n"] {
            let why = parse(text).unwrap_err();
            assert!(!why.ends_with(NEWER) && why.contains("format"), "{text:?}: {why}");
        }
        assert_eq!(later_format(b"[settings]\n[other]\nformat = \"2\"\n"), None, "another table's");
    }

    /// A program's start leaves out the tables and keys it does not know, and
    /// keeps the rest, a package's denials above all.
    #[test]
    fn a_start_takes_what_it_knows() {
        let text = "[desktop]\nlater = \"x\"\nscale = 1.5\n[later]\nkey = \"x\"\n[package-1]\nid = \"a.b\"\ndeny = [\"network\"]\nlater = true\n[drive-D]\npath = \"/x\"\nlater = true\n";
        let (settings, left_out) = parse_known(text).unwrap();
        assert_eq!(settings, parse("[desktop]\nscale = 1.5\n[package-1]\nid = \"a.b\"\ndeny = [\"network\"]\n[drive-D]\npath = \"/x\"\n").unwrap());
        assert_eq!(left_out.len(), 4, "{left_out:?}");
        assert!(parse(text).is_err(), "nothing is written over such a file");
        assert!(parse_known("[package-1]\nid = \"a.b\"\ndeny = \"network\"\n").is_err(), "a known key's wrong value is an error");
    }

    /// Every setting the table keeps is read from the file and written
    /// back, and none it keeps out is.
    #[test]
    fn the_file_holds_what_the_table_keeps() {
        let mut all = Settings::default();
        for s in table::SETTINGS {
            let value = s.kind.read(&table::example(s)).expect("its example");
            if s.kept() { all.values.insert(s.key, value); continue; }
            let one = Settings { values: BTreeMap::from([(s.key, value)]), ..Settings::default() };
            assert!(parse(&render(&one)).is_err(), "{}: kept out of the file", s.key);
        }
        assert_eq!(parse(&render(&all)).as_ref(), Ok(&all), "{}", render(&all));
    }

    /// A reservation area's size: whole gigabytes with their letter, 1 to
    /// 512, digits alone.
    #[test]
    fn an_area_is_gigabytes_with_their_letter() {
        assert_eq!((parse_area("1G"), parse_area("64g"), parse_area("512G")), (Some(1), Some(64), Some(512)));
        for bad in ["", "G", "0G", "513G", "64", "64M", " 64G", "6 4G", "-1G", "0064G", "1.5G"] {
            assert_eq!(parse_area(bad), None, "{bad:?}");
        }
    }

    /// A package's overrides (ADR-0211 decision 4): read, written back,
    /// and applied with the denial winning.
    #[test]
    fn overrides_narrow_and_widen_a_packages_grants() {
        use manifest::{Network, Permissions};
        let text = "[package-1]\nid = \"org.example.app\"\ndeny = [\"network:server\", \"documents\", \"D:\\\\DATA:rw\", \"sound\"]\n\
                    allow = [\"pictures:rw\", \"network:client\", \"C:\\\\DOCUMENTS\\\\X\"]\n[package-2]\nid = \"org.example.b\"\ndeny = [\"network\"]\n";
        let s = parse(text).expect("parses");
        assert_eq!(parse(&render(&s)).expect("its rendering parses"), s);
        let o = &s.packages["org.example.app"];
        let mut p = Permissions {
            read: vec!["C:\\Documents\\Notes".into(), "E:\\KEEP".into()],
            write: vec!["D:".into(), "C:\\Music".into()],
            create: vec!["C:\\Documents\\Notes".into()],
            network: Network::Server,
            devices: vec!["sound".into()],
        };
        apply_override(&mut p, o);
        // Denied: the place, what lies in it (an allowed place too) and a
        // grant holding it; writing alone leaves it readable.
        assert_eq!(p.read, ["E:\\KEEP", "D:"]);
        assert_eq!(p.write, ["C:\\Music", "C:\\Pictures"]);
        assert!(p.create.is_empty() && p.devices.is_empty());
        assert_eq!(p.network, Network::Client, "below the denied level");
        let mut q = Permissions { network: Network::Client, ..Permissions::default() };
        apply_override(&mut q, &s.packages["org.example.b"]);
        assert_eq!(q.network, Network::None);
        // The file portal asks the same of one file.
        assert!(denies(o, "C:\\DOCUMENTS\\A.TXT", false) && denies(o, "d:\\data\\x.bin", true));
        assert!(!denies(o, "D:\\DATA\\X.BIN", false) && !denies(o, "C:\\DOCUMENTSX\\A.TXT", true));
        assert!(within("D:\\A", "D:") && within("d:\\a\\b", "D:\\A") && !within("D:\\AB", "D:\\A") && !within("D:", "D:\\A"));
        for (text, what) in [
            ("[package-1]\ndeny = [\"sound\"]\n", "no id"),
            ("[package-1]\nid = \"no spaces\"\n", "package ID"),
            ("[package-0]\nid = \"a.b\"\n", "no table"),
            ("[package-1]\nid = \"a.b\"\nallow = [\"network\"]\n", "needs a level"),
            ("[package-1]\nid = \"a.b\"\nallow = [\"C:\\\\OS2\"]\n", "allow"),
            ("[package-1]\nid = \"a.b\"\ndeny = [\"documents:create\"]\n", "makes no folder"),
            ("[package-1]\nid = \"a.b\"\ndeny = [\"network:all\"]\n", "network level"),
            ("[package-1]\nid = \"a.b\"\ndeny = [\"sound\"]\n[package-2]\nid = \"a.b\"\n", "already"),
        ] {
            let e = parse(text).expect_err(text);
            assert!(e.contains(what), "{text:?}: {e}");
        }
    }

    #[test]
    fn drive_letters_are_d_to_z() {
        assert_eq!((drive_of_letter("D:"), drive_of_letter("z"), drive_of_letter("C"), drive_of_letter("DD")), (Some(3), Some(25), None, None));
        assert_eq!(letter(3), 'D');
    }

    #[test]
    fn strings_with_quotes_and_controls_survive_a_rendering() {
        let mut s = Settings::default();
        s.drives.insert(4, DriveSetting { path: "/a\"b\\c\td\u{80}e\u{9f}".into(), label: None, read_only: false });
        assert_eq!(parse(&render(&s)).expect("parses"), s);
    }
}
