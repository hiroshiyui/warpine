// SPDX-License-Identifier: GPL-3.0-or-later
//
// Service files (ADR-0186): `C:\WARPINE\SERVICES\<NAME>.SVC`, in the TOML
// subset of package manifests (`wap::manifest::parse_document`), one
// `[service]` table with a whitelist of keys:
//
//   program       = "C:\\TOOLS\\SERVER.EXE"   (required: a fully qualified OS/2 path)
//   arguments     = "-quiet -port 8080"       (its command line after the name)
//   start         = "session" | "demand"      (default "demand")
//   restart       = "no" | "on-failure" | "always"   (default "no")
//   restart-limit = "4"                       (starts a minute, 1 to 60; default 4)
//   after         = ["OTHER", ...]            (services started before it)
//   provides      = ["org.example.Name", ...] (bus names it answers)
//
// Shared with the fuzz target `svc_file` through `#[path]`: it uses only the
// manifest parser and the standard library. Warpine's own format
// (unverified).

use super::manifest::{self, Value};

/// Where the service files are.
pub const SERVICES_DIR: &str = "C:\\WARPINE\\SERVICES";
/// Their extension.
pub const SVC_EXTENSION: &str = "SVC";
/// The table.
const TABLE: &str = "service";
/// The keys of the table.
const KEYS: [&str; 7] = ["program", "arguments", "start", "restart", "restart-limit", "after", "provides"];
/// A service's name: at most this long, letters, digits, `-` and `_`.
pub const MAX_NAME: usize = 32;
/// The default and the largest starts a minute.
pub const DEFAULT_RESTART_LIMIT: u32 = 4;
pub const MAX_RESTART_LIMIT: u32 = 60;
/// The most names in `after` / `provides`.
pub const MAX_LIST: usize = 32;
/// The longest command line.
pub const MAX_ARGUMENTS: usize = 1024;

/// When a service starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// With the session.
    Session,
    /// When asked (`org.warpine.Services.Start`, or a call to a bus name
    /// it provides).
    Demand,
}

/// Whether a service is started again when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    No,
    /// After an exit code other than 0, or a crash.
    OnFailure,
    Always,
}

/// A service as its file describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub program: String,
    pub arguments: String,
    pub start: Start,
    pub restart: Restart,
    pub restart_limit: u32,
    pub after: Vec<String>,
    pub provides: Vec<String>,
    /// A package's service (ADR-0186 decision 5): the `.WAP`'s OS/2 path;
    /// `program` is then a path inside it, and the service runs as the
    /// package, under its grants.
    pub package: Option<String>,
}

/// Whether `name` is a service's name.
pub fn is_service_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Whether `p` is a fully qualified OS/2 path of a file: `X:\` and
/// folders and a name, none empty, `.` or `..`, without the characters
/// OS/2 refuses.
pub fn is_program_path(p: &str) -> bool {
    let b = p.as_bytes();
    if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' { return false; }
    p[3..].split('\\').all(|part| !part.is_empty() && part != "." && part != ".."
        && !part.chars().any(|c| c.is_control() || "/:*?\"<>|".contains(c)))
}

/// Parse the service file of service `name` (its file name without
/// `.SVC`); the name is upper-cased. An error names its line.
/// The names of CONFIG.SYS's `RUN=` services begin so.
pub const RUN_PREFIX: &str = "RUN-";

pub fn parse(name: &str, text: &str) -> Result<Service, String> {
    let fail = |line: usize, m: String| Err(if line == 0 { m } else { format!("line {line}: {m}") });
    if !is_service_name(name) { return fail(0, format!("not a service name: {name:?}")); }
    // CONFIG.SYS's RUN= lines are RUN-1, RUN-2 …: a file takes none of
    // their names (code review 2026-12-11).
    if name.len() >= RUN_PREFIX.len() && name[..RUN_PREFIX.len()].eq_ignore_ascii_case(RUN_PREFIX) {
        return fail(0, format!("{name}: RUN-… names are CONFIG.SYS's"));
    }
    let doc = manifest::parse_document(text).map_err(|e| e.to_string())?;
    for (table, keys) in &doc {
        if table != TABLE {
            let line = keys.values().map(|(_, l)| *l).min().unwrap_or(0);
            return fail(line, format!("unknown table [{table}]"));
        }
        for (key, (_, line)) in keys {
            if !KEYS.contains(&key.as_str()) { return fail(*line, format!("unknown key {key:?}")); }
        }
    }
    let Some(table) = doc.get(TABLE) else { return fail(0, "no [service] table".into()) };
    let string = |key: &str| -> Result<Option<(String, usize)>, String> {
        match table.get(key) {
            None => Ok(None),
            Some((Value::Str(s), line)) => Ok(Some((s.clone(), *line))),
            Some((_, line)) => Err(format!("line {line}: {key} must be a string")),
        }
    };
    let list = |key: &str| -> Result<(Vec<String>, usize), String> {
        match table.get(key) {
            None => Ok((Vec::new(), 0)),
            Some((Value::Array(a), line)) if a.len() <= MAX_LIST => Ok((a.clone(), *line)),
            Some((_, line)) => Err(format!("line {line}: {key} must be an array of at most {MAX_LIST} strings")),
        }
    };
    let Some((program, line)) = string("program")? else { return fail(0, "[service] needs program".into()) };
    if !is_program_path(&program) { return fail(line, format!("program: not a fully qualified OS/2 path: {program:?}")); }
    let arguments = match string("arguments")? {
        Some((a, line)) if a.len() > MAX_ARGUMENTS || a.chars().any(|c| c.is_control()) =>
            return fail(line, format!("arguments: at most {MAX_ARGUMENTS} visible characters")),
        Some((a, _)) => a,
        None => String::new(),
    };
    let start = match string("start")? {
        None => Start::Demand,
        Some((s, _)) if s == "session" => Start::Session,
        Some((s, _)) if s == "demand" => Start::Demand,
        Some((s, line)) => return fail(line, format!("start must be \"session\" or \"demand\", not {s:?}")),
    };
    let restart = match string("restart")? {
        None => Restart::No,
        Some((s, _)) if s == "no" => Restart::No,
        Some((s, _)) if s == "on-failure" => Restart::OnFailure,
        Some((s, _)) if s == "always" => Restart::Always,
        Some((s, line)) => return fail(line, format!("restart must be \"no\", \"on-failure\" or \"always\", not {s:?}")),
    };
    let restart_limit = match string("restart-limit")? {
        None => DEFAULT_RESTART_LIMIT,
        Some((s, line)) => match s.parse::<u32>() {
            Ok(n) if (1..=MAX_RESTART_LIMIT).contains(&n) => n,
            _ => return fail(line, format!("restart-limit must be \"1\" to \"{MAX_RESTART_LIMIT}\", not {s:?}")),
        },
    };
    let name = name.to_ascii_uppercase();
    let (after, line) = list("after")?;
    let after: Vec<String> = after.into_iter().map(|a| a.to_ascii_uppercase()).collect();
    if let Some(bad) = after.iter().find(|a| !is_service_name(a) || **a == name) {
        return fail(line, format!("after: not another service's name: {bad:?}"));
    }
    let (provides, line) = list("provides")?;
    if let Some(bad) = provides.iter().find(|p| !manifest::is_bus_name(p, false)) {
        return fail(line, format!("provides: not a bus name: {bad:?}"));
    }
    Ok(Service { name, program, arguments, start, restart, restart_limit, after, provides, package: None })
}

/// The separator of a package's service's name: `<ID>:<NAME>` (no file's
/// name has it, so it is never a `.SVC` file's or a `RUN=` line's).
pub const PACKAGE_SEPARATOR: char = ':';

/// Service `decl` of the package with ID `id` installed at `wap` (an OS/2
/// path; ADR-0186 decision 5), as checked by its manifest: named
/// `<ID>:<NAME>`, its `after` its package's services by those names.
pub fn from_package(wap: &str, id: &str, decl: &manifest::ServiceDecl) -> Service {
    let full = |n: &str| format!("{id}{PACKAGE_SEPARATOR}{n}");
    Service {
        name: full(&decl.name),
        program: decl.program.clone(),
        arguments: decl.arguments.clone(),
        start: if decl.start == "session" { Start::Session } else { Start::Demand },
        restart: match decl.restart.as_str() { "on-failure" => Restart::OnFailure, "always" => Restart::Always, _ => Restart::No },
        restart_limit: decl.restart_limit,
        after: decl.after.iter().map(|a| full(a)).collect(),
        provides: decl.provides.clone(),
        package: Some(wap.to_string()),
    }
}

/// `CONFIG.SYS`'s `RUN=` lines (each a program and its arguments, in
/// their order) as session services `RUN-1`, `RUN-2` …, never restarted
/// (ADR-0186, decision 3). A line whose program is no fully qualified path
/// is left out.
pub fn run_services(lines: &[String]) -> Vec<Service> {
    lines.iter().filter_map(|line| {
        let line = line.trim();
        let (program, arguments) = line.split_once([' ', '\t']).map_or((line, ""), |(p, a)| (p, a.trim()));
        Some((program.to_string(), arguments.to_string())).filter(|(p, a)| is_program_path(p) && a.len() <= MAX_ARGUMENTS)
    }).enumerate().map(|(i, (program, arguments))| Service {
        name: format!("{RUN_PREFIX}{}", i + 1),
        program, arguments,
        start: Start::Session,
        restart: Restart::No,
        restart_limit: DEFAULT_RESTART_LIMIT,
        after: Vec::new(),
        provides: Vec::new(),
        package: None,
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_service_file_reads() {
        let text = "[service]\nprogram = 'C:\\TOOLS\\SRV.EXE'\narguments = \"-port 80\"\nstart = \"session\"\n\
                    restart = \"on-failure\"\nrestart-limit = \"3\"\nafter = [\"db\"]\nprovides = [\"org.example.Srv\"]\n";
        let s = parse("web", text).unwrap();
        assert_eq!(s.name, "WEB");
        assert_eq!((s.program.as_str(), s.arguments.as_str()), ("C:\\TOOLS\\SRV.EXE", "-port 80"));
        assert_eq!((s.start, s.restart, s.restart_limit), (Start::Session, Restart::OnFailure, 3));
        assert_eq!((s.after, s.provides), (vec!["DB".to_string()], vec!["org.example.Srv".to_string()]));
        let min = parse("x", "[service]\nprogram = 'D:\\A.EXE'\n").unwrap();
        assert_eq!((min.start, min.restart, min.restart_limit), (Start::Demand, Restart::No, DEFAULT_RESTART_LIMIT));
    }

    /// The Workplace Shell's service file (`apps/wpshell/WPSHELL.SVC`,
    /// ADR-0190): started with the session, showing the desktop, again
    /// after a failure.
    #[test]
    fn the_workplace_shells_service_file_reads() {
        let s = parse("WPSHELL", include_str!("../../apps/wpshell/WPSHELL.SVC")).unwrap();
        assert_eq!(s.program, crate::loader::pmwp_objects::SHELL_PROGRAM);
        assert_eq!((s.arguments.as_str(), s.start, s.restart), ("/DESKTOP", Start::Session, Restart::OnFailure));
    }

    #[test]
    fn mistakes_are_refused() {
        let base = "[service]\nprogram = 'C:\\A.EXE'\n";
        for (extra, what) in [("start = \"boot\"\n", "start"), ("restart = \"sometimes\"\n", "restart"),
                              ("restart-limit = \"0\"\n", "restart-limit"), ("restart-limit = \"x\"\n", "restart-limit"),
                              ("after = [\"a b\"]\n", "after"), ("after = [\"x\"]\n", "after"),
                              ("provides = [\"nodot\"]\n", "provides"), ("user = \"root\"\n", "unknown key"),
                              ("[other]\nk = \"v\"\n", "unknown table"), ("arguments = true\n", "string")] {
            let e = parse("x", &format!("{base}{extra}")).expect_err(extra);
            assert!(e.contains(what), "{extra:?}: {e}");
        }
        for program in ["A.EXE", "C:A.EXE", "C:\\..\\A.EXE", "C:\\", "C:\\DIR\\", "C:\\A?.EXE"] {
            assert!(parse("x", &format!("[service]\nprogram = '{program}'\n")).is_err(), "{program}");
        }
        assert!(parse("x", "[service]\narguments = \"a\"\n").unwrap_err().contains("needs program"));
        assert!(parse("bad name", base).is_err() && parse(&"N".repeat(MAX_NAME + 1), base).is_err());
    }

    #[test]
    fn run_lines_become_session_services_in_order() {
        let lines = vec!["C:\\TOOLS\\A.EXE -x".to_string(), "B.EXE".to_string(), "D:\\C.EXE".to_string()];
        let s = run_services(&lines);
        assert_eq!(s.iter().map(|s| (s.name.as_str(), s.program.as_str(), s.arguments.as_str())).collect::<Vec<_>>(),
                   [("RUN-1", "C:\\TOOLS\\A.EXE", "-x"), ("RUN-2", "D:\\C.EXE", "")]);
        assert!(s.iter().all(|s| s.start == Start::Session && s.restart == Restart::No));
    }
}
