// SPDX-License-Identifier: GPL-3.0-or-later
//! Whom the user trusts to publish which package (ADR-0226, item 5): the
//! question a package signed by a key not trusted yet draws on a
//! terminal, and the commands that give, take back and list trust. The
//! records are `loader/package_keys.rs`'s.
//!
//! Warpine asks no key server and reads no `~/.gnupg`: an extension or a
//! revocation is learnt from a newer package, or from a file the user
//! gives.

use std::io::{IsTerminal, Read, Write};

use crate::loader::package_keys::{full_fingerprint, PackageKeys, Record, Standing};
use crate::wap::pgp::{self, Certificate, Signer};
use crate::wap::sig::{self, Checked};

/// `warpine --trust-package ID|FILE.WAP FINGERPRINT`.
pub const TRUST_SWITCH: &str = "--trust-package";
/// `warpine --untrust-package ID`.
pub const UNTRUST_SWITCH: &str = "--untrust-package";
/// `warpine --list-package-keys`.
pub const LIST_KEYS_SWITCH: &str = "--list-package-keys";
/// `warpine --import-package-key FILE`.
pub const IMPORT_KEY_SWITCH: &str = "--import-package-key";
/// `warpine --forget-package-key ID`.
pub const FORGET_KEY_SWITCH: &str = "--forget-package-key";
/// The commands with what each takes, for the usage and the options.
pub const COMMANDS: [(&str, &str); 5] = [
    (TRUST_SWITCH, "ID|FILE.WAP FINGERPRINT"), (UNTRUST_SWITCH, "ID"), (LIST_KEYS_SWITCH, ""), (IMPORT_KEY_SWITCH, "FILE"), (FORGET_KEY_SWITCH, "ID"),
];

/// The user's answer about a signer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Trust,
    RunOnce,
    DoNotRun,
    /// Another package's question is on the screen.
    Busy,
    /// It was asked, or could not be, and nothing was answered.
    None,
}

/// Where the user can be asked about a package, and told of its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Terminal,
    /// In the Workplace Shell's box.
    Desktop,
    Nowhere,
}

/// Where the start of a package asks: only when the user, or a program
/// outside packages, started it (`by_the_user`); at the `terminal` it was
/// started from, else on the desktop, and in a `headless` run nowhere.
pub fn place(by_the_user: bool, terminal: bool, headless: bool) -> Place {
    match (by_the_user && !headless, terminal) {
        (false, _) => Place::Nowhere,
        (true, true) => Place::Terminal,
        (true, false) => Place::Desktop,
    }
}

/// How often an answer that is none is asked for again, and the longest
/// line read for one.
const TRIES: usize = 3;
const MAX_ANSWER: usize = 64;
/// How much of the signer's name the question shows: less than a line.
pub const MAX_NAME_ASKED: usize = 48;

/// Whether the start of a package asks the user, where it can ([`place`]):
/// only for an OpenPGP key not trusted yet.
pub fn asks(signed: &Checked, standing: Standing) -> bool {
    signed.openpgp.is_some() && !standing.trusted
}

/// Ask in the Workplace Shell's box, which no package can answer, cover
/// or show, whether package `id`, named `name` and signed by `signer`,
/// runs. `None` when no Shell can show one.
pub fn ask_on_desktop(services: &std::path::Path, id: &str, name: &str, signer: &Signer) -> Option<Answer> {
    use crate::loader::pmwp_objects::{ask_shell_about_signer, ShellAnswer};
    let warnings = signer.warnings.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    let (name, claimed) = (as_shown(name, MAX_NAME_ASKED), signer.name.as_deref().map_or(String::new(), |n| as_shown(n, MAX_NAME_ASKED)));
    match ask_shell_about_signer(services, id, &name, &pgp::grouped(&signer.fingerprint), &claimed, &warnings) {
        ShellAnswer::Said(SHELL_TRUST) => Some(Answer::Trust),
        ShellAnswer::Said(SHELL_RUN_ONCE) => Some(Answer::RunOnce),
        ShellAnswer::Said(_) => Some(Answer::DoNotRun),
        ShellAnswer::Unanswered => Some(Answer::None),
        ShellAnswer::Refused => Some(Answer::Busy),
        ShellAnswer::NoShell => None,
    }
}

/// `org.warpine.Shell.ConfirmSigner`'s answers (`wrpsvc.idl`).
const SHELL_RUN_ONCE: u32 = 1;
const SHELL_TRUST: u32 = 2;

/// `name`, which a package or a key claims, as a question shows it: nothing
/// in it hides or turns round what stands beside it, and what is cut off is
/// marked.
pub fn as_shown(name: &str, most: usize) -> String {
    let name = pgp::printable(name.as_bytes());
    let mut shown: String = name.chars().take(most).collect();
    if shown.len() < name.len() { shown.push('…'); }
    shown
}

/// Tell the user on the desktop that the package named `name` was not
/// started, and why: nobody reads the terminal's line there.
pub fn refused_on_desktop(services: &std::path::Path, name: &str, why: &str) {
    crate::loader::pmwp_objects::notify_through_shell(services, &format!("Package {}", as_shown(name, MAX_NAME_ASKED)), &format!("Not started: {why}."));
}

/// Tell the user, by the Shell's notification, what is wrong with the key
/// of the package named `name`. It asks nothing, and nothing waits for it.
pub fn warn_on_desktop(services: &std::path::Path, name: &str, warnings: &[pgp::Warning]) {
    if warnings.is_empty() { return; }
    let text = warnings.iter().map(|w| format!("Its signature is {w}.")).collect::<Vec<_>>().join(" ");
    crate::loader::pmwp_objects::notify_through_shell(services, &format!("Package {}", as_shown(name, MAX_NAME_ASKED)), &text);
}

/// Whether a question on the terminal may find somebody.
pub fn at_a_terminal() -> bool {
    std::env::var_os("WARPINE_HEADLESS").is_none() && std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Ask on the terminal whether package `id`, signed by `signer`, runs.
pub fn ask_on_terminal(id: &str, signer: &Signer) -> Answer {
    match choose_on_terminal(&signer_question(id, signer), "tr") {
        Some('t') => Answer::Trust,
        Some(_) => Answer::RunOnce,
        None => Answer::DoNotRun,
    }
}

/// Ask `question` on the terminal: the letter of `letters` answered, or
/// `None` for `n`, nothing, or what is no answer.
pub fn choose_on_terminal(question: &str, letters: &str) -> Option<char> {
    use std::os::fd::AsFd;
    // Not through `Stdin`, whose buffer would keep what is typed after the
    // answer for the program.
    match std::io::stdin().as_fd().try_clone_to_owned() {
        Ok(fd) => {
            let terminal = std::fs::File::from(fd);
            // What was typed, or pasted, before the question was there to
            // be read is no answer to it.
            let forget = || {
                // SAFETY: tcflush(3) on a descriptor open for the call; it
                // touches no memory.
                unsafe { libc::tcflush(std::os::fd::AsRawFd::as_raw_fd(&terminal), libc::TCIFLUSH); }
            };
            choose(question, letters, &mut &terminal, &mut std::io::stderr(), forget)
        }
        Err(_) => None,
    }
}

/// What the user is asked about package `id`, signed by `signer`.
fn signer_question(id: &str, signer: &Signer) -> String {
    let mut text = format!("\nPackage {id} is signed by a key you have not trusted for it.\n  key:     {}\n", pgp::grouped(&signer.fingerprint));
    if let Some(name) = &signer.name {
        let shown = as_shown(name, MAX_NAME_ASKED);
        text += &format!("  name:    \"{shown}\"\n           (the signer's own claim: Warpine cannot check it)\n");
    }
    for w in &signer.warnings { text += &format!("  warning: {w}\n"); }
    text + "Compare the key with the one its publisher shows elsewhere.\n  t = trust it for this package    r = run it this time    n = do not run it\n"
}

/// `question` to `out`, its answer from `input`: one of `letters`, in
/// lower case, or `None`, which changes nothing. `forget` drops what
/// `input` holds already.
fn choose(question: &str, letters: &str, input: &mut impl Read, out: &mut impl Write, forget: impl FnOnce()) -> Option<char> {
    let _ = out.write_all(question.as_bytes()).and_then(|()| out.flush());
    forget();
    for _ in 0..TRIES {
        let _ = out.write_all(b"Your answer (n): ").and_then(|()| out.flush());
        let line = read_line(input)?;
        let mut typed = line.trim().chars().map(|c| c.to_ascii_lowercase());
        match (typed.next(), typed.next()) {
            (None | Some('n'), None) => return None,
            (Some(c), None) if letters.contains(c) => return Some(c),
            _ => {}
        }
    }
    None
}

/// One line of `input`, byte by byte, so nothing after it is taken; `None`
/// at its end, or for a line that is not text or too long to be an answer.
fn read_line(input: &mut impl Read) -> Option<String> {
    let mut line = Vec::new();
    let mut byte = [0u8];
    loop {
        match input.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => return String::from_utf8(line).ok(),
            Ok(1) if line.len() < MAX_ANSWER => line.push(byte[0]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            _ => return None,
        }
    }
}

/// Run the command `args` begin with, if it is one of these: its exit code.
pub fn run_command(args: &[String]) -> Option<i32> {
    let (name, takes) = COMMANDS.into_iter().find(|(name, _)| args.first().is_some_and(|a| a == name))?;
    let result = PackageKeys::here().ok_or_else(|| "no state directory (set XDG_STATE_HOME or HOME)".to_string())
        .and_then(|keys| carry_out(&keys, crate::package_grants_dir().as_deref(), args, &crate::package_signed_as));
    Some(match result {
        Ok(Some(text)) => { print!("{text}"); 0 }
        Ok(None) => { eprintln!("{}", format!("usage: warpine {name} {takes}").trim_end()); 2 }
        Err(e) => { eprintln!("warpine: {e}"); 1 }
    })
}

/// A package by its file or ID: its ID and how it is signed.
type Find<'a> = &'a dyn Fn(&str) -> Option<(String, Checked)>;

/// What the command `args` prints; `None` when it is not called so.
fn carry_out(keys: &PackageKeys, grants: Option<&std::path::Path>, args: &[String], find: Find) -> Result<Option<String>, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        // The fingerprint as gpg prints it, in groups, is several words.
        [TRUST_SWITCH, package, _, ..] => trust(keys, grants, package, &words[2..].join(" "), find).map(Some),
        [UNTRUST_SWITCH, id] => {
            let record = keys.set_trust(id, None)?;
            Ok(Some(format!("package {id}: key {record} is no longer trusted; the package still keeps it\n")))
        }
        [LIST_KEYS_SWITCH] => Ok(Some(list(keys))),
        [IMPORT_KEY_SWITCH, file] => import(keys, std::path::Path::new(file)).map(Some),
        [FORGET_KEY_SWITCH, id] => {
            let whose = match keys.forget(id) {
                Ok(None) => return Ok(Some(format!("package {id}: no key was recorded\n"))),
                Ok(Some(record)) => format!("key {record} is forgotten, and any trust in it"),
                // Gone, where it was a record that could not be read.
                Err(e) if keys.record(id) == Ok(None) => format!("its record is forgotten ({e})"),
                Err(e) => return Err(e),
            };
            Ok(Some(format!("package {id}: {whose}.\n\
                The next package with this ID starts whoever signed it, or unsigned, gets this package's data and is held to its own key from then on.\n\
                Start only one you know to be the publisher's.\n")))
        }
        _ => Ok(None),
    }
}

fn trust(keys: &PackageKeys, grants: Option<&std::path::Path>, package: &str, fingerprint: &str, find: Find) -> Result<String, String> {
    let fingerprint = full_fingerprint(fingerprint)
        .ok_or("give the key's whole fingerprint, 40 hexadecimal digits, as `wap verify` or `gpg --fingerprint` shows it")?;
    let known = crate::wap::manifest::check_id(package).is_ok() && matches!(keys.record(package)?, Some(Record::OpenPgp { .. }));
    let id = if known {
        package.to_string()
    } else {
        // Not started yet, or held to an old key: the key is learnt from
        // the package.
        let (id, signed) = find(package).ok_or_else(|| format!("{package}: neither a package file, the ID of a package in C:\\WARPINE\\APPS, nor one that ran before"))?;
        let signer = signed.openpgp.as_ref().ok_or_else(|| format!("package {id} has no OpenPGP signature"))?;
        if signer.fingerprint != fingerprint {
            return Err(format!("package {id} is signed by another key, {}", pgp::grouped(&signer.fingerprint)));
        }
        // Grants that cannot be read stop it before anything is kept.
        if let Some(dir) = grants { crate::permission_store::load(dir, &id)?; }
        keys.keep(&id, &signed, false)?;
        // Its grants move with the ID now: the next version may not carry
        // the old signature any more.
        if let Some(dir) = grants.filter(|d| d.join(&id).exists()) {
            crate::permission_store::update(dir, &id, |s| crate::loader::package_keys::move_grants(s, &signed))?;
        }
        id
    };
    let record = keys.set_trust(&id, Some(&fingerprint))?;
    Ok(format!("package {id}: key {record} is trusted for it\n"))
}

fn list(keys: &PackageKeys) -> String {
    let mut out = String::new();
    for (id, record) in keys.records() {
        out += &match &record {
            Err(e) => format!("{id}\n  {e}\n"),
            Ok(Record::Old(_)) => format!("{id}\n  key:     {} (the old format)\n", record.expect("read")),
            Ok(r @ Record::OpenPgp { primary, trusted, .. }) => {
                let (name, state) = match keys.certificate(primary) {
                    Ok(Some(c)) => (c.name(), c.standing(sig::now())),
                    Ok(None) => (None, "no certificate kept".into()),
                    Err(e) => (None, e),
                };
                let name = name.map_or_else(String::new, |n| format!("  name:    {n} (the signer's own claim)\n"));
                format!("{id}\n  key:     {r}\n{name}  state:   {state}\n  trusted: {}\n", if *trusted { "yes" } else { "no" })
            }
        };
    }
    if out.is_empty() { "no package's key is recorded\n".into() } else { out }
}

fn import(keys: &PackageKeys, file: &std::path::Path) -> Result<String, String> {
    let said = |e: String| format!("{}: {e}", file.display());
    let mut bytes = Vec::new();
    std::fs::File::open(file).and_then(|f| f.take(pgp::MAX_CERTIFICATE as u64 + 1).read_to_end(&mut bytes)).map_err(|e| said(e.to_string()))?;
    if bytes.starts_with(b"-----BEGIN") { return Err(said("a key in text form; export it with `gpg --export` without --armor".into())); }
    let certificate = Certificate::parse(&bytes).map_err(said)?;
    let (ids, now) = keys.import(&certificate).map_err(said)?;
    let of = if ids.is_empty() { "no package now".to_string() } else { ids.join(", ") };
    Ok(format!("key {}: {}\n  held by: {of}\n", pgp::grouped(&now.fingerprint()), now.standing(sig::now())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::package_keys::tests::{signed, ID};

    fn ask(id: &str, signer: &Signer, input: &mut impl Read, out: &mut impl Write, forget: impl FnOnce()) -> Answer {
        match choose(&signer_question(id, signer), "tr", input, out, forget) {
            Some('t') => Answer::Trust,
            Some(_) => Answer::RunOnce,
            None => Answer::DoNotRun,
        }
    }

    fn answer(typed: &str) -> (Answer, String, String) {
        let s = signed(Some("good"), None).openpgp.unwrap();
        let s = Signer { warnings: vec![pgp::Warning::NeverExpires], ..s };
        let (mut out, mut input) = (Vec::new(), typed.as_bytes());
        let a = ask(ID, &s, &mut input, &mut out, || ());
        (a, String::from_utf8(out).unwrap(), String::from_utf8(input.to_vec()).unwrap())
    }

    #[test]
    fn the_question_shows_the_whole_key_and_takes_three_answers() {
        for (typed, want) in [("t\n", Answer::Trust), ("r\n", Answer::RunOnce), ("n\n", Answer::DoNotRun), ("\n", Answer::DoNotRun), ("", Answer::DoNotRun),
                              (" T \r\n", Answer::Trust), ("what?\nr\n", Answer::RunOnce), ("a\nb\nc\nt\n", Answer::DoNotRun), ("t", Answer::DoNotRun),
                              ("yes\n", Answer::DoNotRun), (&("t".repeat(100) + "\nt\n"), Answer::DoNotRun)] {
            assert_eq!(answer(typed).0, want, "{typed:?}");
        }
        let (_, text, left) = answer("r\ntyped ahead");
        let print = pgp::grouped(&signed(Some("good"), None).openpgp.unwrap().fingerprint);
        assert!(text.contains(&print) && text.contains(ID) && text.contains("name:    \"good\"\n") && text.contains("own claim") && text.contains("never expires"), "{text}");
        assert_eq!(left, "typed ahead", "the program's");
        // Dropped after the question is out and before the answer is read;
        // a long name stays on its line.
        let s = Signer { name: Some("long ".repeat(40)), ..signed(Some("good"), None).openpgp.unwrap() };
        let (typed, mut out) = (std::cell::Cell::new(&b"t\n"[..]), Vec::new());
        struct Typed<'a>(&'a std::cell::Cell<&'a [u8]>);
        impl Read for Typed<'_> {
            fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
                let mut left = self.0.get();
                let n = left.read(to)?;
                self.0.set(left);
                Ok(n)
            }
        }
        assert_eq!(ask(ID, &s, &mut Typed(&typed), &mut out, || typed.set(b"n\n")), Answer::DoNotRun);
        assert!(String::from_utf8(out).unwrap().lines().all(|l| l.chars().count() < 80));
    }

    #[test]
    fn only_an_untrusted_openpgp_signer_is_asked_about() {
        let s = |trusted| Standing { known: true, trusted };
        let good = signed(Some("good"), None);
        assert!(asks(&good, s(false)) && !asks(&good, s(true)));
        assert!(!asks(&signed(None, Some(1)), s(false)) && !asks(&signed(None, None), s(false)));
        // At the terminal it was started from, else on the desktop; never
        // for a package's start, nor in a headless run.
        assert_eq!([place(true, true, false), place(true, false, false)], [Place::Terminal, Place::Desktop]);
        assert_eq!([place(false, true, false), place(false, false, false), place(true, true, true)], [Place::Nowhere; 3]);
    }

    #[test]
    fn the_commands_give_take_and_list_trust() {
        let dir = tempfile::tempdir().unwrap();
        let keys = PackageKeys::at(&dir.path().join("keys"));
        let good = signed(Some("good"), Some(1));
        let print = pgp::grouped(&good.openpgp.as_ref().unwrap().fingerprint);
        let installed = |name: &str| (name == ID || name == "X.WAP").then(|| (ID.to_string(), good.clone()));
        let grants = dir.path().join("grants");
        let run = |line: &str| carry_out(&keys, Some(&grants), &line.split(' ').map(String::from).collect::<Vec<_>>(), &installed);
        for wrong in ["--trust-package a.b", "--untrust-package", "--list-package-keys x", "--import-package-key", "--forget-package-key a.b c.d"] {
            assert_eq!(run(wrong), Ok(None), "{wrong}");
        }
        let said = |line: &str| run(line).unwrap().unwrap();
        assert!(said("--list-package-keys").contains("no package"));
        // From the package, as nothing is recorded.
        assert!(run(&format!("--trust-package none.such {print}")).unwrap_err().contains("neither"));
        assert!(run("--trust-package X.WAP 1234 5678").unwrap_err().contains("whole fingerprint"));
        assert!(run(&format!("--trust-package X.WAP {}", "A".repeat(40))).unwrap_err().contains("another key"));
        assert_eq!(keys.record(ID), Ok(None), "nothing recorded by a wrong one");
        let old = crate::loader::package_keys::store_name(&signed(None, Some(1)));
        crate::permission_store::update(&grants, ID, |s| { s.signer = old; s.allow(&["network".into()]); }).unwrap();
        assert!(said(&format!("--trust-package X.WAP {print}")).contains("is trusted"));
        let store = crate::permission_store::load(&grants, ID).unwrap();
        assert!(store.signer == crate::loader::package_keys::store_name(&good) && store.allowed == ["network"], "its grants moved: {store:?}");
        let listed = said("--list-package-keys");
        assert!(listed.contains(&print) && listed.contains("trusted: yes") && listed.contains("name:    good (the signer's own claim)") && listed.contains("2026-01-01"), "{listed}");
        assert!(said("--untrust-package org.example.signed").contains("no longer") && said("--list-package-keys").contains("trusted: no"));
        // By the record alone.
        assert!(said(&format!("--trust-package {ID} {}", print.replace(' ', ""))).contains("is trusted"));
        // An import.
        let import = |name: &str| carry_out(&keys, None, &["--import-package-key".into(), format!("{}/tests/pgp/{name}", env!("CARGO_MANIFEST_DIR"))], &installed);
        assert!(import("never.key").unwrap_err().contains("no package is held"));
        assert!(import("missing").is_err() && import("message").is_err());
        let armored = dir.path().join("a.asc");
        std::fs::write(&armored, "-----BEGIN PGP PUBLIC KEY BLOCK-----\n").unwrap();
        assert!(run(&format!("--import-package-key {}", armored.display())).unwrap_err().contains("--armor"));
        let text = import("revoked1.key").unwrap().unwrap();
        assert!(text.contains("revoked") && text.contains(ID), "{text}");
        // Forgotten, with what that means.
        let text = said("--forget-package-key org.example.signed");
        assert!(text.contains(&print) && text.contains("gets this package's data"), "{text}");
        assert!(said("--forget-package-key org.example.signed").contains("no key was recorded"));
        std::fs::write(keys.dir().join(ID), "junk").unwrap();
        assert!(said("--list-package-keys").contains("not a key"));
        assert!(said("--forget-package-key org.example.signed").contains("its record is forgotten"));
    }
}
