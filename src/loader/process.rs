// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 process management API implementations.
// DosExecPgm, DosWaitChild, DosKillProcess, DosQueryAppType.

use std::process::Command;
use std::io::Read;
use std::sync::Arc;
use log::{debug, warn};

use super::child_start::{NewChild, NotStarted};
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::doscalls::HandleTarget;
use super::session_threads::Life;
use super::threads::DCWW_NOWAIT;

/// The program `warpine` runs as its built-in shell (main.rs): what an
/// asynchronous `DosExecPgm` of CMD.EXE starts.
const BUILTIN_SHELL_ARG: &str = "CMD.EXE";

/// Whether `prog_name` names Warpine's built-in shell, CMD.EXE (or
/// OS2SHELL.EXE), in any folder.
fn is_builtin_shell(prog_name: &str) -> bool {
    let base = prog_name.rsplit(['\\', '/']).next().unwrap_or(prog_name);
    base.eq_ignore_ascii_case("CMD.EXE") || base.eq_ignore_ascii_case("OS2SHELL.EXE")
}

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

/// What a child process gets for one of its standard handles.
enum ChildStdio {
    /// The parent's console: the child's output is relayed into it.
    Console,
    /// A host file or pipe the parent's handle was redirected to.
    Host(std::process::Stdio),
    /// The parent closed the handle.
    Closed,
}

/// Why a 16-bit program is refused (ADR-0220; Warpine's own words).
pub const NO_16_BIT_PROGRAMS: &str =
    "it is a 16-bit OS/2 1.x program, and Warpine no longer runs those (the real OS/2 does, in a virtual machine)";

/// The signature of `file`'s new header: at the MZ header's `e_lfanew`, or
/// at the file's start without an MZ stub. The file is left at its start,
/// where the parsers read from.
pub(crate) fn new_header_signature(file: &mut (impl Read + std::io::Seek + ?Sized)) -> Option<[u8; 2]> {
    let found = signature_in(file);
    file.rewind().ok()?;
    found
}

/// [`new_header_signature`], leaving the file where it read last.
fn signature_in(file: &mut (impl Read + std::io::Seek + ?Sized)) -> Option<[u8; 2]> {
    /// `e_lfanew`'s place in the MZ header.
    const E_LFANEW: u64 = 0x3C;
    let mut sig_at = |at: u64| {
        let mut sig = [0u8; 2];
        file.seek(std::io::SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut sig).ok().map(|()| sig)
    };
    let first = sig_at(0)?;
    if &first != b"MZ" { return Some(first); }
    let (low, high) = (sig_at(E_LFANEW)?, sig_at(E_LFANEW + 2)?);
    sig_at(u64::from(u32::from_le_bytes([low[0], low[1], high[0], high[1]])))
}

/// Whether program file `file` is a 16-bit (NE) one.
pub(super) fn is_16_bit(shared: &super::SharedState, file: &ProgramFile) -> bool {
    file.module().open(shared).ok().and_then(|mut f| new_header_signature(&mut *f)) == Some(*b"NE")
}

/// Whether program file `file` is a file that starts like an OS/2
/// executable (an MZ stub, or a bare LX or WE header) and is no 16-bit program
/// (ADR-0220), or a package
/// (ADR-0165: a `.WAP` file, a ZIP file's signature), which a child
/// `warpine` runs as its program.
pub(super) fn is_executable(shared: &super::SharedState, file: &ProgramFile) -> bool {
    let package = match file {
        ProgramFile::Host(p) => {
            if !p.is_file() { return false; }
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wap"))
        }
        ProgramFile::Packaged { .. } | ProgramFile::InPackage { .. } => false,
    };
    let mut sig = [0u8; 2];
    file.module().open(shared).and_then(|mut f| f.read_exact(&mut sig)).is_ok()
        && (matches!(&sig, b"MZ" | b"LX" | b"WE") && !is_16_bit(shared, file) || package && &sig == b"PK")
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

        let program = match self.program_to_run(&prog_name) {
            Ok(program) => program,
            Err(code) => {
                self.report_failing_name(p_objname, cb_objname, &prog_name);
                return code;
            }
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
        let env = if p_env != 0 { self.read_env_block(p_env) } else { self.own_environment() };
        self.set_child_startup(&mut new.cmd, p_arg, &env);

        match exec_flag {
            EXEC_SYNC => match self.run_and_wait(new) {
                Ok(Some(exit_code)) => {
                    if p_res != 0 {
                        // How it ended, as DosWaitChild reports it (code
                        // review 2026-12-04: always 0).
                        self.write_out::<u32>(p_res, self.child_termination_code(pid, exit_code));
                        self.write_out::<u32>(p_res.wrapping_add(4), exit_code);
                    }
                    NO_ERROR
                }
                Ok(None) => ERROR_FILE_NOT_FOUND,
                Err(e) => {
                    warn!("  DosExecPgm: spawn failed: {}", e);
                    self.report_failing_name(p_objname, cb_objname, &prog_name);
                    ERROR_FILE_NOT_FOUND
                }
            },
            EXEC_ASYNC | EXEC_ASYNCRESULT | EXEC_BACKGROUND => match self.run_beside(new, exec_flag) {
                Ok(()) => {
                    // "The PID is stored in the codeTerminate field"
                    // (CP Reference, EXEC_ASYNC / EXEC_ASYNCRESULT).
                    if p_res != 0 {
                        self.write_out::<u32>(p_res, pid);
                        self.write_out::<u32>(p_res.wrapping_add(4), 0);
                    }
                    NO_ERROR
                }
                Err(e) => {
                    warn!("  DosExecPgm: spawn failed: {}", e);
                    self.report_failing_name(p_objname, cb_objname, &prog_name);
                    ERROR_FILE_NOT_FOUND
                }
            },
            _ => {
                warn!("  DosExecPgm: unsupported execFlag={}", exec_flag);
                ERROR_INVALID_FUNCTION
            }
        }
    }

    /// The program `DosExecPgm` is asked to run, or its error.
    fn program_to_run(&self, prog_name: &str) -> Result<ProgramFile, u32> {
        // CMD.EXE / OS2SHELL.EXE are Warpine's built-in shell: a child
        // process as any other (`warpine CMD.EXE`: main.rs), with its own
        // process id for DosWaitChild and DosKillProcess (code review
        // 2026-12-08). Run synchronously from a program in a window it gets
        // the window's keys (`key_relay.rs`, ADR-0014 addendum), so it no
        // longer runs in this process.
        if is_builtin_shell(prog_name) { return Ok(ProgramFile::Host(std::path::PathBuf::from(BUILTIN_SHELL_ARG))); }
        let Some(program) = self.resolve_program(prog_name) else {
            warn!("  DosExecPgm: cannot resolve '{}' via VFS", prog_name);
            return Err(ERROR_FILE_NOT_FOUND);
        };
        // A 16-bit program is no longer run (ADR-0220): refused here,
        // before a child is made.
        if is_16_bit(&self.shared, &program) {
            warn!("  DosExecPgm: '{prog_name}': {NO_16_BIT_PROGRAMS}");
            return Err(ERROR_BAD_EXE_FORMAT);
        }
        // Nor is what cannot be a program: a folder, a text (ADR-0244: the
        // call said NO_ERROR, and the child ended at once).
        if !is_executable(&self.shared, &program) {
            warn!("  DosExecPgm: '{prog_name}' is no program");
            return Err(ERROR_BAD_EXE_FORMAT);
        }
        // Nor a WE program that needs calls WE programs do not have
        // (ADR-0245). A DLL it lacks is found out by its own process.
        if let Some((code, why)) = self.refused_for_calls(&program) {
            warn!("  DosExecPgm: {why}");
            return Err(code);
        }
        Ok(program)
    }

    /// The error of WE program `program` that needs calls Warpine does not
    /// have, and its message.
    pub(super) fn refused_for_calls(&self, program: &ProgramFile) -> Option<(u32, String)> {
        let module = program.module();
        let mut file = module.open(&self.shared).ok()?;
        if new_header_signature(&mut *file) != Some(*b"WE") { return None; }
        file.rewind().ok()?;
        let lx = crate::lx::LxFile::parse_any(&mut file).ok()?;
        super::missing::refused_program(&module.file_name().to_ascii_uppercase(), &lx)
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
    fn run_and_wait(&self, mut new: NewChild) -> std::io::Result<Option<u32>> {
        // The handles the child inherits; kept open until it has started.
        let child_handles = self.child_handles(new.takes_files);
        child_handles.apply(&mut new.cmd);
        let mut relay = self.set_child_stdio(&mut new.cmd, true, true);
        let spawned = new.spawn();
        if let Some(r) = relay.as_mut() { r.spawned(); }
        drop(child_handles);
        let mut child = spawned?;
        // The child's output is relayed on this thread until it closes it,
        // then the child is waited for: no host thread the host could
        // refuse (security review 2026-12-08).
        if let Some(pipe) = child.stdout.take() { relay_pipe_to_vio(pipe, self.shared.clone()); }
        let host = child.id();
        let status = child.wait();
        // The window's keys are this process's again.
        drop(relay);
        match status {
            Ok(status) => Ok(Some(self.shared.child_exit_code(host, status).unwrap_or(1))),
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

    /// The file of program `prog_name` (DosExecPgm, WinStartApp,
    /// DosQueryAppType): resolved via the DriveManager VFS (C:\ → host
    /// path, case-insensitive lookup, per-drive current directory, etc.).
    /// The program's own OS/2 name (what a shell starts to run a copy of
    /// itself, as 4OS2 does for a pipe) is its host executable. A package's
    /// process finds the programs in its package's folder there (ADR-0165).
    pub(crate) fn resolve_program(&self, prog_name: &str) -> Option<ProgramFile> {
        if let Some(found) = self.packaged_program(prog_name) { return Some(found); }
        if let Some(found) = self.program_in_package(prog_name) { return Some(found); }
        let own = (!prog_name.is_empty() && prog_name.eq_ignore_ascii_case(&self.os2_exe_path()))
            .then(|| std::fs::canonicalize(&*self.shared.exe_name.lock_or_recover()).ok())
            .flatten();
        own.or_else(|| self.shared.drive_mgr.lock_or_recover().resolve_to_host_path(prog_name)).map(ProgramFile::Host)
    }

    /// `prog_name` as a program in this process's package: a file in the
    /// package's folder.
    fn packaged_program(&self, prog_name: &str) -> Option<ProgramFile> {
        let folder = self.shared.package_folder.lock_or_recover().clone()?;
        let dm = self.shared.drive_mgr.lock_or_recover();
        let os2 = dm.qualified_name(prog_name).ok()?;
        let rel = os2.get(..folder.len()).filter(|f| f.eq_ignore_ascii_case(&folder))
            .and_then(|_| os2[folder.len()..].strip_prefix('\\')).filter(|r| !r.is_empty())?;
        if !dm.is_file_path(&os2) { return None; }
        let package = std::fs::canonicalize(&*self.shared.exe_name.lock_or_recover()).ok()?;
        Some(ProgramFile::Packaged { package, program: rel.replace('\\', "/"), os2 })
    }

    /// `prog_name` as a program inside a package, named from outside it
    /// (ADR-0170 addendum): a folder of its OS/2 path is a `.WAP` file, and
    /// the rest of the path names a file in that package
    /// (`C:\WARPINE\APPS\X.WAP\BIN\TOOL.EXE`). The package runs it
    /// under its own manifest, as it runs its main program.
    fn program_in_package(&self, prog_name: &str) -> Option<ProgramFile> {
        program_in_package_at(&self.shared, prog_name)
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
                    Err(_) => return ERROR_INVALID_HANDLE,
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
                let code = self.shared.child_exit_code(host, status).unwrap_or(1);
                if p_res != 0 {
                    self.write_out::<u32>(p_res, self.child_termination_code(pid, code));
                    self.write_out::<u32>(p_res.wrapping_add(4), code);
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
        if p_objname == 0 || cb_objname == 0 { return; }
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let bytes = super::codepage::cp_encode(name, cp);
        let n = bytes.len().min(cb_objname as usize - 1);
        self.write_out_bytes(p_objname, &bytes[..n]);
        self.write_out::<u8>(p_objname.wrapping_add(n as u32), 0);
    }

    /// DosQueryAppType (ordinal 323): query application type.
    ///
    /// Resolves the path through the DriveManager VFS (same as DosExecPgm /
    /// DosFindFirst), then inspects the MZ/LX/NE signature to determine the
    /// OS/2 application-type flags.
    pub fn dos_query_app_type(&self, psz_name: u32, p_flags: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if p_flags != 0 && !self.guest_output_ok(p_flags, 4) { return ERROR_INVALID_PARAMETER; }
        let name = self.read_guest_string(psz_name);
        debug!("  DosQueryAppType('{}')", name);

        // As DosExecPgm finds it: the program's own name is its file.
        let Some(path) = self.resolve_program(&name) else { return ERROR_FILE_NOT_FOUND };
        // A program in a package is read through its drive.
        let Ok(mut f) = path.module().open(&self.shared) else { return ERROR_FILE_NOT_FOUND };

        // Detect executable type from MZ stub + secondary signature.
        // FAPPTYP_* flags (OS/2 Toolkit header values):
        //   0x0001 NOTWINDOWCOMPAT  — text-mode OS/2 32-bit app
        //   0x0002 WINDOWCOMPAT     — PM-capable OS/2 app
        //   0x0003 WINDOWAPI        — PM app
        //   0x0010 DLL              — dynamic link library
        //   0x0020 DOS              — real-mode DOS app
        let app_type = {
            use std::io::SeekFrom;
            let mut mz = [0u8; 64];
            if f.read_exact(&mut mz).is_ok() && mz[0] == b'M' && mz[1] == b'Z' {
                // Read e_lfanew (offset 0x3C) to find secondary header
                let e_lfanew = u32::from_le_bytes([mz[60], mz[61], mz[62], mz[63]]);
                let mut sig = [0u8; 2];
                if f.seek(SeekFrom::Start(e_lfanew as u64)).is_ok()
                    && f.read_exact(&mut sig).is_ok()
                {
                    match &sig {
                        // A WE program (ADR-0180 addendum): a text-mode one,
                        // marked as Warpine's 64-bit format.
                        b"WE" => FAPPTYP_NOTWINDOWCOMPAT | WRP_FAPPTYP_WE,
                        b"LX" => 1, // FAPPTYP_NOTWINDOWCOMPAT — OS/2 32-bit LX
                        b"NE" => 1, // OS/2 16-bit NE
                        b"PE" => 0, // PE — not an OS/2 app
                        _    => 1, // Unknown secondary — assume OS/2
                    }
                } else {
                    1 // MZ only, no secondary header — treat as OS/2
                }
            } else {
                0 // not an MZ executable
            }
        };

        if p_flags != 0 {
            self.write_out::<u32>(p_flags, app_type);
        }
        NO_ERROR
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
        use super::ProgramFile;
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
    use super::{split_package_name, ChildStdio, ProgramFile};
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

    /// DosQueryAppType resolves paths through the DriveManager VFS and
    /// classifies MZ+LX executables as FAPPTYP_NOTWINDOWCOMPAT (1).
    #[test]
    fn test_dos_query_app_type_lx_exe() {
        let path = "samples/hello/hello.exe";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        // Mount C: → samples/hello/ so "C:\hello.exe" resolves correctly
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new("samples/hello".into()).unwrap()));
        }
        // Write "C:\hello.exe" into guest memory at address 0x3000
        let name = b"C:\\hello.exe\0";
        loader.guest_write_bytes(0x3000, name).unwrap();
        let p_flags = 0x3100u32;
        loader.guest_write::<u32>(p_flags, 0xDEAD).unwrap();

        let rc = loader.dos_query_app_type(0x3000, p_flags);
        assert_eq!(rc, 0, "DosQueryAppType should return NO_ERROR");
        let flags = loader.guest_read::<u32>(p_flags).unwrap();
        assert_eq!(flags, 1, "LX exe should be FAPPTYP_NOTWINDOWCOMPAT (1)");
    }

    /// A name through a package's file (ADR-0170 addendum) splits at its
    /// first folder ending in `.WAP`, any case; without the rest, or
    /// without such a folder, it is no such name.
    #[test]
    fn names_through_a_package_split_at_the_wap() {
        assert_eq!(split_package_name("C:\\APPS\\X.WAP\\BIN\\T.EXE"), Some(("C:\\APPS\\X.WAP", "BIN\\T.EXE")));
        assert_eq!(split_package_name("C:\\APPS\\x.wap\\T.EXE"), Some(("C:\\APPS\\x.wap", "T.EXE")));
        assert_eq!(split_package_name("C:\\A.WAP\\B.WAP\\T.EXE"), Some(("C:\\A.WAP", "B.WAP\\T.EXE")), "the first one");
        assert_eq!(split_package_name("C:\\APPS\\X.WAP"), None, "the package itself");
        assert_eq!(split_package_name("C:\\APPS\\X.WAP\\"), None);
        assert_eq!(split_package_name("C:\\APPS\\XWAP\\T.EXE"), None);
        assert_eq!(split_package_name("C:\\.WAP\\T.EXE"), Some(("C:\\.WAP", "T.EXE")));
        assert_eq!(split_package_name(".WAP\\T.EXE"), Some((".WAP", "T.EXE")));
    }

    /// A program inside a package's file, named from outside it
    /// (ADR-0170 addendum): `DosExecPgm`, `WinStartApp` and
    /// `DosQueryAppType` find it and read it from inside the package; a
    /// file it does not hold, a path out of it, a folder, or the same name
    /// through a file that is no package find nothing.
    #[test]
    fn a_program_inside_a_package_is_named_through_its_file() {
        // An MZ stub whose e_lfanew (0x3C) points at an LX header.
        let mut tool = vec![0u8; 0x42];
        tool[..2].copy_from_slice(b"MZ");
        tool[0x3C] = 0x40;
        tool[0x40..].copy_from_slice(b"LX");
        let files: Vec<(String, Vec<u8>)> = [("WAP.TOML", &b"[package]\n"[..]), ("BIN/Tool.EXE", &tool[..]), ("BIN/NOTE.TXT", b"note")]
            .iter().map(|(n, d)| (n.to_string(), d.to_vec())).collect();
        let c = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(c.path().join("APPS")).unwrap();
        std::fs::write(c.path().join("APPS/X.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        std::fs::write(c.path().join("APPS/JUNK.WAP"), b"not a package").unwrap();
        let loader = Loader::new_mock();
        loader.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        let wap = c.path().join("APPS/X.WAP").canonicalize().unwrap();
        let found = loader.resolve_program("c:\\apps\\x.wap\\bin\\tool.exe");
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&wap).unwrap();
        let identity = (meta.dev(), meta.ino());
        assert_eq!(found, Some(ProgramFile::InPackage { package: wap.clone(), program: "BIN/Tool.EXE".into(), identity }),
                   "spelled as the package spells it, with the file's identity");
        let mut bytes = Vec::new();
        found.unwrap().module().open(&loader.shared).unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, tool, "read from inside the package");
        loader.shared.drive_mgr.lock_or_recover().set_current_dir("C:\\APPS").unwrap();
        assert!(loader.resolve_program("X.WAP\\BIN\\TOOL.EXE").is_some(), "relative to the current directory");
        for none in ["C:\\APPS\\X.WAP\\BIN\\NONE.EXE", "C:\\APPS\\X.WAP\\BIN", "C:\\APPS\\X.WAP\\..\\X.WAP",
                     "C:\\APPS\\JUNK.WAP\\BIN\\TOOL.EXE", "C:\\APPS\\NONE.WAP\\BIN\\TOOL.EXE"] {
            assert!(!matches!(loader.resolve_program(none), Some(ProgramFile::InPackage { .. })), "{none}");
        }
        // Its type, read from inside the package; a file there that is no
        // program is not one.
        loader.guest_write_bytes(0x3000, b"C:\\APPS\\X.WAP\\BIN\\TOOL.EXE\0").unwrap();
        loader.guest_write::<u32>(0x3100, 0xDEAD).unwrap();
        assert_eq!(loader.dos_query_app_type(0x3000, 0x3100), 0);
        assert_eq!(loader.guest_read::<u32>(0x3100).unwrap(), 1);
        loader.guest_write_bytes(0x3000, b"C:\\APPS\\X.WAP\\BIN\\NOTE.TXT\0").unwrap();
        assert_eq!(loader.dos_query_app_type(0x3000, 0x3100), 0);
        assert_eq!(loader.guest_read::<u32>(0x3100).unwrap(), 0);
        // The child runs the package with the program named.
        let mut cmd = std::process::Command::new("true");
        ProgramFile::InPackage { package: wap.clone(), program: "BIN/Tool.EXE".into(), identity }.command_arg(&mut cmd);
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), [std::ffi::OsStr::new("--"), wap.as_os_str()], "no option of Warpine's");
        let value = super::super::inherit::package_identity_value(identity);
        assert!(cmd.get_envs().any(|(k, v)| k == super::super::inherit::PACKAGE_IDENTITY_ENV && v == Some(std::ffi::OsStr::new(&value))),
                "the child is told which file it may run");
        assert_eq!(super::super::inherit::parse_package_identity(&value), Some(identity));
        assert_eq!(super::super::inherit::parse_package_identity("12"), None);
        assert!(cmd.get_envs().any(|(k, v)| k == super::super::inherit::PACKAGE_PROGRAM_ENV && v == Some(std::ffi::OsStr::new("BIN/Tool.EXE"))));
    }

    #[test]
    fn test_dos_query_app_type_missing_file() {
        let loader = Loader::new_mock();
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new("samples/hello".into()).unwrap()));
        }
        let name = b"C:\\nonexistent_xyz.exe\0";
        loader.guest_write_bytes(0x3000, name).unwrap();
        let rc = loader.dos_query_app_type(0x3000, 0);
        assert_eq!(rc, 2, "missing file should return ERROR_FILE_NOT_FOUND (2)");
    }

    /// ADR-0220: a 16-bit program is refused by its header alone, before a
    /// child is made, with its name as the failing object; DosQueryAppType
    /// still tells what it is.
    #[test]
    fn a_16_bit_program_is_not_started() {
        use super::new_header_signature;
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let c = super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2, Box::new(c));
        let mut ne = vec![0u8; 0x90];
        ne[..2].copy_from_slice(b"MZ");
        ne[0x3C] = 0x80;
        ne[0x80..0x82].copy_from_slice(b"NE");
        std::fs::write(dir.path().join("OLD.EXE"), &ne).unwrap();
        let (p_name, p_obj, p_type) = (0x3000u32, 0x3100u32, 0x3200u32);
        loader.guest_write_bytes(p_name, b"C:\\OLD.EXE\0").unwrap();
        let started = loader.dos_exec_pgm(p_obj, 32, 0, 0, 0, 0, p_name);
        assert_eq!(started, ERROR_BAD_EXE_FORMAT);
        assert_eq!(loader.read_guest_string(p_obj), "C:\\OLD.EXE");
        assert_eq!(loader.dos_query_app_type(p_name, p_type), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(p_type), Some(FAPPTYP_NOTWINDOWCOMPAT));
        // Its signature is found without a stub too, and never past the end.
        let sig = |b: &[u8]| new_header_signature(&mut std::io::Cursor::new(b));
        assert_eq!(sig(b"NE\0\0"), Some(*b"NE"));
        assert_eq!(sig(&ne[..0x81]), None);
        assert_eq!(sig(b"MZ"), None);
        assert_eq!(sig(b""), None);
        // The file is back at its start (LIBCN0.DLL did not load).
        let mut file = std::io::Cursor::new(b"LX\0\0");
        assert_eq!((new_header_signature(&mut file), file.position()), (Some(*b"LX"), 0));
    }

    /// A program may have no MZ stub, at both widths.
    #[test]
    fn a_program_without_a_stub_is_one() {
        let loader = super::super::Loader::new_mock();
        let folder = tempfile::tempdir().unwrap();
        for (head, is_one) in [(b"LX", true), (b"WE", true), (b"NE", false), (b"PK", false)] {
            let path = folder.path().join("a.exe");
            std::fs::write(&path, [head.as_slice(), &[0; 200]].concat()).unwrap();
            assert_eq!(super::is_executable(&loader.shared, &ProgramFile::Host(path)), is_one, "{head:?}");
        }
    }

    /// ADR-0244: what cannot be a program is refused before a child is made
    /// (the call said NO_ERROR for a folder, and the child ended at once).
    #[test]
    fn a_folder_or_a_text_is_not_started() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let c = super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2, Box::new(c));
        std::fs::create_dir(dir.path().join("FOLDER")).unwrap();
        std::fs::write(dir.path().join("TEXT.EXE"), b"no program").unwrap();
        let (p_name, p_obj) = (0x3000u32, 0x3100u32);
        for name in ["C:\\FOLDER", "C:\\TEXT.EXE"] {
            loader.guest_write_bytes(p_name, format!("{name}\0").as_bytes()).unwrap();
            assert_eq!(loader.dos_exec_pgm(p_obj, 32, EXEC_ASYNC, 0, 0, 0, p_name), ERROR_BAD_EXE_FORMAT, "{name}");
            assert_eq!(loader.read_guest_string(p_obj), name);
        }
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
        std::fs::write(dir.path().join("APP.EXE"), b"LX\0\0").unwrap();
        let (p_name, p_obj, p_env) = (0x3000u32, 0x3100u32, 0x1_0000u32);
        loader.guest_write_bytes(p_name, b"C:\\APP.EXE\0").unwrap();
        let mut env = b"A=".to_vec();
        env.resize(MAX_ENV_BLOCK - 4, 1);
        env.extend([0, 0]);
        loader.guest_write_bytes(p_env, &env).unwrap();
        for flag in [EXEC_SYNC, EXEC_ASYNC, EXEC_ASYNCRESULT, EXEC_BACKGROUND] {
            loader.guest_write_bytes(p_obj, &[0xFF; 32]).unwrap();
            assert_eq!(loader.dos_exec_pgm(p_obj, 32, flag, 0, p_env, 0, p_name), ERROR_FILE_NOT_FOUND, "execFlag {flag}");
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

    /// CMD.EXE and OS2SHELL.EXE in any folder and case are the built-in
    /// shell.
    #[test]
    fn the_builtin_shell_is_found_by_its_name() {
        assert!(super::is_builtin_shell("CMD.EXE"));
        assert!(super::is_builtin_shell("C:\\OS2\\cmd.exe"));
        assert!(super::is_builtin_shell("c:/os2/Os2Shell.Exe"));
        assert!(!super::is_builtin_shell("C:\\CMD.EXE\\X.EXE"));
        assert!(!super::is_builtin_shell("XCMD.EXE"));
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

/// A qualified OS/2 name split at its first folder ending in `.WAP`: the
/// package's name and the path after it (not empty); None without one.
pub(crate) fn split_package_name(os2: &str) -> Option<(&str, &str)> {
    let ext = super::vfs_package::PACKAGE_EXTENSION;
    os2.match_indices('\\').map(|(i, _)| i).find(|&i| {
        i >= ext.len() && os2.get(i - ext.len()..i).is_some_and(|e| e.eq_ignore_ascii_case(ext))
    }).map(|i| (&os2[..i], &os2[i + 1..])).filter(|(_, rest)| !rest.is_empty())
}

/// A program inside a `.WAP` file, named from outside the package by its
/// path through the `.WAP` (ADR-0170 addendum): the package's host file
/// (checked beneath its drive's root) and the program's path in it. Used
/// by `DosExecPgm` and CMD.EXE alike.
pub(crate) fn program_in_package_at(shared: &super::SharedState, prog_name: &str) -> Option<ProgramFile> {
    let os2 = shared.drive_mgr.lock_or_recover().qualified_name(prog_name).ok()?;
    let (wap, program) = split_package_name(&os2)?;
    let (host, opened) = {
        let dm = shared.drive_mgr.lock_or_recover();
        (dm.resolve_to_host_path(wap)?, dm.open_host_file(wap, super::vfs::HostOpen::Read).ok()?)
    };
    if !host.is_file() { return None; }
    let package = std::fs::canonicalize(host).ok()?;
    // The path the child is given must name the file opened beneath the
    // drive's root (the same device and inode): a link swapped in after
    // the check leads nowhere (ADR-0009 addendum 2026-12-10).
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (opened.metadata().ok()?, std::fs::metadata(&package).ok()?);
    if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
        log::warn!("SECURITY: {wap}: its host path does not name the file checked; not started");
        return None;
    }
    let program = super::vfs_package::program_in_package(&package, program)?;
    // The child opens the path again: it runs it only if it is this
    // file (ADR-0009 addendum 2026-12-13).
    Some(ProgramFile::InPackage { package, program, identity: (a.dev(), a.ino()) })
}

/// A program's file, as `resolve_program` finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProgramFile {
    /// A host file.
    Host(std::path::PathBuf),
    /// A program of this process's package (ADR-0165): the package's host
    /// file, the program's path in it (`/` between parts) and its OS/2 path.
    Packaged { package: std::path::PathBuf, program: String, os2: String },
    /// A program inside a package named from outside it (ADR-0170
    /// addendum: the `.WAP`'s OS/2 path, then the program's path in it):
    /// the package's host file and the program's path in it.
    /// `identity`: the package file's `(device, inode)` as checked beneath
    /// the drive's root, which the child holds the file it opens to.
    InPackage { package: std::path::PathBuf, program: String, identity: (u64, u64) },
}

impl ProgramFile {
    /// The file as the loader reads it.
    pub(crate) fn module(&self) -> super::lx_loader::ModuleFile {
        match self {
            ProgramFile::Host(p) => super::lx_loader::ModuleFile::Host(p.to_string_lossy().into_owned()),
            ProgramFile::Packaged { os2, .. } => super::lx_loader::ModuleFile::Drive(os2.clone()),
            ProgramFile::InPackage { package, program, .. } => super::lx_loader::ModuleFile::InPackage {
                package: package.to_string_lossy().into_owned(), path: program.clone() },
        }
    }

    /// Whether the program gets the files its starter has open: not when
    /// its manifest or its permissions file says what it may reach (another
    /// package's, `PROG.PERMISSIONS`), as an open file is more than that
    /// (ADR-0247; Warpine's own rule). What it gets as standard input and
    /// output it has all the same.
    pub(crate) fn takes_files(&self) -> bool {
        match self {
            ProgramFile::Packaged { .. } => true,
            ProgramFile::InPackage { .. } => false,
            ProgramFile::Host(p) => !crate::is_package(p) && crate::permissions_file(p).is_none(),
        }
    }

    /// Name the program on a child's command line: its host file, or the
    /// package's with the program named in the child's environment (it
    /// mounts the package and runs that program).
    pub(crate) fn command_arg(&self, cmd: &mut Command) {
        // Never an option of Warpine's, whatever a guest names (ADR-0225).
        cmd.arg(crate::settings::start::END_OF_OPTIONS);
        match self {
            ProgramFile::Host(p) => { cmd.arg(p); }
            ProgramFile::Packaged { package, program, .. } => {
                cmd.arg(package);
                cmd.env(super::inherit::PACKAGE_PROGRAM_ENV, program);
            }
            ProgramFile::InPackage { package, .. } => {
                cmd.arg(package);
                self.package_env(cmd);
            }
        }
    }

    /// The environment a program of a package is started with (its path
    /// in the package; for one named from outside it, the package file's
    /// identity), after `inherit::admit_child`, which takes them from every
    /// child's environment.
    fn package_env(&self, cmd: &mut Command) {
        match self {
            ProgramFile::Host(_) => {}
            ProgramFile::Packaged { program, .. } => { cmd.env(super::inherit::PACKAGE_PROGRAM_ENV, program); }
            ProgramFile::InPackage { program, identity, .. } => {
                cmd.env(super::inherit::PACKAGE_PROGRAM_ENV, program);
                cmd.env(super::inherit::PACKAGE_IDENTITY_ENV, super::inherit::package_identity_value(*identity));
            }
        }
    }
}
