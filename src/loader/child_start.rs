// SPDX-License-Identifier: GPL-3.0-or-later

//! Starting a program as a Warpine process of its own (ADR-0020): the part
//! `DosExecPgm`, `WinStartApp`, CMD.EXE and the session programs started on
//! demand share. A [`NewChild`] is Warpine's own command with everything
//! `inherit::admit_child` gives a child; its starter adds the program, its
//! command line, environment and streams, and spawns it.

use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use super::host_signal::ProcessHandle;
use super::inherit::{self, Admission, ChildLimit};
use super::mutex_ext::MutexExt;
use super::SharedState;

/// Why no child can be started.
#[derive(Debug)]
pub(crate) enum NotStarted {
    /// The host does not say where Warpine's own program is.
    NoWarpine(std::io::Error),
    /// This process or its session is at a limit.
    Limit(ChildLimit),
}

/// A child admitted under the session's limits, to be spawned; dropped
/// before that, it is not started after all.
pub(crate) struct NewChild {
    pub cmd: Command,
    shared: Arc<SharedState>,
    /// The child's OS/2 process id.
    pub pid: u32,
    /// Whether it inherits this process's open files, besides its pipes.
    pub takes_files: bool,
    /// Until it is spawned.
    admission: Option<Admission>,
    /// Once it is spawned.
    program: Option<ProcessHandle>,
}

impl NewChild {
    /// Admit a child of the process of `shared`: the nesting, the number of
    /// children and the session's `THREADS=` are bounded (`inherit.rs`). It
    /// joins this process's session.
    pub fn admit(shared: &Arc<SharedState>) -> Result<NewChild, NotStarted> {
        let mut cmd = Command::new(std::env::current_exe().map_err(NotStarted::NoWarpine)?);
        // Started by a confined Warpine process (ADR-0169 addendum):
        // a package it starts may run without namespaces.
        cmd.env(crate::namespace::STARTED_CONFINED_ENV, "1");
        // What this process got from its own parent is not its child's: each
        // start gives it its own.
        inherit::clear_parent_vars(&mut cmd);
        let admission = inherit::admit_child(shared, &mut cmd).map_err(NotStarted::Limit)?;
        // The session's folder of named pipes: a child without it made a
        // session of its own in a private one (found 2026-12-27).
        match shared.npipes.lock_or_recover().dir.path() {
            Some(dir) => { cmd.env(super::npipe::PIPE_DIR_ENV, dir); }
            None => { cmd.env_remove(super::npipe::PIPE_DIR_ENV); }
        }
        Ok(NewChild { cmd, shared: Arc::clone(shared), pid: admission.pid, takes_files: false, admission: Some(admission), program: None })
    }

    /// Make it a session of its own (`START`, `WinStartApp`): a text
    /// program opens a window whatever this process's own standard output
    /// is, and it gets no input of this process's.
    pub fn begin_session(&mut self) {
        self.is_its_own_session();
        // It is not detached, whoever starts it, and has a host process
        // group of its own: so its own screen group and signal focus, apart
        // from its starter's (ADR-0093 addenda); the terminal's Ctrl+C is
        // not its. The one never without the other: in the group of a
        // detached starter it could take the terminal's Ctrl+C.
        self.cmd.env_remove(super::signals::DETACHED_ENV);
        std::os::unix::process::CommandExt::process_group(&mut self.cmd, 0);
        // A scripted session (tests) drives this process's desktop only.
        self.cmd.env_remove(crate::gui::gui_script::SCRIPT_ENV);
        // Nor does it write its host-pixel dump (code review 2026-12-09).
        self.cmd.env_remove(crate::gui::sdl_renderer::HOST_DUMP_ENV);
        crate::text_screen::window_for(&mut self.cmd);
        self.cmd.stdin(Stdio::null());
    }

    /// Its session is not this process's, but has its own number. It is no
    /// child whose priority changes with this process's.
    pub fn is_its_own_session(&mut self) {
        self.cmd.env(super::sessions::SESSION_ID_ENV, self.pid.to_string());
        self.shared.threads.priorities.lock_or_recover().child_started(self.pid);
    }

    /// Spawn it. The command stays, with this process's copies of the
    /// streams given to it, until the `NewChild` is dropped: by then the
    /// child is where its starter keeps its children.
    pub fn spawn(&mut self) -> std::io::Result<Child> {
        let spawned = self.cmd.spawn();
        self.settle(&spawned);
        spawned
    }

    /// Spawn it so that it ends however this process does
    /// (`pm_startapp::spawn_following`), by host signal `end`.
    pub fn spawn_following(&mut self, end: i32) -> std::io::Result<Child> {
        // The thread that forks it takes the command itself.
        let cmd = std::mem::replace(&mut self.cmd, Command::new(""));
        let spawned = super::pm_startapp::spawn_following(cmd, end);
        self.settle(&spawned);
        spawned
    }

    /// What was reserved for it is its own now, or given back.
    fn settle(&mut self, spawned: &std::io::Result<Child>) {
        self.program = spawned.as_ref().ok().and_then(|child| ProcessHandle::open(child.id()));
        if let Some(admission) = self.admission.take() {
            inherit::child_started(&self.shared, admission, spawned.as_ref().ok().map(Child::id));
        }
    }
}

impl Drop for NewChild {
    /// One that was never spawned gives back what was reserved for it; one
    /// that was hears of the changes of priority it missed.
    fn drop(&mut self) {
        let missed = self.shared.threads.priorities.lock_or_recover().child_started(self.pid);
        if let Some(program) = self.program.take().filter(|_| !missed.is_empty()) {
            super::host_signal::InTurn::default().run(move || for by in missed { program.ask_priority(by); });
        }
        if let Some(admission) = self.admission.take() { inherit::child_started(&self.shared, admission, None); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A child admitted and then not spawned (CMD.EXE, when it could make
    /// no pipe for its output) keeps no thread of the session's.
    #[test]
    fn a_child_not_spawned_gives_its_slot_back() {
        if inherit::own_depth() >= inherit::MAX_PROCESS_DEPTH { return; }
        let d = tempfile::tempdir().unwrap();
        // Room for this process's thread 1 and one child's.
        let l = crate::loader::session_threads::tests::loader_in_session(d.path(), 2);
        let first = NewChild::admit(&l.shared).expect("the first child");
        assert!(matches!(NewChild::admit(&l.shared), Err(NotStarted::Limit(ChildLimit::Threads))), "no room for a second");
        drop(first);
        assert!(NewChild::admit(&l.shared).is_ok(), "the first one's slot is free again");
    }
}
