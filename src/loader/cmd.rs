// SPDX-License-Identifier: GPL-3.0-or-later
//
// Builtin CMD.EXE — host-Rust command shell for Warpine.
//
// `warpine CMD.EXE` (or OS2SHELL.EXE), which `DosExecPgm` of either starts as
// a child process (process.rs). The shell runs entirely on the host; it uses
// the existing `VioManager` for output and `kbd_queue` or
// standard input for its keys, so it works the same in a window and on streams.
//
// Supported built-ins: DIR, CD, SET, ECHO, CLS, VER, TYPE, MD/MKDIR,
//   RD/RMDIR, DEL/ERASE, HELP, REM, EXIT.
// Anything else is resolved via DriveManager and executed as a child Warpine
// process (EXEC_SYNC), with stdout relayed through VioManager.
// .CMD scripts are executed line-by-line through the same dispatch path.
//
// A command line is expanded (`%NAME%`, `env.rs`), split into commands
// joined by `&`, `&&` and `||` (`parse.rs`), and each command into a
// pipeline with its redirections. Every command leaves a return code: a
// program's exit code, or 0 / 1 for a built-in that worked / failed
// (ADR-0077).

mod batch;
mod builtins;
mod env;
mod external;
mod files;
mod input;
mod parse;
mod prompt;
mod rexx_host;
mod system;
mod filetools;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Display;
use std::io::Read;
use std::io::Write as IoWrite;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use log::debug;

/// The most output of one command the shell holds for a pipe (the commands
/// of a pipeline run one after another); more is read and dropped, so a
/// guest cannot grow the host's memory without bound.
const MAX_CAPTURED_OUTPUT: usize = 16 * 1024 * 1024;

use super::{SharedState, KbdKeyInfo};
use super::mutex_ext::MutexExt;
use crate::texts::{self, Text};
use env::{env_block, env_set, expand_vars, parse_env, EnvError};
use parse::first_word;
use parse::{parse_command, parse_shell_flags, split_chain, tokenize, Chain, ParsedCommand};

// ── Constants ────────────────────────────────────────────────────────────────

const HISTORY_SIZE: usize = 20;
/// Default VGA text attribute: light gray on black.
const ATTR_NORMAL: u8 = 0x07;
/// Header / directory attribute: bright cyan on black.
const ATTR_HEADER: u8 = 0x0B;
/// Error messages: bright red on black.
const VGA_ATTR_ERROR: u8 = 0x0C;

// Scancodes (set 1 make codes).
const SCAN_BACKSPACE: u8 = 0x0E;
const SCAN_ENTER: u8 = 0x1C;
const SCAN_ESCAPE: u8 = 0x01;
const SCAN_UP: u8 = 0x48;
const SCAN_DOWN: u8 = 0x50;

// ── ReadResult ────────────────────────────────────────────────────────────────

enum ReadResult {
    Line(String),
    Eof,
}

// ── I/O redirection types ─────────────────────────────────────────────────────

enum OutputSink {
    Vio,
    File(std::fs::File),
    Buffer(Vec<u8>),
    /// `> NUL`: nothing is kept.
    Discard,
}

/// Where error output goes (`2>`): programs' standard error and the
/// shell's own error messages.
enum ErrorSink {
    /// As before any `2>`: the shell's messages with its output, programs'
    /// to the shell's own standard error.
    Screen,
    File(std::fs::File),
    /// `2> NUL`.
    Discard,
    /// `2>&1`: wherever the output goes.
    Output,
}

/// The largest file a `< file` redirection reads.
const MAX_INPUT_FILE: u64 = 64 << 20;

enum InputSource {
    Kbd,
    /// The bytes of a pipe or of a `< file` redirection, unread.
    Data(VecDeque<u8>),
    /// The output of the program before this one in a pipeline, which
    /// still runs: the next program reads it as it comes (ADR-0082). Its
    /// standard error too, after `2>&1`.
    Pipe(std::io::PipeReader),
}

// ── CmdShell ─────────────────────────────────────────────────────────────────

struct CmdShell {
    shared: Arc<SharedState>,
    history: Vec<String>,
    output_sink: RefCell<OutputSink>,
    input_source: RefCell<InputSource>,
    /// The shell's OS/2 environment (`SET`), in order. It is the shell's
    /// own: the Warpine process's host environment is never read or
    /// changed by the shell (a guest could otherwise set `LD_PRELOAD` for
    /// every later child, or read the host's secrets). Programs the shell
    /// starts get it through `WARPINE_OS2ENV`.
    env: RefCell<Vec<(String, String)>>,
    /// The return code of the last command (`&&`, `||`, `/C`).
    last_rc: Cell<u32>,
    /// Whether the built-in command running now reported an error.
    failed: Cell<bool>,
    /// ECHO ON: the prompt shows, and a script's lines are echoed.
    echo_on: Cell<bool>,
    /// Ctrl+C at a terminal ends the script this shell runs, and its callers.
    interrupted: Cell<bool>,
    /// The script this shell runs, if any (`batch.rs`).
    batch: RefCell<Option<batch::Batch>>,
    /// How many scripts deep this shell is.
    depth: usize,
    /// How many groups `( … )` deep the command running now is.
    depth_of_groups: Cell<usize>,
    /// How many IF / FOR commands deep the command running now is.
    depth_of_commands: Cell<usize>,
    /// The command running now feeds the next one in its pipeline: a
    /// program it starts writes into a pipe instead of the output.
    feeds_next: Cell<bool>,
    /// That pipe's reading end, for the next command.
    piped_out: RefCell<Option<std::io::PipeReader>>,
    /// The programs of the running pipelines that were started to feed
    /// the next command and are not waited for yet.
    running: RefCell<Vec<std::process::Child>>,
    /// The window's key relay held for a running pipeline's first program,
    /// which reads the keyboard while it feeds the next (ADR-0014
    /// addendum, round five): given back when the pipeline ends.
    pipeline_relay: RefCell<Option<super::key_relay::Relay>>,
    /// Where error output goes for the command running now (`2>`).
    error_sink: RefCell<ErrorSink>,
}

/// The most groups `( … )` inside one another: each is a nested call on
/// the host's stack.
const MAX_GROUP_DEPTH: usize = 64;
/// The most IF and FOR commands running their commands inside one
/// another (`IF a==a IF a==a …`): each is a nested call on the host's
/// stack and a copy of the rest of the line (a limit of Warpine's).
const MAX_COMMAND_DEPTH: usize = 64;

/// The inside of `line` when all of it is one group `( … )` (the first
/// parenthesis closing at the end, outside quotes).
fn group_inside(line: &str) -> Option<&str> {
    let line = line.trim();
    let inner = line.strip_prefix('(')?.strip_suffix(')')?;
    let (mut depth, mut in_quote) = (1usize, false);
    for c in inner.chars() {
        match c {
            '"' => in_quote = !in_quote,
            '(' if !in_quote => depth += 1,
            ')' if !in_quote => {
                depth -= 1;
                if depth == 0 { return None; }
            }
            _ => {}
        }
    }
    Some(inner)
}

/// Whether `line` is a `REM` remark (`REM`, `REM text`).
fn is_remark(line: &str) -> bool {
    let word = line.split(|c: char| c.is_whitespace()).next().unwrap_or("");
    word.eq_ignore_ascii_case("REM")
}

/// The return code of a built-in command that reported an error.
const RC_BUILTIN_FAILED: u32 = 1;

impl CmdShell {
    fn new(shared: Arc<SharedState>, env: Vec<(String, String)>) -> Self {
        CmdShell {
            shared,
            history: Vec::with_capacity(HISTORY_SIZE),
            output_sink: RefCell::new(OutputSink::Vio),
            input_source: RefCell::new(InputSource::Kbd),
            env: RefCell::new(env),
            last_rc: Cell::new(0),
            failed: Cell::new(false),
            echo_on: Cell::new(true),
            interrupted: Cell::new(false),
            batch: RefCell::new(None),
            depth: 0,
            depth_of_groups: Cell::new(0),
            depth_of_commands: Cell::new(0),
            feeds_next: Cell::new(false),
            piped_out: RefCell::new(None),
            running: RefCell::new(Vec::new()),
            pipeline_relay: RefCell::new(None),
            error_sink: RefCell::new(ErrorSink::Screen),
        }
    }

    /// Whether what runs is to stop: the shell ends, its call is
    /// interrupted, or Ctrl+C was typed (at a terminal, at a PULL or not).
    fn should_stop(&self) -> bool {
        self.ending() || crate::loader::interrupt::call_interrupted(&self.shared)
            || self.interrupted.get() || crate::loader::host_signal::interrupt_waits()
    }

    // ── Entry point ──────────────────────────────────────────────────────────

    /// Run the shell. `raw_args` is the parsed double-null argument vector
    /// (`args[0]` = program name, `args[1]` = optional flag string).
    /// Returns the shell exit code.
    fn run(&mut self, raw_args: &[String]) -> u32 {
        let code = self.run_commands(raw_args);
        // As any program that `XCPT_SIGNAL_KILLPROC` ends.
        if self.ending() { super::signals::SIGNAL_EXIT_CODE } else { code }
    }

    /// Whether the shell is to stop: its process ends or was asked to (its
    /// window or the desktop closed, `DosKillProcess`, `SIGTERM`).
    fn ending(&self) -> bool { super::signals::asked_to_end(&self.shared) }

    fn run_commands(&mut self, raw_args: &[String]) -> u32 {
        let (run_once, initial_cmd) = parse_shell_flags(raw_args);

        if let Some(cmd) = initial_cmd {
            let result = self.execute_line(cmd.trim());
            // `/C`: the shell ends with the command's return code.
            if run_once {
                return result.unwrap_or(self.last_rc.get());
            }
            if let Some(code) = result {
                return code;
            }
        }

        self.interactive_loop()
    }

    fn interactive_loop(&mut self) -> u32 {
        loop {
            if self.ending() {
                return 0;
            }
            // A Ctrl+C the last command's program took is not the next
            // line's; one typed once the prompt shows is.
            let _ = super::host_signal::take_interrupt();
            if self.echo_on.get() { self.write_prompt(); }

            match self.read_line() {
                ReadResult::Eof => return 0,
                ReadResult::Line(line) => {
                    let trimmed = line.trim().to_string();
                    if trimmed.is_empty() { continue; }
                    self.history_push(trimmed.clone());
                    if let Some(exit_code) = self.execute_line(&trimmed) {
                        return exit_code;
                    }
                }
            }
        }
    }

    // ── Output helpers ────────────────────────────────────────────────────────

    /// The codepage of the console and of every byte CMD reads or writes:
    /// the process codepage (`CHCP`, `DosSetProcessCp`).
    fn codepage(&self) -> u32 {
        self.shared.active_codepage.load(Ordering::Relaxed)
    }

    /// Write bytes already in the console's codepage (a program's output,
    /// a file, REXX's text).
    fn write_out(&self, bytes: &[u8]) {
        self.write_sink(bytes, ATTR_NORMAL);
    }

    /// Write CMD's own text, encoded in the console's codepage. Code review
    /// 2026-12-04: CMD wrote its strings' UTF-8 bytes, which a codepage
    /// console, file or pipe shows as two or three wrong characters each
    /// (a file name with `é` in DIR).
    fn write_text(&self, s: &str, attr: u8) {
        self.write_sink(&super::codepage::cp_encode(s, self.codepage()), attr);
    }

    fn write_attr(&self, bytes: &[u8], attr: u8) {
        self.write_sink(bytes, attr);
    }

    fn write_sink(&self, bytes: &[u8], attr: u8) {
        let mut sink = self.output_sink.borrow_mut();
        match &mut *sink {
            OutputSink::Vio => {
                let cp = self.shared.active_codepage.load(Ordering::Relaxed);
                let mut vio = self.shared.console_mgr.lock_or_recover();
                vio.write_tty_attr(bytes, attr, cp);
            }
            OutputSink::File(f) => { f.write_all(bytes).ok(); }
            OutputSink::Buffer(v) => {
                let room = MAX_CAPTURED_OUTPUT.saturating_sub(v.len());
                v.extend_from_slice(&bytes[..bytes.len().min(room)]);
            }
            OutputSink::Discard => {}
        }
    }

    fn writeln(&self, s: &str) {
        self.writeln_attr(s, ATTR_NORMAL);
    }

    fn writeln_attr(&self, s: &str, attr: u8) {
        self.write_text(s, attr);
        self.write_attr(b"\r\n", attr);
    }

    /// A pipe from a program as input becomes its bytes (read to its end,
    /// at most `MAX_CAPTURED_OUTPUT` kept), for a built-in that reads it.
    fn drain_pipe_input(&self) {
        let mut source = self.input_source.borrow_mut();
        if !matches!(*source, InputSource::Pipe(_)) { return; }
        let InputSource::Pipe(mut pipe) = std::mem::replace(&mut *source, InputSource::Kbd) else { return };
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = pipe.read(&mut buf) && n > 0 {
            let room = MAX_CAPTURED_OUTPUT.saturating_sub(data.len());
            data.extend_from_slice(&buf[..n.min(room)]);
        }
        *source = InputSource::Data(data.into());
    }

    /// Report an error of the command running now: its message, and a
    /// return code of `RC_BUILTIN_FAILED` for a built-in.
    fn error(&self, msg: &str) {
        self.write_error(&super::codepage::cp_encode(&format!("{msg}\r\n"), self.codepage()));
        self.failed.set(true);
    }

    /// One of CMD's texts in the user's language, with `values` in their
    /// places: of the languages the console's code page can write, the
    /// first (ADR-0237), so after `CHCP 437` CMD speaks English.
    fn text(&self, text: Text, values: &[(&str, &dyn Display)]) -> String {
        super::translations::text_with(text, self.codepage(), values)
    }

    fn say(&self, text: Text, values: &[(&str, &dyn Display)]) { self.writeln(&self.text(text, values)); }

    /// [`Self::error`] with one of CMD's texts.
    fn fail(&self, text: Text, values: &[(&str, &dyn Display)]) { self.error(&self.text(text, values)); }

    /// `text` with blanks to `columns` cells: a character of two bytes
    /// takes two.
    fn padded(&self, text: &str, columns: usize) -> String {
        let cells = super::codepage::cp_encode(text, self.codepage()).len();
        format!("{text}{}", " ".repeat(columns.saturating_sub(cells)))
    }

    /// Tests: the output into a buffer, and the shell's errors with it, as
    /// after `2>&1`.
    #[cfg(test)]
    fn capture(&self) {
        *self.output_sink.borrow_mut() = OutputSink::Buffer(Vec::new());
        *self.error_sink.borrow_mut() = ErrorSink::Output;
    }

    /// The shell's own error output (its messages, REXX's errors), where
    /// `2>` says. Without `2>` it is the shell's standard error, the
    /// screen, even when the output goes to a file or into a pipe; after
    /// `2>&1` it goes with the output (round seven K5).
    fn write_error(&self, bytes: &[u8]) {
        let on_screen = matches!(*self.output_sink.borrow(), OutputSink::Vio);
        match &mut *self.error_sink.borrow_mut() {
            ErrorSink::Output => self.write_attr(bytes, VGA_ATTR_ERROR),
            ErrorSink::Screen if on_screen => self.write_attr(bytes, VGA_ATTR_ERROR),
            ErrorSink::Screen => {
                let cp = self.shared.active_codepage.load(Ordering::Relaxed);
                self.shared.console_mgr.lock_or_recover().write_tty_attr(bytes, VGA_ATTR_ERROR, cp);
            }
            ErrorSink::File(f) => { let _ = f.write_all(bytes); }
            ErrorSink::Discard => {}
        }
    }

    /// The sink a `>` / `2>` redirection to `path` opens: the screen for
    /// `CON`, nothing for `NUL` (code review 2026-12-03: `> NUL` made a
    /// file), else the file inside a drive (never the guest's string as a
    /// host path, ADR-0066). `Err` is the message to show.
    fn open_redirect(&self, path: &str, append: bool) -> Result<OutputSink, String> {
        match super::vfs::DriveManager::check_device_name(path) {
            Some("NUL") => return Ok(OutputSink::Discard),
            Some("CON") => return Ok(OutputSink::Vio),
            _ => {}
        }
        // Opened beneath its drive's root (ADR-0009 addendum 2026-12-10).
        self.shared.drive_mgr.lock_or_recover()
            .open_host_file(path, super::vfs::HostOpen::Write { append })
            .map(OutputSink::File)
            .map_err(|e| self.text(texts::CMD_CANNOT_OPEN, &[("file", &path), ("why", &e)]))
    }

    // ── Prompt ────────────────────────────────────────────────────────────────

    /// Write the prompt: `PROMPT`'s template with its `$` codes, in the
    /// normal colour (ANSI sequences through `$E` colour it), or the
    /// default `[C:\DIR] ` in the header colour (ADR-0080).
    fn write_prompt(&self) {
        let template = self.env.borrow().iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("PROMPT")).map(|(_, v)| v.clone());
        let ms = self.shared.clock.now_ms();
        let now = super::clock::unix_to_local(ms.div_euclid(1000))
            .map(|t| (t, (ms.rem_euclid(1000) / 10) as u8));
        let path = self.current_path();
        let version = builtins::ver_line();
        let ctx = prompt::PromptContext { path: &path, last_rc: self.last_rc.get(), now, version: &version };
        match template {
            Some(t) => self.write_text(&prompt::render_prompt(&t, &ctx), ATTR_NORMAL),
            None => self.write_text(&prompt::render_prompt(prompt::DEFAULT_PROMPT, &ctx), ATTR_HEADER),
        }
    }

    /// The current drive and directory as OS/2 writes them: `C:\`,
    /// `C:\SUB\DIR`.
    fn current_path(&self) -> String {
        let dm = self.shared.drive_mgr.lock_or_recover();
        let drive = dm.current_disk();
        format!("{}:\\{}", (b'A' + drive) as char, dm.current_dir_os2(drive))
    }

    // ── Command dispatch ─────────────────────────────────────────────────────

    /// Execute one command line. Returns `Some(exit_code)` when the shell
    /// should terminate, or `None` to keep looping.
    fn execute_line(&mut self, line: &str) -> Option<u32> {
        // `@` only keeps a script's line from being echoed.
        let line = line.trim().trim_start_matches('@').trim_start();
        // A label (`:name`, which `::` comments are too) does nothing, and
        // `REM` takes the rest of the line, `&` and `|` included.
        if line.is_empty() || line.starts_with(':') || is_remark(line) { return None; }
        let line = self.expand_line(line);
        self.execute_commands(&line)
    }

    /// Run an expanded command line: its commands joined by `&`, `&&` and
    /// `||`, each a pipeline. A group `( … )` comes back here for its inside.
    fn execute_commands(&mut self, line: &str) -> Option<u32> {
        for (link, command) in split_chain(line) {
            // GOTO leaves the rest of its line, and so does the shell's end.
            if self.jumped() || self.ending() { break; }
            let run = match link {
                Chain::Then => true,
                Chain::And => self.last_rc.get() == 0,
                Chain::Or => self.last_rc.get() != 0,
            };
            if !run { continue; }
            if let Some(code) = self.execute_pipeline(parse_command(&command)) {
                return Some(code);
            }
        }
        None
    }

    /// Execute a pipeline parsed from a command line.
    fn execute_pipeline(&mut self, parsed: ParsedCommand) -> Option<u32> {
        let segments = parsed.segments;
        if segments.iter().all(|s| s.is_empty()) { return None; }

        // Validate and prepare stdout sink (but keep errors going to Vio during setup).
        let final_sink = if let Some((ref path, append)) = parsed.stdout_redir {
            match self.open_redirect(path, append) {
                Ok(sink) => Some(sink),
                Err(msg) => {
                    self.error(&msg);
                    self.last_rc.set(RC_BUILTIN_FAILED);
                    return None;
                }
            }
        } else {
            None
        };
        let error_sink = match parsed.stderr_redir {
            None => None,
            Some(parse::ErrRedir::Stdout) => Some(ErrorSink::Output),
            Some(parse::ErrRedir::File(ref path, append)) => match self.open_redirect(path, append) {
                Ok(OutputSink::File(f)) => Some(ErrorSink::File(f)),
                Ok(OutputSink::Discard) => Some(ErrorSink::Discard),
                Ok(_) => Some(ErrorSink::Screen),
                Err(msg) => {
                    self.error(&msg);
                    self.last_rc.set(RC_BUILTIN_FAILED);
                    return None;
                }
            },
        };

        // Prepare stdin source.
        let initial_stdin = if let Some(ref path) = parsed.stdin_file
            && super::vfs::DriveManager::check_device_name(path) == Some("NUL") {
            Some(InputSource::Data(VecDeque::new()))
        } else if let Some(ref path) = parsed.stdin_file {
            // Through its drive, so a file in a package reads too (ADR-0165
            // addendum); bounded: the program reads it from memory (code
            // review 2026-12-04: `< big.dat` was read whole, however large).
            let content = crate::loader::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, path, MAX_INPUT_FILE as usize);
            match content {
                Ok(bytes) => Some(InputSource::Data(bytes.into())),
                Err(super::vfs::Os2Error::FILE_NOT_FOUND | super::vfs::Os2Error::PATH_NOT_FOUND) => {
                    self.fail(texts::CMD_FILE_NOT_FOUND_NAMED, &[("file", path)]);
                    self.last_rc.set(RC_BUILTIN_FAILED);
                    return None;
                }
                Err(e) => {
                    let why = if e == super::vfs::Os2Error::NOT_ENOUGH_MEMORY {
                        self.text(texts::CMD_TOO_LARGE, &[("size", &(MAX_INPUT_FILE >> 20))])
                    } else {
                        self.text(texts::CMD_OS2_ERROR, &[("number", &e.0)])
                    };
                    self.fail(texts::CMD_CANNOT_READ, &[("file", path), ("why", &why)]);
                    self.last_rc.set(RC_BUILTIN_FAILED);
                    return None;
                }
            }
        } else {
            None
        };

        // The redirections hold for this command only: what was there
        // before (the screen, the keyboard, or a script's caller's file or
        // pipe) comes back after it.
        let mut saved_input = initial_stdin.map(|src| self.input_source.replace(src));
        let saved_output = final_sink.map(|sink| self.output_sink.replace(sink));
        let saved_error = error_sink.map(|sink| self.error_sink.replace(sink));

        let n = segments.len();
        let mut result = None;
        // A pipeline inside this one's command (a group) runs its own.
        let outer_feeds = self.feeds_next.replace(false);
        let first_running = self.running.borrow().len();

        for (i, segment) in segments.iter().enumerate() {
            let segment = segment.trim();
            if segment.is_empty() { continue; }

            if i < n - 1 {
                // Not the last: a program writes into a pipe the next
                // command reads as it comes; a built-in's output is held.
                let prev_sink = self.output_sink.replace(OutputSink::Buffer(Vec::new()));
                self.feeds_next.set(true);
                result = self.execute_segment(segment);
                self.feeds_next.set(false);
                let captured = match self.output_sink.replace(prev_sink) {
                    OutputSink::Buffer(v) => v,
                    _ => Vec::new(),
                };
                let next = match self.piped_out.borrow_mut().take() {
                    Some(pipe) => InputSource::Pipe(pipe),
                    None => InputSource::Data(captured.into()),
                };
                let previous = self.input_source.replace(next);
                saved_input.get_or_insert(previous);
            } else {
                result = self.execute_segment(segment);
            }

            if result.is_some() { break; }
        }

        if let Some(output) = saved_output { self.output_sink.replace(output); }
        if let Some(error) = saved_error { self.error_sink.replace(error); }
        // Putting the input back closes a pipe nobody read to its end, so a
        // program still writing into it gets an error, not a wait.
        if let Some(input) = saved_input { self.input_source.replace(input); }
        self.piped_out.borrow_mut().take();
        let started: Vec<_> = self.running.borrow_mut().drain(first_running..).collect();
        for mut child in started { let _ = self.wait_child(&mut child); }
        // The window's keys come back once its programs ended.
        if first_running == 0 { self.pipeline_relay.borrow_mut().take(); }
        self.feeds_next.set(outer_feeds);

        result
    }

    /// Run the command an IF or a FOR runs, one level deeper, within
    /// [`MAX_COMMAND_DEPTH`]: past it, an error and `RC_BUILTIN_FAILED`.
    fn execute_nested(&mut self, command: &str) -> Option<u32> {
        if self.depth_of_commands.get() >= MAX_COMMAND_DEPTH {
            self.fail(texts::CMD_NESTED_COMMANDS, &[]);
            self.last_rc.set(RC_BUILTIN_FAILED);
            return None;
        }
        self.depth_of_commands.set(self.depth_of_commands.get() + 1);
        let result = self.execute_segment(command);
        self.depth_of_commands.set(self.depth_of_commands.get() - 1);
        result
    }

    /// Execute a single (non-pipeline) command segment.
    fn execute_segment(&mut self, line: &str) -> Option<u32> {
        // A group: its inside is a command line of its own, already
        // expanded; the group's redirections hold for all of it.
        if let Some(inner) = group_inside(line) {
            if self.depth_of_groups.get() >= MAX_GROUP_DEPTH {
                self.fail(texts::CMD_NESTED_GROUPS, &[]);
                self.last_rc.set(RC_BUILTIN_FAILED);
                return None;
            }
            self.depth_of_groups.set(self.depth_of_groups.get() + 1);
            let result = self.execute_commands(inner);
            self.depth_of_groups.set(self.depth_of_groups.get() - 1);
            return result;
        }
        let tokens = tokenize(line);
        if tokens.is_empty() { return None; }

        let cmd = tokens[0].to_uppercase();
        let args: Vec<&str> = tokens[1..].to_vec();

        debug!("cmd: cmd='{}' args={:?}", cmd, args);

        // A built-in leaves 0, or `RC_BUILTIN_FAILED` after an error;
        // a program its exit code (`exec_external`).
        self.failed.set(false);
        let builtin_rc = |shell: &Self| shell.last_rc.set(if shell.failed.get() { RC_BUILTIN_FAILED } else { 0 });
        // What follows the command's name, as typed; `raw` keeps its
        // blanks after one separator (ECHO, PROMPT, PATH).
        let rest = first_word(line).1;
        let after = &line.trim_start()[tokens[0].len()..];
        let raw = after.strip_prefix([' ', '\t']).unwrap_or(after);
        let result = match cmd.as_str() {
            "REM" => None,
            // The text after one separator, blanks kept.
            "ECHO" => { self.cmd_echo(raw); None }
            "PROMPT" => { self.cmd_prompt(raw); None }
            "PATH" => { self.cmd_path(raw); None }
            "DPATH" => { self.cmd_dpath(raw); None }
            "DATE" => { self.cmd_date(raw); None }
            "TIME" => { self.cmd_time(raw); None }
            "DETACH" => { self.cmd_detach(&args); None }
            "START" => { self.cmd_start(rest); None }
            // `ECHO.` writes an empty line, `ECHO.text` the text.
            _ if cmd.starts_with("ECHO.") => { self.writeln(&line.trim_start()["ECHO.".len()..]); None }
            "GOTO" => { self.cmd_goto(rest); None }
            "SHIFT" => { self.cmd_shift(); None }
            "SETLOCAL" => { self.cmd_setlocal(); None }
            "ENDLOCAL" => { self.end_local(); None }
            "PAUSE" => { self.cmd_pause(); None }
            // These leave the return code of the command they run.
            "IF" => return self.cmd_if(rest),
            "FOR" => return self.cmd_for(rest),
            "CALL" => return self.cmd_call(rest),
            "CLS"  => { self.cmd_cls(); None }
            "VER"  => { self.cmd_ver(); None }
            "KEYB" => { self.cmd_keyb(&args); None }
            "HELP" => { self.cmd_help(); None }
            "SET"  => { self.cmd_set(&args); None }
            "CD" | "CHDIR" => { self.cmd_cd(&args); None }
            "DIR"  => { self.cmd_dir(&args); None }
            "TYPE" => { self.cmd_type(&args); None }
            "MD" | "MKDIR" => { self.cmd_md(&args); None }
            "RD" | "RMDIR" => { self.cmd_rd(&args); None }
            "DEL" | "ERASE" => { self.cmd_del(&args); None }
            "COPY" => { self.cmd_copy(&args); None }
            "REN" | "RENAME" => { self.cmd_ren(&args); None }
            "MOVE" => { self.cmd_move(&args); None }
            "VOL" => { self.cmd_vol(&args); None }
            "LABEL" => { self.cmd_label(&args); None }
            "VERIFY" => { self.cmd_verify(&args); None }
            "CHCP" => { self.cmd_chcp(&args); None }
            "ATTRIB" => { self.cmd_attrib(&args); None }
            "TREE" => { self.cmd_tree(&args); None }
            // XCOPY leaves its own return codes (0, 1, 2, 4).
            "XCOPY" => { let rc = self.cmd_xcopy(&args); self.last_rc.set(rc); return None; }
            "EXIT" => {
                let code = args.first()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                Some(code)
            }
            // Drive-letter change: "C:", "D:", …
            _ if cmd.len() == 2 && cmd.ends_with(':') => {
                let c = cmd.chars().next().unwrap();
                if c.is_ascii_alphabetic() {
                    self.cmd_change_drive(c as u8 - b'A' + 1);
                } else {
                    self.fail(texts::CMD_INVALID_DRIVE, &[]);
                }
                None
            }
            // External program or .cmd script: it sets the return code.
            _ => return self.exec_external(tokens[0], &args, false),
        };
        builtin_rc(self);
        result
    }
}

// ── Loader entry point ────────────────────────────────────────────────────────

/// Run one command line in a built-in shell over `shared`, as
/// `DosExecPgm("CMD.EXE /C line")` does: ADDRESS CMD of a program's REXX
/// (ADR-0085). Returns its return code.
pub(crate) fn run_shell_command(shared: Arc<SharedState>, env: Vec<(String, String)>, line: &str) -> u32 {
    let mut shell = CmdShell::new(shared, env);
    shell.run(&["CMD.EXE".into(), format!("/C {line}")])
}

impl super::Loader {
    /// The built-in shell in this process with the arguments at `p_arg` (a
    /// double-null-terminated string, 0 none) and the environment at
    /// `p_env` (0: the program's own), its exit code in `p_res`: the unit
    /// tests' harness (`DosExecPgm` starts CMD.EXE as a child, ADR-0014
    /// addendum).
    #[cfg(test)]
    pub fn run_builtin_cmd(&self, p_arg: u32, p_env: u32, p_res: u32) -> u32 {
        let mut args = Vec::new();
        if p_arg != 0 {
            let mut current = Vec::new();
            for offset in 0..4096u32 {
                let byte = p_arg.checked_add(offset).and_then(|a| self.guest_read::<u8>(a)).unwrap_or(0);
                if byte != 0 { current.push(byte); continue; }
                if current.is_empty() { break; }
                args.push(String::from_utf8_lossy(&std::mem::take(&mut current)).into_owned());
            }
        }
        let env_ptr = if p_env != 0 { p_env } else { self.guest_read::<u32>(super::constants::PIB_BASE + 0x10).unwrap_or(0) };
        let codepage = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let strings: Vec<String> = if env_ptr != 0 { self.read_env_block(env_ptr) } else { Vec::new() }
            .iter().map(|s| super::codepage::cp_decode(s, codepage)).collect();
        let mut shell = CmdShell::new(Arc::clone(&self.shared), parse_env(&strings));
        let exit_code = shell.run(&args);
        if p_res != 0 {
            self.guest_write::<u32>(p_res, 0).unwrap();
            self.guest_write::<u32>(p_res.wrapping_add(4), exit_code).unwrap();
        }
        super::constants::NO_ERROR
    }

    /// `warpine CMD.EXE [args]` on its standard streams
    /// (`text_screen::on_streams`): runs the shell
    /// synchronously and calls `std::process::exit` when done.
    pub fn run_builtin_cmd_main(&mut self, host_args: &[&str]) {
        if self.shared.console_mgr.lock_or_recover().typed_at_a_terminal() {
            super::host_signal::note_interrupts();
        }
        let exit_code = self.run_builtin_cmd_main_inner(host_args);
        self.shared.leave_thread_session();
        super::exit_report::report(super::exit_report::End { code: exit_code, ..self.shared.end() });
        std::process::exit(exit_code as i32);
    }

    /// Entry point for the **VIO window**: spawned on a worker thread
    /// while `run_pm_loop` runs on the main thread. Signals completion via
    /// `SharedState::exit_code` + `exit_requested` so the main thread can clean up.
    pub fn run_builtin_cmd_sdl(self: Arc<Self>, host_args: Vec<String>) {
        let args: Vec<&str> = host_args.iter().map(|s| s.as_str()).collect();
        let exit_code = self.run_builtin_cmd_main_inner(&args);
        self.shared.exit_code.store(exit_code as i32, std::sync::atomic::Ordering::Relaxed);
        self.shared.exit_requested.store(true, std::sync::atomic::Ordering::Relaxed);
        self.shared.kbd_cond.notify_all();
    }

    fn run_builtin_cmd_main_inner(&self, host_args: &[&str]) -> u32 {
        // The files its parent has open are its, and its children's.
        self.take_inherited_files();
        // Synthesise the args vector that CmdShell::run() expects:
        // args[0] = program name (ignored by run()), args[1..] = shell args/flags.
        // OS/2 passes one argument string: the host's arguments (`/C`,
        // `DIR C:\`) joined by blanks, as a shell would have typed them.
        // A parent's DosExecPgm passes its argument string instead
        // (`WARPINE_OS2ARGS`), whole, as the program reads it.
        let codepage = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let mut args: Vec<String> = vec!["CMD.EXE".to_string()];
        if super::inherit::StartupInfo::from_parent() {
            let given = self.shared.startup.lock_or_recover().args.clone();
            if !given.is_empty() { args.push(super::codepage::cp_decode(&given, codepage)); }
        } else if !host_args.is_empty() {
            args.push(host_args.join(" "));
        }
        debug!("run_builtin_cmd: args={:?}", args);

        // The OS/2 environment a parent passed, else Warpine's default —
        // never the host's.
        // The parent's environment, else CONFIG.SYS's (`config_sys.rs`).
        let given = self.shared.startup.lock_or_recover().env.clone();
        let env = given.unwrap_or_else(|| self.shared.initial_environment());
        let strings: Vec<String> = env.iter().map(|s| super::codepage::cp_decode(s, codepage)).collect();
        let mut shell = CmdShell::new(Arc::clone(&self.shared), parse_env(&strings));
        shell.run(&args)
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::constants::NO_ERROR;
    use super::builtins::ver_line;

    // ── Integration: run shell, queue keystrokes, check output ───────────────

    use super::super::Loader;
    use super::super::mutex_ext::MutexExt;

    /// Push keystrokes into the SDL kbd_queue and return the VioManager
    /// contents after the shell processes them.
    fn push_keys(loader: &Loader, keys: &[KbdKeyInfo]) {
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let mut q = loader.shared.kbd_queue.lock().unwrap();
        for &k in keys {
            q.push_back(k);
        }
        drop(q);
        loader.shared.kbd_cond.notify_all();
    }

    fn key_char(ch: u8) -> KbdKeyInfo { KbdKeyInfo { ch, scan: 0, state: 0, time: 0 } }
    fn key_scan(scan: u8) -> KbdKeyInfo { KbdKeyInfo { ch: 0, scan, state: 0, time: 0 } }
    fn key_enter() -> KbdKeyInfo { KbdKeyInfo { ch: 0x0D, scan: SCAN_ENTER, state: 0, time: 0 } }

    fn screen_text(loader: &Loader) -> String {
        let vio = loader.shared.console_mgr.lock_or_recover();
        vio.buffer.iter().map(|(c, _)| *c).collect()
    }

    #[test]
    fn test_cmd_ver_output() {
        let loader = Loader::new_mock();
        push_keys(&loader, &[
            key_char(b'v'), key_char(b'e'), key_char(b'r'), key_enter(),
            // exit
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b't'), key_enter(),
        ]);
        let rc = loader.run_builtin_cmd(0, 0, 0);
        assert_eq!(rc, NO_ERROR);
        let screen = screen_text(&loader);
        assert!(screen.contains("Warpine"), "screen should contain 'Warpine': {:?}", &screen[..80]);
        assert!(screen.contains(&ver_line()), "VER names the release version: {screen:?}");
    }

    /// The files its parent passed are the shell's under their numbers, and
    /// so its children's.
    #[test]
    fn the_shell_takes_its_parents_files() {
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("A.TXT"), b"x").unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let from = super::super::vfs::ChildFile { handle: 5, state: 0x42, drive: 2, path: "A.TXT".into(), file: 1 };
        let file = std::fs::File::open(dir.path().join("A.TXT")).unwrap();
        loader.shared.inherited_files.lock_or_recover().push((from, Some(file)));
        loader.run_builtin_cmd_main_inner(&["/C", "VER"]);
        assert!(loader.shared.drive_mgr.lock_or_recover().is_file(5));
        assert!(loader.shared.inherited_files.lock_or_recover().is_empty());
    }

    #[test]
    fn test_ver_line_ends_with_the_release_version() {
        let line = ver_line();
        let version = line.rsplit(' ').next().unwrap();
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        let parts: Vec<&str> = version.split('.').collect();
        assert_eq!(parts.len(), 3, "a release version is X.Y.Z: {version}");
        assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()), "numeric: {version}");
    }

    #[test]
    fn test_cmd_echo_output() {
        let loader = Loader::new_mock();
        push_keys(&loader, &[
            key_char(b'e'), key_char(b'c'), key_char(b'h'), key_char(b'o'),
            key_char(b' '), key_char(b'H'), key_char(b'i'), key_enter(),
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b't'), key_enter(),
        ]);
        let rc = loader.run_builtin_cmd(0, 0, 0);
        assert_eq!(rc, NO_ERROR);
        let screen = screen_text(&loader);
        assert!(screen.contains('H') && screen.contains('i'),
            "echo Hi should appear on screen");
    }

    #[test]
    fn test_cmd_exit_code() {
        let loader = Loader::new_mock();
        // exit 42
        push_keys(&loader, &[
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b't'),
            key_char(b' '), key_char(b'4'), key_char(b'2'), key_enter(),
        ]);
        let p_res = 0x3000u32;
        loader.guest_write::<u32>(p_res, 0xDEAD).unwrap();
        loader.guest_write::<u32>(p_res.wrapping_add(4), 0xDEAD).unwrap();
        let rc = loader.run_builtin_cmd(0, 0, p_res);
        assert_eq!(rc, NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(p_res), Some(0));
        assert_eq!(loader.guest_read::<u32>(p_res.wrapping_add(4)), Some(42));
    }

    #[test]
    fn test_cmd_backspace_editing() {
        let loader = Loader::new_mock();
        // Type "exiz", backspace to correct to "exit", enter
        push_keys(&loader, &[
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b'z'),
            KbdKeyInfo { ch: 0x08, scan: SCAN_BACKSPACE, state: 0, time: 0 },
            key_char(b't'), key_enter(),
        ]);
        let rc = loader.run_builtin_cmd(0, 0, 0);
        assert_eq!(rc, NO_ERROR, "corrected 'exit' should run and return NO_ERROR");
    }

    #[test]
    fn test_cmd_history_navigation() {
        let loader = Loader::new_mock();
        // Type "ver", enter, then up arrow → should reload "ver", then enter again, then exit
        push_keys(&loader, &[
            key_char(b'v'), key_char(b'e'), key_char(b'r'), key_enter(),
            key_scan(SCAN_UP),   // recall "ver"
            key_enter(),          // run it again
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b't'), key_enter(),
        ]);
        let rc = loader.run_builtin_cmd(0, 0, 0);
        assert_eq!(rc, NO_ERROR);
        let screen = screen_text(&loader);
        // "Warpine" should appear twice (two ver runs)
        let count = screen.match_indices("Warpine").count();
        assert!(count >= 2, "ver ran twice, 'Warpine' should appear ≥2 times");
    }

    #[test]
    fn test_cmd_rem_is_ignored() {
        let loader = Loader::new_mock();
        push_keys(&loader, &[
            // REM this is a comment
            key_char(b'r'), key_char(b'e'), key_char(b'm'),
            key_char(b' '), key_char(b't'), key_char(b'e'), key_char(b's'), key_char(b't'),
            key_enter(),
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b't'), key_enter(),
        ]);
        let rc = loader.run_builtin_cmd(0, 0, 0);
        assert_eq!(rc, NO_ERROR, "REM line should not cause an error");
    }

    #[test]
    fn test_cmd_slash_c_runs_once() {
        // /C echo hello → echo, then exit immediately
        let (once, cmd) = parse_shell_flags(&[
            "CMD.EXE".into(),
            "/C echo hello".into(),
        ]);
        assert!(once);
        assert_eq!(cmd.as_deref(), Some("echo hello"));
    }

    #[test]
    fn test_cmd_unknown_command_does_not_crash() {
        let loader = Loader::new_mock();
        push_keys(&loader, &[
            // Type an unknown command
            key_char(b'x'), key_char(b'y'), key_char(b'z'), key_char(b'z'), key_enter(),
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b't'), key_enter(),
        ]);
        let rc = loader.run_builtin_cmd(0, 0, 0);
        assert_eq!(rc, NO_ERROR, "unknown command should not crash the shell");
        let screen = screen_text(&loader);
        assert!(screen.contains("not recognized"), "should show error for unknown command");
    }

    // ── Pipeline integration ──────────────────────────────────────────────────

    #[test]
    fn test_cmd_pipe_echo_to_ver() {
        // "echo hi | ver" — ver output should appear
        let loader = Loader::new_mock();
        push_keys(&loader, &[
            key_char(b'e'), key_char(b'c'), key_char(b'h'), key_char(b'o'),
            key_char(b' '), key_char(b'h'), key_char(b'i'),
            key_char(b' '), key_char(b'|'), key_char(b' '),
            key_char(b'v'), key_char(b'e'), key_char(b'r'),
            key_enter(),
            key_char(b'e'), key_char(b'x'), key_char(b'i'), key_char(b't'), key_enter(),
        ]);
        let rc = loader.run_builtin_cmd(0, 0, 0);
        assert_eq!(rc, NO_ERROR);
        let screen = screen_text(&loader);
        assert!(
            screen.contains("Warpine"),
            "ver output should appear after pipe: {:?}",
            &screen[..200.min(screen.len())]
        );
    }

    /// A mock loader whose drive C is a fresh temporary directory.
    fn loader_with_drive_c() -> (Loader, tempfile::TempDir) {
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().expect("tempdir");
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).expect("backend")));
        (loader, dir)
    }

    /// A prompt waiting for a key ends as soon as the process is asked to:
    /// the end wakes the wait, which has only a safety timeout of a second
    /// (an idle prompt woke 20 times a second; measured 2026-12-09).
    #[test]
    fn a_waiting_prompt_ends_when_the_process_does() {
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let shared = Arc::clone(&loader.shared);
        let waiter = std::thread::spawn(move || {
            let shell = CmdShell::new(shared, Vec::new());
            let asked = std::time::Instant::now();
            (shell.read_key().is_none(), asked)
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        let ended_at = std::time::Instant::now();
        super::super::signals::request_exit(&loader.shared, 0);
        let (none, _) = waiter.join().unwrap();
        assert!(none, "no key: the shell ends");
        assert!(ended_at.elapsed() < std::time::Duration::from_millis(500), "woken, not timed out");
    }

    #[test]
    fn test_cmd_echo_redirect_to_file() {
        let (loader, drive) = loader_with_drive_c();
        let host = drive.path().join("CMDREDIR.TXT");
        {
            let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
            shell.execute_line("echo hello > C:\\CMDREDIR.TXT");
        }
        let content = std::fs::read_to_string(&host).unwrap_or_default();
        assert!(content.contains("hello"), "redirected file should contain 'hello', got: {content:?}");
    }

    #[test]
    fn test_cmd_append_redirect() {
        let (loader, drive) = loader_with_drive_c();
        let host = drive.path().join("CMDAPPND.TXT");
        {
            let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
            shell.execute_line("echo line1 > C:\\CMDAPPND.TXT");
            shell.execute_line("echo line2 >> C:\\CMDAPPND.TXT");
        }
        let content = std::fs::read_to_string(&host).unwrap_or_default();
        assert!(content.contains("line1"), "file should contain 'line1'");
        assert!(content.contains("line2"), "file should contain 'line2' after append");
    }

    /// A script is a file whose own extension is `.CMD`, whatever its
    /// folders are called (code review 2026-12-06).
    #[test]
    fn only_a_cmd_extension_makes_a_script() {
        let (loader, drive) = loader_with_drive_c();
        std::fs::create_dir_all(drive.path().join("X.CMD")).unwrap();
        std::fs::write(drive.path().join("X.CMD/TOOL.EXE"), b"MZ").unwrap();
        std::fs::write(drive.path().join("X.CMD/RUN.CMD"), b"@echo hi\r\n").unwrap();
        let shell = CmdShell::new(Arc::clone(&loader.shared), parse_env(&["PATH=C:\\"]));
        assert_eq!(shell.find_program("C:\\X.CMD\\TOOL").map(|(_, script)| script), Some(false));
        assert_eq!(shell.find_program("C:\\X.CMD\\RUN").map(|(_, script)| script), Some(true));
    }

    /// Scripts and input in a package (ADR-0165 addendum): a batch file, a
    /// REXX script calling a REXX routine of its own, and `<` input, all
    /// in a package's read-only folder, which has no host path.
    #[test]
    fn scripts_and_input_in_a_package_read_through_the_drive() {
        let (loader, _drive) = loader_with_drive_c();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("WAP.TOML".into(), b"[package]\nid = \"org.example.s\"\nname = \"S\"\nversion = \"1\"\nprogram = \"P.EXE\"\n".to_vec()),
            ("P.EXE".into(), b"MZ".to_vec()),
            ("HELLO.CMD".into(), b"@echo from the package\r\n".to_vec()),
            ("HI.CMD".into(), b"/* */\r\nparse pull line\r\nsay 'read:' line\r\nsay twice(2)\r\n".to_vec()),
            ("TWICE.CMD".into(), b"/* */\r\nreturn arg(1) * 2\r\n".to_vec()),
            ("DATA.TXT".into(), b"packaged line\r\n".to_vec()),
        ];
        let data = crate::wap::zip::write(&files).unwrap();
        loader.shared.drive_mgr.lock_or_recover()
            .mount_folder(2, "PKG", Box::new(crate::loader::vfs_package::PackageBackend::new(data).unwrap())).unwrap();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), parse_env(&["PATH=C:\\PKG"]));
        shell.capture();
        assert!(loader.shared.drive_mgr.lock_or_recover().resolve_to_host_path("C:\\PKG\\HELLO.CMD").is_none(), "no host path");
        shell.execute_line("C:\\PKG\\HELLO");
        shell.execute_line("hi < C:\\PKG\\DATA.TXT");
        let out = buffered(&shell);
        assert!(out.contains("from the package"), "{out}");
        assert!(out.contains("read: packaged line") && out.contains('4'), "{out}");
        assert_eq!(shell.last_rc.get(), 0, "{out}");
    }

    /// Round six: CMD.EXE reaches inside a `.WAP` file of a drive through
    /// the drives: TYPE reads a file there, COPY copies one out (and is
    /// refused one in), DIR lists the package, and a program named by its
    /// path through the `.WAP` is found as DosExecPgm finds it.
    #[test]
    fn type_copy_dir_and_programs_inside_a_wap_file() {
        let (loader, drive) = loader_with_drive_c();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("WAP.TOML".into(), b"[package]\nid = \"org.example.k\"\nname = \"K\"\nversion = \"1\"\nprogram = \"P.EXE\"\n".to_vec()),
            ("P.EXE".into(), b"MZ".to_vec()),
            ("README.TXT".into(), b"read me inside\r\n".to_vec()),
            ("BIN/".into(), Vec::new()),
            ("BIN/TOOL.EXE".into(), b"MZ tool".to_vec()),
        ];
        std::fs::create_dir_all(drive.path().join("APPS")).unwrap();
        std::fs::write(drive.path().join("APPS/X.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        shell.execute_line("type C:\\APPS\\X.WAP\\README.TXT");
        assert!(buffered(&shell).contains("read me inside"), "{}", buffered(&shell));
        shell.execute_line("copy C:\\APPS\\X.WAP\\README.TXT C:\\OUT.TXT");
        assert_eq!(std::fs::read(drive.path().join("OUT.TXT")).unwrap(), b"read me inside\r\n", "copied out");
        shell.execute_line("copy C:\\OUT.TXT C:\\APPS\\X.WAP\\NEW.TXT");
        assert_ne!(shell.last_rc.get(), 0, "nothing is copied into a package");
        shell.capture();
        shell.execute_line("dir C:\\APPS\\X.WAP\\");
        let listed = buffered(&shell);
        assert!(listed.contains("README.TXT") && listed.contains("BIN"), "{listed}");
        // A program by its path through the package: the package's file,
        // the program in it, and the file's identity.
        let (program, script) = shell.find_program("C:\\APPS\\X.WAP\\BIN\\TOOL.EXE").expect("found inside the package");
        assert!(!script);
        assert!(matches!(&program, crate::loader::program_file::ProgramFile::InPackage { program, .. } if program == "BIN/TOOL.EXE"),
                "{program:?}");
        assert!(shell.find_program("C:\\APPS\\X.WAP\\BIN\\NONE.EXE").is_none());
    }

    /// Code review 2026-12-03: `> NUL` is the null device, not a file, and
    /// `2>` takes the error messages.
    #[test]
    fn nul_is_a_device_and_errors_follow_2_redirections() {
        let (loader, drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.execute_line("echo gone > NUL");
        shell.execute_line("echo gone too > C:\\SUB\\nul.txt");
        assert_eq!(std::fs::read_dir(drive.path()).unwrap().count(), 0, "no file made");
        shell.execute_line("cd C:\\NOPE 2> errs.txt");
        let errs = std::fs::read_to_string(drive.path().join("errs.txt")).unwrap_or_default();
        assert!(!errs.is_empty(), "the error went to the file");
        assert_ne!(shell.last_rc.get(), 0);
        shell.capture();
        shell.execute_line("cd C:\\NOPE 2> NUL");
        assert!(buffered(&shell).is_empty(), "the error went nowhere");
        shell.execute_line("cd C:\\NOPE > both.txt 2>&1");
        let both = std::fs::read_to_string(drive.path().join("both.txt")).unwrap_or_default();
        assert!(!both.is_empty(), "2>&1 follows the output");
        shell.execute_line("echo x < NUL > in.txt");
        let text = std::fs::read_to_string(drive.path().join("in.txt")).unwrap_or_default();
        assert_eq!(text.trim(), "x", "< NUL opens: {text:?}");
    }

    /// A redirection never names a host file outside the drives: a host
    /// path, `..` out of the drive or a relative name with no drive all
    /// stay inside drive C or fail.
    #[test]
    fn test_cmd_redirect_stays_inside_the_drives() {
        let (loader, drive) = loader_with_drive_c();
        let outside = tempfile::tempdir().expect("tempdir");
        let target = outside.path().join("escaped.txt");
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.execute_line(&format!("echo no > {}", target.display()));
        assert!(!target.exists(), "a host path is not a drive path");
        shell.execute_line("echo no > C:\\..\\..\\escaped.txt");
        assert!(!drive.path().parent().unwrap().join("escaped.txt").exists(), "no way out through ..");
        shell.execute_line("echo yes > inside.txt");
        assert!(drive.path().join("inside.txt").exists(), "a relative name lands on the current drive");
    }


    /// The output a shell wrote into its buffer.
    fn buffered(shell: &CmdShell) -> String {
        match &*shell.output_sink.borrow() {
            OutputSink::Buffer(b) => String::from_utf8_lossy(b).into_owned(),
            _ => unreachable!("the test set a buffer"),
        }
    }

    /// Asked to end from outside, the shell ends by itself, with the exit
    /// code of a program that `XCPT_SIGNAL_KILLPROC` ends: at its prompt,
    /// and before the next command of a line, of a script or of a FOR
    /// (investigated 2026-12-27: it was ended after `KILL_GRACE` only).
    #[test]
    fn a_shell_asked_to_end_ends_by_itself() {
        use super::super::signals::{end_session, SIGNAL_EXIT_CODE};
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let shared = Arc::clone(&loader.shared);
        let at_its_prompt = std::thread::spawn(move || CmdShell::new(shared, Vec::new()).run(&["CMD.EXE".into()]));
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!at_its_prompt.is_finished(), "it waits for a line");
        let asked = std::time::Instant::now();
        end_session(&loader.shared);
        assert_eq!(at_its_prompt.join().unwrap(), SIGNAL_EXIT_CODE);
        assert!(asked.elapsed() < super::super::signals::KILL_GRACE / 2, "at once: {:?}", asked.elapsed());

        let (loader, drive, mut shell) = shell_with(&[("S.CMD", "@md C:\\D3\r\n")]);
        shell.execute_line("md C:\\D1");
        end_session(&loader.shared);
        for line in ["md C:\\D2 & md C:\\D4", "C:\\S.CMD", "for %i in (5 6) do md C:\\D%i"] { shell.execute_line(line); }
        let made = |n: u8| drive.path().join(format!("D{n}")).exists();
        assert_eq!((1..=6).filter(|&n| made(n)).collect::<Vec<_>>(), [1]);
    }

    /// A built-in leaves 0, or 1 after an error; `&&` and `||` follow it;
    /// a `REM` line is skipped whole.
    #[test]
    fn builtins_leave_return_codes_for_and_and_or() {
        let (loader, _drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        assert_eq!(shell.execute_line("cd NOSUCH && echo wrong || echo right"), None);
        assert_eq!(shell.last_rc.get(), 0, "ECHO worked");
        shell.execute_line("cd NOSUCH");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED);
        shell.execute_line("md SUB & cd SUB && echo in-sub");
        assert_eq!(shell.last_rc.get(), 0);
        shell.execute_line("REM x & echo remark-ran");
        shell.execute_line(":label & echo label-ran");
        let text = buffered(&shell);
        assert!(text.contains("right") && text.contains("in-sub"), "{text}");
        for wrong in ["wrong", "remark-ran", "label-ran"] {
            assert!(!text.contains(wrong), "{wrong}: {text}");
        }
        assert_eq!(shell.current_path(), "C:\\SUB");
    }

    /// A script writes where its caller's output goes (`S.CMD > file`),
    /// and the shell's own output comes back to the screen afterwards.
    #[test]
    fn a_scripts_output_follows_its_redirection() {
        let (loader, drive) = loader_with_drive_c();
        std::fs::write(drive.path().join("S.CMD"), b"@echo off\r\necho from-script\r\necho second | echo third\r\n").unwrap();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.execute_line("S.CMD > OUT.TXT");
        let file = std::fs::read_to_string(drive.path().join("OUT.TXT")).unwrap();
        assert_eq!(file, "from-script\r\nthird\r\n");
        assert!(matches!(&*shell.output_sink.borrow(), OutputSink::Vio), "the screen again");
        assert!(matches!(&*shell.input_source.borrow(), InputSource::Kbd), "the keyboard again");
    }

    /// KEYB needs a keyboard DEVINFO statement; then it switches the
    /// layout, refuses one Warpine lacks, and alone shows the current one.
    #[test]
    fn keyb_switches_the_layout() {
        let (loader, drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        shell.execute_line("KEYB GR");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED, "no DEVINFO: {}", buffered(&shell));
        assert_eq!(loader.shared.keyboard_layout().code, "US");

        let (loader, drive2) = loader_with_drive_c();
        drop(drive);
        std::fs::write(drive2.path().join("CONFIG.SYS"), b"DEVINFO=KBD,US,C:\\OS2\\KEYBOARD.DCP\r\n").unwrap();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        shell.execute_line("keyb gr");
        assert_eq!(shell.last_rc.get(), 0);
        assert_eq!(loader.shared.keyboard_layout().code, "GR");
        shell.execute_line("KEYB FR 120");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED, "a subcountry Warpine lacks");
        shell.execute_line("KEYB RU");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED);
        assert_eq!(loader.shared.keyboard_layout().code, "GR", "unchanged");
        shell.execute_line("KEYB FR 189");
        shell.execute_line("KEYB");
        let text = buffered(&shell);
        assert!(text.contains("FR"), "{text}");
    }

    /// PROMPT sets the prompt's template, which the prompt shows; PROMPT
    /// alone goes back to the default.
    #[test]
    fn prompt_sets_the_prompt() {
        let (loader, _drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        shell.write_prompt();
        shell.execute_line("PROMPT $p$g ");
        shell.write_prompt();
        shell.execute_line("PROMPT rc=$r$_");
        shell.execute_line("cd NOSUCH");
        shell.write_prompt();
        shell.execute_line("PROMPT");
        shell.write_prompt();
        let text = buffered(&shell);
        assert!(text.starts_with("[C:\\] C:\\>"), "{text}");
        assert!(text.contains("rc=1\r\n[C:\\] "), "the failed CD's code, then the default again: {text}");
        assert!(!shell.env.borrow().iter().any(|(k, _)| k == "PROMPT"));
    }

    /// A shell over a drive C holding `files` (paths with `/`), writing
    /// into a buffer.
    fn shell_with(files: &[(&str, &str)]) -> (Loader, tempfile::TempDir, CmdShell) {
        let (loader, drive) = loader_with_drive_c();
        for (path, text) in files {
            let host = drive.path().join(path);
            if path.ends_with('/') {
                std::fs::create_dir_all(&host).unwrap();
            } else {
                std::fs::create_dir_all(host.parent().unwrap()).unwrap();
                std::fs::write(&host, text).unwrap();
            }
        }
        let shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        (loader, drive, shell)
    }

    /// DATE and TIME set the session clock (never the host's) and show it;
    /// without a value they ask for one, and an empty line keeps it.
    #[test]
    fn date_and_time_move_the_session_clock() {
        use super::system::format_date;
        let (loader, _d, mut shell) = shell_with(&[]);
        // In the country's order (the host's locale chooses it).
        let fmt = loader.shared.locale().time.date_fmt;
        shell.execute_line(&format!("DATE {}", format_date(2030, 7, 4, fmt, '-')));
        shell.execute_line("TIME 08:09:10");
        let ms = loader.shared.clock.now_ms();
        let lt = super::super::clock::unix_to_local(ms / 1000).unwrap();
        assert_eq!((lt.year, lt.month, lt.day, lt.hours, lt.minutes), (2030, 7, 4, 8, 9));
        let typed = format!("{}\r\n\r\n", format_date(2031, 12, 25, fmt, '-'));
        *shell.input_source.borrow_mut() = InputSource::Data(typed.into_bytes().into());
        shell.execute_line("DATE");
        shell.execute_line("TIME");
        let text = buffered(&shell);
        let sep = loader.shared.locale().time.date_sep as char;
        assert!(text.contains(&format!("The current date is: Thu {}", format_date(2030, 7, 4, fmt, sep))), "{text}");
        assert!(text.contains("Enter the new date: ("), "{text}");
        let tsep = loader.shared.locale().time.time_sep as char;
        assert!(text.contains(&format!("The current time is:  8{tsep}09{tsep}")), "{text}");
        let lt = super::super::clock::unix_to_local(loader.shared.clock.now_ms() / 1000).unwrap();
        assert_eq!((lt.year, lt.month, lt.day, lt.hours), (2031, 12, 25, 8), "the date typed, the time kept");
        shell.execute_line(&format!("DATE {}", format_date(2031, 2, 30, fmt, '-')));
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED, "no 30th of February");
    }

    /// VERIFY sets the flag DosQueryVerify reads; CHCP the process code
    /// page; DPATH the data search path; VOL shows drive C's label.
    #[test]
    fn verify_chcp_dpath_and_vol() {
        use std::sync::atomic::Ordering;
        let (loader, _d, mut shell) = shell_with(&[]);
        shell.execute_line("VERIFY ON");
        assert!(loader.shared.verify.load(Ordering::Relaxed));
        // DosQueryVerify reads the same flag; DosSetVerify takes 0 and 1 only.
        const FLAG: u32 = 0x0002_0000;
        assert_eq!(loader.dos_query_verify(FLAG), 0);
        assert_eq!(loader.guest_read::<u32>(FLAG), Some(1));
        assert_eq!(loader.dos_set_verify(2), super::super::constants::ERROR_INVALID_VERIFY_SWITCH);
        assert_eq!(loader.dos_query_verify(0), super::super::constants::ERROR_INVALID_PARAMETER);
        shell.execute_line("VERIFY");
        shell.execute_line("VERIFY MAYBE");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED);
        shell.execute_line("CHCP 850");
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 850);
        shell.execute_line("CHCP");
        shell.execute_line("CHCP 12345");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED);
        assert_eq!(loader.shared.active_codepage.load(Ordering::Relaxed), 850, "unchanged");
        shell.execute_line("DPATH");
        shell.execute_line("DPATH C:\\DATA");
        shell.execute_line("DPATH");
        shell.execute_line("VOL");
        shell.execute_line("VOL Q:");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED, "no drive Q");
        let text = buffered(&shell);
        assert!(text.contains("VERIFY is on."), "{text}");
        assert!(text.contains("Active code page: 850"), "{text}");
        assert!(text.contains("No DPath.") && text.contains("DPATH=C:\\DATA"), "{text}");
        assert!(text.contains("drive C") && text.contains("The Volume Serial Number is "), "{text}");
    }

    /// ATTRIB shows and changes the attributes, through subdirectories
    /// with /S.
    #[test]
    fn attrib_shows_and_changes_attributes() {
        let (loader, _d, mut shell) = shell_with(&[("A.TXT", "a"), ("SUB/B.TXT", "b")]);
        shell.execute_line("ATTRIB +R +H A.TXT");
        let st = loader.shared.drive_mgr.lock_or_recover().query_path_info("C:\\A.TXT", 1).unwrap();
        assert_eq!(st.attributes.0 & 0x03, 0x03, "read-only and hidden");
        shell.execute_line("ATTRIB -H A.TXT");
        shell.execute_line("ATTRIB *.TXT /S");
        let text = buffered(&shell);
        assert!(text.contains("R  C:\\A.TXT") && !text.contains("H R  C:\\A.TXT"), "{text}");
        assert!(text.contains("C:\\SUB\\B.TXT"), "/S reaches the subdirectory: {text}");
        shell.execute_line("ATTRIB +Q A.TXT");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED);
    }

    /// TREE lists the directories (and with /F the files); XCOPY /S copies
    /// a tree, leaving out empty directories unless /E, with its return
    /// codes.
    #[test]
    fn tree_and_xcopy_walk_directories() {
        let (_loader, drive, mut shell) = shell_with(&[("SRC/A.TXT", "a"), ("SRC/SUB/B.TXT", "b"), ("SRC/EMPTY/", "")]);
        shell.execute_line("TREE C:\\SRC /F");
        let text = buffered(&shell);
        assert!(text.contains("Path: C:\\SRC\\SUB") && text.contains("Files:            B.TXT"), "{text}");
        shell.execute_line("XCOPY C:\\SRC C:\\DST /S");
        assert_eq!(shell.last_rc.get(), 0);
        assert_eq!(std::fs::read_to_string(drive.path().join("DST/SUB/B.TXT")).unwrap(), "b");
        assert!(!drive.path().join("DST/EMPTY").exists(), "no empty directory without /E");
        shell.execute_line("XCOPY C:\\SRC C:\\DST2 /S /E");
        assert!(drive.path().join("DST2/EMPTY").is_dir(), "/E keeps it");
        // Into itself: the target is not copied into itself over and over.
        shell.execute_line("CD C:\\SRC");
        shell.execute_line("XCOPY C:\\SRC COPY /S");
        assert_eq!(std::fs::read_to_string(drive.path().join("SRC/COPY/SUB/B.TXT")).unwrap(), "b");
        assert!(!drive.path().join("SRC/COPY/COPY").exists());
        shell.execute_line("CD C:\\");
        shell.execute_line("XCOPY C:\\SRC\\*.NONE C:\\DST3");
        assert_eq!(shell.last_rc.get(), 1, "no files found");
        shell.execute_line("XCOPY C:\\SRC C:\\DST4 /E");
        assert_eq!(shell.last_rc.get(), 4, "/E without /S");
    }

    /// XCOPY's attributes and prompt (round eight C2): a system file only
    /// with /T, a hidden one only with /H; a read-only copy only with /R;
    /// a read-only target overwritten only with /O; /P copies what is
    /// answered Y, skips N, asks again after another key, and an input that
    /// runs out ends XCOPY with return code 3.
    #[test]
    fn xcopy_takes_attributes_overlays_and_asks() {
        use crate::loader::vfs::FileAttribute;
        let (_loader, drive, mut shell) = shell_with(&[("SRC/A.TXT", "a"), ("SRC/S.SYS", "s"), ("SRC/H.TXT", "h"),
                                                       ("SRC/R.TXT", "r")]);
        let set = |shell: &CmdShell, path: &str, attrs: u32| {
            let dm = shell.shared.drive_mgr.lock_or_recover();
            let mut st = dm.query_path_info(path, 1).unwrap();
            st.attributes.0 |= attrs;
            dm.set_path_info(path, 1, &st).unwrap();
        };
        let attrs = |shell: &CmdShell, path: &str| shell.shared.drive_mgr.lock_or_recover().query_path_info(path, 1).unwrap().attributes.0;
        set(&shell, "C:\\SRC\\S.SYS", FileAttribute::SYSTEM.0);
        set(&shell, "C:\\SRC\\H.TXT", FileAttribute::HIDDEN.0);
        set(&shell, "C:\\SRC\\R.TXT", FileAttribute::READONLY.0);
        shell.execute_line("XCOPY C:\\SRC C:\\D1");
        assert_eq!(shell.last_rc.get(), 0);
        assert!(drive.path().join("D1/A.TXT").exists() && drive.path().join("D1/R.TXT").exists());
        assert!(!drive.path().join("D1/S.SYS").exists() && !drive.path().join("D1/H.TXT").exists());
        assert_eq!(attrs(&shell, "C:\\D1\\R.TXT") & FileAttribute::READONLY.0, 0, "not read-only without /R");
        shell.execute_line("XCOPY C:\\SRC C:\\D2 /T /H /R");
        assert!(drive.path().join("D2/S.SYS").exists() && drive.path().join("D2/H.TXT").exists());
        assert_ne!(attrs(&shell, "C:\\D2\\R.TXT") & FileAttribute::READONLY.0, 0, "/R keeps it read-only");
        // D2's R.TXT is read-only: overwritten with /O only.
        shell.execute_line("XCOPY C:\\SRC\\R.TXT C:\\D2");
        assert_eq!(shell.last_rc.get(), 2, "a read-only target without /O");
        shell.execute_line("XCOPY C:\\SRC\\R.TXT C:\\D2 /O");
        assert_eq!(shell.last_rc.get(), 0, "/O overwrites it");
        // /P: N for A.TXT, x then Y for R.TXT.
        *shell.input_source.borrow_mut() = InputSource::Data(b"NxY".iter().copied().collect());
        shell.execute_line("XCOPY C:\\SRC C:\\D3 /P");
        assert_eq!(shell.last_rc.get(), 0);
        assert!(!drive.path().join("D3/A.TXT").exists() && drive.path().join("D3/R.TXT").exists());
        assert!(buffered(&shell).contains("C:\\SRC\\A.TXT (Y/N)?N"));
        *shell.input_source.borrow_mut() = InputSource::Data(b"Y".iter().copied().collect());
        shell.execute_line("XCOPY C:\\SRC C:\\D4 /P");
        assert_eq!(shell.last_rc.get(), 3, "the answers ran out");
        assert!(drive.path().join("D4/A.TXT").exists() && !drive.path().join("D4/R.TXT").exists());
    }

    /// PATH shows, sets and clears the search path.
    #[test]
    fn path_shows_sets_and_clears() {
        let (loader, _drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), parse_env(&["PATH=C:\\"]));
        shell.capture();
        shell.execute_line("PATH");
        shell.execute_line("PATH C:\\BIN;C:\\TOOLS");
        shell.execute_line("PATH");
        shell.execute_line("PATH ;");
        shell.execute_line("PATH");
        assert_eq!(buffered(&shell), "PATH=C:\\\r\nPATH=C:\\BIN;C:\\TOOLS\r\nNo Path.\r\n");
    }

    /// DETACH refuses what it cannot run: nothing, a missing program, a
    /// script.
    #[test]
    fn detach_refuses_what_it_cannot_run() {
        let (loader, drive) = loader_with_drive_c();
        std::fs::write(drive.path().join("S.CMD"), b"echo x\r\n").unwrap();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        for line in ["DETACH", "DETACH NOSUCH", "DETACH S.CMD"] {
            shell.execute_line(line);
            assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED, "{line}");
        }
        let text = buffered(&shell);
        assert!(text.contains("syntax") && text.contains("not recognized") && text.contains("not scripts"), "{text}");
    }

    /// A group runs its commands as one: its redirection holds for all of
    /// them, `&&` / `||` look at its last command, and IF can run one.
    #[test]
    fn groups_run_as_one_command() {
        let (loader, drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        shell.execute_line("(echo one & echo two) > G.TXT");
        assert_eq!(std::fs::read_to_string(drive.path().join("G.TXT")).unwrap(), "one\r\ntwo\r\n");
        shell.execute_line("(echo x & cd NOSUCH) && echo wrong || echo group-failed");
        shell.execute_line("if a==a (echo then-1 & echo then-2)");
        shell.execute_line("echo 100%% (kept) & (echo ((nested)))");
        let text = buffered(&shell);
        assert!(!text.contains("wrong") && text.contains("group-failed"), "{text}");
        assert!(text.contains("then-1\r\nthen-2\r\n"), "{text}");
        assert!(text.contains("100% (kept)\r\n((nested))\r\n"), "expanded once: {text}");
        assert_eq!(group_inside("(a) & (b)"), None, "two groups, not one");
        assert_eq!(group_inside(" (a (b)) "), Some("a (b)"));
        assert_eq!(group_inside("(\")\")"), Some("\")\""));
        let deep = format!("{}echo deep{}", "(".repeat(MAX_GROUP_DEPTH + 1), ")".repeat(MAX_GROUP_DEPTH + 1));
        shell.execute_line(&deep);
        assert!(buffered(&shell).contains("Too many groups"));
    }

    /// A line nesting IF 10,000 times (or FOR) ends with an error at
    /// `MAX_COMMAND_DEPTH` instead of using gigabytes and aborting (review
    /// finding 8c); nesting within it still runs.
    #[test]
    fn deeply_nested_if_and_for_end_with_an_error() {
        let (loader, _drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        let started = std::time::Instant::now();
        shell.execute_line(&format!("{}echo too-deep", "if a==a ".repeat(10_000)));
        let text = buffered(&shell);
        assert!(text.contains("Too many IF and FOR") && !text.contains("too-deep"), "{text}");
        assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED);
        shell.capture();
        // FORs count with IFs: each FOR a variable of its own.
        let fors: String = ('a'..='z').map(|v| format!("for %{v} in (x) do ")).collect();
        shell.execute_line(&format!("{fors}{}echo too-deep", "if a==a ".repeat(MAX_COMMAND_DEPTH)));
        let text = buffered(&shell);
        assert!(text.contains("Too many IF and FOR") && !text.contains("too-deep"), "{text}");
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
        shell.capture();
        shell.execute_line(&format!("{}echo deep-enough", "if a==a ".repeat(MAX_COMMAND_DEPTH)));
        assert!(buffered(&shell).contains("deep-enough"));
    }

    /// START refuses DOS sessions, unknown switches and a missing program
    /// with /N; its title and the switches it accepts are skipped.
    #[test]
    fn start_refuses_what_it_cannot_start() {
        let (loader, _drive) = loader_with_drive_c();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        for line in ["START /DOS x", "START /Q", "START \"My title\" /F /MAX /N NOSUCH"] {
            shell.execute_line(line);
            assert_eq!(shell.last_rc.get(), RC_BUILTIN_FAILED, "{line}");
        }
        let text = buffered(&shell);
        assert!(text.contains("DOS sessions") && text.contains("Invalid switch: /Q") && text.contains("'NOSUCH'"), "{text}");
    }

    /// `/C` ends the shell with the command's return code, or EXIT's.
    #[test]
    fn slash_c_returns_the_commands_return_code() {
        let (loader, _drive) = loader_with_drive_c();
        let run = |line: &str| {
            let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
            shell.capture();
            shell.run(&["CMD.EXE".into(), format!("/C {line}")])
        };
        assert_eq!(run("cd NOSUCH"), RC_BUILTIN_FAILED);
        assert_eq!(run("echo fine"), 0);
        assert_eq!(run("exit 9"), 9);
        assert_eq!(run("cd NOSUCH & exit 4"), 4);
    }

    /// A bare name is looked for in the current directory, then along
    /// PATH, `.EXE` before `.CMD`; a name with a directory only there.
    #[test]
    fn programs_are_found_in_the_current_directory_then_along_path() {
        let (loader, drive) = loader_with_drive_c();
        std::fs::create_dir_all(drive.path().join("BIN")).unwrap();
        std::fs::create_dir_all(drive.path().join("WORK")).unwrap();
        std::fs::write(drive.path().join("BIN/TOOL.EXE"), b"x").unwrap();
        std::fs::write(drive.path().join("BIN/TOOL.CMD"), b"x").unwrap();
        std::fs::write(drive.path().join("BIN/ONLY.CMD"), b"x").unwrap();
        std::fs::write(drive.path().join("WORK/TOOL.EXE"), b"x").unwrap();
        let shell = CmdShell::new(Arc::clone(&loader.shared), parse_env(&["PATH=C:\\NONE;C:\\BIN"]));
        let found = |name: &str| shell.find_program(name)
            .map(|(p, script)| match p {
                crate::loader::program_file::ProgramFile::Host(p) => (p.strip_prefix(drive.path()).unwrap().display().to_string(), script),
                other => panic!("a host file expected: {other:?}"),
            });
        assert_eq!(found("tool"), Some(("BIN/TOOL.EXE".into(), false)), "along PATH, .EXE first");
        assert_eq!(found("only"), Some(("BIN/ONLY.CMD".into(), true)));
        assert_eq!(found("tool.cmd"), Some(("BIN/TOOL.CMD".into(), true)));
        assert_eq!(found("WORK\\TOOL"), Some(("WORK/TOOL.EXE".into(), false)), "a directory given");
        assert_eq!(found("NONE\\TOOL"), None, "only there");
        // A package, .WAP, after .EXE and .CMD (ADR-0165 addendum).
        for f in ["BIN/PKG.WAP", "BIN/TOOL.WAP", "BIN/ONLY.WAP"] { std::fs::write(drive.path().join(f), b"x").unwrap(); }
        assert_eq!(found("pkg"), Some(("BIN/PKG.WAP".into(), false)), "a package along PATH");
        assert_eq!(found("tool"), Some(("BIN/TOOL.EXE".into(), false)), "a program before a package");
        assert_eq!(found("only"), Some(("BIN/ONLY.CMD".into(), true)), "a script before a package");
        assert_eq!(found("tool.wap"), Some(("BIN/TOOL.WAP".into(), false)), "named with its extension");
        loader.shared.drive_mgr.lock_or_recover().set_current_dir("C:\\WORK").unwrap();
        assert_eq!(found("tool"), Some(("WORK/TOOL.EXE".into(), false)), "the current directory first");
        assert_eq!(found("bin"), None, "a directory is no program");
    }

    /// A pipe's bytes are lines for the shell's own reading.
    #[test]
    fn pipe_data_reads_as_lines() {
        let loader = Loader::new_mock();
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        *shell.input_source.borrow_mut() = InputSource::Data(b"one\r\ntwo\nlast".to_vec().into());
        for want in ["one", "two", "last"] {
            assert!(matches!(shell.read_line(), ReadResult::Line(l) if l == want), "{want}");
        }
        assert!(matches!(shell.read_line(), ReadResult::Eof));
    }

    /// Code review 2026-12-04: CMD wrote its text as UTF-8 to a codepage
    /// console, read typed bytes as Latin-1 and piped bytes as UTF-8. Now
    /// all three are the process codepage.
    #[test]
    fn typed_piped_and_written_text_is_in_the_process_codepage() {
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(850, Ordering::Relaxed);
        let mut shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        // CP850's 0x82 is `é`.
        push_keys(&loader, &[key_char(b'x'), key_char(0x82), key_enter()]);
        assert!(matches!(shell.read_line(), ReadResult::Line(l) if l == "xé"));
        *shell.input_source.borrow_mut() = InputSource::Data(b"caf\x82\r\n".to_vec().into());
        assert!(matches!(shell.read_line(), ReadResult::Line(l) if l == "café"));
        shell.capture();
        shell.execute_line("echo café");
        match &*shell.output_sink.borrow() {
            OutputSink::Buffer(b) => assert_eq!(b, b"caf\x82\r\n"),
            _ => unreachable!(),
        }
        // A double-byte character comes as two keys; backspace removes it whole.
        loader.shared.active_codepage.store(932, Ordering::Relaxed);
        *shell.input_source.borrow_mut() = InputSource::Kbd;
        push_keys(&loader, &[
            key_char(0x82), key_char(0xA0), key_char(0x82), key_char(0xA2),
            KbdKeyInfo { ch: 0x08, scan: SCAN_BACKSPACE, state: 0, time: 0 }, key_char(b'a'), key_enter(),
        ]);
        assert!(matches!(shell.read_line(), ReadResult::Line(l) if l == "あa"));
    }

    /// The captured output of a command is bounded.
    #[test]
    fn captured_output_is_bounded() {
        let loader = Loader::new_mock();
        let shell = CmdShell::new(Arc::clone(&loader.shared), Vec::new());
        shell.capture();
        let chunk = vec![b'x'; 1024 * 1024];
        for _ in 0..(MAX_CAPTURED_OUTPUT / chunk.len() + 2) { shell.write_out(&chunk); }
        assert_eq!(buffered(&shell).len(), MAX_CAPTURED_OUTPUT);
    }

    #[test]
    fn set_lists_the_shells_environment_not_the_hosts() {
        let loader = crate::loader::Loader::new_mock();
        let shell = CmdShell::new(Arc::clone(&loader.shared), parse_env(&["OS=OS2"]));
        shell.capture();
        shell.cmd_set(&[]);
        shell.cmd_set(&["HOME=C:\\HOME"]);
        shell.cmd_set(&["HO"]);
        let text = match &*shell.output_sink.borrow() {
            OutputSink::Buffer(b) => String::from_utf8_lossy(b).to_string(),
            _ => unreachable!(),
        };
        assert!(text.contains("OS=OS2") && text.contains("HOME=C:\\HOME"), "{text}");
        let host_path = std::env::var("PATH").unwrap_or_default();
        assert!(host_path.is_empty() || !text.contains(&host_path), "the host's PATH is not shown");
    }
}
