// SPDX-License-Identifier: GPL-3.0-or-later
//
// The service manager (ADR-0186): `warpine --services <services dir>
// [--start NAME]`, one a session (a lock in the services directory).
//
// - **Its services:** the `.SVC` files of `C:\WARPINE\SERVICES` and
//   CONFIG.SYS's `RUN=` lines (`RUN-<n>`), read through drive C as the bus
//   launcher reads packages (no host path is taken from a file).
// - **At its first start in a session** it starts the session services, in
//   `after` order, and leaves a mark (`services.started`) so that later
//   starts in the session do not start them again.
// - **It restarts** a service as its `restart` says, waiting 1 s, doubled
//   after each short run up to 60 s, at most `restart-limit` starts a
//   minute (`plan.rs`); it logs to `$XDG_STATE_HOME/warpine/services.log`.
// - **On the bus** it is `org.warpine.Services` (`sdk/include/wrpsvc.idl`):
//   `Start`, `Stop`, `Status`, `List`, and the signals `Started` and
//   `Stopped`. A second `--start NAME` while it runs asks it over the bus.
// - **Its record** (`record.rs`, ADR-0223): what runs, kept for the next
//   manager should this one die. That one takes the services on, waiting
//   for their ends by pidfd, as it is not their parent.
// - **It ends** when no service runs or waits to restart and nothing asked
//   it anything for `IDLE_EXIT`.
// - **Confinement:** none of its own, as the bus launcher: what it starts
//   needs /dev/kvm and the drives, and confines itself.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::plan::{self, Ended, Next, Rejoin, Starts};
use super::record::{self, Entry, Record};
use super::svc::{self, Service, Start};
use crate::bus::client::{BusLink, Outcome, Target};
use crate::loader::host_signal::ProcessHandle;
use crate::loader::session_threads::Identity;
use crate::bus::proto::{self, Args, ClientMsg, Delivery, Kind};
use crate::bus::types::{decode_type, encode_type, CdrReader, CdrWriter, Type};

/// `warpine --services <services dir> [--start NAME | --runs NAME PID]`.
pub const SERVICES_SWITCH: &str = "--services";
/// Start one service (and what it needs) besides.
pub const START_SWITCH: &str = "--start";
/// The service a program started from outside is, and its process id: it is
/// taken on, not started a second time.
pub const RUNS_SWITCH: &str = "--runs";
/// Print a service's state, as the running manager gives it.
pub const STATUS_SWITCH: &str = "--status";
/// The manager's bus name, object path and interface.
pub const SERVICES_NAME: &str = "org.warpine.Services";
pub const SERVICES_PATH: &str = "/org/warpine/Services";
/// The error of a call naming no service.
pub const UNKNOWN_ERROR: &str = "org::warpine::Services::Unknown";
/// The lock that keeps one manager a session, and the mark of a session
/// whose services were started, in the services directory.
const LOCK_NAME: &str = "services.lock";
const STARTED_MARK: &str = "services.started";
/// The log, in `$XDG_STATE_HOME/warpine`.
const LOG_NAME: &str = "services.log";
/// How long the manager stays with nothing to do.
const IDLE_EXIT: Duration = Duration::from_secs(10);
/// How often, and how far apart, a `--start` that no manager answered
/// tries the lock again (an ending manager lets it go within a tick).
const LOCK_TRIES: u32 = 30;
const LOCK_RETRY: Duration = Duration::from_millis(100);
/// How often its loop looks around when nothing happens.
const TICK: Duration = Duration::from_millis(500);
/// The most service files read.
const MAX_SERVICES: usize = 64;
/// The largest service file read.
const MAX_SVC_FILE: usize = 16 * 1024;
/// How long a `--start` waits for the running manager's answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

/// `off`: programs start no service manager with the session.
pub const SERVICES_ENV: &str = "WARPINE_SERVICES";

/// Whether the session of services directory `dir` had its session
/// services started (its manager's mark).
pub fn session_started(dir: &Path) -> bool {
    dir.join(STARTED_MARK).exists()
}

/// Start `warpine --services <dir>` for the session, in the session's
/// environment without a parent's variables; reaped by a thread of ours
/// while this process lives. `runs`: the service this process itself is.
pub fn spawn_manager(dir: &Path, runs: Option<&str>) {
    use std::process::Stdio;
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(session) = crate::loader::npipe::session_of_services_dir(dir) else { return };
    let mut cmd = std::process::Command::new(exe);
    for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
    // Started by a Warpine process, whose seccomp filter, if it has one, the
    // manager and its services inherit (ADR-0169 addendum).
    cmd.env(crate::namespace::STARTED_CONFINED_ENV, "1");
    crate::settings::pass_to_child(&mut cmd);
    crate::settings::start::without_run_only(&mut cmd);
    cmd.arg(SERVICES_SWITCH).arg(dir).env(crate::loader::npipe::PIPE_DIR_ENV, &session)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(name) = runs { cmd.arg(RUNS_SWITCH).arg(name).arg(std::process::id().to_string()); }
    match cmd.spawn() {
        Ok(mut child) => { let _ = std::thread::Builder::new().name("services-reaper".into()).spawn(move || { let _ = child.wait(); }); }
        Err(e) => log::warn!("[services] the service manager did not start: {e}"),
    }
}

/// The services the session has: the `.SVC` files (by name, at most
/// [`MAX_SERVICES`], each through `drives`), then the `RUN=` lines; one
/// that cannot be read or parsed is logged and left out.
pub fn load_services(drives: &mut crate::loader::vfs::DriveManager, log: &mut dyn FnMut(&str)) -> Vec<Service> {
    use crate::loader::vfs::FileAttribute;
    let mut names = Vec::new();
    if let Ok((handle, first)) = drives.find_first(&format!("{}\\*.{}", svc::SERVICES_DIR, svc::SVC_EXTENSION), FileAttribute::NORMAL, 1) {
        let mut entry = Some(first);
        while let Some(e) = entry.take() {
            if names.len() < MAX_SERVICES { names.push(e.name); }
            entry = drives.find_next(handle).ok();
        }
        let _ = drives.find_close(handle);
    }
    names.sort();
    let mut services: Vec<Service> = names.iter().filter_map(|file| {
        let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s);
        let text = drives.read_whole_file(&format!("{}\\{file}", svc::SERVICES_DIR), MAX_SVC_FILE).ok()?;
        match svc::parse(stem, &String::from_utf8_lossy(&text)) {
            Ok(s) => Some(s),
            Err(e) => { log(&format!("{file}: {e}")); None }
        }
    }).collect();
    let config = crate::loader::config_sys::load(drives);
    services.extend(svc::run_services(&config.run));
    services.extend(package_services(drives, log));
    one_per_name(services, log)
}

/// The services the packages installed in `C:\WARPINE\APPS` declare
/// (ADR-0186 decision 5): installed with their `.WAP`, gone with it, each
/// read through the drive.
fn package_services(drives: &mut crate::loader::vfs::DriveManager, log: &mut dyn FnMut(&str)) -> Vec<Service> {
    let max = crate::wap::zip::MAX_TOTAL_SIZE as usize;
    let mut packages = Vec::new();
    for file in crate::bus::launcher::package_files(drives) {
        let path = format!("{}\\{file}", crate::bus::launcher::APPS_DIR);
        let Ok(data) = drives.read_whole_file(&path, max) else { continue };
        match crate::loader::vfs_package::manifest_of(data) {
            Ok(m) => packages.push((path, m)),
            Err(e) => log(&format!("{file}: {e}")),
        }
    }
    // Of two versions the newer one's: the older does not start (ADR-0232).
    crate::package_update::newest_of_each(packages).iter()
        .flat_map(|(path, m)| m.services.iter().map(move |d| svc::from_package(path, &m.id, d))).collect()
}

/// One service a name (code review 2026-12-11): a host that tells case
/// apart lets `web.svc` and `WEB.SVC` both be; the first is kept, the
/// others logged and left out.
fn one_per_name(mut services: Vec<Service>, log: &mut dyn FnMut(&str)) -> Vec<Service> {
    let mut seen = std::collections::HashSet::new();
    services.retain(|s| {
        let fresh = seen.insert(s.name.to_ascii_uppercase());
        if !fresh { log(&format!("{}: a second service of that name, left out", s.name)); }
        fresh
    });
    services
}

/// The service that provides bus name `name`, if any.
pub fn provider_of<'a>(services: &'a [Service], name: &str) -> Option<&'a Service> {
    services.iter().find(|s| s.provides.iter().any(|p| p == name))
}

/// Whether the session has a service to start with it.
pub fn has_session_services(services: &[Service]) -> bool {
    services.iter().any(|s| s.start == Start::Session)
}

/// The session service that program `path` started with `args` is: its
/// program and its arguments, letter case aside.
pub fn service_run_as<'a>(services: &'a [Service], path: &str, args: &[&str]) -> Option<&'a str> {
    let given = args.iter().flat_map(|a| a.split_whitespace());
    services.iter().find(|s| s.start == Start::Session && s.package.is_none() && s.program.eq_ignore_ascii_case(path)
                             && s.arguments.split_whitespace().map(str::to_ascii_uppercase).eq(given.clone().map(str::to_ascii_uppercase)))
        .map(|s| s.name.as_str())
}

/// How long the end of a process that is no child waits to be told: it is
/// known once its parent has reaped it.
const REAPED_WAIT: Duration = Duration::from_secs(1);

/// How the process ended, which has: `Unknown` on a kernel that does not
/// tell anyone but its parent.
fn end_of(process: &ProcessHandle) -> Ended {
    let deadline = Instant::now() + REAPED_WAIT;
    loop {
        if let Some(s) = process.exit_status() { return s.code().map_or(Ended::Killed, |c| Ended::Code(c as u32)); }
        if Instant::now() >= deadline { return Ended::Unknown; }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A service's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Stopped,
    Running,
    /// Waiting to start again.
    Restarting,
    /// Given up on (its restart limit), or it could not start.
    Failed,
}

impl State {
    fn word(self) -> &'static str {
        match self { State::Stopped => "stopped", State::Running => "running", State::Restarting => "restarting", State::Failed => "failed" }
    }
}

struct Unit {
    svc: Service,
    state: State,
    /// The running program, by pidfd: a stop reaches it, never a process
    /// that reused its pid after it ended (code review 2026-12-11).
    process: Option<ProcessHandle>,
    /// The same, for the record.
    identity: Option<Identity>,
    /// Bumped at each start, so a late end of an earlier run is told apart.
    generation: u64,
    started_at: Option<Instant>,
    starts: Starts,
    restart_at: Option<Instant>,
    /// It is not started again when it ends: `Stop` asked for its end, or a
    /// program started from outside is it.
    stopping: bool,
}

impl Unit {
    fn new(svc: Service) -> Unit {
        Unit { svc, state: State::Stopped, process: None, identity: None, generation: 0, started_at: None,
               starts: Starts::default(), restart_at: None, stopping: false }
    }
}

/// What the manager's loop is told.
enum Event {
    Ended { index: usize, generation: u64, how: Ended },
    /// A call, and the link it came by: its answer goes there, never to
    /// a later broker.
    Call(std::sync::Arc<BusLink>, Delivery),
    /// The bus is gone.
    BusLost,
}

/// The manager of services directory `dir` (session directory `session`);
/// the process's exit code. With `start`, that service too.
pub fn run(dir: &Path, session: &Path, start: Option<&str>, runs: Option<(&str, u32)>) -> i32 {
    // Made (private) when it is not there yet: a program starts the
    // manager without making it.
    if let Err(e) = crate::loader::npipe::ensure_services_dir(session) {
        log::warn!("[services] no services directory: {e}");
        return 1;
    }
    // Another manager runs: it is asked. One that does not answer may be
    // ending after its idle time, its lock not yet let go: the lock is
    // tried again for a while (code review 2026-12-11: such a start was
    // lost).
    let mut tries = 0;
    let _lock = loop {
        if let Some(lock) = take_lock(dir) { break lock; }
        let Some(name) = start else { return 0 };
        // One that dies while it is asked answers nothing: this one may
        // take its place.
        if let Some(d) = ask(dir, "Start", name).filter(|d| d.error != crate::bus::broker::ERROR_NO_REPLY) {
            return if d.kind == Kind::Reply && d.args.body == [1] { 0 } else { 1 };
        }
        tries += 1;
        if tries >= LOCK_TRIES { return 1; }
        std::thread::sleep(LOCK_RETRY);
    };
    let mut log = Log::open();
    let mut drives = drive_c();
    let services = load_services(&mut drives, &mut |m| log.line(m));
    let Ok(exe) = std::env::current_exe() else { return 1 };
    let (tx, rx) = mpsc::channel();
    let mut m = Manager {
        units: services.into_iter().map(Unit::new).collect(),
        drives, exe, session: session.to_path_buf(), tx, log, link: None, rejoin: Rejoin::default(), kept: None,
    };
    m.keep_on_bus();
    if let Some(left) = Record::load(dir) { m.take_on(&left.services); }
    // The program from outside that is a service is looked after as one,
    // but not started again: whoever started it sees its end.
    if let Some((name, pid)) = runs && let Some(p) = record::identity_of(pid) {
        m.take_on(&[Entry { name: name.to_string(), process: Some(p), last: true }]);
    }
    let mark = dir.join(STARTED_MARK);
    if !mark.exists() {
        let wanted: Vec<usize> = (0..m.units.len()).filter(|&i| m.units[i].svc.start == Start::Session).collect();
        // Also when it has ended already.
        let runs = runs.and_then(|(name, _)| m.index(name));
        m.start_with_needs(&wanted, runs);
        let _ = record::write_new(&mark, b"");
    }
    if let Some(name) = start {
        let name = name.to_ascii_uppercase();
        match m.index(&name) {
            Some(i) => { m.start_with_needs(&[i], None); }
            None => m.log.line(&format!("{name}: no such service")),
        }
    }
    let mut last_activity = Instant::now();
    loop {
        match rx.recv_timeout(TICK) {
            Ok(Event::Ended { index, generation, how }) => {
                m.ended(index, generation, how);
                last_activity = Instant::now();
            }
            Ok(Event::Call(link, d)) => {
                m.answer(&link, &d);
                last_activity = Instant::now();
            }
            Ok(Event::BusLost) => m.log.line("the bus is gone"),
            Err(_) => {}
        }
        m.keep_on_bus();
        m.restart_due();
        m.record();
        let busy = m.units.iter().any(|u| matches!(u.state, State::Running | State::Restarting));
        if !busy && last_activity.elapsed() >= IDLE_EXIT { return 0; }
    }
}

struct Manager {
    units: Vec<Unit>,
    drives: crate::loader::vfs::DriveManager,
    exe: PathBuf,
    session: PathBuf,
    tx: mpsc::Sender<Event>,
    log: Log,
    link: Option<std::sync::Arc<BusLink>>,
    rejoin: Rejoin,
    /// The services of the record as it was kept last.
    kept: Option<Vec<Entry>>,
}

impl Manager {
    fn index(&self, name: &str) -> Option<usize> {
        self.units.iter().position(|u| u.svc.name.eq_ignore_ascii_case(name))
    }

    /// Be on the bus: go back on it when it was lost (ADR-0223).
    fn keep_on_bus(&mut self) {
        if self.link.as_ref().is_some_and(|l| !l.lost()) { return; }
        self.link = None;
        if !self.rejoin.due(Instant::now()) { return; }
        self.link = self.join_bus();
        let now = Instant::now();
        if self.link.is_some() { self.rejoin.joined(now) } else { self.rejoin.wait(now) }
    }

    /// Own `org.warpine.Services` and hand the calls delivered to the loop.
    fn join_bus(&mut self) -> Option<std::sync::Arc<BusLink>> {
        let dir = crate::loader::npipe::services_dir(&self.session);
        let link = match BusLink::open(&dir, None) {
            Ok(l) => l,
            Err(e) => { self.log.line(&format!("no bus: {e}")); return None; }
        };
        if link.request(|serial| ClientMsg::RequestName { serial, name: SERVICES_NAME.into() }) != Outcome::Done(proto::DONE_OK) {
            self.log.line("the bus name org.warpine.Services is taken");
            return None;
        }
        let (reader, tx) = (std::sync::Arc::clone(&link), self.tx.clone());
        let spawned = std::thread::Builder::new().name("services-bus".into()).spawn(move || {
            while !reader.lost() {
                if let Some(d) = reader.receive(TICK, &crate::bus::client::never)
                    && d.kind == Kind::Call && tx.send(Event::Call(std::sync::Arc::clone(&reader), d)).is_err() { return; }
            }
            let _ = tx.send(Event::BusLost);
        });
        spawned.ok().map(|_| link)
    }

    /// Keep the record of what runs and what waits to start again, when it
    /// changed.
    fn record(&mut self) {
        let services: Vec<Entry> = self.units.iter().filter_map(|u| match u.state {
            State::Running => u.identity.map(|p| Entry { name: u.svc.name.clone(), process: Some(p), last: u.stopping }),
            State::Restarting => Some(Entry { name: u.svc.name.clone(), process: None, last: false }),
            State::Stopped | State::Failed => None,
        }).collect();
        if self.kept.as_ref() == Some(&services) { return; }
        let Some(manager) = record::identity_of(std::process::id()) else { return };
        let record = Record { manager, services };
        match record.save(&crate::loader::npipe::services_dir(&self.session)) {
            Ok(()) => self.kept = Some(record.services),
            Err(e) => log::warn!("[services] what runs is not recorded: {e}"),
        }
    }

    /// Take on services this manager did not start: what one that died
    /// left, those that run and what their policy says of those that do not
    /// any more, or a program from outside that is one.
    fn take_on(&mut self, services: &[Entry]) {
        let now = Instant::now();
        for e in services {
            let Some(i) = self.index(&e.name) else {
                self.log.line(&format!("{}: left by the manager before, and no service any more", e.name));
                continue;
            };
            let unit = &mut self.units[i];
            if unit.state == State::Running { continue; }
            let Some(p) = e.process else {
                (unit.state, unit.restart_at) = (State::Restarting, Some(now));
                continue;
            };
            unit.generation += 1;
            (unit.state, unit.started_at, unit.restart_at, unit.stopping) = (State::Running, Some(now), None, e.last);
            // Opened first, then looked at: the pidfd is that process's
            // when it is the one recorded still.
            let handles = ProcessHandle::open(p.pid).zip(ProcessHandle::open(p.pid)).filter(|_| record::runs(p));
            let Some((process, watched)) = handles else {
                let generation = unit.generation;
                self.ended(i, generation, Ended::Unknown);
                continue;
            };
            (unit.process, unit.identity) = (Some(process), Some(p));
            let (tx, generation) = (self.tx.clone(), unit.generation);
            let waiter = std::thread::Builder::new().name("services-waiter".into()).spawn(move || {
                // Whole hours, as `wait_exit` takes a bound; a signal
                // number 0 asks whether it is there.
                while !watched.wait_exit(Duration::from_secs(3600)) && watched.send(0) {}
                let _ = tx.send(Event::Ended { index: i, generation, how: end_of(&watched) });
            });
            if waiter.is_err() { self.log.line(&format!("{}: no thread to wait for it", e.name)); }
            self.log.line(&format!("{}: taken on (pid {})", e.name, p.pid));
        }
    }

    /// Start the services `wanted` and those they need, in order, `but` one
    /// that runs outside the manager.
    fn start_with_needs(&mut self, wanted: &[usize], but: Option<usize>) -> bool {
        let all: Vec<Service> = self.units.iter().map(|u| u.svc.clone()).collect();
        match plan::start_order(&all, wanted) {
            Ok(order) => {
                for i in order {
                    if but != Some(i) && self.units[i].state != State::Running { self.start(i); }
                }
                true
            }
            Err(cycle) => {
                self.log.line(&format!("not started: its services name each other in `after`: {}", cycle.join(", ")));
                false
            }
        }
    }

    /// Start service `i`'s program.
    fn start(&mut self, i: usize) {
        let now = Instant::now();
        let svc = self.units[i].svc.clone();
        // A package's service runs its package (`warpine X.WAP`, its program
        // named in the environment), so it is confined as the package is
        // (ADR-0186 decision 5).
        let file = svc.package.as_deref().unwrap_or(&svc.program);
        let host = self.drives.resolve_to_host_path(file).filter(|p| p.is_file());
        let Some(host) = host else {
            self.log.line(&format!("{}: {file} is not on drive C", svc.name));
            self.units[i].state = State::Failed;
            return;
        };
        let mut cmd = std::process::Command::new(&self.exe);
        cmd.arg(crate::settings::start::END_OF_OPTIONS).arg(&host);
        for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
        // A service has no screen: a text program opens no window.
        crate::text_screen::streams_for(&mut cmd);
        if svc.package.is_some() { cmd.env(crate::loader::inherit::PACKAGE_PROGRAM_ENV, &svc.program); }
        cmd.env(crate::loader::inherit::ARG0_ENV, crate::loader::inherit::escape(file.as_bytes()))
            .env(crate::loader::inherit::ARGS_ENV, crate::loader::inherit::escape(svc.arguments.as_bytes()))
            .env(crate::loader::npipe::PIPE_DIR_ENV, &self.session)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let unit = &mut self.units[i];
        unit.generation += 1;
        unit.starts.started(now);
        unit.restart_at = None;
        unit.stopping = false;
        match cmd.spawn() {
            Ok(mut child) => {
                unit.state = State::Running;
                let pid = child.id();
                // Taken before the reaper may reap it, so the pid is its.
                unit.process = ProcessHandle::open(pid);
                unit.identity = record::identity_of(pid);
                unit.started_at = Some(now);
                let (tx, generation) = (self.tx.clone(), unit.generation);
                let reaper = std::thread::Builder::new().name("services-reaper".into()).spawn(move || {
                    let how = match child.wait() {
                        Ok(s) => s.code().map_or(Ended::Killed, |c| Ended::Code(c as u32)),
                        Err(_) => Ended::Killed,
                    };
                    let _ = tx.send(Event::Ended { index: i, generation, how });
                });
                if reaper.is_err() { self.log.line(&format!("{}: no thread to wait for it", svc.name)); }
                self.log.line(&format!("{}: started {} (pid {})", svc.name, svc.program, pid));
                self.record();
                self.signal("Started", &svc.name, None);
            }
            Err(e) => {
                unit.state = State::Failed;
                self.log.line(&format!("{}: cannot start {}: {e}", svc.name, svc.program));
            }
        }
    }

    /// Service `i`'s run `generation` ended `how`.
    fn ended(&mut self, i: usize, generation: u64, how: Ended) {
        let now = Instant::now();
        let Some(unit) = self.units.get_mut(i) else { return };
        if unit.generation != generation || unit.state != State::Running { return; }
        unit.process = None;
        unit.identity = None;
        let ran = unit.started_at.map_or(Duration::ZERO, |t| now.duration_since(t));
        let code = match how { Ended::Code(c) => c, Ended::Killed | Ended::Unknown => u32::MAX };
        let name = unit.svc.name.clone();
        let next = if unit.stopping { Next::Stay } else { unit.starts.next(&unit.svc, how, ran, now) };
        unit.state = match next {
            Next::RestartAfter(wait) => { unit.restart_at = Some(now + wait); State::Restarting }
            Next::Stay => State::Stopped,
            Next::GiveUp => State::Failed,
        };
        let what = match next {
            Next::RestartAfter(wait) => format!("restarting in {} s", wait.as_secs()),
            Next::Stay => "stopped".into(),
            Next::GiveUp => format!("failed: started {} times within a minute", unit.svc.restart_limit),
        };
        let how_text = match how { Ended::Code(c) => format!("exit code {c}"), Ended::Killed => "killed".into(), Ended::Unknown => "how is not known".into() };
        self.log.line(&format!("{name}: ended ({how_text}); {what}"));
        self.signal("Stopped", &name, Some(code));
    }

    /// Start the services whose wait to restart is over.
    fn restart_due(&mut self) {
        let now = Instant::now();
        let due: Vec<usize> = (0..self.units.len())
            .filter(|&i| self.units[i].state == State::Restarting && self.units[i].restart_at.is_some_and(|t| t <= now))
            .collect();
        for i in due { self.start(i); }
    }

    /// Answer a call of `org.warpine.Services`.
    fn answer(&mut self, link: &BusLink, d: &Delivery) {
        let reply = |args: Args| { link.send(&ClientMsg::Reply { call: d.serial, args }); };
        let unknown = |name: &str| {
            link.send(&ClientMsg::Error { call: d.serial, name: UNKNOWN_ERROR.into(), text: format!("no service {name}") });
        };
        // A package may ask only after its own services (none yet): the
        // manager is Warpine's, its callers outside packages.
        if !d.package.is_empty() {
            link.send(&ClientMsg::Error { call: d.serial, name: "org::warpine::Services::Denied".into(),
                                          text: "packages may not manage services".into() });
            return;
        }
        match d.member.as_str() {
            "List" => {
                let names: Vec<String> = self.units.iter().map(|u| u.svc.name.clone()).collect();
                reply(strings_value(&names));
            }
            "Start" | "Stop" | "Status" => {
                let Some(name) = name_arg(&d.member, &d.args) else {
                    link.send(&ClientMsg::Error { call: d.serial, name: "org::warpine::Services::BadArguments".into(),
                                                  text: "expected a service's name".into() });
                    return;
                };
                let Some(i) = self.index(&name) else { return unknown(&name) };
                match d.member.as_str() {
                    "Start" => {
                        let ok = self.units[i].state == State::Running || self.start_with_needs(&[i], None);
                        reply(bool_value(ok && self.units[i].state == State::Running));
                    }
                    "Stop" => {
                        let unit = &mut self.units[i];
                        let stopped = match &unit.process {
                            Some(process) if unit.state == State::Running => {
                                unit.stopping = true;
                                process.send(libc::SIGTERM)
                            }
                            _ => {
                                if unit.state == State::Restarting { unit.state = State::Stopped; unit.restart_at = None; }
                                false
                            }
                        };
                        reply(bool_value(stopped));
                    }
                    _ => reply(string_value(self.units[i].state.word())),
                }
            }
            _ => {
                link.send(&ClientMsg::Error { call: d.serial, name: "org::warpine::Services::NoSuchMethod".into(),
                                              text: format!("no method {}", d.member) });
            }
        }
    }

    /// Emit `Started(name)` or `Stopped(name, code)`.
    fn signal(&self, member: &str, name: &str, code: Option<u32>) {
        let Some(link) = &self.link else { return };
        let mut members = vec![("name".to_string(), Type::String(0))];
        let mut w = CdrWriter::default();
        w.string(name.as_bytes());
        if let Some(c) = code {
            members.push(("code".to_string(), Type::ULong));
            w.u32(c);
        }
        let mut signature = Vec::new();
        encode_type(&Type::Struct(member.into(), members), &mut signature);
        link.send(&ClientMsg::Emit { path: SERVICES_PATH.into(), interface: SERVICES_NAME.into(), member: member.into(),
                                     args: Args { signature, body: w.bytes } });
    }
}

/// The service name a `Start` / `Stop` / `Status` call carries: a struct
/// named after the method with one string, as the IDL's skeletons send it.
fn name_arg(member: &str, args: &Args) -> Option<String> {
    match decode_type(&args.signature)? {
        Type::Struct(n, members) if n == member && members.len() == 1 && members[0].1 == Type::String(0) => {}
        _ => return None,
    }
    let name = CdrReader::new(&args.body).string()?;
    std::str::from_utf8(name).ok().map(str::to_string)
}

/// The arguments of a `Start` / `Stop` / `Status` call for `name`.
pub fn name_args(member: &str, name: &str) -> Args {
    let mut w = CdrWriter::default();
    w.string(name.as_bytes());
    let mut signature = Vec::new();
    encode_type(&Type::Struct(member.into(), vec![("name".into(), Type::String(0))]), &mut signature);
    Args { signature, body: w.bytes }
}

fn bool_value(v: bool) -> Args {
    let mut signature = Vec::new();
    encode_type(&Type::Boolean, &mut signature);
    Args { signature, body: vec![u8::from(v)] }
}

fn string_value(v: &str) -> Args {
    let mut signature = Vec::new();
    encode_type(&Type::String(0), &mut signature);
    let mut w = CdrWriter::default();
    w.string(v.as_bytes());
    Args { signature, body: w.bytes }
}

fn strings_value(v: &[String]) -> Args {
    let mut signature = Vec::new();
    encode_type(&Type::Sequence(Box::new(Type::String(0)), 0), &mut signature);
    let mut w = CdrWriter::default();
    w.u32(v.len() as u32);
    for s in v { w.string(s.as_bytes()); }
    Args { signature, body: w.bytes }
}

/// `warpine --services DIR --status NAME`: print the state the running
/// manager gives (`NAME: running`); the exit code (1: no manager, or no
/// such service).
pub fn print_status(dir: &Path, name: &str) -> i32 {
    match ask(dir, "Status", name) {
        Some(d) if d.kind == Kind::Reply => {
            let state = CdrReader::new(&d.args.body).string().map(|s| String::from_utf8_lossy(s).into_owned());
            println!("{}: {}", name.to_ascii_uppercase(), state.as_deref().unwrap_or("?"));
            0
        }
        Some(d) => { eprintln!("{name}: {}", d.error); 1 }
        None => { eprintln!("no service manager answers"); 1 }
    }
}

/// Call `member(name)` of the manager that runs; its answer.
fn ask(dir: &Path, member: &str, name: &str) -> Option<Delivery> {
    let link = BusLink::open(dir, None).ok()?;
    let to = Target::new(SERVICES_NAME, SERVICES_PATH, SERVICES_NAME, member);
    match link.call(&to, name_args(member, name), CALL_TIMEOUT, &crate::bus::client::never) {
        Outcome::Answer(d) => Some(d),
        _ => None,
    }
}

/// The manager's lock in `dir`, held while it runs; `None` when another
/// holds it.
fn take_lock(dir: &Path) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(dir.join(LOCK_NAME)).ok()?;
    // SAFETY: flock on a descriptor this function owns.
    (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(f)
}

/// A drive manager with the session's drive C (`C:\WARPINE\SERVICES`,
/// `CONFIG.SYS`, the programs).
fn drive_c() -> crate::loader::vfs::DriveManager {
    let path = crate::loader::vfs::DriveManager::default_drive_c_path();
    let mut drives = crate::loader::vfs::DriveManager::with_drive_c(path.clone());
    match crate::loader::vfs_hostdir::HostDirBackend::new(path) {
        Ok(backend) => drives.mount(2, Box::new(backend)),
        Err(e) => log::warn!("[services] no drive C: {e}"),
    }
    drives
}

/// The manager's log: lines with the time, appended.
struct Log {
    file: Option<std::fs::File>,
}

impl Log {
    fn open() -> Log {
        let dir = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
            .map(|d| d.join("warpine"));
        let file = dir.and_then(|d| {
            std::fs::create_dir_all(&d).ok()?;
            std::fs::OpenOptions::new().create(true).append(true).open(d.join(LOG_NAME)).ok()
        });
        Log { file }
    }

    fn line(&mut self, text: &str) {
        use std::io::Write;
        log::info!("[services] {text}");
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        if let Some(f) = &mut self.file { let _ = writeln!(f, "{secs} {text}"); }
    }
}

/// The manager's state of each service, for tests: (name, state word).
#[cfg(test)]
fn states(m: &Manager) -> std::collections::HashMap<String, &'static str> {
    m.units.iter().map(|u| (u.svc.name.clone(), u.state.word())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package installed in C:\\WARPINE\\APPS brings the services its
    /// manifest declares (format 3, ADR-0186 decision 5): named under its
    /// ID, run from its `.WAP`, their `after` its own; a package that is not
    /// one is logged and skipped; gone with the file.
    #[test]
    fn installed_packages_bring_their_services() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("WARPINE/APPS");
        std::fs::create_dir_all(&apps).unwrap();
        let manifest = "[package]\nformat = \"3\"\nid = \"org.example.app\"\nname = \"N\"\nversion = \"1\"\nprogram = \"P.EXE\"\n\
            [service-sync]\nprogram = 'BIN\\SYNC.EXE'\nstart = \"session\"\nafter = [\"index\"]\n\
            [service-index]\nprogram = \"IDX.EXE\"\n";
        let files = vec![("WAP.TOML".to_string(), manifest.as_bytes().to_vec()), ("P.EXE".to_string(), b"LX".to_vec())];
        std::fs::write(apps.join("APP.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        std::fs::write(apps.join("BAD.WAP"), b"not a package").unwrap();
        let mut drives = crate::loader::vfs::DriveManager::with_drive_c(dir.path().to_path_buf());
        drives.mount(2, Box::new(crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let mut logged = Vec::new();
        let services = load_services(&mut drives, &mut |m| logged.push(m.to_string()));
        let sync = services.iter().find(|s| s.name == "org.example.app:SYNC").expect("SYNC");
        assert_eq!((sync.package.as_deref(), sync.program.as_str(), sync.start), (Some("C:\\WARPINE\\APPS\\APP.WAP"), "BIN\\SYNC.EXE", Start::Session));
        assert_eq!(sync.after, ["org.example.app:INDEX"]);
        assert!(has_session_services(&services));
        let index = services.iter().position(|s| s.name == "org.example.app:INDEX").expect("INDEX");
        let sync_at = services.iter().position(|s| s.name == "org.example.app:SYNC").unwrap();
        assert_eq!(plan::start_order(&services, &[sync_at]).unwrap(), [index, sync_at], "its own `after` first");
        assert!(logged.iter().any(|l| l.starts_with("BAD.WAP")), "{logged:?}");
        // Of two versions the newer one's: the older does not start (ADR-0232).
        let newer = vec![("WAP.TOML".to_string(), manifest.replace("version = \"1\"", "version = \"1.1\"").into_bytes()), ("P.EXE".to_string(), b"LX".to_vec())];
        std::fs::write(apps.join("NEW.WAP"), crate::wap::zip::write(&newer).unwrap()).unwrap();
        let from: Vec<_> = load_services(&mut drives, &mut |_| {}).into_iter().filter_map(|s| s.package).collect();
        assert_eq!(from, ["C:\\WARPINE\\APPS\\NEW.WAP"; 2]);
        std::fs::remove_file(apps.join("NEW.WAP")).unwrap();
        std::fs::remove_file(apps.join("APP.WAP")).unwrap();
        assert!(load_services(&mut drives, &mut |_| {}).iter().all(|s| s.package.is_none()), "gone with its file");
    }

    /// Call arguments round-trip, and only the one shape is taken.
    #[test]
    fn call_arguments_are_a_struct_with_the_name() {
        assert_eq!(name_arg("Start", &name_args("Start", "WEB")).as_deref(), Some("WEB"));
        assert_eq!(name_arg("Stop", &name_args("Start", "WEB")), None, "named after another method");
        assert_eq!(name_arg("Start", &Args::none()), None);
        assert!(bool_value(true).well_formed() && string_value("running").well_formed());
        assert!(strings_value(&["A".into(), "B".into()]).well_formed());
    }

    /// Services are read from drive C: the files, a bad one left out, the
    /// `RUN=` lines after them; providers by bus name.
    #[test]
    fn services_are_read_through_drive_c() {
        let dir = tempfile::tempdir().unwrap();
        let svcs = dir.path().join("WARPINE/SERVICES");
        std::fs::create_dir_all(&svcs).unwrap();
        std::fs::write(svcs.join("WEB.SVC"), "[service]\nprogram = 'C:\\WEB.EXE'\nstart = \"session\"\nprovides = [\"org.example.Web\"]\n").unwrap();
        std::fs::write(svcs.join("BAD.SVC"), "[service]\nprogram = 'nowhere'\n").unwrap();
        std::fs::write(dir.path().join("CONFIG.SYS"), "RUN=C:\\TOOLS\\DAEMON.EXE -q\r\n").unwrap();
        let mut drives = crate::loader::vfs::DriveManager::with_drive_c(dir.path().to_path_buf());
        drives.mount(2, Box::new(crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let mut logged = Vec::new();
        let services = load_services(&mut drives, &mut |m| logged.push(m.to_string()));
        let names: Vec<&str> = services.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["WEB", "RUN-1"]);
        assert!(logged.iter().any(|l| l.starts_with("BAD.SVC")), "{logged:?}");
        assert!(has_session_services(&services));
        assert_eq!(provider_of(&services, "org.example.Web").map(|s| s.name.as_str()), Some("WEB"));
        assert!(provider_of(&services, "org.example.Other").is_none());
    }

    /// A manager runs its services: a session service started, one that
    /// Two services of one name (case aside): the first is kept; a file
    /// cannot take a `RUN=` line's name.
    #[test]
    fn a_name_is_one_service() {
        let a = svc::parse("WEB", "[service]\nprogram = 'C:\\A.EXE'\n").unwrap();
        let b = svc::parse("web", "[service]\nprogram = 'C:\\B.EXE'\n").unwrap();
        let mut logged = Vec::new();
        let kept = one_per_name(vec![a, b], &mut |m| logged.push(m.to_string()));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].program, "C:\\A.EXE");
        assert_eq!(logged.len(), 1);
        assert!(svc::parse("RUN-1", "[service]\nprogram = 'C:\\A.EXE'\n").is_err());
        assert!(svc::parse("run-x", "[service]\nprogram = 'C:\\A.EXE'\n").is_err());
    }

    /// fails restarted by its policy until its limit, a stop asked for.
    #[test]
    fn a_failing_service_is_restarted_until_its_limit() {
        let (tx, rx) = mpsc::channel();
        let mut svc = svc::parse("FLAKY", "[service]\nprogram = 'C:\\F.EXE'\nrestart = \"on-failure\"\nrestart-limit = \"2\"\n").unwrap();
        svc.start = Start::Session;
        let mut m = Manager {
            units: vec![Unit { state: State::Running, generation: 1, started_at: Some(Instant::now()), ..Unit::new(svc) }],
            drives: crate::loader::vfs::DriveManager::with_drive_c(PathBuf::from("/nonexistent")),
            exe: PathBuf::from("/nonexistent"), session: PathBuf::from("/nonexistent"), tx, log: Log { file: None }, link: None, rejoin: Rejoin::default(), kept: None,
        };
        m.units[0].starts.started(Instant::now());
        m.ended(0, 1, Ended::Code(3));
        assert_eq!(states(&m)["FLAKY"], "restarting");
        m.ended(0, 1, Ended::Code(3));
        assert_eq!(states(&m)["FLAKY"], "restarting", "a stale end changes nothing");
        // Its restart: the program is not on drive C here, so it fails to start.
        m.units[0].restart_at = Some(Instant::now());
        m.restart_due();
        assert_eq!(states(&m)["FLAKY"], "failed");
        drop(rx);
    }

    /// A program with a session service's own command line is that service;
    /// one with other arguments (`WPSHELL /Q`), or a service nothing starts
    /// with the session, is not.
    #[test]
    fn a_program_from_outside_can_be_a_session_service() {
        let shell = svc::parse("WPSHELL", include_str!("../../apps/wpshell/WPSHELL.SVC")).unwrap();
        let demand = svc::parse("OTHER", "[service]\nprogram = 'C:\\F.EXE'\n").unwrap();
        let all = [demand, shell];
        let path = "C:\\WARPINE\\SHELL\\WPSHELL.EXE";
        assert_eq!(service_run_as(&all, path, &["/DESKTOP"]), Some("WPSHELL"));
        assert_eq!(service_run_as(&all, &path.to_lowercase(), &["/desktop"]), Some("WPSHELL"));
        assert_eq!(service_run_as(&all, path, &[]), None);
        assert_eq!(service_run_as(&all, path, &["/Q"]), None);
        assert_eq!(service_run_as(&all, "C:\\F.EXE", &[]), None);
    }

    /// What a manager that died left is taken on (ADR-0223): a service that
    /// runs, known when it ends; one that ended meanwhile and one that
    /// waited, started again as their policy says; one with another start
    /// time than the process of its PID is not that process.
    #[test]
    fn the_next_manager_takes_the_services_on() {
        let (tx, rx) = mpsc::channel();
        let unit = |name: &str, restart: &str| Unit::new(svc::parse(name, &format!("[service]\nprogram = 'C:\\F.EXE'\nrestart = \"{restart}\"\n")).unwrap());
        let mut m = Manager {
            units: vec![unit("RUNS", "no"), unit("ENDED", "on-failure"), unit("OTHER", "no"), unit("WAITED", "on-failure"), unit("IDLE", "always")],
            drives: crate::loader::vfs::DriveManager::with_drive_c(PathBuf::from("/nonexistent")),
            exe: PathBuf::from("/nonexistent"), session: PathBuf::from("/nonexistent"), tx, log: Log { file: None }, link: None,
            rejoin: Rejoin::default(), kept: None,
        };
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let runs = record::identity_of(child.id()).unwrap();
        let entry = |name: &str, process| Entry { name: name.into(), process, last: false };
        m.take_on(&[
            entry("RUNS", Some(runs)), entry("ENDED", Some(Identity { pid: u32::MAX, start: 5 })),
            entry("OTHER", Some(Identity { pid: runs.pid, start: runs.start + 1 })), entry("WAITED", None), entry("GONE", Some(runs)),
        ]);
        let s = states(&m);
        assert_eq!((s["RUNS"], s["ENDED"], s["OTHER"], s["WAITED"], s["IDLE"]), ("running", "restarting", "stopped", "restarting", "stopped"));
        assert!(m.units[0].process.as_ref().is_some_and(|p| p.send(libc::SIGKILL)), "a stop reaches it");
        child.wait().unwrap();
        let Ok(Event::Ended { index: 0, generation, how }) = rx.recv_timeout(Duration::from_secs(10)) else { panic!("its end was not told") };
        m.ended(0, generation, how);
        assert_eq!(states(&m)["RUNS"], "stopped");
        assert!(matches!(how, Ended::Killed | Ended::Unknown), "{how:?}: told since Linux 6.15");
        // One not to be started again: `Stop` asked for its end, or it is a
        // program from outside, in place of the start it waited for.
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        m.take_on(&[Entry { name: "WAITED".into(), process: record::identity_of(child.id()), last: true }]);
        assert_eq!(states(&m)["WAITED"], "running");
        child.kill().unwrap();
        child.wait().unwrap();
        let Ok(Event::Ended { index: 3, generation, how }) = rx.recv_timeout(Duration::from_secs(10)) else { panic!("its end was not told") };
        m.ended(3, generation, how);
        assert_eq!(states(&m)["WAITED"], "stopped");
    }
}
