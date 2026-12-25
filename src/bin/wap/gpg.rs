// SPDX-License-Identifier: GPL-3.0-or-later
//! `wap sign`'s use of GnuPG (ADR-0226): which of the publisher's keys may
//! sign a package, their certificate, and the signature. The secret key
//! stays with `gpg`'s agent or a smartcard; `gpg`'s own settings, such as
//! the way it asks for a passphrase, stay as the publisher has them.

use std::io::Write;
use std::process::{Command, Stdio};

use super::wap::pgp::{date, MIN_RSA_BITS};

/// The program, found in `PATH`.
const GPG: &str = "gpg";
/// The digits of a key ID, the shortest name of one key.
const KEY_ID: usize = 16;
/// How long the advice extends a key.
const ADVISED_LIFE: &str = "2y";

/// Fields of a `--with-colons` record (GnuPG's `doc/DETAILS`, from 0).
const VALIDITY: usize = 1;
const LENGTH: usize = 2;
const ALGORITHM: usize = 3;
const CREATED: usize = 5;
const EXPIRES: usize = 6;
const CAPABILITIES: usize = 11;
const TOKEN: usize = 14;
const CURVE: usize = 16;
/// The user ID or fingerprint of a `uid` or `fpr` record.
const TEXT: usize = 9;

/// The key a package is to be signed with, by fingerprint.
#[derive(Debug, PartialEq, Eq)]
pub struct Key {
    pub primary: String,
    pub signing: String,
}

/// A primary key or subkey of `gpg`'s list.
#[derive(Debug, Default)]
struct Listed {
    fingerprint: String,
    /// The primary key it belongs to (its own index for one).
    of: usize,
    /// Its secret is here and the program can sign with it.
    signs: bool,
    accepted: bool,
    created: u64,
    /// The earlier of its own expiry and its primary key's.
    expires: Option<u64>,
    is_primary: bool,
}

/// `gpg --list-secret-keys --with-colons`'s output.
fn listed(text: &str) -> Vec<Listed> {
    let mut keys: Vec<Listed> = Vec::new();
    let mut primary = 0;
    for line in text.lines() {
        let f: Vec<&str> = line.split(':').collect();
        let field = |n: usize| f.get(n).copied().unwrap_or("");
        match f[0] {
            "sec" | "ssb" => {
                let is_primary = f[0] == "sec";
                if is_primary { primary = keys.len(); }
                let own = field(EXPIRES).parse().ok().filter(|&t| t != 0);
                let whole = if is_primary { None } else { keys.get(primary).and_then(|p| p.expires) };
                // Revoked, invalid or disabled: gpg would not sign.
                let usable = !field(VALIDITY).starts_with(['r', 'i', 'd']);
                keys.push(Listed {
                    of: primary, is_primary,
                    signs: usable && field(CAPABILITIES).contains('s') && field(TOKEN) != "#",
                    accepted: match field(ALGORITHM) {
                        "1" | "3" => field(LENGTH).parse().is_ok_and(|bits: usize| bits >= MIN_RSA_BITS),
                        "19" => matches!(field(CURVE), "nistp256" | "nistp384"),
                        "22" => field(CURVE) == "ed25519",
                        "27" => true,
                        _ => false,
                    },
                    created: field(CREATED).parse().unwrap_or(0),
                    expires: own.into_iter().chain(whole).min(),
                    ..Listed::default()
                });
            }
            "fpr" => if let Some(k) = keys.last_mut().filter(|k| k.fingerprint.is_empty()) { k.fingerprint = field(TEXT).to_string(); },
            _ => {}
        }
    }
    keys
}

/// The key to sign with out of `gpg`'s list `text`, at `now`: of the one
/// primary key that has any, the newest that signs, is of an accepted
/// kind, and has an expiry date that is still to come. Where `wanted` names
/// a subkey, by its fingerprint or key ID, or any key with gpg's `!`, it is
/// that one alone.
fn choose(text: &str, wanted: Option<&str>, now: u64) -> Result<Key, String> {
    let keys = listed(text);
    let exact = wanted.and_then(|w| {
        let name: String = w.trim_end_matches('!').trim_start_matches("0x").chars().filter(|c| *c != ' ').collect::<String>().to_ascii_uppercase();
        keys.iter().position(|k| name.len() >= KEY_ID && name.bytes().all(|b| b.is_ascii_hexdigit()) && k.fingerprint.ends_with(&name))
            .filter(|&at| w.ends_with('!') || !keys[at].is_primary)
    });
    let able: Vec<&Listed> = keys.iter().enumerate().filter(|(at, k)| k.signs && exact.is_none_or(|e| e == *at)).map(|(_, k)| k).collect();
    let good: Vec<&&Listed> = able.iter().filter(|k| k.accepted && k.expires.is_some_and(|t| t > now)).collect();
    if let Some(first) = good.first() {
        if let Some(other) = good.iter().find(|k| k.of != first.of) {
            return Err(format!("gpg has more than one key that can sign packages, {} and {}: name one with --key",
                               keys[first.of].fingerprint, keys[other.of].fingerprint));
        }
        let best = good.iter().max_by_key(|k| (k.created, !k.is_primary)).expect("one at least");
        return Ok(Key { primary: keys[best.of].fingerprint.clone(), signing: best.fingerprint.clone() });
    }
    // Why there is none, by the first that comes nearest.
    let extend = |k: &Listed| {
        let sub = if k.is_primary { String::new() } else { format!(" {}", k.fingerprint) };
        format!("gpg --quick-set-expire {} {ADVISED_LIFE}{sub}", keys[k.of].fingerprint)
    };
    Err(match able.iter().find(|k| k.accepted) {
        Some(k) => match k.expires {
            None => format!("the key {} never expires, and packages are signed only with one that does. Give it a date: {}", k.fingerprint, extend(k)),
            Some(t) => format!("the key {} expired on {}. Extend it: {}", k.fingerprint, date(t), extend(k)),
        },
        None if exact.is_some() => "the key named does not sign, or its secret is not here".into(),
        None if able.is_empty() => "gpg has no secret key here that signs".into(),
        None => format!("the key {} is of a kind not accepted: Ed25519, RSA of {MIN_RSA_BITS} bits or more, NIST P-256 and P-384 are", able[0].fingerprint),
    })
}

/// Run `gpg` with `args` and `input`; what it writes.
fn run(args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
    let mut child = Command::new(GPG).arg("--batch").args(args)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()
        .map_err(|e| format!("cannot run {GPG} (GnuPG), which signs packages: {e}"))?;
    // Short enough for the pipe, so it is written before anything is read;
    // a gpg that ended early is judged by its exit code.
    let _ = child.stdin.take().expect("piped").write_all(input);
    let out = child.wait_with_output().map_err(|e| format!("{GPG}: {e}"))?;
    if !out.status.success() { return Err(format!("{GPG} {} failed", args.iter().find(|a| a.starts_with("--")).unwrap_or(&""))); }
    Ok(out.stdout)
}

/// The publisher's key to sign with: the one `wanted` names, else the only
/// one there is.
pub fn key(wanted: Option<&str>, now: u64) -> Result<Key, String> {
    let mut args = vec!["--list-secret-keys", "--with-colons", "--fixed-list-mode", "--"];
    args.extend(wanted);
    choose(&String::from_utf8_lossy(&run(&args, b"")?), wanted, now)
}

/// `key`'s certificate, without what others signed and without pictures.
pub fn certificate(key: &Key) -> Result<Vec<u8>, String> {
    run(&["--export", "--no-armor", "--export-options", "export-minimal,no-export-attributes", "--", &key.primary], b"")
}

/// The signature over `message` by `key` and no other (`!`).
pub fn sign(key: &Key, message: &[u8]) -> Result<Vec<u8>, String> {
    run(&["--detach-sign", "--no-armor", "--no-textmode", "--digest-algo", "SHA512", "--local-user", &format!("{}!", key.signing)], message)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_750_000_000;

    /// A record as gpg lists it.
    fn record((kind, validity): (&str, &str), algorithm: (&str, &str, &str), created: u64, expires: &str, caps: &str, token: &str, fpr: &str) -> String {
        let (algo, bits, curve) = algorithm;
        format!("{kind}:{validity}:{bits}:{algo}:KEYID:{created}:{expires}:::::{caps}:::{token}::{curve}:::0:\nfpr:::::::::{fpr}:\ngrp:::::::::GRIP:\n")
    }

    const ED: (&str, &str, &str) = ("22", "255", "ed25519");

    #[test]
    fn the_key_to_sign_with() {
        let pick = |t: &[String]| choose(&t.concat(), None, NOW);
        let picked = |p: &str, s: &str| Ok(Key { primary: p.into(), signing: s.into() });
        assert_eq!(pick(&[record(("sec", "u"), ED, 1, "1900000000", "scESC", "+", "P")]), picked("P", "P"));
        // The newest signing subkey, whose date is its primary key's or its
        // own; one whose secret is not here, that only encrypts, or is
        // revoked is passed over.
        let primary = record(("sec", "u"), ED, 1, "", "cSC", "#", "P");
        let subs = [record(("ssb", "u"), ED, 2, "1900000000", "s", "+", "S1"), record(("ssb", "u"), ED, 3, "1900000000", "s", "D276", "S2"),
                    record(("ssb", "u"), ED, 4, "1900000000", "s", "#", "S3"), record(("ssb", "u"), ("18", "255", "cv25519"), 5, "1900000000", "e", "+", "S4"),
                    record(("ssb", "r"), ED, 6, "1900000000", "s", "+", "S5")];
        assert_eq!(pick(&[&[primary][..], &subs].concat()), picked("P", "S2"));
        assert_eq!(pick(&[record(("sec", "u"), ED, 1, "1900000000", "cSC", "+", "P"), record(("ssb", "u"), ED, 2, "", "s", "+", "S")]), picked("P", "S"));
        for ok in [("1", "3072", ""), ("19", "256", "nistp256"), ("19", "384", "nistp384"), ("27", "255", "")] {
            assert_eq!(pick(&[record(("sec", "u"), ok, 1, "1900000000", "sc", "+", "P")]), picked("P", "P"), "{ok:?}");
        }
    }

    /// A subkey named is the one that signs, though another is newer.
    #[test]
    fn a_subkey_named_is_the_one() {
        let (p, a, b) = ("AAAAAAAAAAAAAAAAAAAA0000000000000001", "AAAAAAAAAAAAAAAAAAAA0000000000000002", "AAAAAAAAAAAAAAAAAAAA0000000000000003");
        let text = [record(("sec", "u"), ED, 1, "1900000000", "scSC", "+", p), record(("ssb", "u"), ED, 2, "1900000000", "s", "+", a),
                    record(("ssb", "u"), ED, 3, "1900000000", "s", "+", b)].concat();
        let by = |name: &str| choose(&text, Some(name), NOW).map(|k| k.signing);
        for (name, key) in [("A Publisher", b), (p, b), (a, a), ("0x0000000000000002", a), ("0000 0000 0000 0002!", a)] {
            assert_eq!(by(name).as_deref(), Ok(key), "{name}");
        }
        assert_eq!(by(&format!("{p}!")).as_deref(), Ok(p));
        let away = text.replacen("::s:::+", "::s:::#", 1);
        assert!(choose(&away, Some(a), NOW).unwrap_err().contains("not here"));
    }

    #[test]
    fn why_there_is_none() {
        let why = |t: &[String]| choose(&t.concat(), None, NOW).unwrap_err();
        assert!(why(&[]).contains("no secret key"));
        let never = why(&[record(("sec", "u"), ED, 1, "", "scSC", "+", "P")]);
        assert!(never.contains("never expires") && never.ends_with("gpg --quick-set-expire P 2y"), "{never}");
        let sub = why(&[record(("sec", "u"), ED, 1, "", "cSC", "+", "P"), record(("ssb", "e"), ED, 2, "1735689600", "s", "+", "S")]);
        assert!(sub.contains("expired on 2025-01-01") && sub.ends_with("gpg --quick-set-expire P 2y S"), "{sub}");
        assert!(why(&[record(("sec", "u"), ("1", "2048", ""), 1, "1900000000", "sc", "+", "P")]).contains("not accepted"));
        let two = [record(("sec", "u"), ED, 1, "1900000000", "sc", "+", "P"), record(("sec", "u"), ED, 1, "1900000000", "sc", "+", "Q")];
        assert!(why(&two).contains("P and Q: name one with --key"));
    }
}
