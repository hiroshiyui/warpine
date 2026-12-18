// SPDX-License-Identifier: GPL-3.0-or-later
//! The host settings file, `$XDG_CONFIG_HOME/warpine/settings.toml`
//! (ADR-0204): its schema over the TOML subset of package manifests
//! (`wap::manifest::parse_document`), and writing it back. Pure, so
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
//! ```
//!
//! Warpine's own (unverified): the file, its schema and its location.

use std::collections::BTreeMap;

use super::manifest::{self, Value};

/// The settings file's format this Warpine reads and writes.
pub const FORMAT: &str = "1";
/// The longest volume label (`DosQueryFSInfo`'s `FSINFO.vol`).
pub const MAX_LABEL: usize = 11;
/// The smallest and largest desktop sides, in pels.
pub const MIN_DESKTOP_SIDE: u32 = 320;
pub const MAX_DESKTOP_SIDE: u32 = 8192;
/// The smallest and largest reservation area of a WE program's memory
/// past 4 GB, in gigabytes (ADR-0210: the largest is a whole PML4 entry).
pub const MIN_AREA_GB: u32 = 1;
pub const MAX_AREA_GB: u32 = 512;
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settings {
    /// By drive index, 3 (D) to 25 (Z).
    pub drives: BTreeMap<u8, DriveSetting>,
    /// The desktop's width and height.
    pub desktop_size: Option<(u32, u32)>,
    /// Sound on or off; on when absent.
    pub sound: Option<bool>,
    /// The reservation area of a WE program's memory past 4 GB, in
    /// gigabytes; None for Warpine's default.
    pub high_memory_area: Option<u32>,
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

/// Parse the settings file, `Err` naming the first problem and its line.
pub fn parse(text: &str) -> Result<Settings, String> {
    // The subset's errors name WAP.TOML: given here by line alone.
    let doc = manifest::parse_document(text).map_err(|e| match e.line {
        0 => e.message,
        line => format!("line {line}: {}", e.message),
    })?;
    let mut settings = Settings::default();
    for (table, keys) in &doc {
        let unknown = |key: &str, line: usize| Err(format!("line {line}: [{table}] has no key {key:?}"));
        if table == "settings" {
            for (key, (value, line)) in keys {
                match (key.as_str(), value) {
                    ("format", Value::Str(f)) if f == FORMAT => {}
                    ("format", Value::Str(f)) => return Err(format!("line {line}: format {f:?} needs a newer Warpine")),
                    _ => return unknown(key, *line),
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
                    _ => return unknown(key, *line),
                }
            }
            let Some(path) = path else { return Err(format!("[{table}] has no path")) };
            settings.drives.insert(drive, DriveSetting { path, label, read_only });
        } else if table == "desktop" {
            for (key, (value, line)) in keys {
                match (key.as_str(), value) {
                    ("size", Value::Str(s)) => {
                        settings.desktop_size = Some(parse_size(s).ok_or_else(|| format!(
                            "line {line}: size {s:?} is not WxH, each side {MIN_DESKTOP_SIDE} to {MAX_DESKTOP_SIDE}"))?);
                    }
                    _ => return unknown(key, *line),
                }
            }
        } else if table == "sound" {
            for (key, (value, line)) in keys {
                match (key.as_str(), value) {
                    ("enabled", Value::Bool(b)) => settings.sound = Some(*b),
                    _ => return unknown(key, *line),
                }
            }
        } else if table == "high-memory" {
            for (key, (value, line)) in keys {
                match (key.as_str(), value) {
                    ("area", Value::Str(s)) => {
                        settings.high_memory_area = Some(parse_area(s).ok_or_else(|| format!(
                            "line {line}: area {s:?} is not gigabytes as \"64G\", {MIN_AREA_GB} to {MAX_AREA_GB}"))?);
                    }
                    _ => return unknown(key, *line),
                }
            }
        } else {
            let line = keys.values().map(|(_, l)| *l).min().unwrap_or(0);
            return Err(format!("line {line}: no table [{table}]"));
        }
    }
    Ok(settings)
}

/// A reservation area's size in gigabytes, from `64G` (or `64g`): digits
/// alone before the letter, [`MIN_AREA_GB`] to [`MAX_AREA_GB`].
pub fn parse_area(s: &str) -> Option<u32> {
    let digits = s.strip_suffix(['G', 'g'])?;
    if digits.is_empty() || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
    digits.parse().ok().filter(|n| (MIN_AREA_GB..=MAX_AREA_GB).contains(n))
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

/// The file's text for `settings`, which [`parse`] reads back alike.
pub fn render(settings: &Settings) -> String {
    let mut out = String::from("# Warpine's host settings (ADR-0204), written by `warpine --settings`.\n");
    out.push_str(&format!("[settings]\nformat = \"{FORMAT}\"\n"));
    for (drive, d) in &settings.drives {
        out.push_str(&format!("\n[drive-{}]\npath = {}\n", letter(*drive), quoted(&d.path)));
        if let Some(l) = &d.label { out.push_str(&format!("label = {}\n", quoted(l))); }
        if d.read_only { out.push_str("read-only = true\n"); }
    }
    if let Some((w, h)) = settings.desktop_size { out.push_str(&format!("\n[desktop]\nsize = \"{w}x{h}\"\n")); }
    if let Some(on) = settings.sound { out.push_str(&format!("\n[sound]\nenabled = {on}\n")); }
    if let Some(gb) = settings.high_memory_area { out.push_str(&format!("\n[high-memory]\narea = \"{gb}G\"\n")); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_file_parses_and_renders_back_alike() {
        let text = "[settings]\nformat = \"1\"\n[drive-D]\npath = \"/srv/os2 data\"\nlabel = \"DATA\"\nread-only = true\n\
                    [drive-z]\npath = '/tmp/z'\n[desktop]\nsize = \"1280x800\"\n[sound]\nenabled = false\n\
                    [high-memory]\narea = \"128G\"\n";
        let s = parse(text).expect("parses");
        assert_eq!(s.high_memory_area, Some(128));
        assert_eq!(s.drives[&3], DriveSetting { path: "/srv/os2 data".into(), label: Some("DATA".into()), read_only: true });
        assert_eq!(s.drives[&25].path, "/tmp/z");
        assert_eq!((s.desktop_size, s.sound), (Some((1280, 800)), Some(false)));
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
            ("[sound]\nenabled = \"no\"\n", "no key"),
            ("[high-memory]\narea = \"0G\"\n", "gigabytes"),
            ("[high-memory]\narea = \"513G\"\n", "gigabytes"),
            ("[high-memory]\narea = \"64\"\n", "gigabytes"),
            ("[high-memory]\narea = \"+64G\"\n", "gigabytes"),
            ("[high-memory]\nsize = \"64G\"\n", "no key"),
            ("[settings]\nformat = \"2\"\n", "newer Warpine"),
            ("[network]\nmode = \"x\"\n", "no table"),
        ] {
            let e = parse(text).expect_err(text);
            assert!(e.contains(what), "{text:?}: {e}");
        }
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
