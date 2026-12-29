// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 process management API implementations.
// DosExecPgm, DosWaitChild. (What a program's file is: program_file.rs.)

use std::process::Command;
use std::io::Read;
use std::sync::Arc;
use log::{debug, warn};

use super::child_start::{NewChild, NotStarted};
use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::program_file::{ProgramFile, Program};
use super::doscalls::HandleTarget;
use super::session_threads::Life;
use super::threads::DCWW_NOWAIT;

/// The longest pause of a `DCWA_PROCESSTREE` wait: a descendant is found
/// while its parent still runs, so one that starts a program and ends
/// between two looks would hide it.
const TREE_LOOK: std::time::Duration = std::time::Duration::from_millis(50);
/// Most processes a `DCWA_PROCESSTREE` wait follows (ADR-0090 addendum).
const MAX_TREE: usize = 4096;

/// A child's process tree (`DCWA_PROCESSTREE`, ADR-0090 addendum
/// 2026-12-10): the child and, as each member ends, the `DosExecPgm`
/// children it recorded at its end (the session's tree table), each by pid
/// and start time, so a pid used again is not taken for one of them.
#[derive(Default)]
struct ProcessTree {
    /// The members still to end, and whether their children were read.
    members: Vec<(super::session_threads::Identity, bool)>,
    /// The named child's start time, kept from when it was seen running:
    /// once it is reaped its pid may be another process's (code review
    /// 2026-12-11), whose recorded children are not this tree's.
    root_start: Option<u64>,
}

impl ProcessTree {
    /// Follow the tree: the ended members' recorded children join it.
    /// `root`: the named child's pid and its life.
    fn grow(&mut self, shared: &super::SharedState, root: (u32, Life)) {
        if let (None, Life::Since(start)) = (self.root_start, root.1) { self.root_start = Some(start); }
        let slots = shared.thread_slots.lock_or_recover();
        let Some(t) = slots.session().and_then(|s| s.tables().ok()) else { return };
        // This process's own start: no line of its tree is older.
        let my_start = super::session_threads::proc_start_time(std::process::id()).unwrap_or(0);
        let mut ended: Vec<(u32, Option<u64>)> = Vec::new();
        for (m, read) in self.members.iter_mut() {
            if !*read && !Self::alive(*m) { *read = true; ended.push((m.pid, Some(m.start))); }
        }
        if root.1 == Life::Gone && !self.members.iter().any(|(m, _)| m.pid == root.0 && m.start == u64::MAX) {
            // The named child ended: its children once.
            self.members.push((super::session_threads::Identity { pid: root.0, start: u64::MAX }, true));
            ended.push((root.0, self.root_start));
        }
        for (pid, start) in ended {
            for kid in t.tree_children(pid, start, my_start) {
                if self.members.len() >= MAX_TREE { return; }
                if !self.members.iter().any(|(m, _)| *m == kid) { self.members.push((kid, false)); }
            }
        }
    }

    fn alive(m: super::session_threads::Identity) -> bool {
        m.start != u64::MAX && super::session_threads::may_run(m)
    }

    /// Whether a member still runs, or one ended whose children were not
    /// read yet.
    fn any_alive(&self) -> bool {
        self.members.iter().any(|(m, read)| Self::alive(*m) || (!*read && m.start != u64::MAX))
    }
}

/// The error of a child the host did not start.
pub(super) fn start_error(e: &std::io::Error) -> u32 {
    // The environment is the one thing that can be too large for it.
    if e.kind() == std::io::ErrorKind::ArgumentListTooLong { return ERROR_BAD_ENVIRONMENT; }
    // No more processes, or no memory for one.
    if e.kind() == std::io::ErrorKind::WouldBlock { return ERROR_NOT_ENOUGH_MEMORY; }
    super::vfs::Os2Error::of_host(e).0
}

/// What a child process gets for one of its standard handles.
enum ChildStdio {
    /// The parent's console: the child's output is relayed into it.
    Console,
    /// A host file or pipe the parent's handle was redirected to.
    Host(std::process::Stdio),
    /// The parent closed the handle.
    Closed,
}

impl super::Loader {
    /// What the child of `DosExecPgm` inherits for standard handle `hf`: a
    /// handle the parent redirected (`DosDupHandle(hFile, &1)`, as shells do
    /// for `prog > file`) is passed on as the host file or pipe.
    fn child_stdio(&self, hf: u32) -> ChildStdio {
        match self.handle_target(hf) {
            Some(HandleTarget::Console(_)) => ChildStdio::Console,
            Some(HandleTarget::File) => match self.shared.drive_mgr.lock_or_recover().clone_host_file(hf) {
                Some(f) => ChildStdio::Host(f.into()),
                None => ChildStdio::Console,
            },
            Some(HandleTarget::Pipe) => match self.shared.handle_mgr.lock_or_recover().host_file(hf)
                .and_then(|f| f.try_clone().ok()) {
                Some(f) => ChildStdio::Host(f.into()),
                // A named-pipe end goes as an inherited handle (framed
                // data, not a byte stream for the host stream).
                None => ChildStdio::Closed,
            },
            None => ChildStdio::Closed,
        }
    }

    /// Set up the child's standard handles: input and error output are
    /// inherited from the host unless redirected; output is piped back for
    /// relaying into the parent's console unless redirected.
    ///
    /// With `give_keys` (a child waited for) and this process reading its
    /// keys from an SDL window, a child whose input is the console gets the
    /// window's keys as records on a pipe while it runs (ADR-0014
    /// addendum): the relay returned, dropped once the child ended. A child
    /// of a process that gets such records itself shares them.
    ///
    /// `beside`: a child whose input is a file or pipe gets them on a
    /// descriptor beside it, only when it is waited for (code review of
    /// round eight group C: an asynchronous child with a pipe for its input
    /// took every key from its parent while it ran).
    fn set_child_stdio(&self, cmd: &mut Command, give_keys: bool, beside: bool) -> Option<super::key_relay::Relay> {
        use std::process::Stdio;
        use super::key_relay::{KBD_RELAY_ENV, KBD_RELAY_STDIN};
        let mut relay = None;
        // Whether the child gets key records, a relay of its own or this
        // process's own records passed through.
        let mut gets_keys = false;
        match self.child_stdio(0) {
            ChildStdio::Host(s) => {
                cmd.stdin(s);
                // Data on handle 0, the window's keys beside it (round
                // eight C3).
                if give_keys && beside && super::key_relay::wanted(&self.shared) && !super::key_relay::relaying(&self.shared)
                    && let Some((read, mut r)) = super::key_relay::start(&self.shared) {
                    // Held by the relay until the child is spawned.
                    r.pass_beside(cmd, read);
                    relay = Some(r);
                    gets_keys = true;
                }
            }
            ChildStdio::Closed => { cmd.stdin(Stdio::null()); }
            // One relay at a time: a child started while another has the
            // keys reads the host's input, so no two split them (round four).
            ChildStdio::Console if give_keys && super::key_relay::wanted(&self.shared)
                && !super::key_relay::relaying(&self.shared) => {
                if let Some((read, r)) = super::key_relay::start(&self.shared) {
                    cmd.stdin(Stdio::from(read)).env(KBD_RELAY_ENV, KBD_RELAY_STDIN);
                    super::kbd_reading::pass_to(&self.shared, cmd);
                    relay = Some(r);
                    gets_keys = true;
                }
            }
            ChildStdio::Console => {
                if self.shared.console_mgr.lock_or_recover().key_relay && super::key_relay::on_stdin() {
                    cmd.env(KBD_RELAY_ENV, KBD_RELAY_STDIN);
                    super::kbd_reading::pass_on(cmd);
                    gets_keys = true;
                }
            }
        }
        match self.child_stdio(STDOUT_HANDLE) {
            ChildStdio::Host(s) => { cmd.stdout(s); }
            ChildStdio::Closed => { cmd.stdout(Stdio::null()); }
            ChildStdio::Console => { cmd.stdout(Stdio::piped()); }
        }
        // A child given the keys echoes them into its output only when
        // that output is shown in this window (round five): not into a
        // pipe or file, nor through a console of this process that is
        // not shown itself (code review, round five: the records passed
        // through went without the flag).
        let own_quiet = std::env::var_os(super::key_relay::KBD_RELAY_NOECHO_ENV).is_some();
        if child_echo_off(gets_keys, matches!(self.child_stdio(STDOUT_HANDLE), ChildStdio::Console), own_quiet) {
            cmd.env(super::key_relay::KBD_RELAY_NOECHO_ENV, "1");
        }
        match self.child_stdio(2) {
            ChildStdio::Host(s) => {
                cmd.stderr(s);
                crate::text_screen::errors_in_codepage(cmd);
            }
            ChildStdio::Closed => { cmd.stderr(Stdio::null()); }
            ChildStdio::Console => {
                cmd.stderr(Stdio::inherit());
                if crate::text_screen::in_codepage(2) { crate::text_screen::errors_in_codepage(cmd); }
            }
        }
        relay
    }

    /// DosExecPgm (ordinal 283): execute a program.
    ///
    /// OS/2 signature: DosExecPgm(pObjname, cbObjname, execFlag, pArg, pEnv, pRes, pName)
    /// - execFlag: 0=EXEC_SYNC, 1=EXEC_ASYNC, 2=EXEC_ASYNCRESULT, 3=EXEC_TRACE, 4=EXEC_BACKGROUND
    /// - pArg: double-null-terminated string (program name \0 args \0\0)
    /// - pRes: pointer to RESULTCODES struct (codeTerminate, codeResult)
    /// - pName: program path
    #[allow(clippy::too_many_arguments)]
    pub fn dos_exec_pgm(&self, p_objname: u32, cb_objname: u32, exec_flag: u32,
                         p_arg: u32, p_env: u32, p_res: u32, p_name: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if (p_res != 0 && !self.guest_output_ok(p_res, 8)) || (p_objname != 0 && cb_objname > 0 && !self.guest_output_ok(p_objname, cb_objname as usize)) { return ERROR_INVALID_PARAMETER; }
        let prog_name = self.read_guest_string(p_name);
        debug!("  DosExecPgm(prog='{}', execFlag={})", prog_name, exec_flag);

        let failed = |code: u32| {
            self.report_failing_name(p_objname, cb_objname, &prog_name);
            code
        };
        if !matches!(exec_flag, EXEC_SYNC | EXEC_ASYNC | EXEC_ASYNCRESULT | EXEC_BACKGROUND) {
            warn!("  DosExecPgm: unsupported execFlag={exec_flag}");
            return ERROR_INVALID_FUNCTION;
        }
        let program = match self.program_to_run(&prog_name) { Ok(program) => program, Err(code) => return failed(code) };
        let env = if p_env == 0 { self.own_environment() } else {
            match self.whole_env_block(p_env) { Some(env) => env, None => return ERROR_BAD_ENVIRONMENT }
        };

        let mut new = match NewChild::admit(&self.shared) {
            Ok(new) => new,
            Err(NotStarted::NoWarpine(_)) => {
                warn!("  DosExecPgm: cannot find warpine executable");
                return ERROR_FILE_NOT_FOUND;
            }
            Err(NotStarted::Limit(_)) => return super::inherit::ERROR_NO_PROC_SLOTS,
        };
        // What EXEC_ASYNC returns and DosWaitChild / DosKillProcess take.
        let pid = new.pid;
        new.takes_files = program.takes_files();
        // The child's command line goes in `set_child_startup`'s variables
        // only: host arguments after the program would be split at blanks
        // and lose their quoting (code review 2026-12-08: a second, unused
        // copy of them went there).
        program.command_arg(&mut new.cmd);
        self.set_child_startup(&mut new.cmd, p_arg, &env);

        let not_started = |e: std::io::Error| {
            warn!("  DosExecPgm: spawn failed: {}", e);
            failed(start_error(&e))
        };
        if exec_flag == EXEC_SYNC {
            return match self.run_and_wait(new) {
                Ok(Some((host, status))) => {
                    // How it ended, as DosWaitChild reports it (code
                    // review 2026-12-04: always 0).
                    let end = self.child_result(pid, host, status);
                    if p_res != 0 {
                        self.write_out::<u32>(p_res, end.tc);
                        self.write_out::<u32>(p_res.wrapping_add(4), end.code);
                    }
                    NO_ERROR
                }
                Ok(None) => ERROR_FILE_NOT_FOUND,
                Err(e) => not_started(e),
            };
        }
        match self.run_beside(new, exec_flag) {
            Ok(()) => {
                // "The PID is stored in the codeTerminate field"
                // (CP Reference, EXEC_ASYNC / EXEC_ASYNCRESULT).
                if p_res != 0 {
                    self.write_out::<u32>(p_res, pid);
                    self.write_out::<u32>(p_res.wrapping_add(4), 0);
                }
                NO_ERROR
            }
            Err(e) => not_started(e),
        }
    }

    /// The program `DosExecPgm` is asked to run, or its error: looked at
    /// here, before a child is made, which would end at once (ADR-0220,
    /// 0244, 0247).
    pub(super) fn program_to_run(&self, prog_name: &str) -> Result<ProgramFile, u32> {
        // No extension is added to the name.
        let file = self.find_program(prog_name, "")?;
        let program = Program::read(&self.shared, &file)?;
        program.may_start().inspect_err(|rc| warn!("  DosExecPgm: '{prog_name}' is no program to start here: error {rc}"))?;
        if let Some((code, why)) = self.refused_for_calls(&file, &program) {
            warn!("  DosExecPgm: {why}");
            return Err(code);
        }
        Ok(file)
    }

    /// `EXEC_SYNC`: run `new` to its end; its exit code, or `None` when
    /// that cannot be known. An error: it did not start.
    ///
    /// Only its stdout is piped, so that its output appears in the same
    /// window (or streams) as the parent's (e.g. 4OS2); stderr is left
    /// inherited, so Warpine's own diagnostics go on to the terminal and do
    /// not clutter the window. The child runs on these streams
    /// (`text_screen::streams_for`). Standard handles the parent redirected
    /// go to the same file or pipe instead.
    fn run_and_wait(&self, mut new: NewChild) -> std::io::Result<Option<(u32, std::process::ExitStatus)>> {
        // The handles the child inherits; kept open until it has started.
        let child_handles = self.child_handles(new.takes_files);
        child_handles.apply(&mut new.cmd);
        let mut relay = self.set_child_stdio(&mut new.cmd, true, true);
        let spawned = new.spawn();
        if let Some(r) = relay.as_mut() { r.spawned(); }
        drop(child_handles);
        let mut child = spawned?;
        self.shared.process_mgr.lock_or_recover().runs(new.pid, &child);
        drop(new);
        // The child's output is relayed on this thread until it closes it,
        // then the child is waited for: no host thread the host could
        // refuse (security review 2026-12-08).
        if let Some(pipe) = child.stdout.take() { relay_pipe_to_vio(pipe, self.shared.clone()); }
        let host = child.id();
        let status = child.wait();
        // The window's keys are this process's again.
        drop(relay);
        match status {
            Ok(status) => Ok(Some((host, status))),
            Err(e) => {
                warn!("  DosExecPgm: wait failed: {}", e);
                Ok(None)
            }
        }
    }

    /// `EXEC_ASYNC` / `EXEC_ASYNCRESULT` / `EXEC_BACKGROUND`: start `new`
    /// and go on. An error: it did not start.
    ///
    /// Its streams are those of [`Self::run_and_wait`], but a thread
    /// forwards its stdout.
    fn run_beside(&self, mut new: NewChild, exec_flag: u32) -> std::io::Result<()> {
        // The handles the child inherits; kept open until it has started.
        let child_handles = self.child_handles(new.takes_files);
        child_handles.apply(&mut new.cmd);
        // The window's keys go to a child not waited for too, while it runs
        // (round four, ADR-0014 addendum); its relay ends by itself with
        // the child. A detached one has no keyboard.
        let relay = self.set_child_stdio(&mut new.cmd, exec_flag != EXEC_BACKGROUND, false);
        // A detached process is in no screen group: it never takes the
        // terminal's signal focus (signals.rs).
        if exec_flag == EXEC_BACKGROUND { new.cmd.env(super::signals::DETACHED_ENV, "1"); }
        let spawned = new.spawn();
        if let Some(mut relay) = relay {
            relay.spawned();
            relay.detach();
        }
        drop(child_handles);
        let mut child = spawned?;
        let stdout_pipe = child.stdout.take();
        let shared_out = self.shared.clone();
        let mut proc_mgr = self.shared.process_mgr.lock_or_recover();
        // EXEC_ASYNC / EXEC_BACKGROUND discard the result: the child is
        // forgotten once it ends (code review 2026-12-04: such children
        // filled the 16 slots).
        if exec_flag == EXEC_ASYNCRESULT {
            proc_mgr.insert_child(new.pid, child);
        } else {
            proc_mgr.insert_child_discarding(new.pid, child);
        }
        if let Some(pipe) = stdout_pipe {
            // A thread the host refuses (security review 2026-12-08) leaves
            // the child's output unread: its writes fail once the pipe is
            // closed.
            match std::thread::Builder::new().spawn(move || relay_pipe_to_vio(pipe, shared_out)) {
                Ok(relay) => proc_mgr.add_relay_thread(new.pid, relay),
                Err(e) => warn!("  DosExecPgm: no thread to relay the child's output: {}", e),
            }
        }
        Ok(())
    }

    /// DosWaitChild (ordinal 280): wait for a child process.
    ///
    /// OS/2 signature: DosWaitChild(action, option, pRes, ppid, pid)
    /// - action: `DCWA_PROCESS` (0) the child `pid`, `DCWA_PROCESSTREE`
    ///   (1) the child `pid` and its descendants
    /// - option: `DCWW_WAIT` (0), `DCWW_NOWAIT` (1)
    /// - pRes: PRESULTCODES — output: exit info
    /// - ppid: PPID * — output: PID of the child that terminated
    /// - pid:  PID — input: the child to wait for; 0 for any child "that was
    ///   executed with a return code" (CP Reference), i.e. started with
    ///   `EXEC_ASYNCRESULT`. Children whose result is discarded
    ///   (`EXEC_ASYNC`, `EXEC_BACKGROUND`) only keep the wait going: it ends
    ///   with `ERROR_WAIT_NO_CHILDREN` once "there are no more child
    ///   processes of any type".
    ///
    /// Code review 2026-12-08: `DCWA_PROCESSTREE` returned whichever child
    /// ended first, whatever `pid` named, and a wait for any child returned
    /// children whose results were discarded. `DCWA_PROCESSTREE` for a
    /// child named by `pid` returns once the child and its descendants
    /// have ended (ADR-0090 addendum 2026-12-10: each ended member's
    /// `DosExecPgm` children, recorded at its end); for any
    /// child (`pid` 0) it waits as `DCWA_PROCESS` (unverified).
    pub fn dos_wait_child(&self, action: u32, option: u32, p_res: u32, p_pid: u32, pid: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if (p_res != 0 && !self.guest_output_ok(p_res, 8)) || (p_pid != 0 && !self.guest_output_ok(p_pid, 4)) { return ERROR_INVALID_PARAMETER; }
        debug!("  DosWaitChild(action={}, option={}, pid={})", action, option, pid);
        // ERROR_INVALID_DATA: the only input error the 1.x reference lists
        // for DosCwait; the 2.x CP Reference keeps it and adds 87 without
        // saying which applies (review of c390ac8f; unverified).
        if action > DCWA_PROCESSTREE || option > DCWW_NOWAIT {
            return ERROR_INVALID_DATA;
        }
        let mut tree = ProcessTree::default();
        let since = std::time::Instant::now();
        loop {
            // The named child's tree, followed while the wait goes on.
            let tree_wait = action == DCWA_PROCESSTREE && pid != 0;
            if tree_wait {
                let host = self.shared.process_mgr.lock_or_recover().children.get(&pid).map(std::process::Child::id);
                if let Some(h) = host {
                    tree.grow(&self.shared, (h, super::session_threads::proc_life(h)));
                }
            }
            let finished = if pid != 0 {
                // The child stays in the table while it runs, so
                // DosKillProcess and DosSendSignalException reach it
                // meanwhile.
                let mut procs = self.shared.process_mgr.lock_or_recover();
                // Not a child of this process (code review 2026-12-03:
                // the codes follow <bseerr.h>).
                let Some(child) = procs.children.get_mut(&pid) else { return ERROR_INVALID_PROCID };
                let host = child.id();
                match child.try_wait() {
                    // Its descendants still run: the child stays in the
                    // table (its status kept by `try_wait`) until they end.
                    Ok(Some(_)) if tree_wait && tree.any_alive() => None,
                    Ok(Some(status)) => {
                        procs.take_child(pid);
                        Some((pid, host, status))
                    }
                    Ok(None) => None,
                    Err(_) => return ERROR_INVALID_PROCID,
                }
            } else {
                // Ended children whose result is discarded are forgotten
                // first, so that only those leave the table empty.
                super::inherit::live_children(&self.shared);
                let mut procs = self.shared.process_mgr.lock_or_recover();
                let finished = procs.wait_any();
                if finished.is_none() && procs.children.is_empty() { return ERROR_WAIT_NO_CHILDREN; }
                finished
            };
            if let Some((pid, host, status)) = finished {
                // Drop the relay thread handle (detaches it): it ends on its
                // own at the closed pipe's EOF. Joining it here could
                // deadlock with the renderer over console_mgr.
                drop(self.shared.process_mgr.lock_or_recover().take_relay_thread(pid));
                let end = self.child_result(pid, host, status);
                if p_res != 0 {
                    self.write_out::<u32>(p_res, end.tc);
                    self.write_out::<u32>(p_res.wrapping_add(4), end.code);
                }
                self.write_out::<u32>(p_pid, pid);
                return NO_ERROR;
            }
            if option == DCWW_NOWAIT { return ERROR_CHILD_NOT_COMPLETE; }
            // A signal for this process interrupts the wait.
            if self.interrupted() { return ERROR_INTERRUPT; }
            if self.shutting_down() { return ERROR_INVALID_FUNCTION; }
            let pause = super::interrupt::pause_between_looks(since);
            std::thread::sleep(if tree_wait { pause.min(TREE_LOOK) } else { pause });
        }
    }

    /// The failing object's name of `DosExecPgm` and `DosLoadModule`:
    /// `name` in the caller's buffer, cut to it.
    pub(super) fn report_failing_name(&self, p_objname: u32, cb_objname: u32, name: &str) {
        self.report_failing_name_at(GuestPtr::narrow(p_objname), cb_objname, name);
    }

    /// The same for a pointer of either width.
    pub(super) fn report_failing_name_at(&self, p_objname: GuestPtr, cb_objname: u32, name: &str) {
        if p_objname.is_null() || cb_objname == 0 { return; }
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let mut bytes = super::codepage::cp_encode(name, cp);
        bytes.truncate(cb_objname as usize - 1);
        bytes.push(0);
        if self.write_bytes_at(p_objname, &bytes).is_none() { warn!("  the failing object's name went nowhere: its buffer was taken away"); }
    }

    /// Start the OS/2 program at `os2_path` (a drive path) as a process of
    /// this session that is no program's child (ADR-0162 addendum: the
    /// Workplace Shell started on demand), as [`start_session_process`]
    /// does, with what a `DosExecPgm` child gets from this program: its
    /// environment (its `LANG` and `LC_...` as the user has them now) and
    /// current directories.
    pub(crate) fn start_session_program(&self, os2_path: &str) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        let env = self.shared.locale().for_new_program(self.own_environment());
        start_session_process(&self.shared, os2_path, |cmd| self.set_child_startup(cmd, 0, &env))
    }

    /// Give the child of `DosExecPgm` its command line (`pArg`'s two
    /// strings), its environment (`pEnv`, or this process's own for NULL —
    /// "the child process will inherit the environment of its parent", CP
    /// Reference) and current directories.
    fn set_child_startup(&self, cmd: &mut Command, p_arg: u32, env: &[Vec<u8>]) {
        use super::inherit::{escape, join_env, ARG0_ENV, ARGS_ENV, ENV_ENV};
        let (arg0, args) = self.read_arg_block(p_arg);
        cmd.env(ARG0_ENV, escape(&arg0));
        cmd.env(ARGS_ENV, escape(&args));
        let mut block = join_env(env);
        block.pop(); // the strings with their NULs; the reader adds the end
        cmd.env(ENV_ENV, escape(&block));
        let cwd = super::inherit::cwd_strings(&self.shared.drive_mgr.lock_or_recover(), None);
        cmd.env(super::inherit::CWD_ENV, escape(&cwd));
    }
}

/// Read from `pipe` in a loop and write every chunk to the parent's
/// VioManager so the child's text output appears in the same
/// window, or on the same streams, as the parent process's.
pub(crate) fn relay_pipe_to_vio<R: Read>(mut pipe: R, shared: Arc<super::SharedState>) {
    use super::mutex_ext::MutexExt;
    let mut buf = [0u8; 512];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let cp = shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
                let mut console = shared.console_mgr.lock_or_recover();
                console.write_tty(&buf[..n], cp);
            }
        }
    }
}


/// Start the OS/2 program at `os2_path` (a drive path) as a process of the
/// session that is no program's child (ADR-0162 addendum). It gets what a
/// child gets — the session's shared arena and semaphores, an OS/2 process
/// id, a slot of the session's threads and its pipe directory, and what
/// `startup` sets (its environment and current directories) —
/// but no standard handles (the null device), and it is in no child table:
/// `DosWaitChild` does not see it and `DosKillProcess(DKP_PROCESSTREE)`
/// does not reach it, so it outlives the program that caused its start. A
/// thread reaps it when it ends, and clears the flag returned, which says
/// whether it still runs. `None` when the program is not on a drive or
/// cannot start.
pub(crate) fn start_session_process(shared: &Arc<super::SharedState>, os2_path: &str,
                                    startup: impl FnOnce(&mut Command)) -> Option<Arc<std::sync::atomic::AtomicBool>> {
    let prog_path = shared.drive_mgr.lock_or_recover().resolve_to_host_path(os2_path).filter(|p| p.is_file())?;
    let mut new = NewChild::admit(shared).ok()?;
    new.is_its_own_session();
    ProgramFile::Host(prog_path).command_arg(&mut new.cmd);
    startup(&mut new.cmd);
    new.cmd.env(super::inherit::ARG0_ENV, super::inherit::escape(os2_path.as_bytes()));
    new.cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let Ok(mut child) = new.spawn() else {
        warn!("  cannot start {os2_path}");
        return None;
    };
    let reaped = Arc::clone(shared);
    let host = child.id();
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let running = Arc::clone(&alive);
    let reaper = std::thread::Builder::new().name("session-reaper".into()).spawn(move || {
        if let Ok(status) = child.wait() { let _ = reaped.child_exit_code(host, status); }
        running.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    if reaper.is_err() { warn!("  {os2_path} started; nothing reaps it here"); }
    debug!("  started {os2_path} as a session process (host pid {host})");
    Some(alive)
}

/// Whether a child that `gets_keys` is to echo nothing (round five): its
/// output is not this process's console (`to_console`), or this process
/// echoes nothing itself (`own_quiet`: its console is not shown).
fn child_echo_off(gets_keys: bool, to_console: bool, own_quiet: bool) -> bool {
    gets_keys && (!to_console || own_quiet)
}

#[cfg(test)]
mod tests {

    /// ADR-0247: a program whose reach a permissions file or a manifest
    /// sets is not given its starter's open files.
    #[test]
    fn a_confined_program_takes_no_files() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Prog.exe");
        assert!(ProgramFile::Host(program.clone()).takes_files());
        assert!(!ProgramFile::Host(dir.path().join("OTHER.WAP")).takes_files());
        std::fs::write(dir.path().join("PROG.Permissions"), "").unwrap();
        assert!(!ProgramFile::Host(program).takes_files());
    }

    /// Code review, round five: a child given this process's own key
    /// records is told not to echo when its output is not shown, as one
    /// with a relay of its own is.
    #[test]
    fn a_child_echoes_keys_only_into_a_shown_console() {
        use super::child_echo_off;
        assert!(!child_echo_off(false, false, false), "no keys, nothing to echo");
        assert!(!child_echo_off(true, true, false), "a shown console echoes");
        assert!(child_echo_off(true, false, false), "a pipe or file does not");
        assert!(child_echo_off(true, true, true), "nor a console of a quiet process");
    }
    use super::ChildStdio;

    /// ADR-0247: a program the host does not start was always
    /// `ERROR_FILE_NOT_FOUND`.
    #[test]
    fn a_program_the_host_does_not_start_has_a_reason() {
        use super::super::constants::*;
        for (errno, error) in [(libc::E2BIG, ERROR_BAD_ENVIRONMENT), (libc::EAGAIN, ERROR_NOT_ENOUGH_MEMORY), (libc::ENOMEM, ERROR_NOT_ENOUGH_MEMORY),
                               (libc::EMFILE, super::super::vfs::Os2Error::TOO_MANY_OPEN_FILES.0), (libc::EACCES, ERROR_ACCESS_DENIED), (libc::ENOENT, ERROR_FILE_NOT_FOUND)] {
            assert_eq!(super::start_error(&std::io::Error::from_raw_os_error(errno)), error, "errno {errno}");
        }
    }
    use super::super::program_file::ProgramFile;
    use super::super::managers::ProcessManager;
    use super::super::Loader;
    use super::super::mutex_ext::MutexExt;

    /// DosWaitChild's codes (`<bseerr.h>`; code review 2026-12-03): no
    /// child at all is ERROR_WAIT_NO_CHILDREN, a process that is no child
    /// ERROR_INVALID_PROCID.
    #[test]
    fn dos_wait_child_codes_follow_bseerr() {
        use super::super::constants::*;
        let l = Loader::new_mock();
        assert_eq!(l.dos_wait_child(1, 1, 0x3000, 0x3010, 0), ERROR_WAIT_NO_CHILDREN, "NOWAIT, no children");
        assert_eq!(l.dos_wait_child(1, 0, 0x3000, 0x3010, 0), ERROR_WAIT_NO_CHILDREN, "WAIT, no children");
        assert_eq!(l.dos_wait_child(0, 1, 0x3000, 0x3010, 4242), ERROR_INVALID_PROCID);
    }

    /// A program the host does not start is named as the failing object,
    /// waited for or not. The host refuses an environment variable of 128 KB
    /// or more, which an environment of nearly 64 KB becomes when each byte
    /// is escaped to two.
    #[test]
    fn a_program_the_host_refuses_is_named() {
        use super::super::constants::*;
        use super::super::inherit::{own_depth, MAX_ENV_BLOCK, MAX_PROCESS_DEPTH};
        if own_depth() >= MAX_PROCESS_DEPTH { return; }
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let c = super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2, Box::new(c));
        std::fs::write(dir.path().join("APP.EXE"), [b"LX".as_slice(), &[0; 200]].concat()).unwrap();
        let (p_name, p_obj, p_env) = (0x3000u32, 0x3100u32, 0x1_0000u32);
        loader.guest_write_bytes(p_name, b"C:\\APP.EXE\0").unwrap();
        let mut env = b"A=".to_vec();
        env.resize(MAX_ENV_BLOCK - 4, 1);
        env.extend([0, 0]);
        loader.guest_write_bytes(p_env, &env).unwrap();
        for flag in [EXEC_SYNC, EXEC_ASYNC, EXEC_ASYNCRESULT, EXEC_BACKGROUND] {
            loader.guest_write_bytes(p_obj, &[0xFF; 32]).unwrap();
            assert_eq!(loader.dos_exec_pgm(p_obj, 32, flag, 0, p_env, 0, p_name), ERROR_BAD_ENVIRONMENT, "execFlag {flag}");
            assert_eq!(loader.read_guest_string(p_obj), "C:\\APP.EXE", "execFlag {flag}");
        }
    }

    #[test]
    fn test_process_manager_add_child() {
        let mut mgr = ProcessManager::new();
        // Spawn a trivial child process
        let child = std::process::Command::new("true").spawn().unwrap();
        let pid = mgr.add_child(child);
        assert!(pid >= 100);
        assert!(mgr.children.contains_key(&pid));
    }

    /// Code review 2026-12-04: an ended child whose result is discarded
    /// (EXEC_ASYNC, EXEC_BACKGROUND) is forgotten and no longer counts; one
    /// whose result is kept (EXEC_ASYNCRESULT) stays for DosWaitChild but
    /// does not count as running either.
    #[test]
    fn ended_children_with_discarded_results_are_reaped() {
        let mut mgr = ProcessManager::new();
        mgr.insert_child_discarding(200, std::process::Command::new("true").spawn().unwrap());
        mgr.insert_child(201, std::process::Command::new("true").spawn().unwrap());
        mgr.insert_child(202, std::process::Command::new("sleep").arg("5").spawn().unwrap());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut ended = Vec::new();
        let running = loop {
            let (e, running) = mgr.reap_discarded();
            ended.extend(e);
            if (ended.len() == 1 && running == 1) || std::time::Instant::now() > deadline { break running; }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(ended.len(), 1);
        assert!(!mgr.children.contains_key(&200), "forgotten");
        assert!(mgr.children.contains_key(&201), "kept for DosWaitChild");
        assert_eq!(running, 1, "only the sleeping one runs");
        let _ = mgr.take_child(202).map(|mut c| { let _ = c.kill(); c.wait() });
    }

    #[test]
    fn test_process_manager_take_child() {
        let mut mgr = ProcessManager::new();
        let child = std::process::Command::new("true").spawn().unwrap();
        let pid = mgr.add_child(child);
        let taken = mgr.take_child(pid);
        assert!(taken.is_some());
        assert!(!mgr.children.contains_key(&pid));
        // Wait to reap
        taken.unwrap().wait().unwrap();
    }

    #[test]
    fn test_process_manager_wait_any() {
        let mut mgr = ProcessManager::new();
        let child = std::process::Command::new("true").spawn().unwrap();
        let pid = mgr.add_child(child);
        // Give it a moment to finish
        std::thread::sleep(std::time::Duration::from_millis(100));
        let result = mgr.wait_any();
        assert!(result.is_some());
        let (rpid, _, status) = result.unwrap();
        assert_eq!(rpid, pid);
        assert_eq!(status.code(), Some(0));
    }

    /// DosWaitChild(DCWA_PROCESSTREE) returns once a child ends. It used to
    /// lock the process manager again while the `if let` scrutinee's guard
    /// was still held, a deadlock that hung 4OS2 after every external
    /// program.
    #[test]
    fn test_dos_wait_child_any_child_returns() {
        let loader = std::sync::Arc::new(Loader::new_mock());
        let child = std::process::Command::new("true").spawn().unwrap();
        let pid = loader.shared.process_mgr.lock_or_recover().add_child(child);
        let (p_res, p_pid) = (0x3000u32, 0x3010u32);
        let l = loader.clone();
        let waiter = std::thread::spawn(move || l.dos_wait_child(1, 0, p_res, p_pid, 0));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !waiter.is_finished() {
            assert!(std::time::Instant::now() < deadline, "DosWaitChild did not return");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(waiter.join().unwrap(), 0);
        assert_eq!(loader.guest_read::<u32>(p_pid), Some(pid));
        assert_eq!(loader.guest_read::<u32>(p_res.wrapping_add(4)), Some(0), "exit code of `true`");
    }

    /// Code review 2026-12-08: DCWA_PROCESSTREE waits for the child its
    /// pid names, not whichever ended first; a wait for any child skips
    /// children whose result is discarded (EXEC_ASYNC) and ends with
    /// ERROR_WAIT_NO_CHILDREN once only such children have ended; bad
    /// actions and options are refused.
    #[test]
    fn dos_wait_child_waits_for_the_child_it_names() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (p_res, p_pid) = (0x3000u32, 0x3010u32);
        let spawn = |prog: &str, arg: &str| std::process::Command::new(prog).arg(arg).spawn().unwrap();
        let sleeper = spawn("sleep", "30");
        let sleeper_host = sleeper.id();
        let ender = spawn("true", "x");
        {
            let mut procs = loader.shared.process_mgr.lock_or_recover();
            procs.insert_child(301, sleeper);
            procs.insert_child(302, ender);
        }
        // 302 has ended (`true`), 301 still runs: the tree
        // of 301 is not complete.
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(loader.dos_wait_child(DCWA_PROCESSTREE, 1, p_res, p_pid, 301), ERROR_CHILD_NOT_COMPLETE);
        assert_eq!(loader.dos_wait_child(DCWA_PROCESSTREE, 1, p_res, p_pid, 302), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(p_pid), Some(302));
        assert_eq!(loader.dos_wait_child(2, 1, p_res, p_pid, 0), ERROR_INVALID_DATA, "action");
        assert_eq!(loader.dos_wait_child(DCWA_PROCESS, 2, p_res, p_pid, 0), ERROR_INVALID_DATA, "option");
        // A discarded child that ended is not returned for pid 0.
        let discarded = spawn("true", "x");
        loader.shared.process_mgr.lock_or_recover().insert_child_discarding(303, discarded);
        std::thread::sleep(std::time::Duration::from_millis(200));
        loader.guest_write::<u32>(p_pid, 0).unwrap();
        assert_eq!(loader.dos_wait_child(DCWA_PROCESS, 1, p_res, p_pid, 0), ERROR_CHILD_NOT_COMPLETE, "301 runs");
        assert_eq!(loader.guest_read::<u32>(p_pid), Some(0), "303 not returned");
        let mut sleeper = loader.shared.process_mgr.lock_or_recover().take_child(301).unwrap();
        assert_eq!(sleeper.id(), sleeper_host);
        let _ = sleeper.kill();
        let _ = sleeper.wait();
        assert_eq!(loader.dos_wait_child(DCWA_PROCESS, 0, p_res, p_pid, 0), ERROR_WAIT_NO_CHILDREN,
                   "only an ended discarded child was left");
    }

    /// The child of DosExecPgm gets the argument block's strings, the
    /// given environment (or the parent's own).
    #[test]
    fn test_child_startup_variables() {
        use super::super::inherit::{unescape, ARG0_ENV, ARGS_ENV, ENV_ENV};
        let loader = Loader::new_mock();
        loader.guest_write_bytes(0x3000, b"C:\\FIND.EXE\0\"Warp\" x\0\0").unwrap();
        loader.guest_write_bytes(0x3100, b"A=1\0B=\x01\0\0").unwrap();
        let mut cmd = std::process::Command::new("true");
        loader.set_child_startup(&mut cmd, 0x3000, &loader.read_env_block(0x3100));
        let envs: std::collections::HashMap<_, _> = cmd.get_envs()
            .filter_map(|(k, v)| v.map(|v| (k.to_string_lossy().into_owned(), unescape(v)))).collect();
        assert_eq!(envs[ARG0_ENV], b"C:\\FIND.EXE");
        assert_eq!(envs[ARGS_ENV], b"\"Warp\" x");
        assert_eq!(envs[ENV_ENV], b"A=1\0B=\x01\0");
        // NULL pEnv: the parent's environment from its PIB.
        loader.guest_write_bytes(0x3200, b"P=2\0\0").unwrap();
        loader.guest_write::<u32>(super::super::constants::PIB_BASE + super::super::constants::PIB_ENV_OFFSET, 0x3200).unwrap();
        let mut cmd = std::process::Command::new("true");
        loader.set_child_startup(&mut cmd, 0, &loader.own_environment());
        let env = cmd.get_envs().find(|(k, _)| *k == ENV_ENV).and_then(|(_, v)| v).map(unescape);
        assert_eq!(env.as_deref(), Some(&b"P=2\0"[..]));
    }

    /// A standard handle the parent redirected to a file is passed to the
    /// child as that host file; the console is relayed (piped).
    #[test]
    fn test_child_stdio_follows_redirection() {
        let dir = tempfile::tempdir().unwrap();
        let loader = Loader::new_mock();
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        assert!(matches!(loader.child_stdio(1), ChildStdio::Console));
        let hf = {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            let (hf, _) = dm.open_file("C:\\child.txt", super::super::vfs::OpenMode::WriteOnly,
                super::super::vfs::SharingMode::DenyNone, super::super::vfs::OpenFlags::from_raw(0x12),
                super::super::vfs::FileAttribute::NORMAL).unwrap();
            dm.dup_file(hf, Some(1)).unwrap();
            hf
        };
        assert!(matches!(loader.child_stdio(1), ChildStdio::Host(_)));
        // The child writes into the file through the inherited descriptor.
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "printf child"]);
        loader.set_child_stdio(&mut cmd, false, false);
        assert!(cmd.status().unwrap().success());
        loader.shared.drive_mgr.lock_or_recover().close_file(hf).unwrap();
        assert_eq!(std::fs::read(dir.path().join("child.txt")).unwrap(), b"child");
        // A closed standard handle gives the child nothing.
        loader.shared.drive_mgr.lock_or_recover().mark_std_closed(0);
        assert!(matches!(loader.child_stdio(0), ChildStdio::Closed));
    }
}
