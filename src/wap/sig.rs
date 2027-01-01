// SPDX-License-Identifier: GPL-3.0-or-later
//! A package's signatures. The OpenPGP one (ADR-0226): the certificate in
//! `WAP.KEY`, the signature in `WAP.PGP`, judged by [`super::pgp`]. And the
//! old one, `WAP.SIG` (ADR-0165, item 8; step 7): an Ed25519 public key and
//! its signature over a digest of every other entry. Shared by `wap` (sign,
//! verify) and Warpine (the check before a package runs; which key an ID
//! keeps is `loader/package_keys.rs`'s).
//!
//! The OpenPGP signature is over [`OPENPGP_DOMAIN`] and the digest below
//! of the entries other than `WAP.PGP` and `WAP.SIG`; the old one covers
//! `WAP.KEY` and `WAP.PGP` as any entry.
//!
//! The old format, Warpine's own (unverified):
//! - **The digest:** the entries other than `WAP.SIG`, folders left out,
//!   sorted by name; for each, its name's length (`u32`, little-endian),
//!   its name and the SHA-256 of its contents; the SHA-256 of all that.
//! - **What is signed:** [`DOMAIN`] followed by the digest.
//! - **`WAP.SIG`:** [`MAGIC`], the 32-byte public key, the 64-byte signature.
//! - **A key file:** [`KEY_MAGIC`]'s line, then the 32-byte secret seed in
//!   hexadecimal on a line of its own.
//! - **A fingerprint:** the first 8 bytes of the public key's SHA-256, as
//!   four groups of four hexadecimal digits.

use ed25519_dalek::{Signer as _, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

use super::pgp::{self, Certificate, Signer, Warning};
use super::zip::{self, Archive};
use super::{CERTIFICATE_NAME, OPENPGP_NAME, SIGNATURE_NAME};

/// `WAP.SIG`'s first bytes.
pub const MAGIC: &[u8; 8] = b"WAPSIG1\0";
/// Where the format's digit is in [`MAGIC`].
const DIGIT: usize = 6;
/// `WAP.SIG`'s size.
pub const SIG_LEN: usize = MAGIC.len() + 32 + 64;
/// What precedes the digest in the signed message, so a package's
/// signature is never another protocol's.
pub const DOMAIN: &[u8] = b"Warpine Application Package, signature 1\0";
/// The same for the OpenPGP signature.
pub const OPENPGP_DOMAIN: &[u8] = b"Warpine Application Package, signature 2\0";
/// The entries each signature leaves out of its digest.
const NOT_IN_OLD: &[&str] = &[SIGNATURE_NAME];
const NOT_IN_OPENPGP: &[&str] = &[OPENPGP_NAME, SIGNATURE_NAME];
/// A key file's first line.
pub const KEY_MAGIC: &str = "WARPINE WAP KEY 1";

/// A package's signature: who signed it and the signature itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub key: [u8; 32],
    pub signature: [u8; 64],
}

/// What a package's signature says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Unsigned,
    /// Signed, and the signature holds: by this key.
    Signed([u8; 32]),
}

/// A package's signatures, checked: the old one and the OpenPGP one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub old: Status,
    pub openpgp: Option<Signer>,
    /// The OpenPGP signer's certificate as it was judged, with what was
    /// known of it before, condensed: what is worth keeping of it.
    pub certificate: Option<Vec<u8>>,
}

impl Checked {
    /// What is wrong with the key that speaks for the package. An old key
    /// has no date to expire on; beside an OpenPGP signature it only helps
    /// an ID over to that one.
    pub fn warnings(&self) -> Vec<Warning> {
        match (&self.openpgp, &self.old) {
            (Some(s), _) => s.warnings.clone(),
            (None, Status::Signed(_)) => vec![Warning::NeverExpires],
            (None, Status::Unsigned) => Vec::new(),
        }
    }
}

/// The old signature's digest of `entries` (name and contents), `WAP.SIG`
/// and folders (names ending in `/`) left out.
pub fn digest<'a>(entries: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> [u8; 32] {
    digest_of_hashes(entries.into_iter().map(|(name, contents)| (name, Sha256::digest(contents).into())), NOT_IN_OLD)
}

/// What the OpenPGP signature of a package of `entries` is made over.
/// `wap sign`'s; a check reads the package once for both signatures.
#[allow(dead_code)]
pub fn openpgp_message<'a>(entries: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Vec<u8> {
    let digest = digest_of_hashes(entries.into_iter().map(|(name, contents)| (name, Sha256::digest(contents).into())), NOT_IN_OPENPGP);
    [OPENPGP_DOMAIN, digest.as_slice()].concat()
}

/// The digest from each entry's name and the SHA-256 of its contents, the
/// entries named in `without` left out.
fn digest_of_hashes<'a>(entries: impl IntoIterator<Item = (&'a str, [u8; 32])>, without: &[&str]) -> [u8; 32] {
    // Accepted limit (code review 2026-12-08): a folder entry (`X/`) is not
    // signed. Anyone can add or remove one in a signed package without
    // breaking its signature. The only effect is an empty folder that
    // appears in, or disappears from, the mounted package. It cannot hide
    // or replace a signed file: `Archive::parse` refuses a folder named as a
    // file (`X` and `X/`), and a file used as another entry's folder. Nor is
    // anything outside the names and contents signed: an entry's times,
    // modes, comments and extra fields, the archive's comment and the
    // entries' order. Warpine reads none of these as part of a package.
    let mut list: Vec<(&str, [u8; 32])> = entries.into_iter()
        .filter(|(name, _)| !name.ends_with('/') && !without.contains(&zip::fold(name).as_str()))
        .collect();
    list.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut all = Sha256::new();
    for (name, hash) in list {
        all.update((name.len() as u32).to_le_bytes());
        all.update(name.as_bytes());
        all.update(hash);
    }
    all.finalize().into()
}

/// The names and hashes of package `archive`'s files, each read (inflated,
/// its CRC checked) and hashed in turn, so at most one is in memory (code
/// review 2026-12-06: all of them were, up to 1 GB, in the Workplace Shell).
fn package_hashes<'a>(archive: &'a Archive<'_>) -> Result<Vec<(&'a str, [u8; 32])>, String> {
    archive.entries().iter().filter(|e| !e.is_dir())
        .map(|e| archive.read(e).map(|c| (e.name.as_str(), Sha256::digest(&c).into())).map_err(|err| err.to_string()))
        .collect()
}

fn message(digest: &[u8; 32]) -> Vec<u8> {
    [DOMAIN, digest.as_slice()].concat()
}

/// Sign `digest` with the key whose secret seed is `seed`.
pub fn sign(seed: &[u8; 32], digest: &[u8; 32]) -> Signature {
    let key = SigningKey::from_bytes(seed);
    Signature { key: key.verifying_key().to_bytes(), signature: key.sign(&message(digest)).to_bytes() }
}

/// Whether `sig` holds over `digest`.
pub fn verify(sig: &Signature, digest: &[u8; 32]) -> Result<(), String> {
    let key = VerifyingKey::from_bytes(&sig.key).map_err(|_| "the signature's key is not an Ed25519 key".to_string())?;
    key.verify(&message(digest), &ed25519_dalek::Signature::from_bytes(&sig.signature))
        .map_err(|_| "the signature does not match the package's contents".to_string())
}

/// `WAP.SIG`'s bytes.
pub fn encode(sig: &Signature) -> Vec<u8> {
    [MAGIC.as_slice(), &sig.key, &sig.signature].concat()
}

/// A `WAP.SIG` read back.
pub fn parse(bytes: &[u8]) -> Result<Signature, String> {
    if bytes.starts_with(&MAGIC[..DIGIT]) && bytes.get(DIGIT).is_some_and(|d| d.is_ascii_digit() && *d > MAGIC[DIGIT]) {
        return Err(format!("{SIGNATURE_NAME} needs a newer Warpine"));
    }
    if bytes.len() != SIG_LEN || !bytes.starts_with(MAGIC) {
        return Err(format!("{SIGNATURE_NAME} is not a signature of this format"));
    }
    let key = bytes[MAGIC.len()..MAGIC.len() + 32].try_into().expect("32 bytes");
    let signature = bytes[MAGIC.len() + 32..].try_into().expect("64 bytes");
    Ok(Signature { key, signature })
}

/// What is known already of the primary key with this SHA-256.
pub type Known<'a> = &'a dyn Fn(&[u8; 32]) -> Result<Option<Certificate>, String>;

/// Package `archive`'s signatures, each checked if it is there: an error
/// when one does not hold, whatever the other says. The OpenPGP one is
/// judged at `now`, by the package's certificate and what another copy of
/// it adds: the one `known` gives for the SHA-256 of a primary key.
pub fn check_all(archive: &Archive, known: Known, now: u64) -> Result<Checked, String> {
    let entry = |name: &str, most: usize| archive.find(name).filter(|e| !e.is_dir()).map(|e| {
        if e.size > most as u64 { return Err(format!("{name} is larger than it can be")); }
        archive.read(e).map_err(|err| err.to_string())
    }).transpose();
    let old = entry(SIGNATURE_NAME, SIG_LEN)?;
    let openpgp = match (entry(CERTIFICATE_NAME, pgp::MAX_CERTIFICATE)?, entry(OPENPGP_NAME, pgp::MAX_SIGNATURE)?) {
        (Some(key), Some(sig)) => Some((key, sig)),
        (None, None) => None,
        (Some(_), None) => return Err(format!("damaged: {CERTIFICATE_NAME} without {OPENPGP_NAME}")),
        (None, Some(_)) => return Err(format!("damaged: {OPENPGP_NAME} without {CERTIFICATE_NAME}")),
    };
    if old.is_none() && openpgp.is_none() { return Ok(Checked { old: Status::Unsigned, openpgp: None, certificate: None }); }
    let hashes = package_hashes(archive)?;
    let old = match old {
        None => Status::Unsigned,
        Some(bytes) => {
            let sig = parse(&bytes)?;
            verify(&sig, &digest_of_hashes(hashes.iter().copied(), NOT_IN_OLD))?;
            Status::Signed(sig.key)
        }
    };
    let openpgp = openpgp.map(|(key, sig)| {
        let mut cert = Certificate::parse(&key)?;
        if let Some(known) = known(&cert.primary_hash())? { cert.add(&known)?; }
        let digest = digest_of_hashes(hashes.iter().copied(), NOT_IN_OPENPGP);
        let signer = cert.check(&sig, &[OPENPGP_DOMAIN, digest.as_slice()].concat(), now)?;
        Ok((signer, cert.condensed()?.to_bytes()))
    }).transpose().map_err(|e: String| format!("its OpenPGP signature is refused: {e}"))?;
    let (openpgp, certificate) = openpgp.unzip();
    Ok(Checked { old, openpgp, certificate })
}

/// [`check_all`] now, by the host's clock and the package's certificate
/// alone.
pub fn check(archive: &Archive) -> Result<Checked, String> {
    check_all(archive, &|_| Ok(None), now())
}

/// The moment by the host's clock.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Public key `key`'s fingerprint, as people compare it.
pub fn fingerprint(key: &[u8; 32]) -> String {
    let h = Sha256::digest(key);
    h[..8].chunks(2).map(|p| format!("{:02X}{:02X}", p[0], p[1])).collect::<Vec<_>>().join(" ")
}

/// A key file's text for secret seed `seed`; `wap` makes no more of them.
#[cfg(test)]
pub fn key_file(seed: &[u8; 32]) -> String {
    format!("{KEY_MAGIC}\n{}\n", seed.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// The secret seed of key file `text`.
pub fn parse_key_file(text: &str) -> Result<[u8; 32], String> {
    let mut lines = text.lines();
    let bad = || "not an old package signing key (wap keygen wrote them)".to_string();
    if lines.next() != Some(KEY_MAGIC) { return Err(bad()); }
    let hex = lines.next().ok_or_else(bad)?.trim();
    // ASCII first: slicing by bytes must not cut a character (code review
    // 2026-12-06).
    if hex.len() != 64 || !hex.is_ascii() || lines.any(|l| !l.trim().is_empty()) { return Err(bad()); }
    let mut seed = [0u8; 32];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok(seed)
}

/// The public key of the key whose secret seed is `seed`.
#[cfg(test)]
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The files of a package with certificate `key` and signature `sig`.
    #[allow(dead_code)]
    pub fn signed_with_openpgp(key: &[u8], sig: &[u8]) -> Vec<(String, Vec<u8>)> {
        package(&[("WAP.KEY", key), ("WAP.PGP", sig)])
    }

    fn package(extra: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        [("WAP.TOML", &b"[package]\n"[..]), ("APP.EXE", b"MZ program"), ("LIB/", b""), ("LIB/A.DLL", b"MZ dll")]
            .iter().chain(extra).map(|(n, d)| (n.to_string(), d.to_vec())).collect()
    }

    fn signed(files: &[(String, Vec<u8>)], seed: &[u8; 32]) -> Vec<u8> {
        let d = digest(files.iter().map(|(n, c)| (n.as_str(), c.as_slice())));
        let mut all = files.to_vec();
        all.push((SIGNATURE_NAME.to_string(), encode(&sign(seed, &d))));
        zip::write(&all).unwrap()
    }

    /// A package signed reads back as signed by its key; any changed,
    /// added or removed entry, another key's signature or a damaged
    /// WAP.SIG is refused; the digest ignores order and WAP.SIG itself.
    #[test]
    fn signatures_hold_over_every_entry() {
        let seed = [7u8; 32];
        let files = package(&[]);
        let bytes = signed(&files, &seed);
        let old = |bytes: &[u8]| check(&Archive::parse(bytes).unwrap()).map(|c| c.old);
        assert_eq!(old(&bytes), Ok(Status::Signed(public_key(&seed))));
        assert_eq!(old(&zip::write(&files).unwrap()), Ok(Status::Unsigned));

        let mut reordered = files.clone();
        reordered.reverse();
        let d = |f: &[(String, Vec<u8>)]| digest(f.iter().map(|(n, c)| (n.as_str(), c.as_slice())));
        assert_eq!(d(&files), d(&reordered), "order does not matter");
        let sig = (SIGNATURE_NAME.to_string(), b"anything".to_vec());
        assert_eq!(d(&files), d(&[files.clone(), vec![sig]].concat()), "WAP.SIG is not in its own digest");

        // The signature of one package on changed contents.
        let sig_entry = |b: &[u8]| { let a = Archive::parse(b).unwrap(); a.read(a.find(SIGNATURE_NAME).unwrap()).unwrap() };
        let with_sig = |f: Vec<(String, Vec<u8>)>, s: Vec<u8>| {
            let mut all = f;
            all.push((SIGNATURE_NAME.to_string(), s));
            zip::write(&all).unwrap()
        };
        let good = sig_entry(&bytes);
        let mut changed = files.clone();
        changed[1].1 = b"MZ evil".to_vec();
        let mut added = files.clone();
        added.push(("EXTRA.TXT".into(), b"x".to_vec()));
        let mut renamed = files.clone();
        renamed[3].0 = "LIB/B.DLL".into();
        let removed = files[..3].to_vec();
        for (what, f) in [("changed", changed), ("added", added), ("renamed", renamed), ("removed", removed)] {
            let b = with_sig(f, good.clone());
            assert!(check(&Archive::parse(&b).unwrap()).unwrap_err().contains("does not match"), "{what}");
        }
        let mut other_key = good.clone();
        other_key[MAGIC.len()..MAGIC.len() + 32].copy_from_slice(&public_key(&[9u8; 32]));
        assert!(check(&Archive::parse(&with_sig(files.clone(), other_key)).unwrap()).is_err(), "another key");
        let mut flipped = good.clone();
        flipped[SIG_LEN - 1] ^= 1;
        assert!(check(&Archive::parse(&with_sig(files.clone(), flipped)).unwrap()).is_err(), "a flipped bit");
        assert!(check(&Archive::parse(&with_sig(files.clone(), good[..50].to_vec())).unwrap()).unwrap_err().contains("not a signature"));
        let newer = b"WAPSIG2\0and what comes after".to_vec();
        assert!(check(&Archive::parse(&with_sig(files.clone(), newer)).unwrap()).unwrap_err().contains("needs a newer Warpine"));
        assert!(parse(&[0u8; SIG_LEN]).is_err(), "no magic");
    }

    /// `WAP.KEY` and `WAP.PGP` come together or not at all, a signature
    /// over other contents refuses the package, and a good old signature
    /// beside it does not help.
    #[test]
    fn an_openpgp_signature_that_does_not_hold_refuses_the_package() {
        let file = |name: &str| std::fs::read(format!("{}/tests/pgp/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let (key, sig) = (file("good.key"), file("good.sig"));
        let check = |f: &[(String, Vec<u8>)]| check(&Archive::parse(&zip::write(f).unwrap()).unwrap());
        assert!(check(&package(&[("WAP.KEY", &key)])).unwrap_err().contains("WAP.KEY without WAP.PGP"));
        assert!(check(&package(&[("WAP.PGP", &sig)])).unwrap_err().contains("WAP.PGP without WAP.KEY"));
        // A good one, made by gpg over a digest worked out in Python.
        let good = package(&[("WAP.KEY", &key), ("WAP.PGP", &file("package.sig"))]);
        let checked = check(&good).unwrap();
        assert_eq!((checked.old, checked.openpgp.unwrap().name.as_deref()), (Status::Unsigned, Some("good")));
        for at in [1, 3] {
            let mut changed = good.clone();
            changed[at].1.push(b'!');
            assert!(check(&changed).unwrap_err().contains("not of this content"));
        }
        let added = [good.clone(), vec![("EXTRA.TXT".into(), Vec::new())]].concat();
        assert!(check(&added).unwrap_err().contains("not of this content"));
        let c = super::check(&Archive::parse(&signed(&good, &[7; 32])).unwrap()).unwrap();
        assert!(c.old == Status::Signed(public_key(&[7; 32])) && c.openpgp.is_some(), "both");
        // A newer copy of the certificate ends the expired one's warning.
        let bytes = zip::write(&good).unwrap();
        let newer = Certificate::parse(&file("extended.key")).unwrap();
        let checked = |newer: Option<&Certificate>| check_all(&Archive::parse(&bytes).unwrap(), &|_| Ok(newer.cloned()), 1_770_000_000);
        let warned = |newer| checked(newer).unwrap().warnings().len();
        assert_eq!((warned(None), warned(Some(&newer))), (1, 0));
        // What is worth keeping holds both; a copy that cannot be read, or
        // another key's, refuses.
        let kept = Certificate::parse(&checked(Some(&newer)).unwrap().certificate.unwrap()).unwrap();
        assert_eq!(warned(Some(&kept)), 0);
        assert!(checked(Some(&Certificate::parse(&file("never.key")).unwrap())).unwrap_err().contains("another key"));
        assert!(check_all(&Archive::parse(&bytes).unwrap(), &|_| Err("damaged".into()), 0).unwrap_err().contains("damaged"));
        // An old key alone has no date to expire on.
        let old = |f: &[(String, Vec<u8>)]| super::check(&Archive::parse(&signed(f, &[7; 32])).unwrap()).unwrap().warnings();
        assert_eq!((old(&package(&[])), old(&good).contains(&Warning::NeverExpires)), (vec![Warning::NeverExpires], false));
        let both = package(&[("WAP.KEY", &key), ("wap.pgp", &sig)]);
        assert!(check(&both).unwrap_err().contains("not of this content"));
        let bytes = signed(&both, &[7; 32]);
        assert!(super::check(&Archive::parse(&bytes).unwrap()).unwrap_err().contains("OpenPGP"));
        let large: Vec<u8> = (0..=pgp::MAX_CERTIFICATE as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        assert!(check(&package(&[("WAP.KEY", &large), ("WAP.PGP", &sig)])).unwrap_err().contains("larger"));
        // What each digest covers.
        let d = |f: &[(String, Vec<u8>)]| (digest(f.iter().map(|(n, c)| (n.as_str(), c.as_slice()))),
                                          openpgp_message(f.iter().map(|(n, c)| (n.as_str(), c.as_slice()))));
        let (plain, with_key, whole) = (d(&package(&[])), d(&package(&[("WAP.KEY", &key)])), d(&both));
        assert!(plain.1 != with_key.1 && with_key.1 == whole.1, "the certificate is signed, the signature not");
        assert!(with_key.0 != whole.0, "the old signature covers both");
    }

    /// Key files read back; others are refused. Fingerprints are four
    /// groups, one key's always the same, two keys' different.
    #[test]
    fn key_files_and_fingerprints() {
        let seed: [u8; 32] = std::array::from_fn(|i| i as u8 * 7);
        assert_eq!(parse_key_file(&key_file(&seed)), Ok(seed));
        for bad in ["", "WARPINE WAP KEY 1\n", "WARPINE WAP KEY 1\nzz\n", "OTHER\n00\n",
                    &format!("{KEY_MAGIC}\n{}\nmore\n", "00".repeat(32)), &format!("{KEY_MAGIC}\n{}\n", "0g".repeat(32)),
                    // 64 bytes, not ASCII: refused, not a panic.
                    &format!("{KEY_MAGIC}\n0{}\n", "é".repeat(31) + "0")] {
            assert!(parse_key_file(bad).is_err(), "{bad:?}");
        }
        let f = fingerprint(&public_key(&seed));
        assert_eq!(f.len(), 19);
        assert!(f.split(' ').all(|g| g.len() == 4 && g.chars().all(|c| c.is_ascii_hexdigit())), "{f}");
        assert_eq!(f, fingerprint(&public_key(&seed)));
        assert_ne!(f, fingerprint(&public_key(&[1u8; 32])));
    }
}
