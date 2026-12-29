// SPDX-License-Identifier: GPL-3.0-or-later

//! The input methods' launcher (ADR-0215): `warpine --input-launcher
//! <services dir> [<engine>]`, its standard input the desktop's link. It
//! starts the input service and the engine in use, gives them their links,
//! and starts either again when it ends, at once the first time and after a
//! growing wait when it does not last ([`Rejoin`]).
//!
//! It also knows which input methods the user chose ([`Choice`]), tells the
//! desktop of them, and goes to another when asked: one engine runs at a
//! time, so one alone is told what is typed. With the host's input method in
//! use none runs, and without any engine chosen no service either.
//!
//! It is a process of its own because the service may start nothing, and
//! an engine must not inherit the service's confinement: it needs
//! `/dev/kvm` and confines itself. The launcher reads nothing that is typed.
//! What the desktop asks of it names one of the user's engines or a
//! package's ID, never a file.
//! It ends, and both with it, when the desktop does.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::choice::Choice;
use super::proto::{ChoiceMsg, LaunchMsg};
use crate::desktop::transport::Conn;
use crate::services::plan::Rejoin;

/// `warpine --input-launcher <services dir> [<engine> [engine-output]]`.
pub const LAUNCHER_SWITCH: &str = "--input-launcher";
/// Its last argument when the engine's error output is to be seen.
pub const ENGINE_OUTPUT: &str = "engine-output";
/// How long an engine whose stream ended may take to end by itself: it may
/// have its user's dictionary to write.
const ENGINE_GRACE: Duration = Duration::from_secs(2);

enum Event {
    DesktopGone,
    Asked(ChoiceMsg),
    /// The `n`-th service says its engine is lost.
    EngineLost(u32),
    ServiceGone(u32),
}

/// What the launcher starts, and with what.
pub struct Launcher {
    pub exe: PathBuf,
    pub session: PathBuf,
    /// The input methods, and where the user's choice is read again.
    pub choice: Choice,
    pub reread: Box<dyn Fn() -> Choice + Send>,
    /// Where the engines' packages keep what they learned.
    pub learned: Option<PathBuf>,
    /// Whether the engine's error output is this process's, else nowhere: it
    /// may be what was typed.
    pub engine_output: bool,
}

struct Service { child: Child, link: Arc<Conn> }

/// The engine's process.
enum Engine {
    None,
    Runs(Child),
    /// The user went to another: the service was told to let it go.
    Leaves(Child),
}

impl Launcher {
    /// Until the desktop goes; the process's exit code.
    pub fn run(mut self, desktop: Conn) -> i32 {
        let desktop = Arc::new(desktop);
        let (tx, rx) = channel();
        let (link, asks) = (desktop.clone(), tx.clone());
        let reads = std::thread::Builder::new().name("input-desktop".into()).spawn(move || {
            while let Ok(Some((packet, None))) = link.recv() {
                let Ok(asked) = ChoiceMsg::decode(&packet) else { break };
                if asks.send(Event::Asked(asked)).is_err() { return; }
            }
            let _ = asks.send(Event::DesktopGone);
        });
        if reads.is_err() { return 1; }
        let (mut service, mut engine): (Option<Service>, Engine) = (None, Engine::None);
        let (mut service_tries, mut engine_tries) = (Rejoin::default(), Rejoin::default());
        let mut current = 0;
        let mut number = 0;
        self.tell(&desktop, current, true);
        loop {
            let now = Instant::now();
            let file = self.choice.entries.get(current).and_then(|e| e.file.clone());
            if service.is_none() && file.is_some() && service_tries.due(now) {
                number += 1;
                service = tried("service", self.start_service(number, &desktop, &tx), &mut service_tries, now);
            }
            if let (Some(s), Engine::None, Some(file)) = (&service, &engine, &file) && engine_tries.due(now) {
                engine = tried("engine", self.start_engine(file, &s.link), &mut engine_tries, now).map_or(Engine::None, Engine::Runs);
            }
            let next = match (&service, &engine) {
                _ if file.is_none() => None,
                (None, _) => service_tries.next(),
                (_, Engine::None) => engine_tries.next(),
                _ => None,
            };
            let event = match next {
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(t) => rx.recv_timeout(t.saturating_duration_since(now)),
            };
            match event {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::EngineLost(n)) if n == number => match std::mem::replace(&mut engine, Engine::None) {
                    Engine::None => {}
                    Engine::Runs(e) => end(e, Duration::ZERO),
                    Engine::Leaves(e) => end(e, ENGINE_GRACE),
                },
                Ok(Event::ServiceGone(n)) if n == number => {
                    log::warn!("[input] the input service ended");
                    stop(service.take(), std::mem::replace(&mut engine, Engine::None));
                }
                // Of a service that is gone already.
                Ok(Event::EngineLost(_) | Event::ServiceGone(_)) => {}
                Ok(Event::DesktopGone) | Err(RecvTimeoutError::Disconnected) => {
                    stop(service.take(), engine);
                    return 0;
                }
                Ok(Event::Asked(asked)) => {
                    let before = self.choice.entries.get(current).cloned();
                    let mut again = false;
                    let mut done = None;
                    match asked {
                        ChoiceMsg::Next => current = (current + 1) % self.choice.entries.len(),
                        ChoiceMsg::Use { id } => if let Some(n) = self.choice.entries.iter().position(|e| e.named.id == id) { current = n; },
                        ChoiceMsg::Bar(bar) => {
                            self.choice.bar = bar;
                            // Keeping it may wait for another program.
                            self.tell(&desktop, current, false);
                            super::choice::keep_bar(bar);
                        }
                        ChoiceMsg::Apply { call } => {
                            (self.choice, current) = ((self.reread)(), 0);
                            // A package installed again under its name.
                            again = true;
                            done = Some((call, true));
                        }
                        ChoiceMsg::Clear { call, id } => {
                            // One that runs holds the words in memory, and would write them again.
                            again = before.as_ref().is_some_and(|b| b.named.id == id);
                            if again && let (Engine::Runs(_), Some(s)) = (&engine, &service) {
                                engine = leave(engine, s);
                                if let Engine::Leaves(e) = &mut engine { wait(e, ENGINE_GRACE); }
                            }
                            done = Some((call, self.clear(&id)));
                        }
                        // The desktop's own to hear.
                        ChoiceMsg::Methods(_) | ChoiceMsg::Done { .. } => {}
                    }
                    if again || self.choice.entries.get(current) != before.as_ref() {
                        if let Some(s) = &service { engine = leave(engine, s); }
                        engine_tries = Rejoin::default();
                        self.tell(&desktop, current, true);
                    }
                    if let Some((call, ok)) = done { let _ = desktop.send(&ChoiceMsg::Done { call, ok }.encode(), None); }
                }
            }
        }
    }

    /// Tell the desktop of the input methods. One that is gone is heard of
    /// from its reader.
    fn tell(&self, desktop: &Conn, current: usize, starts: bool) {
        let _ = desktop.send(&ChoiceMsg::Methods(self.choice.methods(current, starts)).encode(), None);
    }

    /// Delete what engine `id` learned; true when nothing is left of it.
    fn clear(&self, id: &str) -> bool {
        let Some(base) = &self.learned else { return false };
        super::learned::clear(base, id).inspect_err(|e| log::warn!("[input] what {id} learned is not deleted: {e}")).is_ok()
    }

    /// Start the `number`-th service and give it and the desktop the ends
    /// of a new link.
    fn start_service(&self, number: u32, desktop: &Conn, tx: &Sender<Event>) -> io::Result<Service> {
        let ((ours, theirs), (up, down)) = (Conn::pair()?, Conn::pair()?);
        let mut cmd = crate::bus::launcher::session_command(&self.exe, &self.session);
        cmd.arg(super::service::SERVICE_SWITCH).stdin(theirs.into_fd()).stderr(Stdio::inherit());
        let mut child = cmd.spawn()?;
        let link = Arc::new(ours);
        let (reads, tx) = (link.clone(), tx.clone());
        let given = std::thread::Builder::new().name("input-service".into()).spawn(move || read_service(number, &reads, &tx)).map(drop)
            .and_then(|()| link.send(&LaunchMsg::Desktop.encode(), Some(down.as_fd())))
            .and_then(|()| desktop.send(&LaunchMsg::Desktop.encode(), Some(up.as_fd())));
        if let Err(e) = given {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(Service { child, link })
    }

    /// Start the engine and give the service its stream. It starts no
    /// program itself (it has the last level of `inherit::MAX_PROCESS_DEPTH`),
    /// so none is left behind, and it ends when this process does, however
    /// that comes.
    fn start_engine(&self, file: &Path, service: &Conn) -> io::Result<Child> {
        let (ours, theirs) = UnixStream::pair()?;
        let mut cmd = super::engine::command(&self.exe, &self.session, file);
        cmd.stdin(OwnedFd::from(theirs.try_clone()?)).stdout(OwnedFd::from(theirs));
        if self.engine_output { cmd.stderr(Stdio::inherit()); }
        let child = crate::loader::pm_startapp::spawn_following(cmd, libc::SIGKILL)?;
        // A service that is gone is noticed by its reader.
        let _ = service.send(&LaunchMsg::Engine.encode(), Some(ours.as_fd()));
        Ok(child)
    }
}

/// Note how a start went.
fn tried<T>(what: &str, started: io::Result<T>, tries: &mut Rejoin, now: Instant) -> Option<T> {
    match started {
        Ok(t) => {
            tries.joined(now);
            Some(t)
        }
        Err(e) => {
            log::warn!("[input] the {what} did not start: {e}");
            tries.wait(now);
            None
        }
    }
}

fn read_service(number: u32, link: &Conn, tx: &Sender<Event>) {
    while let Ok(Some((packet, None))) = link.recv() {
        if LaunchMsg::decode(&packet) != Ok(LaunchMsg::EngineLost) { break; }
        if tx.send(Event::EngineLost(number)).is_err() { return; }
    }
    let _ = tx.send(Event::ServiceGone(number));
}

/// The user goes to another engine: the service lets go of this one, whose
/// stream ends with that, and says so.
fn leave(engine: Engine, service: &Service) -> Engine {
    match engine {
        Engine::Runs(e) => {
            // A service that is gone is heard of from its reader.
            let _ = service.link.send(&LaunchMsg::Drop.encode(), None);
            Engine::Leaves(e)
        }
        other => other,
    }
}

/// End both. The engine's stream ends with the service, and it with that.
fn stop(service: Option<Service>, engine: Engine) {
    if let Some(s) = service { end(s.child, Duration::ZERO); }
    if let Engine::Runs(e) | Engine::Leaves(e) = engine { end(e, ENGINE_GRACE); }
}

/// Whether `child` ends within `grace`.
fn wait(child: &mut Child, grace: Duration) -> bool {
    const STEP: Duration = Duration::from_millis(10);
    let until = Instant::now() + grace;
    loop {
        if !matches!(child.try_wait(), Ok(None)) { return true; }
        if Instant::now() >= until { return false; }
        std::thread::sleep(STEP);
    }
}

/// Wait for `child`, which is killed if it takes longer than `grace`.
fn end(mut child: Child, grace: Duration) {
    if wait(&mut child, grace) { return; }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A launcher whose "warpine" is a shell script: what it starts and in
    /// which order, that a service that ends is replaced with a new link
    /// for the desktop, and that all of it ends with the desktop.
    #[test]
    fn it_starts_both_and_starts_them_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (exe, log) = (dir.path().join("fake"), dir.path().join("log"));
        // The first service ends at once, the second stays until its link ends.
        let script = format!("#!/bin/sh\necho \"$1 $2\" >> {0}\n[ \"$1\" != --input-service ] || [ \"$(grep -c service {0})\" != 1 ] || exit 0\nexec sleep 60\n", log.display());
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (ours, theirs) = Conn::pair().unwrap();
        let launcher = Launcher { exe, session: dir.path().into(), choice: Choice::only(Path::new("/engine.exe")), reread: Box::new(Choice::default), learned: None, engine_output: false };
        let runs = std::thread::spawn(move || launcher.run(theirs));
        let (first, _) = ours.recv().unwrap().unwrap();
        assert!(matches!(ChoiceMsg::decode(&first), Ok(ChoiceMsg::Methods(m)) if m.engine && m.list.len() == 1), "at first the input methods");
        for _ in 0..2 {
            let (packet, fd) = ours.recv().unwrap().unwrap();
            assert_eq!((LaunchMsg::decode(&packet), fd.is_some()), (Ok(LaunchMsg::Desktop), true));
        }
        let until = Instant::now() + Duration::from_secs(20);
        let started = || std::fs::read_to_string(&log).unwrap_or_default();
        while started().lines().filter(|l| *l == "-- /engine.exe").count() < 2 && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
        assert_eq!(started().matches("--input-service").count(), 2, "{}", started());
        drop(ours);
        assert_eq!(runs.join().unwrap(), 0);
    }

    #[test]
    fn one_that_does_not_start_is_tried_later() {
        let (now, mut tries) = (Instant::now(), Rejoin::default());
        assert!(tried::<()>("engine", Err(io::Error::other("no such program")), &mut tries, now).is_none());
        assert!(!tries.due(now) && tries.next().is_some_and(|t| t > now));
        assert!(tried("engine", Ok(()), &mut tries, now).is_some() && tries.next().is_none());
    }
}
