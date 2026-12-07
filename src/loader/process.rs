// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 process management API implementations.
// DosExecPgm, DosWaitChild, DosKillProcess, DosQueryAppType.

use std::process::Command;
use std::io::Read;
use std::sync::Arc;
use log::{debug, warn};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::doscalls::HandleTarget;

/// How often a waiting DosWaitChild looks at its children.
const CHILD_WAIT_POLL: std::time::Duration = std::time::Duration::from_millis(50);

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
    fn set_child_stdio(&self, cmd: &mut Command) {
        use std::process::Stdio;
        match self.child_stdio(0) {
            ChildStdio::Host(s) => { cmd.stdin(s); }
            ChildStdio::Closed => { cmd.stdin(Stdio::null()); }
            ChildStdio::Console => {}
        }
        match self.child_stdio(STDOUT_HANDLE) {
            ChildStdio::Host(s) => { cmd.stdout(s); }
            ChildStdio::Closed => { cmd.stdout(Stdio::null()); }
            ChildStdio::Console => { cmd.stdout(Stdio::piped()); }
        }
        match self.child_stdio(2) {
            ChildStdio::Host(s) => { cmd.stderr(s); }
            ChildStdio::Closed => { cmd.stderr(Stdio::null()); }
            ChildStdio::Console => { cmd.stderr(Stdio::inherit()); }
        }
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
        let prog_name = self.read_guest_string(p_name);
        debug!("  DosExecPgm(prog='{}', execFlag={})", prog_name, exec_flag);

        // Intercept CMD.EXE / OS2SHELL.EXE → run builtin host-Rust shell
        {
            let base = prog_name.split(['\\', '/']).next_back()
                .unwrap_or(&prog_name).to_ascii_uppercase();
            if base == "CMD.EXE" || base == "OS2SHELL.EXE" {
                debug!("  DosExecPgm: intercepted CMD.EXE → builtin shell");
                return self.run_builtin_cmd(p_arg, p_res);
            }
        }

        // Parse the double-null-terminated argument string
        let args = if p_arg != 0 {
            self.parse_double_null_string(p_arg)
        } else {
            Vec::new()
        };
        debug!("    args: {:?}", args);

        let prog_path = {
            match self.resolve_program(&prog_name) {
                Some(p) => p,
                None => {
                    warn!("  DosExecPgm: cannot resolve '{}' via VFS", prog_name);
                    if p_objname != 0 && cb_objname > 0 {
                        let bytes = prog_name.as_bytes();
                        let n = bytes.len().min(cb_objname as usize - 1);
                        self.guest_write_bytes(p_objname, &bytes[..n]);
                        self.guest_write::<u8>(p_objname.wrapping_add(n as u32), 0);
                    }
                    return ERROR_FILE_NOT_FOUND;
                }
            }
        };

        // Find the warpine executable path (ourselves)
        let warpine_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(_) => {
                warn!("  DosExecPgm: cannot find warpine executable");
                return ERROR_FILE_NOT_FOUND;
            }
        };

        // Build command: warpine <child.exe> [args...]
        let mut cmd = Command::new(&warpine_exe);
        // Bounded nesting and number of children (inherit.rs).
        // A slot of the session's THREADS= limit for the child's thread 1
        // is reserved too: ERROR_NO_PROC_SLOTS when there is none.
        // The child's process id is chosen here too (WARPINE_PID): what
        // EXEC_ASYNC returns and DosWaitChild / DosKillProcess take.
        let Ok(slot) = self.admit_child(&mut cmd) else {
            return super::inherit::ERROR_NO_PROC_SLOTS;
        };
        let child_pid = slot.pid;
        prog_path.command_arg(&mut cmd);
        self.set_child_startup(&mut cmd, p_arg, p_env);
        // Pipe handles the child inherits; kept open until it has started.
        let child_handles = self.child_handles();
        child_handles.apply(&mut cmd);

        // Add arguments (skip the first element which is the program name)
        if args.len() > 1 {
            // The second element contains the command line arguments
            let arg_str = &args[1];
            if !arg_str.is_empty() {
                // Split by spaces for individual args
                for a in arg_str.split_whitespace() {
                    cmd.arg(a);
                }
            }
        }

        match exec_flag {
            0 => {
                // EXEC_SYNC: pipe only stdout so the child's program output
                // appears in the same SDL text window (or terminal) as the
                // parent (e.g. 4OS2).  stderr is left inherited so warpine's
                // own diagnostic log messages continue going to the terminal
                // and do NOT clutter the SDL window.
                // The child detects the piped stdout via isatty() and runs in
                // headless mode automatically — no env var required.
                // Standard handles the parent redirected go to the same file
                // or pipe instead.
                self.set_child_stdio(&mut cmd);

                let spawned = cmd.spawn();
                drop(child_handles);
                self.child_started(slot, spawned.as_ref().ok().map(std::process::Child::id));
                match spawned {
                    Ok(mut child) => {
                        let stdout_pipe = child.stdout.take();

                        let shared_out = self.shared.clone();
                        let stdout_thread = stdout_pipe.map(move |pipe| {
                            std::thread::spawn(move || relay_pipe_to_vio(pipe, shared_out))
                        });

                        let host = child.id();
                        let status = child.wait();

                        if let Some(t) = stdout_thread { let _ = t.join(); }

                        match status {
                            Ok(status) => {
                                let exit_code = self.shared.child_exit_code(host, status).unwrap_or(1);
                                if p_res != 0 {
                                    // How it ended, as DosWaitChild reports
                                    // it (code review 2026-12-04: always 0).
                                    self.guest_write::<u32>(p_res, self.child_termination_code(child_pid, exit_code));
                                    self.guest_write::<u32>(p_res.wrapping_add(4), exit_code);
                                }
                                NO_ERROR
                            }
                            Err(e) => {
                                warn!("  DosExecPgm: wait failed: {}", e);
                                ERROR_FILE_NOT_FOUND
                            }
                        }
                    }
                    Err(e) => {
                        warn!("  DosExecPgm: spawn failed: {}", e);
                        if p_objname != 0 && cb_objname > 0 {
                            let bytes = prog_name.as_bytes();
                            let n = bytes.len().min(cb_objname as usize - 1);
                            self.guest_write_bytes(p_objname, &bytes[..n]);
                            self.guest_write::<u8>(p_objname.wrapping_add(n as u32), 0);
                        }
                        ERROR_FILE_NOT_FOUND
                    }
                }
            }
            1 | 2 | 4 => {
                // EXEC_ASYNC / EXEC_ASYNCRESULT / EXEC_BACKGROUND: pipe stdout
                // so the child detects it's not a terminal and skips SDL.
                // stderr inherits so warpine diagnostics reach the terminal.
                // A background relay thread forwards the child's stdout to the
                // parent's VioManager so the output appears in the same SDL
                // text window as the parent (e.g. 4OS2). Redirected standard
                // handles go to their file or pipe instead.
                self.set_child_stdio(&mut cmd);
                let spawned = cmd.spawn();
                drop(child_handles);
                self.child_started(slot, spawned.as_ref().ok().map(std::process::Child::id));
                match spawned {
                    Ok(mut child) => {
                        let stdout_pipe = child.stdout.take();
                        let shared_out = self.shared.clone();
                        let mut proc_mgr = self.shared.process_mgr.lock_or_recover();
                        let pid = child_pid;
                        // EXEC_ASYNC / EXEC_BACKGROUND discard the result:
                        // the child is forgotten once it ends (code review
                        // 2026-12-04: such children filled the 16 slots).
                        if exec_flag == EXEC_ASYNCRESULT {
                            proc_mgr.insert_child(pid, child);
                        } else {
                            proc_mgr.insert_child_discarding(pid, child);
                        }
                        if let Some(pipe) = stdout_pipe {
                            let relay = std::thread::spawn(move || relay_pipe_to_vio(pipe, shared_out));
                            proc_mgr.add_relay_thread(pid, relay);
                        }
                        drop(proc_mgr);
                        // "The PID is stored in the codeTerminate field"
                        // (CP Reference, EXEC_ASYNC / EXEC_ASYNCRESULT).
                        if p_res != 0 {
                            self.guest_write::<u32>(p_res, pid);
                            self.guest_write::<u32>(p_res.wrapping_add(4), 0);
                        }
                        NO_ERROR
                    }
                    Err(e) => {
                        warn!("  DosExecPgm: spawn failed: {}", e);
                        ERROR_FILE_NOT_FOUND
                    }
                }
            }
            _ => {
                self.child_started(slot, None);
                warn!("  DosExecPgm: unsupported execFlag={}", exec_flag);
                ERROR_INVALID_FUNCTION
            }
        }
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
        let os2 = self.shared.drive_mgr.lock_or_recover().qualified_name(prog_name).ok()?;
        let (wap, program) = split_package_name(&os2)?;
        let host = self.shared.drive_mgr.lock_or_recover().resolve_to_host_path(wap)?;
        if !host.is_file() { return None; }
        let package = std::fs::canonicalize(host).ok()?;
        let program = super::vfs_package::program_in_package(&package, program)?;
        Some(ProgramFile::InPackage { package, program })
    }

    /// DosWaitChild (ordinal 280): wait for a child process.
    ///
    /// OS/2 signature: DosWaitChild(action, option, pRes, ppid, pid)
    /// - action: 0=DCWA_PROCESS (specific pid), 1=DCWA_PROCESSTREE (any child)
    /// - option: 0=DCWW_WAIT, 1=DCWW_NOWAIT
    /// - pRes: PRESULTCODES — output: exit info
    /// - ppid: PPID * — output: PID of the child that terminated
    /// - pid:  PID — input: PID to wait for (DCWA_PROCESS only)
    pub fn dos_wait_child(&self, action: u32, option: u32, p_res: u32, p_pid: u32, pid: u32) -> u32 {
        let target_pid = pid;   // 5th arg is the input PID (p_pid is an OUTPUT pointer)
        debug!("  DosWaitChild(action={}, option={}, target_pid={})", action, option, target_pid);

        if action == 0 && target_pid != 0 {
            // DCWA_PROCESS: wait for a specific child. It stays in the table
            // while it runs, so DosKillProcess and DosSendSignalException
            // reach it meanwhile; a signal for this process interrupts the
            // wait (ERROR_INTERRUPT).
            loop {
                let status = {
                    let mut procs = self.shared.process_mgr.lock_or_recover();
                    // Not a child of this process (code review 2026-12-03:
                    // the codes follow <bseerr.h>).
                    let Some(child) = procs.children.get_mut(&target_pid) else { return ERROR_INVALID_PROCID };
                    let host = child.id();
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            procs.take_child(target_pid);
                            // Drop the relay thread handle (detaches it): it ends
                            // on its own at the closed pipe's EOF. Joining it here
                            // could deadlock with the renderer over console_mgr.
                            drop(procs.take_relay_thread(target_pid));
                            drop(procs);
                            self.shared.child_exit_code(host, status).unwrap_or(1)
                        }
                        Ok(None) => {
                            if option == 1 {
                                return ERROR_CHILD_NOT_COMPLETE; // DCWW_NOWAIT
                            }
                            drop(procs);
                            if self.interrupted() { return ERROR_INTERRUPT; }
                            if self.shutting_down() { return ERROR_INVALID_FUNCTION; }
                            std::thread::sleep(CHILD_WAIT_POLL);
                            continue;
                        }
                        Err(_) => return ERROR_INVALID_HANDLE,
                    }
                };
                let code = status;
                if p_res != 0 {
                    self.guest_write::<u32>(p_res, self.child_termination_code(target_pid, code));
                    self.guest_write::<u32>(p_res.wrapping_add(4), code);
                }
                self.guest_write::<u32>(p_pid, target_pid);
                return NO_ERROR;
            }
        } else {
            // DCWA_PROCESSTREE: wait for any child
            if option == 1 {
                // NOWAIT: try all children
                // Bound first: the guard of an `if let` scrutinee lives through the
                // block, which locks process_mgr again (a deadlock before).
                let finished = self.shared.process_mgr.lock_or_recover().wait_any();
                if let Some((pid, host, status)) = finished {
                    let code = self.shared.child_exit_code(host, status).unwrap_or(1) as i32;
                    drop(self.shared.process_mgr.lock_or_recover().take_relay_thread(pid));
                    if p_res != 0 {
                        self.guest_write::<u32>(p_res, self.child_termination_code(pid, code as u32));
                        self.guest_write::<u32>(p_res.wrapping_add(4), code as u32);
                    }
                    self.guest_write::<u32>(p_pid, pid);
                    NO_ERROR
                } else if self.shared.process_mgr.lock_or_recover().children.is_empty() {
                    ERROR_WAIT_NO_CHILDREN
                } else {
                    ERROR_CHILD_NOT_COMPLETE
                }
            } else {
                // WAIT: poll until a child finishes
                loop {
                    if self.interrupted() { return ERROR_INTERRUPT; }
                    if self.shutting_down() { return ERROR_INVALID_FUNCTION; }
                    // Bound first: the guard of an `if let` scrutinee lives through the
                    // block, which locks process_mgr again (a deadlock before).
                    let finished = self.shared.process_mgr.lock_or_recover().wait_any();
                    if let Some((pid, host, status)) = finished {
                        let code = self.shared.child_exit_code(host, status).unwrap_or(1) as i32;
                        drop(self.shared.process_mgr.lock_or_recover().take_relay_thread(pid));
                        if p_res != 0 {
                            self.guest_write::<u32>(p_res, self.child_termination_code(pid, code as u32));
                            self.guest_write::<u32>(p_res.wrapping_add(4), code as u32);
                        }
                        self.guest_write::<u32>(p_pid, pid);
                        return NO_ERROR;
                    }
                    // Check if there are any children at all
                    if self.shared.process_mgr.lock_or_recover().children.is_empty() {
                        return ERROR_WAIT_NO_CHILDREN;
                    }
                    std::thread::sleep(CHILD_WAIT_POLL);
                }
            }
        }
    }

    /// DosQueryAppType (ordinal 323): query application type.
    ///
    /// Resolves the path through the DriveManager VFS (same as DosExecPgm /
    /// DosFindFirst), then inspects the MZ/LX/NE signature to determine the
    /// OS/2 application-type flags.
    pub fn dos_query_app_type(&self, psz_name: u32, p_flags: u32) -> u32 {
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
            self.guest_write::<u32>(p_flags, app_type);
        }
        NO_ERROR
    }

    /// Start the OS/2 program at `os2_path` (a drive path) as a process of
    /// this session that is no program's child (ADR-0162 addendum: the
    /// Workplace Shell started on demand), as [`start_session_process`]
    /// does, with what a `DosExecPgm` child gets from this program: its
    /// environment, current directories and the session's pipe directory.
    pub(crate) fn start_session_program(&self, os2_path: &str) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        start_session_process(&self.shared, os2_path, |cmd| self.set_child_startup(cmd, 0, 0))
    }

    /// Give the child of `DosExecPgm` its command line (`pArg`'s two
    /// strings), its environment (`pEnv`, or this process's own for NULL —
    /// "the child process will inherit the environment of its parent", CP
    /// Reference) and the session's pipe directory.
    fn set_child_startup(&self, cmd: &mut Command, p_arg: u32, p_env: u32) {
        use super::inherit::{escape, join_env, ARG0_ENV, ARGS_ENV, ENV_ENV};
        let (arg0, args) = self.read_arg_block(p_arg);
        cmd.env(ARG0_ENV, escape(&arg0));
        cmd.env(ARGS_ENV, escape(&args));
        // WinStartApp's options are for that program only.
        cmd.env_remove(super::pm_startapp::START_ENV);
        let env_ptr = if p_env != 0 { p_env } else { self.guest_read::<u32>(PIB_BASE + 0x10).unwrap_or(0) };
        let env = if env_ptr != 0 { self.read_env_block(env_ptr) } else { Vec::new() };
        let mut block = join_env(&env);
        block.pop(); // the strings with their NULs; the reader adds the end
        cmd.env(ENV_ENV, escape(&block));
        match self.shared.npipes.lock_or_recover().dir.path() {
            Some(dir) => { cmd.env(super::npipe::PIPE_DIR_ENV, dir); }
            None => { cmd.env_remove(super::npipe::PIPE_DIR_ENV); }
        }
        let cwd = super::inherit::cwd_strings(&self.shared.drive_mgr.lock_or_recover(), None);
        cmd.env(super::inherit::CWD_ENV, escape(&cwd));
    }

    /// Parse a double-null-terminated string from guest memory.
    /// Returns a vector of strings (typically: program name, then arguments).
    pub(crate) fn parse_double_null_string(&self, ptr: u32) -> Vec<String> {
        let mut strings = Vec::new();
        let mut current = String::new();
        let mut offset = 0u32;
        let max = 4096u32; // safety limit

        while offset < max {
            let byte = ptr.checked_add(offset).and_then(|a| self.guest_read::<u8>(a)).unwrap_or(0);
            if byte == 0 {
                if current.is_empty() {
                    break; // double null — done
                }
                strings.push(current.clone());
                current.clear();
            } else {
                current.push(byte as char);
            }
            offset += 1;
        }
        strings
    }
}

/// Read from `pipe` in a loop and write every chunk to the parent's
/// VioManager so the child's text output appears in the same SDL text
/// window (or terminal) as the parent process.
fn relay_pipe_to_vio<R: Read>(mut pipe: R, shared: Arc<super::SharedState>) {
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
/// id and a slot of the session's threads, and what `startup` sets (its
/// environment, current directories and the session's pipe directory) —
/// but no standard handles (the null device), and it is in no child table:
/// `DosWaitChild` does not see it and `DosKillProcess(DKP_PROCESSTREE)`
/// does not reach it, so it outlives the program that caused its start. A
/// thread reaps it when it ends, and clears the flag returned, which says
/// whether it still runs. `None` when the program is not on a drive or
/// cannot start.
pub(crate) fn start_session_process(shared: &Arc<super::SharedState>, os2_path: &str,
                                    startup: impl FnOnce(&mut Command)) -> Option<Arc<std::sync::atomic::AtomicBool>> {
    let prog_path = shared.drive_mgr.lock_or_recover().resolve_to_host_path(os2_path).filter(|p| p.is_file())?;
    let warpine_exe = std::env::current_exe().ok()?;
    let mut cmd = Command::new(&warpine_exe);
    let slot = super::inherit::admit_child(shared, &mut cmd).ok()?;
    cmd.arg(&prog_path);
    startup(&mut cmd);
    cmd.env(super::inherit::ARG0_ENV, super::inherit::escape(os2_path.as_bytes()));
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let spawned = cmd.spawn();
    super::inherit::child_started(shared, slot, spawned.as_ref().ok().map(std::process::Child::id));
    let Ok(mut child) = spawned else {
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

#[cfg(test)]
mod tests {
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

    /// An argument string at the top of the address space stops there
    /// instead of overflowing the address.
    #[test]
    fn test_double_null_string_at_the_top_of_memory() {
        let loader = Loader::new_mock();
        assert!(loader.parse_double_null_string(u32::MAX - 1).is_empty());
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
        assert_eq!(found, Some(ProgramFile::InPackage { package: wap.clone(), program: "BIN/Tool.EXE".into() }),
                   "spelled as the package spells it");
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
        ProgramFile::InPackage { package: wap.clone(), program: "BIN/Tool.EXE".into() }.command_arg(&mut cmd);
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec![wap.as_os_str()]);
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

    /// The child of DosExecPgm gets the argument block's strings, the
    /// given environment (or the parent's own) and the pipe directory.
    #[test]
    fn test_child_startup_variables() {
        use super::super::inherit::{unescape, ARG0_ENV, ARGS_ENV, ENV_ENV};
        let loader = Loader::new_mock();
        loader.guest_write_bytes(0x3000, b"C:\\FIND.EXE\0\"Warp\" x\0\0").unwrap();
        loader.guest_write_bytes(0x3100, b"A=1\0B=\x01\0\0").unwrap();
        let mut cmd = std::process::Command::new("true");
        loader.set_child_startup(&mut cmd, 0x3000, 0x3100);
        let envs: std::collections::HashMap<_, _> = cmd.get_envs()
            .filter_map(|(k, v)| v.map(|v| (k.to_string_lossy().into_owned(), unescape(v)))).collect();
        assert_eq!(envs[ARG0_ENV], b"C:\\FIND.EXE");
        assert_eq!(envs[ARGS_ENV], b"\"Warp\" x");
        assert_eq!(envs[ENV_ENV], b"A=1\0B=\x01\0");
        // NULL pEnv: the parent's environment from its PIB.
        loader.guest_write_bytes(0x3200, b"P=2\0\0").unwrap();
        loader.guest_write::<u32>(super::super::constants::PIB_BASE + 0x10, 0x3200).unwrap();
        let mut cmd = std::process::Command::new("true");
        loader.set_child_startup(&mut cmd, 0, 0);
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
        loader.set_child_stdio(&mut cmd);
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
    InPackage { package: std::path::PathBuf, program: String },
}

impl ProgramFile {
    /// The file as the loader reads it.
    pub(crate) fn module(&self) -> super::lx_loader::ModuleFile {
        match self {
            ProgramFile::Host(p) => super::lx_loader::ModuleFile::Host(p.to_string_lossy().into_owned()),
            ProgramFile::Packaged { os2, .. } => super::lx_loader::ModuleFile::Drive(os2.clone()),
            ProgramFile::InPackage { package, program } => super::lx_loader::ModuleFile::InPackage {
                package: package.to_string_lossy().into_owned(), path: program.clone() },
        }
    }

    /// Name the program on a child's command line: its host file, or the
    /// package's with the program named in the child's environment (it
    /// mounts the package and runs that program).
    pub(crate) fn command_arg(&self, cmd: &mut Command) {
        match self {
            ProgramFile::Host(p) => { cmd.arg(p); }
            ProgramFile::Packaged { package, program, .. } | ProgramFile::InPackage { package, program } => {
                cmd.arg(package);
                cmd.env(super::inherit::PACKAGE_PROGRAM_ENV, program);
            }
        }
    }
}
