// SPDX-License-Identifier: GPL-3.0-or-later
//
// The built-in CMD.EXE running programs and .CMD scripts: a program is a
// child Warpine process; a script runs line by line in a shell that shares
// this one's environment.

use super::*;

/// A package's extension (ADR-0165), tried after `.EXE` and `.CMD`.
const PACKAGE_EXTENSION: &str = "WAP";

/// How often a detached program is checked for its end.
const DETACHED_POLL: std::time::Duration = std::time::Duration::from_millis(200);

/// The return code of a program that ended without an exit code (killed by
/// a signal, or after a trap): Warpine's choice, unverified (ADR-0077).
const RC_PROGRAM_KILLED: u32 = 255;

use crate::loader::process::ProgramFile;

impl CmdShell {
    // ── External execution ────────────────────────────────────────────────────

    /// Run a program or a `.CMD` script (`cmd` as typed); its return code
    /// becomes the shell's (`RC_BUILTIN_FAILED` when it cannot be found or
    /// started). `call`: CALL ran it, so a script comes back to this one.
    /// Returns `Some(code)` when the shell must end (EXIT in a script).
    pub(super) fn exec_external(&self, cmd: &str, args: &[&str], call: bool) -> Option<u32> {
        let rc = match self.find_program_with_name(cmd) {
            None => {
                self.error(&format!("'{cmd}' is not recognized as an internal or external command."));
                RC_BUILTIN_FAILED
            }
            Some((_, true, os2)) => {
                let end = self.run_nested_script(&os2, cmd, args, call);
                if end.exit { return Some(end.rc); }
                end.rc
            }
            Some((p, false, _)) => self.spawn_external(&p, args),
        };
        self.last_rc.set(rc);
        None
    }

    /// Find the program or script `name` names: a name with a drive or a
    /// directory only there; a bare name in the current directory, then in
    /// each directory of `PATH`. Without an extension, `.EXE` is tried
    /// before `.CMD`, and a package, `.WAP`, last (ADR-0165 addendum: run
    /// as `warpine NAME.WAP`, so a command-line tool can be a package).
    /// Returns its host path and whether it is a script. A script is also
    /// found where only its drive reaches it (a package's folder, ADR-0165
    /// addendum): its host path is then empty, and it is read by its OS/2
    /// path.
    pub(super) fn find_program(&self, name: &str) -> Option<(ProgramFile, bool)> {
        self.find_program_with_name(name).map(|(program, script, _)| (program, script))
    }

    /// `find_program`, with the OS/2 path it was found at (fully
    /// qualified: `C:\BIN\TOOL.CMD`).
    ///
    /// A program inside a `.WAP`, named by its path through the package
    /// (`C:\WARPINE\APPS\X.WAP\BIN\TOOL.EXE`), is found as `DosExecPgm`
    /// finds it (`process::program_in_package_at`, its file's identity
    /// checked; round six).
    pub(super) fn find_program_with_name(&self, name: &str) -> Option<(ProgramFile, bool, String)> {
        let has_dir = name.contains(['\\', '/', ':']);
        let file = name.rsplit(['\\', '/', ':']).next().unwrap_or(name);
        let candidates: Vec<String> = if file.contains('.') {
            vec![name.to_string()]
        } else {
            vec![format!("{name}.EXE"), format!("{name}.CMD"), format!("{name}.{PACKAGE_EXTENSION}")]
        };
        let mut dirs = vec![String::new()];
        if !has_dir {
            let path = self.env.borrow().iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.clone()).unwrap_or_default();
            dirs.extend(path.split(';').map(str::trim).filter(|d| !d.is_empty())
                .map(|d| if d.ends_with(['\\', '/']) { d.to_string() } else { format!("{d}\\") }));
        }
        let current = self.current_path();
        // A `.CMD` file: the last part's own extension.
        let script = |os2_path: &str| os2_path.rsplit(['\\', '/', ':']).next()
            .and_then(|file| file.rsplit_once('.')).is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cmd"));
        let paths: Vec<String> = dirs.iter().flat_map(|dir| candidates.iter().map(move |c| format!("{dir}{c}"))).collect();
        let on_drive = {
            let dm = self.shared.drive_mgr.lock_or_recover();
            paths.iter().find_map(|os2_path| match dm.resolve_to_host_path(os2_path).filter(|p| p.is_file()) {
                Some(p) => Some((ProgramFile::Host(p), os2_path.clone())),
                None if script(os2_path) && dm.is_file_path(os2_path) => Some((ProgramFile::Host(std::path::PathBuf::new()), os2_path.clone())),
                None => None,
            })
        };
        // A program inside a package, named through its `.WAP` (looked up
        // with the drive manager's lock let go: it takes it itself).
        let found = on_drive.or_else(|| paths.iter().filter(|p| !script(p)).find_map(|os2_path| {
            crate::loader::process::program_in_package_at(&self.shared, os2_path).map(|p| (p, os2_path.clone()))
        }));
        found
            .map(|(p, os2_path)| {
                let is_script = script(&os2_path);
                // A relative name is in the current directory.
                let full = if os2_path.contains(':') { os2_path } else if os2_path.starts_with('\\') {
                    format!("{}{os2_path}", &current[..2])
                } else if current.ends_with('\\') { format!("{current}{os2_path}") } else { format!("{current}\\{os2_path}") };
                (p, is_script, full.to_ascii_uppercase())
            })
    }

    /// The host command that runs `prog_path` with `args` as a child
    /// Warpine process: the shell's environment and current directories,
    /// and an admission under the session's limits (nesting, children,
    /// THREADS=). `None`, with an error written, when it may not start.
    fn child_command(&self, program: &ProgramFile, args: &[&str])
                     -> Option<(std::process::Command, crate::loader::inherit::Admission)> {
        let warpine_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                self.error(&format!("Cannot locate warpine executable: {e}"));
                return None;
            }
        };

        let mut cmd = std::process::Command::new(&warpine_exe);
        // Started by a confined Warpine process (ADR-0169 addendum):
        // a package it starts may run without namespaces.
        cmd.env(crate::namespace::STARTED_CONFINED_ENV, "1");
        program.command_arg(&mut cmd);
        for a in args { cmd.arg(a); }
        // What this process got from its own parent is not the child's;
        // the child's environment is the shell's.
        crate::loader::inherit::clear_parent_vars(&mut cmd);
        let codepage = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        cmd.env(crate::loader::inherit::ENV_ENV, crate::loader::inherit::escape(&env_block(&self.env.borrow(), codepage)));
        // Bounded nesting and number of children, and a slot of the
        // session's THREADS= limit (inherit.rs).
        let slot = match crate::loader::inherit::admit_child(&self.shared, &mut cmd) {
            Ok(slot) => slot,
            Err(crate::loader::inherit::ChildLimit::Threads) => {
                self.error("Cannot start another process: the THREADS= limit is reached");
                return None;
            }
            Err(_) => {
                self.error("Cannot start another process: too many nested or running processes");
                return None;
            }
        };

        // A program of a package: its path in it, and the package file's
        // identity, which admit_child took from the environment.
        program.package_env(&mut cmd);
        // The shell's current drive and directories (OS/2 paths; the
        // host's working directory is not involved).
        let cwd = crate::loader::inherit::cwd_strings(&self.shared.drive_mgr.lock_or_recover(), None);
        cmd.env(crate::loader::inherit::CWD_ENV, crate::loader::inherit::escape(&cwd));
        Some((cmd, slot))
    }

    /// Start the OS/2 program at `os2_path` as a process of the session that
    /// is no child of the shell (the Workplace Shell, started on demand by a
    /// script's REXXUTIL object functions; ADR-0162 addendum), with the
    /// shell's environment and current directories and the session's pipe
    /// directory; as `Loader::start_session_program` does for a program.
    pub(crate) fn start_session_program(&self, os2_path: &str) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        let codepage = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        crate::loader::process::start_session_process(&self.shared, os2_path, |cmd| {
            crate::loader::inherit::clear_parent_vars(cmd);
            cmd.env(crate::loader::inherit::ENV_ENV, crate::loader::inherit::escape(&env_block(&self.env.borrow(), codepage)));
            let cwd = crate::loader::inherit::cwd_strings(&self.shared.drive_mgr.lock_or_recover(), None);
            cmd.env(crate::loader::inherit::CWD_ENV, crate::loader::inherit::escape(&cwd));
            match self.shared.npipes.lock_or_recover().dir.path() {
                Some(dir) => { cmd.env(crate::loader::npipe::PIPE_DIR_ENV, dir); }
                None => { cmd.env_remove(crate::loader::npipe::PIPE_DIR_ENV); }
            }
        })
    }

    /// `DETACH program [args]`: run a program in the background, without
    /// a console (no standard input or output), and go on at once. It
    /// counts as a child of the shell until it ends, so the session's
    /// limits hold. Writes its process id.
    pub(super) fn cmd_detach(&self, args: &[&str]) {
        let Some((&name, args)) = args.split_first() else {
            self.error("The syntax of the command is incorrect.");
            return;
        };
        let path = match self.find_program(name) {
            None => return self.error(&format!("'{name}' is not recognized as a program.")),
            Some((_, true)) => return self.error("DETACH runs programs, not scripts."),
            Some((path, false)) => path,
        };
        let Some((mut cmd, slot)) = self.child_command(&path, args) else { return };
        cmd.stdin(std::process::Stdio::null())
           .stdout(std::process::Stdio::null())
           .stderr(std::process::Stdio::null());
        if let Some(pid) = self.start_in_background(cmd, slot, name) {
            self.writeln(&format!("The Process Identification Number is {pid}."));
        }
    }

    /// Start `cmd` and go on without waiting: it counts as one of the
    /// shell's children (the session's limits hold) until a reaper thread
    /// sees it end. Its process id, or `None` with an error written.
    fn start_in_background(&self, mut cmd: std::process::Command, slot: crate::loader::inherit::Admission,
                           name: &str) -> Option<u32> {
        let pid = slot.pid;
        let spawned = cmd.spawn();
        crate::loader::inherit::child_started(&self.shared, slot, spawned.as_ref().ok().map(std::process::Child::id));
        let child = match spawned {
            Ok(child) => child,
            Err(e) => {
                self.error(&format!("Failed to start {name}: {e}"));
                return None;
            }
        };
        self.shared.process_mgr.lock_or_recover().insert_child(pid, child);
        let shared = Arc::clone(&self.shared);
        spawn_helper(move || loop {
            std::thread::sleep(DETACHED_POLL);
            let mut procs = shared.process_mgr.lock_or_recover();
            let Some(child) = procs.children.get_mut(&pid) else { return };
            let host = child.id();
            match child.try_wait() {
                Ok(None) => {}
                ended => {
                    procs.take_child(pid);
                    drop(procs);
                    // Nobody asks for its code; the report's pipe closes.
                    match ended {
                        Ok(Some(s)) => { let _ = shared.child_exit_code(host, s); }
                        _ => { shared.exit_reports.lock_or_recover().remove(&host); }
                    }
                    return;
                }
            }
        });
        Some(pid)
    }

    /// `START ["title"] [/C | /K | /N] [/F | /B] [/FS | /WIN | /PM] [/MAX | /MIN] [/I] [/PGM]
    /// [command]`: start a session of its own and go on (ADR-0082).
    ///
    /// - No command, `/K command`: a new CMD.EXE session (that stays).
    /// - `/C command`, or a command that is not a program: CMD.EXE runs it
    ///   and the session ends.
    /// - A program (or `/N`, `/PGM`): the program itself.
    /// - A text program gets a window on the session's desktop, among its
    ///   other programs' (round eight C1), with `/FS` (full screen) as with
    ///   `/WIN` (ADR-0221); the title names that window. `/I`: the shell's
    ///   environment, else Warpine's default.
    /// - `/F`, `/B`, `/MAX`, `/MIN` and `/PM` are accepted and not acted on
    ///   (unverified).
    pub(super) fn cmd_start(&self, rest: &str) {
        let mut rest = rest.trim_start();
        let mut keep = None; // Some(true) /K, Some(false) /C
        let (mut direct, mut inherit_env) = (false, false);
        let mut title = None;
        loop {
            if let Some(quoted) = rest.strip_prefix('"') {
                // The title: the session window's.
                match quoted.find('"') {
                    Some(end) => {
                        title = Some(quoted[..end].to_string());
                        rest = quoted[end + 1..].trim_start();
                    }
                    None => rest = "",
                }
                continue;
            }
            let (word, after) = first_word(rest);
            if !word.starts_with('/') { break; }
            match word.to_ascii_uppercase().as_str() {
                "/C" => keep = Some(false),
                "/K" => keep = Some(true),
                "/N" | "/PGM" => direct = true,
                "/I" => inherit_env = true,
                "/FS" | "/WIN" | "/F" | "/B" | "/MAX" | "/MIN" | "/PM" => {}
                "/DOS" => return self.error("DOS sessions are not supported."),
                _ => return self.error(&format!("Invalid switch: {word}")),
            }
            rest = after;
        }
        let command = rest.trim();
        let (word, _) = first_word(command);
        let program = if command.is_empty() || keep.is_some() { None } else {
            match self.find_program(word) {
                Some((path, false)) => Some(path),
                _ if direct => return self.error(&format!("'{word}' is not recognized as a program.")),
                _ => None,
            }
        };
        let tokens = tokenize(command);
        let (path, args): (ProgramFile, Vec<String>) = match program {
            Some(path) => (path, tokens.iter().skip(1).map(|t| t.to_string()).collect()),
            None => {
                // CMD.EXE (the built-in, by name) with /C or /K.
                let mut args = Vec::new();
                if !command.is_empty() {
                    args.push(if keep == Some(true) { "/K".into() } else { "/C".into() });
                    args.push(command.to_string());
                }
                (ProgramFile::Host(std::path::PathBuf::from("CMD.EXE")), args)
            }
        };
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let Some((mut cmd, slot)) = self.child_command(&path, &arg_refs) else { return };
        if !inherit_env {
            let codepage = self.shared.active_codepage.load(Ordering::Relaxed);
            // The environment CONFIG.SYS gives (`config_sys.rs`).
            let default: Vec<String> = self.shared.initial_environment().iter()
                .map(|s| crate::loader::codepage::cp_decode(s, codepage)).collect();
            let default = parse_env(&default);
            cmd.env(crate::loader::inherit::ENV_ENV, crate::loader::inherit::escape(&env_block(&default, codepage)));
        }
        // A session of its own: no GUI script of this one's (tests), the
        // console as it is, no input of this shell's.
        cmd.env_remove(crate::gui::gui_script::SCRIPT_ENV);
        // Nor writes its host-pixel dump (code review 2026-12-09).
        cmd.env_remove(crate::gui::sdl_renderer::HOST_DUMP_ENV);
        crate::text_screen::window_for(&mut cmd);
        if let Some(title) = &title { cmd.env(crate::gui::vio_window::SESSION_TITLE_ENV, title); }
        cmd.stdin(std::process::Stdio::null());
        let _ = self.start_in_background(cmd, slot, word);
    }

    /// A program's standard error, as `2>` says: a file, nothing, the
    /// output's file or pipe (`pipe`, when it feeds the next command) for
    /// `2>&1` (the shell's own standard error when the output is the
    /// screen), else the shell's own.
    fn set_child_stderr(&self, cmd: &mut std::process::Command, pipe: Option<&std::io::PipeWriter>) {
        use std::process::Stdio;
        // A file or a pipe takes the program's own codepage, as the shell's
        // standard error does when a parent gave it one.
        let mut in_codepage = crate::text_screen::in_codepage(2);
        let mut file = |f: &std::fs::File| f.try_clone().map_or_else(|_| Stdio::inherit(), |f| {
            in_codepage = true;
            Stdio::from(f)
        });
        let stderr = match &*self.error_sink.borrow() {
            ErrorSink::Screen => Stdio::inherit(),
            ErrorSink::File(f) => file(f),
            ErrorSink::Discard => Stdio::null(),
            ErrorSink::Output if let Some(w) = pipe => w.try_clone().map_or_else(|_| Stdio::inherit(), |w| {
                in_codepage = true;
                Stdio::from(w)
            }),
            ErrorSink::Output => match &*self.output_sink.borrow() {
                OutputSink::File(f) => file(f),
                OutputSink::Discard => Stdio::null(),
                _ => Stdio::inherit(),
            },
        };
        cmd.stderr(stderr);
        if in_codepage { crate::text_screen::errors_in_codepage(cmd); }
    }

    /// Spawn `warpine <prog_path> [args...]` as a child process and relay its
    /// stdout through the current output sink. A pipe or `< file` before it
    /// is its standard input; else it shares the shell's. Returns its
    /// return code.
    pub(super) fn spawn_external(&self, program: &ProgramFile, args: &[&str]) -> u32 {
        let Some((mut cmd, slot)) = self.child_command(program, args) else { return RC_BUILTIN_FAILED };

        // Feeding the next command: it reads this program's output while
        // this one runs (ADR-0082), through a pipe of the shell's own, so
        // `2>&1` can give the program's standard error the same write end.
        let feeds_next = self.feeds_next.get();
        let pipe = if feeds_next {
            match std::io::pipe() {
                Ok(p) => Some(p),
                Err(e) => {
                    self.error(&format!("Failed to make a pipe: {e}"));
                    return RC_BUILTIN_FAILED;
                }
            }
        } else {
            None
        };
        let stdout = match &pipe {
            Some((_, w)) => match w.try_clone() {
                Ok(w) => std::process::Stdio::from(w),
                Err(e) => {
                    self.error(&format!("Failed to make a pipe: {e}"));
                    return RC_BUILTIN_FAILED;
                }
            },
            None => std::process::Stdio::piped(),
        };
        cmd.stdout(stdout);
        self.set_child_stderr(&mut cmd, pipe.as_ref().map(|(_, w)| w));
        let (pipe_read, pipe_write) = pipe.unzip();
        // The keys of the shell's window, while it waits for the program
        // (ADR-0014 addendum).
        let mut relay = None;
        // The bytes of a pipe or `< file` go to the program's standard
        // input, which then ends; they are used up either way. The output
        // of a program before it in the pipeline is its input directly.
        cmd.env_remove(crate::loader::key_relay::KBD_RELAY_NOECHO_ENV);
        // Data on its standard input, the window's keys beside it (round
        // eight C3): MORE reads the one and waits for the other.
        let mut keys_beside = |cmd: &mut std::process::Command| {
            use crate::loader::key_relay;
            if !feeds_next && key_relay::wanted(&self.shared) && !key_relay::relaying(&self.shared)
                && let Some((read, mut r)) = key_relay::start(&self.shared) {
                r.pass_beside(cmd, read);
                relay = Some(r);
            }
        };
        let input = match std::mem::replace(&mut *self.input_source.borrow_mut(), InputSource::Kbd) {
            InputSource::Data(data) => {
                cmd.stdin(std::process::Stdio::piped());
                keys_beside(&mut cmd);
                Some(Vec::from(data))
            }
            InputSource::Pipe(pipe) => {
                cmd.stdin(std::process::Stdio::from(pipe));
                keys_beside(&mut cmd);
                None
            }
            InputSource::Kbd => {
                use crate::loader::key_relay::{self, KBD_RELAY_ENV, KBD_RELAY_STDIN};
                // Echo belongs on the screen: an output that feeds the next
                // program or a file takes none (round five).
                let shown = !feeds_next && matches!(&*self.output_sink.borrow(), OutputSink::Vio);
                // A pipeline's first program reads the keyboard too, while it
                // feeds the next (round five); one relay at a time.
                if key_relay::wanted(&self.shared) && !key_relay::relaying(&self.shared) {
                    if let Some((read, r)) = key_relay::start(&self.shared) {
                        cmd.stdin(std::process::Stdio::from(read)).env(KBD_RELAY_ENV, KBD_RELAY_STDIN);
                        crate::loader::kbd_reading::pass_to(&self.shared, &mut cmd);
                        if !shown { cmd.env(key_relay::KBD_RELAY_NOECHO_ENV, "1"); }
                        relay = Some(r);
                    }
                } else if self.shared.console_mgr.lock_or_recover().key_relay {
                    // The shell's own key records are its program's too.
                    cmd.env(KBD_RELAY_ENV, KBD_RELAY_STDIN);
                    crate::loader::kbd_reading::pass_on(&mut cmd);
                    if !shown { cmd.env(key_relay::KBD_RELAY_NOECHO_ENV, "1"); }
                }
                None
            }
        };

        let to_vio = matches!(&*self.output_sink.borrow(), OutputSink::Vio);

        let spawned = cmd.spawn();
        if let Some(r) = relay.as_mut() { r.spawned(); }
        // The write ends are the program's alone now, so the next command
        // sees the pipe end when it does.
        drop((cmd, pipe_write));
        crate::loader::inherit::child_started(&self.shared, slot,
                                      spawned.as_ref().ok().map(std::process::Child::id));
        match spawned {
            Err(e) => {
                self.error(&format!("Failed to spawn program: {e}"));
                RC_BUILTIN_FAILED
            }
            Ok(mut child) => {
                // Written on a thread of its own: the program may read
                // little of it, or write a lot before it reads.
                let feeder = child.stdin.take().zip(input).and_then(|(mut stdin, data)| spawn_helper(move || {
                    // A program that ends before it read everything closes
                    // the pipe; what is left is dropped.
                    let _ = stdin.write_all(&data);
                }));
                if feeds_next {
                    // The pipeline waits for it at its end; the feeder ends
                    // with the program's input. Its key relay stays until
                    // then (execute_pipeline).
                    *self.piped_out.borrow_mut() = pipe_read;
                    self.running.borrow_mut().push(child);
                    if let Some(r) = relay.take() { *self.pipeline_relay.borrow_mut() = Some(r); }
                    return 0;
                }
                let status = if to_vio {
                    // Real-time relay to VioManager.
                    let shared_relay = Arc::clone(&self.shared);
                    let relay = child.stdout.take().and_then(move |pipe| {
                        spawn_helper(move || {
                            let mut buf = [0u8; 512];
                            let mut r = pipe;
                            loop {
                                match r.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        let cp = shared_relay.active_codepage.load(Ordering::Relaxed);
                                        let mut vio = shared_relay.console_mgr.lock_or_recover();
                                        vio.write_tty(&buf[..n], cp);
                                    }
                                }
                            }
                        })
                    });
                    let status = self.wait_child(&mut child);
                    if let Some(t) = relay { let _ = t.join(); }
                    status
                } else {
                    // Buffer all output then write to sink (read on a
                    // thread of its own, so that the wait stays
                    // interruptible).
                    let reader = child.stdout.take().and_then(|mut pipe| spawn_helper(move || {
                        let mut output = Vec::new();
                        let mut buf = [0u8; 4096];
                        // To its end, keeping at most MAX_CAPTURED_OUTPUT.
                        while let Ok(n) = pipe.read(&mut buf) && n > 0 {
                            let room = MAX_CAPTURED_OUTPUT.saturating_sub(output.len());
                            output.extend_from_slice(&buf[..n.min(room)]);
                        }
                        output
                    }));
                    let status = self.wait_child(&mut child);
                    let output = reader.and_then(|t| t.join().ok()).unwrap_or_default();
                    if !output.is_empty() {
                        self.write_out(&output);
                    }
                    status
                };
                if let Some(t) = feeder { let _ = t.join(); }
                // The window's keys are the shell's again.
                drop(relay);
                status.unwrap_or(RC_PROGRAM_KILLED)
            }
        }
    }

    /// Wait for `child` to end. When the shell's call is interrupted (a
    /// signal, a kill) or its process ends, the child is asked to end
    /// (`SIGTERM`: its exit list runs) and, after `KILL_GRACE`, killed.
    /// Returns its exit code (`exit_report.rs`; `None` if it was killed or
    /// that cannot be known).
    pub(super) fn wait_child(&self, child: &mut std::process::Child) -> Option<u32> {
        let host = child.id();
        let status = self.wait_child_status(child);
        match status {
            Some(s) => self.shared.child_exit_code(host, s),
            None => { self.shared.exit_reports.lock_or_recover().remove(&host); None }
        }
    }

    /// [`Self::wait_child`]'s wait: how the child ended.
    fn wait_child_status(&self, child: &mut std::process::Child) -> Option<std::process::ExitStatus> {
        let mut asked: Option<std::time::Instant> = None;
        let since = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Err(_) => return None,
                Ok(None) => {}
            }
            let stop = crate::loader::interrupt::call_interrupted(&self.shared)
                || self.shared.exit_requested.load(Ordering::Relaxed);
            if stop && asked.is_none() {
                if let Ok(pid) = i32::try_from(child.id()) {
                    // SAFETY: kill(2) on the pid of a child this shell
                    // started and has not yet reaped; no memory involved.
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                }
                asked = Some(std::time::Instant::now());
            }
            if asked.is_some_and(|t| t.elapsed() >= crate::loader::signals::KILL_GRACE) {
                let _ = child.kill();
                return child.wait().ok();
            }
            std::thread::sleep(crate::loader::interrupt::pause_between_looks(since));
        }
    }
}

/// Starts a helper thread, or logs and gives `None` when the host refuses
/// one: a refused thread must not abort the process (code review
/// 2026-12-08). What the closure owns (a pipe) is dropped with it, so the
/// program sees its input end or its output closed.
fn spawn_helper<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<std::thread::JoinHandle<T>> {
    std::thread::Builder::new()
        .spawn(f)
        .map_err(|e| log::warn!("CMD: no thread for a helper: {e}"))
        .ok()
}

