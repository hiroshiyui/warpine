// SPDX-License-Identifier: GPL-3.0-or-later

//! Which of the host's processes are the session's (ADR-0231).
//!
//! A program is one the session's directory has a record of. Programs outside
//! packages can write there, so the record is not believed alone: the process
//! must be this user's, have started when the record says, and run
//! Warpine's own executable. Warpine's services are those with the
//! session's services directory on their command line, and whatever else of
//! Warpine's a listed process started.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::proto::{Kind, Row};
use crate::loader::session_threads::{self, Identity};

/// The most of Warpine's processes looked at.
const MAX_PROCESSES: usize = 4096;
/// The most of a `/proc` file read.
const MAX_PROC_FILE: u64 = 64 * 1024;
/// `/proc`'s clock ticks in a second (`USER_HZ`, fixed on x86-64).
const TICKS: u64 = 100;
/// How a package file's name ends, as [`Row::name`] has it.
const PACKAGE_FILE: &str = ".WAP";
/// What `/proc` puts after the path of an executable that was replaced.
const DELETED: &str = " (deleted)";

/// Warpine's executable, as this process runs it.
#[derive(Debug, PartialEq, Eq)]
struct Exe { path: PathBuf, id: (u64, u64) }

impl Exe {
    /// The executable `link`, a `/proc/<pid>/exe`, leads to.
    fn of(link: &str) -> Option<Exe> {
        let meta = std::fs::metadata(link).ok()?;
        let path = std::fs::read_link(link).ok()?;
        let path = path.to_str().and_then(|p| p.strip_suffix(DELETED)).map(PathBuf::from).unwrap_or(path);
        Some(Exe { path, id: (meta.dev(), meta.ino()) })
    }

    /// The same file, or one that took its place: Warpine was updated while
    /// the session ran.
    fn same(&self, other: &Exe) -> bool { self.id == other.id || self.path == other.path }
}

/// What `/proc/<pid>/stat` says.
#[derive(Debug, PartialEq, Eq)]
struct Stat { start: u64, parent: u32, ticks: u64 }

fn parse_stat(stat: &[u8]) -> Option<Stat> {
    let start = session_threads::parse_stat(stat)?;
    // From field 3 on; the name before it may hold anything.
    let rest = &stat[stat.iter().rposition(|&b| b == b')')? + 1..];
    let field = |n: usize| std::str::from_utf8(rest.split(u8::is_ascii_whitespace).filter(|f| !f.is_empty()).nth(n - 3)?).ok()?.parse::<u64>().ok();
    Some(Stat { start, parent: u32::try_from(field(4)?).ok()?, ticks: field(14)?.saturating_add(field(15)?) })
}

/// What a process alone keeps, of `/proc/<pid>/status`: its own memory and
/// what it shares by descriptor, the guest's among it.
fn parse_memory(status: &str) -> u64 {
    status.lines().filter_map(|l| l.strip_prefix("RssAnon:").or_else(|| l.strip_prefix("RssShmem:")))
        .filter_map(|v| v.trim().strip_suffix(" kB")?.parse::<u64>().ok()).fold(0, u64::saturating_add)
}

/// What a process of Warpine's is, by its command line.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// One of its own processes, and the directory it serves.
    Own { switch: String, dir: PathBuf },
    /// It runs this program.
    Program(String),
}

fn parse_command(line: &[u8]) -> Command {
    let words: Vec<_> = line.split(|&b| b == 0).skip(1).map(String::from_utf8_lossy).collect();
    if let Some(first) = words.first().filter(|w| crate::settings::start::is_command(w.as_ref().as_ref())) {
        return Command::Own { switch: first.to_string(), dir: words.get(1).map(|d| PathBuf::from(d.as_ref())).unwrap_or_default() };
    }
    let path = crate::settings::start::program_of(&words).unwrap_or_default();
    Command::Program(path.rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|c| !c.is_control()).collect::<String>().to_uppercase())
}

/// How the process manager calls one of Warpine's own processes: in
/// English, as it shows the names in the user's languages.
fn service_name(switch: &str) -> &'static str {
    use crate::{bus, desktop, gpu, hostbus, input, package_starter, services, texts};
    let name = match switch {
        desktop::client::SERVER_SWITCH => texts::SERVICE_DESKTOP,
        super::KEEPER_SWITCH => texts::SERVICE_KEEPER,
        package_starter::STARTER_SWITCH => texts::SERVICE_STARTER,
        bus::client::SERVER_SWITCH | bus::launcher::LAUNCHER_SWITCH => texts::SERVICE_BUS,
        input::launcher::LAUNCHER_SWITCH | input::service::SERVICE_SWITCH => texts::SERVICE_INPUT,
        gpu::SERVER_SWITCH => texts::SERVICE_GRAPHICS,
        services::manager::SERVICES_SWITCH => texts::SERVICE_SESSION,
        hostbus::NOTIFY_SWITCH => texts::SERVICE_NOTIFICATIONS,
        _ => return "Warpine",
    };
    name.english()
}

fn read(pid: u32, file: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    std::fs::File::open(format!("/proc/{pid}/{file}")).ok()?.take(MAX_PROC_FILE).read_to_end(&mut out).ok()?;
    Some(out)
}

/// The session's processes, looked at again and again.
pub struct Scan {
    threads: PathBuf,
    services: PathBuf,
    exe: Exe,
    /// This process's own mount namespace, the user's.
    mounts: Option<u64>,
    /// The processor time of each at the last look.
    ticks: HashMap<Identity, u64>,
    looked: Option<Instant>,
}

impl Scan {
    /// Of the session with these directories; `None` when this process's
    /// own executable cannot be told.
    pub fn new(threads: &Path, services: &Path) -> Option<Scan> { Scan::of(threads, services, "/proc/self/exe") }

    pub(super) fn of(threads: &Path, services: &Path, exe: &str) -> Option<Scan> {
        Some(Scan { threads: threads.into(), services: services.into(), exe: Exe::of(exe)?, mounts: mounts(std::process::id()), ticks: HashMap::new(), looked: None })
    }

    /// Whether `pid` is this user's and runs Warpine.
    fn is_warpine(&self, pid: u32) -> bool {
        std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == crate::desktop::transport::own_uid())
            && Exe::of(&format!("/proc/{pid}/exe")).is_some_and(|e| self.exe.same(&e))
    }

    /// What `who` is in this session: `None` if it is not of it, or only by
    /// what started it.
    pub fn kind(&self, who: Identity) -> Option<Kind> {
        if !self.is_warpine(who.pid) || session_threads::proc_start_time(who.pid) != Some(who.start) { return None; }
        self.kind_of(who, &parse_command(&read(who.pid, "cmdline")?))
    }

    fn kind_of(&self, who: Identity, command: &Command) -> Option<Kind> {
        match command {
            // Whatever a record says of it.
            Command::Own { dir, .. } => (*dir == self.services).then_some(Kind::Service),
            Command::Program(_) => session_threads::record_of(&self.threads, who).map(|_| Kind::Program),
        }
    }

    /// The session's processes now.
    pub fn rows(&mut self, now: Instant) -> Vec<Row> {
        let guarded = session_threads::guarded_of_session(&self.threads);
        let since = self.looked.replace(now).map(|t| now.saturating_duration_since(t));
        let mut ticks = HashMap::new();
        let mut rows = Vec::new();
        // Not told yet whether they are of this session.
        let mut others = Vec::new();
        let pids = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
        for pid in pids.filter(|&p| self.is_warpine(p)).take(MAX_PROCESSES) {
            let Some(stat) = read(pid, "stat").and_then(|s| parse_stat(&s)) else { continue };
            let Some(command) = read(pid, "cmdline").map(|c| parse_command(&c)) else { continue };
            let who = Identity { pid, start: stat.start };
            let kind = self.kind_of(who, &command);
            let record = session_threads::record_of(&self.threads, who).filter(|_| kind == Some(Kind::Program));
            ticks.insert(who, stat.ticks);
            let package = session_threads::package_of(&guarded, pid, &|_| session_threads::Life::Since(stat.start)).unwrap_or_default();
            let row = Row {
                who, parent: stat.parent, kind: kind.unwrap_or(Kind::Service),
                os2pid: record.map_or(0, |r| r.os2pid), threads: record.map_or(0, |r| r.threads),
                memory: read(pid, "status").map_or(0, |s| parse_memory(&String::from_utf8_lossy(&s))),
                cpu: share(self.ticks.get(&who).map(|before| stat.ticks.saturating_sub(*before)), since),
                name: match command { Command::Own { switch, .. } => service_name(&switch).into(), Command::Program(name) => name },
                run: mounts(pid).filter(|m| Some(*m) != self.mounts).or(package.is_some().then_some(pid.into())).unwrap_or(0),
                package: package.unwrap_or_default(),
            };
            if kind.is_some() { rows.push(row) } else { others.push(row) }
        }
        self.ticks = ticks;
        add_started(&mut rows, others);
        rows.sort_by_key(|r| (r.who.start, r.who.pid));
        name_packages(&mut rows);
        without_waiting(rows)
    }
}

/// The number of a process's mount namespace: each run of a package has one
/// of its own (ADR-0169).
fn mounts(pid: u32) -> Option<u64> { std::fs::metadata(format!("/proc/{pid}/ns/mnt")).ok().map(|m| m.ino()) }

/// Give what a package's program started that package too: only the first
/// process of a run is recorded. `rows` are in the order they started. A run
/// of no package is none: programs may share another mount namespace than the
/// user's, a container's say, and have nothing else to do with each other.
fn name_packages(rows: &mut [Row]) {
    let mut runs: HashMap<u64, String> = rows.iter().filter(|r| !r.package.is_empty()).map(|r| (r.run, r.package.clone())).collect();
    for i in 0..rows.len() {
        if !rows[i].package.is_empty() { continue; }
        // Without namespaces, by what started it.
        if rows[i].run == 0 && let Some(starter) = rows.iter().find(|r| r.who.pid == rows[i].parent) { rows[i].run = starter.run; }
        if rows[i].run != 0 { rows[i].package = runs.entry(rows[i].run).or_default().clone(); }
    }
    for r in rows.iter_mut().filter(|r| r.package.is_empty()) { r.run = 0; }
}

/// `rows`, in the order they started, without the processes that only wait
/// for the one that runs their program, which has their OS/2 process ID and
/// takes their place:
/// - a package's first, outside its namespaces, by whatever name;
/// - the one a program started for a package: it had the package starter
///   start that (ADR-0200), so the two are told together by the ID and by
///   the package file on the command line, which no guest writes.
///
/// A program of no package cannot pass for one of these, whatever it writes
/// into the session's records: they do not tell the packages.
fn without_waiting(mut rows: Vec<Row>) -> Vec<Row> {
    let mut relays: HashMap<u32, u32> = HashMap::new();
    for i in 0..rows.len() {
        let r = &rows[i];
        if r.kind != Kind::Program || r.os2pid == 0 || !r.name.ends_with(PACKAGE_FILE) { continue; }
        let Some(k) = rows.iter().skip(i + 1).position(|p| p.kind == Kind::Program && p.os2pid == r.os2pid && !p.package.is_empty() && p.run != r.run) else { continue };
        // The first in a row of them was started by a program.
        let (relay, parent, runs) = (r.who.pid, r.parent, i + 1 + k);
        if !relays.values().any(|&pid| pid == rows[runs].who.pid) { rows[runs].parent = parent; }
        relays.insert(relay, rows[runs].who.pid);
    }
    rows.retain(|r| !relays.contains_key(&r.who.pid));
    let inside: HashSet<(u32, u32)> = rows.iter().filter(|r| r.kind == Kind::Program && !r.package.is_empty()).map(|r| (r.parent, r.os2pid)).collect();
    let outside: HashMap<u32, u32> = rows.iter().filter(|r| r.kind == Kind::Program && r.package.is_empty() && inside.contains(&(r.who.pid, r.os2pid)))
        .map(|r| (r.who.pid, r.parent)).collect();
    rows.retain(|r| !outside.contains_key(&r.who.pid));
    for r in &mut rows { if let Some(parent) = outside.get(&r.parent) { r.parent = *parent; } }
    rows
}

/// Add to `rows` those of `others` that one of them started, by way of any
/// number of others.
fn add_started(rows: &mut Vec<Row>, mut others: Vec<Row>) {
    let mut known: HashSet<u32> = rows.iter().map(|r| r.who.pid).collect();
    loop {
        let (more, rest): (Vec<_>, Vec<_>) = others.into_iter().partition(|r| known.contains(&r.parent));
        if more.is_empty() { return; }
        known.extend(more.iter().map(|r| r.who.pid));
        rows.extend(more);
        others = rest;
    }
}

/// `ticks` of processor time within `since`, in thousandths of one processor;
/// 0 at the first look.
fn share(ticks: Option<u64>, since: Option<Duration>) -> u32 {
    let (Some(ticks), Some(ms)) = (ticks, since.map(|s| s.as_millis() as u64).filter(|&ms| ms > 0)) else { return 0 };
    u32::try_from(ticks.saturating_mul(1000 / TICKS).saturating_mul(1000) / ms).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::{sleeper, Session};

    #[test]
    fn proc_files_are_read_as_documented() {
        let line = b"42 (a) b (c)) S 7 42 42 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 5 0 123456 1000000 500 1 1\n";
        assert_eq!(parse_stat(line), Some(Stat { start: 123456, parent: 7, ticks: 300 }));
        assert_eq!(parse_stat(b"42 (a) S 7"), None);
        assert_eq!(parse_memory("VmRSS:\t  900 kB\nRssAnon:\t  100 kB\nRssFile:\t  700 kB\nRssShmem:\t  100 kB\n"), 200);
        assert_eq!(parse_memory("RssAnon: many\n"), 0);
    }

    #[test]
    fn a_command_line_names_the_program_or_a_part_of_warpine() {
        let program = |line: &[u8]| match parse_command(line) { Command::Program(p) => p, own => panic!("{own:?}") };
        assert_eq!(program(b"warpine\0--\0C:\\APPS\\Edit.exe\0--desktop-server\0"), "EDIT.EXE");
        assert_eq!(program(b"/x/warpine\0samples/hello/hello.exe\0"), "HELLO.EXE");
        assert_eq!(program(b"warpine\0--gdb=unix:x\0--\0--odd\0"), "--ODD");
        assert_eq!(program(b"warpine\0--gdb\0unix:/tmp/s\0--sound\0off\0a.exe\0b\0"), "A.EXE", "options with their values apart");
        assert_eq!(program(b"warpine\0a\nb.exe\0"), "AB.EXE", "one line of text");
        assert_eq!((program(b"warpine\0"), program(b"")), (String::new(), String::new()));
        assert_eq!(parse_command(b"warpine\0--desktop-server\0/run/s\0"), Command::Own { switch: "--desktop-server".into(), dir: "/run/s".into() });
    }

    #[test]
    fn a_share_is_of_one_processor() {
        let second = Some(Duration::from_secs(1));
        assert_eq!((share(Some(50), second), share(Some(200), second), share(Some(50), Some(Duration::from_secs(2)))), (500, 2000, 250));
        assert_eq!((share(None, second), share(Some(5), None), share(Some(5), Some(Duration::ZERO))), (0, 0, 0));
    }

    #[test]
    fn a_recorded_process_is_listed_with_its_package() {
        let s = Session::new();
        let (mut child, who) = sleeper(&["sleep", "60"]);
        let mut look = s.scan(&child);
        assert_eq!(look.rows(Instant::now()), [], "one with no record");
        s.record(Identity { start: who.start + 1, ..who }, 7);
        assert_eq!((look.kind(who), look.rows(Instant::now())), (None, Vec::new()), "a record of the one before it");
        s.record(who, 7);
        let guarded = session_threads::guarded_dir(&s.threads());
        session_threads::write_package_record(&guarded, who.pid, who.start, "org.example.x").unwrap();
        assert_eq!(look.kind(who), Some(Kind::Program));
        let rows = look.rows(Instant::now());
        assert_eq!(rows.len(), 1, "{rows:?}");
        let r = &rows[0];
        assert_eq!((r.who, r.parent, r.os2pid, r.threads, r.kind), (who, std::process::id(), 7, 3, Kind::Program));
        assert_eq!((r.name.as_str(), r.package.as_str()), ("60", "org.example.x"));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(look.rows(Instant::now()), []);
    }

    /// A record naming one of Warpine's services does not make it a program,
    /// nor does its being another session's make it this one's.
    #[test]
    fn a_service_is_no_program_whatever_a_record_says() {
        let s = Session::new();
        let (mut child, who) = sleeper(&["sleep", "60"]);
        s.record(who, 7);
        let look = s.scan(&child);
        let own = |dir: PathBuf| Command::Own { switch: "--desktop-server".into(), dir };
        assert_eq!(look.kind_of(who, &own(s.dir.path().join("services"))), Some(Kind::Service));
        assert_eq!(look.kind_of(who, &own("/elsewhere".into())), None);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_package_s_processes_are_told_by_their_run() {
        let row = |pid, parent, os2pid, run, package: &str| Row { who: Identity { pid, start: pid.into() }, parent, kind: Kind::Program, os2pid, threads: 1, memory: 0, cpu: 0,
                                                                  name: String::new(), package: package.into(), run };
        // One waits outside for the program inside, which has its ID and
        // started another; one of that is an orphan. A package without
        // namespaces, with a child; and a program of none.
        let mut rows = vec![row(10, 1, 42, 0, ""), row(11, 10, 42, 900, "org.a"), row(12, 11, 43, 900, ""), row(13, 1, 44, 900, ""),
                            row(20, 10, 45, 20, "org.b"), row(21, 20, 46, 0, ""), row(30, 1, 47, 0, ""), row(31, 30, 47, 0, "")];
        name_packages(&mut rows);
        let rows = without_waiting(rows);
        let told: Vec<_> = rows.iter().map(|r| (r.who.pid, r.parent, r.package.as_str(), r.run)).collect();
        assert_eq!(told, [(11, 1, "org.a", 900), (12, 11, "org.a", 900), (13, 1, "org.a", 900), (20, 1, "org.b", 20), (21, 20, "org.b", 20), (30, 1, "", 0), (31, 30, "", 0)]);
    }

    #[test]
    fn programs_of_no_package_are_no_run_wherever_they_were_started() {
        let row = |pid, run, package: &str| Row { who: Identity { pid, start: pid.into() }, parent: 1, kind: Kind::Program, os2pid: pid, threads: 1, memory: 0, cpu: 0,
                                                  name: String::new(), package: package.into(), run };
        let mut rows = vec![row(10, 700, ""), row(11, 700, ""), row(12, 900, "org.a"), row(13, 900, "")];
        name_packages(&mut rows);
        assert_eq!(rows.iter().map(|r| (r.run, r.package.as_str())).collect::<Vec<_>>(), [(0, ""), (0, ""), (900, "org.a"), (900, "org.a")]);
    }

    /// A program that starts a package has a child that waits for it, while
    /// the package starter has the package's.
    #[test]
    fn a_package_is_below_the_program_that_started_it() {
        let row = |pid, parent, os2pid, run, name: &str, package: &str| Row { who: Identity { pid, start: pid.into() }, parent, kind: Kind::Program, os2pid, threads: 1, memory: 0, cpu: 0,
                                                                              name: name.into(), package: package.into(), run };
        let starter = |pid, parent| Row { kind: Kind::Service, ..row(pid, parent, 0, 0, "Package starter", "") };
        // With namespaces, another process waits outside of them; the
        // package then starts another package the same way.
        let mut rows = vec![row(10, 1, 42, 0, "A.EXE", ""), starter(11, 10), row(12, 10, 43, 0, "X.WAP", ""), row(13, 11, 43, 0, "X.WAP", ""), row(14, 13, 43, 900, "X.WAP", "org.x"),
                            row(15, 14, 44, 900, "Y.WAP", ""), row(16, 11, 44, 0, "Y.WAP", ""), row(17, 16, 44, 901, "Y.WAP", "org.y"),
                            row(18, 14, 45, 900, "X.WAP", ""), row(19, 1, 45, 0, "B.EXE", "")];
        name_packages(&mut rows);
        let told = |rows: Vec<Row>| without_waiting(rows).iter().filter(|r| r.kind == Kind::Program).map(|r| (r.who.pid, r.parent, r.package.clone())).collect::<Vec<_>>();
        let expect = |list: &[(u32, u32, &str)]| list.iter().map(|&(a, b, p)| (a, b, p.to_string())).collect::<Vec<_>>();
        assert_eq!(told(rows), expect(&[(10, 1, ""), (14, 10, "org.x"), (17, 14, "org.y"), (18, 14, "org.x"), (19, 1, "")]));
        // Without them.
        let mut rows = vec![row(10, 1, 42, 0, "A.EXE", ""), starter(11, 10), row(12, 10, 43, 0, "X.WAP", ""), row(13, 11, 43, 13, "X.WAP", "org.x")];
        name_packages(&mut rows);
        assert_eq!(told(rows), expect(&[(10, 1, ""), (13, 10, "org.x")]));
    }

    #[test]
    fn what_a_listed_process_started_is_listed() {
        let row = |pid, parent| Row { who: Identity { pid, start: 1 }, parent, kind: Kind::Service, os2pid: 0, threads: 0, memory: 0, cpu: 0, name: String::new(), package: String::new(), run: 0 };
        let mut rows = vec![row(1, 0)];
        add_started(&mut rows, vec![row(3, 2), row(5, 4), row(2, 1)]);
        assert_eq!(rows.iter().map(|r| r.who.pid).collect::<Vec<_>>(), [1, 2, 3]);
    }
}
