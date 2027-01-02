// SPDX-License-Identifier: GPL-3.0-or-later
// The SDK's and an engine's sources tested here are `no_std` crates'.
#[cfg(test)]
extern crate alloc;

mod commands;
pub mod lx;
pub mod loader;
pub mod api;
pub mod gui;
mod sdl_clipboard;
mod sdl_images;
pub mod desktop;
pub mod bus;
pub mod gpu;
pub mod hostbus;
pub mod input;
pub mod keeper;
pub mod sandbox;
pub mod syscall_filter;
pub mod cgroup;
pub mod namespace;
pub mod package_starter;
// The `.WAP` format (ADR-0165), shared with the `wap` utility; what only
// `wap` uses carries its own `allow(dead_code)`.
pub mod wap;
pub mod services;
pub mod settings;
pub mod uls;
pub mod po;
/// For the resource compiler, which the tests of `texts` include.
#[cfg(test)]
#[allow(dead_code)]
mod cpp;
pub mod texts;
pub mod permission_store;
pub mod kept_format;
mod package_run;
pub mod package_trust;
pub mod package_update;
pub mod host_entries;
pub mod login_session;
pub mod text_screen;

use std::env;
use std::sync::Arc;
use log::{info, debug};
use loader::MutexExt;

/// How API calls are logged: `strace`, `json`, `off`.
const TRACE_ENV: &str = "WARPINE_TRACE";

/// Initialise the tracing/logging stack.
///
/// `WARPINE_TRACE` controls the output format:
///
/// | Value          | Format                                                  |
/// |----------------|---------------------------------------------------------|
/// | unset / `0`    | Default pretty format (similar to env_logger)           |
/// | `strace` / `1` | Compact span-events format — strace-like API call log   |
/// | `json`         | JSON lines — one object per event/span for tooling      |
///
/// `RUST_LOG` controls the level filter in all modes (default: `info`).
fn init_logging() {
    use tracing_subscriber::{fmt, EnvFilter, prelude::*};

    // tracing_subscriber::registry().init() automatically initialises the
    // log → tracing bridge (tracing_log::LogTracer) when the tracing-log
    // feature is active, so all existing log:: calls in other modules are
    // forwarded to the tracing subscriber without any extra setup here.

    // The OpenPGP library logs every packet it cannot read: a package could
    // bury Warpine's own warning about its signature in them.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,pgp=off"));

    let trace_mode = std::env::var(TRACE_ENV).unwrap_or_default();
    match trace_mode.as_str() {
        "json" => {
            tracing_subscriber::registry()
                .with(filter)
                .with(fmt::layer()
                    .with_writer(std::io::stderr)
                    .json()
                    .with_span_events(fmt::format::FmtSpan::ENTER | fmt::format::FmtSpan::CLOSE))
                .init();
        }
        v if !v.is_empty() && v != "0" && v != "false" && v != "off" => {
            // strace-like: compact format with span entry/exit events visible
            tracing_subscriber::registry()
                .with(filter)
                .with(fmt::layer()
                    .with_writer(std::io::stderr)
                    .compact()
                    .with_target(false)
                    .with_span_events(fmt::format::FmtSpan::ENTER | fmt::format::FmtSpan::CLOSE))
                .init();
        }
        _ => {
            // Default: no span events, just log messages (mirrors env_logger)
            tracing_subscriber::registry()
                .with(filter)
                .with(fmt::layer().with_writer(std::io::stderr).with_target(true))
                .init();
        }
    }
}

/// Detect executable format by reading the signature at the new header's offset.
fn detect_format(path: &str) -> Result<ExeFormat, String> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path).map_err(|e| format!("{}", e))?
        .take(MAX_HEADER_REACH).read_to_end(&mut head).map_err(|e| format!("{}", e))?;
    format_of(&head)
}

/// How far into a file the new header's signature may lie (`e_lfanew`
/// reaches at most this far in the executables Warpine runs).
const MAX_HEADER_REACH: u64 = 1 << 20;

/// The executable format of a file starting with `head`: the signature at
/// the MZ header's `e_lfanew`.
fn format_of(head: &[u8]) -> Result<ExeFormat, String> {
    // An LX file without an MZ stub (bitwiseworks' LIBCN0.DLL and others).
    if head.starts_with(b"LX") { return Ok(ExeFormat::LX); }
    if head.starts_with(b"WE") { return Ok(ExeFormat::WE); }
    if head.starts_with(b"NE") { return Err(loader::program_file::NO_16_BIT_PROGRAMS.into()); }
    if head.len() < 64 || &head[0..2] != b"MZ" {
        return Err("Not a DOS/OS2 executable (missing MZ header)".into());
    }
    let e_lfanew = u32::from_le_bytes([head[60], head[61], head[62], head[63]]) as usize;
    match head.get(e_lfanew..e_lfanew + 2) {
        Some(b"NE") => Err(loader::program_file::NO_16_BIT_PROGRAMS.into()),
        Some(b"LX") | Some(b"LE") => Ok(ExeFormat::LX),
        // Warpine's 64-bit format (ADR-0179).
        Some(b"WE") => Ok(ExeFormat::WE),
        Some(sig) => Err(format!("Unknown executable format: {:?}", sig)),
        None => Err("the new header lies past the file's end".into()),
    }
}

#[derive(PartialEq, Eq, Debug)]
enum ExeFormat { LX, WE }

/// Whether `path` names a Warpine Application Package (ADR-0165): its
/// extension is `.WAP`, in any case.
pub(crate) fn is_package(path: impl AsRef<std::path::Path>) -> bool {
    path.as_ref().extension().is_some_and(|e| e.eq_ignore_ascii_case("wap"))
}

/// The switch that prints [`license_notices`].
pub(crate) const LICENSES_SWITCH: &str = "--licenses";
/// Write menu entries for drive C's packages, CMD.EXE and the Workplace
/// Shell on the host's desktop (ADR-0196).
pub(crate) const INSTALL_ENTRIES_SWITCH: &str = "--install-desktop-entries";
/// Remove what `--install-desktop-entries` wrote.
pub(crate) const REMOVE_ENTRIES_SWITCH: &str = "--remove-desktop-entries";

/// `--install-desktop-entries` / `--remove-desktop-entries`: the exit code.
fn desktop_entries(install: bool) -> i32 {
    let Some(data) = host_entries::data_home() else {
        eprintln!("warpine: neither XDG_DATA_HOME nor HOME is set");
        return 1;
    };
    let result = if install {
        let warpine = env::current_exe().unwrap_or_else(|_| "warpine".into());
        let drive_c = loader::vfs::DriveManager::default_drive_c_path();
        host_entries::install(&data, &drive_c, &warpine).map(|n| println!("warpine: {n} menu entries written under {}", data.display()))
    } else {
        host_entries::remove(&data).map(|()| println!("warpine: menu entries removed from {}", data.display()))
    };
    match result {
        Ok(()) => { host_entries::refresh_caches(&data); 0 }
        Err(e) => { eprintln!("warpine: {e}"); 1 }
    }
}
/// `warpine --inf-toc <file>`: an INF / HLP file's title and table of
/// contents (ADR-0132), to check the reader against real files.
pub(crate) const INF_TOC_SWITCH: &str = "--inf-toc";

/// Print the title and table of contents of the INF / HLP file at `path`,
/// one entry a line, indented by its level, hidden ones marked; the exit
/// code: 0, or 1 for a file that cannot be read or is not one.
fn print_inf_toc(path: Option<&str>) -> i32 {
    use loader::ipf_file::{parse_header, parse_toc};
    let Some(path) = path else { eprintln!("usage: warpine {INF_TOC_SWITCH} <file.inf|file.hlp>"); return 1 };
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) => { eprintln!("{path}: {e}"); return 1 }
    };
    let parsed = parse_header(&data).and_then(|h| parse_toc(&data, &h).map(|t| (h, t)));
    let (header, toc) = match parsed {
        Ok(p) => p,
        Err(e) => { eprintln!("{path}: not a readable INF / HLP file ({e:?})"); return 1 }
    };
    use std::io::Write;
    let kind = if header.help_library { "HLP" } else { "INF" };
    let mut out = std::io::stdout().lock();
    // A reader that stops early (`| head`) ends the listing, quietly.
    let _ = writeln!(out, "{kind} {}.{}: {}", header.version.0, header.version.1, String::from_utf8_lossy(&header.title))
        .and_then(|()| toc.iter().try_for_each(|e| {
            let indent = "  ".repeat(e.level.saturating_sub(1) as usize);
            let hidden = if e.hidden { " (hidden)" } else { "" };
            writeln!(out, "{indent}{}{hidden}", String::from_utf8_lossy(&e.title))
        }));
    0
}

/// `warpine --inf-panel <file> <title or number>`: the text (formatted
/// lines, ADR-0146: margins as indentation) of the
/// panels whose title contains the text (case-insensitive), or of TOC
/// entry `number`, in the file's codepage (its NLS table's, else 850)
/// converted to UTF-8.
pub(crate) const INF_PANEL_SWITCH: &str = "--inf-panel";

fn print_inf_panel(path: Option<&str>, which: Option<&str>) -> i32 {
    use loader::ipf_file::{panel_lines, parse_dictionary, parse_header, parse_toc};
    let (Some(path), Some(which)) = (path, which) else {
        eprintln!("usage: warpine {INF_PANEL_SWITCH} <file.inf|file.hlp> <title text or TOC number>");
        return 1;
    };
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) => { eprintln!("{path}: {e}"); return 1 }
    };
    let parsed = parse_header(&data).and_then(|h| {
        let toc = parse_toc(&data, &h)?;
        let dict = parse_dictionary(&data, &h)?;
        Ok((h, toc, dict))
    });
    let (header, toc, dict) = match parsed {
        Ok(p) => p,
        Err(e) => { eprintln!("{path}: not a readable INF / HLP file ({e:?})"); return 1 }
    };
    // The text's codepage: the file's NLS table's (850 without one).
    let cp = loader::ipf_file::text_codepage(&data);
    let decode = |b: &[u8]| loader::codepage::cp_decode(b, cp);
    let wanted = which.to_lowercase();
    let picked: Vec<usize> = match which.parse::<usize>() {
        Ok(n) if n < toc.len() => vec![n],
        _ => (0..toc.len()).filter(|&i| decode(&toc[i].title).to_lowercase().contains(&wanted)).collect(),
    };
    if picked.is_empty() { eprintln!("{path}: no panel matches {which:?}"); return 1; }
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for i in picked {
        let text = match panel_lines(&data, &header, &dict, &toc[i]) {
            Ok(lines) => lines.iter().map(|l| {
                let mut t: Vec<u8> = vec![b' '; l.indent as usize];
                for s in &l.spans { t.extend_from_slice(&s.text); }
                decode(&t) + "\n"
            }).collect(),
            Err(e) => format!("(unreadable: {e:?})\n"),
        };
        if writeln!(out, "== {i}: {}\n{text}", decode(&toc[i].title)).is_err() { break; }
    }
    0
}


/// Warpine's licence and the licences of the fonts and the assets pack
/// built into the binary (ADR-0076, ADR-0141). The SIL Open Font License asks that every copy of the fonts
/// carry their copyright notice and the licence, readable by the user; a
/// `warpine` binary passed on alone carries them here.
fn license_notices() -> String {
    const SEPARATOR: &str = "\n----------------------------------------------------------------------\n\n";
    [
        concat!(
            "Warpine ", env!("CARGO_PKG_VERSION"), "\n\n",
            "Warpine is free software: you can redistribute it and/or modify it under\n",
            "the terms of the GNU General Public License as published by the Free\n",
            "Software Foundation, either version 3 of the License, or (at your option)\n",
            "any later version. It comes with NO WARRANTY. The licence text is in the\n",
            "LICENSE file of its source, or at <https://www.gnu.org/licenses/>.\n\n",
            "Built into this program: the IBM Plex fonts, GNU Unifont, glyphs of\n",
            "Terminus Font and of unscii, under the notices below, and Warpine's\n",
            "assets pack.\n",
        ),
        concat!(
            "Warpine's assets pack (icons, pointers, sounds)\n\n",
            "(c) the Warpine contributors. Licensed under the Creative Commons\n",
            "Attribution-ShareAlike 4.0 International licence:\n",
            "<https://creativecommons.org/licenses/by-sa/4.0/>. The sources and the\n",
            "licence text are in the assets directory of Warpine's source.\n",
        ),
        concat!("IBM Plex\n\n", include_str!("../vendor/ibm-plex/LICENSE.txt")),
        include_str!("../vendor/unifont/LICENSE.txt"),
        concat!("GNU Unifont: SIL Open Font License 1.1\n\n", include_str!("../vendor/unifont/OFL-1.1.txt")),
        concat!("The 8 x 14 ROM font: the glyphs of Terminus Font 4.49.1\n\n", include_str!("../vendor/terminus/OFL.TXT")),
        concat!(
            "The 8 x 8 ROM font: the glyphs of unscii-8 by viznut\n\n",
            "unscii's README: \"You can consider it Public Domain (or CC-0) except for\n",
            "the files derived from or containing parts of Roman Czyborra's Unifont\n",
            "project\"; unscii-8 is none of those.\n",
        ),
    ]
    .join(SEPARATOR)
}

/// A panic on any thread ends the whole process (code review 2026-12-06):
/// a panicking vCPU thread never ended its OS/2 thread, so the process
/// waited for it forever, its windows up. The message is printed first,
/// as without the hook.
fn end_on_panic() {
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // One the check of a package's signature answers by refusing it.
        if wap::pgp::guarding() { return; }
        print(info);
        eprintln!("warpine: an internal error ended the program");
        std::process::abort();
    }));
}

/// How Warpine is called, in short.
fn usage(warpine: &str) -> String {
    format!("Usage: {warpine} [options] [--] <os2_executable> [arguments...]\n\
             \x20      {warpine} --help            List the options\n\
             \x20      {warpine} {} [...]  Show or change what is kept in the settings file\n\
             \x20      {warpine} {} [<os2_executable> [arguments...]]  A Warpine login session\n\
             \x20      {warpine} {} [...]  See whose signed packages ran; its companions are in the reference manual\n\
             \x20      {warpine} {} <package>  Put a newer version in the place of an installed package\n\
             \x20      {warpine} --compat          Print API compatibility report\n\
             \x20      {warpine} {LICENSES_SWITCH}        Print the licences of Warpine, its built-in fonts and assets\n\
             \x20      {warpine} {} <path>  Confine as a program would, then try to read <path>\n\
             \x20      {warpine} {} guest|desktop-server|bus-server|input-service|process-keeper|gpu  Filter system calls as that role would, then report\n\
             \x20      {warpine} {} <engine>  Try an input method engine with the steps on standard input\n",
            settings::SETTINGS_SWITCH, login_session::LOGIN_SESSION_SWITCH, package_trust::LIST_KEYS_SWITCH, package_update::UPDATE_SWITCH, sandbox::CHECK_SWITCH, syscall_filter::CHECK_SWITCH,
            input::try_engine::TRY_SWITCH)
}

fn main() {
    // The very first: descriptors the package starter passed, placed while
    // no other descriptor or thread exists (ADR-0200 addendum 2026-12-17).
    package_starter::place_passed_fds();
    // Before anything else (no thread yet): the options before the
    // program and the settings file's values as variables (ADR-0225), and the GPU drivers' shader caches off
    // (ADR-0111 addendum), by running again with what is missing.
    settings::start::take_settings();
    // A package's process: its link to its anchor, before it starts any.
    package_starter::take_link();
    init_logging();
    end_on_panic();
    // The pipe a Warpine parent gave for this process's exit code (ADR-0090).
    loader::exit_report::adopt_from_env();
    // The host settings (ADR-0204), read before any confinement leaves
    // their file out.
    settings::current();
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprint!("{}", usage(&args[0]));
        std::process::exit(1);
    }

    // One of Warpine's own commands, or a process of its own.
    if let Some(code) = commands::run(&args) { std::process::exit(code); }

    refuse_past_the_nesting_limit(&args);
    refuse_a_newer_profile();

    // A TCP port only when the user asks for it (ADR-0102 addendum
    // 2026-12-13): a package's process could reach it.
    let tcp = env::var(loader::gdb_stub::GDB_TCP_ENV).is_ok_and(|v| v == "1");
    let (gdb_port, program) = program_and_debugger(&args[1..], tcp).unwrap_or_else(|why| {
        eprintln!("{why}");
        std::process::exit(1);
    });
    let [file_path, program_args @ ..] = &program[..] else {
        eprint!("{}", usage(&args[0]));
        std::process::exit(1);
    };

    // A session's first process puts the session into a cgroup of its own
    // (ADR-0116), before it starts anything the session will hold.
    cgroup::enter_session_scope();

    if is_command_shell(file_path) {
        run_command_shell(program_args);
    } else if is_package(file_path) {
        package_run::run_package(file_path, gdb_port, program_args);
    } else {
        run_executable(file_path, gdb_port, program_args);
    }
}

/// A process started past the nesting limit runs no guest code
/// (`loader::inherit`, process nesting guard).
fn refuse_past_the_nesting_limit(args: &[String]) {
    if loader::inherit::depth_allowed(loader::inherit::own_depth()) { return; }
    eprintln!("warpine: process nesting limit ({}) exceeded; not starting {}",
              loader::inherit::MAX_PROCESS_DEPTH,
              args[1..].iter().find(|a| *a != settings::start::END_OF_OPTIONS).map_or("it", String::as_str));
    std::process::exit(loader::inherit::EXIT_NESTING_LIMIT);
}

/// A drive C whose profiles a newer Warpine wrote runs no program: this one
/// could read none of its settings and desktop objects, and keep none
/// (ADR-0252). Looked at by the first process, as `settings::read` is.
fn refuse_a_newer_profile() {
    if loader::inherit::StartupInfo::from_parent() || namespace::inside() { return; }
    let Some((file, version)) = loader::profile::newer_on(&loader::vfs::DriveManager::default_drive_c_path()) else { return };
    eprintln!("warpine: {file}: {}; not started", kept_format::needs_newer(version, loader::profile::FORMAT));
    std::process::exit(1);
}

/// The debugger's address from `--gdb unix:PATH` / `--gdb PORT` (a port only
/// where `tcp` allows one), the one option left here (`settings/start.rs`
/// takes the others), and the program with its arguments. `args` are
/// Warpine's without its name; the error is what to tell the user.
///
/// Warpine's own options come before the program; everything from the
/// program's path on is the guest's (a guest argument "--gdb 4444", passed on
/// by DosExecPgm or CMD.EXE, must not open a debugger port; code review
/// 2026-12-03).
fn program_and_debugger(args: &[String], tcp: bool) -> Result<(Option<loader::gdb_stub::GdbAddress>, Vec<&str>), String> {
    let mut gdb = None;
    let mut rest = args;
    while let [word, after @ ..] = rest {
        if word == settings::start::END_OF_OPTIONS {
            rest = after;
            break;
        }
        let (address, after) = match word.strip_prefix("--gdb=") {
            Some(inline) => (inline, after),
            None if word == "--gdb" => {
                let [address, after @ ..] = after else { return Err("--gdb requires unix:PATH or a port number".into()) };
                (address.as_str(), after)
            }
            None => break,
        };
        let address = loader::gdb_stub::GdbAddress::parse(address)
            .ok_or_else(|| format!("Invalid GDB port or socket (a port, or unix:PATH): {address}"))?;
        address.allowed(tcp).map_err(|why| format!("warpine: {why}"))?;
        gdb = Some(address);
        rest = after;
    }
    Ok((gdb, rest.iter().map(String::as_str).collect()))
}

/// Whether `file_path` names Warpine's built-in shell, CMD.EXE or
/// OS2SHELL.EXE, wherever it says it lies.
fn is_command_shell(file_path: &str) -> bool {
    let base = std::path::Path::new(file_path).file_name().and_then(|n| n.to_str()).unwrap_or(file_path);
    ["CMD.EXE", "OS2SHELL.EXE"].iter().any(|shell| base.eq_ignore_ascii_case(shell))
}

/// Run the built-in shell in a window or on its standard streams, as any
/// text program (`text_screen.rs`, ADR-0221).
fn run_command_shell(args: &[&str]) {
    if text_screen::on_streams() {
        let mut loader = loader::Loader::new();
        join_thread_session(&loader);
        start_session_services(&loader, None);
        confine(&loader, None);
        loader.shell_listens(true);
        loader.run_builtin_cmd_main(args);
    } else {
        let host_args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let loader = Arc::new(loader::Loader::new());
        join_thread_session(&loader);
        start_session_services(&loader, None);
        confine(&loader, None);
        loader.shell_listens(false);
        let shared = loader.get_shared();
        *shared.exe_name.lock_or_recover() = "CMD.EXE".to_string();
        let responder: Arc<dyn desktop::client::Responder> = loader.clone();
        run_vio_session(shared, "Warpine — CMD.EXE", responder, move || {
            if let Err(e) = std::thread::Builder::new().name("cmd".into()).stack_size(SHELL_STACK).spawn(move || loader.run_builtin_cmd_sdl(host_args)) {
                eprintln!("Cannot start the command processor: {e}");
                std::process::exit(1);
            }
        });
    }
}

/// The stack of the built-in CMD.EXE's thread: its groups, commands inside
/// commands and scripts nest on it, each to a bound of its own.
const SHELL_STACK: usize = 64 * 1024 * 1024;

/// Run the LX or WE program `file_path`.
fn run_executable(file_path: &str, gdb_port: Option<loader::gdb_stub::GdbAddress>, args: &[&str]) {
    let format = detect_format(file_path).unwrap_or_else(|e| {
        eprintln!("Cannot run '{file_path}': {e}");
        std::process::exit(1);
    });
    // Its permissions file, if one lies beside it (ADR-0211 decision 6):
    // `execute-protection = false` is `WARPINE_NX=off` for this program.
    let permissions = program_permissions(file_path);
    // Execute protection (ADR-0131). `WARPINE_NX=off` turns it off for
    // 32-bit programs only: a WE program always has it (long mode
    // has no segments to fall back on).
    let nx = nx_for(&format)
        && (format == ExeFormat::WE || permissions.as_ref().is_none_or(|p| p.execute_protection));
    loader::paging::set_nx_enforced(nx);
    // Warpine's 64-bit programs are WE (ADR-0179, ADR-0180); the debugger
    // speaks x86-64 to them (ADR-0180 addendum).
    run_lx(file_path, gdb_port, args, format == ExeFormat::WE, permissions.as_ref());
}

/// Most entries of a program's folder looked at for its permissions file.
const MAX_FOLDER_SCANNED: usize = 65536;

/// The permissions file beside program `file_path` (`PROG.PERMISSIONS`,
/// or `prog.permissions`; ADR-0211 decision 6), read and checked. A
/// program without one runs as any program outside packages; one whose
/// file does not parse is not started, as running it unconfined would
/// undo what the file was written for.
fn program_permissions(file_path: &str) -> Option<wap::manifest::ProgramPermissions> {
    use std::io::Read;
    use wap::manifest::{MAX_MANIFEST, parse_program_permissions};
    let path = permissions_file(std::path::Path::new(file_path))?;
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) => {
            eprintln!("warpine: {}: {e}; the program is not started", path.display());
            std::process::exit(1);
        }
    };
    let mut text = String::new();
    let parsed = file.take(MAX_MANIFEST as u64 + 1).read_to_string(&mut text).map_err(|e| e.to_string())
        .and_then(|_| parse_program_permissions(&text).map_err(|e| e.to_string()));
    match parsed {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("warpine: {}: {e}; the program is not started", path.display());
            std::process::exit(1);
        }
    }
}

/// The permissions file beside `program`, if there is one.
pub(crate) fn permissions_file(program: &std::path::Path) -> Option<std::path::PathBuf> {
    use wap::manifest::PROGRAM_PERMISSIONS_EXTENSION;
    // Any spelling of the name (`Prog.Permissions`): a file passed over
    // would leave the program unconfined (code review of group A).
    let stem = program.file_stem()?;
    let folder = program.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    std::fs::read_dir(folder).ok()?.flatten().take(MAX_FOLDER_SCANNED).map(|e| e.path())
        .find(|p| p.file_stem().is_some_and(|s| s.eq_ignore_ascii_case(stem))
                  && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(PROGRAM_PERMISSIONS_EXTENSION)))
}

/// Confine this process as program `file_path`'s: as any program
/// ([`confine`]), or, with a permissions file, to that file's grants in
/// place of the drives, as a package's process is to its manifest's
/// (ADR-0211 decision 6): Warpine's own folders kept from it, no bus, no
/// Workplace Shell pipe, other programs' windows out of reach
/// (`guest_read_only`), its sound and network as granted. It keeps the
/// user's profile and has no data folder; it runs in no namespaces, so
/// `loopback` narrows to no network.
fn confine_program(loader: &loader::Loader, file_path: &str, args: &[&str], permissions: Option<&wap::manifest::ProgramPermissions>) {
    let program = std::path::Path::new(file_path);
    start_session_services(loader, Some((program, args)));
    let Some(file) = permissions else { return confine(loader, Some(sandbox::Program::Exe(program))) };
    let fail = |message: String| -> ! {
        eprintln!("warpine: {file_path}: {message}");
        loader.shared.leave_thread_session();
        std::process::exit(1);
    };
    hold_package_starter(loader);
    let mut granted = {
        let dm = loader.shared.drive_mgr.lock_or_recover();
        let granted = loader::vfs_package::granted_host_paths(&dm, &file.permissions, None);
        match dm.resolve_to_host_path(loader::vfs_package::WARPINE_FOLDER) {
            Some(warpine) => loader::vfs_package::keep_writes_from(granted, &warpine, None),
            None => granted,
        }
    };
    let state = [loader::vfs_package::package_keys_dir(), permission_store::dir_beside(&loader::crash_dump::crash_dir())];
    if state.iter().flatten().any(|dir| loader::vfs_package::grants_reach_keys(&granted, dir)) {
        fail("its write grants reach Warpine's state directory (the packages' signing keys and grants)".into());
    }
    // Nor the program's own folder: it could rewrite its permissions file
    // for its next start (code review of group A).
    let folder = program.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let own = permissions_file(program).unwrap_or_else(|| program.to_path_buf());
    if loader::vfs_package::grants_reach_file(&granted, folder, &own) {
        fail("its write grants reach its own folder, where its permissions file lies, or that file".into());
    }
    granted.extend(session_dirs(loader));
    if !file.permissions.devices.iter().any(|d| d == "sound") {
        loader::inherit::keep_from_sound();
        loader.shared.audio.refuse();
    }
    if !file.permissions.devices.iter().any(|d| d == wap::manifest::GPU) { loader::inherit::keep_from_gpu(); }
    loader.vulkan_before_the_sandbox();
    loader::inherit::protect_from_guest(&mut loader.shared.drive_mgr.lock_or_recover(), &loader::vfs_package::kept_from_program())
        .unwrap_or_else(|e| fail(e));
    loader.shared.npipes.lock_or_recover().close_warpine_pipes();
    sandbox::confine_process(&granted, Some(sandbox::Program::Confined(program)), syscall_filter::Role::Guest);
    use wap::manifest::Network;
    let network = match file.permissions.network {
        Network::None | Network::Loopback => syscall_filter::Network::None,
        Network::Client => syscall_filter::Network::Client,
        Network::Server => syscall_filter::Network::Server,
    };
    sandbox::filter_network(network);
    if network == syscall_filter::Network::Client { loader::inherit::keep_to_client_network(); }
}

/// Whether a program of `format` runs with execute protection (ADR-0131):
/// a WE program always (a fix of 2026-12-10: it ran without, so every
/// present page was executable), a 32-bit one unless `WARPINE_NX=off`.
fn nx_for(format: &ExeFormat) -> bool {
    match format {
        ExeFormat::WE => true,
        ExeFormat::LX => loader::paging::nx_setting(std::env::var(loader::paging::NX_ENV).ok().as_deref()),
    }
}

/// Confine this process with Landlock (ADR-0111) to its drives, the
/// session, the system's files and `program`'s directory, before any guest
/// code runs.
fn confine(loader: &loader::Loader, program: Option<sandbox::Program>) {
    hold_package_starter(loader);
    let mut granted: Vec<sandbox::Drive> = {
        let dm = loader.shared.drive_mgr.lock_or_recover();
        (0..26).filter_map(|d| dm.drive_config(d).map(|c| (c.host_path.clone(), c.read_only))).collect()
    };
    granted.extend(session_dirs(loader));
    // The capture directory (round eight C10) is made before Landlock,
    // which leaves out a path that does not exist yet.
    let capture = audio_capture_dir(program);
    if let Some(dir) = &capture && let Err(e) = std::fs::create_dir_all(dir) {
        log::warn!("[audio] cannot make the capture directory {}: {e}", dir.display());
    }
    load_audio_source(loader, program);
    sandbox::confine_process(&granted, program, syscall_filter::Role::Guest);
    if let Some(dir) = capture {
        let shared = loader.get_shared();
        // Marked before the thread starts, so the main loop's SDL backend,
        // made meanwhile, never attaches too (code review of round eight
        // group C: the two then took voices from one queue at random).
        shared.audio.capture();
        let _ = std::thread::Builder::new().name("audio-capture".into()).spawn(move || {
            gui::audio_capture::run(&shared.audio, &mut gui::audio_capture::WavFiles::new(&dir))
        });
    }
}

/// Read the WAV file `WARPINE_AUDIO_SOURCE` names, which recordings take
/// in place of a device (round nine C3, `gui/audio_record.rs`), before
/// Landlock leaves it out; never for a package's process, which records
/// from its granted device only.
fn load_audio_source(loader: &loader::Loader, program: Option<sandbox::Program>) {
    use std::io::Read;
    if matches!(program, Some(sandbox::Program::Package(_))) || loader::inherit::guest_read_only() { return; }
    let Some(path) = std::env::var_os(gui::audio_record::SOURCE_ENV) else { return };
    let mut bytes = Vec::new();
    let read = std::fs::File::open(&path)
        .and_then(|f| f.take(gui::audio_record::MAX_SOURCE_FILE + 1).read_to_end(&mut bytes));
    let parsed = match read {
        Err(e) => Err(e.to_string()),
        Ok(_) if bytes.len() as u64 > gui::audio_record::MAX_SOURCE_FILE => Err("too large".to_string()),
        Ok(_) => loader::wav::parse_wav(&bytes),
    };
    match parsed {
        Ok((spec, data)) => loader.get_shared().audio.set_source(gui::audio_record::SourceWav { spec, data }),
        Err(e) => log::warn!("[audio] the recording source {} is not used: {e}", std::path::Path::new(&path).display()),
    }
}

/// The directory `WARPINE_AUDIO_CAPTURE` names, where this process's
/// voices are captured in place of a device (`gui/audio_capture.rs`): an
/// absolute path, never for a package's process (`sandbox::policy` grants
/// it to the others alone).
fn audio_capture_dir(program: Option<sandbox::Program>) -> Option<std::path::PathBuf> {
    if matches!(program, Some(sandbox::Program::Package(_))) { return None; }
    std::env::var_os(gui::audio_capture::CAPTURE_ENV).map(std::path::PathBuf::from)
        .filter(|d| d.is_absolute() && d.parent().is_some())
}

/// The package starter (ADR-0200): a program the host started (no
/// parent's, no package's) holds the session's helper, starting it first
/// when none runs, before it confines itself.
fn hold_package_starter(loader: &loader::Loader) {
    if loader::inherit::StartupInfo::from_parent() || loader::inherit::guest_read_only() || namespace::started_confined()
        // An input method engine starts no program.
        || input::engine::running()
        || !namespace::wanted() || sandbox::disabled_by(std::env::var_os(sandbox::SANDBOX_ENV).as_deref()) {
        return;
    }
    let Some(dir) = loader.shared.npipes.lock_or_recover().services_dir() else { return };
    package_starter::hold(&dir);
}

/// The session's services (ADR-0186): a program started from outside
/// Warpine (no parent's, no package's) starts the service manager, before
/// it confines itself, when the session has services to start with it
/// and none were started yet, or when the manager died with services to
/// look after (ADR-0223) (`WARPINE_SERVICES=off`: never). A `program` with
/// a session service's own command line is that service: the manager does
/// not start it a second time (the Workplace Shell's desktop, which a login
/// session starts itself: one of two would find the other serving and end,
/// and the login with it).
fn start_session_services(loader: &loader::Loader, program: Option<(&std::path::Path, &[&str])>) {
    use services::manager;
    if loader::inherit::StartupInfo::from_parent() || loader::inherit::guest_read_only() { return; }
    if std::env::var_os(manager::SERVICES_ENV).is_some_and(|v| v == "off") { return; }
    // The services directory's path only: nothing is made unless the
    // manager starts (it makes the directory itself).
    let Some(session) = loader.shared.npipes.lock_or_recover().dir.path().cloned() else { return };
    let dir = loader::npipe::services_dir(&session);
    let left = services::record::left_behind(&dir);
    if !left && manager::session_started(&dir) { return; }
    let (services, path) = {
        let mut dm = loader.shared.drive_mgr.lock_or_recover();
        (manager::load_services(&mut dm, &mut |m| log::warn!("[services] {m}")),
         program.and_then(|(p, _)| dm.host_to_os2_path(p)))
    };
    let runs = path.zip(program).and_then(|(path, (_, args))| manager::service_run_as(&services, &path, args));
    if left || manager::has_session_services(&services) { manager::spawn_manager(&dir, runs); }
}

/// The session's directory and its services directory (ADR-0163, ADR-0167
/// amendment) when they lie outside the runtime directory, which the
/// policy grants (`WARPINE_PIPE_DIR` elsewhere): made now, as Landlock
/// leaves out a path that does not exist yet, and granted by name, so a
/// process outside packages reaches its pipes, the bus and the desktop
/// server there. Under the runtime directory nothing is made early.
fn session_dirs(loader: &loader::Loader) -> Vec<sandbox::Drive> {
    let mut pipes = loader.shared.npipes.lock_or_recover();
    let Some(session) = pipes.dir.path().cloned() else { return Vec::new() };
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    if session.starts_with(sandbox::runtime_dir(&env)) {
        return Vec::new();
    }
    [pipes.session_dir(), pipes.services_dir()].into_iter().flatten().map(|d| (d, false)).collect()
}

/// Enter the session's `THREADS=` accounting with thread 1, or end with
/// `ERROR_NO_PROC_SLOTS` before any guest code runs when it has no slot left
/// (`loader::session_threads`).
fn join_thread_session(loader: &loader::Loader) {
    // What Warpine itself says is in the program's languages (ADR-0237).
    texts::speak(loader.shared.locale().program_languages());
    if !loader.join_thread_session() {
        eprintln!("warpine: the session's THREADS= limit is reached; not starting the program");
        std::process::exit(loader::session_threads::EXIT_NO_THREAD_SLOT);
    }
}

/// The guest's arguments from the host command line (`warpine prog.exe
/// a b` → `a b`), unless a parent Warpine process passed its own
/// (`DosExecPgm`, `loader::inherit`).
fn set_host_args(loader: &loader::Loader, args: &[&str]) {
    if !loader::inherit::StartupInfo::from_parent() {
        loader.get_shared().startup.lock_or_recover().args = args.join(" ").into_bytes();
    }
}

/// Connect a PM program to the session's desktop server (ADR-0052),
/// starting the server if none runs. Its window handles get the slot the
/// server gives, and input the server sends is acknowledged as it is read.
/// The server lives in the session's services directory, beside the named
/// pipes' (ADR-0163, ADR-0167 amendment):
/// by default one for the user's login, so every Warpine program shares
/// one desktop. `None` keeps the desktop in this process:
/// `WARPINE_DESKTOP=local`, no session directory, or no server could be
/// reached.
/// A package's link to the desktop server, made before its sandbox closed
/// (`run_package`, ADR-0167 amendment): `desktop_link` takes it.
static EARLY_DESKTOP: std::sync::Mutex<Option<Arc<desktop::client::DesktopLink>>> = std::sync::Mutex::new(None);

fn desktop_link(shared: &Arc<loader::SharedState>) -> Option<Arc<desktop::client::DesktopLink>> {
    if !desktop::client::server_wanted() {
        return None;
    }
    // In the session's services directory, out of packages' reach (ADR-0167
    // amendment).
    let early = EARLY_DESKTOP.lock_or_recover().take();
    let opened = match early {
        Some(link) => Ok(link),
        // A server it starts takes the user profile's saved colours, but
        // not from a package's process (its profile is its own).
        None => {
            // The pipes' lock let go first: the colours take the profiles'
            // and the drive manager's.
            let services = shared.npipes.lock_or_recover().services_dir()?;
            desktop::client::DesktopLink::open_with_colors(&services, || {
                if loader::inherit::guest_read_only() { return None; }
                let profiles = shared.profiles.lock_or_recover();
                let dm = shared.drive_mgr.lock_or_recover();
                let table = profiles.query_value(&dm, loader::constants::HINI_USERPROFILE,
                                                 loader::pm_syscolor::SAVED_COLORS_APP, loader::pm_syscolor::SAVED_COLORS_KEY).ok()?;
                let colors = loader::pm_syscolor::saved_colors(&table);
                log::debug!("the desktop server starts with the saved system colours: {}", colors.is_some());
                colors
            })
        }
    };
    match opened {
        Ok(link) => {
            // The session's scales from the first moment, before the program
            // draws: the system font and the chrome follow the text scale
            // (ADR-0159 step 3).
            gui::scale::set_active(link.scale);
            let mut wm = shared.window_mgr.lock_or_recover();
            wm.set_handle_slot(link.slot);
            // The session's switch list (ADR-0056).
            wm.session_link = Some(link.clone());
            let l = link.clone();
            wm.input_ack = Some(Arc::new(move |token, active| {
                l.send(&desktop::proto::ClientMsg::Ack { token, active }, None);
            }));
            // A package's processes send, post and broadcast to no other
            // program's windows (ADR-0165 addendum): the Workplace Shell
            // and other unconfined programs would act for them.
            if loader::inherit::guest_read_only() { link.confine(); }
            // Calls on other programs' windows go through it (phase B).
            let _ = shared.desktop_link.set(link.clone());
            Some(link)
        }
        Err(e) => {
            eprintln!("warpine: no desktop server ({e}); the desktop stays in this process");
            None
        }
    }
}

/// Whether a package's program needs its link to the desktop server opened
/// before its sandbox closes (ADR-0167 amendment): a PM program, and a VIO
/// text program that opens a window: one not on its streams
/// (`text_screen.rs`; round nine C4: before, only PM programs had it, and a
/// VIO window fell back to a desktop of its own).
fn needs_early_desktop(pm: bool, on_streams: bool) -> bool {
    pm || !on_streams
}

/// No display can be opened for a text program's window: say so and end. It
/// does not go on without a screen by itself, as a program waiting for keys
/// nobody can give is worse (ADR-0221 decision 5).
fn no_display(why: &str) -> ! {
    eprintln!("warpine: no display for the program's window: {why}\n\
               warpine: to run a text program on its standard input and output, set {}=1", text_screen::HEADLESS_ENV);
    std::process::exit(1);
}

/// Run a VIO program in a window on the PM desktop, whatever screen its
/// starter or its module flags ask for (ADR-0221): `start` launches its guest
/// thread once the display exists. Never returns.
fn run_vio_session(shared: Arc<loader::SharedState>, title: &str,
                   responder: Arc<dyn desktop::client::Responder>, start: impl FnOnce()) -> ! {
    use std::sync::atomic::Ordering;
    shared.console_mgr.lock_or_recover().close_streams();
    shared.use_sdl_text.store(true, Ordering::Relaxed);

    // CMD's `START "title"` names the window (round eight C1).
    let title = gui::vio_window::session_title(std::env::var(gui::vio_window::SESSION_TITLE_ENV).ok().as_deref(), title);
    if let Some(other) = std::env::var_os(text_screen::VIO_ENV).filter(|v| !v.eq_ignore_ascii_case(text_screen::VIO_WINDOW)) {
        eprintln!("warpine: {}={} is not {}; ignored", text_screen::VIO_ENV, other.to_string_lossy(), text_screen::VIO_WINDOW);
    }
    gui::desktop_events::take_fingers_from_sdl();
    let sdl = sdl3::init().expect("Failed to initialise SDL");
    let (gui_sender, gui_rx) = gui::create_gui_channel();
    shared.window_mgr.lock_or_recover().gui_tx = Some(gui_sender);
    // On the session's desktop with its other programs, as a PM program is
    // (round eight C1), else on a desktop of its own. The renderer (and its
    // audio output) exists before the guest runs.
    let link = shared.desktop_link.get().cloned().or_else(|| desktop_link(&shared));
    let mut renderer = match link {
        Some(link) => {
            // Other programs' calls on the window (the Window List, the Task
            // Bar) are answered.
            link.set_responder(responder);
            gui::SdlRenderer::new_remote(&sdl, &shared.audio, link)
        }
        None => {
            if let Err(e) = sdl.video() { no_display(&e.to_string()); }
            gui::SdlRenderer::new(&sdl, &shared.audio)
        }
    };
    use loader::pm_startapp::{StartOptions, START_KEEP_WINDOW};
    let stays = StartOptions::inherited().is_some_and(|s| s.options & START_KEEP_WINDOW != 0);
    renderer.attach_vio_window(&shared, &title);
    renderer.hear_the_session(&shared);
    start();
    gui::run_pm_loop(&mut renderer, shared.clone(), &gui_rx);
    if stays {
        shared.window_mgr.lock_or_recover().vio_program_ended(shared.active_codepage.load(Ordering::Relaxed));
        loader::pm_switch::report_host_change(&shared);
        gui::renderer::keep_window(&mut renderer, &shared, &gui_rx);
    }

    shared.exit_requested.store(true, Ordering::Relaxed);
    shared.kbd_cond.notify_all();
    shared.mou_cond.notify_all();
    shared.end_pipes();
    // SAF_STARTCHILDAPP applications end with it (round seven P6).
    loader::pm_startapp::end_child_apps(&shared);
    shared.leave_thread_session();
    let code = shared.exit_code.load(Ordering::Relaxed);
    loader::exit_report::report(shared.end());
    std::process::exit(code);
}

/// Run a 32-bit LX program, or with `we` a WE one (ADR-0180).
fn run_lx(file_path: &str, gdb_port: Option<loader::gdb_stub::GdbAddress>, args: &[&str], we: bool,
          permissions: Option<&wap::manifest::ProgramPermissions>) {
    // Phase 1: Try to open and parse LX executable
    let parsed = if we {
        std::fs::File::open(file_path).and_then(lx::LxFile::parse_we)
    } else {
        lx::LxFile::open(file_path)
    };
    let lx_file = match parsed {
        Ok(lx) => lx,
        Err(e) => {
            eprintln!("Failed to parse LX executable '{}': {}", file_path, e);
            std::process::exit(1);
        }
    };

    info!("Successfully parsed LX file: {}", file_path);
    debug!("  CPU Type:    {:?}", lx_file.header.cpu_type);
    debug!("  OS Type:     {:?}", lx_file.header.os_type);
    debug!("  Module Flags: 0x{:08X}", lx_file.header.module_flags);
    debug!("  Entry EIP:   0x{:08X} (Object {})", lx_file.header.eip, lx_file.header.eip_object);
    debug!("  Entry ESP:   0x{:08X} (Object {})", lx_file.header.esp, lx_file.header.esp_object);
    debug!("  Page Size:   {}", lx_file.header.page_size);

    debug!("\nObject Table ({} objects):", lx_file.object_table.len());
    debug!("  # | Base Addr  | Virt Size  | Flags      | Pages");
    debug!(" ---|------------|------------|------------|-------");
    for (i, obj) in lx_file.object_table.iter().enumerate() {
        debug!(
            "  {:>1} | 0x{:08X} | 0x{:08X} | 0x{:08X} | {}",
            i + 1,
            obj.base_address,
            obj.size,
            obj.flags,
            obj.page_count
        );
    }

    debug!("\nObject Page Map ({} pages):", lx_file.page_map.len());
    debug!("  # | Offset   | Size | Flags");
    debug!(" ---|----------|------|-------");
    for (i, page) in lx_file.page_map.iter().enumerate() {
        debug!(
            "  {:>1} | 0x{:08X} | {:>4} | 0x{:04X}",
            i + 1,
            page.data_offset,
            page.data_size,
            page.flags
        );
    }

    debug!("\nImported Modules:");
    for (i, name) in lx_file.imported_modules.iter().enumerate() {
        debug!("  {:>2} | {}", i + 1, name);
    }

    debug!("\nFixup Record Table ({} pages):", lx_file.fixup_records_by_page.len());
    for (p, records) in lx_file.fixup_records_by_page.iter().enumerate() {
        if records.is_empty() { continue; }
        debug!("  Page {}:", p + 1);
        for (i, record) in records.iter().enumerate() {
            let target_desc = match &record.target {
                lx::header::FixupTarget::Internal { object_num, target_offset } => {
                    format!("Internal: Obj {} + 0x{:08X}", object_num, target_offset)
                },
                lx::header::FixupTarget::ExternalOrdinal { module_ordinal, proc_ordinal } => {
                    let mod_name = lx_file.imported_modules.get((*module_ordinal as usize).wrapping_sub(1))
                        .map(|s| s.as_str()).unwrap_or("?");
                    format!("Import: {}.#{}", mod_name, proc_ordinal)
                },
                lx::header::FixupTarget::ExternalName { module_ordinal, proc_name_offset } => {
                    let mod_name = lx_file.imported_modules.get((*module_ordinal as usize).wrapping_sub(1))
                        .map(|s| s.as_str()).unwrap_or("?");
                    let proc_name = lx_file.get_proc_name(*proc_name_offset).unwrap_or_else(|| "?".to_string());
                    format!("Import: {}.{}", mod_name, proc_name)
                },
                lx::header::FixupTarget::InternalEntry { entry_ordinal } => {
                    format!("Internal Entry: #{}", entry_ordinal)
                }
            };

            debug!(
                "    {:>2} | Offsets: {:?} | Type: 0x{:02X} | Target: {}",
                i + 1,
                record.source_offsets,
                record.source_type,
                target_desc
            );
        }
    }

    info!("Initializing KVM loader...");

    let loader = loader::Loader::new();
    join_thread_session(&loader);
    // The debugger's socket before the process confines itself: a Unix
    // socket's file is made where Landlock would not allow it.
    let gdb = gdb_port.as_ref().and_then(bind_gdb);
    confine_program(&loader, file_path, args, permissions);
    // Set first: the DLLs the program imports are looked for beside it.
    *loader.shared.exe_name.lock_or_recover() = file_path.to_string();
    run_lx_program(loader, lx_file, loader::lx_loader::ModuleFile::Host(file_path.to_string()), gdb, args);
}

/// The debugger's socket for `--gdb`; `None`, with a warning, when it
/// cannot be bound (the program then runs without a debugger).
fn bind_gdb(addr: &loader::gdb_stub::GdbAddress) -> Option<loader::gdb_stub::GdbListener> {
    loader::gdb_stub::bind_gdb(addr)
        .map_err(|e| eprintln!("warpine: --gdb {addr:?}: cannot listen ({e}); running without a debugger"))
        .ok()
}

/// The largest package `warpine NAME.WAP` reads (the packages' own limit,
/// ADR-0165).
const MAX_PACKAGE: u64 = wap::zip::MAX_TOTAL_SIZE;

/// Whether this process may signal process `pid` (signal 0, which only
/// checks the permission; `--sandbox-check signal:<pid>`).
fn may_signal(pid: &str) -> bool {
    // SAFETY: plain values; signal 0 sends nothing.
    pid.parse::<i32>().ok().filter(|&p| p > 0).is_some_and(|p| unsafe { libc::kill(p, 0) } == 0)
}

/// Where the user's grants to packages are kept: beside the state
/// directory, out of every confined process's reach.
pub(crate) fn package_grants_dir() -> Option<std::path::PathBuf> {
    permission_store::dir_beside(&loader::crash_dump::crash_dir())
}

/// `warpine --allow-grants ID|FILE.WAP` (ADR-0211 decision 5): the user
/// allows a package's dangerous grants, as its first start asks.
pub(crate) const ALLOW_GRANTS_SWITCH: &str = "--allow-grants";
/// `warpine --forget-grants ID|FILE.WAP` (round ten K1): the user takes
/// back the dangerous grants allowed to a package.
pub(crate) const FORGET_GRANTS_SWITCH: &str = "--forget-grants";

/// The package `arg` names: a package file, or the ID of a package in
/// `C:\WARPINE\APPS`; its manifest and signatures.
fn package_named(arg: &str) -> Option<(wap::manifest::Manifest, wap::sig::Checked)> {
    if std::path::Path::new(arg).is_file() { read_package(std::path::Path::new(arg)) } else { installed_package(arg).map(|(_, m, s)| (m, s)) }
}

/// The ID and signatures of the package `arg` names, for
/// `--trust-package`.
fn package_signed_as(arg: &str) -> Option<(String, wap::sig::Checked)> {
    package_named(arg).map(|(m, signed)| (m.id, signed))
}

/// The manifest and signatures of the package in host file `path`.
fn read_package(path: &std::path::Path) -> Option<(wap::manifest::Manifest, wap::sig::Checked)> {
    loader::vfs_package::inspect(read_package_file(path).ok()?).ok()
}

/// The package file `path`, no larger than a package may be.
pub(crate) fn read_package_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(MAX_PACKAGE + 1).read_to_end(&mut data)).map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_PACKAGE { return Err("the package is too large".into()); }
    Ok(data)
}

/// The package in `C:\WARPINE\APPS` whose ID is `id`: its host file,
/// manifest and signatures.
pub(crate) fn installed_package(id: &str) -> Option<(std::path::PathBuf, wap::manifest::Manifest, wap::sig::Checked)> {
    let (file, _) = installed_packages().into_iter().find(|(_, m)| m.id == id)?;
    read_package(&file).map(|(m, s)| (file, m, s))
}

/// The program package `data`, with manifest `m`, starts can be read and is
/// one Warpine runs.
pub(crate) fn program_of_package(m: &wap::manifest::Manifest, data: Vec<u8>) -> Result<(), String> {
    let path = wap::manifest::package_path(&m.program);
    let image = loader::vfs_package::PackageBackend::new(data).ok().and_then(|p| p.file(&path, loader::lx_loader::MAX_DRIVE_MODULE as u64))
        .ok_or_else(|| format!("the program {} cannot be read from the package", m.program))?;
    format_of(&image).map(drop).map_err(|e| format!("{}: {e}", m.program))
}

/// The same, for a newer one to be weighed against (ADR-0232): one whose
/// signature does not hold is there too.
pub(crate) fn installed_version(id: &str) -> Option<package_update::Installed> {
    let (file, m) = installed_packages().into_iter().find(|(_, m)| m.id == id)?;
    let signed = read_package(&file).map(|(_, signed)| signed);
    Some(package_update::Installed { file, version: m.version, signed })
}

/// The packages in `C:\WARPINE\APPS`, the newest version of each ID, by
/// file name. Their signatures are not looked at yet.
fn installed_packages() -> Vec<(std::path::PathBuf, wap::manifest::Manifest)> {
    let apps = loader::vfs::DriveManager::default_drive_c_path().join("WARPINE/APPS");
    let mut files: Vec<_> = std::fs::read_dir(apps).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_package(p)).take(MAX_APPS_SCANNED).collect();
    files.sort();
    package_update::newest_of_each(files.into_iter().filter_map(|p| {
        let manifest = loader::vfs_package::manifest_of(read_package_file(&p).ok()?).ok()?;
        Some((p, manifest))
    }))
}

/// Those of `ids` that are installed input method engines (ADR-0215), each
/// once: the package's file, and what the user is told of it.
pub(crate) fn installed_engines(ids: &[&str]) -> Vec<(std::path::PathBuf, input::proto::Named)> {
    let mut left = ids.to_vec();
    let mut found = Vec::new();
    for (file, m) in installed_packages() {
        let Some(at) = left.iter().position(|id| *id == m.id) else { continue };
        left.swap_remove(at);
        if m.engine.is_some() && read_package(&file).is_some() { found.push((file, input::proto::Named { id: m.id, name: m.name }.fit())); }
        if left.is_empty() { break; }
    }
    found
}

/// `warpine --forget-grants ARG`: the exit code. `ARG` is a package file,
/// or a package's ID, installed or not (its answers are kept by ID).
fn forget_grants(arg: &str) -> i32 {
    let id = match package_named(arg) {
        Some((manifest, _)) => manifest.id,
        // A path, there or not, is no ID (code review of round ten: a
        // mistyped file name was taken for one, and reported success).
        None if std::path::Path::new(arg).exists() || arg.contains(['/', '\\'])
            || std::path::Path::new(arg).extension().is_some_and(|x| x.eq_ignore_ascii_case("wap")) => {
            eprintln!("warpine: {arg}: not a package file");
            return 1;
        }
        None => arg.to_string(),
    };
    let Some(dir) = permission_store::dir_beside(&loader::crash_dump::crash_dir()) else {
        eprintln!("warpine: no state directory (set XDG_STATE_HOME or HOME)");
        return 1;
    };
    match permission_store::update(&dir, &id, |s| s.forget_allowed()) {
        Ok(gone) if gone.is_empty() => { println!("package {id}: no dangerous grant was allowed"); 0 }
        Ok(gone) => {
            for g in &gone { println!("package {id}: asked again before it may {}", wap::manifest::dangerous_in_words(g)); }
            0
        }
        Err(e) => { eprintln!("warpine: {e}"); 1 }
    }
}

/// `warpine --allow-grants ARG`: the exit code. `ARG` is a package file,
/// or the ID of a package in `C:\WARPINE\APPS`.
fn allow_grants(arg: &str) -> i32 {
    let Some((manifest, signed)) = package_named(arg) else {
        eprintln!("warpine: {arg}: not a package file, nor the ID of a package in C:\\WARPINE\\APPS");
        return 1;
    };
    let dangerous = wap::manifest::dangerous(&manifest.permissions);
    if dangerous.is_empty() {
        println!("package {}: it asks for no dangerous grant", manifest.id);
        return 0;
    }
    let signer = loader::package_keys::store_name(&signed);
    let Some(dir) = package_grants_dir() else {
        eprintln!("warpine: no state directory (set XDG_STATE_HOME or HOME)");
        return 1;
    };
    match permission_store::update(&dir, &manifest.id, |s| {
        loader::package_keys::move_grants(s, &signed);
        // Another signer's answers are not this package's.
        if s.signer != signer { *s = permission_store::Store { signer: signer.clone(), ..Default::default() }; }
        s.allow(&dangerous);
    }) {
        Ok(()) => {
            for d in &dangerous { println!("package {}: it may {}", manifest.id, wap::manifest::dangerous_in_words(d)); }
            0
        }
        Err(e) => { eprintln!("warpine: {e}"); 1 }
    }
}

/// The most packages of `C:\WARPINE\APPS` read to find one by its ID.
const MAX_APPS_SCANNED: usize = 512;

/// Run a loaded 32-bit program, `module` being its file: as a PM program
/// on the desktop, a VIO program in its window, or headless.
fn run_lx_program(mut loader: loader::Loader, mut lx_file: lx::LxFile, module: loader::lx_loader::ModuleFile,
                  gdb: Option<loader::gdb_stub::GdbListener>, args: &[&str]) {
    set_host_args(&loader, args);

    // Attach GDB stub if --gdb was requested.
    // Must be done before get_shared() so Arc::get_mut() succeeds inside
    // set_gdb_state().
    if let Some(listener) = gdb {
        let gdb_state = Arc::new(loader::gdb_stub::GdbState::new());
        loader.set_gdb_state(gdb_state);
        loader::gdb_stub::launch_gdb_stub(loader.get_shared(), listener);
    }

    let shared = loader.get_shared();
    // A WE program runs in long mode (ADR-0180), a console program for now.
    let we = lx_file.we.is_some();
    shared.we_program.store(we, std::sync::atomic::Ordering::Relaxed);
    // Its high-memory pool (ADR-0187): `DosAllocMem(OBJ_ANY)` above 4 GB.
    // `WARPINE_HIGH_MEMORY` narrows it for a run (ADR-0203 addendum).
    let high = loader::paging::high_memory_setting(std::env::var(loader::paging::HIGH_MEMORY_ENV).ok().as_deref());
    // The reservation area's size: the host's setting (ADR-0210).
    let area = settings::high_memory_area(std::env::var(settings::HIGH_MEMORY_AREA_ENV).ok().as_deref(), loader::constants::WE_EXT_AREA_DEFAULT);
    shared.ext_area.store(area, std::sync::atomic::Ordering::Release);
    if we {
        // How much memory may lie behind it: beside the process's other
        // guest memory, within what the session and the machine have
        // (ADR-0210 addendum 2026-12-22).
        let other = u64::from(loader::constants::GUEST_MEM_SIZE) + u64::from(loader::constants::WE_POOL_SIZE);
        let room = cgroup::memory_bound().map(|max| max.saturating_sub(other));
        let frames = settings::high_memory_frames(std::env::var(settings::HIGH_MEMORY_FRAMES_ENV).ok().as_deref(),
                                                  loader::constants::WE_EXT_FRAMES_DEFAULT, room);
        shared.ext_frames.store(frames, std::sync::atomic::Ordering::Release);
    }
    if we && !loader.enable_we_high_memory(high) {
        log::warn!("no high memory for this WE program: DosAllocMem(OBJ_ANY) allocates below 4 GB");
    }
    // A WE program that imports PM is a PM program too (ADR-0188).
    let is_pm = loader.is_pm_app(&lx_file);
    let engine = input::engine::running();
    if engine && let Some(why) = input::engine::refusal(we, lx_file.header.module_flags & lx::MODULE_LIBRARY != 0, is_pm) {
        eprintln!("warpine: {module}: {why}");
        shared.leave_thread_session();
        std::process::exit(1);
    }
    shared.pm_app.store(is_pm, std::sync::atomic::Ordering::Relaxed);

    let loaded = if engine {
        // An input method engine is a DLL (ADR-0215 addendum 2026-12-24): it
        // is loaded as one, and what it exports is what this process runs.
        loader.load_library_program(&mut lx_file, &module, input::engine::EXPORT).map_err(|e| format!("Failed to load executable: {e}"))
    } else {
        // A stack object past the program area, placed in the allocator
        // (ADR-0094 addendum).
        loader.place_large_stack(&mut lx_file).map_err(|e| format!("Failed to load executable: {e}")).and_then(|stack| loader.load_placed(&lx_file, &module, stack).map_err(|e| match e.kind() {
            // What it needs and this computer, or Warpine, does not have.
            std::io::ErrorKind::Unsupported => e.to_string(),
            _ => format!("Failed to load executable: {e}"),
        }))
    };
    if let Err(e) = loaded {
        eprintln!("{e}");
        shared.leave_thread_session();
        std::process::exit(1);
    }

    if is_pm {
        // PM app: SDL must be initialised on the main thread.
        gui::desktop_events::take_fingers_from_sdl();
        let sdl = sdl3::init().expect("Failed to initialise SDL");
        let (gui_sender, gui_rx) = gui::create_gui_channel();

        // Store the sender in the window manager
        shared.window_mgr.lock_or_recover().gui_tx = Some(gui_sender);

        // The renderer (and its audio output) exists before the guest runs:
        // on the session's desktop server, else in a window of its own.
        let mut renderer = match desktop_link(&shared) {
            Some(link) => gui::SdlRenderer::new_remote(&sdl, &shared.audio, link),
            None => gui::SdlRenderer::new(&sdl, &shared.audio),
        };

        // Launch VCPU thread; other programs' calls on this one's windows
        // are answered from its window manager (ADR-0052 phase B).
        let loader = Arc::new(loader);
        if let Some(link) = shared.desktop_link.get() {
            link.set_responder(loader.clone());
        }
        renderer.hear_the_session(&shared);
        loader.clone().setup_and_spawn_vcpu(&lx_file);

        // Run the GUI event loop on the main thread (returns when done).
        gui::run_pm_loop(&mut renderer, shared.clone(), &gui_rx);

        // Cleanup: signal shutdown, stop timers, reset terminal, and exit
        shared.exit_requested.store(true, std::sync::atomic::Ordering::Relaxed);
        // The lock is let go before the threads are waited for (api_abuse:
        // a timer due just then waited for it, and the end for the timer).
        let timers = shared.window_mgr.lock_or_recover().stop_all_timers();
        for t in timers { let _ = t.join(); }
        shared.end_pipes();
        // SAF_STARTCHILDAPP applications end with it (round seven P6).
        loader::pm_startapp::end_child_apps(&shared);
        shared.leave_thread_session();
        let code = shared.exit_code.load(std::sync::atomic::Ordering::Relaxed);
        loader::exit_report::report(shared.end());
        std::process::exit(code);
    } else {
        // A text program: in a window, or on its standard streams
        // (`text_screen.rs`, ADR-0221).
        // A WE program too: its DosWrite / DosRead of the console are the
        // window's (ADR-0180 addendum, part 12); the VIO, KBD and MOU calls
        // are not WE calls yet.
        if text_screen::on_streams() {
            // Run directly (never returns).
            loader.setup_and_run_cli(&lx_file);
        } else {
            // In a window on the PM desktop; the VCPU runs on a worker thread.
            let path = module.to_string();
            let exe_title = path.rsplit(['/', '\\']).next().unwrap_or(&path);
            let title = format!("Warpine — {exe_title}");
            let loader = Arc::new(loader);
            let responder: Arc<dyn desktop::client::Responder> = loader.clone();
            run_vio_session(shared, &title, responder, move || {
                loader.clone().setup_and_spawn_vcpu(&lx_file);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{format_of, is_command_shell, license_notices, loader, needs_early_desktop, program_and_debugger, ExeFormat};

    /// Only what stands before the program is Warpine's.
    #[test]
    fn the_debugger_is_asked_for_before_the_program() {
        use loader::gdb_stub::GdbAddress;
        let words = |line: &str| line.split_whitespace().map(String::from).collect::<Vec<_>>();
        let socket = || GdbAddress::parse("unix:/s");
        for (line, gdb, program) in [
            ("", None, ""), ("a.exe b", None, "a.exe b"), ("-- a.exe", None, "a.exe"), ("--", None, ""),
            ("--gdb unix:/s a.exe b", socket(), "a.exe b"), ("--gdb=unix:/s -- a.exe", socket(), "a.exe"),
            ("--gdb unix:/x --gdb unix:/s a.exe", socket(), "a.exe"), ("--gdb unix:/s", socket(), ""),
            // The program's own.
            ("a.exe --gdb 4444", None, "a.exe --gdb 4444"), ("a.exe -- --gdb=x", None, "a.exe -- --gdb=x"),
            ("-- --gdb unix:/s", None, "--gdb unix:/s"),
        ] {
            let args = words(line);
            let (found, rest) = program_and_debugger(&args, false).expect(line);
            assert_eq!((found, rest.join(" ").as_str()), (gdb, program), "{line:?}");
        }
        let refused = |line: &str, tcp| program_and_debugger(&words(line), tcp).err();
        assert_eq!(refused("--gdb", false).unwrap(), "--gdb requires unix:PATH or a port number");
        assert_eq!(refused("--gdb a.exe", false).unwrap(), "Invalid GDB port or socket (a port, or unix:PATH): a.exe");
        assert!(refused("--gdb 4444 a.exe", false).unwrap().starts_with("warpine: --gdb 4444: "));
        assert_eq!(refused("--gdb 4444 a.exe", true), None, "the user allows a port");
    }

    #[test]
    fn the_built_in_shell_is_known_by_its_name() {
        for name in ["CMD.EXE", "cmd.exe", "/x/Cmd.Exe", "OS2SHELL.EXE", "./os2shell.exe"] { assert!(is_command_shell(name), "{name}"); }
        for name in ["CMD", "CMD.EXE.WAP", "/CMD.EXE/A.EXE", "MYCMD.EXE", ""] { assert!(!is_command_shell(name), "{name}"); }
    }

    /// `--licenses` carries Warpine's licence and each built-in font's
    /// copyright notice and licence text in full.
    #[test]
    fn license_notices_carry_every_font_notice_and_licence() {
        let text = license_notices();
        assert!(text.contains("GNU General Public License"));
        assert!(text.contains("either version 3 of the License, or (at your option)"));
        assert!(text.contains("Copyright © 2017 IBM Corp. with Reserved Font Name \"Plex\""));
        assert!(text.contains("Roman Czyborra created the original GNU Unifont"));
        assert!(text.contains("GNU font embedding exception"));
        assert!(text.contains("Attribution-ShareAlike 4.0 International"), "the assets pack's notice");
        // The OFL in full, once for each font, to its last clause.
        assert_eq!(text.matches("SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007").count(), 3);
        assert_eq!(text.matches("OTHER DEALINGS IN THE FONT SOFTWARE.").count(), 3);
        assert!(text.contains("Copyright (C) 2020 Dimitar Toshkov Zhekov"), "Terminus Font's notice");
        assert!(text.contains("unscii-8 by viznut"));
    }

    /// A package's program opens its link to the desktop server early when
    /// it will show a window.
    #[test]
    fn a_package_that_shows_a_window_opens_its_desktop_link_early() {
        assert!(needs_early_desktop(true, true), "a PM program, always");
        assert!(needs_early_desktop(false, false), "a VIO window");
        assert!(!needs_early_desktop(false, true), "on its streams");
    }

    /// An executable's format from its first bytes (a host file's, or a
    /// package's program read through its drive, ADR-0165).
    #[test]
    fn formats_are_told_by_the_new_header() {
        let exe = |sig: &[u8], at: u32| {
            let mut b = vec![0u8; 0x90];
            b[..2].copy_from_slice(b"MZ");
            b[60..64].copy_from_slice(&at.to_le_bytes());
            b[0x80..0x82].copy_from_slice(sig);
            b
        };
        // A 16-bit program is told apart from a file that is no program
        // (ADR-0220).
        let no_16_bit = Err(crate::loader::program_file::NO_16_BIT_PROGRAMS.to_string());
        assert_eq!(format_of(&exe(b"NE", 0x80)), no_16_bit);
        assert_eq!(format_of(b"NE\0\0"), no_16_bit, "without an MZ stub");
        assert!(format_of(&exe(b"LX", 0x80)) == Ok(ExeFormat::LX));
        assert!(format_of(&exe(b"LE", 0x80)) == Ok(ExeFormat::LX));
        assert!(format_of(&exe(b"PE", 0x80)).is_err());
        assert!(format_of(&exe(b"LX", 0xFFFF_FFF0)).is_err(), "past the end, no overflow");
        assert!(format_of(b"MZ").is_err() && format_of(&[0u8; 64]).is_err());
        assert!(format_of(b"LX\0\0") == Ok(ExeFormat::LX), "an LX file without an MZ stub");
        assert_eq!(format_of(&exe(b"WE", 0x80)), Ok(ExeFormat::WE), "Warpine's 64-bit format");
        assert_eq!(format_of(b"WE\0\0"), Ok(ExeFormat::WE));
    }
}

