// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's side of the input methods (ADR-0215): starting the
//! launcher, and the link to the service it gives, a new one for each
//! service.

use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use super::proto::{LaunchMsg, Request, ServiceMsg, VERSION};
use crate::desktop::transport::Conn;
use crate::loader::MutexExt;

/// The launcher this process started. The input methods end when it is
/// dropped.
pub struct Launched {
    conn: Conn,
    launcher: Mutex<Option<Child>>,
}

/// The host path of the engine a desktop starts with. No setting yet: an
/// engine sees all that is typed, and one the user may choose comes as a
/// package with a sandbox of its own (ADR-0215 stage 3).
pub const ENGINE_ENV: &str = "WARPINE_INPUT_ENGINE";

/// The input methods of the desktop with services directory `services`,
/// started if an engine is named; a desktop does without them otherwise.
pub fn from_env(services: &Path) -> Option<Launched> {
    let engine = std::path::PathBuf::from(std::env::var_os(ENGINE_ENV).filter(|e| !e.is_empty())?);
    if !engine.is_file() {
        eprintln!("warpine: {ENGINE_ENV}: no such file: {}", engine.display());
        return None;
    }
    Launched::start(services, &engine, false).inspect_err(|e| eprintln!("warpine: the input methods do not start: {e}")).ok()
}

impl Launched {
    /// Start `warpine --input-launcher <services> <engine>`, which
    /// needs no thread here: the desktop has none yet at that point. What the engine writes on its error output is shown
    /// only with `engine_output`: it may be what was typed.
    pub fn start(services: &Path, engine: &Path, engine_output: bool) -> io::Result<Launched> {
        let (ours, theirs) = Conn::pair()?;
        let mut cmd = Command::new(std::env::current_exe()?);
        for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
        // It and what it starts cannot read the settings file when this
        // process is confined, and outlive this run's own options.
        crate::settings::pass_to_child(&mut cmd);
        crate::settings::start::without_run_only(&mut cmd);
        cmd.arg(super::launcher::LAUNCHER_SWITCH).arg(services).arg(engine)
            .stdin(theirs.into_fd()).stdout(Stdio::null()).stderr(Stdio::inherit());
        if engine_output { cmd.arg(super::launcher::ENGINE_OUTPUT); }
        Ok(Launched { conn: ours, launcher: Mutex::new(Some(cmd.spawn()?)) })
    }

    /// Wait for the next service's link; an error when the launcher ended,
    /// which is reaped then.
    pub fn link(&self) -> io::Result<Link> {
        loop {
            match self.conn.recv() {
                Ok(Some((packet, Some(fd)))) if LaunchMsg::decode(&packet) == Ok(LaunchMsg::Desktop) => {
                    let link = Link(Conn::from_fd(fd));
                    // One that has ended already: the launcher starts another.
                    if link.send(Request::Hello { version: VERSION }).is_ok() { return Ok(link); }
                }
                ended => {
                    // One that talks nonsense ends too.
                    self.conn.shutdown();
                    if let Some(mut l) = self.launcher.lock_or_recover().take() { let _ = l.wait(); }
                    return Err(ended.err().unwrap_or_else(|| io::ErrorKind::UnexpectedEof.into()));
                }
            }
        }
    }
}

/// The link to a service.
pub struct Link(Conn);

impl Link {
    pub fn send(&self, request: Request) -> io::Result<()> { self.0.send(&request.encode(), None) }

    /// Wait for the service's next message; an error when it ended.
    pub fn receive(&self) -> io::Result<ServiceMsg> {
        match self.0.recv()? {
            Some((packet, None)) => ServiceMsg::decode(&packet).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
            _ => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    /// A service that ended before its link was taken is not the launcher's
    /// end.
    #[test]
    fn a_link_that_has_ended_is_passed_over() {
        let ((ours, theirs), (gone, first), (service, second)) = (Conn::pair().unwrap(), Conn::pair().unwrap(), Conn::pair().unwrap());
        drop(gone);
        for link in [first, second] { theirs.send(&LaunchMsg::Desktop.encode(), Some(link.as_fd())).unwrap(); }
        let launched = Launched { conn: ours, launcher: Mutex::new(None) };
        launched.link().unwrap();
        assert_eq!(Request::decode(&service.recv().unwrap().unwrap().0), Ok(Request::Hello { version: VERSION }));
        drop(theirs);
        assert!(launched.link().is_err());
    }
}
