// SPDX-License-Identifier: GPL-3.0-or-later

//! `wap`, the packaging utility of Warpine Application Packages (ADR-0165,
//! item 9): a host program of Warpine's toolchain, beside `lx-link`,
//! `os2rc` and `os2msg`. It shares the package reader, the manifest parser
//! and the import check with Warpine (`src/wap/`, through `#[path]`), so a
//! package it accepts is one Warpine accepts.
//!
//! ```text
//! wap new DIR --id ID --program NAME.EXE [--name NAME]
//! wap build DIR -o NAME.WAP
//! wap list NAME.WAP
//! wap verify NAME.WAP [--key FILE]
//! wap sign NAME.WAP [--key KEY] [--old-key KEYFILE]
//! ```
//!
//! Signatures (ADR-0226, `src/wap/sig.rs`, `src/wap/pgp.rs`): `sign` has
//! the publisher's `gpg` make an OpenPGP one (`wap/gpg.rs`), `verify`
//! checks it without `gpg` and names the signer, the same code as Warpine's.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[path = "../wap/mod.rs"]
mod wap;

#[path = "wap/gpg.rs"]
mod gpg;

use wap::manifest::{self, Manifest, MANIFEST_NAME};
use wap::sig;
use wap::zip::{self, Archive};

/// Warpine's icon library (ADR-0164), to check a package's icon name.
const ICON_PACK: &[u8] = include_bytes!("../../assets/icons/breeze.pack");
/// The pack's layout (`src/gui/icon_library.rs`): magic, counts, then 16
/// bytes per name (offset, length, two image numbers).
const PACK_MAGIC: &[u8; 8] = b"WRPICON1";
const PACK_HEADER: usize = 16;
const PACK_NAME_ENTRY: usize = 16;
/// The largest package `wap` reads (the format's 1 GB uncompressed bound
/// plus room for its headers).
const MAX_PACKAGE_FILE: u64 = (1 << 30) + (64 << 20);

const USAGE: &str = "\
usage: wap new DIR --id ID --program NAME.EXE [--name NAME]
       wap build DIR -o NAME.WAP
       wap list NAME.WAP
       wap verify NAME.WAP [--key FILE]
       wap sign NAME.WAP [--key KEY] [--old-key KEYFILE]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("new") => new(&args[1..]),
        Some("build") => build(&args[1..]),
        Some("list") => list(&args[1..]),
        Some("verify") => verify(&args[1..]),
        Some("sign") => sign(&args[1..]),
        _ => Err(Failure::Usage),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage) => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Message(m)) => {
            eprintln!("wap: {m}");
            ExitCode::FAILURE
        }
        Err(Failure::Problems(list)) => {
            for p in list { eprintln!("wap: {p}"); }
            ExitCode::FAILURE
        }
    }
}

enum Failure {
    Usage,
    Message(String),
    Problems(Vec<String>),
}

impl<E: std::fmt::Display> From<E> for Failure {
    fn from(e: E) -> Failure { Failure::Message(e.to_string()) }
}

/// The value after option `flag`, and the arguments left.
fn take_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, Failure> {
    let Some(i) = args.iter().position(|a| a == flag) else { return Ok(None) };
    if i + 1 >= args.len() { return Err(Failure::Usage); }
    let value = args.remove(i + 1);
    args.remove(i);
    Ok(Some(value))
}

/// `wap new DIR --id ID --program NAME.EXE [--name NAME]`: a starting
/// manifest in DIR (made if missing), never over an existing one.
fn new(args: &[String]) -> Result<(), Failure> {
    let mut args = args.to_vec();
    let id = take_option(&mut args, "--id")?.ok_or(Failure::Usage)?;
    let program = take_option(&mut args, "--program")?.ok_or(Failure::Usage)?;
    let name = take_option(&mut args, "--name")?;
    let [dir] = args.as_slice() else { return Err(Failure::Usage) };
    manifest::check_id(&id)?;
    manifest::check_package_path(&program)?;
    let name = name.unwrap_or_else(|| {
        let file = program.rsplit(['/', '\\']).next().unwrap_or(&program);
        file.split('.').next().unwrap_or(file).to_string()
    });
    let text = manifest::template(&id, &name, &program);
    manifest::parse(&text).map_err(|e| Failure::Message(format!("the arguments make no valid manifest: {e}")))?;
    let dir = Path::new(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(MANIFEST_NAME);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("wap: wrote {}", path.display());
    Ok(())
}

/// The files under `dir` as (entry name, path), refusing links and special
/// files; directories are not entries of their own.
fn collect(dir: &Path) -> Result<Vec<(String, PathBuf)>, Failure> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((path, prefix)) = stack.pop() {
        let mut list: Vec<_> = std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?
            .collect::<Result<_, _>>().map_err(|e| format!("{}: {e}", path.display()))?;
        list.sort_by_key(|e| e.file_name());
        for e in list {
            let file_name = e.file_name();
            let Some(file_name) = file_name.to_str() else {
                return Err(Failure::Message(format!("{}: a name that is not UTF-8", e.path().display())));
            };
            let name = format!("{prefix}{file_name}");
            let kind = e.file_type().map_err(|err| format!("{}: {err}", e.path().display()))?;
            if kind.is_dir() {
                stack.push((e.path(), format!("{name}/")));
            } else if kind.is_file() {
                out.push((name, e.path()));
            } else {
                return Err(Failure::Message(format!("{}: links and special files cannot go into a package", e.path().display())));
            }
        }
    }
    Ok(out)
}

/// Whether the icon library has an icon named `name`.
fn icon_in_library(name: &str) -> bool {
    let u32_at = |at: usize| ICON_PACK.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")) as usize);
    if ICON_PACK.get(..8) != Some(PACK_MAGIC) { return false; }
    let Some(count) = u32_at(8) else { return false };
    let entry_name = |i: usize| -> Option<&[u8]> {
        let at = PACK_HEADER + i * PACK_NAME_ENTRY;
        let (off, len) = (u32_at(at)?, u32_at(at + 4)?);
        ICON_PACK.get(off..off + len)
    };
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match entry_name(mid).map(|n| n.cmp(name.as_bytes())) {
            Some(std::cmp::Ordering::Equal) => return true,
            Some(std::cmp::Ordering::Less) => lo = mid + 1,
            Some(std::cmp::Ordering::Greater) => hi = mid,
            None => return false,
        }
    }
    false
}

/// `wap build DIR -o NAME.WAP`: check the manifest and the contents, and
/// write the package, the manifest first and then the files by name.
fn build(args: &[String]) -> Result<(), Failure> {
    let mut args = args.to_vec();
    let out = take_option(&mut args, "-o")?.ok_or(Failure::Usage)?;
    let [dir] = args.as_slice() else { return Err(Failure::Usage) };
    let dir = Path::new(dir);
    let mut files = Vec::new();
    for (name, path) in collect(dir)? {
        zip::check_name(&name)?;
        if wap::is_signature_file(&name) {
            return Err(Failure::Message(format!("{name}: a package is signed by `wap sign`, not built with a signature")));
        }
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        files.push((name, data));
    }
    let Some(at) = files.iter().position(|(n, _)| n == MANIFEST_NAME) else {
        return Err(Failure::Message(format!("{}: no {MANIFEST_NAME} (wap new writes one)", dir.display())));
    };
    let manifest_file = files.remove(at);
    let m = manifest::parse(std::str::from_utf8(&manifest_file.1).map_err(|_| format!("{MANIFEST_NAME} is not UTF-8"))?)?;
    files.sort_by(|a, b| zip::fold(&a.0).cmp(&zip::fold(&b.0)).then_with(|| a.0.cmp(&b.0)));
    files.insert(0, manifest_file);
    let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
    let mut read = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, d)| d.clone())
        .ok_or_else(|| format!("{name}: not in the package"));
    wap::check_contents(&m, &names, &mut read, &icon_in_library).map_err(Failure::Problems)?;
    let package = zip::write(&files)?;
    std::fs::write(&out, &package).map_err(|e| format!("{out}: {e}"))?;
    println!("wap: wrote {out}: {} {} ({}), {} files, {} bytes", m.name, m.version, m.id, files.len(), package.len());
    Ok(())
}

/// A package's bytes, bounded.
fn read_package(path: &str) -> Result<Vec<u8>, Failure> {
    let len = std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?.len();
    if len > MAX_PACKAGE_FILE {
        return Err(Failure::Message(format!("{path}: larger than a package can be")));
    }
    Ok(std::fs::read(path).map_err(|e| format!("{path}: {e}"))?)
}

/// `wap list NAME.WAP`: the entries, with their sizes and methods.
fn list(args: &[String]) -> Result<(), Failure> {
    let [path] = args else { return Err(Failure::Usage) };
    let data = read_package(path)?;
    let a = Archive::parse(&data).map_err(|e| format!("{path}: {e}"))?;
    println!("{:>10}  {:>10}  {:<8}  name", "size", "packed", "method");
    for e in a.entries() {
        println!("{:>10}  {:>10}  {:<8}  {}", e.size, e.compressed, e.method_name(), e.name);
    }
    let size: u64 = a.entries().iter().map(|e| e.size).sum();
    println!("{} entries, {size} bytes", a.entries().len());
    Ok(())
}

/// The manifest of an archive.
fn read_manifest(a: &Archive) -> Result<Manifest, Failure> {
    let e = a.find(MANIFEST_NAME).ok_or(format!("no {MANIFEST_NAME} in the package"))?;
    let text = a.read(e)?;
    Ok(manifest::parse(std::str::from_utf8(&text).map_err(|_| format!("{MANIFEST_NAME} is not UTF-8"))?)?)
}

/// `wap verify NAME.WAP`: the format, every entry's data, the manifest and
/// the contents; prints what the package is and asks for. `--key FILE`
/// gives a newer copy of the signer's certificate (`gpg --export`), as a
/// key extended or revoked since is known only from one.
fn verify(args: &[String]) -> Result<(), Failure> {
    let mut args = args.to_vec();
    let newer = take_option(&mut args, "--key")?.map(|file| std::fs::read(&file).map_err(|e| e.to_string())
        .and_then(|bytes| wap::pgp::Certificate::parse(&bytes)).map_err(|e| format!("{file}: {e}"))).transpose()?;
    let [path] = args.as_slice() else { return Err(Failure::Usage) };
    // A program's permissions file (ADR-0211 decision 6): checked and
    // shown as a package's grants are.
    if std::path::Path::new(path).extension().is_some_and(|x| x.eq_ignore_ascii_case(manifest::PROGRAM_PERMISSIONS_EXTENSION)) {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let f = manifest::parse_program_permissions(&text).map_err(|e| format!("{path}: {e}"))?;
        let p = &f.permissions;
        let list = |v: &[String]| if v.is_empty() { "nothing".to_string() } else { v.join(", ") };
        println!("{path}: a valid permissions file");
        println!("  reads:       {}", list(&p.read));
        println!("  writes:      {}", list(&p.write));
        if !p.create.is_empty() { println!("  makes:       {}", list(&p.create)); }
        println!("  network:     {}", p.network.name());
        println!("  devices:     {}", list(&p.devices));
        if !f.execute_protection { println!("  execute protection: off (the program may run code from its data)"); }
        for d in manifest::dangerous(p) { println!("  dangerous:   {d}: it may {}", manifest::dangerous_in_words(&d)); }
        return Ok(());
    }
    let data = read_package(path)?;
    let a = Archive::parse(&data).map_err(|e| format!("{path}: {e}"))?;
    let mut problems = Vec::new();
    for e in a.entries() {
        if let Err(err) = a.read(e) { problems.push(err.to_string()); }
    }
    if !problems.is_empty() { return Err(Failure::Problems(problems)); }
    let m = read_manifest(&a)?;
    let names: Vec<String> = a.entries().iter().filter(|e| !e.is_dir()).map(|e| e.name.clone()).collect();
    let mut read = |name: &str| a.find(name).ok_or_else(|| format!("{name}: not in the package"))
        .and_then(|e| a.read(e).map_err(|err| err.to_string()));
    wap::check_contents(&m, &names, &mut read, &icon_in_library).map_err(Failure::Problems)?;
    let p = &m.permissions;
    let list = |v: &[String]| if v.is_empty() { "nothing".to_string() } else { v.join(", ") };
    println!("{path}: a valid package");
    println!("  id:          {}", m.id);
    println!("  name:        {}", m.name);
    println!("  version:     {}", m.version);
    println!("  format:      {}", m.format);
    println!("  program:     {}", m.program);
    if let Some(d) = &m.description { println!("  description: {d}"); }
    match &m.icon {
        Some(manifest::Icon::Library(n)) => println!("  icon:        {n} (icon library)"),
        Some(manifest::Icon::File(f)) => println!("  icon:        {f}"),
        None => {}
    }
    if let Some(e) = &m.engine {
        println!("  engine:      an input method for {}", if e.languages.is_empty() { "every language".to_string() } else { e.languages.join(", ") });
        if !e.modes.is_empty() { println!("  modes:       {}", e.modes.join(", ")); }
    }
    if !m.extensions.is_empty() || !m.types.is_empty() {
        println!("  opens:       {}", m.extensions.iter().map(|e| format!(".{e}")).chain(m.types.iter().cloned()).collect::<Vec<_>>().join(", "));
    }
    println!("  reads:       {}", list(&p.read));
    println!("  writes:      {}", list(&p.write));
    if !p.create.is_empty() { println!("  makes:       {}", list(&p.create)); }
    println!("  network:     {}", p.network.name());
    println!("  devices:     {}", list(&p.devices));
    // Shown before the package runs (ADR-0211 decision 5); the first start
    // asks the user about them.
    for d in manifest::dangerous(p) { println!("  dangerous:   {d}: it may {}", manifest::dangerous_in_words(&d)); }
    let checked = sig::check_all(&a, newer.as_ref(), sig::now()).map_err(|e| format!("{path}: {e}"))?;
    // Asked to judge by a certificate, "unsigned" would be no answer.
    if newer.is_some() && checked.openpgp.is_none() {
        return Err(Failure::Message(format!("{path}: --key is given, but the package has no OpenPGP signature")));
    }
    if let Some(s) = &checked.openpgp {
        println!("  signature:   valid, OpenPGP, signed on {} by {}", wap::pgp::date(s.made), wap::pgp::grouped(&s.fingerprint));
        if s.signing_key != s.fingerprint { println!("  subkey:      {}", wap::pgp::grouped(&s.signing_key)); }
        if let Some(name) = &s.name { println!("  signer:      {name} (the signer's own claim)"); }
        for w in &s.warnings { println!("  warning:     {w}"); }
    }
    match checked.old {
        sig::Status::Unsigned if checked.openpgp.is_some() => {}
        sig::Status::Unsigned => println!("  signature:   unsigned"),
        sig::Status::Signed(key) => {
            println!("  signature:   valid, signed by {} (the old format)", sig::fingerprint(&key));
            if checked.openpgp.is_none() { println!("  warning:     {}", wap::pgp::Warning::NeverExpires); }
        }
    }
    Ok(())
}

/// `wap sign NAME.WAP [--key KEY] [--old-key KEYFILE]`: check the package
/// as `verify` does, then write it again, in place, with the signer's
/// certificate and the OpenPGP signature `gpg` makes over its other entries
/// (replacing the signatures it had). `KEY` is any name `gpg` knows a key
/// by; without it the only one that can sign packages is used. An old key
/// signs after it, for an ID that was recorded with one (ADR-0226, 7).
fn sign(args: &[String]) -> Result<(), Failure> {
    let mut args = args.to_vec();
    let key = take_option(&mut args, "--key")?;
    let seed = take_option(&mut args, "--old-key")?.map(|file| std::fs::read_to_string(&file).map_err(|e| e.to_string())
        .and_then(|text| sig::parse_key_file(&text)).map_err(|e| format!("{file}: {e}"))).transpose()?;
    let [path] = args.as_slice() else { return Err(Failure::Usage) };
    let data = read_package(path)?;
    let a = Archive::parse(&data).map_err(|e| format!("{path}: {e}"))?;
    let m = read_manifest(&a)?;
    let mut files: Vec<(String, Vec<u8>)> = a.entries().iter()
        .filter(|e| !e.is_dir() && !wap::is_signature_file(&e.name))
        .map(|e| a.read(e).map(|c| (e.name.clone(), c)))
        .collect::<Result<_, _>>().map_err(|e| format!("{path}: {e}"))?;
    let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
    let mut read = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, d)| d.clone())
        .ok_or_else(|| format!("{name}: not in the package"));
    wap::check_contents(&m, &names, &mut read, &icon_in_library).map_err(Failure::Problems)?;
    let key = gpg::key(key.as_deref(), sig::now())?;
    let certificate = gpg::certificate(&key)?;
    files.push((wap::CERTIFICATE_NAME.to_string(), certificate));
    let signature = gpg::sign(&key, &sig::openpgp_message(files.iter().map(|(n, c)| (n.as_str(), c.as_slice()))))?;
    files.push((wap::OPENPGP_NAME.to_string(), signature));
    if let Some(seed) = &seed {
        let digest = sig::digest(files.iter().map(|(n, c)| (n.as_str(), c.as_slice())));
        files.push((wap::SIGNATURE_NAME.to_string(), sig::encode(&sig::sign(seed, &digest))));
    }
    let package = zip::write(&files)?;
    // What Warpine will say of it, before it replaces anything.
    let checked = Archive::parse(&package).map_err(|e| e.to_string()).and_then(|a| sig::check(&a))?;
    let signer = checked.openpgp.ok_or("the signature was not written")?;
    if let Some(w) = signer.warnings.first() { return Err(Failure::Message(format!("not signed: the signature would be {w}"))); }
    let tmp = format!("{path}.{}.signing", std::process::id());
    let write = || {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        std::io::Write::write_all(&mut f, &package)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{path}: {e}")
    })?;
    println!("wap: signed {path} ({}) by {}", m.id, wap::pgp::grouped(&signer.fingerprint));
    if signer.signing_key != signer.fingerprint { println!("wap: with its subkey {}", wap::pgp::grouped(&signer.signing_key)); }
    if let Some(name) = &signer.name { println!("wap: the package now carries that key's certificate, with the name {name}"); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The icon library is read by name.
    #[test]
    fn icon_names_are_found_in_the_library() {
        assert!(icon_in_library("folder") && icon_in_library("text-plain"));
        assert!(!icon_in_library("no-such-icon-anywhere"));
    }

    /// `wap`'s list of built-in modules is Warpine's (`module_base`).
    #[test]
    fn builtin_modules_match_warpine() {
        let src = include_str!("../loader/constants.rs");
        let body = &src[src.find("pub fn module_base").expect("module_base")..];
        let body = &body[..body.find("_ => return None").expect("its end")];
        let mut names: Vec<&str> = body.lines().filter_map(|l| {
            let l = l.trim();
            l.strip_prefix('"').and_then(|r| r.split('"').next())
        }).collect();
        let mut ours = wap::BUILTIN_MODULES.to_vec();
        names.sort_unstable();
        ours.sort_unstable();
        assert_eq!(names, ours);
    }

    /// A package's contents are checked: the program, the icon, the
    /// imports, a DLL of the package satisfying one.
    #[test]
    fn contents_are_checked() {
        fn lx(imports: &[&str]) -> Vec<u8> {
            let mut d = vec![0u8; 0x200];
            d[0x00..0x02].copy_from_slice(b"LX");
            d[0x70..0x74].copy_from_slice(&0x100u32.to_le_bytes());
            d[0x74..0x78].copy_from_slice(&(imports.len() as u32).to_le_bytes());
            let mut at = 0x100;
            for n in imports {
                d[at] = n.len() as u8;
                d[at + 1..at + 1 + n.len()].copy_from_slice(n.as_bytes());
                at += 1 + n.len();
            }
            d
        }
        let m = manifest::parse("[package]\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = 'BIN\\P.EXE'\nicon = \"folder\"\n").unwrap();
        let check = |files: Vec<(&str, Vec<u8>)>, m: &Manifest| {
            let names: Vec<String> = files.iter().map(|(n, _)| n.to_string()).collect();
            let mut read = |name: &str| files.iter().find(|(n, _)| *n == name).map(|(_, d)| d.clone()).ok_or(name.to_string());
            wap::check_contents(m, &names, &mut read, &icon_in_library)
        };
        assert_eq!(check(vec![("bin/p.exe", lx(&["DOSCALLS", "MINE"])), ("LIB/MINE.DLL", lx(&["PMWIN"]))], &m), Ok(()));
        let e = check(vec![("BIN/P.EXE", lx(&["DOSCALLS", "OTHER"]))], &m).unwrap_err();
        assert!(e.len() == 1 && e[0].contains("OTHER"), "{e:?}");
        let e = check(vec![("BIN/P.EXE", b"text".to_vec())], &m).unwrap_err();
        assert!(e[0].contains("not an LX or WE"), "{e:?}");
        let e = check(vec![], &m).unwrap_err();
        assert!(e[0].contains("not in the package"), "{e:?}");
        let e = check(vec![("BIN/P.EXE", lx(&[])), ("A/X.DLL", lx(&[])), ("B/x.dll", lx(&[]))], &m).unwrap_err();
        assert!(e[0].contains("two DLLs"), "{e:?}");
        let mut no_icon = m.clone();
        no_icon.icon = Some(manifest::Icon::Library("no-such-icon-anywhere".into()));
        assert!(check(vec![("BIN/P.EXE", lx(&[]))], &no_icon).is_err());
        no_icon.icon = Some(manifest::Icon::File("P.ICO".into()));
        assert!(check(vec![("BIN/P.EXE", lx(&[]))], &no_icon).is_err());
        assert!(check(vec![("BIN/P.EXE", lx(&[])), ("p.ico", vec![])], &no_icon).is_ok());
        // An input method engine (format 5) is a WE DLL without windows.
        let engine = manifest::parse("[package]\nformat = \"5\"\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = 'BIN\\P.EXE'\n[input-engine]\n").unwrap();
        let we = |imports: &[&str]| {
            let mut d = lx(imports);
            d[..2].copy_from_slice(b"WE");
            d[0x10..0x14].copy_from_slice(&0x8000u32.to_le_bytes());
            d
        };
        let mut program = we(&["DOSCALLS"]);
        program[0x10..0x14].fill(0);
        let e = check(vec![("BIN/P.EXE", program)], &engine).unwrap_err();
        assert!(e.len() == 1 && e[0].contains("not a WE DLL"), "{e:?}");
        assert_eq!(check(vec![("BIN/P.EXE", we(&["DOSCALLS"]))], &engine), Ok(()));
        let e = check(vec![("BIN/P.EXE", lx(&["DOSCALLS"]))], &engine).unwrap_err();
        assert!(e.len() == 1 && e[0].contains("not a WE DLL"), "{e:?}");
        let e = check(vec![("BIN/P.EXE", we(&["DOSCALLS", "PMGPI"]))], &engine).unwrap_err();
        assert!(e.len() == 1 && e[0].contains("uses windows"), "{e:?}");
        // A service's program (format 3) is an executable of the package.
        let with_service = manifest::parse("[package]\nformat = \"3\"\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = 'BIN\\P.EXE'\n\
            [service-sync]\nprogram = 'BIN\\SYNC.EXE'\n").unwrap();
        assert_eq!(check(vec![("BIN/P.EXE", lx(&[])), ("BIN/SYNC.EXE", lx(&["DOSCALLS"]))], &with_service), Ok(()));
        let e = check(vec![("BIN/P.EXE", lx(&[]))], &with_service).unwrap_err();
        assert!(e.len() == 1 && e[0].contains("service SYNC's program"), "{e:?}");
        let e = check(vec![("BIN/P.EXE", lx(&[])), ("BIN/SYNC.EXE", b"text".to_vec())], &with_service).unwrap_err();
        assert!(e[0].contains("not an executable"), "{e:?}");
    }
}
