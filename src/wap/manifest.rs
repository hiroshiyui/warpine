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
//! format = "1"                    # the manifest's format; "1" when absent
//! id = "org.example.notes"        # required: reverse-DNS, lower case
//! name = "Notes"                  # required
//! version = "1.2.0"               # required: 1 to 4 numbers
//! program = "NOTES.EXE"           # required: a file in the package
//! description = "Takes notes"     # optional
//! icon = "accessories-text-editor"   # optional: a Breeze icon (ADR-0164), or a named pack's, "tango:folder" (ADR-0194)
//! icon-file = "NOTES.ICO"         # optional, instead: a file in the package
//!
//! [file-types]                    # optional
//! extensions = ["TXT", "NOTE"]
//! types = ["Plain Text"]          # .TYPE values
//!
//! [permissions]                   # optional; nothing granted when absent
//! read = ["C:\\DOCUMENTS"]        # drives and folders it may read (never C:\WARPINE…)
//! write = ["C:\\DOCUMENTS\\NOTES"]  # … and write
//! network = "none"                # "none", "client" or "server"
//! devices = ["sound"]             # "sound", "serial", "printer"; format "6": "gpu"
//!
//! [bus]                           # format "2": the system message bus (ADR-0166)
//! own = ["org.example.notes.sync"]   # more names it may own, under its ID
//! talk = ["org.example.calendar"]    # the names it may call and hear
//! allow = ["org.example.*"]          # the packages that may call it
//! provides = ["org.example.notes"]   # names the bus may start it for
//!
//! [service-sync]                  # format "3": a service (ADR-0186, decision 5)
//! program = "BIN\\SYNC.EXE"        # required: a file in the package
//! arguments = "--quiet"           # optional
//! start = "session"               # "session" or "demand" (the default)
//! restart = "on-failure"          # "no" (the default), "on-failure", "always"
//! restart-limit = "4"             # starts a minute, "1" to "60"
//! after = ["index"]               # its package's services started first
//! provides = ["org.example.notes.sync"]   # bus names, under its ID
//!
//! [input-engine]                  # format "5": an input method engine (ADR-0215)
//! languages = ["zh-Hant", "ja"]   # optional: BCP 47 tags; none for every one
//! modes = ["U+", "UTF-8"]         # optional: what its mode indicator shows
//! ```
//!
//! An engine reads what is typed, so its package is granted nothing: no
//! `[permissions]`, `[bus]`, `[file-types]` or services beside it.
//!
//! **The format** (ADR-0165 addendum, 2026-12-06): `format` numbers this
//! schema, the ZIP subset and the limits; it is read before anything else
//! in the manifest, so a package of a later format is refused as needing a
//! newer Warpine, not as a broken manifest. A later format may add tables,
//! keys and values, but keeps the TOML subset and `format`'s place, so
//! every Warpine can still read the number. Within a format it knows,
//! Warpine refuses what the format does not name.

use std::collections::{BTreeMap, HashSet};

/// A manifest's file name in a package.
pub const MANIFEST_NAME: &str = "WAP.TOML";
/// A manifest's largest size.
pub const MAX_MANIFEST: usize = 64 * 1024;
/// An ID's longest length (ADR-0165).
pub const MAX_ID: usize = 64;
/// A string value's longest length.
pub const MAX_STRING: usize = 1024;
/// The longest number, in characters.
const MAX_NUMBER: usize = 20;
/// An array's most strings.
pub const MAX_ARRAY: usize = 256;
/// The newest manifest format Warpine reads (ADR-0165 addendum; 2 adds
/// `[bus]`, ADR-0166; 3 adds `[service-NAME]`, ADR-0186 decision 5; 4
/// adds `[permissions]`' `files` and `network = "loopback"`, ADR-0211; 5
/// adds `[input-engine]`, ADR-0215; 6 adds the device `gpu`, ADR-0217).
pub const FORMAT: u32 = 6;
/// The first format with the device `gpu` (ADR-0217).
pub const FORMAT_GPU: u32 = 6;
/// The first format with `files` and the loopback network (ADR-0211).
pub const FORMAT_FILES: u32 = 4;
/// The folders a `files` grant may name (ADR-0211 decision 2): the name
/// in the manifest and the folder of drive C it stands for.
pub const NAMED_FOLDERS: [(&str, &str); 6] = [
    ("desktop", "Desktop"), ("documents", "Documents"), ("downloads", "Downloads"),
    ("music", "Music"), ("pictures", "Pictures"), ("videos", "Videos"),
];
/// The drive the named folders are on.
pub const NAMED_FOLDERS_DRIVE: &str = "C:";
/// Warpine's system folder on drive C, never granted in format 4.
const OS2_FOLDER_NAME: &str = "OS2";
/// The start of a service's table name (format 3): `[service-NAME]`.
pub const SERVICE_TABLE_PREFIX: &str = "service-";
/// A package's most services.
pub const MAX_SERVICES: usize = 8;
/// A package service's name's longest length.
pub const MAX_SERVICE_NAME: usize = 32;
/// The table that makes a package an input method engine (format 5).
pub const ENGINE_TABLE: &str = "input-engine";
/// The most languages and the most modes an engine declares.
pub const MAX_ENGINE_LANGUAGES: usize = 64;
pub const MAX_ENGINE_MODES: usize = 16;
/// The longest name of a mode, in characters (`input::proto::MAX_MODE`).
pub const MAX_ENGINE_MODE: usize = 8;
/// A language tag's longest length (BCP 47, RFC 5646 section 4.4.1).
const MAX_LANGUAGE_TAG: usize = 35;
/// The format of a manifest without `format`: packages built before the
/// key existed (Warpine 0.0.28).
pub const DEFAULT_FORMAT: u32 = 1;
/// The devices a package may ask for.
pub const DEVICES: [&str; 4] = ["sound", "serial", "printer", GPU];
/// The device that is the host's graphics card: Vulkan (from
/// [`FORMAT_GPU`]).
pub const GPU: &str = "gpu";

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
    /// A decimal number as written, without sign or exponent (ADR-0225:
    /// for the settings file; no manifest key takes one).
    Num(String),
    Array(Vec<String>),
}

/// A parsed document: table name → key → (value, line).
pub type Document = BTreeMap<String, BTreeMap<String, (Value, usize)>>;

/// The network access a package asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Network {
    #[default]
    None,
    /// This machine's own addresses only (format 4, ADR-0211).
    Loopback,
    Client,
    Server,
}

/// How a `files` grant lets its place be used (format 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAccess {
    /// `:ro`, and an entry without a suffix: read only.
    Read,
    /// `:rw`: read and write.
    Write,
    /// `:create`: read and write, the folder made when missing.
    Create,
}

/// One entry of format 4's `files`: the OS/2 path it grants (a named
/// folder resolved to its folder of drive C) and how.
///
/// - a named folder with an optional sub-path, parts separated by `/`:
///   `documents`, `documents/Notes`;
/// - an OS/2 folder or a whole drive: `D:\DATA`, `D:`;
/// - then `:ro`, `:rw` or `:create`; none is `:ro` (TODO(unverified):
///   Warpine's own choice, the least a grant can mean).
///
/// Refused: `:create` on a whole drive, and Warpine's own `C:\OS2` and
/// `C:\WARPINE` with what is in them.
pub fn parse_file_grant(entry: &str) -> Result<(String, FileAccess), String> {
    let (place, access) = match entry.rsplit_once(':') {
        Some((place, "ro")) => (place, FileAccess::Read),
        Some((place, "rw")) => (place, FileAccess::Write),
        Some((place, "create")) => (place, FileAccess::Create),
        _ => (entry, FileAccess::Read),
    };
    let b = place.as_bytes();
    let path = if b.len() >= 2 && b[1] == b':' {
        place.to_string()
    } else {
        let (name, sub) = place.split_once('/').map_or((place, None), |(n, s)| (n, Some(s)));
        let Some((_, folder)) = NAMED_FOLDERS.iter().find(|(n, _)| *n == name) else {
            let known: Vec<&str> = NAMED_FOLDERS.iter().map(|(n, _)| *n).collect();
            return Err(format!("not a drive, an OS/2 folder or a named folder ({}): {entry:?}", known.join(", ")));
        };
        match sub {
            None => format!("{NAMED_FOLDERS_DRIVE}\\{folder}"),
            Some(sub) if sub.split('/').any(str::is_empty) => return Err(format!("an empty part in a named folder's sub-path: {entry:?}")),
            Some(sub) if sub.contains('\\') => return Err(format!("a named folder's sub-path is separated by `/`: {entry:?}")),
            Some(sub) => format!("{NAMED_FOLDERS_DRIVE}\\{folder}\\{}", sub.replace('/', "\\")),
        }
    };
    check_os2_path(&path)?;
    if is_whole_drive(&path) && access == FileAccess::Create { return Err(format!("a whole drive is not made: {entry:?}")); }
    check_grantable(&path)?;
    Ok((path, access))
}

/// Format 4's never-grantable places besides `C:\WARPINE`, which
/// [`check_os2_path`] refuses in every format: `C:\OS2` and what is in
/// it, and `C:\CONFIG.SYS`, whose `RUN=` lines the session's services
/// manager starts outside every package (ADR-0211 decision 2; code review
/// of group A).
pub fn check_grantable(path: &str) -> Result<(), String> {
    let b = path.as_bytes();
    let first = path.get(3..).and_then(|rest| rest.split('\\').next()).unwrap_or("");
    if b.first().is_some_and(|d| d.eq_ignore_ascii_case(&b'C')) {
        if first.eq_ignore_ascii_case(OS2_FOLDER_NAME) {
            return Err(format!("C:\\{OS2_FOLDER_NAME} and what is in it are Warpine's own, never granted: {path:?}"));
        }
        if first.eq_ignore_ascii_case(CONFIG_SYS_NAME) {
            return Err(format!("C:\\{CONFIG_SYS_NAME} is Warpine's own, never granted: {path:?}"));
        }
    }
    Ok(())
}

/// The system's configuration file in drive C's root.
pub const CONFIG_SYS_NAME: &str = "CONFIG.SYS";

/// Whether `path` is a whole drive: `D:` or `D:\`.
pub fn is_whole_drive(path: &str) -> bool {
    let b = path.trim_end_matches('\\').as_bytes();
    b.len() == 2 && b[1] == b':'
}

impl Network {
    pub fn name(self) -> &'static str {
        match self {
            Network::None => "none", Network::Loopback => "loopback", Network::Client => "client", Network::Server => "server",
        }
    }
}

/// What a package may reach (ADR-0165, item 4).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Permissions {
    pub read: Vec<String>,
    pub write: Vec<String>,
    /// The folders of `write` to make when missing (format 4's `:create`).
    pub create: Vec<String>,
    pub network: Network,
    pub devices: Vec<String>,
}

/// The grants of `p` that are dangerous by their kind (ADR-0211 decision
/// 5, after Flatpak's): a whole drive to write, and serving the network.
/// Each by the name `wap verify`, the first start and the permission
/// store use for it. (Whole-bus access cannot be written in a manifest.)
pub fn dangerous(p: &Permissions) -> Vec<String> {
    let mut out: Vec<String> = p.write.iter()
        .filter(|w| is_whole_drive(w))
        .map(|w| format!("write {}", w.trim_end_matches('\\').to_ascii_uppercase())).collect();
    out.sort();
    out.dedup();
    if p.network == Network::Server { out.push("network server".into()); }
    out
}

/// A dangerous grant's name in words, for the user.
pub fn dangerous_in_words(name: &str) -> String {
    match name.strip_prefix("write ") {
        Some(drive) => format!("change and delete every file of drive {drive}"),
        None if name == "network server" => "accept connections from the network".to_string(),
        None => name.to_string(),
    }
}

/// A package's icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Icon {
    /// A Breeze icon by name (ADR-0164).
    Library(String),
    /// A file in the package.
    File(String),
}

/// What a package may do on the system message bus (ADR-0166, decision
/// 4; format 2's `[bus]`): names are bus names, `prefix.*` for those
/// below a prefix.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BusGrants {
    /// More names it may own, each under its ID.
    pub own: Vec<String>,
    /// The names it may call and hear signals from.
    pub talk: Vec<String>,
    /// The packages that may call it.
    pub allow: Vec<String>,
    /// The names the bus starts it for (decision 7), each under its ID.
    pub provides: Vec<String>,
}

/// The most names in one of `[bus]`'s lists.
pub const MAX_BUS_NAMES: usize = 64;

/// Whether `name` is a bus name (ADR-0166): dot-separated parts of ASCII
/// letters, digits, `_` and `-`, at least two, none empty or starting with
/// a digit, at most 255 bytes; with `pattern`, also `prefix.*`.
pub fn is_bus_name(name: &str, pattern: bool) -> bool {
    let name = if pattern { name.strip_suffix(".*").unwrap_or(name) } else { name };
    let parts: Vec<&str> = name.split('.').collect();
    name.len() <= 255 && parts.len() >= 2 && parts.iter().all(|p| {
        !p.is_empty() && !p.as_bytes()[0].is_ascii_digit()
            && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    })
}

/// A checked manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// The manifest's format, at most [`FORMAT`].
    pub format: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub program: String,
    pub description: Option<String>,
    pub icon: Option<Icon>,
    pub extensions: Vec<String>,
    pub types: Vec<String>,
    pub permissions: Permissions,
    /// `[bus]` (format 2); nothing when absent.
    pub bus: BusGrants,
    /// `codepage = "utf-8"` (format 2, ADR-0184 step 4): the package's
    /// programs opt in to codepage 1208 (UTF-8) as their process codepage.
    pub utf8: bool,
    /// Its services (format 3's `[service-NAME]` tables, ADR-0186
    /// decision 5), by name.
    pub services: Vec<ServiceDecl>,
    /// Its program is an input method engine (format 5's `[input-engine]`,
    /// ADR-0215), which only the input service's launcher starts.
    pub engine: Option<EngineDecl>,
}

/// An input method engine a package declares (format 5).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EngineDecl {
    /// The languages it writes, as BCP 47 tags; none stands for every one.
    pub languages: Vec<String>,
    /// The names of its modes, as it tells them.
    pub modes: Vec<String>,
}

/// A service a package declares (format 3), checked: what the service
/// manager runs as the package, under its grants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceDecl {
    /// Its name, upper case (letters, digits, `-`, `_`).
    pub name: String,
    /// A program of the package (a path inside it).
    pub program: String,
    pub arguments: String,
    /// `"session"` or `"demand"`.
    pub start: String,
    /// `"no"`, `"on-failure"` or `"always"`.
    pub restart: String,
    /// Starts a minute, 1 to 60.
    pub restart_limit: u32,
    /// The package's services started first, by name (upper case).
    pub after: Vec<String>,
    /// Bus names it answers, under the package's ID.
    pub provides: Vec<String>,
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

/// `s` as a number of the subset: digits without a needless leading zero,
/// and a fraction if it has a point.
pub fn number(s: &str) -> Option<String> {
    let (whole, fraction) = match s.split_once('.') { Some((w, f)) => (w, Some(f)), None => (s, None) };
    let digits = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
    (s.len() <= MAX_NUMBER && digits(whole) && fraction.is_none_or(digits) && (whole == "0" || !whole.starts_with('0')))
        .then(|| s.to_string())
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

    /// A string, a boolean or a number.
    fn scalar(&mut self) -> Result<Value, ManifestError> {
        if let Some(rest) = self.text.strip_prefix("true") { self.text = rest; return Ok(Value::Bool(true)); }
        if let Some(rest) = self.text.strip_prefix("false") { self.text = rest; return Ok(Value::Bool(false)); }
        if self.text.starts_with(|c: char| c.is_ascii_digit()) {
            let end = self.text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(self.text.len());
            let (digits, rest) = self.text.split_at(end);
            let Some(n) = number(digits) else { return err(self.line, format!("not a number: {digits}")) };
            self.text = rest;
            return Ok(Value::Num(n));
        }
        Ok(Value::Str(self.string()?))
    }

    /// A basic or literal string.
    fn string(&mut self) -> Result<String, ManifestError> {
        let n = self.line;
        let mut chars = self.text.char_indices();
        let quote = match chars.next() {
            Some((_, q @ ('"' | '\''))) => q,
            _ => return err(n, format!("expected a string, a number, true or false, not {:?}", self.text)),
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

/// A format's whitelist: its tables and each table's keys.
type Schema = &'static [(&'static str, &'static [&'static str])];

/// Format 1's tables and their keys.
const FORMAT_1: Schema = &[
    ("package", &["format", "id", "name", "version", "program", "description", "icon", "icon-file"]),
    ("file-types", &["extensions", "types"]),
    ("permissions", &["read", "write", "network", "devices"]),
];

/// Format 2's: format 1's, `[bus]` (ADR-0166) and `codepage` (ADR-0184).
const FORMAT_2: Schema = &[
    ("package", &["format", "id", "name", "version", "program", "description", "icon", "icon-file", "codepage"]),
    ("file-types", &["extensions", "types"]),
    ("permissions", &["read", "write", "network", "devices"]),
    ("bus", &["own", "talk", "allow", "provides"]),
];

/// Format 3's: format 2's and the services' tables, `service-*` standing
/// for every `[service-NAME]` (ADR-0186 decision 5).
const FORMAT_3: Schema = &[
    ("package", &["format", "id", "name", "version", "program", "description", "icon", "icon-file", "codepage"]),
    ("file-types", &["extensions", "types"]),
    ("permissions", &["read", "write", "network", "devices"]),
    ("bus", &["own", "talk", "allow", "provides"]),
    ("service-*", &["program", "arguments", "start", "restart", "restart-limit", "after", "provides"]),
];

/// Format 4's: format 3's, with `files` in `[permissions]` (ADR-0211).
const FORMAT_4: Schema = &[
    ("package", &["format", "id", "name", "version", "program", "description", "icon", "icon-file", "codepage"]),
    ("file-types", &["extensions", "types"]),
    ("permissions", &["files", "read", "write", "network", "devices"]),
    ("bus", &["own", "talk", "allow", "provides"]),
    ("service-*", &["program", "arguments", "start", "restart", "restart-limit", "after", "provides"]),
];

/// Format 5's: format 4's and `[input-engine]` (ADR-0215 stage 3).
const FORMAT_5: Schema = &[
    ("package", &["format", "id", "name", "version", "program", "description", "icon", "icon-file", "codepage"]),
    ("file-types", &["extensions", "types"]),
    ("permissions", &["files", "read", "write", "network", "devices"]),
    ("bus", &["own", "talk", "allow", "provides"]),
    ("service-*", &["program", "arguments", "start", "restart", "restart-limit", "after", "provides"]),
    ("input-engine", &["languages", "modes"]),
];

/// Format 6's: format 5's; it adds the device `gpu` (ADR-0217).
const FORMAT_6: Schema = &[
    ("package", &["format", "id", "name", "version", "program", "description", "icon", "icon-file", "codepage"]),
    ("file-types", &["extensions", "types"]),
    ("permissions", &["files", "read", "write", "network", "devices"]),
    ("bus", &["own", "talk", "allow", "provides"]),
    ("service-*", &["program", "arguments", "start", "restart", "restart-limit", "after", "provides"]),
    ("input-engine", &["languages", "modes"]),
];

/// Each format's whitelist, format 1 first (ADR-0165 addendum): a
/// manifest may use only what its own format names, so a key a later
/// format brings is refused in a manifest that claims an earlier one.
/// A new format adds its own entry here, listing every table and key it
/// allows, never sharing one by reference with a later format.
const SCHEMAS: [Schema; FORMAT as usize] = [FORMAT_1, FORMAT_2, FORMAT_3, FORMAT_4, FORMAT_5, FORMAT_6];

/// Whether schema table `pattern` names `table` (`service-*`: a service's
/// table with a name after the prefix).
fn table_matches(pattern: &str, table: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => table.len() > prefix.len() && table.starts_with(prefix),
        None => pattern == table,
    }
}

/// The whitelist of `format` (1 to [`FORMAT`]).
fn schema(format: u32) -> Schema {
    SCHEMAS[usize::try_from(format - 1).expect("a format checked by parse_format")]
}

/// A document's `[permissions]` table, as format `format` reads it.
fn parse_permissions(doc: &Document, format: u32) -> Result<Permissions, ManifestError> {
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
    let mut permissions = Permissions::default();
    for (key, list) in [("read", &mut permissions.read), ("write", &mut permissions.write)] {
        let (paths, line) = array("permissions", key)?;
        for p in &paths {
            check_os2_path(p).or_else(|m| err(line, format!("{key}: {m}")))?;
            if format >= FORMAT_FILES { check_grantable(p).or_else(|m| err(line, format!("{key}: {m}")))?; }
        }
        *list = paths;
    }
    // Format 4's `files`, each entry joining the lists above.
    let (files, line) = array("permissions", "files")?;
    for entry in &files {
        let (path, access) = parse_file_grant(entry).or_else(|m| err(line, format!("files: {m}")))?;
        match access {
            FileAccess::Read => permissions.read.push(path),
            FileAccess::Write => permissions.write.push(path),
            FileAccess::Create => { permissions.create.push(path.clone()); permissions.write.push(path); }
        }
    }
    if permissions.read.len() + permissions.write.len() > MAX_ARRAY {
        return err(line, format!("more than {MAX_ARRAY} file grants"));
    }
    if let Some((network, line)) = string("permissions", "network")? {
        permissions.network = match network.as_str() {
            "none" => Network::None, "client" => Network::Client, "server" => Network::Server,
            "loopback" if format >= FORMAT_FILES => Network::Loopback,
            other if format >= FORMAT_FILES =>
                return err(line, format!("network must be \"none\", \"loopback\", \"client\" or \"server\", not {other:?}")),
            other => return err(line, format!("network must be \"none\", \"client\" or \"server\", not {other:?}")),
        };
    }
    let (devices, line) = array("permissions", "devices")?;
    let mut seen = HashSet::new();
    for d in &devices {
        let known: Vec<&str> = DEVICES.iter().copied().filter(|&d| d != GPU || format >= FORMAT_GPU).collect();
        if !known.contains(&d.as_str()) { return err(line, format!("unknown device {d:?} in format {format} (known: {})", known.join(", "))); }
        if !seen.insert(d) { return err(line, format!("device {d:?} given twice")); }
    }
    permissions.devices = devices;
    Ok(permissions)
}

/// The name a program's permissions file adds to its own, in place of its
/// extension (`PROG.EXE`: `PROG.PERMISSIONS`; ADR-0211 decision 6).
pub const PROGRAM_PERMISSIONS_EXTENSION: &str = "PERMISSIONS";

/// What a `NAME.PERMISSIONS` file gives a program outside packages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramPermissions {
    pub permissions: Permissions,
    /// `execute-protection = false`: the program runs code from its data
    /// (a 32-bit program without no-execute memory, ADR-0131).
    pub execute_protection: bool,
}

/// The keys of a permissions file's `[permissions]` table: format 4's,
/// and `execute-protection`.
const PROGRAM_PERMISSION_KEYS: [&str; 6] = ["files", "read", "write", "network", "devices", "execute-protection"];

/// Read a program's permissions file: a `[permissions]` table alone, in
/// the manifest's newest format, with `execute-protection` beside its
/// keys. A `[bus]` table is refused: a program without a package has no
/// name on the bus, so it gets no bus at all.
pub fn parse_program_permissions(text: &str) -> Result<ProgramPermissions, ManifestError> {
    if text.len() > MAX_MANIFEST { return err(0, format!("larger than {MAX_MANIFEST} bytes")); }
    let mut doc = parse_document(text)?;
    for (table, keys) in &doc {
        let line = keys.values().map(|(_, l)| *l).min().unwrap_or(0);
        match table.as_str() {
            "permissions" => {}
            "bus" => return err(line, "a program outside packages gets no bus: [bus] is a package manifest's table"),
            _ => return err(line, format!("unknown table [{table}] in a permissions file")),
        }
        for (key, (_, line)) in keys {
            if !PROGRAM_PERMISSION_KEYS.contains(&key.as_str()) { return err(*line, format!("unknown key {key:?} in [{table}]")); }
        }
    }
    let execute_protection = match doc.get_mut("permissions").and_then(|t| t.remove("execute-protection")) {
        None => true,
        Some((Value::Bool(b), _)) => b,
        Some((_, line)) => return err(line, "execute-protection must be true or false"),
    };
    Ok(ProgramPermissions { permissions: parse_permissions(&doc, FORMAT)?, execute_protection })
}

/// Parse and check a manifest.
pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let doc = parse_document(text)?;
    let format = match doc.get("package").and_then(|t| t.get("format")) {
        None => DEFAULT_FORMAT,
        Some((Value::Str(s), line)) => parse_format(s).or_else(|m| err(*line, m))?,
        Some((_, line)) => return err(*line, "format must be a string, such as \"1\""),
    };
    for (table, keys) in &doc {
        let Some((_, known)) = schema(format).iter().find(|(t, _)| table_matches(t, table)) else {
            let line = keys.values().map(|(_, l)| *l).min().unwrap_or(0);
            return err(line, format!("unknown table [{table}] in format {format}"));
        };
        for (key, (_, line)) in keys {
            if !known.contains(&key.as_str()) { return err(*line, format!("unknown key {key:?} in [{table}] in format {format}")); }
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
            if !is_icon_name(&name) { return err(line, format!("not an icon library name: {name:?}")); }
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
    let permissions = parse_permissions(&doc, format)?;
    let mut bus = BusGrants::default();
    let under = |n: &str| { let n = n.strip_suffix(".*").unwrap_or(n); n == id || n.starts_with(&format!("{id}.")) };
    for (key, list, pattern, own_only) in [("own", &mut bus.own, true, true), ("talk", &mut bus.talk, true, false),
                                          ("allow", &mut bus.allow, true, false), ("provides", &mut bus.provides, false, true)] {
        let (names, line) = array("bus", key)?;
        if names.len() > MAX_BUS_NAMES { return err(line, format!("{key}: more than {MAX_BUS_NAMES} names")); }
        for n in &names {
            if !is_bus_name(n, pattern) { return err(line, format!("{key}: not a bus name: {n:?}")); }
            if own_only && !under(n) { return err(line, format!("{key}: {n:?} is not under the package's ID {id}")); }
        }
        *list = names;
    }
    let utf8 = match string("package", "codepage")? {
        None => false,
        Some((cp, _)) if cp == "utf-8" => true,
        Some((cp, line)) => return err(line, format!("codepage must be \"utf-8\" (the only one a package chooses), not {cp:?}")),
    };
    let services = parse_services(&doc, &id)?;
    let engine = parse_engine(&doc)?;
    if engine.is_some() && let Some(what) = [("[permissions]", doc.contains_key("permissions")), ("[bus]", doc.contains_key("bus")),
        ("[file-types]", doc.contains_key("file-types")), ("a service", !services.is_empty())].iter().find(|(_, has)| *has) {
        return err(0, format!("an input method engine sees what is typed, so its package may not have {}", what.0));
    }
    Ok(Manifest { format, id, name, version, program, description, icon, extensions, types, permissions, bus, utf8, services, engine })
}

/// The `[input-engine]` table of `doc` (format 5; the schema let it in only
/// there).
fn parse_engine(doc: &Document) -> Result<Option<EngineDecl>, ManifestError> {
    let Some(keys) = doc.get(ENGINE_TABLE) else { return Ok(None) };
    let list = |key: &str, most: usize, ok: &dyn Fn(&str) -> bool, what: &str| -> Result<Vec<String>, ManifestError> {
        let (all, line) = match keys.get(key) {
            None => return Ok(Vec::new()),
            Some((Value::Array(a), line)) if a.len() <= most => (a.clone(), *line),
            Some((_, line)) => return err(*line, format!("[{ENGINE_TABLE}] {key} must be an array of at most {most} strings")),
        };
        for (i, s) in all.iter().enumerate() {
            if !ok(s) { return err(line, format!("[{ENGINE_TABLE}] {key}: not {what}: {s:?}")); }
            if all[..i].contains(s) { return err(line, format!("[{ENGINE_TABLE}] {key}: {s:?} given twice")); }
        }
        Ok(all)
    };
    Ok(Some(EngineDecl {
        languages: list("languages", MAX_ENGINE_LANGUAGES, &is_language_tag, "a language tag such as zh-Hant")?,
        modes: list("modes", MAX_ENGINE_MODES, &|m| !m.trim().is_empty() && m.chars().count() <= MAX_ENGINE_MODE && !m.chars().any(char::is_control),
            "a mode's name of at most 8 visible characters")?,
    }))
}

/// A language tag's form (BCP 47): parts of one to eight letters or digits
/// between hyphens, the first a language's two to eight letters. Whether
/// the language is registered is not looked up.
fn is_language_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    tag.len() <= MAX_LANGUAGE_TAG
        && parts.next().is_some_and(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic()))
        && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The `[service-NAME]` tables of `doc` (format 3; the schema let them in
/// only there), checked as `.SVC` files' `[service]` (ADR-0186) but that
/// `program` is a file of the package, `after` names its own services and
/// `provides` names under its ID.
fn parse_services(doc: &Document, id: &str) -> Result<Vec<ServiceDecl>, ManifestError> {
    let mut services = Vec::new();
    for (table, keys) in doc {
        let Some(name) = table.strip_prefix(SERVICE_TABLE_PREFIX) else { continue };
        let first = keys.values().map(|(_, l)| *l).min().unwrap_or(0);
        if services.len() >= MAX_SERVICES { return err(first, format!("more than {MAX_SERVICES} services")); }
        if name.len() > MAX_SERVICE_NAME || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return err(first, format!("[{table}]: a service's name is at most {MAX_SERVICE_NAME} letters, digits, - or _"));
        }
        let string = |key: &str| -> Result<Option<(String, usize)>, ManifestError> {
            match keys.get(key) {
                None => Ok(None),
                Some((Value::Str(s), line)) => Ok(Some((s.clone(), *line))),
                Some((_, line)) => err(*line, format!("[{table}] {key} must be a string")),
            }
        };
        let array = |key: &str| -> Result<(Vec<String>, usize), ManifestError> {
            match keys.get(key) {
                None => Ok((Vec::new(), first)),
                Some((Value::Array(a), line)) if a.len() <= MAX_SERVICES * 4 => Ok((a.clone(), *line)),
                Some((_, line)) => err(*line, format!("[{table}] {key} must be a short array of strings")),
            }
        };
        let Some((program, line)) = string("program")? else { return err(first, format!("[{table}] needs program")) };
        check_package_path(&program).or_else(|m| err(line, format!("[{table}] program: {m}")))?;
        let arguments = match string("arguments")? {
            Some((a, line)) if a.chars().any(char::is_control) => return err(line, format!("[{table}] arguments: visible characters only")),
            Some((a, _)) => a,
            None => String::new(),
        };
        let pick = |key: &str, allowed: &[&str], default: &str| -> Result<String, ManifestError> {
            match string(key)? {
                None => Ok(default.to_string()),
                Some((v, _)) if allowed.contains(&v.as_str()) => Ok(v),
                Some((v, line)) => err(line, format!("[{table}] {key} must be one of {}, not {v:?}", allowed.join(", "))),
            }
        };
        let start = pick("start", &["session", "demand"], "demand")?;
        let restart = pick("restart", &["no", "on-failure", "always"], "no")?;
        let restart_limit = match string("restart-limit")? {
            None => 4,
            Some((s, line)) => match s.parse::<u32>() {
                Ok(n) if (1..=60).contains(&n) => n,
                _ => return err(line, format!("[{table}] restart-limit must be \"1\" to \"60\", not {s:?}")),
            },
        };
        let (after, line) = array("after")?;
        let name = name.to_ascii_uppercase();
        // Names are upper-cased (`<ID>:<NAME>`), so `[service-sync]` and
        // `[service-SYNC]` would be two services of one name (code review
        // 2026-12-12): the second is refused.
        if services.iter().any(|s: &ServiceDecl| s.name == name) {
            return err(first, format!("[{table}]: the service {name} is declared twice (names ignore case)"));
        }
        let after: Vec<String> = after.into_iter().map(|a| a.to_ascii_uppercase()).collect();
        for a in &after {
            let own = doc.keys().any(|t| t.strip_prefix(SERVICE_TABLE_PREFIX).is_some_and(|n| n.eq_ignore_ascii_case(a)));
            if !own || *a == name { return err(line, format!("[{table}] after: not another of the package's services: {a:?}")); }
        }
        let (provides, line) = array("provides")?;
        for p in &provides {
            if !is_bus_name(p, false) || !(p == id || p.starts_with(&format!("{id}."))) {
                return err(line, format!("[{table}] provides: {p:?} is not a bus name under the package's ID {id}"));
            }
        }
        services.push(ServiceDecl { name, program, arguments, start, restart, restart_limit, after, provides });
    }
    Ok(services)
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

/// A `format` value: a decimal number from 1 to [`FORMAT`]; a higher one
/// needs a newer Warpine.
fn parse_format(s: &str) -> Result<u32, String> {
    let number = (!s.is_empty() && s.len() <= 9 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse::<u32>().ok()).flatten()
        .ok_or_else(|| format!("format must be a number such as \"1\", not {s:?}"))?;
    if number > FORMAT {
        return Err(format!("the package's format {number} needs a newer Warpine (this one reads formats up to {FORMAT})"));
    }
    Ok(number)
}

/// The most numbers a version has.
const MAX_VERSION_NUMBERS: usize = 4;

/// A version: one to four numbers separated by dots.
fn check_version(v: &str) -> Result<(), String> {
    let parts: Vec<&str> = v.split('.').collect();
    if (1..=MAX_VERSION_NUMBERS).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit())) {
        Ok(())
    } else {
        Err(format!("not a version (one to four numbers, such as 1.2.0): {v:?}"))
    }
}

/// Versions `a` and `b`, each as [`check_version`] takes it, compared
/// number by number; one that is missing is 0 (ADR-0232).
#[allow(dead_code)]
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let numbers = |v: &str| {
        let mut n = [0u32; MAX_VERSION_NUMBERS];
        for (n, part) in n.iter_mut().zip(v.split('.')) { *n = part.parse().unwrap_or(0); }
        n
    };
    numbers(a).cmp(&numbers(b))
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
    // A dot or space at a part's end is none of its name on OS/2: with one,
    // `C:\WARPINE.` would pass the comparisons below and name that folder.
    if rest.split('\\').any(|part| part.is_empty() || part.ends_with(['.', ' '])
        || part.chars().any(|c| c.is_control() || "/:*?\"<>|".contains(c))) {
        return bad();
    }
    if b[0].eq_ignore_ascii_case(&b'C') && rest.split('\\').next().is_some_and(|first| first.eq_ignore_ascii_case(WARPINE_FOLDER_NAME)) {
        return Err(format!("C:\\{WARPINE_FOLDER_NAME} and the folders in it are Warpine's own, never granted: {p:?}"));
    }
    Ok(())
}

/// Warpine's own folder on drive C (`C:\WARPINE`: the Workplace Shell,
/// the tools, the packages and their data). A grant inside it is refused
/// (code review 2026-12-08: a write grant of `C:\WARPINE\SHELL` gave the
/// package write access to programs that unconfined processes run). A
/// package's own data folder there is given to it without a grant.
const WARPINE_FOLDER_NAME: &str = "WARPINE";

/// The named icon packs' prefixes (ADR-0194; `icon_library`'s).
const ICON_PACK_PREFIXES: [&str; 2] = ["tango:", "oxygen:"];

/// An icon library name's characters (ADR-0164), after a named pack's
/// prefix if it has one (ADR-0194).
fn is_icon_name(name: &str) -> bool {
    let bare = ICON_PACK_PREFIXES.iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name);
    !bare.is_empty() && name.len() <= 255
        && bare.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_' || b == b'.' || b == b'+')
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
format = \"1\"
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

# [bus]                                  # needs format = \"2\" (ADR-0166)
# talk = [\"org.warpine.Shell\"]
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

    #[test]
    fn versions_are_compared_by_their_numbers() {
        use std::cmp::Ordering::{Equal, Greater, Less};
        for (a, b, want) in [("1.2", "1.2.0", Equal), ("1.2", "1.10", Less), ("2", "1.9.9.9", Greater), ("1.0.0.1", "1", Greater),
                             ("01.2", "1.02", Equal), ("999999999", "1000000", Greater)] {
            assert!(check_version(a).is_ok() && check_version(b).is_ok());
            assert_eq!((compare_versions(a, b), compare_versions(b, a)), (want, want.reverse()), "{a} {b}");
        }
    }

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
        // A named pack's icon (ADR-0194).
        for named in ["tango:folder", "oxygen:user-trash"] {
            let m = parse(&FULL.replace("\"accessories-text-editor\"", &format!("\"{named}\""))).expect(named);
            assert_eq!(m.icon, Some(Icon::Library(named.into())));
        }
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
        // The oldest format that holds it, so an older Warpine runs it too.
        assert_eq!(m.format, 1);
        assert!(template("a.b", "N", "P.EXE").contains("format = \"1\""), "written out");
    }

    /// Format 2's `[bus]` (ADR-0166): read in format 2 only; names under
    /// the ID for `own` and `provides`, well-formed names and patterns.
    #[test]
    fn bus_grants_read_in_format_2() {
        let base = |format: &str, bus: &str| format!(
            "[package]\nformat = \"{format}\"\nid = \"org.example.app\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n[bus]\n{bus}");
        let m = parse(&base("2", "own = [\"org.example.app.sync\", \"org.example.app.x.*\"]\ntalk = [\"org.warpine.Shell\", \"org.other.*\"]\nallow = [\"org.example.*\"]\nprovides = [\"org.example.app\"]\n")).unwrap();
        assert_eq!(m.bus.talk, ["org.warpine.Shell", "org.other.*"]);
        assert_eq!(m.bus.provides, ["org.example.app"]);
        assert!(parse(&base("1", "talk = [\"a.b\"]\n")).unwrap_err().message.contains("unknown table [bus] in format 1"));
        for (bus, why) in [("own = [\"org.other.x\"]\n", "not under"), ("provides = [\"org.example.app.*\"]\n", "not a bus name"),
                           ("talk = [\"nodots\"]\n", "not a bus name"), ("allow = [\"a..b\"]\n", "not a bus name"),
                           ("talk = [\"org.1x\"]\n", "not a bus name"), ("own = [\"org.example.application\"]\n", "not under")] {
            let e = parse(&base("2", bus)).unwrap_err();
            assert!(e.message.contains(why), "{bus}: {}", e.message);
        }
        assert_eq!(parse(&base("2", "")).unwrap().bus, BusGrants::default());
    }

    /// Format 3's services (ADR-0186 decision 5): `[service-NAME]` tables
    /// with a `.SVC` file's keys, the program a file of the package, `after`
    /// its own services, `provides` under its ID; refused in format 2.
    #[test]
    fn format_3_declares_services() {
        let base = |format: &str, rest: &str| format!(
            "[package]\nformat = \"{format}\"\nid = \"org.example.app\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n{rest}");
        let m = parse(&base("3", "[service-sync]\nprogram = 'BIN\\SYNC.EXE'\nstart = \"session\"\nrestart = \"on-failure\"\n\
            restart-limit = \"2\"\nafter = [\"index\"]\nprovides = [\"org.example.app.sync\"]\n[service-index]\nprogram = \"IDX.EXE\"\n")).unwrap();
        assert_eq!(m.services.len(), 2);
        let sync = m.services.iter().find(|s| s.name == "SYNC").unwrap();
        assert_eq!((sync.program.as_str(), sync.start.as_str(), sync.restart.as_str(), sync.restart_limit), ("BIN\\SYNC.EXE", "session", "on-failure", 2));
        assert_eq!((sync.after.clone(), sync.provides.clone()), (vec!["INDEX".to_string()], vec!["org.example.app.sync".to_string()]));
        let index = m.services.iter().find(|s| s.name == "INDEX").unwrap();
        assert_eq!((index.start.as_str(), index.restart.as_str(), index.restart_limit), ("demand", "no", 4), "the defaults");
        assert!(parse(&base("2", "[service-x]\nprogram = \"X.EXE\"\n")).unwrap_err().message.contains("unknown table [service-x] in format 2"));
        for (rest, why) in [
            ("[service-x]\nstart = \"session\"\n", "needs program"),
            ("[service-x]\nprogram = 'C:\\X.EXE'\n", "program"),
            ("[service-x]\nprogram = \"X.EXE\"\nafter = [\"other\"]\n", "not another of the package's services"),
            ("[service-x]\nprogram = \"X.EXE\"\nafter = [\"x\"]\n", "not another of the package's services"),
            ("[service-x]\nprogram = \"X.EXE\"\nprovides = [\"org.other.x\"]\n", "under the package's ID"),
            ("[service-x]\nprogram = \"X.EXE\"\nstart = \"boot\"\n", "start must be"),
            ("[service-x]\nprogram = \"X.EXE\"\nrestart-limit = \"0\"\n", "restart-limit"),
            ("[service-x]\nprogram = \"X.EXE\"\nuser = \"root\"\n", "unknown key"),
            ("[service-]\nprogram = \"X.EXE\"\n", "unknown table"),
            ("[service-sync]\nprogram = \"X.EXE\"\n[service-SYNC]\nprogram = \"Y.EXE\"\n", "declared twice"),
        ] {
            let e = parse(&base("3", rest)).unwrap_err();
            assert!(e.message.contains(why), "{rest}: {}", e.message);
        }
        let nine: String = (0..9).map(|i| format!("[service-s{i}]\nprogram = \"X.EXE\"\n")).collect();
        assert!(parse(&base("3", &nine)).unwrap_err().message.contains("more than 8 services"));
    }

    /// Format 4's file grants (ADR-0211 decision 2): named folders with
    /// sub-paths, OS/2 folders and drives, each with its access; the older
    /// lists still read; Warpine's own folders are never granted.
    /// Dangerous grants by their kind (decision 5): a drive to write, the
    /// network served; a folder, a drive to read or a client are not.
    /// A program's permissions file (decision 6): the `[permissions]`
    /// table of a manifest and `execute-protection`, nothing else.
    #[test]
    fn a_programs_permissions_file_is_its_permissions_table_alone() {
        let p = parse_program_permissions("[permissions]\nfiles = [\"documents:rw\", \"D:\\\\DATA\"]\nnetwork = \"loopback\"\n\
                                           devices = [\"sound\"]\nexecute-protection = false\n").unwrap();
        assert_eq!((p.permissions.write.as_slice(), p.permissions.read.as_slice()), (&["C:\\Documents".to_string()][..], &["D:\\DATA".to_string()][..]));
        assert_eq!((p.permissions.network, p.execute_protection), (Network::Loopback, false));
        let none = parse_program_permissions("").unwrap();
        assert!(none.execute_protection && none.permissions == Permissions::default(), "an empty file grants nothing");
        for (text, what) in [("[bus]\ntalk = [\"a.b\"]\n", "gets no bus"), ("[package]\nid = \"a.b\"\n", "unknown table"),
                             ("[permissions]\nprogram = \"X\"\n", "unknown key"),
                             ("[permissions]\nexecute-protection = \"no\"\n", "true or false"),
                             ("[permissions]\nfiles = [\"C:\\\\OS2:rw\"]\n", "files"),
                             ("[permissions]\nnetwork = \"all\"\n", "network must be")] {
            let e = parse_program_permissions(text).expect_err(text);
            assert!(e.message.contains(what), "{text:?}: {}", e.message);
        }
    }

    #[test]
    fn dangerous_grants_are_named() {
        let p = Permissions { read: vec!["E:".into()], write: vec!["d:".into(), "C:\\Documents".into(), "D:".into()],
                              network: Network::Server, ..Permissions::default() };
        assert_eq!(dangerous(&p), ["write D:", "network server"]);
        // A drive spelled with its root is the drive (code review of
        // group A: `D:\` was granted whole and not named).
        let rooted = Permissions { write: vec!["e:\\".into(), "E:".into(), "C:\\Documents\\".into()], ..Permissions::default() };
        assert_eq!(dangerous(&rooted), ["write E:"]);
        assert!(is_whole_drive("D:") && is_whole_drive("D:\\") && !is_whole_drive("D:\\A") && !is_whole_drive("documents"));
        assert_eq!(parse_file_grant("D:\\:create").map_err(|e| e.contains("a whole drive is not made")), Err(true));
        // Nor is CONFIG.SYS granted, by any spelling or route.
        for entry in ["C:\\CONFIG.SYS:rw", "c:\\config.sys", "C:\\CONFIG.SYS:ro"] {
            assert!(parse_file_grant(entry).is_err_and(|e| e.contains("never granted")), "{entry}");
        }
        for path in ["C:\\CONFIG.SYS.", "C:\\CONFIG.SYS ", "C:\\OS2.\\X", "C:\\WARPINE. .\\DATA", "D:\\A.", "D:\\..", "D:\\."] {
            assert!(check_os2_path(path).is_err(), "{path:?}");
        }
        assert!(check_os2_path("D:\\.A\\B C\\D.E").is_ok());
        assert!(parse_file_grant("D:\\CONFIG.SYS:rw").is_ok(), "another drive's file of that name is a file");
        assert!(dangerous(&Permissions { network: Network::Client, read: vec!["D:".into()], ..Permissions::default() }).is_empty());
        assert!(dangerous_in_words("write D:").contains("drive D:") && dangerous_in_words("network server").contains("accept"));
    }

    /// An engine sees what is typed (ADR-0215): it declares itself in
    /// format 5, and nothing that could take the text further.
    #[test]
    fn format_5_declares_an_input_method_engine_that_is_granted_nothing() {
        let base = |format: &str, rest: &str| format!(
            "[package]\nformat = \"{format}\"\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n{rest}");
        let engine = |rest: &str| parse(&base("5", &format!("[input-engine]\n{rest}"))).map(|m| m.engine.unwrap());
        assert_eq!(engine("languages = [\"zh-Hant\", \"ja\"]\nmodes = [\"U+\", \"あ\"]\n").unwrap(),
            EngineDecl { languages: vec!["zh-Hant".into(), "ja".into()], modes: vec!["U+".into(), "あ".into()] });
        assert_eq!(engine("").unwrap(), EngineDecl::default());
        assert_eq!(parse(&base("5", "")).unwrap().engine, None);
        assert!(parse(&base("4", "[input-engine]\n")).is_err(), "not in an older format");
        for (rest, why) in [("languages = \"ja\"\n", "an array"), ("languages = [\"j\"]\n", "language tag"), ("languages = [\"ja\", \"ja\"]\n", "twice"),
                            ("languages = [\"zh_TW\"]\n", "language tag"), ("languages = [\"zh-\"]\n", "language tag"),
                            ("modes = [\"ninechars\"]\n", "mode's name"), ("modes = [\" \"]\n", "mode's name"),
                            ("[permissions]\nfiles = [\"documents\"]\n", "may not have [permissions]"), ("[permissions]\nnetwork = \"client\"\n", "[permissions]"),
                            ("[permissions]\ndevices = [\"sound\"]\n", "[permissions]"), ("[permissions]\n", "[permissions]"),
                            ("[bus]\ntalk = [\"org.warpine.Shell\"]\n", "[bus]"), ("[file-types]\nextensions = [\"TXT\"]\n", "[file-types]")] {
            let e = engine(rest).expect_err(rest);
            assert!(e.message.contains(why), "{rest:?}: {}", e.message);
        }
    }

    #[test]
    fn format_4_grants_files_by_name_and_access() {
        let base = |format: &str, rest: &str| format!(
            "[package]\nformat = \"{format}\"\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n[permissions]\n{rest}");
        let m = parse(&base("4", "files = [\"documents\", \"pictures/Shots:rw\", \"downloads/New/Sub:create\", 'D:\\DATA:ro', \"E::rw\", \"F:\"]\n\
                                  read = ['G:\\OLD']\nnetwork = \"loopback\"\n")).unwrap();
        assert_eq!(m.permissions.read, ["G:\\OLD", "C:\\Documents", "D:\\DATA", "F:"]);
        assert_eq!(m.permissions.write, ["C:\\Pictures\\Shots", "C:\\Downloads\\New\\Sub", "E:"]);
        assert_eq!(m.permissions.create, ["C:\\Downloads\\New\\Sub"]);
        assert_eq!(m.permissions.network, Network::Loopback);
        assert_eq!(parse_file_grant("desktop"), Ok(("C:\\Desktop".to_string(), FileAccess::Read)));
        for (bad, why) in [("\"homework\"", "named folder"), ("\"documents\\\\Notes\"", "named folder"), ("\"documents/A\\\\B\"", "separated by `/`"),
                           ("\"documents/../OS2\"", "not a drive or folder"), ("\"D::create\"", "a whole drive is not made"),
                           ("'C:\\OS2:ro'", "never granted"), ("'c:\\os2\\DLL'", "never granted"),
                           ("'C:\\WARPINE\\DATA\\x.y:rw'", "never granted"), ("\"documents:rwx\"", "named folder"),
                           ("\"\"", "named folder"), ("\"documents/\"", "an empty part"), ("\"documents//A\"", "an empty part")] {
            let e = parse(&base("4", &format!("files = [{bad}]\n"))).unwrap_err();
            assert!(e.message.starts_with("files: ") && e.message.contains(why), "{bad}: {}", e.message);
        }
        // The older keys keep their meaning, C:\OS2 refused there too in
        // format 4; format 3 knows neither `files` nor `loopback`.
        assert!(parse(&base("4", "write = ['C:\\OS2']\n")).unwrap_err().message.contains("never granted"));
        assert!(parse(&base("3", "write = ['C:\\OS2']\n")).is_ok(), "as before: the VFS keeps it from the guest");
        assert_eq!(parse(&base("3", "files = [\"documents\"]\n")).unwrap_err().message, "unknown key \"files\" in [permissions] in format 3");
        assert!(parse(&base("3", "network = \"loopback\"\n")).unwrap_err().message.contains("\"none\", \"client\" or \"server\""));
        assert!(parse(&base("4", "network = \"lan\"\n")).unwrap_err().message.contains("\"loopback\""));
    }

    /// The format (ADR-0165 addendum): absent means 1; a later one is
    /// refused as needing a newer Warpine, before its unknown keys and
    /// tables are; a malformed one with its line.
    #[test]
    fn the_format_is_read_first() {
        let base = "[package]\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n";
        assert_eq!(parse(base).unwrap().format, DEFAULT_FORMAT, "absent");
        assert_eq!(parse(&format!("{base}format = \"1\"\n")).unwrap().format, 1);
        let later = parse(&format!("{base}format = \"{}\"\nsize = \"big\"\n[later]\nkey = true\n", FORMAT + 1)).unwrap_err();
        assert_eq!(later.line, 6);
        assert!(later.message.contains("needs a newer Warpine"), "{}", later.message);
        for bad in ["\"0\"", "\"01\"", "\"1.0\"", "\"\"", "\"x\"", "\"9999999999\""] {
            let e = parse(&format!("{base}format = {bad}\n")).unwrap_err();
            assert_eq!(e.line, 6, "{bad}");
            assert!(e.message.contains("format must be a number"), "{bad}: {}", e.message);
        }
        assert!(parse(&format!("{base}format = true\n")).unwrap_err().message.contains("must be a string"));
        // Format 1's whitelist: every key it names reads, nothing else.
        let unknown = parse(&format!("{base}format = \"1\"\nsize = \"big\"\n")).unwrap_err();
        assert_eq!((unknown.line, unknown.message.as_str()), (7, "unknown key \"size\" in [package] in format 1"));
        let unknown = parse(&format!("{base}[later]\nkey = true\n")).unwrap_err();
        assert_eq!((unknown.line, unknown.message.as_str()), (7, "unknown table [later] in format 1"), "the default format too");
        assert_eq!(SCHEMAS.len(), FORMAT as usize, "a whitelist for every format");
        for (table, keys) in schema(1) {
            for key in *keys {
                assert!(FULL.contains(&format!("[{table}]")) && (FULL.contains(&format!("\n{key} =")) || *key == "icon-file" || *key == "format"),
                        "[{table}] {key} not in the full manifest");
            }
        }
        assert_eq!(parse(&format!("[permissions]\nnetwork = \"none\"\n{base}format = \"9\"\n")).unwrap_err().line, 8,
                   "found wherever [package] is");
    }

    #[test]
    fn the_graphics_card_comes_with_format_6() {
        let with = |format: u32| parse(&format!("[package]\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\nformat = \"{format}\"\n\
                                                 [permissions]\ndevices = [\"gpu\"]\n"));
        assert_eq!(with(FORMAT_GPU).unwrap().permissions.devices, [GPU]);
        let e = with(FORMAT_GPU - 1).unwrap_err();
        assert_eq!((e.line, e.message.as_str()), (8, "unknown device \"gpu\" in format 5 (known: sound, serial, printer)"));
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
            ("icon = \"papirus:folder\"\n", 6),
            ("icon = \"tango:\"\n", 6),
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

    /// `codepage = "utf-8"` (ADR-0184 step 4): format 2 only, and no other
    /// codepage.
    #[test]
    fn a_format_2_package_opts_in_to_utf8() {
        let base = "[package]\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n";
        assert!(!parse(&format!("{base}format = \"2\"\n")).unwrap().utf8);
        assert!(parse(&format!("{base}format = \"2\"\ncodepage = \"utf-8\"\n")).unwrap().utf8);
        let e = parse(&format!("{base}format = \"2\"\ncodepage = \"850\"\n")).unwrap_err();
        assert!(e.message.contains("utf-8"), "{e}");
        let e = parse(&format!("{base}format = \"1\"\ncodepage = \"utf-8\"\n")).unwrap_err();
        assert!(e.message.contains("unknown key \"codepage\""), "a format 1 manifest: {e}");
    }

    /// Code review 2026-12-08: nothing in `C:\WARPINE` is granted, in any
    /// spelling. A grant that holds it (`C:\`) is still allowed; its writes
    /// are split around the folder when the package runs
    /// (`vfs_package::keep_writes_from`).
    #[test]
    fn grants_inside_warpines_folder_are_refused() {
        let base = "[package]\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n[permissions]\n";
        for (key, path) in [("write", r"C:\WARPINE\SHELL"), ("write", r"c:\warpine\bin\"), ("write", r"C:\WARPINE"),
                            ("read", r"C:\Warpine\DATA\other.pkg"), ("write", r"C:\WARPINE\DATA\a.b")] {
            let text = format!("{base}{key} = ['{path}']\n");
            let e = parse(&text).expect_err(path);
            assert!(e.to_string().contains("Warpine's own"), "{path}: {e}");
        }
        for path in [r"C:\", "C:", r"C:\WARPINEX", r"C:\DOCS\WARPINE", r"D:\WARPINE"] {
            assert!(parse(&format!("{base}write = ['{path}']\n")).is_ok(), "{path}");
        }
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
