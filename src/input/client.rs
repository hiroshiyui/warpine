// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's side of the input methods (ADR-0215): starting the
//! launcher, and the link to the service it gives, a new one for each
//! service.

use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use super::choice::Choice;
use super::proto::{ChoiceMsg, LaunchMsg, Methods, Request, ServiceMsg, VERSION};
use crate::desktop::transport::Conn;
use crate::loader::MutexExt;

/// The launcher this process started. The input methods end when it is
/// dropped.
pub struct Launched {
    conn: Arc<Conn>,
    launcher: Mutex<Option<Child>>,
    methods: Methods,
}

/// The engine a desktop starts with, as `engine::file_of` takes it. The
/// setting `input.engine` gives only the ID of an installed package, whose
/// sandbox is the strict one; a host file is for whoever writes an engine.
pub const ENGINE_ENV: &str = "WARPINE_INPUT_ENGINE";

/// The input methods of the desktop with services directory `services`: the
/// engine the host names, or what the user chose in System Setup. An engine
/// named wrongly is none, and not the user's choice instead.
pub fn from_env(services: &Path) -> Option<Launched> {
    let name = std::env::var_os(ENGINE_ENV).filter(|e| !e.is_empty());
    let engine = match &name {
        Some(name) => Some(super::engine::file_of(name).inspect_err(|e| eprintln!("warpine: the input method engine: {e}")).ok()?),
        None => None,
    };
    // Installed engines are looked after outside this process's sandbox; a
    // file only its writer names is started from here.
    let id = name.as_ref().map_or(Some(""), |n| n.to_str().filter(|n| crate::wap::manifest::check_id(n).is_ok()));
    if let Some(id) = id && let Some(launched) = Launched::outside(services, id, engine.as_deref()) { return Some(launched); }
    Launched::start(services, engine.as_deref(), false).inspect_err(|e| eprintln!("warpine: the input methods do not start: {e}")).ok()
}

impl Launched {
    /// Have the session's package starter start the launcher, for engine
    /// `id`, or if that is empty for the user's: this process may be in a
    /// program's sandbox, out of which nothing it starts comes. `None`
    /// without a starter.
    fn outside(services: &Path, id: &str, engine: Option<&Path>) -> Option<Launched> {
        use std::os::fd::AsFd;
        let (ours, theirs) = Conn::pair().ok()?;
        if !crate::package_starter::start_input(services, id, theirs.into_fd().as_fd()) { return None; }
        // What this process can see of them; the launcher says it itself.
        let methods = engine.map_or_else(Choice::load, Choice::only).methods(0, true);
        Some(Launched { conn: Arc::new(ours), launcher: Mutex::new(None), methods })
    }

    /// Start `warpine --input-launcher <services> [<engine>]`, which
    /// needs no thread here: the desktop has none yet at that point. What the
    /// engine writes on its error output is shown only with `engine_output`:
    /// it may be what was typed.
    pub fn start(services: &Path, engine: Option<&Path>, engine_output: bool) -> io::Result<Launched> {
        let methods = engine.map_or_else(Choice::load, Choice::only).methods(0, true);
        let (ours, theirs) = Conn::pair()?;
        let mut cmd = Command::new(std::env::current_exe()?);
        for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
        // It and what it starts cannot read the settings file when this
        // process is confined, and outlive this run's own options.
        crate::settings::pass_to_child(&mut cmd);
        crate::settings::start::without_run_only(&mut cmd);
        cmd.arg(super::launcher::LAUNCHER_SWITCH).arg(services).args(engine)
            .stdin(theirs.into_fd()).stdout(Stdio::null()).stderr(Stdio::inherit());
        if engine_output { cmd.arg(super::launcher::ENGINE_OUTPUT); }
        Ok(Launched { conn: Arc::new(ours), launcher: Mutex::new(Some(cmd.spawn()?)), methods })
    }

    /// Wait for what the launcher says next; an error when it ended, and it
    /// is reaped then.
    pub fn hear(&self) -> io::Result<Heard> {
        loop {
            let ended = match self.conn.recv() {
                Ok(Some((packet, Some(fd)))) if LaunchMsg::decode(&packet) == Ok(LaunchMsg::Desktop) => {
                    let link = Link(Conn::from_fd(fd));
                    // One that has ended already: the launcher starts another.
                    if link.send(Request::Hello { version: VERSION }).is_ok() { return Ok(Heard::Link(link)); }
                    continue;
                }
                Ok(Some((packet, None))) if let Ok(said) = ChoiceMsg::decode(&packet) => return Ok(Heard::Choice(said)),
                ended => ended,
            };
            // One that talks nonsense ends too.
            self.conn.shutdown();
            if let Some(mut l) = self.launcher.lock_or_recover().take() { let _ = l.wait(); }
            return Err(ended.err().unwrap_or_else(|| io::ErrorKind::UnexpectedEof.into()));
        }
    }

    /// The next service's link, whatever else is said.
    pub fn link(&self) -> io::Result<Link> {
        loop { if let Heard::Link(link) = self.hear()? { return Ok(link); } }
    }

    /// The input methods as the session begins with them.
    pub fn methods(&self) -> &Methods { &self.methods }

    /// What asks the launcher.
    pub fn asker(&self) -> Asker { Asker(self.conn.clone()) }
}

/// What the launcher says.
pub enum Heard {
    /// A new service's.
    Link(Link),
    Choice(ChoiceMsg),
}

/// Asks the launcher for another input method.
pub struct Asker(Arc<Conn>);

impl Asker {
    pub fn ask(&self, what: &ChoiceMsg) -> io::Result<()> { self.0.send(&what.encode(), None) }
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
        let launched = Launched { conn: Arc::new(ours), launcher: Mutex::new(None), methods: Methods::default() };
        launched.link().unwrap();
        assert_eq!(Request::decode(&service.recv().unwrap().unwrap().0), Ok(Request::Hello { version: VERSION }));
        drop(theirs);
        assert!(launched.link().is_err());
    }
}
