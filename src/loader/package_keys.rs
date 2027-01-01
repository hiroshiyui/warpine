// SPDX-License-Identifier: GPL-3.0-or-later
//! The keys packages were signed with (ADR-0165 item 8, ADR-0226 items 4
//! and 5): an ID keeps the key it was first signed with, and the user may
//! trust that key for that ID.
//!
//! Kept in Warpine's state directory ([`super::vfs_package::package_keys_dir`]),
//! which a package's process may only read:
//! - **`ID`:** the package ID's [`Record`]. An old key is its 64
//!   hexadecimal digits alone; an OpenPGP key
//!
//!   ```text
//!   warpine-package-key 2
//!   openpgp SHA-256-OF-THE-PRIMARY-KEY FINGERPRINT
//!   trusted
//!   ```
//!
//!   the last line only when the user trusts it for this ID.
//! - **`.cert-SHA-256`:** what is known of a primary key, its certificate
//!   condensed. It stays when an ID is forgotten, so a revocation once
//!   seen is not lost.

use std::path::{Path, PathBuf};

use crate::wap::pgp::{self, Certificate, Signer};
use crate::kept_format::{later, needs_newer};
use crate::wap::sig::{self, Checked, Status};

const HEADER: &str = "warpine-package-key 2";
const NAME: &str = "warpine-package-key";
const FORMAT: u32 = 2;
const OPENPGP: &str = "openpgp ";
const TRUSTED: &str = "trusted";
const CERTIFICATE_PREFIX: &str = ".cert-";
/// The most bytes of a record read.
const MAX_RECORD: u64 = 1024;
/// The digits of a version 4 fingerprint.
const FINGERPRINT_DIGITS: usize = 40;

/// The key a package ID is held to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// A raw key of `WAP.SIG`.
    Old([u8; 32]),
    /// An OpenPGP primary key.
    OpenPgp { primary: [u8; 32], fingerprint: String, trusted: bool },
}

impl std::fmt::Display for Record {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Old(key) => f.write_str(&sig::fingerprint(key)),
            Self::OpenPgp { fingerprint, .. } => f.write_str(&pgp::grouped(fingerprint)),
        }
    }
}

impl Record {
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines().map(str::trim_end);
        let first = lines.next()?;
        if first != HEADER { return hash_of(first).filter(|_| lines.next().is_none()).map(Self::Old); }
        let (primary, fingerprint) = lines.next()?.strip_prefix(OPENPGP)?.split_once(' ')?;
        let trusted = match lines.next() {
            None => false,
            Some(TRUSTED) => true,
            Some(_) => return None,
        };
        if lines.next().is_some() { return None; }
        Some(Self::OpenPgp { primary: hash_of(primary)?, fingerprint: full_fingerprint(fingerprint)?, trusted })
    }

    fn render(&self) -> String {
        match self {
            Self::Old(key) => hex(key) + "\n",
            Self::OpenPgp { primary, fingerprint, trusted } =>
                format!("{HEADER}\n{OPENPGP}{} {fingerprint}\n{}", hex(primary), if *trusted { "trusted\n" } else { "" }),
        }
    }

    /// The record of `signer`'s key, not trusted yet.
    fn of(signer: &Signer) -> Self {
        Self::OpenPgp { primary: signer.primary, fingerprint: signer.fingerprint.clone(), trusted: false }
    }
}

/// The record an ID has after a package signed as `signed`, `known` being
/// the one before; the error says why the package is refused.
/// - An OpenPGP signer is recorded, never the old key beside it: anybody
///   can add a `WAP.SIG` to a package.
/// - An ID held to an old key moves to the OpenPGP key of a package that
///   key has signed as well, and never back.
fn after(known: Option<&Record>, signed: &Checked) -> Result<Option<Record>, String> {
    let old = match signed.old {
        Status::Signed(key) => Some(Record::Old(key)),
        Status::Unsigned => None,
    };
    let new = signed.openpgp.as_ref().map(Record::of);
    let holds = match (known, &new) {
        (None, _) => true,
        (Some(k @ Record::Old(_)), _) => old.as_ref() == Some(k),
        (Some(Record::OpenPgp { primary, .. }), Some(Record::OpenPgp { primary: now, .. })) => primary == now,
        (Some(Record::OpenPgp { .. }), _) => false,
    };
    match (known, new.or(old)) {
        (Some(k @ Record::OpenPgp { .. }), _) if holds => Ok(Some(k.clone())),
        (_, now) if holds => Ok(now),
        (Some(k), Some(now)) => Err(format!("signed by {now}, but this package's ID was signed by {k} before")),
        (Some(k), None) => Err(format!("unsigned, but this package's ID was signed by {k} before")),
        (None, _) => Ok(None),
    }
}

/// Whether a package signed as `signed` may take the place of the one of
/// its ID signed as `installed`: the rule of the recorded key, for a
/// package that never ran and has none (ADR-0232).
pub fn may_replace(installed: &Checked, signed: &Checked) -> Result<(), String> {
    let held = after(None, installed)?;
    after(held.as_ref(), signed).map(drop)
}

/// What is known of a package's key before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    /// The ID was held to a key before.
    pub known: bool,
    /// The user trusts the key for the ID.
    pub trusted: bool,
}

/// The directory of the records.
pub struct PackageKeys {
    dir: PathBuf,
}

impl PackageKeys {
    pub fn at(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf() }
    }

    /// Warpine's own; `None` without a state directory.
    pub fn here() -> Option<Self> {
        super::vfs_package::package_keys_dir().map(|dir| Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Hold the directory's lock: a check and the record it leads to are
    /// one step (code review 2026-12-06: two first starts with different
    /// keys could both pass). A process that cannot make the directory (a
    /// package's, read only to it) finds it made, or no key to check.
    fn lock(&self) -> Result<Option<std::fs::File>, String> {
        let _ = std::fs::create_dir_all(&self.dir);
        let Ok(dir) = std::fs::File::open(&self.dir) else { return Ok(None) };
        dir.lock().map_err(|e| format!("{}: {e}", self.dir.display()))?;
        Ok(Some(dir))
    }

    /// Package `id`'s record.
    pub fn record(&self, id: &str) -> Result<Option<Record>, String> {
        crate::wap::manifest::check_id(id)?;
        let file = self.dir.join(id);
        let Some(bytes) = read(&file, MAX_RECORD)? else { return Ok(None) };
        let first = bytes.split(|&b| b == b'\n').next().and_then(|l| std::str::from_utf8(l).ok()).unwrap_or("");
        if let Some(version) = later(first, NAME, FORMAT) { return Err(format!("{}: {}", file.display(), needs_newer(version, FORMAT))); }
        std::str::from_utf8(&bytes).ok().and_then(Record::parse).map(Some).ok_or_else(|| format!("{}: not a key", file.display()))
    }

    /// Every ID with its record, or why that cannot be read, by ID.
    pub fn records(&self) -> Vec<(String, Result<Record, String>)> {
        let mut ids: Vec<String> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten()
            .filter_map(|e| e.file_name().into_string().ok()).filter(|n| crate::wap::manifest::check_id(n).is_ok()).collect();
        ids.sort();
        ids.into_iter().filter_map(|id| self.record(&id).transpose().map(|r| (id, r))).collect()
    }

    fn certificate_file(&self, primary: &[u8; 32]) -> PathBuf {
        self.dir.join(format!("{CERTIFICATE_PREFIX}{}", hex(primary)))
    }

    /// What is known of the key whose primary key's SHA-256 is `primary`.
    /// One that cannot be read is an error: it may hold a revocation.
    pub fn certificate(&self, primary: &[u8; 32]) -> Result<Option<Certificate>, String> {
        let file = self.certificate_file(primary);
        let Some(bytes) = read(&file, pgp::MAX_CERTIFICATE as u64)? else { return Ok(None) };
        Certificate::parse(&bytes).and_then(|c| if c.primary_hash() == *primary { Ok(Some(c)) } else { Err("another key's".into()) })
            .map_err(|e| format!("what is known of the key cannot be read: {}: {e}", file.display()))
    }

    /// Add `certificate` to what is known of its key, under the lock.
    fn learn(&self, certificate: &Certificate) -> Result<Certificate, String> {
        let primary = certificate.primary_hash();
        let known = self.certificate(&primary)?;
        let before = known.as_ref().map(Certificate::to_bytes);
        let mut sum = match known {
            None => certificate.clone(),
            Some(mut known) => { known.add(certificate)?; known }
        };
        sum = sum.condensed()?;
        let bytes = sum.to_bytes();
        // Written when there is something new alone: a package's process
        // may not write here.
        if before.as_ref() != Some(&bytes) { self.write(&self.certificate_file(&primary), &bytes)?; }
        Ok(sum)
    }

    fn write(&self, file: &Path, bytes: &[u8]) -> Result<(), String> {
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default().trim_start_matches('.');
        let tmp = self.dir.join(format!(".{name}.new"));
        // On the disk before it takes the old one's place: a torn
        // certificate would refuse the key's packages.
        let written = std::fs::File::create(&tmp).and_then(|mut f| { std::io::Write::write_all(&mut f, bytes)?; f.sync_all() });
        written.and_then(|()| std::fs::rename(&tmp, file)).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// Whether package `id`, signed as `signed`, may be the one its ID's
    /// key is of. Records nothing.
    pub fn judge(&self, id: &str, signed: &Checked) -> Result<Standing, String> {
        let known = self.record(id)?;
        let now = after(known.as_ref(), signed).map_err(|e| format!("{e}; `warpine {} {id}` forgets that key", crate::package_trust::FORGET_KEY_SWITCH))?;
        Ok(Standing { known: known.is_some(), trusted: matches!(now, Some(Record::OpenPgp { trusted: true, .. })) })
    }

    /// [`Self::judge`], and whether package `starter`, if one started it,
    /// may start it: only its own ID, one whose author's key is recorded,
    /// or one the user allowed, so it cannot borrow another package's data
    /// folder (code review 2026-12-06). Asked before the key is recorded:
    /// otherwise a package refused once would be known the next time.
    pub fn admit(&self, id: &str, signed: &Checked, starter: Option<&str>) -> Result<Standing, String> {
        use super::vfs_package::{may_start_from, start_allowed};
        let standing = self.judge(id, signed)?;
        let allowed = starter.is_some_and(|s| start_allowed(&self.dir, s, id));
        may_start_from(starter, id, signed, standing.known, allowed)?;
        Ok(standing)
    }

    /// Hold package `id` to the key it is signed with, judged once more,
    /// and keep what its certificate says. `trust`: the user trusts that
    /// key for the ID. Refused when the key was revoked since the package
    /// was checked: a question may have waited long.
    pub fn keep(&self, id: &str, signed: &Checked, trust: bool) -> Result<(), String> {
        let _lock = self.lock()?;
        self.judge(id, signed)?;
        let known = self.record(id)?;
        let mut now = after(known.as_ref(), signed)?;
        if let Some(Record::OpenPgp { trusted, .. }) = &mut now { *trusted |= trust; }
        if let Some(bytes) = &signed.certificate {
            match (Certificate::parse(bytes).and_then(|c| self.learn(&c)), &signed.openpgp) {
                (Ok(known), Some(signer)) => known.still_allows(signer)?,
                (Ok(_), None) => {}
                (Err(e), _) => log::warn!("package {id}: what its signer's certificate says was not kept: {e}"),
            }
        }
        match now {
            Some(now) if known.as_ref() != Some(&now) => self.write(&self.dir.join(id), now.render().as_bytes()),
            _ => Ok(()),
        }
    }

    /// Trust the key recorded for `id`, whose fingerprint must be
    /// `fingerprint`, for it; or with `None` no longer.
    pub fn set_trust(&self, id: &str, fingerprint: Option<&str>) -> Result<Record, String> {
        let _lock = self.lock()?;
        let mut record = self.record(id)?.ok_or_else(|| format!("no key is recorded for package {id}"))?;
        let Record::OpenPgp { fingerprint: own, trusted, .. } = &mut record else {
            return Err(format!("package {id} is held to an old key, {record}, which has no trust to give or take"));
        };
        if fingerprint.is_some_and(|f| f != own.as_str()) {
            return Err(format!("package {id} is held to another key, {}", pgp::grouped(own)));
        }
        *trusted = fingerprint.is_some();
        self.write(&self.dir.join(id), record.render().as_bytes())?;
        Ok(record)
    }

    /// Forget the key `id` is held to: the record, if there was one.
    pub fn forget(&self, id: &str) -> Result<Option<Record>, String> {
        crate::wap::manifest::check_id(id)?;
        let _lock = self.lock()?;
        let file = self.dir.join(id);
        // One that cannot be read is what a user may want to be rid of.
        let known = self.record(id);
        match std::fs::remove_file(&file) {
            Ok(()) => known,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    /// Learn from `certificate` (`gpg --export`), of a key held already:
    /// the IDs held to it, and the certificate as it is known now.
    pub fn import(&self, certificate: &Certificate) -> Result<(Vec<String>, Certificate), String> {
        let _lock = self.lock()?;
        let primary = certificate.primary_hash();
        let ids: Vec<String> = self.records().into_iter()
            .filter(|(_, r)| matches!(r, Ok(Record::OpenPgp { primary: p, .. }) if *p == primary)).map(|(id, _)| id).collect();
        if ids.is_empty() && self.certificate(&primary)?.is_none() {
            return Err(format!("no package is held to key {}; a package's key is learnt from the package", pgp::grouped(&certificate.fingerprint())));
        }
        Ok((ids, self.learn(certificate)?))
    }
}

/// `file`'s contents, at most `most` bytes; `None` when there is no file.
fn read(file: &Path, most: u64) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let said = |e: std::io::Error| format!("{}: {e}", file.display());
    let open = match std::fs::File::open(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        open => open.map_err(said)?,
    };
    let mut bytes = Vec::new();
    open.take(most + 1).read_to_end(&mut bytes).map_err(said)?;
    if bytes.len() as u64 > most { return Err(format!("{}: too long", file.display())); }
    Ok(Some(bytes))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 32 bytes in hexadecimal.
fn hash_of(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() { *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?; }
    Some(out)
}

/// A whole fingerprint as people write one, spaces and all, in the form
/// kept. A part of one is none: another key may share it.
pub fn full_fingerprint(text: &str) -> Option<String> {
    let digits: String = text.split_whitespace().collect::<String>().to_ascii_uppercase();
    (digits.len() == FINGERPRINT_DIGITS && digits.bytes().all(|b| b.is_ascii_hexdigit())).then_some(digits)
}

/// The signer of a package signed as `signed`, as the permission store
/// names it.
pub fn store_name(signed: &Checked) -> String {
    match (&signed.openpgp, &signed.old) {
        (Some(s), _) => hex(&s.primary),
        (None, Status::Signed(key)) => sig::fingerprint(key),
        (None, Status::Unsigned) => crate::permission_store::UNSIGNED.to_string(),
    }
}

/// What the user granted a package under its old key stays its own when
/// that key signs it beside an OpenPGP one.
pub fn move_grants(store: &mut crate::permission_store::Store, signed: &Checked) {
    if let (Some(_), Status::Signed(old)) = (&signed.openpgp, &signed.old) && store.signer == sig::fingerprint(old) {
        store.signer = store_name(signed);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::wap::zip;

    pub const ID: &str = "org.example.signed";
    const GOOD: u64 = 1_750_000_000; // 2025-06-15, see `wap::pgp`'s tests

    fn certificate(name: &str) -> Certificate {
        let file = format!("{}/tests/pgp/{name}.key", env!("CARGO_MANIFEST_DIR"));
        Certificate::parse(&std::fs::read(file).unwrap()).unwrap()
    }

    /// As a package signed with OpenPGP by `key`, and with old key `old`.
    pub fn signed(key: Option<&str>, old: Option<u8>) -> Checked {
        let cert = key.map(certificate);
        let signer = cert.as_ref().map(|c| Signer {
            fingerprint: c.fingerprint(), primary: c.primary_hash(), signing_key: c.fingerprint(), name: c.name(), made: 0, warnings: Vec::new(),
        });
        Checked { old: old.map_or(Status::Unsigned, |n| Status::Signed([n; 32])), openpgp: signer,
                  certificate: cert.map(|c| c.condensed().unwrap().to_bytes()) }
    }

    fn keys() -> (tempfile::TempDir, PackageKeys) {
        let dir = tempfile::tempdir().unwrap();
        let keys = PackageKeys::at(&dir.path().join("keys"));
        (dir, keys)
    }

    fn standing(known: bool, trusted: bool) -> Result<Standing, String> {
        Ok(Standing { known, trusted })
    }

    #[test]
    fn an_id_keeps_its_old_key() {
        let (_dir, keys) = keys();
        let (none, a, b) = (signed(None, None), signed(None, Some(1)), signed(None, Some(2)));
        keys.keep(ID, &none, false).unwrap();
        assert_eq!(keys.record(ID), Ok(None), "unsigned, nothing recorded");
        assert_eq!(keys.judge(ID, &a), standing(false, false));
        assert_eq!(keys.record(ID), Ok(None), "judging records nothing");
        keys.keep(ID, &a, false).unwrap();
        // As Warpine before OpenPGP wrote it.
        assert_eq!(std::fs::read_to_string(keys.dir().join(ID)).unwrap(), "01".repeat(32) + "\n");
        assert_eq!(keys.judge(ID, &a), standing(true, false));
        for (other, why) in [(&b, "signed by"), (&none, "unsigned"), (&signed(Some("good"), None), "signed by"), (&signed(Some("good"), Some(2)), "signed by")] {
            let e = keys.judge(ID, other).unwrap_err();
            assert!(e.starts_with(why) && e.contains("was signed by") && e.contains("--forget-package-key org.example.signed"), "{e}");
            assert!(keys.keep(ID, other, true).is_err());
        }
        assert_eq!(keys.judge("other.id", &b), standing(false, false), "another ID");
        assert!(keys.judge("../escape", &none).is_err() && keys.keep("../escape", &a, false).is_err() && keys.forget("../escape").is_err());
    }

    #[test]
    fn an_openpgp_signer_is_recorded_and_never_the_old_key_beside_it() {
        let (_dir, keys) = keys();
        // Anybody can add an old signature to a package.
        keys.keep(ID, &signed(Some("good"), Some(9)), false).unwrap();
        assert!(matches!(keys.record(ID), Ok(Some(Record::OpenPgp { trusted: false, .. }))));
        assert_eq!(keys.judge(ID, &signed(Some("good"), None)), standing(true, false));
        assert_eq!(keys.judge(ID, &signed(Some("extended"), Some(3))), standing(true, false), "the same primary key");
        for other in [signed(None, Some(9)), signed(Some("never"), None), signed(Some("never"), Some(9)), signed(None, None)] {
            assert!(keys.judge(ID, &other).unwrap_err().contains("was signed by"), "{other:?}");
        }
    }

    #[test]
    fn an_id_moves_from_its_old_key_and_never_back() {
        let (_dir, keys) = keys();
        keys.keep(ID, &signed(None, Some(1)), false).unwrap();
        let both = signed(Some("good"), Some(1));
        assert_eq!(keys.judge(ID, &both), standing(true, false));
        keys.keep(ID, &both, false).unwrap();
        assert!(keys.judge(ID, &signed(Some("good"), None)).is_ok());
        assert!(keys.judge(ID, &signed(None, Some(1))).is_err(), "never back");
        // The user's grants move with it, another signer's do not.
        let store = |signer: String| crate::permission_store::Store { signer, allowed: vec!["network server".into()], ..Default::default() };
        let mut mine = store(store_name(&signed(None, Some(1))));
        move_grants(&mut mine, &both);
        assert_eq!(mine.signer, store_name(&signed(Some("good"), None)));
        let mut others = store(store_name(&signed(None, Some(2))));
        move_grants(&mut others, &both);
        assert_eq!(others.signer, store_name(&signed(None, Some(2))));
        assert_eq!(crate::permission_store::Store::parse(&mine.render()), Ok(mine), "the name fits the store");
    }

    /// A package cannot start one it signed itself under another's ID by
    /// trying twice.
    #[test]
    fn a_package_refused_to_its_starter_is_not_known_afterwards() {
        let (_dir, keys) = keys();
        let theirs = signed(Some("good"), None);
        for _ in 0..2 { assert!(keys.admit(ID, &theirs, Some("org.example.other")).unwrap_err().contains("--allow-package-start")); }
        assert_eq!(keys.admit(ID, &theirs, Some(ID)), standing(false, false), "its own ID");
        assert_eq!(keys.admit(ID, &theirs, None), standing(false, false), "by the user");
        keys.keep(ID, &theirs, false).unwrap();
        assert_eq!(keys.admit(ID, &theirs, Some("org.example.other")), standing(true, false));
        assert!(keys.admit(ID, &signed(Some("never"), None), Some(ID)).is_err());
        super::super::vfs_package::set_start_allowed(keys.dir(), "org.example.other", "un.signed", true).unwrap();
        assert_eq!(keys.admit("un.signed", &signed(None, None), Some("org.example.other")), standing(false, false), "allowed by the user");
    }

    #[test]
    fn trust_is_for_the_key_and_the_id() {
        let (_dir, keys) = keys();
        let good = signed(Some("good"), None);
        let print = good.openpgp.as_ref().unwrap().fingerprint.clone();
        assert!(keys.set_trust(ID, Some(&print)).unwrap_err().contains("no key is recorded"));
        keys.keep(ID, &good, true).unwrap();
        keys.keep("other.id", &good, false).unwrap();
        assert_eq!((keys.judge(ID, &good), keys.judge("other.id", &good)), (standing(true, true), standing(true, false)));
        // Kept through later starts, taken back, given again by the right
        // fingerprint alone.
        keys.keep(ID, &good, false).unwrap();
        assert_eq!(keys.judge(ID, &good), standing(true, true));
        keys.set_trust(ID, None).unwrap();
        assert_eq!(keys.judge(ID, &good), standing(true, false));
        assert!(keys.set_trust(ID, Some(&"A".repeat(40))).unwrap_err().contains("another key"));
        keys.set_trust(ID, Some(&print)).unwrap();
        assert_eq!(keys.judge(ID, &good), standing(true, true));
        // An old key has none.
        keys.keep("old.id", &signed(None, Some(1)), true).unwrap();
        assert!(keys.set_trust("old.id", None).unwrap_err().contains("old key"));
        // Forgotten, another key may come, without the trust.
        assert!(matches!(keys.forget(ID), Ok(Some(Record::OpenPgp { .. }))));
        assert_eq!((keys.forget(ID), keys.judge(ID, &signed(Some("never"), None))), (Ok(None), standing(false, false)));
        assert_eq!(keys.records().into_iter().map(|(id, _)| id).collect::<Vec<_>>(), ["old.id", "other.id"], "certificates are no records");
    }

    #[test]
    fn a_damaged_record_or_certificate_refuses() {
        let (_dir, keys) = keys();
        let good = signed(Some("good"), None);
        keys.keep(ID, &good, false).unwrap();
        let primary = good.openpgp.as_ref().unwrap().primary;
        let line = std::fs::read_to_string(keys.dir().join(ID)).unwrap();
        assert_eq!(Record::parse(&(line.clone() + "trusted\n")).map(|r| r.render()), Some(line.clone() + "trusted\n"));
        for bad in ["junk", "", HEADER, &line[..line.len() - 5], &(line.clone() + "perhaps\n"), &(line.clone() + "trusted\nmore\n"), &("01".repeat(32) + "\n\nmore"), &"é".repeat(32), &"1".repeat(2000)] {
            std::fs::write(keys.dir().join(ID), bad).unwrap();
            let e = keys.judge(ID, &good).unwrap_err();
            assert!(e.contains("not a key") || e.contains("too long"), "{bad:?}: {e}");
        }
        assert!(keys.records()[0].1.is_err());
        // A newer Warpine's: said so, and kept as it is (ADR-0252).
        let newer = "warpine-package-key 3\nsomething new\n";
        std::fs::write(keys.dir().join(ID), newer).unwrap();
        assert!(keys.judge(ID, &good).unwrap_err().contains("format 3 needs a newer Warpine"));
        assert!(keys.keep(ID, &good, true).is_err() && keys.set_trust(ID, None).is_err());
        assert_eq!(std::fs::read_to_string(keys.dir().join(ID)).unwrap(), newer);
        assert!(keys.forget(ID).is_err() && keys.record(ID) == Ok(None), "but it can be forgotten");
        // Another's certificate in its place, and none at all.
        for bad in [certificate("never").to_bytes(), b"junk".to_vec()] {
            std::fs::write(keys.certificate_file(&primary), bad).unwrap();
            assert!(keys.certificate(&primary).err().unwrap().contains("cannot be read"));
        }
    }

    /// The certificates grow: an extension or a revocation once seen, in a
    /// package or an import, is never lost to an older copy.
    #[test]
    fn what_a_certificate_said_is_kept() {
        let (_dir, keys) = keys();
        let good = signed(Some("good"), None);
        let primary = good.openpgp.as_ref().unwrap().primary;
        let known = || keys.certificate(&primary).unwrap().unwrap();
        assert!(keys.import(&certificate("extended")).err().unwrap().contains("no package is held"));
        assert!(!keys.certificate_file(&primary).exists());
        keys.keep(ID, &good, false).unwrap();
        assert_eq!(known().standing(GOOD), certificate("good").standing(GOOD));
        keys.keep(ID, &signed(Some("extended"), None), false).unwrap();
        let extended = known().standing(GOOD);
        assert!(extended == certificate("extended").standing(GOOD) && extended != certificate("good").standing(GOOD));
        let written = std::fs::metadata(keys.certificate_file(&primary)).unwrap().modified().unwrap();
        keys.keep(ID, &good, false).unwrap();
        assert_eq!(known().standing(GOOD), extended, "not shortened by an older copy");
        assert_eq!(std::fs::metadata(keys.certificate_file(&primary)).unwrap().modified().unwrap(), written, "nothing new, nothing written");
        let (ids, now) = keys.import(&certificate("revoked1")).unwrap();
        assert_eq!((ids, now.standing(GOOD)), (vec![ID.to_string()], "revoked".to_string()));
        // Kept when the ID is forgotten, and learnt from no more.
        keys.forget(ID).unwrap();
        keys.import(&certificate("extended")).unwrap();
        assert_eq!(known().standing(GOOD), "revoked");
    }

    /// A package is judged by what is known of its signer, not by the
    /// certificate it brings alone.
    #[test]
    fn a_package_is_judged_by_the_certificate_kept() {
        let (_dir, keys) = keys();
        let file = |name: &str| std::fs::read(format!("{}/tests/pgp/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let package = crate::wap::sig::tests::signed_with_openpgp(&file("good.key"), &file("package.sig"));
        let bytes = zip::write(&package).unwrap();
        let check = |keys: &PackageKeys| {
            let archive = zip::Archive::parse(&bytes).unwrap();
            sig::check_all(&archive, &|primary| keys.certificate(primary), 1_770_000_000)
        };
        assert_eq!(check(&keys).unwrap().warnings().len(), 1, "expired");
        keys.keep(ID, &check(&keys).unwrap(), false).unwrap();
        keys.import(&certificate("extended")).unwrap();
        let checked = check(&keys).unwrap();
        assert!(checked.warnings().is_empty());
        assert_eq!(checked.certificate, Some(keys.certificate(&checked.openpgp.as_ref().unwrap().primary).unwrap().unwrap().to_bytes()));
        keys.import(&certificate("revoked1")).unwrap();
        assert!(check(&keys).unwrap_err().contains("revoked"));
        // Checked before, and kept after: the user's answer took long.
        assert!(keys.keep(ID, &checked, true).unwrap_err().contains("revoked"));
        assert!(!keys.record(ID).unwrap().unwrap().render().contains("trusted"));
    }

    #[test]
    fn fingerprints_are_given_whole() {
        let whole = "0123456789ABCDEF0123456789ABCDEF01234567";
        assert_eq!(full_fingerprint(" 0123 4567 89ab CDEF 0123  4567 89AB CDEF 0123 4567 ").as_deref(), Some(whole));
        assert!([&whole[..39], &whole[24..], "", &format!("{whole}0"), &whole.replace('0', "x")].iter().all(|f| full_fingerprint(f).is_none()));
    }
}
