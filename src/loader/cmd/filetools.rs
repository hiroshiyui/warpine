// SPDX-License-Identifier: GPL-3.0-or-later
//
// The built-in CMD.EXE's file tools (IBM's Command Reference): ATTRIB,
// TREE and XCOPY, all through the VFS so that they stay inside the drives.
//
// Unverified (Warpine's own): ATTRIB's and TREE's output layout; XCOPY's
// messages and prompt, /R and /O as the Command Reference's examples word
// them (round eight C2), and /V and /F accepted without effect (it always
// copies extended attributes, as COPY does).

use super::*;
use crate::loader::vfs::{FileAttribute, FileStatus};

/// The most entries a tool walks (files and directories together).
const MAX_ENTRIES: usize = 65536;
/// How deep TREE and XCOPY /S go.
const MAX_DEPTH: usize = 64;
/// The attributes find_first should report everything with.
const ALL: FileAttribute = FileAttribute(0x37);

/// XCOPY's return codes.
pub const XCOPY_OK: u32 = 0;
pub const XCOPY_NONE_FOUND: u32 = 1;
pub const XCOPY_SOME_FAILED: u32 = 2;
pub const XCOPY_ENDED_BY_USER: u32 = 3;
pub const XCOPY_ERROR: u32 = 4;

/// The attributes a target must not have to be overwritten without `/O`.
const PROTECTED: u32 = FileAttribute::READONLY.0 | FileAttribute::HIDDEN.0 | FileAttribute::SYSTEM.0;

/// `dir` joined with `name`.
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir.ends_with(['\\', '/', ':']) { format!("{dir}{name}") } else { format!("{dir}\\{name}") }
}

/// `path` split into its directory part (with the separator, or `X:`) and
/// its last name.
fn split_dir(path: &str) -> (&str, &str) {
    match path.rfind(['\\', '/', ':']) {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    }
}

/// ATTRIB's changes: the attributes to set and to clear.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttribChange {
    pub set: u32,
    pub clear: u32,
}

/// An ATTRIB switch (`+R`, `-a` …): its change, or `None` for no switch.
pub fn attrib_switch(arg: &str) -> Option<AttribChange> {
    let b = arg.as_bytes();
    if b.len() != 2 || !matches!(b[0], b'+' | b'-') { return None; }
    let bit = match b[1].to_ascii_uppercase() {
        b'R' => FileAttribute::READONLY.0,
        b'H' => FileAttribute::HIDDEN.0,
        b'S' => FileAttribute::SYSTEM.0,
        b'A' => FileAttribute::ARCHIVE.0,
        _ => return None,
    };
    Some(if b[0] == b'+' { AttribChange { set: bit, clear: 0 } } else { AttribChange { set: 0, clear: bit } })
}

/// How ATTRIB shows a file's attributes: A, S, H and R in their columns.
pub fn attrib_columns(attrs: u32) -> String {
    let on = |bit: FileAttribute, c: char| if attrs & bit.0 != 0 { c } else { ' ' };
    format!("{}  {}{}{}", on(FileAttribute::ARCHIVE, 'A'), on(FileAttribute::SYSTEM, 'S'),
            on(FileAttribute::HIDDEN, 'H'), on(FileAttribute::READONLY, 'R'))
}

/// XCOPY's switches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XcopyOptions {
    pub subdirs: bool,
    pub empty: bool,
    pub archive_only: bool,
    pub reset_archive: bool,
    /// `/H`: hidden files too.
    pub hidden: bool,
    /// `/T`: files with the system attribute too.
    pub system: bool,
    /// `/R`: a copy keeps its source's read-only attribute (else it is
    /// cleared on the copy).
    pub read_only: bool,
    /// `/O`: a read-only, hidden or system target may be overwritten.
    pub overlay: bool,
    /// `/P`: ask (Y/N) before each file.
    pub prompt: bool,
    /// `/D:date`: files written on or after it, as a DOS date (`FDATE`).
    pub since: Option<u16>,
}

/// A DOS `FDATE` (days since 1980) of a date.
fn fdate(y: i32, m: u8, d: u8) -> u16 {
    (((y - 1980).clamp(0, 127) as u16) << 9) | (u16::from(m) << 5) | u16::from(d)
}

/// XCOPY's arguments: the source, the target and the switches; `Err` with
/// the message for a bad one. `fmt` is the country's date order.
pub fn parse_xcopy(args: &[&str], fmt: u32) -> Result<(String, Option<String>, XcopyOptions), (Text, String)> {
    let mut o = XcopyOptions::default();
    let mut paths = Vec::new();
    for a in args {
        if let Some(sw) = a.strip_prefix('/') {
            let up = sw.to_ascii_uppercase();
            match up.as_str() {
                "S" => o.subdirs = true,
                "E" => o.empty = true,
                "A" => o.archive_only = true,
                "M" => { o.archive_only = true; o.reset_archive = true; }
                "H" => o.hidden = true,
                "R" => o.read_only = true,
                "T" => o.system = true,
                "O" => o.overlay = true,
                "P" => o.prompt = true,
                "V" | "F" => {}
                _ if up.starts_with("D:") => {
                    let (y, m, d) = super::system::parse_date(&sw[2..], fmt).ok_or_else(|| (texts::CMD_INVALID_DATE_NAMED, sw[2..].to_string()))?;
                    o.since = Some(fdate(y, m, d));
                }
                _ => return Err((texts::CMD_INVALID_PARAMETER_NAMED, a.to_string())),
            }
        } else {
            paths.push(a.to_string());
        }
    }
    if o.empty && !o.subdirs { return Err((texts::CMD_XCOPY_E, String::new())); }
    match paths.len() {
        1 => Ok((paths.remove(0), None, o)),
        2 => { let t = paths.pop(); Ok((paths.remove(0), t, o)) }
        _ => Err((texts::CMD_SYNTAX, String::new())),
    }
}

/// What an XCOPY did: files copied, failed and asked about (`/P`), and
/// whether the user ended it.
#[derive(Debug, Default, Clone)]
struct XcopyTally {
    /// The target directory's full name.
    target: String,
    copied: usize,
    failed: usize,
    asked: usize,
    ended: bool,
}

impl CmdShell {
    /// The entries of directory `dir` (files and directories, `.` and
    /// `..` left out), with their status.
    fn dir_entries(&self, dir: &str) -> Vec<(String, FileStatus)> {
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        let Ok((handle, first)) = dm.find_first(&join(dir, "*"), ALL, 1) else { return Vec::new() };
        let mut out = Vec::new();
        let mut entry = Some(first);
        while let Some(e) = entry {
            if e.name != "." && e.name != ".." && out.len() < MAX_ENTRIES {
                out.push((e.name.clone(), e.status.clone()));
            }
            entry = dm.find_next(handle).ok();
        }
        let _ = dm.find_close(handle);
        out.sort_by_key(|(n, _)| n.to_uppercase());
        out
    }

    /// The files under `dir` matching `pattern` (with `/S`, in its
    /// subdirectories too), with their status.
    fn files_matching(&self, dir: &str, pattern: &str, recurse: bool, depth: usize, out: &mut Vec<(String, FileStatus)>) {
        let mut dm = self.shared.drive_mgr.lock_or_recover();
        if let Ok((handle, first)) = dm.find_first(&join(dir, pattern), ALL, 1) {
            let mut entry = Some(first);
            while let Some(e) = entry {
                if !e.status.attributes.contains(FileAttribute::DIRECTORY) && out.len() < MAX_ENTRIES {
                    out.push((join(dir, &e.name), e.status.clone()));
                }
                entry = dm.find_next(handle).ok();
            }
            let _ = dm.find_close(handle);
        }
        drop(dm);
        if recurse && depth < MAX_DEPTH {
            for (name, st) in self.dir_entries(dir) {
                if st.attributes.contains(FileAttribute::DIRECTORY) {
                    self.files_matching(&join(dir, &name), pattern, true, depth + 1, out);
                }
            }
        }
    }

    /// `ATTRIB [+-R] [+-A] [+-S] [+-H] [names] [/S]`: show the files'
    /// attributes, or change them.
    pub(super) fn cmd_attrib(&self, args: &[&str]) {
        let mut change = AttribChange::default();
        let (mut names, mut recurse) = (Vec::new(), false);
        for a in args {
            if let Some(c) = attrib_switch(a) {
                change.set |= c.set;
                change.clear |= c.clear;
            } else if a.eq_ignore_ascii_case("/S") {
                recurse = true;
            } else if a.starts_with(['+', '-', '/']) {
                self.fail(texts::CMD_INVALID_PARAMETER_NAMED, &[("value", &a)]);
                return;
            } else {
                names.push(a.to_string());
            }
        }
        if names.is_empty() { names.push("*".to_string()); }
        for name in names {
            let (dir, pattern) = split_dir(&name);
            let dir = if dir.is_empty() { self.current_path() } else { dir.to_string() };
            let mut files = Vec::new();
            self.files_matching(&dir, if pattern.is_empty() { "*" } else { pattern }, recurse, 0, &mut files);
            if files.is_empty() {
                self.fail(texts::CMD_FILE_NOT_FOUND_NAMED, &[("file", &name)]);
                continue;
            }
            for (path, mut status) in files {
                if change == AttribChange::default() {
                    self.writeln(&format!("{}  {path}", attrib_columns(status.attributes.0)));
                    continue;
                }
                status.attributes.0 = (status.attributes.0 | change.set) & !change.clear;
                let r = self.shared.drive_mgr.lock_or_recover().set_path_info(&path, 1, &status);
                if let Err(e) = r { self.fail(texts::CMD_CANNOT_ATTRIB, &[("file", &path), ("why", &format_args!("{e:?}"))]); }
            }
        }
    }

    /// `TREE [d:][path] [/F]`: every directory below the start (the current
    /// drive's root), with `/F` their files too.
    pub(super) fn cmd_tree(&self, args: &[&str]) {
        let files = args.iter().any(|a| a.eq_ignore_ascii_case("/F"));
        let start = args.iter().find(|a| !a.starts_with('/')).map(|s| s.to_string());
        let start = match start {
            Some(s) if s.len() == 2 && s.ends_with(':') => format!("{s}\\"),
            Some(s) => s,
            None => format!("{}\\", &self.current_path()[..2]),
        };
        self.say(texts::CMD_TREE, &[]);
        let mut seen = 0;
        self.tree_level(&start, files, 0, &mut seen);
    }

    fn tree_level(&self, dir: &str, files: bool, depth: usize, seen: &mut usize) {
        if depth > MAX_DEPTH || *seen >= MAX_ENTRIES { return; }
        let entries = self.dir_entries(dir);
        let (subdirs, plain): (Vec<_>, Vec<_>) = entries.into_iter()
            .partition(|(_, s)| s.attributes.contains(FileAttribute::DIRECTORY));
        *seen += subdirs.len() + plain.len();
        self.writeln("");
        self.say(texts::CMD_TREE_PATH, &[("path", &dir)]);
        self.writeln("");
        let list = |label: Text, names: &[(String, FileStatus)]| {
            let label = self.padded(&self.text(label, &[]), 18);
            if names.is_empty() {
                self.writeln(&format!("{label}{}", self.text(texts::CMD_TREE_NONE, &[])));
            }
            for (i, (n, _)) in names.iter().enumerate() {
                self.writeln(&format!("{}{n}", if i == 0 { label.clone() } else { " ".repeat(18) }));
            }
        };
        list(texts::CMD_TREE_DIRS, &subdirs);
        if files {
            self.writeln("");
            list(texts::CMD_TREE_FILES, &plain);
        }
        for (name, _) in &subdirs {
            self.tree_level(&join(dir, name), files, depth + 1, seen);
        }
    }

    /// `XCOPY source [target] [/S] [/E] [/A] [/M] [/H] [/T] [/R] [/O] [/P]
    /// [/D:date]`: copy files, with `/S` the directories below too (creating
    /// them on the target; `/E` empty ones as well). `/H` takes hidden
    /// files, `/T` system ones; `/R` keeps a copy read-only; `/O` overwrites
    /// a read-only, hidden or system target; `/P` asks before each file
    /// (no answer left ends it, return code 3). Returns its return code.
    pub(super) fn cmd_xcopy(&self, args: &[&str]) -> u32 {
        let (source, target, o) = match parse_xcopy(args, self.shared.locale().time.date_fmt) {
            Ok(p) => p,
            Err((what, value)) => { self.fail(what, &[("value", &value)]); return XCOPY_ERROR; }
        };
        // The source: a directory (all its files) or a pattern in one.
        let (dir, pattern) = if self.is_dir_path(&source) {
            (source.trim_end_matches(['\\', '/']).to_string(), "*".to_string())
        } else {
            let (d, p) = split_dir(&source);
            (if d.is_empty() { self.current_path() } else { d.trim_end_matches(['\\', '/']).to_string() }, p.to_string())
        };
        let target = target.unwrap_or_else(|| self.current_path());
        if !self.is_dir_path(&target) && let Err(e) = self.shared.drive_mgr.lock_or_recover().create_dir(&target) {
            self.fail(texts::CMD_CANNOT_CREATE_WHY, &[("target", &target), ("why", &format_args!("{e:?}"))]);
            return XCOPY_ERROR;
        }
        let full = |p: &str| self.shared.drive_mgr.lock_or_recover().qualified_name(p).unwrap_or_else(|_| p.to_string());
        let mut tally = XcopyTally { target: full(&target).trim_end_matches('\\').to_string(), ..Default::default() };
        let dir = full(&dir);
        self.xcopy_dir(&dir, &pattern, &target, &o, 0, &mut tally);
        self.say(texts::CMD_COPIED, &[("count", &format!("{:>9}", tally.copied))]);
        match tally {
            XcopyTally { ended: true, .. } => XCOPY_ENDED_BY_USER,
            XcopyTally { copied: 0, failed: 0, asked: 0, .. } => XCOPY_NONE_FOUND,
            XcopyTally { failed: 0, .. } => XCOPY_OK,
            _ => XCOPY_SOME_FAILED,
        }
    }

    /// Whether `path` names an existing directory.
    fn is_dir_path(&self, path: &str) -> bool {
        let p = path.trim_end_matches(['\\', '/']);
        let p = if p.len() == 2 && p.ends_with(':') { format!("{p}\\") } else { p.to_string() };
        self.shared.drive_mgr.lock_or_recover().query_path_info(&p, 1)
            .is_ok_and(|s| s.attributes.contains(FileAttribute::DIRECTORY))
    }

    /// XCOPY /P's answer for `path`: whether to copy it, `None` when the
    /// input ended or Ctrl+C was typed (the user ends XCOPY). A byte of a pipe or file read as
    /// input, else a key; other answers ask again.
    fn xcopy_ask(&self, path: &str) -> Option<bool> {
        loop {
            self.write_text(&format!("{path} (Y/N)?"), ATTR_NORMAL);
            self.drain_pipe_input();
            let from_data = match &mut *self.input_source.borrow_mut() {
                InputSource::Data(data) => Some(data.pop_front()),
                InputSource::Kbd | InputSource::Pipe(_) => None,
            };
            let answer = match from_data {
                Some(byte) => byte?,
                None => self.read_answer()?.ch,
            };
            if answer == crate::loader::signals::CTRL_C { return None; }
            // A terminal has shown the answer and its Enter already.
            if from_data.is_some() || !self.shared.console_mgr.lock_or_recover().typed_at_a_terminal() {
                self.writeln(&char::from(answer).to_string());
            }
            match answer.to_ascii_uppercase() {
                b'Y' => return Some(true),
                b'N' => return Some(false),
                _ => {}
            }
        }
    }

    fn xcopy_dir(&self, dir: &str, pattern: &str, target: &str, o: &XcopyOptions, depth: usize,
                 tally: &mut XcopyTally) {
        let mut files = Vec::new();
        self.files_matching(dir, pattern, false, 0, &mut files);
        // In name order, as /P asks.
        files.sort_by_key(|(n, _)| n.to_uppercase());
        for (path, status) in files {
            if tally.ended { return; }
            let a = status.attributes.0;
            if !o.hidden && a & FileAttribute::HIDDEN.0 != 0 { continue; }
            if !o.system && a & FileAttribute::SYSTEM.0 != 0 { continue; }
            if o.archive_only && a & FileAttribute::ARCHIVE.0 == 0 { continue; }
            if o.since.is_some_and(|d| status.last_write_date < d) { continue; }
            let dest = join(target, split_dir(&path).1);
            if o.prompt {
                tally.asked += 1;
                match self.xcopy_ask(&path) {
                    Some(true) => {}
                    Some(false) => continue,
                    None => { tally.ended = true; return; }
                }
            }
            // A read-only, hidden or system target is overwritten only
            // with /O, which clears those attributes first.
            let existing = self.shared.drive_mgr.lock_or_recover().query_path_info(&dest, 1).ok();
            // The protected target's status, put back if the copy fails
            // (code review of round eight group C).
            let mut unprotected = None;
            if let Some(mut st) = existing.filter(|st| st.attributes.0 & PROTECTED != 0) {
                if !o.overlay {
                    tally.failed += 1;
                    self.fail(texts::CMD_CANNOT_OVERWRITE, &[("file", &dest)]);
                    continue;
                }
                unprotected = Some(st.clone());
                st.attributes.0 &= !PROTECTED;
                let _ = self.shared.drive_mgr.lock_or_recover().set_path_info(&dest, 1, &st);
            }
            if !o.prompt { self.writeln(&path); }
            let result = crate::loader::vfs_copy::copy_unlocked(&self.shared.drive_mgr, &path, &dest, crate::loader::constants::DCPY_EXISTING, &|| self.should_stop());
            match result {
                Ok(()) => {
                    tally.copied += 1;
                    // Without /R the copy is not read-only.
                    if !o.read_only && a & FileAttribute::READONLY.0 != 0 {
                        let dm = self.shared.drive_mgr.lock_or_recover();
                        if let Ok(mut st) = dm.query_path_info(&dest, 1) {
                            st.attributes.0 &= !FileAttribute::READONLY.0;
                            let _ = dm.set_path_info(&dest, 1, &st);
                        }
                    }
                    if o.reset_archive {
                        let mut st = status.clone();
                        st.attributes.0 &= !FileAttribute::ARCHIVE.0;
                        let _ = self.shared.drive_mgr.lock_or_recover().set_path_info(&path, 1, &st);
                    }
                }
                Err(e) => {
                    tally.failed += 1;
                    if let Some(st) = &unprotected {
                        let _ = self.shared.drive_mgr.lock_or_recover().set_path_info(&dest, 1, st);
                    }
                    self.fail(texts::CMD_CANNOT_COPY, &[("file", &path), ("why", &format_args!("{e:?}"))]);
                }
            }
        }
        if !o.subdirs || depth >= MAX_DEPTH { return; }
        for (name, st) in self.dir_entries(dir) {
            if !st.attributes.contains(FileAttribute::DIRECTORY) { continue; }
            // A copy into the source itself would copy its own copies, one
            // level deeper each time: the target is not copied.
            if join(dir, &name).eq_ignore_ascii_case(&tally.target) { continue; }
            if !o.hidden && st.attributes.0 & FileAttribute::HIDDEN.0 != 0 { continue; }
            let (from, to) = (join(dir, &name), join(target, &name));
            if tally.ended { return; }
            let before = tally.copied;
            if !self.is_dir_path(&to) && let Err(e) = self.shared.drive_mgr.lock_or_recover().create_dir(&to) {
                tally.failed += 1;
                self.fail(texts::CMD_CANNOT_CREATE_WHY, &[("target", &to), ("why", &format_args!("{e:?}"))]);
                continue;
            }
            self.xcopy_dir(&from, pattern, &to, o, depth + 1, tally);
            // Without /E a directory nothing was copied into goes again.
            if !o.empty && tally.copied == before {
                let _ = self.shared.drive_mgr.lock_or_recover().delete_dir(&to);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attrib_switches_and_columns() {
        assert_eq!(attrib_switch("+R"), Some(AttribChange { set: 1, clear: 0 }));
        assert_eq!(attrib_switch("-a"), Some(AttribChange { set: 0, clear: 0x20 }));
        assert_eq!(attrib_switch("+X"), None);
        assert_eq!(attrib_switch("R"), None);
        assert_eq!(attrib_columns(0x21), "A    R");
        assert_eq!(attrib_columns(0x06), "   SH ");
    }

    #[test]
    fn xcopy_takes_its_switches() {
        let (s, t, o) = parse_xcopy(&["C:\\A", "C:\\B", "/S", "/e", "/M", "/D:12-01-26"], 0).unwrap();
        assert_eq!((s.as_str(), t.as_deref()), ("C:\\A", Some("C:\\B")));
        assert!(o.subdirs && o.empty && o.archive_only && o.reset_archive);
        assert_eq!(o.since, Some(fdate(2026, 12, 1)));
        assert!(parse_xcopy(&["A", "/E"], 0).is_err(), "/E needs /S");
        assert!(parse_xcopy(&["A", "/Q"], 0).is_err());
        assert!(parse_xcopy(&[], 0).is_err());
        assert_eq!(parse_xcopy(&["A"], 0).unwrap().1, None);
        let o = parse_xcopy(&["A", "/t", "/O", "/p", "/H", "/R"], 0).unwrap().2;
        assert!(o.system && o.overlay && o.prompt && o.hidden && o.read_only && !o.subdirs);
    }
}
