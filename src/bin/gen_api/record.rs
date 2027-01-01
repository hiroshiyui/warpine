// SPDX-License-Identifier: GPL-3.0-or-later
//! `gen_api check-record` / `gen-record`: what is promised is written down
//! (ADR-0243, round 2 of its plan). `targets/api_record.txt` holds every
//! ordinal from its first day on and, for what is marked stable, the mark
//! itself, each header, prototype, variable, constant, macro, type and
//! structure's layout at both widths, read from the SDK by clang. A later version may add lines. A line that
//! changed or went away fails the check, and `gen-record` does not write
//! over it: who means it deletes the line by hand, where a reviewer sees it.
//!
//! What a program compiles into itself, the inline functions' parameters and
//! bodies and the C++ headers, is there as its text after the preprocessor (`record_cxx.rs`).
//!
//! What is not in it: `const` or `volatile` of a pointer itself, a
//! prototype's parameter names, what a C header says to C++ alone, and which
//! C++ header declares a name.

use super::marks::api_marks::{parse, Mark, Table, CONSTANTS, HEADERS, MARKS};
use super::record_cxx::{self, Expanded, CXX};
use super::marks::{covers, files_below, HEADER_MIXED};
use super::rust_sys::{builtin, parse_type, run_clang, top_level_files, Arch, CTy, AST};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;

/// The record, from the repository's root.
pub const RECORD: &str = "targets/api_record.txt";

/// The library in every program: what it uses of a header is as stable as
/// it is (ADR-0243 rule 4).
pub const CARRIED: &str = "sdk/libc";

/// TCPIP32's calls are SO32DLL's and TCP32DLL's, under this prefix in the def.
pub const SAME_AS: &str = "tcpip32_";

/// What an ordinal nobody may use again says after its name.
const GONE: &str = " gone: ";

const PREAMBLE: &str = "\
# What Warpine promises, written down (ADR-0243): `gen_api check-record`
# compares the SDK with it, `gen_api gen-record` adds what is new. A line that
# changed is a broken promise: neither command writes over it. If it is meant
# (before 1.0.0, or for one of the record's two reasons), delete the line and
# run gen-record again. The ordinal of a call that is gone stays:
# `MODULE.N NAME gone: why`.
";

/// The kinds of line, in the file's order. `mark MODULE.NAME` is a stable
/// call, so that a mark taken away shows whatever else the record has of it;
/// `inline` is the parameters' names and the body of an inline function, which has its `call` too;
/// `header A` is a stable header and `header os2.h:A` one `os2.h` includes.
const KINDS: [&str; 11] = ["mark", "header", "call", "inline", "var", "type", "struct", "field", "const", "macro", "c++"];

/// The header that includes the others.
const MAIN_HEADER: &str = "os2.h";

/// What stands before a macro's text that is no expression.
const TEXT: &str = "text";

/// Everything written down.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Record {
    /// Module and ordinal: the call's name, and why it is gone.
    ordinals: BTreeMap<(String, u32), (String, Option<String>)>,
    /// Kind and name: what it is for a 32-bit program and for a WE one.
    items: BTreeMap<(usize, String), [Option<String>; 2]>,
}

impl Record {
    fn add(&mut self, kind: &str, name: &str, width: usize, value: String) {
        let kind = KINDS.iter().position(|k| *k == kind).expect("a kind of KINDS");
        assert!(!value.contains(" | 64: ") && !value.starts_with("32: ") && !value.starts_with("64: "), "{name}: a value like the file's own marks");
        assert!(!name.contains(" = "), "{name}: the file would end it earlier");
        self.items.entry((kind, name.to_owned())).or_default()[width] = Some(value);
    }

    pub fn summary(&self) -> String {
        let count = |k: &str| self.items.keys().filter(|(i, _)| KINDS[*i] == k).count();
        format!("{} ordinals, {} prototypes, {} structures, {} constants", self.ordinals.len(), count("call"), count("struct"), count("const"))
    }

    fn write(&self) -> String {
        let mut out = PREAMBLE.to_owned();
        for ((module, n), (name, gone)) in &self.ordinals {
            let _ = writeln!(out, "{module}.{n} {name}{}", gone.as_ref().map_or(String::new(), |g| format!("{GONE}{g}")));
        }
        for ((kind, name), widths) in &self.items {
            let value = match widths {
                [Some(a), Some(b)] if a == b => a.clone(),
                [Some(a), Some(b)] => format!("32: {a} | 64: {b}"),
                [Some(a), None] => format!("32: {a}"),
                [None, Some(b)] => format!("64: {b}"),
                [None, None] => continue,
            };
            let _ = writeln!(out, "{} {name} = {value}", KINDS[*kind]);
        }
        out
    }

    fn read(text: &str) -> Result<Record, String> {
        let mut record = Record::default();
        for (n, line) in text.lines().enumerate() {
            if line.is_empty() || line.starts_with('#') { continue; }
            let bad = |what: &str| format!("line {}: {what}: {line}", n + 1);
            let (first, rest) = line.split_once(' ').ok_or_else(|| bad("one word"))?;
            if let Some((module, ordinal)) = first.split_once('.') {
                let ordinal = ordinal.parse().map_err(|_| bad("no ordinal"))?;
                let (name, gone) = rest.split_once(GONE).map_or((rest, None), |(name, why)| (name, Some(why.to_owned())));
                if record.ordinals.insert((module.to_owned(), ordinal), (name.to_owned(), gone)).is_some() { return Err(bad("an ordinal twice")); }
                continue;
            }
            let kind = KINDS.iter().position(|k| *k == first).ok_or_else(|| bad("no such kind"))?;
            let (name, value) = rest.split_once(" = ").ok_or_else(|| bad("no value"))?;
            let widths = match (value.strip_prefix("32: "), value.strip_prefix("64: ")) {
                (Some(both), _) => match both.split_once(" | 64: ") {
                    Some((a, b)) => [Some(a.to_owned()), Some(b.to_owned())],
                    None => [Some(both.to_owned()), None],
                },
                (_, Some(b)) => [None, Some(b.to_owned())],
                _ => [Some(value.to_owned()), Some(value.to_owned())],
            };
            if record.items.insert((kind, name.to_owned()), widths).is_some() { return Err(bad("a name twice")); }
        }
        Ok(record)
    }

    /// What `now` breaks of this record, and how many lines it adds.
    fn compare(&self, now: &Record) -> (Vec<String>, usize) {
        let mut broken = Vec::new();
        let mut added = 0;
        for ((module, n), (name, gone)) in &self.ordinals {
            match (now.ordinals.get(&(module.clone(), *n)), gone) {
                (Some((new, _)), Some(why)) => broken.push(format!("{module}.{n} is {new}: it was {name}'s ({why}), and an ordinal is never used twice")),
                (Some((new, _)), None) if new != name => broken.push(format!("{module}.{n} is {new}: it was {name}'s")),
                (None, None) => broken.push(format!("{module}.{n} {name} is not in the def: say \"{}why\" behind its name", GONE.trim_start())),
                _ => {}
            }
        }
        added += now.ordinals.keys().filter(|k| !self.ordinals.contains_key(k)).count();
        for (key @ (kind, name), old) in &self.items {
            let new = now.items.get(key).cloned().unwrap_or_default();
            for (width, (old, new)) in ["32-bit", "WE"].iter().zip(old.iter().zip(&new)) {
                let Some(old) = old else { continue };
                match new {
                    Some(new) if new == old => {}
                    Some(new) => broken.push(format!("{} {name} ({width}) was {old} and is {new}", KINDS[*kind])),
                    None => broken.push(format!("{} {name} ({width}) is gone, or no longer stable; it was {old}", KINDS[*kind])),
                }
            }
        }
        for (key, new) in &now.items {
            let old = self.items.get(key).cloned().unwrap_or_default();
            added += old.iter().zip(new).filter(|(o, n)| o.is_none() && n.is_some()).count();
        }
        (broken, added)
    }
}

// ── What the headers say ─────────────────────────────────────────────────

/// A macro of the headers: its parameters, when it takes any, and its text.
struct Macro { params: Option<String>, text: String }

/// The macros the headers define, with the header of each.
fn macros(text: &str, header_of: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String, Macro)> {
    let mut header = None;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(marker) = line.strip_prefix("# ") {
            if let Some(file) = marker.split('"').nth(1) { header = header_of(file); }
            continue;
        }
        let (Some(def), Some(header)) = (line.strip_prefix("#define "), &header) else { continue };
        let end = def.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(def.len());
        let (name, rest) = def.split_at(end);
        // The headers' own: `__x`, and what guards one against a second time.
        if name.starts_with("__") || (name.ends_with("_H") && rest.trim().is_empty()) { continue; }
        let (params, text) = match rest.strip_prefix('(').and_then(|r| r.split_once(')')) {
            Some((params, text)) => (Some(params.split(',').map(str::trim).collect::<Vec<_>>().join(", ")), text),
            None => (None, rest),
        };
        out.push((header.clone(), name.to_owned(), Macro { params, text: text.split_whitespace().collect::<Vec<_>>().join(" ") }));
    }
    out
}

/// The SDK's headers a program gets that includes the first line's alone.
fn reached(text: &str, header_of: &dyn Fn(&str) -> Option<String>) -> BTreeSet<String> {
    text.lines().filter_map(|l| l.strip_prefix("# ")).take_while(|m| !m.starts_with("2 \"<stdin>\""))
        .filter_map(|m| header_of(m.split('"').nth(1)?)).collect()
}

/// The structures and unions defined inside `record` under a name of their
/// own, which C lets a program use like any other.
fn nested<'a>(record: &'a Value, out: &mut Vec<&'a Value>) {
    for d in record["inner"].as_array().into_iter().flatten().filter(|d| d["kind"] == "RecordDecl") {
        if d["name"].as_str().is_some_and(|n| !n.is_empty()) && d["completeDefinition"].as_bool() == Some(true) { out.push(d); }
        nested(d, out);
    }
}

/// The value clang worked out for an enumerator's or a bit field's
/// expression, which may stand under casts.
fn constant_value(expression: &Value) -> Option<&str> {
    expression["value"].as_str().or_else(|| constant_value(expression["inner"].as_array()?.first()?))
}

/// The headers as one program of one width sees them.
struct Seen<'a> {
    arch: Arch,
    /// Every declaration, with its header when that is the SDK's.
    decls: Vec<(Option<String>, &'a Value)>,
    typedefs: HashMap<String, CTy>,
}

/// A field of a structure: its path, what `offsetof` says to it (not for a
/// bit field), and its type or the bit field's place and width.
struct Field { path: String, offset: bool, what: String }

impl Seen<'_> {
    /// A type with every name resolved to what it stands for, so that a
    /// typedef that changed shows wherever it is used.
    fn plain(&self, t: &CTy) -> String {
        match t {
            CTy::Named { name, .. } if name == "char" || name == "void" => name.clone(),
            CTy::Named { name, .. } => match (builtin(name, self.arch), self.typedefs.get(name)) {
                (Some(b), _) => b.to_owned(),
                // `typedef struct { … } X` stands for itself.
                (None, Some(CTy::Tag { tag, kind, .. })) if tag.starts_with('(') => format!("{kind} {name}"),
                (None, Some(to)) => self.plain(to),
                (None, None) => name.clone(),
            },
            CTy::Tag { kind, .. } if kind == "enum" => "i32".to_owned(),
            CTy::Tag { kind, tag, .. } if tag.starts_with('(') => kind.clone(),
            CTy::Tag { kind, tag, .. } => format!("{kind} {tag}"),
            CTy::Ptr(to) => format!("*{}{}", if to.is_const() { "const " } else { "" }, self.plain(to)),
            CTy::Array(of, n) => format!("[{}; {}]", self.plain(of), n.map_or(String::new(), |n| n.to_string())),
            CTy::Func { ret, params, variadic, stdcall } => {
                let mut args: Vec<String> = params.iter().map(|p| match p {
                    CTy::Array(of, _) => self.plain(&CTy::Ptr(of.clone())),
                    p => self.plain(p),
                }).collect();
                if *variadic { args.push("...".to_owned()); }
                format!("{}({}) -> {}", if *stdcall && self.arch == Arch::X86 { "stdcall " } else { "" }, args.join(", "), self.plain(ret))
            }
        }
    }

    fn plain_of(&self, d: &Value) -> Result<String, String> {
        let text = d["type"]["qualType"].as_str().unwrap_or("");
        parse_type(text).map(|t| self.plain(&t)).map_err(|e| format!("{}: {text}: {e}", d["name"].as_str().unwrap_or("?")))
    }

    /// The fields of a structure or union, those of the nameless ones in it
    /// under the member they belong to.
    fn fields(&self, record: &Value, below: &str, out: &mut Vec<Field>) -> Result<(), String> {
        let inner: Vec<&Value> = record["inner"].as_array().into_iter().flatten().collect();
        let mut place = 0;
        for (i, f) in inner.iter().enumerate() {
            if f["kind"] != "FieldDecl" { continue; }
            place += 1;
            let name = f["name"].as_str().unwrap_or("");
            let path = if below.is_empty() || name.is_empty() { format!("{below}{name}") } else { format!("{below}.{name}") };
            let text = f["type"]["qualType"].as_str().unwrap_or("");
            let ty = parse_type(text).map_err(|e| format!("{path}: {text}: {e}"))?;
            // A nameless structure stands right before the field it is of.
            let nameless = i.checked_sub(1).map(|b| inner[b]).filter(|b| b["kind"] == "RecordDecl" && b["name"].as_str().is_none_or(str::is_empty));
            if f["isBitfield"].as_bool() == Some(true) {
                let width = constant_value(&f["inner"][0]).ok_or_else(|| format!("{path}: no width"))?;
                let path = if name.is_empty() { format!("{below}(gap {place})") } else { path };
                out.push(Field { path, offset: false, what: format!("member {place}, {width} bits of {}", self.plain(&ty)) });
                continue;
            }
            if !name.is_empty() { out.push(Field { path: path.clone(), offset: true, what: self.plain(&ty) }); }
            if let Some(nested) = nameless {
                let below = if matches!(ty, CTy::Array(..)) { format!("{path}[0]") } else { path };
                self.fields(nested, &below, out)?;
            }
        }
        Ok(())
    }
}

/// What a probe asks clang to compute, by the number in its name.
enum Ask { Size(String), Align(String), Offset(String, String), Integer(String) }

/// A probe's answers, by the number of what was asked: values, and types.
type Answers = (HashMap<usize, u64>, HashMap<usize, CTy>);

/// The answers to `asks` and the types of the macros `typed`, for `arch`.
fn probe(clang: &str, include: &Path, arch: Arch, source: &str, asks: &[Ask], typed: &[String]) -> Result<Answers, String> {
    let mut text = source.to_owned();
    for (n, ask) in asks.iter().enumerate() {
        let value = match ask {
            Ask::Size(t) => format!("sizeof({t})"),
            Ask::Align(t) => format!("_Alignof({t})"),
            Ask::Offset(t, path) => format!("__builtin_offsetof({t}, {path})"),
            Ask::Integer(e) => e.clone(),
        };
        let _ = writeln!(text, "enum : unsigned long long {{ __wrp_n_{n} = (unsigned long long)({value}) }};");
    }
    for (n, name) in typed.iter().enumerate() { let _ = writeln!(text, "typedef __typeof__({name}) __wrp_t_{n};"); }
    let json: Value = serde_json::from_str(&run_clang(clang, include, arch, &text, &AST)?).map_err(|e| format!("clang's JSON: {e}"))?;
    let (mut values, mut types) = (HashMap::new(), HashMap::new());
    for d in json["inner"].as_array().into_iter().flatten().filter(|d| d["isInvalid"].as_bool() != Some(true)) {
        if d["kind"] == "EnumDecl" {
            for e in d["inner"].as_array().into_iter().flatten().filter(|e| e["isInvalid"].as_bool() != Some(true)) {
                let Some(n) = e["name"].as_str().and_then(|n| n.strip_prefix("__wrp_n_")).and_then(|n| n.parse().ok()) else { continue };
                if let Some(v) = e["inner"][0]["value"].as_str().and_then(|v| v.parse().ok()) { values.insert(n, v); }
            }
        } else if let Some(n) = d["name"].as_str().and_then(|n| n.strip_prefix("__wrp_t_")).and_then(|n| n.parse().ok()) {
            let t = &d["type"];
            if let Ok(t) = parse_type(t["desugaredQualType"].as_str().or(t["qualType"].as_str()).unwrap_or("")) { types.insert(n, t); }
        }
    }
    Ok((values, types))
}

/// What is asked of the marks: whether something is stable.
pub struct Stable<'a> { pub tables: &'a [Table<'a>], pub calls: &'a [(&'a str, &'a str, u32)], pub carried: BTreeSet<String> }

impl Stable<'_> {
    fn header(&self, header: &str) -> bool {
        self.tables.iter().find(|t| t.name == HEADERS)
            .is_some_and(|t| t.entries.iter().any(|e| covers(e.name, header) && e.mark == Mark::Stable))
    }

    pub fn call(&self, module: &str, name: &str) -> bool {
        self.tables.iter().find(|t| t.name == module).and_then(|t| t.of(name)).is_some_and(|m| m.0 == Mark::Stable)
    }

    /// A function: by its own mark when it is a call (under the name it is
    /// linked by, else its own), else its header's.
    fn function(&self, header: &str, name: &str, link: &str) -> bool {
        let marks = |name: &str| self.calls.iter().filter(|c| c.1 == name).map(|c| self.call(c.0, name)).collect::<Vec<_>>();
        let marks = Some(marks(link)).filter(|m| !m.is_empty()).unwrap_or_else(|| marks(name));
        if marks.is_empty() { self.header(header) } else { marks.contains(&true) }
    }

    /// A constant: its header's, named one by one, or one the C library uses.
    fn constant(&self, header: &str, name: &str) -> bool {
        self.header(header) || self.carried.contains(name)
            || self.tables.iter().find(|t| t.name == CONSTANTS).is_some_and(|t| t.entries.iter().any(|e| covers(e.name, name) && e.mark == Mark::Stable))
    }
}

/// The headers whose declarations may be stable, as a program that
/// includes them all.
pub fn all_headers(tables: &[Table], include: &Path) -> Result<String, String> {
    let marked = tables.iter().find(|t| t.name == HEADERS).ok_or("no headers' table")?;
    let mut names = files_below(include).map_err(|e| format!("{}: {e}", include.display()))?;
    names.retain(|h| h.ends_with(".h") && marked.entries.iter().any(|e| covers(e.name, h) && (e.mark == Mark::Stable || e.why.contains(HEADER_MIXED))));
    names.sort_by_key(|h| (h != MAIN_HEADER, h.clone()));
    Ok(names.iter().map(|h| format!("#include <{h}>\n")).collect())
}

/// Add what the headers promise a program of `arch`.
fn read_headers(record: &mut Record, clang: &str, include: &Path, arch: Arch, stable: &Stable, source: &str) -> Result<(), String> {
    let width = usize::from(arch == Arch::X86_64);
    let root = format!("{}/", include.display());
    let header_of = |file: &str| file.strip_prefix(&root).map(str::to_owned);
    let json = run_clang(clang, include, arch, source, &AST)?;
    let files = top_level_files(&json);
    let expanded = Expanded::new(source, |source, extra| run_clang(clang, include, arch, source, extra))?;
    let tu: Value = serde_json::from_str(&json).map_err(|e| format!("clang's JSON: {e}"))?;
    let decls = tu["inner"].as_array().ok_or("no declarations")?;
    let mut seen = Seen { arch, decls: Vec::new(), typedefs: HashMap::new() };
    for (d, file) in decls.iter().zip(&files) {
        if d["isInvalid"].as_bool() == Some(true) { return Err(format!("{file}: {} is invalid", d["name"].as_str().unwrap_or("?"))); }
        if d["kind"] == "TypedefDecl" && d["isImplicit"].as_bool() != Some(true) && let Ok(t) = parse_type(d["type"]["qualType"].as_str().unwrap_or("")) {
            // `typedef struct { … } X`: clang may call the nameless one X.
            let nameless = seen.decls.last().is_some_and(|(_, b)| b["kind"] == "RecordDecl" && b["name"].as_str().is_none_or(str::is_empty));
            let t = match t { CTy::Tag { kind, konst, .. } if nameless => CTy::Tag { kind, tag: "(".to_owned(), konst }, t => t };
            seen.typedefs.insert(d["name"].as_str().unwrap_or("").to_owned(), t);
        }
        seen.decls.push((header_of(file), d));
    }

    // The declarations. A structure of a header that is not stable counts
    // when a stable one names it.
    let mut structs: BTreeMap<String, (bool, &Value)> = BTreeMap::new();
    let mut named = String::new();
    let same = expanded.declarations(decls.len())?;
    for (i, (header, d)) in seen.decls.iter().enumerate() {
        let Some(header) = header else { continue };
        let name = d["name"].as_str().unwrap_or("");
        let link = d["mangledName"].as_str().unwrap_or(name);
        match d["kind"].as_str().unwrap_or("") {
            "FunctionDecl" if (!name.starts_with("__") || stable.calls.iter().any(|c| c.1 == link)) && stable.function(header, name, link) => {
                if let Some(body) = expanded.body(&same[i])? { record.add("inline", name, width, body); }
                let link = if link == name { String::new() } else { format!(" as {link}") };
                let value = seen.plain_of(d)? + &link;
                named.push_str(&format!(" {value} "));
                record.add("call", name, width, value);
            }
            "TypedefDecl" if !name.starts_with("__") && stable.header(header) => {
                let value = seen.plain(&seen.typedefs[name]);
                named.push_str(&format!(" {value} "));
                record.add("type", name, width, value);
            }
            "VarDecl" if stable.header(header) => {
                let value = seen.plain_of(d)?;
                named.push_str(&format!(" {value} "));
                record.add("var", name, width, value);
            }
            "RecordDecl" if d["completeDefinition"].as_bool() == Some(true) => {
                let mut inside = Vec::new();
                nested(d, &mut inside);
                for n in inside {
                    let tag = format!("{} {}", n["tagUsed"].as_str().unwrap_or("struct"), n["name"].as_str().unwrap_or(""));
                    structs.insert(tag, (stable.header(header), n));
                }
                let kind = d["tagUsed"].as_str().unwrap_or("struct");
                let name = if name.is_empty() {
                    let Some((_, next)) = seen.decls.get(i + 1).filter(|(_, n)| n["kind"] == "TypedefDecl") else { continue };
                    next["name"].as_str().unwrap_or("")
                } else { name };
                structs.insert(format!("{kind} {name}"), (stable.header(header), d));
            }
            "EnumDecl" if stable.header(header) => {
                let mut next = 0i64;
                for e in d["inner"].as_array().into_iter().flatten().filter(|e| e["kind"] == "EnumConstantDecl") {
                    if let Some(given) = e["inner"].as_array().and_then(|i| i.first()) {
                        next = constant_value(given).and_then(|v| v.parse().ok()).ok_or_else(|| format!("{}: no value", e["name"]))?;
                    }
                    record.add("const", e["name"].as_str().unwrap_or(""), width, format!("{next} i32"));
                    next += 1;
                }
            }
            _ => {}
        }
    }
    // The structures, with those they name in turn.
    let mut taken: BTreeMap<&String, Vec<Field>> = BTreeMap::new();
    loop {
        let names = |s: &str| named.match_indices(s).any(|(at, _)| !named[at + s.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'));
        let next: Vec<&String> = structs.iter().filter(|(s, (own, _))| !taken.contains_key(s) && (*own || names(s))).map(|(s, _)| s).collect();
        if next.is_empty() { break; }
        for s in next {
            let mut fields = Vec::new();
            seen.fields(structs[s].1, "", &mut fields)?;
            for f in &fields { named.push_str(&format!(" {} ", f.what)); }
            taken.insert(s, fields);
        }
    }

    // The headers themselves.
    let text = run_clang(clang, include, arch, source, &["-E", "-dD"])?;
    for header in seen.decls.iter().filter_map(|(h, _)| h.clone()).chain(macros(&text, &header_of).into_iter().map(|(h, ..)| h)).collect::<BTreeSet<_>>() {
        if stable.header(&header) { record.add("header", &header, width, "stable".to_owned()); }
    }
    for header in reached(&text, &header_of).iter().filter(|h| *h != MAIN_HEADER && stable.header(h)) {
        record.add("header", &format!("{MAIN_HEADER}:{header}"), width, "included".to_owned());
    }

    // The macros.
    let found: Vec<(String, Macro)> = macros(&text, &header_of).into_iter()
        .filter(|(header, name, _)| stable.constant(header, name)).map(|(_, name, m)| (name, m)).collect();
    let plain: Vec<String> = found.iter().filter(|(_, m)| m.params.is_none()).map(|(n, _)| n.clone()).collect();

    // What clang works out: sizes, offsets and values.
    let mut asks = Vec::new();
    for (s, fields) in &taken {
        // A nameless structure's name is its typedef's.
        let c = if structs[*s].1["name"].as_str().is_none_or(str::is_empty) { s.split_once(' ').map_or("", |p| p.1).to_owned() } else { (*s).clone() };
        asks.push(Ask::Size(c.clone()));
        asks.push(Ask::Align(c.clone()));
        asks.extend(fields.iter().filter(|f| f.offset).map(|f| Ask::Offset(c.clone(), f.path.clone())));
    }
    let constants_at = asks.len();
    asks.extend(plain.iter().map(|n| Ask::Integer(n.clone())));
    let (values, types) = probe(clang, include, arch, source, &asks, &plain)?;
    let mut at = 0;
    let mut answer = |what: &str| { at += 1; values.get(&(at - 1)).copied().ok_or_else(|| format!("clang did not work out {what}")) };
    for (s, fields) in &taken {
        let name = s.split_once(' ').map_or("", |p| p.1);
        let (size, align) = (answer(s)?, answer(s)?);
        record.add("struct", name, width, format!("{size} bytes, aligned to {align}"));
        for f in fields {
            let value = if f.offset { format!("at {}: {}", answer(&format!("{s}.{}", f.path))?, f.what) } else { f.what.clone() };
            record.add("field", &format!("{name}.{}", f.path), width, value);
        }
    }
    for (n, name) in plain.iter().enumerate() {
        let text = &found.iter().rev().find(|(f, m)| f == name && m.params.is_none()).expect("one of found").1.text;
        let ty = types.get(&n).map(|t| seen.plain(t));
        match (values.get(&(constants_at + n)), ty) {
            (Some(v), Some(ty)) if !matches!(ty.as_str(), "f32" | "f64" | "long double") => {
                let v = if ty.starts_with('i') { (*v as i64).to_string() } else { v.to_string() };
                record.add("const", name, width, format!("{v} {ty}"));
            }
            // A string or a number with a point: as it is written.
            (_, Some(ty)) if ty.starts_with("[char; ") || ty.starts_with('f') || ty == "long double" => record.add("const", name, width, format!("{text} {ty}")),
            (_, Some(ty)) => record.add("macro", name, width, format!("{text} {ty}")),
            (_, None) => record.add("macro", name, width, format!("{TEXT} {text}").trim_end().to_owned()),
        }
    }
    for (name, m) in &found {
        if let Some(params) = &m.params { record.add("macro", name, width, format!("({params}) {}", m.text).trim_end().to_owned()); }
    }
    Ok(())
}

/// The words of the C library's sources.
pub fn carried_words(dir: &Path) -> Result<BTreeSet<String>, String> {
    let mut words = BTreeSet::new();
    for f in files_below(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let text = std::fs::read_to_string(dir.join(&f)).map_err(|e| format!("{f}: {e}"))?;
        words.extend(text.split(|c: char| !(c.is_alphanumeric() || c == '_')).map(str::to_owned));
    }
    Ok(words)
}

/// What the def, the headers and their `marks` promise now.
fn now(clang: &str, calls: &[(&str, &str, u32)], include: &Path, marks: &str) -> Result<Record, String> {
    let tables = parse(marks)?;
    let stable = Stable { tables: &tables, calls, carried: carried_words(Path::new(CARRIED))? };
    let source = all_headers(&tables, include)?;
    let mut cxx = files_below(include).map_err(|e| format!("{}: {e}", include.display()))?;
    cxx.retain(|h| h.starts_with(CXX) && stable.header(h));
    cxx.sort();
    let mut record = ordinals(calls);
    // Each width by itself, at the same time.
    let widths = std::thread::scope(|s| {
        let runs = Arch::ALL.map(|arch| s.spawn({
            let (stable, source, cxx) = (&stable, &source, &cxx);
            move || {
                let mut r = Record::default();
                read_headers(&mut r, clang, include, arch, stable, source)?;
                let width = usize::from(arch == Arch::X86_64);
                let names: Vec<&str> = cxx.iter().map(String::as_str).collect();
                for h in &names { r.add("header", h, width, "stable".to_owned()); }
                if !names.is_empty() { record_cxx::read(&mut |name, value| r.add("c++", name, width, value), clang, include, arch, &names)?; }
                Ok(r)
            }
        }));
        runs.map(|r| r.join().unwrap_or_else(|_| Err("a pass over the headers panicked".to_owned())))
    });
    for r in widths {
        for (key, new) in r?.items {
            let both = record.items.entry(key).or_default();
            for (b, n) in both.iter_mut().zip(new) { if n.is_some() { *b = n; } }
        }
    }
    for (module, name, _) in calls.iter().filter(|c| stable.call(c.0, c.1)) {
        for width in 0..Arch::ALL.len() { record.add("mark", &format!("{module}.{name}"), width, "stable".to_owned()); }
    }
    let gaps = gaps(&record, &stable);
    if gaps.is_empty() { Ok(record) } else { Err(gaps.join("\n")) }
}

/// What the marks call stable and the headers do not say: a call without a
/// prototype, and a constant.
fn gaps(record: &Record, stable: &Stable) -> Vec<String> {
    let of = |kind: &str| -> BTreeSet<&str> { record.items.keys().filter(|(k, _)| KINDS[*k] == kind).map(|(_, n)| n.as_str()).collect() };
    let prototypes = of("call");
    let linked: BTreeSet<&str> = record.items.values().flatten().flatten().filter_map(|v| v.rsplit_once(" as ")).map(|(_, l)| l).collect();
    let mut gaps = Vec::new();
    for (module, name, _) in stable.calls {
        if !stable.call(module, name) { continue; }
        // `_getshort` and `_getlong` lose their `_` after the prefix.
        let plain = name.strip_prefix(SAME_AS).unwrap_or(name);
        let underscored = format!("_{plain}");
        let declared = [*name, plain, underscored.as_str()].iter().any(|n| prototypes.contains(n) || linked.contains(n));
        if !declared { gaps.push(format!("{module}.{name} is stable, and no header declares it")); }
    }
    // A macro that is an expression at one width only names something the
    // other lacks.
    let widths_of = |kind: &str, name: &str| {
        let kind = KINDS.iter().position(|k| *k == kind).expect("a kind of KINDS");
        record.items.get(&(kind, name.to_owned())).cloned().unwrap_or_default()
    };
    for (_, name) in record.items.keys().filter(|(k, _)| KINDS[*k] == "macro") {
        let (values, texts) = (widths_of("const", name), widths_of("macro", name));
        let expression = |w: usize| match (&values[w], &texts[w]) {
            (Some(_), _) => Some(true),
            (None, text) => text.as_ref().map(|t| !t.starts_with(TEXT)),
        };
        if let (Some(a), Some(b)) = (expression(0), expression(1)) && a != b {
            gaps.push(format!("macro {name} has a value in {} programs only", if a { "32-bit" } else { "WE" }));
        }
    }
    let constants: BTreeSet<&str> = of("const").union(&of("macro")).copied().collect();
    for e in stable.tables.iter().filter(|t| t.name == CONSTANTS).flat_map(|t| &t.entries) {
        if !constants.iter().any(|c| covers(e.name, c)) { gaps.push(format!("[{CONSTANTS}] {}: no such constant", e.name)); }
    }
    gaps
}

/// The def's part of the record, which needs no clang.
fn ordinals(calls: &[(&str, &str, u32)]) -> Record {
    Record { ordinals: calls.iter().map(|(module, name, n)| (((*module).to_owned(), *n), ((*name).to_owned(), None))).collect(), items: BTreeMap::new() }
}

/// The def's part of the check alone.
#[cfg(test)]
pub fn ordinals_kept(calls: &[(&str, &str, u32)], path: &Path) -> Result<(), Vec<String>> {
    let mut old = Record::read(&std::fs::read_to_string(path).map_err(|e| vec![e.to_string()])?).map_err(|e| vec![e])?;
    old.items.clear();
    match old.compare(&ordinals(calls)) {
        (broken, 0) if broken.is_empty() => Ok(()),
        (broken, 0) => Err(broken),
        (_, added) => Err(vec![format!("{added} ordinals are not in the record: gen_api gen-record")]),
    }
}

/// Compare the SDK with the record, or add to it what is new (`write`).
/// `Err`: each promise broken.
pub fn run(clang: &str, calls: &[(&str, &str, u32)], include: &Path, path: &Path, write: bool) -> Result<String, Vec<String>> {
    let one = |e: String| vec![e];
    // Without the old record nothing can be compared, and what is gone is
    // forgotten: that is never an empty one.
    let old = std::fs::read_to_string(path).map_err(|e| format!("{e}: bring it back with git"))
        .and_then(|text| Record::read(&text)).map_err(|e| one(format!("{}: {e}", path.display())))?;
    let mut now = now(clang, calls, include, MARKS).map_err(one)?;
    let (broken, added) = old.compare(&now);
    if !broken.is_empty() { return Err(broken); }
    // The ordinals that are gone stay.
    for (key, was) in &old.ordinals { now.ordinals.entry(key.clone()).or_insert_with(|| was.clone()); }
    if write { std::fs::write(path, now.write()).map_err(|e| one(format!("{}: {e}", path.display())))?; }
    else if added > 0 { return Err(one(format!("{} lacks {added} new promises: cargo run --bin gen_api -- gen-record", path.display()))); }
    Ok(format!("✓  {}: {}{}", path.display(), now.summary(), if write { format!(" ({added} new)") } else { String::new() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(lines: &str) -> Record { Record::read(lines).unwrap() }

    const OLD: &str = "A.1 Foo\nA.2 Bar gone: replaced by Baz\ncall Foo = (u32) -> u32\nstruct S = 32: 8 bytes | 64: 16 bytes\nconst N = 64: 3 i32\n";

    #[test]
    fn a_record_reads_as_it_was_written() {
        let r = record(OLD);
        assert_eq!(r.write(), format!("{PREAMBLE}{OLD}"));
        assert_eq!(record(&r.write()), r);
        for (text, says) in [("A.x Foo", "line 1: no ordinal"), ("A.1 Foo\nA.1 Bar", "line 2: an ordinal twice"), ("thing X = 1", "line 1: no such kind"),
                             ("call Foo", "line 1: no value"), ("const A = 1\nconst A = 2", "line 2: a name twice"), ("Foo", "line 1: one word")] {
            assert!(Record::read(text).unwrap_err().starts_with(says), "{text}");
        }
    }

    /// More is no broken promise: a call, a constant, a name at the other
    /// width.
    #[test]
    fn what_is_new_is_counted_only() {
        let old = record(OLD);
        assert_eq!(old.compare(&record("A.1 Foo\ncall Foo = (u32) -> u32\nstruct S = 32: 8 bytes | 64: 16 bytes\nconst N = 64: 3 i32\n")), (vec![], 0));
        let (broken, added) = old.compare(&record("A.1 Foo\nA.3 Baz\ncall Foo = (u32) -> u32\ncall Baz = () -> u32\nstruct S = 32: 8 bytes | 64: 16 bytes\nconst N = 3 i32\n"));
        assert_eq!((broken, added), (vec![], 4), "an ordinal, a call at two widths and a constant at one");
    }

    /// Every way to break a promise is found, with what it was.
    #[test]
    fn what_changed_or_went_away_is_named() {
        let old = record(OLD);
        for (from, to, says) in [
            ("A.1 Foo\n", "A.1 Fooo\n", "A.1 is Fooo: it was Foo's"),
            ("A.1 Foo\n", "", "A.1 Foo is not in the def"),
            ("A.1 Foo\n", "A.1 Foo\nA.2 New\n", "A.2 is New: it was Bar's (replaced by Baz)"),
            ("64: 16 bytes", "64: 24 bytes", "struct S (WE) was 16 bytes and is 24 bytes"),
            ("const N = 64: 3 i32\n", "", "const N (WE) is gone, or no longer stable; it was 3 i32"),
        ] {
            let now = OLD.replace("A.2 Bar gone: replaced by Baz\n", "").replace(from, to);
            let (broken, _) = old.compare(&record(&now));
            assert_eq!(broken.len(), 1, "{says}: {broken:?}");
            assert!(broken[0].starts_with(says), "{says}: {broken:?}");
        }
        // A prototype changed at both widths breaks both.
        assert_eq!(old.compare(&record(&OLD.replace("A.2 Bar gone: replaced by Baz\n", "").replace("(u32) ->", "(u64) ->"))).0.len(), 2);
    }

    const HEADER: &str = "\
#define FLAG 2
#define FLAG_NAME \"flag\"
#define TWICE(x) ((x) * 2)
#define inner_first in.first
#define APIENTRY __attribute__((__cdecl__))
typedef unsigned long ULONG;
typedef int (APIENTRY *CALLBACK)(ULONG);
enum { ONE = 1u, SIZED = sizeof(int), NEXT };
struct outer { struct inner { short first, second; } in; union { int number; char *text; }; int low : 3; int : 2; int high : 4; };
extern int counter;
int APIENTRY Foo(const struct outer *o, CALLBACK f);
static __inline__ int within(int a, int b) { /* why */
  return a + FLAG; }
int APIENTRY same(int a) __asm__(\"other_same\");
#include <more.h>
";
    const CALLS: [(&str, &str, u32); 3] = [("A", "Foo", 1), ("B", "same", 1), ("C", "other_same", 1)];
    const MARKED: &str = "[headers]\n\"os2.h\" = \"stable\"\n\"more.h\" = \"stable\"\n[A]\nmark = \"stable\"\n[B]\nmark = \"stable\"\n[C]\nmark = \"stable\"\n";

    fn promised(header: &str, more: &str, marks: &str) -> Result<Record, String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("os2.h"), header).unwrap();
        std::fs::write(dir.path().join("more.h"), more).unwrap();
        now("clang", &CALLS, dir.path(), marks)
    }

    /// Each kind of change to a header or a mark is seen in the record made
    /// of it (code review 2026-12-27).
    #[test]
    fn a_change_of_a_header_or_a_mark_breaks_the_record() {
        if super::super::rust_sys::clang_major("clang").is_none() { eprintln!("skipping: no clang"); return; }
        const MORE: &str = "#define MORE 1\n";
        let old = promised(HEADER, MORE, MARKED).unwrap();
        let text = old.write();
        for line in ["const SIZED = 4 i32", "const NEXT = 5 i32", "field inner.second = at 2: i16", "var counter = i32", "macro inner_first = text in.first",
                     "header os2.h:more.h = included", "mark C.other_same = stable", "call same = (i32) -> i32 as other_same",
                     "inline within = (a, b) { return a + 2; }"] {
            assert!(text.lines().any(|l| l == line), "no {line:?} in\n{text}");
        }
        assert_eq!(old.compare(&promised(HEADER, MORE, MARKED).unwrap()), (vec![], 0));
        for (from, to, says) in [
            ("first, second;", "second, first;", "field inner.first"),
            ("struct inner { short first", "struct inner { int first", "struct inner "),
            ("char *text;", "char text;", "field outer.text"),
            ("low : 3; int : 2;", "low : 3; int : 3;", "field outer.(gap "),
            ("int low : 3;", "int low : 4;", "field outer.low"),
            ("ONE = 1u", "ONE = 3u", "const ONE"),
            ("SIZED = sizeof(int)", "SIZED = sizeof(short)", "const SIZED"),
            ("FLAG 2", "FLAG 3", "const FLAG "),
            ("\"flag\"", "\"flap\"", "const FLAG_NAME"),
            ("(x) * 2", "(x) * 3", "macro TWICE"),
            ("in.first\n", "in.second\n", "macro inner_first"),
            ("return a + FLAG", "return a - FLAG", "inline within"),
            ("within(int a, int b)", "within(int b, int a)", "inline within"),
            ("APIENTRY __attribute__((__cdecl__))", "APIENTRY __attribute__((__regparm__(2)))", "macro APIENTRY"),
            ("*CALLBACK)(ULONG)", "*CALLBACK)(char)", "type CALLBACK"),
            ("extern int counter;", "extern short counter;", "var counter"),
            ("const struct outer *o", "struct outer *o", "call Foo"),
            ("\"other_same\"", "\"same\"", "C.other_same is stable, and no header declares it"),
            ("#include <more.h>\n", "", "header os2.h:more.h"),
        ] {
            assert_eq!(HEADER.matches(from).count(), 1, "{from}");
            let broken = promised(&HEADER.replace(from, to), MORE, MARKED).map_or_else(|e| vec![e], |now| old.compare(&now).0);
            assert!(broken.iter().any(|b| b.starts_with(says)), "{from:?} to {to:?}: {broken:?}");
        }
        for module in ["A", "B", "C"] {
            let marks = MARKED.replace(&format!("[{module}]\nmark = \"stable\""), &format!("[{module}]\nmark = \"provisional\""));
            match promised(HEADER, MORE, &marks) {
                Ok(now) => assert!(old.compare(&now).0.iter().any(|b| b.starts_with(&format!("mark {module}."))), "{module}"),
                // Without C's mark nothing declares B's call.
                Err(says) => assert_eq!((module, says.as_str()), ("C", "B.same is stable, and no header declares it")),
            }
        }
        // What only one kind of program can use is no promise to both, and
        // what does not compile is none at all.
        let one = "#ifdef __x86_64__\n#else\nint missing;\n#endif\n#define ONE_KIND missing\n";
        assert!(promised(HEADER, one, MARKED).unwrap_err().contains("ONE_KIND"));
        assert!(promised(HEADER, "typedef nothing NONE;\n", MARKED).is_err());
    }

    /// A record that cannot be read is never taken for an empty one: what is
    /// gone would be forgotten.
    #[test]
    fn a_missing_record_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        for write in [false, true] {
            let says = run("clang", &CALLS, dir.path(), &dir.path().join("none.txt"), write).unwrap_err();
            assert!(says[0].contains("bring it back with git"), "{says:?}");
        }
        assert!(!dir.path().join("none.txt").exists());
    }
}
