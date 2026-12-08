// SPDX-License-Identifier: GPL-3.0-or-later
//! A package's signature, `WAP.SIG` (ADR-0165, item 8; step 7): an Ed25519
//! public key and its signature over a digest of every other entry.
//! Shared by `wap` (keygen, sign, verify) and Warpine (the check before a
//! package runs, and the rule that an ID keeps its key).
//!
//! Warpine's own format (unverified):
//! - **The digest:** the entries other than `WAP.SIG`, folders left out,
//!   sorted by name; for each, its name's length (`u32`, little-endian),
//!   its name and the SHA-256 of its contents; the SHA-256 of all that.
//! - **What is signed:** [`DOMAIN`] followed by the digest.
//! - **`WAP.SIG`:** [`MAGIC`], the 32-byte public key, the 64-byte signature.
//! - **A key file:** [`KEY_MAGIC`]'s line, then the 32-byte secret seed in
//!   hexadecimal on a line of its own.
//! - **A fingerprint:** the first 8 bytes of the public key's SHA-256, as
//!   four groups of four hexadecimal digits.

use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

use super::zip::{self, Archive};
use super::SIGNATURE_NAME;

/// `WAP.SIG`'s first bytes.
pub const MAGIC: &[u8; 8] = b"WAPSIG1\0";
/// `WAP.SIG`'s size.
pub const SIG_LEN: usize = MAGIC.len() + 32 + 64;
/// What precedes the digest in the signed message, so a package's
/// signature is never another protocol's.
pub const DOMAIN: &[u8] = b"Warpine Application Package, signature 1\0";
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

/// The digest of `entries` (name and contents), `WAP.SIG` and folders
/// (names ending in `/`) left out.
pub fn digest<'a>(entries: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> [u8; 32] {
    digest_of_hashes(entries.into_iter().map(|(name, contents)| (name, Sha256::digest(contents).into())))
}

/// [`digest`] from each entry's name and the SHA-256 of its contents.
fn digest_of_hashes<'a>(entries: impl IntoIterator<Item = (&'a str, [u8; 32])>) -> [u8; 32] {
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
        .filter(|(name, _)| !name.ends_with('/') && zip::fold(name) != SIGNATURE_NAME)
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

/// The digest of package `archive`'s files, each read (inflated, its CRC
/// checked) and hashed in turn, so at most one is in memory (code review
/// 2026-12-06: all of them were, up to 1 GB, in the Workplace Shell).
pub fn package_digest(archive: &Archive) -> Result<[u8; 32], String> {
    let hashes: Vec<(&str, [u8; 32])> = archive.entries().iter().filter(|e| !e.is_dir())
        .map(|e| archive.read(e).map(|c| (e.name.as_str(), Sha256::digest(&c).into())).map_err(|err| err.to_string()))
        .collect::<Result<_, _>>()?;
    Ok(digest_of_hashes(hashes))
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
    if bytes.len() != SIG_LEN || !bytes.starts_with(MAGIC) {
        return Err(format!("{SIGNATURE_NAME} is not a signature of this format"));
    }
    let key = bytes[MAGIC.len()..MAGIC.len() + 32].try_into().expect("32 bytes");
    let signature = bytes[MAGIC.len() + 32..].try_into().expect("64 bytes");
    Ok(Signature { key, signature })
}

/// Package `archive`'s signature status: unsigned without `WAP.SIG`, else
/// checked (an error when it does not hold).
pub fn check(archive: &Archive) -> Result<Status, String> {
    let Some(entry) = archive.find(SIGNATURE_NAME) else { return Ok(Status::Unsigned) };
    let sig = parse(&archive.read(entry).map_err(|e| e.to_string())?)?;
    verify(&sig, &package_digest(archive)?)?;
    Ok(Status::Signed(sig.key))
}

/// Public key `key`'s fingerprint, as people compare it.
pub fn fingerprint(key: &[u8; 32]) -> String {
    let h = Sha256::digest(key);
    h[..8].chunks(2).map(|p| format!("{:02X}{:02X}", p[0], p[1])).collect::<Vec<_>>().join(" ")
}

/// A key file's text for secret seed `seed`.
pub fn key_file(seed: &[u8; 32]) -> String {
    format!("{KEY_MAGIC}\n{}\n", seed.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// The secret seed of key file `text`.
pub fn parse_key_file(text: &str) -> Result<[u8; 32], String> {
    let mut lines = text.lines();
    let bad = || "not a package signing key (wap keygen writes one)".to_string();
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
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

/// The rule that an ID keeps its key (item 8): `known` is the key recorded
/// for the package's ID, if one is; the error says why the package is
/// refused. A package signed for the first time records its key (the
/// caller stores the `Some` this gives back). Warpine's alone: `wap`
/// has no record of keys.
#[allow(dead_code)]
pub fn keep_key(known: Option<[u8; 32]>, status: &Status) -> Result<Option<[u8; 32]>, String> {
    match (known, status) {
        (None, Status::Unsigned) => Ok(None),
        (None, Status::Signed(key)) => Ok(Some(*key)),
        (Some(k), Status::Signed(key)) if k == *key => Ok(None),
        (Some(k), Status::Signed(key)) => Err(format!(
            "signed by {}, but this package's ID was signed by {} before", fingerprint(key), fingerprint(&k))),
        (Some(k), Status::Unsigned) => Err(format!(
            "unsigned, but this package's ID was signed by {} before", fingerprint(&k))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(check(&Archive::parse(&bytes).unwrap()), Ok(Status::Signed(public_key(&seed))));
        assert_eq!(check(&Archive::parse(&zip::write(&files).unwrap()).unwrap()), Ok(Status::Unsigned));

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
        assert!(parse(&[0u8; SIG_LEN]).is_err(), "no magic");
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

    /// An ID keeps its key: the first signed package records it, the same
    /// key passes, another key or no signature after it is refused.
    #[test]
    fn an_id_keeps_its_key() {
        let (a, b) = ([1u8; 32], [2u8; 32]);
        assert_eq!(keep_key(None, &Status::Unsigned), Ok(None));
        assert_eq!(keep_key(None, &Status::Signed(a)), Ok(Some(a)));
        assert_eq!(keep_key(Some(a), &Status::Signed(a)), Ok(None));
        assert!(keep_key(Some(a), &Status::Signed(b)).unwrap_err().contains("signed by"));
        assert!(keep_key(Some(a), &Status::Unsigned).unwrap_err().starts_with("unsigned"));
    }
}
