// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The permission store (ADR-0211 decision 4, Warpine's own design): what
//! the user granted a package through a portal, one file per package ID in
//! a directory of Warpine's state directory, beside the packages' keys
//! and, unlike those, in no confined process's reach.
//!
//! A grant is one file's fully qualified OS/2 path, whether the package
//! may write it, and whether it is kept for the package's later runs or
//! holds for this run only. The Workplace Shell records a grant when the
//! user picks a file in the dialog it shows for a package
//! (`WrpGrantFile`); the package's anchor process, outside its sandbox,
//! opens a granted file for it (`loader/portal.rs`), and a kept grant
//! joins the package's Landlock rules at its next start.
//!
//! The file is text, a line each:
//!
//! ```text
//! warpine-grants 1
//! signer 12AB 34CD 56EF 7890      (or: signer unsigned)
//! allowed network server           (a dangerous grant the user allowed)
//! keep rw C:\DOCUMENTS\NOTES.TXT
//! once ro D:\DATA\TABLE.CSV
//! ```
//!
//! A store written for another signer is not the package's: it is read as
//! empty; one a newer Warpine wrote is an error, and stays as it is
//! (ADR-0252). This file has no other dependency than `std` and
//! `kept_format.rs`, so the fuzz target `permission_store` includes them by
//! path.

use std::path::{Path, PathBuf};

use crate::kept_format::{later, needs_newer};

/// The first line: the format's [`NAME`] and [`FORMAT`].
pub const HEADER: &str = "warpine-grants 1";
const NAME: &str = "warpine-grants";
const FORMAT: u32 = 1;
/// A package's most grants; a new one past it drops the oldest.
pub const MAX_GRANTS: usize = 256;
/// A grant's path's longest length (OS/2's `CCHMAXPATH`).
pub const MAX_PATH: usize = 260;
/// The most bytes of a store read.
pub const MAX_BYTES: usize = 128 * 1024;
/// The signer's text for a package without a signature.
pub const UNSIGNED: &str = "unsigned";

/// One granted file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// Its fully qualified OS/2 path.
    pub path: String,
    /// Whether the package may write it.
    pub write: bool,
    /// Kept for later runs; else gone when this run ends.
    pub kept: bool,
}

/// A package's store.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Store {
    /// Who signed the package the grants were given to: a key's
    /// fingerprint, or [`UNSIGNED`]; empty in a store never written.
    pub signer: String,
    /// The package's dangerous grants the user allowed (decision 5), as
    /// the manifest's reader names them (`network server`, `write D:`).
    pub allowed: Vec<String>,
    pub grants: Vec<Grant>,
}

/// The most dangerous grants a store remembers, and one's longest name.
pub const MAX_ALLOWED: usize = 32;
pub const MAX_ALLOWED_NAME: usize = 64;

/// Whether `name` may be kept as an allowed dangerous grant.
fn is_allowed_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_ALLOWED_NAME && name == name.trim() && !name.chars().any(char::is_control)
}

/// Whether `path` is a file's fully qualified OS/2 path: a drive letter,
/// `:\`, and parts without control characters, wildcards or empty or dot
/// parts.
pub fn is_file_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() > 3 && b.len() <= MAX_PATH && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
        && path[3..].split('\\').all(|part| !part.is_empty() && part != "." && part != ".."
            && !part.chars().any(|c| c.is_control() || "/:*?\"<>|".contains(c)))
}

/// Whether `a` and `b` name the same file: OS/2 names, compared without
/// case in ASCII.
fn same_path(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl Store {
    /// Read a store's text. Lines that are not understood are left out,
    /// as are grants past [`MAX_GRANTS`]; a text without the header is an
    /// empty store, one of a later format an error.
    pub fn parse(text: &str) -> Result<Store, String> {
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("");
        if let Some(version) = later(first, NAME, FORMAT) { return Err(needs_newer(version, FORMAT)); }
        if first.trim_end() != HEADER { return Ok(Store::default()); }
        let mut store = Store::default();
        for line in lines {
            let line = line.trim_end_matches('\r');
            if let Some(signer) = line.strip_prefix("signer ") {
                if signer.len() <= 64 && !signer.chars().any(char::is_control) { store.signer = signer.to_string(); }
            } else if let Some(name) = line.strip_prefix("allowed ") {
                store.allow(&[name.to_string()]);
            } else if let Some((kept, rest)) = line.strip_prefix("keep ").map(|r| (true, r))
                .or_else(|| line.strip_prefix("once ").map(|r| (false, r))) {
                let (write, path) = match rest.split_once(' ') {
                    Some(("rw", path)) => (true, path),
                    Some(("ro", path)) => (false, path),
                    _ => continue,
                };
                if is_file_path(path) && store.grants.len() < MAX_GRANTS {
                    store.put(path, write, kept);
                }
            }
        }
        Ok(store)
    }

    /// The store's text.
    pub fn render(&self) -> String {
        let mut out = format!("{HEADER}\n");
        if !self.signer.is_empty() { out.push_str(&format!("signer {}\n", self.signer)); }
        for a in &self.allowed { out.push_str(&format!("allowed {a}\n")); }
        for g in &self.grants {
            out.push_str(&format!("{} {} {}\n", if g.kept { "keep" } else { "once" }, if g.write { "rw" } else { "ro" }, g.path));
        }
        out
    }

    /// Remember that the user allowed the dangerous grants `names`; what
    /// is no name, or past [`MAX_ALLOWED`], is left out.
    pub fn allow(&mut self, names: &[String]) {
        for n in names {
            if is_allowed_name(n) && self.allowed.len() < MAX_ALLOWED && !self.allowed.contains(n) { self.allowed.push(n.clone()); }
        }
    }

    /// Those of `names` the user has not allowed yet.
    pub fn not_allowed(&self, names: &[String]) -> Vec<String> {
        names.iter().filter(|n| !self.allowed.contains(n)).cloned().collect()
    }

    /// Grant `path`: a grant of the same file is widened (writing and
    /// keeping are never taken back by a later, narrower grant); the
    /// oldest grant is dropped past [`MAX_GRANTS`]. `false` for a path
    /// that is no file's.
    pub fn put(&mut self, path: &str, write: bool, kept: bool) -> bool {
        if !is_file_path(path) { return false; }
        if let Some(g) = self.grants.iter_mut().find(|g| same_path(&g.path, path)) {
            g.write |= write;
            g.kept |= kept;
            return true;
        }
        if self.grants.len() >= MAX_GRANTS { self.grants.remove(0); }
        self.grants.push(Grant { path: path.to_string(), write, kept });
        true
    }

    /// Take back every dangerous grant the user allowed, which the next
    /// start asks about again: the names taken back.
    pub fn forget_allowed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.allowed)
    }

    /// Take the grant of `path` back; whether there was one.
    pub fn take(&mut self, path: &str) -> bool {
        let before = self.grants.len();
        self.grants.retain(|g| !same_path(&g.path, path));
        self.grants.len() != before
    }

    /// Whether `path` is granted, for writing when `write`.
    pub fn allows(&self, path: &str, write: bool) -> bool {
        self.grants.iter().any(|g| same_path(&g.path, path) && (g.write || !write))
    }

    /// A run of the package signed by `signer` begins: a store of another
    /// signer is emptied, and the last run's `once` grants go.
    pub fn begin_run(&mut self, signer: &str) {
        if self.signer != signer {
            *self = Store { signer: signer.to_string(), ..Store::default() };
        }
        self.grants.retain(|g| g.kept);
    }
}

/// The directory of the stores for the state directory's crash directory
/// `crash` (`…/warpine`): its sibling `…/warpine-package-grants`.
pub fn dir_beside(crash: &Path) -> Option<PathBuf> {
    let mut name = crash.file_name()?.to_os_string();
    name.push("-package-grants");
    Some(crash.with_file_name(name)).filter(|d| d.is_absolute())
}

/// Whether `id` may name a store's file: a package ID's characters, so no
/// path part of its own.
fn is_store_name(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !id.starts_with('.')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

/// The lock in `dir` that every run of package `id` holds shared.
pub fn run_lock(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!(".{id}.run"))
}

/// Make the store's directory, the user's alone.
pub fn make_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// Package `id`'s store in `dir`: empty when there is none, or it cannot
/// be read; an error, naming the file, when a newer Warpine wrote it. At
/// most [`MAX_BYTES`] are read.
pub fn load(dir: &Path, id: &str) -> Result<Store, String> {
    use std::io::Read;
    if !is_store_name(id) { return Ok(Store::default()); }
    let path = dir.join(id);
    let Ok(file) = std::fs::File::open(&path) else { return Ok(Store::default()) };
    let mut text = Vec::new();
    if file.take(MAX_BYTES as u64).read_to_end(&mut text).is_err() { return Ok(Store::default()); }
    // The first line alone: what follows in a later format may be anything.
    let first = text.split(|&b| b == b'\n').next().and_then(|l| std::str::from_utf8(l).ok()).unwrap_or("");
    let read = match later(first, NAME, FORMAT) {
        Some(version) => Err(needs_newer(version, FORMAT)),
        None => String::from_utf8(text).map_or_else(|_| Ok(Store::default()), |t| Store::parse(&t)),
    };
    read.map_err(|e| format!("{}: {e}", path.display()))
}

/// Change package `id`'s store in `dir` with `change`, under a lock on the
/// directory, and give what `change` gave. The store is written only when
/// it changed, and never over a newer Warpine's.
pub fn update<T>(dir: &Path, id: &str, change: impl FnOnce(&mut Store) -> T) -> Result<T, String> {
    use std::os::unix::fs::OpenOptionsExt;
    if !is_store_name(id) { return Err(format!("not a package ID: {id:?}")); }
    make_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let lock = std::fs::File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    lock.lock().map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut store = load(dir, id)?;
    let before = store.clone();
    let out = change(&mut store);
    if store != before {
        let (file, tmp) = (dir.join(id), dir.join(format!(".{id}.new")));
        let written = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, store.render().as_bytes()))
            .and_then(|()| std::fs::rename(&tmp, &file));
        written.map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store's text reads back as written; what is not understood is
    /// left out, and a text without the header is empty.
    #[test]
    fn a_store_reads_back_as_written() {
        let mut s = Store { signer: "12AB 34CD".into(), ..Store::default() };
        assert!(s.put("C:\\DOCS\\A B.TXT", true, true));
        assert!(s.put("D:\\X.CSV", false, false));
        s.allow(&["network server".into(), "network server".into(), " padded".into(), "write D:".into()]);
        assert_eq!(s.not_allowed(&["write D:".into(), "write E:".into()]), ["write E:"]);
        let text = s.render();
        assert_eq!(text, "warpine-grants 1\nsigner 12AB 34CD\nallowed network server\nallowed write D:\nkeep rw C:\\DOCS\\A B.TXT\nonce ro D:\\X.CSV\n");
        assert_eq!(Store::parse(&text), Ok(s));
        let odd = format!("{text}later line\nkeep rx C:\\Y\nkeep rw relative\\path\nonce ro C:\\..\\UP\nkeep ro C:\\OK.TXT\r\n");
        let read = Store::parse(&odd).unwrap();
        assert_eq!(read.grants.len(), 3);
        assert!(read.allows("c:\\ok.txt", false) && !read.allows("C:\\OK.TXT", true));
        assert_eq!(Store::parse("something else\nkeep rw C:\\A\n"), Ok(Store::default()));
        assert_eq!(Store::parse(""), Ok(Store::default()));
    }

    /// Grants widen and never narrow; the oldest goes past the limit;
    /// paths that are no file's are refused.
    #[test]
    fn grants_widen_and_are_bounded() {
        let mut s = Store::default();
        assert!(s.put("C:\\A.TXT", false, false));
        assert!(!s.allows("C:\\A.TXT", true) && s.allows("c:\\a.txt", false) && !s.allows("C:\\B.TXT", false));
        assert!(s.put("c:\\a.txt", true, true) && s.put("C:\\A.TXT", false, false));
        assert_eq!(s.grants, [Grant { path: "C:\\A.TXT".into(), write: true, kept: true }]);
        for bad in ["", "C:", "C:\\", "A.TXT", "C:A.TXT", "C:\\A\\", "C:\\A\\\\B", "C:\\A\\..\\B", "C:\\A*", "C:\\A\nB", "\\\\SRV\\A"] {
            assert!(!s.put(bad, false, false), "{bad:?}");
        }
        assert!(!s.put(&format!("C:\\{}", "A".repeat(MAX_PATH)), false, false));
        for i in 0..MAX_GRANTS { assert!(s.put(&format!("C:\\F{i}"), false, true)); }
        assert_eq!(s.grants.len(), MAX_GRANTS);
        assert!(!s.allows("C:\\A.TXT", false), "the oldest went");
        assert!(s.take("c:\\f5") && !s.take("C:\\F5"));
    }

    /// A run begins: the last run's `once` grants go, and a store of
    /// another signer is emptied, its answer too.
    #[test]
    fn a_run_drops_what_was_for_the_last_one() {
        let mut s = Store { signer: "AAAA".into(), allowed: vec!["network server".into()], ..Store::default() };
        s.put("C:\\KEPT", true, true);
        s.put("C:\\ONCE", true, false);
        s.begin_run("AAAA");
        assert!(s.allowed.len() == 1 && s.allows("C:\\KEPT", true) && !s.allows("C:\\ONCE", false));
        s.begin_run(UNSIGNED);
        assert_eq!(s, Store { signer: UNSIGNED.into(), ..Store::default() });
    }

    /// The user takes the allowed dangerous grants back (round ten K1):
    /// the next start asks about them again; the file grants stay.
    #[test]
    fn allowed_grants_are_taken_back() {
        let mut s = Store { signer: "AAAA".into(), ..Store::default() };
        s.allow(&["network server".into(), "write D:".into()]);
        s.put("C:\\KEPT", true, true);
        assert_eq!(s.forget_allowed(), ["network server", "write D:"]);
        assert_eq!(s.not_allowed(&["network server".into()]), ["network server"]);
        assert!(s.allows("C:\\KEPT", true) && s.signer == "AAAA");
        assert!(s.forget_allowed().is_empty());
        let t = tempfile::tempdir().unwrap();
        assert_eq!(update(t.path(), "org.example.app", |s| { s.allow(&["network server".into()]); }), Ok(()));
        assert_eq!(update(t.path(), "org.example.app", |s| s.forget_allowed()), Ok(vec!["network server".to_string()]));
        assert!(load(t.path(), "org.example.app").unwrap().allowed.is_empty());
    }

    /// The stores are files of a directory made for the user alone, named
    /// by package IDs only, changed under its lock.
    #[test]
    fn stores_are_kept_per_package() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("state/warpine-package-grants");
        assert_eq!(dir_beside(&t.path().join("state/warpine")).as_deref(), Some(dir.as_path()));
        assert_eq!(dir_beside(Path::new("relative/warpine")), None);
        assert_eq!(load(&dir, "org.example.app"), Ok(Store::default()));
        assert_eq!(update(&dir, "org.example.app", |s| { s.begin_run(UNSIGNED); s.put("C:\\A.TXT", true, true) }), Ok(true));
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(dir.join("org.example.app")).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(load(&dir, "org.example.app").unwrap().allows("C:\\A.TXT", true));
        assert!(!load(&dir, "org.example.other").unwrap().allows("C:\\A.TXT", false));
        for bad in ["", "../x", "a/b", ".hidden", "a b"] {
            assert!(update(&dir, bad, |_| ()).is_err(), "{bad:?}");
            assert_eq!(load(&dir, bad), Ok(Store::default()));
        }
        // A store longer than the bound is read up to it.
        std::fs::write(dir.join("org.example.big"), format!("{HEADER}\n{}", "keep ro C:\\F\n".repeat(MAX_BYTES / 8))).unwrap();
        assert_eq!(load(&dir, "org.example.big").unwrap().grants.len(), 1);
    }
    /// A store a newer Warpine wrote, whatever follows its first line, is
    /// neither read as empty nor written over (ADR-0252).
    #[test]
    fn a_newer_warpines_store_stays_as_it_is() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("org.example.app");
        for rest in [&b"keep rw C:\\A.TXT\n"[..], b"\xFF\xFE", b""] {
            let bytes = [b"warpine-grants 2\n", rest].concat();
            std::fs::write(&file, &bytes).unwrap();
            let e = load(t.path(), "org.example.app").unwrap_err();
            assert!(e.contains("org.example.app: format 2 needs a newer Warpine"), "{e}");
            assert_eq!(update(t.path(), "org.example.app", |s| s.put("C:\\B.TXT", true, true)), Err(e));
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
        }
        // Damaged, it is one without grants, as before.
        std::fs::write(&file, b"warpine-grants 1\n\xFF").unwrap();
        assert_eq!(load(t.path(), "org.example.app"), Ok(Store::default()));
    }
}
