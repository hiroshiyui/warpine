// SPDX-License-Identifier: GPL-3.0-or-later
// The SDK's and an engine's sources tested here are `no_std` crates'.
#[cfg(test)]
extern crate alloc;

pub mod lx;
pub mod loader;
pub mod api;
pub mod gui;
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
pub mod package_trust;
pub mod package_update;
pub mod host_entries;
pub mod login_session;
pub mod text_screen;

use std::env;
use std::sync::Arc;
use log::{info, debug, warn};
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
    if head.starts_with(b"NE") { return Err(loader::process::NO_16_BIT_PROGRAMS.into()); }
    if head.len() < 64 || &head[0..2] != b"MZ" {
        return Err("Not a DOS/OS2 executable (missing MZ header)".into());
    }
    let e_lfanew = u32::from_le_bytes([head[60], head[61], head[62], head[63]]) as usize;
    match head.get(e_lfanew..e_lfanew + 2) {
        Some(b"NE") => Err(loader::process::NO_16_BIT_PROGRAMS.into()),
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

    if args[1] == "--help" {
        print!("{}\nOptions, before the program's name. Those not marked for one run only may be kept, as `warpine --settings set KEY VALUE`.\n{}",
               usage(&args[0]), settings::table::options_help());
        return;
    }

    // `warpine --settings [...]`: show or change the host settings
    // (ADR-0204), on the host only.
    if args[1] == settings::SETTINGS_SWITCH {
        std::process::exit(settings::run_command(&args[2..], &loader::vfs::DriveManager::default_drive_c_path()));
    }

    // The session's desktop server (ADR-0052), started by the first PM
    // process of a session: `warpine --desktop-server <session dir>`.
    if args[1] == desktop::client::SERVER_SWITCH {
        let Some(dir) = args.get(2) else {
            eprintln!("{} needs the session directory", desktop::client::SERVER_SWITCH);
            std::process::exit(1);
        };
        // The input methods (ADR-0215) are started first: what is confined
        // starts no program.
        let input = input::client::from_env(std::path::Path::new(dir));
        // So is the process keeper (ADR-0231), which looks at processes
        // this one cannot.
        let keeper = keeper::client::Keeper::start(std::path::Path::new(dir), false);
        // Its own texts (the process manager) and the input methods'
        // candidates are for the user's language; drive C is out of its reach once it is confined.
        let locale = loader::locale::Os2Locale::of_session();
        // The server reaches the session and the display only (ADR-0111):
        // its services directory granted by name, as it may lie outside
        // the runtime directory (`WARPINE_PIPE_DIR`).
        sandbox::confine_process(&[(std::path::PathBuf::from(dir), false)], None, syscall_filter::Role::DesktopServer);
        // It ends on SIGTERM / SIGINT / SIGHUP even while blocked (before
        // any other thread starts, so all inherit the blocked signals).
        if let Err(e) = desktop::shutdown::start(gui::desktop_server::SIGNAL_GRACE) {
            eprintln!("warpine: desktop server cannot watch for signals: {e}");
        }
        std::process::exit(gui::desktop_server::run(std::path::Path::new(dir), input, keeper, locale));
    }

    // The input service (ADR-0215), started by its launcher with their link
    // as its standard input. It reaches nothing but the links it is given.
    if args[1] == input::service::SERVICE_SWITCH {
        let link = input::stdin_link();
        sandbox::confine_to_links(syscall_filter::Role::InputService);
        let Ok(link) = link else {
            eprintln!("{} is started by {}", input::service::SERVICE_SWITCH, input::launcher::LAUNCHER_SWITCH);
            std::process::exit(1);
        };
        std::process::exit(input::service::run(link));
    }

    // The process keeper (ADR-0231), started by the package starter or the
    // desktop server with their link as its standard input.
    if args[1] == keeper::KEEPER_SWITCH {
        let (Some(services), Some(threads), Ok(link)) = (args.get(2), args.get(3), input::stdin_link()) else {
            eprintln!("{} is started by the desktop server", keeper::KEEPER_SWITCH);
            std::process::exit(1);
        };
        sandbox::filter_syscalls(syscall_filter::Role::ProcessKeeper);
        std::process::exit(keeper::run(&link, threads.as_ref(), services.as_ref()));
    }

    // Its launcher: `warpine --input-launcher <services dir> [<engine>]`, the
    // desktop's link its standard input. The package starter starts it, so
    // that no program's sandbox holds it; without one it is in the sandbox
    // of the desktop server. An engine confines itself.
    if args[1] == input::launcher::LAUNCHER_SWITCH {
        let session = args.get(2).and_then(|d| loader::npipe::session_of_services_dir(std::path::Path::new(d)));
        let (Some(session), Ok(link), Ok(exe)) = (session, input::stdin_link(), env::current_exe()) else {
            eprintln!("{} needs a services directory and the desktop's link", input::launcher::LAUNCHER_SWITCH);
            std::process::exit(1);
        };
        let engine_output = args.get(4).is_some_and(|a| a == input::launcher::ENGINE_OUTPUT);
        let engine = match args.get(3).map(|name| input::engine::file_of(name.as_ref())).transpose() {
            Ok(engine) => engine,
            Err(e) => {
                eprintln!("warpine: the input method engine: {e}");
                std::process::exit(1);
            }
        };
        let choice = move || engine.as_deref().map_or_else(input::choice::Choice::load, input::choice::Choice::only);
        let learned = input::learned::dir_beside(&loader::crash_dump::crash_dir());
        std::process::exit(input::launcher::Launcher { exe, session, choice: choice(), reread: Box::new(choice), learned, engine_output }.run(link));
    }

    // `warpine --try-engine ENGINE.DLL`: an input method engine tried from
    // a script on standard input.
    if args[1] == input::try_engine::TRY_SWITCH {
        let (Some(engine), None) = (args.get(2), args.get(3)) else {
            eprintln!("usage: warpine {} ENGINE.DLL < steps", input::try_engine::TRY_SWITCH);
            std::process::exit(2);
        };
        let mut session = loader::npipe::NamedPipes::new(loader::npipe::PipeDir::from_env());
        let Some(services) = session.services_dir() else {
            eprintln!("no session directory");
            std::process::exit(1);
        };
        let code = input::try_engine::run(&services, std::path::Path::new(engine));
        // Removes the session's directory if it is the last here.
        drop(session);
        std::process::exit(code);
    }

    // The session's message bus (ADR-0166), started by its first client:
    // `warpine --bus-server <session dir>`. It reaches the session only:
    // no display, no drives, no network, no children.
    if args[1] == bus::client::SERVER_SWITCH {
        let Some(dir) = args.get(2) else {
            eprintln!("{} needs the session directory", bus::client::SERVER_SWITCH);
            std::process::exit(1);
        };
        // Its end of the launcher's pair, if the starter started one.
        let launcher = bus::launcher::inherited_end();
        sandbox::confine_process(&[(std::path::PathBuf::from(dir), false)], None, syscall_filter::Role::BusServer);
        sandbox::filter_network(syscall_filter::Network::None);
        let Some(address) = args.get(3) else {
            eprintln!("{} needs the bus's address", bus::client::SERVER_SWITCH);
            std::process::exit(1);
        };
        std::process::exit(bus::server::run(std::path::Path::new(dir), address, launcher));
    }

    // A program's graphics process (ADR-0217), started when it makes a
    // Vulkan instance: `warpine --gpu-server`, its link the standard input.
    // It reaches the GPU and nothing of the user's.
    if args[1] == gpu::SERVER_SWITCH {
        sandbox::confine_gpu();
        gpu::server::run();
    }

    // `warpine --gpu-check`: the devices programs find through it.
    if args[1] == gpu::CHECK_SWITCH {
        sandbox::confine_process(&[], None, syscall_filter::Role::Guest);
        std::process::exit(gpu::check());
    }

    // The session's launcher (ADR-0167 step 2), started with the broker:
    // `warpine --bus-launcher <services dir>`. It starts the providers the
    // broker asks for on their private pair, and nothing else. Unconfined:
    // what it starts needs /dev/kvm and the drives, and confines itself.
    if args[1] == bus::launcher::LAUNCHER_SWITCH {
        let (Some(dir), Some(conn)) = (args.get(2), bus::launcher::inherited_end()) else {
            eprintln!("{} needs the services directory and the broker's pair", bus::launcher::LAUNCHER_SWITCH);
            std::process::exit(1);
        };
        let Some(session) = loader::npipe::session_of_services_dir(std::path::Path::new(dir)) else {
            eprintln!("{} needs a services directory", bus::launcher::LAUNCHER_SWITCH);
            std::process::exit(1);
        };
        std::process::exit(bus::launcher::run(&session, conn));
    }

    // `warpine --allow-grants ID|FILE.WAP`: the user allows a package's
    // dangerous grants (ADR-0211 decision 5).
    if args[1] == ALLOW_GRANTS_SWITCH {
        let (Some(arg), None) = (args.get(2), args.get(3)) else {
            eprintln!("usage: warpine {ALLOW_GRANTS_SWITCH} ID|FILE.WAP");
            std::process::exit(2);
        };
        std::process::exit(allow_grants(arg));
    }
    // `warpine --forget-grants ID|FILE.WAP`: the user takes those answers
    // back, so the package's next start asks again (round ten K1).
    if args[1] == FORGET_GRANTS_SWITCH {
        let (Some(arg), None) = (args.get(2), args.get(3)) else {
            eprintln!("usage: warpine {FORGET_GRANTS_SWITCH} ID|FILE.WAP");
            std::process::exit(2);
        };
        std::process::exit(forget_grants(arg));
    }
    // `warpine --trust-package` and the other commands on the packages'
    // keys (ADR-0226).
    if let Some(code) = package_trust::run_command(&args[1..]) { std::process::exit(code); }
    // `warpine --update-package FILE.WAP` (ADR-0232).
    if args[1] == package_update::UPDATE_SWITCH { std::process::exit(package_update::run_command(&args[1..])); }
    // `warpine --clear-engine-data ID`: the user deletes what an input
    // method engine learned (ADR-0227).
    if args[1] == input::learned::CLEAR_SWITCH {
        let (Some(id), None) = (args.get(2), args.get(3)) else {
            eprintln!("usage: warpine {} ID", input::learned::CLEAR_SWITCH);
            std::process::exit(2);
        };
        std::process::exit(input::learned::run_clear(id));
    }

    // `warpine --allow-package-start STARTER TARGET` (or
    // `--forbid-package-start`): the user lets one package start another,
    // signed or not (round eight K3).
    if args[1] == loader::vfs_package::ALLOW_START_SWITCH || args[1] == loader::vfs_package::FORBID_START_SWITCH {
        let allow = args[1] == loader::vfs_package::ALLOW_START_SWITCH;
        let (Some(starter), Some(target), None) = (args.get(2), args.get(3), args.get(4)) else {
            eprintln!("usage: warpine {} STARTER-ID TARGET-ID", args[1]);
            std::process::exit(2);
        };
        let Some(keys) = loader::vfs_package::package_keys_dir() else {
            eprintln!("no state directory (set XDG_STATE_HOME or HOME)");
            std::process::exit(1);
        };
        match loader::vfs_package::set_start_allowed(&keys, starter, target, allow) {
            Ok(()) if allow => println!("package {starter} may start package {target}"),
            Ok(()) => println!("package {starter} may no longer start package {target}, but one signed by a key Warpine knows"),
            Err(e) => { eprintln!("{e}"); std::process::exit(1); }
        }
        std::process::exit(0);
    }

    // The package starter (ADR-0200): `warpine --package-starter <services
    // dir>`, started by a program the host started, before it confines
    // itself. Unconfined: it starts packages that confined programs start,
    // which make their namespaces and confine themselves.
    if args[1] == package_starter::STARTER_SWITCH {
        let Some(dir) = args.get(2).filter(|d| loader::npipe::session_of_services_dir(std::path::Path::new(d)).is_some()) else {
            eprintln!("{} needs a services directory", package_starter::STARTER_SWITCH);
            std::process::exit(1);
        };
        std::process::exit(package_starter::run_helper(std::path::Path::new(dir)));
    }

    // `warpine --services <services dir> [--start NAME | --runs NAME PID]`: the session's
    // service manager (ADR-0186), or a request to the one that runs.
    // Unconfined, as the launcher: what it starts confines itself.
    if args[1] == services::manager::SERVICES_SWITCH {
        let Some(dir) = args.get(2).map(std::path::PathBuf::from) else {
            eprintln!("{} needs the services directory", services::manager::SERVICES_SWITCH);
            std::process::exit(1);
        };
        let Some(session) = loader::npipe::session_of_services_dir(&dir) else {
            eprintln!("{} needs a services directory", services::manager::SERVICES_SWITCH);
            std::process::exit(1);
        };
        if let (Some(flag), Some(name)) = (args.get(3), args.get(4)) && flag == services::manager::STATUS_SWITCH {
            std::process::exit(services::manager::print_status(&dir, name));
        }
        let (start, runs) = match (args.get(3), args.get(4)) {
            (Some(flag), Some(name)) if flag == services::manager::START_SWITCH => (Some(name.as_str()), None),
            (Some(flag), Some(name)) if flag == services::manager::RUNS_SWITCH =>
                (None, args.get(5).and_then(|p| p.parse().ok()).map(|pid| (name.as_str(), pid))),
            (None, _) => (None, None),
            _ => {
                eprintln!("usage: warpine {} DIR [{} NAME | {} NAME | {} NAME PID]", services::manager::SERVICES_SWITCH,
                          services::manager::START_SWITCH, services::manager::STATUS_SWITCH, services::manager::RUNS_SWITCH);
                std::process::exit(1);
            }
        };
        std::process::exit(services::manager::run(&dir, &session, start, runs));
    }

    // One notification on the host's desktop (ADR-0171), confined as the
    // desktop server that will send them: `warpine --host-notification
    // SUMMARY [BODY]`.
    if args[1] == hostbus::NOTIFY_SWITCH {
        let Some(summary) = args.get(2) else {
            eprintln!("{} needs a summary", hostbus::NOTIFY_SWITCH);
            std::process::exit(1);
        };
        sandbox::confine_process(&[], None, syscall_filter::Role::DesktopServer);
        std::process::exit(hostbus::notify_once(summary, args.get(3).map_or("", String::as_str)));
    }

    // Whether the sandbox works here (ADR-0111): confine as a program with
    // no drives would, then try to read the path.
    if args[1] == sandbox::CHECK_SWITCH {
        let Some(path) = args.get(2) else {
            eprintln!("{} needs a path", sandbox::CHECK_SWITCH);
            std::process::exit(1);
        };
        let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
        // `package <session dir>`: as a package's process, its session
        // directory granted (ADR-0167 amendment); then whether a socket
        // (`*.sock`) or a file can be made at the path.
        if args.get(3).map(String::as_str) == Some("package") && let Some(session) = args.get(4) {
            let drives = [(std::path::PathBuf::from(session), false)];
            let outcome = sandbox::confine(&sandbox::policy(&drives, Some(sandbox::Program::Package(std::path::Path::new("/"))), &env));
            // `abstract:<name>`: a connection to that abstract socket (the
            // bus's address, kept from packages by their scope);
            // `signal:<pid>`: signal 0 to that process (kept from packages
            // outside their domain); a socket bound for `*.sock` (as a
            // false broker would); else a file.
            let made = if let Some(pid) = path.strip_prefix("signal:") { may_signal(pid) } else if let Some(name) = path.strip_prefix("abstract:") {
                use std::os::linux::net::SocketAddrExt;
                std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())
                    .and_then(|a| std::os::unix::net::UnixStream::connect_addr(&a)).is_ok()
            } else if path.ends_with(".sock") { std::os::unix::net::UnixListener::bind(path).is_ok() }
            else { std::fs::File::create(path).is_ok() };
            println!("{:?}: {}", outcome, if made { "made" } else { "denied" });
            return;
        }
        // `input-service`: as that service, which is granted nothing;
        // `gpu`: as a graphics process.
        let policy = match args.get(3).map(String::as_str) {
            Some("input-service") => sandbox::links_only(),
            Some("gpu") => sandbox::gpu_policy(),
            _ => sandbox::policy(&[], None, &env),
        };
        let outcome = sandbox::confine(&policy);
        if let Some(pid) = path.strip_prefix("signal:") {
            println!("{:?}: {}", outcome, if may_signal(pid) { "made" } else { "denied" });
            return;
        }
        let readable = std::fs::read_dir(path).is_ok() || std::fs::File::open(path).is_ok();
        println!("{:?}: {}", outcome, if readable { "readable" } else { "denied" });
        return;
    }

    // Whether the system-call filter works here (ADR-0124): install the
    // role's filter, then report the kernel's view and what still runs.
    if args[1] == syscall_filter::CHECK_SWITCH {
        let role = match args.get(2).map(String::as_str) {
            Some("guest") => syscall_filter::Role::Guest,
            Some("desktop-server") => syscall_filter::Role::DesktopServer,
            Some("bus-server") => syscall_filter::Role::BusServer,
            Some("input-service") => syscall_filter::Role::InputService,
            Some("process-keeper") => syscall_filter::Role::ProcessKeeper,
            Some("gpu") => syscall_filter::Role::Gpu,
            _ => {
                eprintln!("{} needs a role: guest, desktop-server, bus-server, input-service, process-keeper or gpu", syscall_filter::CHECK_SWITCH);
                std::process::exit(1);
            }
        };
        println!("{:?}", syscall_filter::apply(role));
        print!("{}", syscall_filter::check_report());
        return;
    }

    if args[1] == LICENSES_SWITCH {
        print!("{}", license_notices());
        return;
    }

    if args[1] == "--compat" {
        print!("{}", loader::api_registry::compat_report());
        return;
    }

    // A Warpine login session (ADR-0206): the display's size, then the
    // session's program full screen; unconfined, as the user's command.
    if args[1] == login_session::LOGIN_SESSION_SWITCH {
        std::process::exit(login_session::run(&args[2..]));
    }

    // Menu entries on the host's desktop (ADR-0196): written before any
    // confinement, as the user's own command, into their data directory.
    if args[1] == INSTALL_ENTRIES_SWITCH || args[1] == REMOVE_ENTRIES_SWITCH {
        std::process::exit(desktop_entries(args[1] == INSTALL_ENTRIES_SWITCH));
    }

    if args[1] == INF_TOC_SWITCH {
        std::process::exit(print_inf_toc(args.get(2).map(String::as_str)));
    }
    if args[1] == INF_PANEL_SWITCH {
        std::process::exit(print_inf_panel(args.get(2).map(String::as_str), args.get(3).map(String::as_str)));
    }

    // A process started past the nesting limit runs no guest code
    // (loader::inherit, process nesting guard).
    let depth = loader::inherit::own_depth();
    if !loader::inherit::depth_allowed(depth) {
        eprintln!("warpine: process nesting limit ({}) exceeded; not starting {}",
                  loader::inherit::MAX_PROCESS_DEPTH,
                  args[1..].iter().find(|a| *a != settings::start::END_OF_OPTIONS).map_or("it", String::as_str));
        std::process::exit(loader::inherit::EXIT_NESTING_LIMIT);
    }

    // Parse the optional --gdb unix:PATH / <port> flag, the one option
    // left here (`settings/start.rs`). Warpine's own options come
    // before the program; everything from the program's path on is the
    // guest's (a guest argument "--gdb 4444", passed on by DosExecPgm or
    // CMD.EXE, must not open a debugger port; code review 2026-12-03).
    let mut gdb_port: Option<loader::gdb_stub::GdbAddress> = None;
    let mut remaining_args: Vec<&str> = Vec::new();
    let mut i = 1;
    while i < args.len() {
        if !remaining_args.is_empty() {
            remaining_args.push(&args[i]);
        } else if args[i] == settings::start::END_OF_OPTIONS {
            remaining_args.extend(args[i + 1..].iter().map(String::as_str));
            break;
        } else if args[i] == "--gdb" || args[i].starts_with("--gdb=") {
            let inline = args[i].strip_prefix("--gdb=");
            if inline.is_none() { i += 1; }
            let Some(text) = inline.or(args.get(i).map(String::as_str)) else {
                eprintln!("--gdb requires unix:PATH or a port number");
                std::process::exit(1);
            };
            let addr = loader::gdb_stub::GdbAddress::parse(text).unwrap_or_else(|| {
                eprintln!("Invalid GDB port or socket (a port, or unix:PATH): {text}");
                std::process::exit(1);
            });
            // A TCP port only when the user asks for it (ADR-0102 addendum
            // 2026-12-13): a package's process could reach it.
            let tcp = env::var(loader::gdb_stub::GDB_TCP_ENV).is_ok_and(|v| v == "1");
            if let Err(why) = addr.allowed(tcp) {
                eprintln!("warpine: {why}");
                std::process::exit(1);
            }
            gdb_port = Some(addr);
        } else {
            remaining_args.push(&args[i]);
        }
        i += 1;
    }

    if remaining_args.is_empty() {
        eprint!("{}", usage(&args[0]));
        std::process::exit(1);
    }

    let file_path = remaining_args[0];

    // A session's first process puts the session into a cgroup of its own
    // (ADR-0116), before it starts anything the session will hold.
    cgroup::enter_session_scope();

    // Intercept CMD.EXE / OS2SHELL.EXE directly from the command line.
    // In a window or on its standard streams, as any text program
    // (`text_screen.rs`, ADR-0221).
    {
        let base = std::path::Path::new(file_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(file_path)
            .to_ascii_uppercase();
        if base == "CMD.EXE" || base == "OS2SHELL.EXE" {
            use std::sync::Arc;

            let host_args: Vec<String> = remaining_args[1..].iter()
                .map(|s| s.to_string()).collect();

            if text_screen::on_streams() {
                let mut loader = loader::Loader::new();
                join_thread_session(&loader);
                start_session_services(&loader, None);
                confine(&loader, None);
                let args: Vec<&str> = host_args.iter().map(|s| s.as_str()).collect();
                loader.run_builtin_cmd_main(&args);
            } else {
                let loader = Arc::new(loader::Loader::new());
                join_thread_session(&loader);
                start_session_services(&loader, None);
                confine(&loader, None);
                let shared = loader.get_shared();
                *shared.exe_name.lock_or_recover() = "CMD.EXE".to_string();
                let responder: Arc<dyn desktop::client::Responder> = loader.clone();
                run_vio_session(shared, "Warpine — CMD.EXE", responder, move || {
                    std::thread::spawn(move || loader.run_builtin_cmd_sdl(host_args));
                });
            }
            return;
        }
    }

    if is_package(file_path) {
        run_package(file_path, gdb_port, &remaining_args[1..]);
        return;
    }
    let format = match detect_format(file_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Cannot run '{}': {}", file_path, e);
            std::process::exit(1);
        }
    };

    // Execute protection (ADR-0131). `WARPINE_NX=off` turns it off for
    // 32-bit programs only: a WE program always has it (long mode
    // has no segments to fall back on).
    // Its permissions file, if one lies beside it (ADR-0211 decision 6):
    // `execute-protection = false` is `WARPINE_NX=off` for this program.
    let permissions = program_permissions(file_path);
    let nx = nx_for(&format)
        && (format == ExeFormat::WE || permissions.as_ref().is_none_or(|p| p.execute_protection));
    loader::paging::set_nx_enforced(nx);
    let permissions = permissions.as_ref();
    match format {
        ExeFormat::LX => run_lx(file_path, gdb_port, &remaining_args[1..], false, permissions),
        // Warpine's 64-bit programs (ADR-0179, ADR-0180); the debugger
        // speaks x86-64 to them (ADR-0180 addendum).
        ExeFormat::WE => run_lx(file_path, gdb_port, &remaining_args[1..], true, permissions),
    }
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
    use wap::manifest::{MAX_MANIFEST, PROGRAM_PERMISSIONS_EXTENSION, parse_program_permissions};
    let program = std::path::Path::new(file_path);
    // Any spelling of the name (`Prog.Permissions`): a file passed over
    // would leave the program unconfined (code review of group A).
    let stem = program.file_stem()?;
    let folder = program.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let path = std::fs::read_dir(folder).ok()?.flatten().take(MAX_FOLDER_SCANNED).map(|e| e.path())
        .find(|p| p.file_stem().is_some_and(|s| s.eq_ignore_ascii_case(stem))
                  && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(PROGRAM_PERMISSIONS_EXTENSION)))?;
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
    if loader::vfs_package::grants_reach_keys(&granted, folder) {
        fail("its write grants reach its own folder, where its permissions file lies".into());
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
    renderer.attach_vio_window(&shared, &title);
    renderer.hear_the_session(&shared);
    start();
    gui::run_pm_loop(&mut renderer, shared.clone(), &gui_rx);

    shared.exit_requested.store(true, Ordering::Relaxed);
    shared.kbd_cond.notify_all();
    shared.mou_cond.notify_all();
    shared.npipes.lock_or_recover().close_all();
    // SAF_STARTCHILDAPP applications end with it (round seven P6).
    loader::pm_startapp::end_child_apps(&shared);
    shared.leave_thread_session();
    let code = shared.exit_code.load(Ordering::Relaxed);
    loader::exit_report::report(code as u32);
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

/// `warpine NAME.WAP` (ADR-0165, step 2b): mount the package read-only at
/// `C:\WARPINE\PACKAGES\<ID>` and run its program from there, in place.
/// The kept grants an anchor passes to its process inside the namespaces
/// (ADR-0211): `rw` or `ro`, a space and the OS/2 path, a line each. Read
/// only inside the namespaces, where the store itself is out of reach.
const KEPT_GRANTS_ENV: &str = "WARPINE_KEPT_GRANTS";

/// `permissions`' file grants as [`KEPT_GRANTS_ENV`]'s text: the manifest's
/// with the kept ones, which the process inside reads back as kept.
fn kept_grants_text(permissions: &wap::manifest::Permissions) -> String {
    let lines = |list: &[String], how: &str| list.iter().map(|p| format!("{how} {p}")).collect::<Vec<_>>();
    [lines(&permissions.read, "ro"), lines(&permissions.write, "rw")].concat().join("\n")
}

/// Where the user's grants to packages are kept: beside the state
/// directory, out of every confined process's reach.
pub(crate) fn package_grants_dir() -> Option<std::path::PathBuf> {
    permission_store::dir_beside(&loader::crash_dump::crash_dir())
}

/// What the store in `dir` grants package `id`, signed as `signed` says:
/// nothing when the grants are another signer's. Changes nothing: the
/// package may yet be refused.
fn granted_before(dir: Option<&std::path::Path>, id: &str, signed: &wap::sig::Checked) -> permission_store::Store {
    let mut store = dir.map(|d| permission_store::load(d, id)).unwrap_or_default();
    loader::package_keys::move_grants(&mut store, signed);
    store.begin_run(&loader::package_keys::store_name(signed));
    store
}

/// The files (path, whether to write) package `id` keeps from earlier
/// runs: `before`'s, or inside the namespaces the anchor's list
/// ([`KEPT_GRANTS_ENV`]).
fn kept_files(before: &permission_store::Store) -> Vec<(String, bool)> {
    if namespace::inside() {
        let text = std::env::var(KEPT_GRANTS_ENV).unwrap_or_default();
        return text.lines().filter_map(|l| l.split_once(' '))
            .filter(|(how, _)| matches!(*how, "rw" | "ro"))
            .map(|(how, path)| (path.to_string(), how == "rw")).collect();
    }
    before.grants.iter().filter(|g| g.kept).map(|g| (g.path.clone(), g.write)).collect()
}

/// Begin a run of package `id` in the store in `dir`, once it is certain to
/// start, with the dangerous grants the user `allowed` it just now; the
/// lock returned marks the run. Grants given for the last run alone are
/// dropped when no other process of the package runs (each holds `.<id>.run`
/// shared), and a store of another signer is emptied.
fn begin_run(dir: &std::path::Path, id: &str, signed: &wap::sig::Checked, allowed: &[String]) -> Option<std::fs::File> {
    let signer = loader::package_keys::store_name(signed);
    // The user's alone, as the store's files are (code review of group
    // A: made 0755 here, its names told other users which packages ran).
    let _ = permission_store::make_dir(dir);
    let lock = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(permission_store::run_lock(dir, id)).ok()
    };
    let alone = lock.as_ref().is_some_and(|l| l.try_lock().is_ok());
    let kept = permission_store::update(dir, id, |store| {
        loader::package_keys::move_grants(store, signed);
        if alone || store.signer != signer { store.begin_run(&signer); }
        store.allow(allowed);
    });
    if let Err(e) = kept && !allowed.is_empty() { log::warn!("package {id}: the user's answer was not kept: {e}"); }
    if let Some(l) = &lock {
        if alone { let _ = l.unlock(); }
        let _ = l.lock_shared();
    }
    lock
}

/// `warpine --allow-grants ID|FILE.WAP` (ADR-0211 decision 5): the user
/// allows a package's dangerous grants, as its first start asks.
pub(crate) const ALLOW_GRANTS_SWITCH: &str = "--allow-grants";
/// `warpine --forget-grants ID|FILE.WAP` (round ten K1): the user takes
/// back the dangerous grants allowed to a package.
pub(crate) const FORGET_GRANTS_SWITCH: &str = "--forget-grants";

/// Whether a package's start asks the user about its dangerous grants:
/// its first process does (`inside` false), but not one a program of the
/// same package started in that program's sandbox (`starter` its ID, and
/// the process `confined` by it), whose rules it inherits and cannot
/// widen. A program of the package handed to the package starter runs
/// afresh, with this manifest's grants, and is asked about as any first
/// process (code review of ADR-0211's group A).
fn asks_about_dangerous(inside: bool, starter: Option<&str>, id: &str, confined: bool) -> bool {
    !inside && !(starter == Some(id) && confined)
}

/// The user's leave for package `id`'s dangerous grants `dangerous`: what
/// was allowed `before`; else asked through the Workplace Shell, and
/// returned to be kept; else refused, naming the command. A headless run
/// (`WARPINE_HEADLESS`) asks nobody.
fn confirm_dangerous(before: &permission_store::Store, services: Option<&std::path::Path>, id: &str, name: &str,
                     dangerous: &[String]) -> Result<Vec<String>, String> {
    let pending = before.not_allowed(dangerous);
    if pending.is_empty() { return Ok(pending); }
    let named = pending.join(", ");
    let command = format!("`warpine {ALLOW_GRANTS_SWITCH} {id}` allows them");
    if std::env::var_os("WARPINE_HEADLESS").is_some() {
        return Err(format!("not started: its dangerous grants ({named}) are not allowed yet; {command}"));
    }
    let words = pending.iter().map(|p| wap::manifest::dangerous_in_words(p)).collect::<Vec<_>>().join("\n");
    match services.and_then(|s| loader::pmwp_objects::confirm_grants_through_shell(s, id, name, &words)) {
        Some(true) => Ok(pending),
        Some(false) => Err(format!("not started: its dangerous grants ({named}) were not allowed")),
        None => Err(format!("not started: its dangerous grants ({named}) are not allowed yet, and no Workplace Shell asked; {command}")),
    }
}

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

/// Say who signed package `id`, and what is wrong with the key.
fn show_signer(id: &str, signed: &wap::sig::Checked, standing: loader::package_keys::Standing) {
    match (&signed.openpgp, &signed.old) {
        (Some(s), _) => {
            let trust = if standing.trusted { "a key you trust for it".to_string() } else {
                format!("a key you have not trusted for it (`warpine {} {id} {}` does)", package_trust::TRUST_SWITCH, s.fingerprint)
            };
            info!("package {id}: signed by {}, {trust}; the signer claims the name {}", wap::pgp::grouped(&s.fingerprint), s.name.as_deref().unwrap_or("(none)"));
        }
        (None, wap::sig::Status::Signed(key)) => info!("package {id}: signed by {} (the old format)", wap::sig::fingerprint(key)),
        (None, wap::sig::Status::Unsigned) => info!("package {id}: unsigned"),
    }
    for w in signed.warnings() { warn!("package {id}: its signature is {w}"); }
}

/// The program and the package's DLLs are read through the drive; the
/// process's name is the package's host file, so a copy of the program
/// starts the package again.
fn run_package(file_path: &str, gdb_port: Option<loader::gdb_stub::GdbAddress>, args: &[&str]) {
    use std::io::Read;
    let fail = |e: String| -> ! {
        eprintln!("warpine: {file_path}: {e}");
        std::process::exit(1);
    };
    let mut data = Vec::new();
    let file = std::fs::File::open(file_path).unwrap_or_else(|e| fail(e.to_string()));
    // Named from outside its package, the starter checked this file beneath
    // its drive's root: the one opened here must be it, else a link swapped
    // in since is refused before anything of it is read (ADR-0009 addendum
    // 2026-12-13).
    if let Ok(v) = env::var(loader::inherit::PACKAGE_IDENTITY_ENV) {
        use std::os::unix::fs::MetadataExt;
        let want = loader::inherit::parse_package_identity(&v);
        let got = file.metadata().ok().map(|m| (m.dev(), m.ino()));
        if want.is_none() || want != got {
            fail("SECURITY: not the package file its starter checked; not started".into());
        }
    }
    let identity = |m: std::fs::Metadata| { use std::os::unix::fs::MetadataExt; (m.dev(), m.ino()) };
    let opened = file.metadata().ok().map(identity);
    // Open until it runs, so that no other file gets its inode number.
    let kept_open = file.try_clone();
    file.take(MAX_PACKAGE + 1).read_to_end(&mut data).unwrap_or_else(|e| fail(e.to_string()));
    if data.len() as u64 > MAX_PACKAGE { fail("the package is too large".into()); }
    let read = loader::inherit::package_sha256(&data);
    // Inside the namespaces the file is read a second time, after the
    // signature was judged and the user asked, which may have taken long.
    if namespace::inside() && env::var(loader::inherit::PACKAGE_SHA256_ENV).is_ok_and(|judged| judged != read) {
        fail("SECURITY: the package file changed while it was being started; not started".into());
    }
    // Started by a confined program, it could make no namespaces: the
    // session's package starter starts it in them (ADR-0200), and this
    // process only relays, ending as it ends. Back here only without one.
    // Where the host keeps namespaces from being made, the starter says so
    // and the package runs without them, as before (review of round eight K1).
    if namespace::started_confined() && !namespace::inside() && namespace::wanted() && gdb_port.is_none()
        && !sandbox::disabled_by(std::env::var_os(sandbox::SANDBOX_ENV).as_deref()) {
        package_starter::hand_over(file_path, args);
    }
    // Started by a program inside a package's namespaces: those are that
    // package's, so another one starts outside them, by way of the
    // package's anchor (ADR-0200 addendum 2026-12-25). One of the same ID
    // stays: its manifest must not widen what the package was given.
    if namespace::inside() && env::var_os(loader::inherit::PACKAGE_SHA256_ENV).is_none() {
        let id = loader::vfs_package::PackageBackend::new(data.clone()).ok().and_then(|b| b.manifest().ok()).map(|m| m.id);
        let from = env::var(loader::inherit::GUEST_READ_ONLY_ENV).ok().and_then(|f| loader::vfs_package::starter_package(&f));
        if id.is_some() && id != from { package_starter::hand_over(file_path, args); }
    }

    let loader = loader::Loader::new();
    // Another of its programs, when a program of the package started it.
    let started = std::env::var(loader::inherit::PACKAGE_PROGRAM_ENV).ok();
    let mut package = loader::vfs_package::mount_package(&mut loader.shared.drive_mgr.lock_or_recover(), data,
                                                         started.as_deref())
        .unwrap_or_else(|e| fail(e));
    let program = package.program;
    info!("package {} {}: {}", package.manifest.id, package.manifest.version, program);
    // An input method engine (ADR-0215) is started by its launcher alone,
    // with less than any other package.
    let engine = package.manifest.engine.is_some();
    if let Some(why) = input::engine::package_refusal(engine, input::engine::running()) { fail(format!("{}: {why}", package.manifest.id)); }
    let id = package.manifest.id.clone();
    let keys = loader::package_keys::PackageKeys::here()
        .unwrap_or_else(|| fail("no state directory for the packages' signing keys (set XDG_STATE_HOME or HOME)".into()));
    let confined_starter = std::env::var(loader::inherit::GUEST_READ_ONLY_ENV).ok().filter(|f| !f.is_empty());
    let starter = confined_starter.as_deref().and_then(loader::vfs_package::starter_package);
    // A confined program that is no package's (one with a permissions
    // file, ADR-0211 decision 6) starts no package: the package starter
    // would run it with its own manifest's grants, wider than the
    // program's (code review of group A).
    if !namespace::inside() && confined_starter.is_some() && starter.is_none() {
        fail(format!("{id}: not started: a program confined by a permissions file starts no package"));
    }
    if env::var_os(package_starter::FROM_PACKAGE_ENV).is_some() && !namespace::inside() && starter.as_deref().is_none_or(|s| s == id) {
        fail(format!("{id}: not started: a package starts its own programs in its own sandbox"));
    }
    // Its signer (step 7, ADR-0226): held to the key its ID was first
    // signed with (recorded in Warpine's state directory, outside the
    // drives).
    let standing = keys.admit(&id, &package.signed, starter.as_deref()).unwrap_or_else(|e| fail(format!("{id}: {e}")));
    // Shown, and asked about, once: by its first process.
    if !namespace::inside() { show_signer(&id, &package.signed, standing); }
    let by_the_user = !namespace::inside() && !engine && confined_starter.is_none();
    let place = package_trust::place(by_the_user, loader::inherit::own_depth() == 0 && package_trust::at_a_terminal(),
                                     env::var_os("WARPINE_HEADLESS").is_some());
    let services = loader.shared.npipes.lock_or_recover().services_dir();
    // Another version of it installed (ADR-0232): an older one than that does
    // not run over its data, a newer one takes its place or does not run. Not
    // for the package's own programs, whose first process went through this.
    let refuse_version = |why: String| -> ! {
        if place == package_trust::Place::Desktop && let Some(s) = services.as_deref() { package_trust::refused_on_desktop(s, &package.manifest.name, &why); }
        fail(format!("{id}: not started: {why}"))
    };
    let version = package.manifest.version.clone();
    // An engine's file its launcher chose, or the user's `--try-engine`.
    let weighed = || -> Result<Option<package_update::Update>, String> {
        if namespace::inside() || engine || starter.as_deref() == Some(id.as_str()) { return Ok(None); }
        installed_version(&id).map_or(Ok(None), |there| package_update::weigh(&version, &package.signed, &there))
    };
    let update = weighed().unwrap_or_else(|e| refuse_version(e));
    if update.is_some() && let Some(dir) = package_grants_dir() && let Err(e) = package_update::while_not_running(&dir, &id) { refuse_version(e); }
    let mut trust = false;
    let mut warned = false;
    if let Some(signer) = &package.signed.openpgp && package_trust::asks(&package.signed, standing) {
        let answer = match place {
            package_trust::Place::Terminal => Some(package_trust::ask_on_terminal(&id, signer)),
            package_trust::Place::Desktop => services.as_deref().and_then(|s| package_trust::ask_on_desktop(s, &id, &package.manifest.name, signer)),
            package_trust::Place::Nowhere => None,
        };
        warned = answer.is_some();
        match answer {
            Some(package_trust::Answer::Trust) => trust = true,
            Some(package_trust::Answer::RunOnce) => {}
            Some(package_trust::Answer::DoNotRun) => fail(format!("{id}: not started, as you answered")),
            Some(answer @ (package_trust::Answer::Busy | package_trust::Answer::None)) => {
                let why = if answer == package_trust::Answer::Busy { "another package's question is on the screen" } else { "the question about its signer was not answered" };
                if let Some(services) = services.as_deref() { package_trust::refused_on_desktop(services, &package.manifest.name, why); }
                fail(format!("{id}: not started: {why}"))
            }
            // Nobody to ask: it runs, marked (ADR-0226 item 5).
            None => {}
        }
    }
    if let Some(update) = &update {
        package_update::ask(place, services.as_deref(), &id, &package.manifest.name, update)
            .unwrap_or_else(|e| fail(format!("{id}: {e}")));
    }
    // What the user granted it through a portal and kept (ADR-0211
    // decisions 3 and 4) joins its manifest's grants, so Landlock's rules
    // and its namespace hold those files from the start. The store is
    // outside every confined process's reach: the process inside the
    // namespaces takes the list from its anchor.
    let grants_dir = package_grants_dir();
    let granted_before = granted_before(grants_dir.as_deref(), &id, &package.signed);
    let asked_for = wap::manifest::dangerous(&package.manifest.permissions);
    // An engine gets nothing, whatever was granted.
    for (path, write) in if engine { Vec::new() } else { kept_files(&granted_before) } {
        let list = if write { &mut package.manifest.permissions.write } else { &mut package.manifest.permissions.read };
        if !list.iter().any(|p| p.eq_ignore_ascii_case(&path)) { list.push(path); }
    }
    // Then the user's overrides (decision 4), in this one place: what is
    // allowed is added, and a denial wins over the manifest, the kept
    // files and what is allowed.
    if let Some(over) = settings::current().packages.get(&package.manifest.id).filter(|_| !engine) {
        settings::file::apply_override(&mut package.manifest.permissions, over);
        info!("package {}: the user's overrides applied ({} denied, {} allowed)", package.manifest.id, over.deny.len(), over.allow.len());
    }
    // Within its starter's own (ADR-0200 addendum 2026-12-25).
    loader::inherit::narrow(&mut package.manifest.permissions, loader::inherit::sound_kept(), loader::inherit::gpu_kept(), loader::inherit::client_network_only(), loader::inherit::no_network());
    // Its dangerous grants (decision 5), those of its manifest the user's
    // overrides left: allowed once by the user, before it gets them. Asked
    // by its first process alone: not the one inside the namespaces, nor
    // a program the package itself started that stays in its starter's
    // sandbox (Landlock's rules and the network filter are inherited and
    // only narrow). One the package starter runs afresh gets this
    // manifest's grants, so it is checked as any first process (code
    // review of group A: a package could pack a file of its own ID with
    // wider grants and start it unasked).
    let dangerous: Vec<String> = wap::manifest::dangerous(&package.manifest.permissions).into_iter()
        .filter(|d| asked_for.contains(d)).collect();
    let mut allowed = Vec::new();
    if !dangerous.is_empty() && asks_about_dangerous(namespace::inside(), starter.as_deref(), &package.manifest.id, namespace::started_confined()) {
        allowed = confirm_dangerous(&granted_before, services.as_deref(), &package.manifest.id, &package.manifest.name, &dangerous)
            .unwrap_or_else(|e| fail(format!("{}: {e}", package.manifest.id)));
    }
    // Warpine's own C:\OS2 stays writable to Landlock for the profiles
    // Warpine saves there, so the guest is kept from changing it in the
    // drives (ADR-0165 addendum), and so are the processes it starts; so
    // is C:\WARPINE (the shell's and the tools' programs, other packages'
    // data), whatever its grants, but for its own data folder.
    loader::inherit::protect_from_guest(&mut loader.shared.drive_mgr.lock_or_recover(),
                                        &loader::vfs_package::kept_from_package(&package.manifest.id))
        .unwrap_or_else(|e| fail(e));
    // Its bus policy (ADR-0166): what its manifest's `[bus]` grants, for
    // it and every process it starts; told to the broker when it opens
    // the bus, before its guest could say otherwise.
    loader.shared.bus.lock_or_recover().policy = Some(bus::proto::Policy {
        package: package.manifest.id.clone(),
        own: package.manifest.bus.own.clone(),
        talk: package.manifest.bus.talk.clone(),
        allow: package.manifest.bus.allow.clone(),
        // Its folders, for Warpine's services to ask about (ADR-0167
        // step 3: the Shell opens a file for it only within them).
        grants: bus::proto::Grants { read: package.manifest.permissions.read.clone(),
                                     write: package.manifest.permissions.write.clone() },
    });
    // Its devices (ADR-0165 addendum): without `sound` it, and every
    // process it starts, plays nothing, as without audio. Warpine has no
    // serial ports or printers to grant.
    if !package.manifest.permissions.devices.iter().any(|d| d == "sound") {
        loader::inherit::keep_from_sound();
        loader.shared.audio.refuse();
    }
    // Nor, without `gpu`, does it get Vulkan (ADR-0217).
    if !package.manifest.permissions.devices.iter().any(|d| d == wap::manifest::GPU) { loader::inherit::keep_from_gpu(); }
    // `codepage = "utf-8"`: its programs opt in to UTF-8 (ADR-0184 step 4).
    if package.manifest.utf8 { loader.opt_in_utf8(); }
    // Its user profile is its own, in its data folder; Warpine's profiles
    // in C:\OS2 (the session's objects, the classes the shell loads) are
    // read only, and it cannot choose the session's user profile.
    loader.shared.profiles.lock_or_recover().confine(Some(loader::vfs_package::package_profile(&package.manifest.id)));
    // Nor may it reach Warpine's own pipes: the Workplace Shell serving
    // them runs outside the package's limits and would carry out its
    // requests (create, open, move, delete objects) for it; its object
    // calls are carried out in its own process instead (ADR-0165 addendum).
    loader.shared.npipes.lock_or_recover().close_warpine_pipes();
    *loader.shared.package_dlls.lock_or_recover() = package.dlls;
    *loader.shared.package_folder.lock_or_recover() = Some(package.folder);
    // Its private data folder, the program's current directory (step 4);
    // a program the package itself started keeps the directories it was
    // given, as any child does, but not one started from outside the
    // package by its name through the .WAP (ADR-0170 addendum).
    let from_within = started.is_some() && starter.as_deref() == Some(package.manifest.id.as_str());
    if !from_within {
        loader::vfs_package::enter_data_folder(&mut loader.shared.drive_mgr.lock_or_recover(), &package.manifest.id)
            .unwrap_or_else(|e| fail(e));
        // Its temporary folder there, as the base environment's C:\TMP is
        // outside its grants: `TMP` / `TEMP` name it (a program the
        // package started keeps the environment it was given).
        let tmp = loader::vfs_package::make_temp_folder(&loader.shared.drive_mgr.lock_or_recover(), &package.manifest.id)
            .unwrap_or_else(|e| fail(e));
        let given = loader.shared.startup.lock_or_recover().env.take();
        let env = given.unwrap_or_else(|| loader.shared.initial_environment());
        loader.shared.startup.lock_or_recover().env = Some(loader::vfs_package::with_temp_folder(env, &tmp));
    }
    let image = loader.shared.drive_mgr.lock_or_recover()
        .read_whole_file(&program, loader::lx_loader::MAX_DRIVE_MODULE)
        .unwrap_or_else(|e| fail(format!("{program}: {e}")));
    let format = format_of(&image).unwrap_or_else(|e| fail(format!("{program}: {e}")));
    // Execute protection as for a program outside a package.
    let nx = nx_for(&format);
    loader::paging::set_nx_enforced(nx);

    join_thread_session(&loader);
    // Its permissions (step 6): Landlock reaches only what the manifest
    // grants, its data folder and Warpine's own C:\OS2 and CONFIG.SYS, in
    // place of the drives; the package is in memory, and its file stays
    // readable for the copies of its programs it starts (they inherit the
    // rules), its folder does not.
    let data = format!("C:\\{}\\{}", loader::vfs_package::DATA_FOLDER, package.manifest.id);
    let granted = {
        let dm = loader.shared.drive_mgr.lock_or_recover();
        let granted = loader::vfs_package::granted_host_paths(&dm, &package.manifest.permissions, Some(&data));
        // Not Warpine's own programs and other packages' data, even to
        // Landlock (code review 2026-12-06).
        match dm.resolve_to_host_path(loader::vfs_package::WARPINE_FOLDER) {
            Some(warpine) => {
                let own = dm.resolve_to_host_path(&data);
                loader::vfs_package::keep_writes_from(granted, &warpine, own.as_deref())
            }
            None => granted,
        }
    };
    // A write grant of a drive holding Warpine's state directory would let
    // it change the pinned keys (code review 2026-12-06).
    if loader::vfs_package::grants_reach_keys(&granted, keys.dir())
        || grants_dir.as_deref().is_some_and(|d| loader::vfs_package::grants_reach_keys(&granted, d)) {
        fail("its write grants reach Warpine's state directory (the packages' signing keys and grants)".into());
    }
    // Nothing refuses it any more: only now is its ID held to its key, and
    // are its grants its own. A package refused before that leaves what
    // another of its ID was granted, and its ID free (code review of round
    // 63). The installed version goes first: a key kept without it would
    // keep that one from starting.
    if let Some(update) = &update {
        let grants = grants_dir.as_deref().unwrap_or_else(|| fail("no state directory (set XDG_STATE_HOME or HOME)".into()));
        // The bytes judged, and no others.
        let judged = read_package_file(std::path::Path::new(file_path)).ok().filter(|d| loader::inherit::package_sha256(d) == read)
            .unwrap_or_else(|| fail(format!("{id}: the package file changed while it was being started; open it again")));
        let again = || { keys.judge(&id, &package.signed)?; weighed() };
        package_update::make(update, &id, &judged, grants, again).unwrap_or_else(|e| refuse_version(e));
        eprintln!("warpine: {id}: version {} replaces {}", update.to, update.from);
    }
    keys.keep(&id, &package.signed, trust).unwrap_or_else(|e| fail(format!("{id}: {e}")));
    // What is wrong with its key, where the terminal's lines are not seen.
    if place == package_trust::Place::Desktop && !warned && let Some(services) = &services {
        package_trust::warn_on_desktop(services, &package.manifest.name, &package.signed.warnings());
    }
    let _run_lock = grants_dir.as_deref().filter(|_| !namespace::inside() && (!engine || !allowed.is_empty()))
        .and_then(|d| begin_run(d, &id, &package.signed, &allowed));
    // From here on no update takes the file's place, nor makes this the older
    // version: one may have, while the user was asked.
    if !namespace::inside() && std::fs::metadata(file_path).ok().map(identity) != opened {
        fail(format!("{id}: the package file changed while it was being started; open it again"));
    }
    drop(kept_open);
    match weighed() {
        Ok(None) => {}
        Ok(Some(_)) => refuse_version("another version was installed meanwhile; open this one again".into()),
        Err(e) => refuse_version(e),
    }
    // Its session directory (its named pipes), in place of the whole
    // runtime directory: the services directory beside it stays out of
    // its reach (ADR-0167 amendment). The bus it may use is joined now,
    // before the sandbox closes, starting the broker if none runs, and
    // kept for the process's life; so is the desktop server, started
    // here for a PM program (`desktop_link` joins it later).
    let mut granted = granted;
    // Its session's thread accounting and shared-memory table
    // (`session_threads.rs`, in the runtime directory): its threads count
    // there, and its children join it. What a process there can change
    // (the records, the table of which blocks each process may map) gives
    // a package no more than its process holds already: it maps the whole
    // shared arena, the table bounds only what its guest reaches.
    // And its guarded sibling, read-only: the package records there tell
    // a queue owner inside a package which package a writer is (ADR-0172
    // addendum 2026-12-10, part 2); unconfined Warpine code writes them.
    let mut guarded = None;
    if let Some(dir) = loader.shared.thread_slots.lock_or_recover().session().map(|s| s.dir_path().to_path_buf()) {
        let g = loader::session_threads::guarded_dir(&dir);
        granted.push((dir, false));
        granted.push((g.clone(), true));
        guarded = Some(g);
    }
    let record_package = |pid: u32| if let Some(g) = &guarded
        && let Some(start) = loader::session_threads::proc_start_time(pid)
        && let Err(e) = loader::session_threads::write_package_record(g, pid, start, &package.manifest.id) {
        log::warn!("{}: its package record cannot be written: {e}", package.manifest.id);
    };
    let session = loader.shared.npipes.lock_or_recover().session_dir();
    if let Some(session) = &session {
        granted.push((session.clone(), false));
        // An engine has no services, and nobody would remove the folder.
        if !engine { let _ = loader::npipe::ensure_services_dir(session); }
    }
    // Once confined, its scope keeps it from the broker's abstract address
    // (ADR-0167 amendment): its link is opened now, or never. Without the
    // scope (a kernel before Landlock ABI 6) a package gets no bus at all.
    let sandboxed = !sandbox::disabled_by(std::env::var_os(sandbox::SANDBOX_ENV).as_deref());
    if engine {
        // No other program hears from an engine.
        loader.shared.bus.lock_or_recover().policy = None;
    } else if sandboxed && sandbox::landlock_abi() < sandbox::SCOPE_ABI {
        log::warn!("this kernel's Landlock (ABI {}) cannot keep a package off the bus's address: the package gets no bus",
                   sandbox::landlock_abi());
        loader.shared.bus.lock_or_recover().policy = None;
    } else {
        loader.join_bus_early();
    }
    let parsed = match format {
        ExeFormat::LX => lx::LxFile::parse(std::io::Cursor::new(&image)).ok(),
        ExeFormat::WE => lx::LxFile::parse_we(std::io::Cursor::new(&image)).ok(),
    };
    if !engine && desktop::client::server_wanted()
        && parsed.is_some_and(|lx| {
            needs_early_desktop(loader.is_pm_app(&lx), text_screen::on_streams())
        })
        && let Some(services) = loader.shared.npipes.lock_or_recover().services_dir() {
        match desktop::client::DesktopLink::open(&services) {
            Ok(link) => *EARLY_DESKTOP.lock_or_recover() = Some(link),
            Err(e) => log::warn!("a package's process could not reach the desktop server before its sandbox closed: {e}"),
        }
    }
    // In namespaces of its own (ADR-0169; not with `WARPINE_NAMESPACES=off`,
    // nor unconfined, `WARPINE_SANDBOX=off`):
    // this process stays outside as the package's anchor, holding its
    // links, and runs it again inside, where only what its policy names is
    // mounted; where they cannot be made, the package is refused, unless a
    // confined Warpine process started it (ADR-0169 addendum 2026-12-15).
    if engine && !namespace::inside() && !(namespace::wanted() && sandboxed && gdb_port.is_none()) {
        fail(format!("{}: an input method engine reads what is typed, so it does not run without its sandbox ({}, {} and --gdb take it away)",
                     package.manifest.id, namespace::NAMESPACES_ENV, sandbox::SANDBOX_ENV));
    }
    if namespace::wanted() && sandboxed && gdb_port.is_none() {
        let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
        // Its file by its absolute path: the namespace binds it there, and
        // the process inside has a working directory of its own.
        let absolute = std::path::absolute(file_path).unwrap_or_else(|_| std::path::PathBuf::from(file_path));
        let mut policy = sandbox::policy(&granted, Some(sandbox::Program::Package(&absolute)), &env);
        // The empty folder its package is mounted at (made above; the drive
        // shows the package there, so it is found from its parent), where
        // the process inside mounts it again.
        policy.read.extend(loader.shared.drive_mgr.lock_or_recover()
            .resolve_to_host_path(&format!("C:\\{}", loader::vfs_package::PACKAGES_FOLDER))
            .map(|folder| folder.join(&package.manifest.id)));
        let services = if engine { None } else { loader.shared.npipes.lock_or_recover().services_dir() };
        // The desktop's sockets by grant (step 4): sound's with `sound`, the
        // display's for a desktop of its own; an empty network namespace
        // for `network = "none"`, where the bus is reached only through a
        // link the broker made, passed in.
        let runtime = env("XDG_RUNTIME_DIR");
        let sound = package.manifest.permissions.devices.iter().any(|d| d == "sound");
        let sockets = namespace::desktop_sockets(runtime.as_deref(), sound, !desktop::client::server_wanted(),
                                                 &|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
        // A network namespace of its own without a network, and with only
        // its loopback interface for `network = "loopback"` (ADR-0211).
        let loopback = package.manifest.permissions.network == wap::manifest::Network::Loopback;
        let network = loopback || package.manifest.permissions.network == wap::manifest::Network::None;
        let mut plan = namespace::plan(&policy, runtime.as_deref(), session.as_deref(), services.as_deref(), &sockets, network, loopback);
        // Drive C's folder of its data is open to every program outside
        // packages, and to another package of its ID: in its place an
        // engine has the one it keeps what it learned in, which nobody else
        // reaches (ADR-0227), or else an empty one, which goes with it.
        if engine {
            let dm = loader.shared.drive_mgr.lock_or_recover();
            let own = dm.resolve_to_host_path(&data).unwrap_or_else(|| fail(format!("{data}: no such folder")));
            let drives: Vec<_> = ('A'..='Z').filter_map(|d| dm.resolve_to_host_path(&format!("{d}:\\"))).collect();
            drop(dm);
            let kept = input::learned::dir_beside(&loader::crash_dump::crash_dir())
                .ok_or_else(|| std::io::Error::other("no state directory (set XDG_STATE_HOME or HOME)"))
                .and_then(|base| input::learned::prepare(&base, &package.manifest.id, &drives))
                .map_err(|e| log::warn!("{}: what it learns is not kept: {e}", package.manifest.id)).ok();
            plan.keep_to_itself(&own, kept);
        }
        let link = loader.shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost())
            .and_then(|l| l.new_link().map_err(|e| log::warn!("no bus link for the namespace: {e}")).ok());
        // Its namespace registered with the broker as the package's (step
        // 2), so any process of it that reaches the broker is the package's.
        let anchor = loader.shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost());
        let register = |pid: u32| if let Some(link) = &anchor {
            let outcome = match std::fs::File::open(format!("/proc/{pid}/ns/mnt")) {
                Ok(ns) => link.register_namespace(std::os::fd::AsFd::as_fd(&ns)),
                Err(e) => { log::warn!("the package's namespace cannot be read: {e}"); return; }
            };
            if outcome != bus::client::Outcome::Done(bus::proto::DONE_OK) {
                log::warn!("the bus did not take the package's namespace: {outcome:?}");
            }
        };
        // The process inside goes on as this OS/2 process, in its session
        // (its thread slot, shared arena and semaphores), and reports its
        // whole exit code here.
        let admitted = std::cell::RefCell::new(None);
        let host = std::cell::Cell::new(None);
        let made = std::cell::Cell::new(false);
        let setup = |cmd: &mut std::process::Command| {
            let adm = loader::inherit::admit_self(&loader.shared, cmd)
                .ok_or_else(|| std::io::Error::other("no thread slot for the process inside"))?;
            // Its pipes are in this process's session, whatever session it
            // was started in.
            if let Some(session) = &session { cmd.env(loader::npipe::PIPE_DIR_ENV, session); }
            made.set(true);
            *admitted.borrow_mut() = Some(adm);
            Ok(())
        };
        // Its portal (ADR-0211 decision 3): this process, outside the
        // sandbox, opens for it the files the user grants it while it runs.
        let portal = grants_dir.clone().filter(|_| !engine).and_then(|dir| {
            let (ours, theirs) = desktop::transport::Conn::pair().map_err(|e| log::warn!("no portal for the package: {e}")).ok()?;
            let (shared, id) = (loader.shared.clone(), package.manifest.id.clone());
            std::thread::Builder::new().name("portal".into())
                .spawn(move || loader::portal::serve(ours, shared, dir, id)).ok()?;
            Some(theirs.into_fd())
        });
        // And its link for the packages it starts, which run outside its
        // namespaces, held to what it passes on.
        let starts = services.clone().filter(|_| !engine).and_then(|services| {
            let (ours, theirs) = desktop::transport::Conn::pair().map_err(|e| log::warn!("no link for the package's starts: {e}")).ok()?;
            let mut passes: Vec<_> = loader::inherit::restrictions().into_iter().map(|(n, v)| (n.to_string(), v)).collect();
            if let Ok(v) = env::var(desktop::client::DESKTOP_ENV) { passes.push((desktop::client::DESKTOP_ENV.into(), v)); }
            match package.manifest.permissions.network {
                wap::manifest::Network::Client => passes.push((loader::inherit::CLIENT_NETWORK_ENV.into(), "1".into())),
                wap::manifest::Network::None | wap::manifest::Network::Loopback => passes.push((loader::inherit::NO_NETWORK_ENV.into(), "1".into())),
                wap::manifest::Network::Server => {}
            }
            let anchor = package_starter::Anchor::new(services, passes);
            anchor.serve(ours);
            Some((theirs.into_fd(), anchor))
        });
        let (starts, starter) = starts.unzip();
        // Its graphics process (ADR-0217), which this process starts outside
        // the namespaces when the package wants one.
        let gpu = (!loader::inherit::gpu_kept()).then_some(()).and_then(|()| {
            let (ours, theirs) = desktop::transport::Conn::pair().map_err(|e| log::warn!("no Vulkan for the package: {e}")).ok()?;
            std::thread::Builder::new().name("gpu-links".into()).spawn(move || gpu::client::serve_links(&ours)).ok()?;
            Some(theirs.into_fd())
        });
        let started = |pid: Option<u32>| {
            if let Some(adm) = admitted.borrow_mut().take() { loader::inherit::child_started(&loader.shared, adm, pid); }
            host.set(pid);
            if let Some(pid) = pid { register(pid); record_package(pid); }
        };
        let setup = |cmd: &mut std::process::Command| {
            cmd.env(KEPT_GRANTS_ENV, kept_grants_text(&package.manifest.permissions));
            cmd.env(loader::inherit::PACKAGE_SHA256_ENV, &read);
            setup(cmd)
        };
        let links = namespace::Links { bus: link, portal, starts, gpu };
        match namespace::run_inside(&plan, (std::ffi::OsStr::new(file_path), &absolute), links, setup, started) {
            Ok(status) => {
                use std::os::unix::process::ExitStatusExt;
                let code = match host.get() {
                    Some(host) => loader.shared.child_exit_code(host, status),
                    None => status.code().map(|c| c as u32),
                };
                if let (Some(g), Some(pid)) = (&guarded, host.get()) {
                    loader::session_threads::remove_package_record(g, pid);
                }
                if let Some(starter) = &starter { starter.finish(); }
                loader.shared.leave_thread_session();
                let code = code.unwrap_or_else(|| 128 + status.signal().unwrap_or(0) as u32);
                loader::exit_report::report(code);
                std::process::exit(code as i32);
            }
            Err(e) => {
                // This process runs the package itself: its thread 1, given
                // to the process inside that did not start, is counted again.
                if made.get() { let _ = loader.shared.thread_slots.lock_or_recover().acquire_thread(); }
                if namespace::started_confined() && !engine {
                    // Seccomp and Landlock, inherited, refuse namespaces and
                    // mounts: started by CMD.EXE, DosExecPgm or WinStartApp.
                    log::warn!("{}: no namespaces here ({e}): started by a confined process, the package runs without them",
                               package.manifest.id);
                } else {
                    let setting = namespace::blocking_setting(&|f| std::fs::read_to_string(f).ok());
                    let message = namespace::refusal(&package.manifest.id, &e, setting);
                    log::error!("{message}");
                    eprintln!("warpine: {message}");
                    loader.shared.leave_thread_session();
                    std::process::exit(1);
                }
            }
        }
    }
    // The debugger's socket before Landlock, which would not let a Unix
    // socket's file be made, and before the network filter.
    let gdb = if format == ExeFormat::LX { gdb_port.as_ref().and_then(bind_gdb) } else { None };
    // Without namespaces: its own record, written before it is confined.
    // Inside them its anchor wrote it already (`started` above), and the
    // guarded directory is mounted read-only here.
    if !namespace::inside() {
        record_package(std::process::id());
    }
    // Its portal, taken before the sandbox closes (the descriptor came
    // from its anchor; nothing is opened for it here).
    if namespace::inside() && let Some(conn) = loader::portal::inherited() {
        loader.shared.drive_mgr.lock_or_recover().set_portal(loader::portal::client(conn));
    }
    loader.vulkan_before_the_sandbox();
    sandbox::confine_process(&granted, Some(sandbox::Program::Package(std::path::Path::new(file_path))),
                             syscall_filter::Role::Guest);
    // Its network, narrowed after the debugger's socket is bound (ADR-0165
    // addendum: `--gdb` no longer leaves it open).
    use wap::manifest::Network;
    let network = match package.manifest.permissions.network {
        Network::None => syscall_filter::Network::None,
        // Loopback is the namespace's doing: without one (namespaces off,
        // or none made), it narrows to no network.
        Network::Loopback if namespace::inside() => syscall_filter::Network::Loopback,
        Network::Loopback => syscall_filter::Network::None,
        Network::Client => syscall_filter::Network::Client,
        Network::Server => syscall_filter::Network::Server,
    };
    sandbox::filter_network(network);
    // A client binds no port of its choosing either (UDP too: the filter
    // refuses `listen` only; code review 2026-12-06).
    if network == syscall_filter::Network::Client { loader::inherit::keep_to_client_network(); }
    // Without a network, the host's hardware addresses read as zeros
    // (round nine K3, ADR-0165 addendum 2026-12-17).
    if network == syscall_filter::Network::None { loader::inherit::keep_to_no_network(); }
    *loader.shared.exe_name.lock_or_recover() = file_path.to_string();
    *loader.shared.exe_drive_path.lock_or_recover() = Some(program.clone());
    let module = loader::lx_loader::ModuleFile::Drive(program.clone());
    match format {
        ExeFormat::LX => {
            let lx_file = lx::LxFile::parse(std::io::Cursor::new(image))
                .unwrap_or_else(|e| fail(format!("{program}: {e}")));
            run_lx_program(loader, lx_file, module, gdb, args);
        }
        // A WE program (ADR-0180) runs from its package as a 32-bit one
        // does: the same mount, data folder, confinement and bus link.
        ExeFormat::WE => {
            let lx_file = lx::LxFile::parse_we(std::io::Cursor::new(image))
                .unwrap_or_else(|e| fail(format!("{program}: {e}")));
            run_lx_program(loader, lx_file, module, gdb, args);
        }
    }
}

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
        loader.load_library_program(&mut lx_file, &module, input::engine::EXPORT)
    } else {
        // A stack object past the program area, placed in the allocator
        // (ADR-0094 addendum).
        loader.place_large_stack(&mut lx_file).and_then(|stack| loader.load_placed(&lx_file, &module, stack).map_err(|e| e.to_string()))
    };
    if let Err(e) = loaded {
        eprintln!("Failed to load executable: {e}");
        shared.leave_thread_session();
        std::process::exit(1);
    }

    if is_pm {
        // PM app: SDL must be initialised on the main thread.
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
        shared.window_mgr.lock_or_recover().stop_all_timers();
        shared.npipes.lock_or_recover().close_all();
        // SAF_STARTCHILDAPP applications end with it (round seven P6).
        loader::pm_startapp::end_child_apps(&shared);
        shared.leave_thread_session();
        let code = shared.exit_code.load(std::sync::atomic::Ordering::Relaxed);
        loader::exit_report::report(code as u32);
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
    use super::{asks_about_dangerous, format_of, license_notices, needs_early_desktop, ExeFormat};

    /// A package's dangerous grants are asked about at its first process,
    /// and at a program of its own ID the package starter runs afresh
    /// (`confined` false there); not inside its namespaces, nor in a
    /// program of the package started in its own sandbox (round ten K1).
    #[test]
    fn dangerous_grants_are_asked_where_a_manifest_takes_effect() {
        const ID: &str = "org.example.app";
        assert!(asks_about_dangerous(false, None, ID, false), "a first start");
        assert!(asks_about_dangerous(false, None, ID, true), "from CMD.EXE or another program outside packages");
        assert!(asks_about_dangerous(false, Some(ID), ID, false), "its own ID run afresh by the package starter");
        assert!(asks_about_dangerous(false, Some("org.example.other"), ID, true), "another package's start");
        assert!(!asks_about_dangerous(false, Some(ID), ID, true), "in its own sandbox, which it cannot widen");
        assert!(!asks_about_dangerous(true, None, ID, false), "inside its namespaces: asked by its anchor");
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
        let no_16_bit = Err(crate::loader::process::NO_16_BIT_PROGRAMS.to_string());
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

