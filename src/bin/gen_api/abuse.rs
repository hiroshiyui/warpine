// SPDX-License-Identifier: GPL-3.0-or-later
//! The table of the calls that `samples/api_abuse` misuses (`gen_api
//! gen-abuse` / `check-abuse`, ADR-0244): every stable call, with what the
//! SDK's headers say of each argument.
//!
//! A type alone does not say what a number is for, so its parameter's name
//! helps: `cbBuf` is a size, `flOptions` flags, `ulTimeout` a time. What a
//! call needs beyond that to succeed is in the sample's `hints.inc`. A call
//! that is not made stands in [`NOT_MADE`] with its reason, or in the
//! record's list of calls without a prototype; any other is an error.

use super::marks::api_marks::{parse, MARKS};
use super::record::{all_headers, carried_words, Stable, CARRIED, SAME_AS};
use super::rust_sys::{parse_type, run_clang, top_level_files, Arch, CTy};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

/// The generated table, from the repository's root.
pub const OUTPUT: &str = "samples/api_abuse/calls.inc";

/// The most arguments a row holds (`api_abuse.c`'s `MAX_ARGS`):
/// `WinCreateWindow` has 13.
const MAX_ARGS: usize = 14;

/// Warpine's own calls that need the Presentation Manager's program: they
/// are about its windows.
const OF_WINDOWS: [&str; 2] = ["WrpNotifyHost", "WrpSetWindowInputType"];

/// Stable calls the program does not make, and why.
pub const NOT_MADE: &[(&str, &str)] = &[
    ("DosExit", "it ends the program or the thread"),
    ("DosUnwindException", "it unwinds the caller's own stack: a wrong frame ends the program, as it should"),
    ("DosRaiseException", "it raises what it is given in the program itself"),
    ("DosSetExceptionHandler", "it links the caller's own stack, which the program then runs through"),
    ("DosUnsetExceptionHandler", "it links the caller's own stack, which the program then runs through"),
    ("DosExitList", "it answers by starting the program's exit routine"),
    ("WrpAtThreadEnd", "the thread would run what it was given when it ends"),
    ("DosEnterCritSec", "it stops the program's other threads, the one that watches among them"),
    ("DosSetDateTime", "it would set the clock of the session"),
    ("inet_makeaddr", "its result is a structure, which the program has no place for"),
    ("WrpLeaveCallback", "it leaves the callback it is called from"),
    ("WrpRegisterUnwindTables", "the C library's own: the program then unwinds by what it is given"),
    ("WrpDeregisterUnwindTables", "the C library's own: the program can no longer unwind"),
];

/// The answers for the calls Warpine lacks (ADR-0245); its table `[WE]` has
/// those only WE programs lack, which a test of `loader/missing.rs` holds
/// against the loader.
const MISSING_CALLS: &str = include_str!("../../../targets/missing_calls.toml");

/// Whether a WE program lacks `call` of `module`: one that names it does not
/// start, so the WE program of the sample leaves it out.
fn we_lacks(module: &str, call: &str) -> bool {
    MISSING_CALLS.lines().skip_while(|l| *l != "[WE]").skip(1).take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once(" = "))
        .any(|(name, _)| name == module || name.split_once('.') == Some((module, call)))
}

/// The module whose entry serves socket call `name` of `module` too, when
/// it is made there: TCPIP32's calls are SO32DLL's and TCP32DLL's (ADR-0182),
/// and in a WE program (`arch`) those are TCPIP64's by link name.
fn made_elsewhere(stable: &Stable, module: &str, name: &str, arch: Arch) -> Option<&'static str> {
    let made = |m: &'static str, n: &str| stable.calls.iter().any(|c| c.0 == m && c.1 == n && stable.call(m, n)).then_some(m);
    match (module, arch) {
        ("TCPIP32", _) => name.strip_prefix(SAME_AS).and_then(|n| made("SO32DLL", n).or_else(|| made("TCP32DLL", n)).or_else(|| made("TCP32DLL", &format!("_{n}")))),
        ("SO32DLL" | "TCP32DLL", Arch::X86_64) => made("TCPIP64", &format!("tcpip64_{name}")),
        _ => None,
    }
}

/// What an argument is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind { Value, Size, Flags, Time, Wide, Handle, Text, Input, Data, HandleOut, PointerOut, Function }

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Value => "K_VALUE",
            Kind::Size => "K_SIZE",
            Kind::Flags => "K_FLAGS",
            Kind::Time => "K_TIME",
            Kind::Wide => "K_WIDE",
            Kind::Handle => "K_HANDLE",
            Kind::Text => "K_TEXT",
            Kind::Input => "K_INPUT",
            Kind::Data => "K_DATA",
            Kind::HandleOut => "K_HANDLE_OUT",
            Kind::PointerOut => "K_POINTER_OUT",
            Kind::Function => "K_FUNCTION",
        }
    }
}

/// The types that name a thing of Warpine's, beside those that begin with
/// an H and a capital.
const HANDLES: [&str; 5] = ["PID", "TID", "FHLOCK", "LocaleObject", "UconvObject"];
/// Names of that form that are no handles.
const NO_HANDLES: [&str; 1] = ["HIOQ_NONE"];

fn is_handle(name: &str) -> bool {
    let mut c = name.chars();
    (c.next() == Some('H') && c.next().is_some_and(|c| c.is_ascii_uppercase()) && !NO_HANDLES.contains(&name)) || HANDLES.contains(&name)
}

/// Whether `name` has `part` as a word: at its start, or with a capital.
fn has_word(name: &str, part: &str) -> bool {
    let mut capital = part.to_owned();
    capital[..1].make_ascii_uppercase();
    name.contains(&capital) || name.strip_prefix(part).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_lowercase()))
}

/// What a number is for, by its parameter's name.
fn number_kind(name: &str) -> Kind {
    let any = |parts: &[&str]| parts.iter().any(|p| has_word(name, p));
    let prefix = |p: &str| name.strip_prefix(p).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_lowercase()));
    if any(&["timeout", "msec", "time"]) && !prefix("id") { return Kind::Time; }
    if any(&["cb", "cch", "len", "length", "size", "count"]) || name.ends_with("len") { return Kind::Size; }
    if any(&["fl", "fs", "flag", "flags", "options", "attr", "attribute"]) || prefix("f") { return Kind::Flags; }
    Kind::Value
}

struct Arg { kind: Kind, handle: String, size: String, name: String }

/// The typedefs, to look through a name, and the structures the headers
/// define (of the others only pointers are known).
struct Types(HashMap<String, CTy>, BTreeSet<String>);

impl Types {
    /// `t` with its outer names resolved, and the handle's name when one of
    /// them is one.
    fn look(&self, t: &CTy) -> (CTy, Option<String>) {
        let mut t = t.clone();
        let mut handle = None;
        while let CTy::Named { name, .. } = &t {
            if handle.is_none() && is_handle(name) { handle = Some(name.clone()); }
            let Some(next) = self.0.get(name) else { break };
            t = next.clone();
        }
        (t, handle)
    }

    fn arg(&self, name: &str, text: &str, arch: Arch) -> Result<Arg, String> {
        let written = parse_type(text)?;
        let (t, mut handle) = self.look(&written);
        // The sockets' `int s` (`accept_and_recv`'s `long s`).
        if name == "s" && handle.is_none() && matches!(&t, CTy::Named { name, .. } if name == "int" || name == "long") { handle = Some("SOCKET".to_owned()); }
        // `typedef LHANDLE HFILE, *PHFILE`: the name says what it points to.
        let pointed = match &written {
            CTy::Named { name, .. } => name.strip_prefix('P').filter(|n| is_handle(n)).map(str::to_owned),
            _ => None,
        };
        let make = |kind, handle: Option<String>, size: String| Ok(Arg { kind, handle: handle.unwrap_or_else(|| "NONE".to_owned()), size, name: name.to_owned() });
        if let Some(h) = handle { return make(Kind::Handle, Some(h), "0".to_owned()); }
        match t {
            CTy::Named { name: n, .. } if matches!(n.as_str(), "float" | "double" | "long double") => Err(format!("{name}: a floating-point value")),
            CTy::Named { name: n, .. } => {
                let wide = n.contains("long long") || matches!(n.as_str(), "int64_t" | "uint64_t" | "__int64_t" | "__uint64_t");
                if wide && arch == Arch::X86 { make(Kind::Wide, None, "0".to_owned()) } else { make(number_kind(name), None, "0".to_owned()) }
            }
            CTy::Tag { ref kind, .. } if kind == "enum" => make(Kind::Value, None, "0".to_owned()),
            // A structure by value: only one of a register's size.
            CTy::Tag { ref tag, .. } if tag == "in_addr" => make(Kind::Value, None, "0".to_owned()),
            CTy::Tag { .. } => Err(format!("{name}: a structure by value")),
            CTy::Func { .. } => make(Kind::Function, None, "0".to_owned()),
            CTy::Ptr(to) | CTy::Array(to, _) => {
                let (inner, handle) = self.look(&to);
                let handle = pointed.or(handle);
                let constant = self.constant(&to);
                match inner {
                    CTy::Func { .. } => make(Kind::Function, None, "0".to_owned()),
                    _ if handle.is_some() && !constant && !matches!(inner, CTy::Tag { .. }) => make(Kind::HandleOut, handle, self.size(text)),
                    CTy::Named { name: n, .. } if n == "void" => make(if constant { Kind::Input } else { Kind::Data }, None, "0".to_owned()),
                    // A string the call only reads. `PSZ` is written so in
                    // the references where a call does not write either.
                    CTy::Named { name: n, .. } if n == "char" || n == "unsigned char" => {
                        let string = text.contains("SZ") || (constant && n == "char");
                        make(if string { Kind::Text } else if constant { Kind::Input } else { Kind::Data }, None, "0".to_owned())
                    }
                    CTy::Ptr(_) => make(Kind::PointerOut, None, self.size(text)),
                    CTy::Tag { ref tag, .. } if !tag.starts_with('(') && !self.1.contains(tag) =>
                        make(if constant { Kind::Input } else { Kind::Data }, None, "0".to_owned()),
                    _ => make(if constant { Kind::Input } else { Kind::Data }, None, self.size(text)),
                }
            }
        }
    }

    /// Whether what a pointer points to is constant, through names.
    fn constant(&self, t: &CTy) -> bool {
        t.is_const() || matches!(t, CTy::Named { name, .. } if self.0.get(name).is_some_and(|n| self.constant(n)))
    }

    /// The C expression for the size of what the type `text` points to.
    fn size(&self, text: &str) -> String {
        // An array parameter is a pointer.
        match text.split_once('[') { Some((of, _)) => format!("sizeof({})", of.trim()), None => format!("sizeof(*({text})0)") }
    }
}

/// The rows of one width: by (module, name).
type Rows = BTreeMap<(String, String), Result<String, String>>;

fn rows(clang: &str, include: &Path, arch: Arch, stable: &Stable, source: &str) -> Result<Rows, String> {
    let root = format!("{}/", include.display());
    let json = run_clang(clang, include, arch, source, &["-Xclang", "-ast-dump=json"])?;
    let files = top_level_files(&json);
    let tu: Value = serde_json::from_str(&json).map_err(|e| format!("clang's JSON: {e}"))?;
    let decls = tu["inner"].as_array().ok_or("no declarations")?;
    let complete = decls.iter().filter(|d| d["completeDefinition"].as_bool() == Some(true)).filter_map(|d| d["name"].as_str());
    let mut types = Types(HashMap::new(), complete.map(str::to_owned).collect());
    let mut rows = Rows::new();
    for (d, file) in decls.iter().zip(&files) {
        let name = d["name"].as_str().unwrap_or("");
        let written = d["type"]["qualType"].as_str().unwrap_or("");
        if d["kind"] == "TypedefDecl" {
            if let Ok(t) = parse_type(written) { types.0.insert(name.to_owned(), t); }
            continue;
        }
        if d["kind"] != "FunctionDecl" || name.starts_with("_os2p_") || !file.starts_with(&root) { continue; }
        let link = d["mangledName"].as_str().unwrap_or(name);
        // The calls of the def it is.
        let same = |n: &str| n == link || n == name || n.strip_prefix(SAME_AS).is_some_and(|n| n == link || n == name);
        for (module, call, _) in stable.calls.iter().filter(|c| same(c.1) && stable.call(c.0, c.1) && made_elsewhere(stable, c.0, c.1, arch).is_none()) {
            if arch == Arch::X86_64 && we_lacks(module, call) { continue; }
            rows.insert(((*module).to_owned(), (*call).to_owned()), row(&types, module, call, name, d, written, arch));
        }
    }
    Ok(rows)
}

fn row(types: &Types, module: &str, call: &str, name: &str, d: &Value, written: &str, arch: Arch) -> Result<String, String> {
    let CTy::Func { ret, .. } = parse_type(written)? else { return Err("no function".to_owned()) };
    let (plain, handle) = types.look(&ret);
    let code = matches!(&*ret, CTy::Named { name, .. } if super::we_calls::CODE_RESULTS.contains(&name.as_str())) || (module == "UCONV" || module == "LIBUNI");
    let result = match (&plain, &handle) {
        (CTy::Named { name, .. }, _) if name == "void" => "R_NONE",
        (CTy::Named { name, .. }, _) if name == "double" || name == "float" => return Err("a floating-point result".to_owned()),
        (_, Some(_)) => "R_HANDLE",
        (CTy::Ptr(_), _) => "R_POINTER",
        _ if code => "R_CODE",
        _ => "R_VALUE",
    };
    let mut args = Vec::new();
    for p in d["inner"].as_array().into_iter().flatten().filter(|p| p["kind"] == "ParmVarDecl") {
        args.push(types.arg(p["name"].as_str().unwrap_or(""), p["type"]["qualType"].as_str().unwrap_or(""), arch)?);
    }
    if args.len() > MAX_ARGS { return Err(format!("{} arguments", args.len())); }
    let mut out = format!("    {{ \"{call}\", F({name}), M_{module}, {result}, T_{}, {}, {{", handle.unwrap_or_else(|| "NONE".to_owned()), args.len());
    for a in &args { let _ = write!(out, " {{ {}, T_{}, {}, \"{}\" }},", a.kind.name(), a.handle, a.size, a.name); }
    out.push_str(if args.is_empty() { " { 0, 0, 0, 0 } } },\n" } else { " } },\n" });
    Ok(out)
}

/// The table's text and what it says of itself.
fn generate(clang: &str, calls: &[(&str, &str, u32)], include: &Path) -> Result<(String, String), Vec<String>> {
    let one = |e: String| vec![e];
    let tables = parse(MARKS).map_err(one)?;
    let stable = Stable { tables: &tables, calls, carried: carried_words(Path::new(CARRIED)).map_err(one)? };
    let source = all_headers(&tables, include).map_err(one)?;
    let widths = std::thread::scope(|s| {
        let runs = Arch::ALL.map(|arch| s.spawn({
            let (stable, source) = (&stable, &source);
            move || rows(clang, include, arch, stable, source)
        }));
        runs.map(|r| r.join().unwrap_or_else(|_| Err("a pass over the headers panicked".to_owned())))
    });
    let [lx, we] = widths;
    let (lx, we) = (lx.map_err(one)?, we.map_err(one)?);

    let mut problems = Vec::new();
    // The text program's calls, and the Presentation Manager's: a program
    // that imports PMWIN has no text screen.
    let mut bodies = [String::new(), String::new()];
    let mut handles = BTreeSet::new();
    let (mut made, mut left) = (0, 0);
    for (module, name, _) in calls.iter().filter(|c| stable.call(c.0, c.1)) {
        let body = &mut bodies[usize::from(module.starts_with("PM") || *module == "HELPMGR" || OF_WINDOWS.contains(name))];
        if let Some((_, why)) = NOT_MADE.iter().find(|n| n.0 == *name) {
            let _ = writeln!(body, "    /* {name}: not made: {why}. */");
            left += 1;
            continue;
        }
        if let Some(there) = made_elsewhere(&stable, module, name, Arch::X86) {
            let _ = writeln!(body, "    /* {name}: {there}'s entry serves it. */");
            left += 1;
            continue;
        }
        let key = ((*module).to_owned(), (*name).to_owned());
        let (a, b) = (lx.get(&key), we.get(&key));
        if a.is_none() && b.is_none() {
            problems.push(format!("{module}.{name}: no header declares it"));
            continue;
        }
        let mut of = |r: Option<&Result<String, String>>| match r {
            Some(Ok(t)) => t.clone(),
            Some(Err(e)) => { problems.push(format!("{module}.{name}: {e}: say so in NOT_MADE")); String::new() }
            None => String::new(),
        };
        let (a, b) = (of(a), of(b));
        for t in [&a, &b] { handles.extend(t.match_indices(" T_").map(|(i, _)| t[i + 3..].split(',').next().unwrap_or("").to_owned())); }
        let _ = match (a.as_str(), b.as_str()) {
            (a, b) if a == b => write!(body, "{a}"),
            ("", b) => write!(body, "#ifdef __x86_64__\n{b}#endif\n"),
            (a, "") => write!(body, "#ifndef __x86_64__\n{a}#endif\n"),
            (a, b) => write!(body, "#ifdef __x86_64__\n{b}#else\n{a}#endif\n"),
        };
        made += 1;
    }
    if !problems.is_empty() { return Err(problems); }
    handles.remove("NONE");
    let list: Vec<String> = handles.iter().map(|h| format!("H({h})")).collect();
    let text = format!(
        "/* SPDX-License-Identifier: GPL-3.0-or-later */\n\
         /* The calls api_abuse misuses (ADR-0244), from the SDK's headers, and\n\
         \x20* the headers they are in and the types of their handles.\n\
         \x20* @generated by `cargo run --bin gen_api -- gen-abuse`: do not edit. */\n\
         #if defined(ABUSE_HEADERS)\n{source}#elif defined(ABUSE_HANDLES)\n{}\n#elif defined(ABUSE_PM)\n{}#else\n{}#endif\n", list.join("\n"), bodies[1], bodies[0]);
    Ok((text, format!("✓  {OUTPUT}: {made} stable calls, {left} not made")))
}

/// Write the table, or compare it.
pub fn run(clang: &str, calls: &[(&str, &str, u32)], include: &Path, write: bool) -> Result<String, Vec<String>> {
    let (text, summary) = generate(clang, calls, include)?;
    if write {
        std::fs::write(OUTPUT, text).map_err(|e| vec![format!("{OUTPUT}: {e}")])?;
    } else if std::fs::read_to_string(OUTPUT).unwrap_or_default() != text {
        return Err(vec![format!("{OUTPUT} is stale: cargo run --bin gen_api -- gen-abuse")]);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_known_by_its_name() {
        for (name, kind) in [("cbBuf", Kind::Size), ("ulLength", Kind::Size), ("cchName", Kind::Size), ("flOptions", Kind::Flags),
                             ("fsAttr", Kind::Flags), ("fWait", Kind::Flags), ("ulTimeout", Kind::Time), ("msec", Kind::Time),
                             ("ulFrequency", Kind::Value), ("idTimer", Kind::Value), ("first", Kind::Value), ("", Kind::Value)] {
            assert_eq!(number_kind(name), kind, "{name}");
        }
    }

    #[test]
    fn a_handle_is_known_by_its_type() {
        for name in ["HFILE", "HWND", "PID", "TID", "UconvObject"] { assert!(is_handle(name), "{name}"); }
        for name in ["Handle", "H", "HIOQ_NONE", "ULONG", ""] { assert!(!is_handle(name), "{name}"); }
    }

    #[test]
    fn arguments_are_what_the_headers_say() {
        let types = Types([("ULONG", "unsigned int"), ("HFILE", "ULONG"), ("PHFILE", "HFILE *"), ("PVOID", "void *"),
                           ("PCSZ", "const char *"), ("PULONG", "ULONG *")]
                          .map(|(n, t)| (n.to_owned(), parse_type(t).unwrap())).into(), BTreeSet::new());
        let of = |name: &str, text: &str| {
            let a = types.arg(name, text, Arch::X86).unwrap();
            (a.kind, a.handle, a.size)
        };
        let is = |kind, handle: &str, size: &str| (kind, handle.to_owned(), size.to_owned());
        assert_eq!(of("hFile", "HFILE"), is(Kind::Handle, "HFILE", "0"));
        assert_eq!(of("phf", "PHFILE"), is(Kind::HandleOut, "HFILE", "sizeof(*(PHFILE)0)"));
        assert_eq!(of("pszName", "PCSZ"), is(Kind::Text, "NONE", "0"));
        assert_eq!(of("pBuffer", "PVOID"), is(Kind::Data, "NONE", "0"));
        assert_eq!(of("pcbActual", "PULONG"), is(Kind::Data, "NONE", "sizeof(*(PULONG)0)"));
        assert_eq!(of("ppb", "PVOID *").0, Kind::PointerOut);
        assert_eq!(of("cbRead", "ULONG"), is(Kind::Size, "NONE", "0"));
    }
}
