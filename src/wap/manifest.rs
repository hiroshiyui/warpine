// SPDX-License-Identifier: GPL-3.0-or-later

//! A package's manifest, `WAP.TOML` (ADR-0165, item 4): a strict subset
//! of TOML 1.0 (<https://toml.io/en/v1.0.0>) and the keys Warpine knows.
//!
//! The TOML subset:
//! - comments (`#` to the end of a line) and blank lines;
//! - table headers `[name]` with a bare name; each table once;
//! - `key = value` with a bare key (`A-Z a-z 0-9 _ -`), each key once per
//!   table;
//! - values: basic strings `"…"` (escapes `\" \\ \n \t \r \b \f \uXXXX
//!   \UXXXXXXXX`), literal strings `'…'`, `true` / `false`, and arrays of
//!   strings, which may span lines and end with a comma.
//!
//! No dotted keys, inline tables, numbers, dates or multi-line strings.
//! Anything else, and any table or key the schema does not name, is
//! refused with its line number. The manifest is untrusted input, fuzzed
//! by `fuzz/fuzz_targets/wap_manifest.rs` (ADR-0112).
//!
//! The schema (Warpine's own, unverified):
//!
//! ```toml
//! [package]
//! id = "org.example.notes"        # required: reverse-DNS, lower case
//! name = "Notes"                  # required
//! version = "1.2.0"               # required: 1 to 4 numbers
//! program = "NOTES.EXE"           # required: a file in the package
//! description = "Takes notes"     # optional
//! icon = "accessories-text-editor"   # optional: a Breeze icon (ADR-0164)
//! icon-file = "NOTES.ICO"         # optional, instead: a file in the package
//!
//! [file-types]                    # optional
//! extensions = ["TXT", "NOTE"]
//! types = ["Plain Text"]          # .TYPE values
//!
//! [permissions]                   # optional; nothing granted when absent
//! read = ["C:\\DOCUMENTS"]        # drives and folders it may read
//! write = ["C:\\DOCUMENTS\\NOTES"]  # … and write
//! network = "none"                # "none", "client" or "server"
//! devices = ["sound"]             # "sound", "serial", "printer"
//! ```

use std::collections::{BTreeMap, HashSet};

/// A manifest's file name in a package.
pub const MANIFEST_NAME: &str = "WAP.TOML";
/// A manifest's largest size.
pub const MAX_MANIFEST: usize = 64 * 1024;
/// An ID's longest length (ADR-0165).
pub const MAX_ID: usize = 64;
/// A string value's longest length.
pub const MAX_STRING: usize = 1024;
/// An array's most strings.
pub const MAX_ARRAY: usize = 256;
/// The devices a package may ask for.
pub const DEVICES: [&str; 3] = ["sound", "serial", "printer"];

/// Why a manifest was refused: the line (1-based, 0 for the whole file)
/// and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 { write!(f, "{MANIFEST_NAME}: {}", self.message) }
        else { write!(f, "{MANIFEST_NAME} line {}: {}", self.line, self.message) }
    }
}

impl std::error::Error for ManifestError {}

fn err<T>(line: usize, message: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError { line, message: message.into() })
}

/// A value of the subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Str(String),
    Bool(bool),
    Array(Vec<String>),
}

/// A parsed document: table name → key → (value, line).
pub type Document = BTreeMap<String, BTreeMap<String, (Value, usize)>>;

/// The network access a package asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Network {
    #[default]
    None,
    Client,
    Server,
}

impl Network {
    pub fn name(self) -> &'static str {
        match self { Network::None => "none", Network::Client => "client", Network::Server => "server" }
    }
}

/// What a package may reach (ADR-0165, item 4).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Permissions {
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub network: Network,
    pub devices: Vec<String>,
}

/// A package's icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Icon {
    /// A Breeze icon by name (ADR-0164).
    Library(String),
    /// A file in the package.
    File(String),
}

/// A checked manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub program: String,
    pub description: Option<String>,
    pub icon: Option<Icon>,
    pub extensions: Vec<String>,
    pub types: Vec<String>,
    pub permissions: Permissions,
}

/// Parse the TOML subset.
pub fn parse_document(text: &str) -> Result<Document, ManifestError> {
    if text.len() > MAX_MANIFEST { return err(0, format!("larger than {MAX_MANIFEST} bytes")); }
    let mut doc = Document::new();
    let mut table: Option<String> = None;
    let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l)).peekable();
    while let Some((n, raw)) = lines.next() {
        let line = raw.trim_start_matches([' ', '\t']);
        if line.is_empty() || line.starts_with('#') { continue; }
        if let Some(rest) = line.strip_prefix('[') {
            if rest.starts_with('[') { return err(n, "arrays of tables are not supported"); }
            let Some((name, after)) = rest.split_once(']') else { return err(n, "a table header without `]`") };
            let name = name.trim_matches([' ', '\t']);
            if !is_bare_key(name) { return err(n, format!("not a bare table name: {name:?}")); }
            end_of_line(after, n)?;
            if doc.contains_key(name) { return err(n, format!("table [{name}] given twice")); }
            doc.insert(name.to_string(), BTreeMap::new());
            table = Some(name.to_string());
            continue;
        }
        let Some((key, rest)) = line.split_once('=') else { return err(n, "expected `key = value`") };
        let key = key.trim_matches([' ', '\t']);
        if !is_bare_key(key) { return err(n, format!("not a bare key: {key:?}")); }
        let Some(table) = &table else { return err(n, format!("key {key:?} outside a table")) };
        let mut cur = Cursor { text: rest.trim_start_matches([' ', '\t']), line: n };
        let value = match cur.text.chars().next() {
            Some('[') => {
                cur.text = &cur.text[1..];
                Value::Array(parse_array(&mut cur, &mut lines)?)
            }
            _ => cur.scalar()?,
        };
        end_of_line(cur.text, cur.line)?;
        let keys = doc.get_mut(table).expect("the table was inserted");
        if keys.contains_key(key) { return err(n, format!("key {key:?} given twice")); }
        keys.insert(key.to_string(), (value, n));
    }
    Ok(doc)
}

fn is_bare_key(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Only blanks and a comment may follow a value.
fn end_of_line(rest: &str, line: usize) -> Result<(), ManifestError> {
    let rest = rest.trim_start_matches([' ', '\t']);
    if rest.is_empty() || rest.starts_with('#') { Ok(()) } else { err(line, format!("unexpected {rest:?}")) }
}

/// The rest of a line being read.
struct Cursor<'a> {
    text: &'a str,
    line: usize,
}

impl Cursor<'_> {
    fn skip_blanks(&mut self) {
        self.text = self.text.trim_start_matches([' ', '\t']);
    }

    /// A string or a boolean.
    fn scalar(&mut self) -> Result<Value, ManifestError> {
        if let Some(rest) = self.text.strip_prefix("true") { self.text = rest; return Ok(Value::Bool(true)); }
        if let Some(rest) = self.text.strip_prefix("false") { self.text = rest; return Ok(Value::Bool(false)); }
        Ok(Value::Str(self.string()?))
    }

    /// A basic or literal string.
    fn string(&mut self) -> Result<String, ManifestError> {
        let n = self.line;
        let mut chars = self.text.char_indices();
        let quote = match chars.next() {
            Some((_, q @ ('"' | '\''))) => q,
            _ => return err(n, format!("expected a string, true or false, not {:?}", self.text)),
        };
        if self.text[1..].starts_with(if quote == '"' { "\"\"" } else { "''" }) {
            return err(n, "multi-line strings are not supported");
        }
        let mut out = String::new();
        while let Some((i, c)) = chars.next() {
            if c == quote {
                self.text = &self.text[i + 1..];
                if out.len() > MAX_STRING { return err(n, format!("a string longer than {MAX_STRING} bytes")); }
                return Ok(out);
            }
            if c.is_control() && c != '\t' { return err(n, "a control character in a string"); }
            if c == '\\' && quote == '"' {
                let Some((_, e)) = chars.next() else { break };
                out.push(match e {
                    '"' => '"', '\\' => '\\', 'n' => '\n', 't' => '\t', 'r' => '\r', 'b' => '\u{8}', 'f' => '\u{c}',
                    'u' | 'U' => {
                        let len = if e == 'u' { 4 } else { 8 };
                        let hex: String = chars.by_ref().take(len).map(|(_, c)| c).collect();
                        if hex.len() != len || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                            return err(n, "a bad \\u escape");
                        }
                        u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                            .ok_or(ManifestError { line: n, message: "a \\u escape that is no character".into() })?
                    }
                    other => return err(n, format!("unknown escape \\{other}")),
                });
            } else {
                out.push(c);
            }
        }
        err(n, "a string without its closing quote")
    }
}

/// An array of strings after its `[`, which may continue on later lines.
fn parse_array<'a>(cur: &mut Cursor<'a>, lines: &mut std::iter::Peekable<impl Iterator<Item = (usize, &'a str)>>)
    -> Result<Vec<String>, ManifestError> {
    let mut out = Vec::new();
    let mut want_value = true;
    loop {
        cur.skip_blanks();
        if cur.text.is_empty() || cur.text.starts_with('#') {
            let Some((n, next)) = lines.next() else { return err(cur.line, "an array without `]`") };
            *cur = Cursor { text: next, line: n };
            continue;
        }
        if let Some(rest) = cur.text.strip_prefix(']') {
            cur.text = rest;
            return Ok(out);
        }
        if !want_value { return err(cur.line, "expected `,` or `]` in an array"); }
        out.push(cur.string()?);
        if out.len() > MAX_ARRAY { return err(cur.line, format!("more than {MAX_ARRAY} strings in an array")); }
        cur.skip_blanks();
        if let Some(rest) = cur.text.strip_prefix(',') { cur.text = rest; } else { want_value = false; }
    }
}

/// The schema's tables and their keys.
const SCHEMA: [(&str, &[&str]); 3] = [
    ("package", &["id", "name", "version", "program", "description", "icon", "icon-file"]),
    ("file-types", &["extensions", "types"]),
    ("permissions", &["read", "write", "network", "devices"]),
];

/// Parse and check a manifest.
pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let doc = parse_document(text)?;
    for (table, keys) in &doc {
        let Some((_, known)) = SCHEMA.iter().find(|(t, _)| t == table) else {
            let line = keys.values().map(|(_, l)| *l).min().unwrap_or(0);
            return err(line, format!("unknown table [{table}]"));
        };
        for (key, (_, line)) in keys {
            if !known.contains(&key.as_str()) { return err(*line, format!("unknown key {key:?} in [{table}]")); }
        }
    }
    let get = |table: &str, key: &str| doc.get(table).and_then(|t| t.get(key));
    let string = |table: &str, key: &str| -> Result<Option<(String, usize)>, ManifestError> {
        match get(table, key) {
            None => Ok(None),
            Some((Value::Str(s), line)) => Ok(Some((s.clone(), *line))),
            Some((_, line)) => err(*line, format!("{key} must be a string")),
        }
    };
    let array = |table: &str, key: &str| -> Result<(Vec<String>, usize), ManifestError> {
        match get(table, key) {
            None => Ok((Vec::new(), 0)),
            Some((Value::Array(a), line)) => Ok((a.clone(), *line)),
            Some((_, line)) => err(*line, format!("{key} must be an array of strings")),
        }
    };
    let required = |key: &str| -> Result<(String, usize), ManifestError> {
        string("package", key)?.ok_or(ManifestError { line: 0, message: format!("[package] needs {key}") })
    };
    if !doc.contains_key("package") { return err(0, "no [package] table"); }

    let (id, line) = required("id")?;
    check_id(&id).or_else(|m| err(line, m))?;
    let (name, line) = required("name")?;
    if name.trim().is_empty() || name.chars().any(char::is_control) { return err(line, "name must be a visible text"); }
    let (version, line) = required("version")?;
    check_version(&version).or_else(|m| err(line, m))?;
    let (program, line) = required("program")?;
    check_package_path(&program).or_else(|m| err(line, format!("program: {m}")))?;
    let description = string("package", "description")?.map(|(d, _)| d);
    let icon = match (string("package", "icon")?, string("package", "icon-file")?) {
        (Some(_), Some((_, line))) => return err(line, "give icon or icon-file, not both"),
        (Some((name, line)), None) => {
            if !is_icon_name(&name) { return err(line, format!("not a Breeze icon name: {name:?}")); }
            Some(Icon::Library(name))
        }
        (None, Some((path, line))) => {
            check_package_path(&path).or_else(|m| err(line, format!("icon-file: {m}")))?;
            Some(Icon::File(path))
        }
        (None, None) => None,
    };
    let (extensions, line) = array("file-types", "extensions")?;
    for e in &extensions {
        if e.is_empty() || e.len() > 16 || !e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return err(line, format!("not an extension (letters and digits, without the dot): {e:?}"));
        }
    }
    let (types, line) = array("file-types", "types")?;
    if types.iter().any(|t| t.trim().is_empty() || t.chars().any(char::is_control)) {
        return err(line, "a .TYPE value must be a visible text");
    }
    let mut permissions = Permissions::default();
    for (key, list) in [("read", &mut permissions.read), ("write", &mut permissions.write)] {
        let (paths, line) = array("permissions", key)?;
        for p in &paths { check_os2_path(p).or_else(|m| err(line, format!("{key}: {m}")))?; }
        *list = paths;
    }
    if let Some((network, line)) = string("permissions", "network")? {
        permissions.network = match network.as_str() {
            "none" => Network::None, "client" => Network::Client, "server" => Network::Server,
            other => return err(line, format!("network must be \"none\", \"client\" or \"server\", not {other:?}")),
        };
    }
    let (devices, line) = array("permissions", "devices")?;
    let mut seen = HashSet::new();
    for d in &devices {
        if !DEVICES.contains(&d.as_str()) { return err(line, format!("unknown device {d:?} (known: {})", DEVICES.join(", "))); }
        if !seen.insert(d) { return err(line, format!("device {d:?} given twice")); }
    }
    permissions.devices = devices;
    Ok(Manifest { id, name, version, program, description, icon, extensions, types, permissions })
}

/// An ID: reverse-DNS, at least two parts, each a lower-case letter then
/// lower-case letters, digits, `-` or `_`; at most `MAX_ID` characters.
pub fn check_id(id: &str) -> Result<(), String> {
    let ok = id.len() <= MAX_ID && id.split('.').count() >= 2 && id.split('.').all(|part| {
        let mut b = part.bytes();
        b.next().is_some_and(|c| c.is_ascii_lowercase())
            && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
    });
    if ok { Ok(()) } else {
        Err(format!("not a package ID (reverse-DNS such as org.example.notes, lower case, at most {MAX_ID} characters): {id:?}"))
    }
}

/// A version: one to four numbers separated by dots.
fn check_version(v: &str) -> Result<(), String> {
    let parts: Vec<&str> = v.split('.').collect();
    if (1..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit())) {
        Ok(())
    } else {
        Err(format!("not a version (one to four numbers, such as 1.2.0): {v:?}"))
    }
}

/// A file in the package, as the manifest names it: relative, with `/` or
/// `\` between its parts (an entry's name has `/`).
pub fn check_package_path(p: &str) -> Result<(), String> {
    let path = package_path(p);
    if path.ends_with('/') || super::zip::check_name(&path).is_err() {
        return Err(format!("not a file in the package: {p:?}"));
    }
    Ok(())
}

/// The entry name a manifest's path stands for.
pub fn package_path(p: &str) -> String {
    p.replace('\\', "/")
}

/// An OS/2 drive or folder: `X:` or `X:\…`, no `.` or `..` part, no wild
/// cards.
fn check_os2_path(p: &str) -> Result<(), String> {
    let bad = || Err(format!("not a drive or folder such as C:\\DOCUMENTS: {p:?}"));
    let b = p.as_bytes();
    if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' { return bad(); }
    let rest = &p[2..];
    if rest.is_empty() || rest == "\\" { return Ok(()); }
    let Some(rest) = rest.strip_prefix('\\') else { return bad() };
    let rest = rest.strip_suffix('\\').unwrap_or(rest);
    if rest.split('\\').any(|part| part.is_empty() || part == "." || part == ".."
        || part.chars().any(|c| c.is_control() || "/:*?\"<>|".contains(c))) {
        return bad();
    }
    Ok(())
}

/// A Breeze icon name's characters (ADR-0164).
fn is_icon_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_' || b == b'.' || b == b'+')
}

/// A starting manifest for `wap new`.
pub fn template(id: &str, name: &str, program: &str) -> String {
    let quote = |s: &str| {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    };
    format!("\
# The package's manifest (ADR-0165).

[package]
id = {}
name = {}
version = \"1.0.0\"
program = {}
# description = \"What it does\"
# icon = \"application-x-executable\"    # a Breeze icon, or:
# icon-file = \"PROGRAM.ICO\"            # a file in the package

# [file-types]
# extensions = [\"TXT\"]
# types = [\"Plain Text\"]

[permissions]
# read = [\"C:\\\\DOCUMENTS\"]
# write = [\"C:\\\\DOCUMENTS\"]
network = \"none\"
# devices = [\"sound\"]
", quote(id), quote(name), quote(program))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
# A full manifest.
[package]
id = "org.example.notes"
name = "Notes"   # its title
version = "1.2.0"
program = 'BIN\NOTES.EXE'
description = "Takes \"notes\"\u00e9"
icon = "accessories-text-editor"

[file-types]
extensions = ["TXT", "NOTE",]
types = [
  "Plain Text",   # the .TYPE
]

[permissions]
read = ["C:\\DOCUMENTS", "D:"]
write = ['C:\DOCUMENTS\NOTES']
network = "client"
devices = ["sound"]
"#;

    /// Every key of the schema, read.
    #[test]
    fn a_full_manifest_reads() {
        let m = parse(FULL).unwrap();
        assert_eq!(m.id, "org.example.notes");
        assert_eq!(m.name, "Notes");
        assert_eq!(m.version, "1.2.0");
        assert_eq!(m.program, "BIN\\NOTES.EXE");
        assert_eq!(package_path(&m.program), "BIN/NOTES.EXE");
        assert_eq!(m.description.as_deref(), Some("Takes \"notes\"é"));
        assert_eq!(m.icon, Some(Icon::Library("accessories-text-editor".into())));
        assert_eq!(m.extensions, ["TXT", "NOTE"]);
        assert_eq!(m.types, ["Plain Text"]);
        assert_eq!(m.permissions.read, ["C:\\DOCUMENTS", "D:"]);
        assert_eq!(m.permissions.write, ["C:\\DOCUMENTS\\NOTES"]);
        assert_eq!(m.permissions.network, Network::Client);
        assert_eq!(m.permissions.devices, ["sound"]);
    }

    /// The template `wap new` writes is a valid manifest.
    #[test]
    fn the_template_is_a_manifest() {
        let m = parse(&template("org.example.hello", "Hello \"World\"", "HELLO.EXE")).unwrap();
        assert_eq!((m.id.as_str(), m.name.as_str(), m.program.as_str()), ("org.example.hello", "Hello \"World\"", "HELLO.EXE"));
        assert_eq!(m.permissions, Permissions::default());
    }

    /// Each mistake is refused with its line.
    #[test]
    fn mistakes_are_refused_with_their_line() {
        let base = "[package]\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n";
        assert!(parse(base).is_ok());
        let cases: &[(&str, usize)] = &[
            ("unknown = 1\n", 6),
            ("[other]\nx = \"1\"\n", 7),
            ("[permissions]\nnetwork = \"everything\"\n", 7),
            ("[permissions]\ndevices = [\"camera\"]\n", 7),
            ("[permissions]\nread = [\"C:\\\\..\\\\X\"]\n", 7),
            ("[permissions]\nread = [\"/home\"]\n", 7),
            ("[permissions]\nread = \"C:\"\n", 7),
            ("[package]\n", 6),
            ("[file-types]\nextensions = [\".TXT\"]\n", 7),
            ("[file-types]\nextensions = [\"A\" \"B\"]\n", 7),
            ("description = \"no end\n", 6),
            ("description = \"\"\"multi\"\"\"\n", 6),
            ("description = \"a\" b\n", 6),
            ("icon = \"Not An Icon\"\n", 6),
            ("icon = \"a\"\nicon-file = \"A.ICO\"\n", 7),
            ("a.b = \"x\"\n", 6),
            ("x = {}\n", 6),
            ("[[t]]\n", 6),
            ("description = \"\\q\"\n", 6),
        ];
        for (extra, line) in cases {
            let e = parse(&format!("{base}{extra}")).expect_err(extra);
            assert_eq!(e.line, *line, "{extra:?}: {e}");
        }
        for (key, bad) in [("id", "Org.Example"), ("id", "single"), ("id", "a..b"), ("id", &"a.".repeat(40)),
                           ("version", "1.2.3.4.5"), ("version", "v1"), ("version", ""), ("program", "../X.EXE"),
                           ("program", "C:\\X.EXE"), ("program", "DIR\\"), ("name", " ")] {
            let text = base.replace(&format!("{key} = \"{}\"", match key { "id" => "a.b", "name" => "N", "version" => "1", _ => "P.EXE" }),
                                    &format!("{key} = '{bad}'"));
            assert!(parse(&text).is_err(), "{key} = {bad:?}");
        }
        assert_eq!(parse("id = \"a.b\"\n").unwrap_err().line, 1, "a key outside a table");
        assert_eq!(parse("").unwrap_err().line, 0, "no [package]");
        assert_eq!(parse("[package]\nid = \"a.b\"\n").unwrap_err().line, 0, "required keys");
    }

    /// Size limits hold; garbage gives an error, never a panic.
    #[test]
    fn limits_hold_and_garbage_is_refused() {
        assert!(parse(&"#".repeat(MAX_MANIFEST + 1)).is_err());
        let long = format!("[package]\ndescription = \"{}\"\n", "x".repeat(MAX_STRING + 1));
        assert!(parse_document(&long).is_err());
        let many = format!("[t]\na = [{}]\n", vec!["\"x\""; MAX_ARRAY + 1].join(","));
        assert!(parse_document(&many).is_err());
        for text in ["[", "[a", "a =", "a = [", "a = [\"x\",", "=", "[a]\n=\"x\"", "[a]\nb = \"\\u12\"", "[a]\nb = '\u{1}'",
                     "[a]\nb = \"\\uD800\"", "\u{feff}[a]"] {
            assert!(parse_document(text).is_err() || parse(text).is_err(), "{text:?}");
        }
    }
}
