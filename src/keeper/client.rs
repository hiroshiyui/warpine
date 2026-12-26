// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop server's side of the process keeper (ADR-0231).

use std::io;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use super::proto::{How, Reply, Request, Row};
use crate::desktop::transport::Conn;
use crate::loader::mutex_ext::MutexExt;
use crate::loader::session_threads::{Identity, SessionDir, THREAD_DIR_ENV};

/// The link to a keeper.
#[derive(Clone)]
pub struct Keeper {
    link: Arc<Conn>,
    /// The keeper itself, if this process started it.
    own: Arc<Mutex<Option<Child>>>,
}

impl Keeper {
    fn of(link: Conn, own: Option<Child>) -> Keeper { Keeper { link: Arc::new(link), own: Arc::new(Mutex::new(own)) } }

    /// A keeper for the session with services directory `services`, by the
    /// session's package starter; else, unless this process is `confined`
    /// already and starts none, one of its own, which is in the sandbox
    /// this process is in and may see less. `None` without either.
    pub fn start(services: &Path, confined: bool) -> Option<Keeper> {
        let threads = std::env::var_os(THREAD_DIR_ENV).filter(|d| !d.is_empty()).map(std::path::PathBuf::from)?;
        let (ours, theirs) = Conn::pair().ok()?;
        if crate::package_starter::start_keeper(services, &threads, theirs.as_fd()) { return Some(Keeper::of(ours, None)); }
        if confined { return None; }
        let mut cmd = Command::new(std::env::current_exe().ok()?);
        for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
        crate::settings::start::without_run_only(&mut cmd);
        cmd.arg(super::KEEPER_SWITCH).arg(services).arg(&threads).stdin(theirs.into_fd()).stdout(Stdio::null());
        // No thread waits for it: one started before the server blocks its
        // ending signals would take them, and end the server unprepared.
        let child = cmd.spawn().inspect_err(|e| log::warn!("[desktop] no process keeper: {e}")).ok()?;
        Some(Keeper::of(ours, Some(child)))
    }

    /// The thread directory of the session this program is in, for the
    /// desktop server it starts: that is no part of it.
    pub fn name_session(server: &mut Command) { server.env(THREAD_DIR_ENV, SessionDir::from_env().path()); }

    /// Ask for the session's processes; [`Self::hear`] has them. False when
    /// the keeper is gone.
    pub fn ask(&self) -> bool { self.link.send(&Request::List.encode(), None).is_ok() }

    pub fn end(&self, who: Identity, how: How) -> bool { self.link.send(&Request::End { who, how }.encode(), None).is_ok() }

    /// Wait for a whole list; an error when the keeper has ended, or said
    /// what it cannot, and is ended for that.
    pub fn hear(&self) -> io::Result<Vec<Row>> {
        self.list().inspect_err(|_| if let Some(mut child) = self.own.lock_or_recover().take() {
            let _ = child.kill();
            let _ = child.wait();
        })
    }

    fn list(&self) -> io::Result<Vec<Row>> {
        let mut rows = Vec::new();
        loop {
            let reply = match self.link.recv()? {
                Some((packet, None)) => Reply::decode(&packet).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?,
                _ => return Err(io::ErrorKind::UnexpectedEof.into()),
            };
            rows.extend(reply.rows);
            if reply.last { return Ok(rows); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::proto::Kind;

    #[test]
    fn a_list_in_parts_is_heard_whole() {
        let row = |pid| Row { who: Identity { pid, start: 1 }, parent: 0, kind: Kind::Program, os2pid: 0, threads: 0, memory: 0, cpu: 0, name: String::new(), package: String::new(), run: 0 };
        let (ours, theirs) = Conn::pair().unwrap();
        for part in Reply::list((1..=40).map(row).collect()) { theirs.send(&part.encode(), None).unwrap(); }
        let child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        let keeper = Keeper::of(ours, Some(child));
        assert_eq!(keeper.hear().unwrap().len(), 40);
        assert!(keeper.ask());
        assert_eq!(theirs.recv().unwrap().unwrap().0, Request::List.encode());
        drop(theirs);
        assert!(keeper.hear().is_err() && !keeper.ask());
        assert!(!Path::new(&format!("/proc/{pid}")).exists(), "it is ended and waited for");
    }
}
