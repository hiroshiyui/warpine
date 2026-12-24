// SPDX-License-Identifier: GPL-3.0-or-later

//! The input methods' launcher (ADR-0215): `warpine --input-launcher
//! <services dir> <engine>`, its standard input the desktop's link. It
//! starts the input service and the engine, gives them their links, and
//! starts either again when it ends, at once the first time and after a
//! growing wait when it does not last ([`Rejoin`]).
//!
//! It is a process of its own because the service may start nothing, and
//! an engine must not inherit the service's confinement: it needs
//! `/dev/kvm` and confines itself. The launcher reads nothing that is typed.
//! It ends, and both with it, when the desktop does.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::proto::LaunchMsg;
use crate::desktop::transport::Conn;
use crate::loader::inherit;
use crate::services::plan::Rejoin;

/// `warpine --input-launcher <services dir> <engine>`.
pub const LAUNCHER_SWITCH: &str = "--input-launcher";
/// Its last argument when the engine's error output is to be seen.
pub const ENGINE_OUTPUT: &str = "engine-output";
/// How long an engine whose stream ended may take to end by itself: it may
/// have its user's dictionary to write.
const ENGINE_GRACE: Duration = Duration::from_secs(2);

enum Event {
    DesktopGone,
    /// The `n`-th service says its engine is lost.
    EngineLost(u32),
    ServiceGone(u32),
}

/// What the launcher starts, and with what.
pub struct Launcher {
    pub exe: PathBuf,
    pub session: PathBuf,
    /// The engine's host file.
    pub engine: PathBuf,
    /// Whether the engine's error output is this process's, else nowhere: it
    /// may be what was typed.
    pub engine_output: bool,
}

struct Service { child: Child, link: Arc<Conn> }

impl Launcher {
    /// Until the desktop goes; the process's exit code.
    pub fn run(&self, desktop: Conn) -> i32 {
        let desktop = Arc::new(desktop);
        let (tx, rx) = channel();
        let (link, gone) = (desktop.clone(), tx.clone());
        // The desktop says nothing here: whatever comes is its end.
        let reads = std::thread::Builder::new().name("input-desktop".into())
            .spawn(move || { let _ = link.recv(); let _ = gone.send(Event::DesktopGone); });
        if reads.is_err() { return 1; }
        let (mut service, mut engine): (Option<Service>, Option<Child>) = (None, None);
        let (mut service_tries, mut engine_tries) = (Rejoin::default(), Rejoin::default());
        let mut number = 0;
        loop {
            let now = Instant::now();
            if service.is_none() && service_tries.due(now) {
                number += 1;
                service = tried("service", self.start_service(number, &desktop, &tx), &mut service_tries, now);
            }
            if let Some(s) = &service && engine.is_none() && engine_tries.due(now) {
                engine = tried("engine", self.start_engine(&s.link), &mut engine_tries, now);
            }
            let next = if service.is_none() { service_tries.next() } else if engine.is_none() { engine_tries.next() } else { None };
            let event = match next {
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(t) => rx.recv_timeout(t.saturating_duration_since(now)),
            };
            match event {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::EngineLost(n)) if n == number => if let Some(e) = engine.take() { end(e, Duration::ZERO) },
                Ok(Event::ServiceGone(n)) if n == number => {
                    log::warn!("[input] the input service ended");
                    stop(service.take(), engine.take());
                }
                Ok(Event::EngineLost(_) | Event::ServiceGone(_)) => {}
                Ok(Event::DesktopGone) | Err(RecvTimeoutError::Disconnected) => {
                    stop(service.take(), engine.take());
                    return 0;
                }
            }
        }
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
    fn start_engine(&self, service: &Conn) -> io::Result<Child> {
        let (ours, theirs) = UnixStream::pair()?;
        let mut cmd = crate::bus::launcher::session_command(&self.exe, &self.session);
        cmd.arg(crate::settings::start::END_OF_OPTIONS).arg(&self.engine)
            .stdin(OwnedFd::from(theirs.try_clone()?)).stdout(OwnedFd::from(theirs))
            .env(inherit::DEPTH_ENV, inherit::MAX_PROCESS_DEPTH.to_string());
        if self.engine_output { cmd.stderr(Stdio::inherit()); }
        let child = crate::loader::pm_startapp::spawn_following(cmd)?;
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

/// End the service, which closes the engine's stream, then the engine.
fn stop(service: Option<Service>, engine: Option<Child>) {
    if let Some(s) = service { end(s.child, Duration::ZERO); }
    if let Some(e) = engine { end(e, ENGINE_GRACE); }
}

/// Wait `grace` for `child` to end by itself, then kill it; reaped.
fn end(mut child: Child, grace: Duration) {
    const STEP: Duration = Duration::from_millis(10);
    let until = Instant::now() + grace;
    while Instant::now() < until {
        if !matches!(child.try_wait(), Ok(None)) { return; }
        std::thread::sleep(STEP);
    }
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
        let launcher = Launcher { exe, session: dir.path().into(), engine: "/engine.exe".into(), engine_output: false };
        let runs = std::thread::spawn(move || launcher.run(theirs));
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
