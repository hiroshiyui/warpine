// SPDX-License-Identifier: GPL-3.0-or-later
//! What `warpine --SWITCH ...` does in place of running a program: the
//! user's commands, the checks the tests use, and the roles of Warpine's own
//! processes (the desktop server, the bus, the input service ...), which it
//! starts by running itself.
//!
//! `settings/start.rs` knows every switch here (`COMMANDS`): one it does not
//! know is refused as an option before it comes here.

use std::env;
use std::path::{Path, PathBuf};

use crate::{bus, desktop, gpu, gui, hostbus, input, keeper, loader, login_session, package_starter, package_trust, package_update, sandbox, services,
            settings, syscall_filter};

/// Run the command `args` (Warpine's own arguments, its name first) ask for:
/// the exit code, or `None` where the first is no command.
pub fn run(args: &[String]) -> Option<i32> {
    let (switch, rest) = (args.get(1)?.as_str(), &args[2..]);
    Some(match switch {
        "--help" => help(&args[0]),
        crate::LICENSES_SWITCH => shown(&crate::license_notices()),
        "--compat" => shown(&loader::api_registry::compat_report()),

        // The user's commands.
        settings::SETTINGS_SWITCH => settings::run_command(rest, &loader::vfs::DriveManager::default_drive_c_path()),
        crate::ALLOW_GRANTS_SWITCH => with_one(rest, switch, "ID|FILE.WAP", crate::allow_grants),
        crate::FORGET_GRANTS_SWITCH => with_one(rest, switch, "ID|FILE.WAP", crate::forget_grants),
        package_update::UPDATE_SWITCH => package_update::run_command(&args[1..]),
        input::learned::CLEAR_SWITCH => with_one(rest, switch, "ID", input::learned::run_clear),
        loader::vfs_package::ALLOW_START_SWITCH => let_package_start(rest, switch, true),
        loader::vfs_package::FORBID_START_SWITCH => let_package_start(rest, switch, false),
        login_session::LOGIN_SESSION_SWITCH => login_session::run(rest),
        crate::INSTALL_ENTRIES_SWITCH => crate::desktop_entries(true),
        crate::REMOVE_ENTRIES_SWITCH => crate::desktop_entries(false),
        crate::INF_TOC_SWITCH => crate::print_inf_toc(rest.first().map(String::as_str)),
        crate::INF_PANEL_SWITCH => crate::print_inf_panel(rest.first().map(String::as_str), rest.get(1).map(String::as_str)),
        input::try_engine::TRY_SWITCH => try_engine(rest),

        // The roles of Warpine's own processes.
        desktop::client::SERVER_SWITCH => desktop_server(rest),
        input::service::SERVICE_SWITCH => input_service(),
        input::launcher::LAUNCHER_SWITCH => input_launcher(rest),
        keeper::KEEPER_SWITCH => process_keeper(rest),
        bus::client::SERVER_SWITCH => bus_server(rest),
        bus::launcher::LAUNCHER_SWITCH => bus_launcher(rest),
        gpu::SERVER_SWITCH => gpu_server(),
        package_starter::STARTER_SWITCH => package_starter(rest),
        services::manager::SERVICES_SWITCH => service_manager(rest),

        // What works on this host.
        gpu::CHECK_SWITCH => gpu_check(),
        hostbus::NOTIFY_SWITCH => host_notification(rest),
        sandbox::CHECK_SWITCH => sandbox_check(rest),
        syscall_filter::CHECK_SWITCH => syscall_check(rest),

        // `warpine --trust-package` and the other commands on the packages'
        // keys (ADR-0226), which it knows itself.
        _ => return package_trust::run_command(&args[1..]),
    })
}

fn shown(text: &str) -> i32 {
    print!("{text}");
    0
}

/// `why`, and the exit code of a command that cannot run.
fn refused(why: std::fmt::Arguments) -> i32 {
    eprintln!("{why}");
    1
}

/// Run `command` on the one argument it takes, named `what` in its usage.
fn with_one(rest: &[String], switch: &str, what: &str, command: fn(&str) -> i32) -> i32 {
    let [arg] = rest else {
        eprintln!("usage: warpine {switch} {what}");
        return 2;
    };
    command(arg)
}

fn help(warpine: &str) -> i32 {
    print!("{}\nOptions, before the program's name. Those not marked for one run only may be kept, as `warpine --settings set KEY VALUE`.\n{}",
           crate::usage(warpine), settings::table::options_help());
    0
}

/// `warpine --allow-package-start STARTER TARGET` (or
/// `--forbid-package-start`): the user lets one package start another,
/// signed or not (round eight K3).
fn let_package_start(rest: &[String], switch: &str, allow: bool) -> i32 {
    let [starter, target] = rest else {
        eprintln!("usage: warpine {switch} STARTER-ID TARGET-ID");
        return 2;
    };
    let Some(keys) = loader::vfs_package::package_keys_dir() else {
        return refused(format_args!("no state directory (set XDG_STATE_HOME or HOME)"));
    };
    match loader::vfs_package::set_start_allowed(&keys, starter, target, allow) {
        Ok(()) if allow => println!("package {starter} may start package {target}"),
        Ok(()) => println!("package {starter} may no longer start package {target}, but one signed by a key Warpine knows"),
        Err(e) => return refused(format_args!("{e}")),
    }
    0
}

/// `warpine --try-engine ENGINE.DLL`: an input method engine tried from a
/// script on standard input.
fn try_engine(rest: &[String]) -> i32 {
    let [engine] = rest else {
        eprintln!("usage: warpine {} ENGINE.DLL < steps", input::try_engine::TRY_SWITCH);
        return 2;
    };
    let mut session = loader::npipe::NamedPipes::new(loader::npipe::PipeDir::from_env());
    let Some(services) = session.services_dir() else { return refused(format_args!("no session directory")) };
    let code = input::try_engine::run(&services, Path::new(engine));
    // It leaves the session as a program does.
    session.close_all();
    code
}

/// The session's desktop server (ADR-0052), started by the first PM process
/// of a session: `warpine --desktop-server <session dir>`.
fn desktop_server(rest: &[String]) -> i32 {
    let Some(dir) = rest.first().map(Path::new) else {
        return refused(format_args!("{} needs the session directory", desktop::client::SERVER_SWITCH));
    };
    // The input methods (ADR-0215) are started first: what is confined
    // starts no program.
    let input = input::client::from_env(dir);
    // So is the process keeper (ADR-0231), which looks at processes this one
    // cannot.
    let keeper = keeper::client::Keeper::start(dir, false);
    // Its own texts (the process manager) and the input methods' candidates
    // are for the user's language; drive C is out of its reach once it is
    // confined.
    let locale = loader::locale::Os2Locale::of_session();
    // The on-screen keyboard has the keys of the session's.
    let layout = loader::kbd_layout::of_session();
    // The server reaches the session and the display only (ADR-0111).
    sandbox::confine_process(&[], &server_session(dir), Some(sandbox::Program::DesktopServer), syscall_filter::Role::DesktopServer);
    // It ends on SIGTERM / SIGINT / SIGHUP even while blocked (before any
    // other thread starts, so all inherit the blocked signals).
    if let Err(e) = desktop::shutdown::start(gui::desktop_server::SIGNAL_GRACE) {
        eprintln!("warpine: desktop server cannot watch for signals: {e}");
    }
    gui::desktop_server::run(dir, input, keeper, locale, layout)
}

/// What a server of the session reaches of it: its services directory `dir`,
/// the session's own, and the records of which process is which package's.
fn server_session(dir: &Path) -> sandbox::Session {
    let threads = env::var_os(loader::session_threads::THREAD_DIR_ENV).filter(|d| !d.is_empty()).map(PathBuf::from);
    let mut own = vec![dir.to_path_buf()];
    own.extend(loader::npipe::session_of_services_dir(dir));
    own.extend(threads.into_iter().flat_map(|t| [loader::session_threads::guarded_of_session(&t), t]));
    sandbox::Session { own, connect: Vec::new() }
}

/// The input service (ADR-0215), started by its launcher with their link as
/// its standard input. It reaches nothing but the links it is given.
fn input_service() -> i32 {
    let link = input::stdin_link();
    sandbox::confine_to_links(syscall_filter::Role::InputService);
    let Ok(link) = link else {
        return refused(format_args!("{} is started by {}", input::service::SERVICE_SWITCH, input::launcher::LAUNCHER_SWITCH));
    };
    input::service::run(link)
}

/// Its launcher: `warpine --input-launcher <services dir> [<engine>]`, the
/// desktop's link its standard input. The package starter starts it, so that
/// no program's sandbox holds it; without one it is in the sandbox of the
/// desktop server. An engine confines itself.
fn input_launcher(rest: &[String]) -> i32 {
    let session = rest.first().and_then(|d| loader::npipe::session_of_services_dir(Path::new(d)));
    let (Some(session), Ok(link), Ok(exe)) = (session, input::stdin_link(), env::current_exe()) else {
        return refused(format_args!("{} needs a services directory and the desktop's link", input::launcher::LAUNCHER_SWITCH));
    };
    let engine_output = rest.get(2).is_some_and(|a| a == input::launcher::ENGINE_OUTPUT);
    let engine = match rest.get(1).map(|name| input::engine::file_of(name.as_ref())).transpose() {
        Ok(engine) => engine,
        Err(e) => return refused(format_args!("warpine: the input method engine: {e}")),
    };
    let choice = move || engine.as_deref().map_or_else(input::choice::Choice::load, input::choice::Choice::only);
    let learned = input::learned::dir_beside(&loader::crash_dump::crash_dir());
    input::launcher::Launcher { exe, session, choice: choice(), reread: Box::new(choice), learned, engine_output }.run(link)
}

/// The process keeper (ADR-0231), started by the package starter or the
/// desktop server with their link as its standard input.
fn process_keeper(rest: &[String]) -> i32 {
    let (Some(services), Some(threads), Ok(link)) = (rest.first(), rest.get(1), input::stdin_link()) else {
        return refused(format_args!("{} is started by the desktop server", keeper::KEEPER_SWITCH));
    };
    sandbox::filter_syscalls(syscall_filter::Role::ProcessKeeper);
    keeper::run(&link, threads.as_ref(), services.as_ref())
}

/// The session's message bus (ADR-0166), started by its first client:
/// `warpine --bus-server <session dir>`. It reaches the session only: no
/// display, no drives, no network, no children.
fn bus_server(rest: &[String]) -> i32 {
    let Some(dir) = rest.first().map(Path::new) else {
        return refused(format_args!("{} needs the session directory", bus::client::SERVER_SWITCH));
    };
    // Its end of the launcher's pair, if the starter started one.
    let launcher = bus::launcher::inherited_end();
    sandbox::confine_process(&[], &server_session(dir), Some(sandbox::Program::BusServer), syscall_filter::Role::BusServer);
    sandbox::filter_network(syscall_filter::Network::None);
    let Some(address) = rest.get(1) else {
        return refused(format_args!("{} needs the bus's address", bus::client::SERVER_SWITCH));
    };
    bus::server::run(dir, address, launcher)
}

/// The session's launcher (ADR-0167 step 2), started with the broker:
/// `warpine --bus-launcher <services dir>`. It starts the providers the
/// broker asks for on their private pair, and nothing else. Unconfined: what
/// it starts needs /dev/kvm and the drives, and confines itself.
fn bus_launcher(rest: &[String]) -> i32 {
    let (Some(dir), Some(conn)) = (rest.first(), bus::launcher::inherited_end()) else {
        return refused(format_args!("{} needs the services directory and the broker's pair", bus::launcher::LAUNCHER_SWITCH));
    };
    let Some(session) = loader::npipe::session_of_services_dir(Path::new(dir)) else {
        return refused(format_args!("{} needs a services directory", bus::launcher::LAUNCHER_SWITCH));
    };
    bus::launcher::run(&session, conn)
}

/// A program's graphics process (ADR-0217), started when it makes a Vulkan
/// instance: `warpine --gpu-server`, its link the standard input. It reaches
/// the GPU and nothing of the user's.
fn gpu_server() -> ! {
    sandbox::confine_gpu();
    gpu::server::run()
}

/// `warpine --gpu-check`: the devices programs find through it.
fn gpu_check() -> i32 {
    // It starts the graphics process itself.
    let env = |name: &str| env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Err(e) = sandbox::confine(&sandbox::bare_policy(&sandbox::Session::default(), true, &env)) { log::warn!("sandbox: {e}"); }
    sandbox::filter_syscalls(syscall_filter::Role::Guest);
    gpu::check()
}

/// The package starter (ADR-0200): `warpine --package-starter <services
/// dir>`, started by a program the host started, before it confines itself.
/// Unconfined: it starts packages that confined programs start, which make
/// their namespaces and confine themselves.
fn package_starter(rest: &[String]) -> i32 {
    let Some(dir) = rest.first().map(Path::new).filter(|d| loader::npipe::session_of_services_dir(d).is_some()) else {
        return refused(format_args!("{} needs a services directory", package_starter::STARTER_SWITCH));
    };
    package_starter::run_helper(dir)
}

/// `warpine --services <services dir> [--start NAME | --runs NAME PID]`: the
/// session's service manager (ADR-0186), or a request to the one that runs.
/// Unconfined, as the launcher: what it starts confines itself.
fn service_manager(rest: &[String]) -> i32 {
    use services::manager::{RUNS_SWITCH, SERVICES_SWITCH, START_SWITCH, STATUS_SWITCH};
    let Some(dir) = rest.first().map(Path::new) else {
        return refused(format_args!("{SERVICES_SWITCH} needs the services directory"));
    };
    let Some(session) = loader::npipe::session_of_services_dir(dir) else {
        return refused(format_args!("{SERVICES_SWITCH} needs a services directory"));
    };
    let (start, runs) = match (rest.get(1).map(String::as_str), rest.get(2)) {
        (Some(STATUS_SWITCH), Some(name)) => return services::manager::print_status(dir, name),
        (Some(START_SWITCH), Some(name)) => (Some(name.as_str()), None),
        (Some(RUNS_SWITCH), Some(name)) => (None, rest.get(3).and_then(|p| p.parse().ok()).map(|pid| (name.as_str(), pid))),
        (None, _) => (None, None),
        _ => return refused(format_args!("usage: warpine {SERVICES_SWITCH} DIR [{START_SWITCH} NAME | {STATUS_SWITCH} NAME | {RUNS_SWITCH} NAME PID]")),
    };
    services::manager::run(dir, &session, start, runs)
}

/// One notification on the host's desktop (ADR-0171), confined as the
/// desktop server that will send them: `warpine --host-notification SUMMARY
/// [BODY]`.
fn host_notification(rest: &[String]) -> i32 {
    let Some(summary) = rest.first() else { return refused(format_args!("{} needs a summary", hostbus::NOTIFY_SWITCH)) };
    sandbox::confine_process(&[], &sandbox::Session::default(), Some(sandbox::Program::DesktopServer), syscall_filter::Role::DesktopServer);
    hostbus::notify_once(summary, rest.get(1).map_or("", String::as_str))
}

/// Whether the sandbox works here (ADR-0111): confine as a program with no
/// drives would, then try to read the path. As others, by the next word:
/// `input-service`, which is granted nothing; `gpu`, a graphics process;
/// `desktop-server` and `bus-server <services dir>`; `package <session
/// dir>`, a package's process; `program <session dir>...`, one whose servers
/// the session's starter starts. `connect:<path>` connects to a socket,
/// `write:<path>` opens a file to write.
fn sandbox_check(rest: &[String]) -> i32 {
    let Some(path) = rest.first() else { return refused(format_args!("{} needs a path", sandbox::CHECK_SWITCH)) };
    let env = |name: &str| env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let policy = match (rest.get(1).map(String::as_str), rest.get(2)) {
        (Some("package"), Some(session)) => return sandbox_check_as_package(path, session, &env),
        (Some("input-service"), _) => sandbox::links_only(),
        (Some("gpu"), _) => sandbox::gpu_policy(),
        (Some("desktop-server"), Some(dir)) => sandbox::policy(&[], &server_session(Path::new(dir)), Some(sandbox::Program::DesktopServer), &env),
        (Some("bus-server"), Some(dir)) => sandbox::policy(&[], &server_session(Path::new(dir)), Some(sandbox::Program::BusServer), &env),
        (Some("program"), _) => {
            let session = sandbox::Session { own: rest[2..].iter().map(PathBuf::from).collect(), connect: Vec::new() };
            sandbox::bare_policy(&session, false, &env)
        }
        _ => sandbox::policy(&[], &sandbox::Session::default(), None, &env),
    };
    let outcome = sandbox::confine(&policy);
    let found = if let Some(pid) = path.strip_prefix("signal:") {
        if crate::may_signal(pid) { "made" } else { "denied" }
    } else if let Some(socket) = path.strip_prefix("connect:") {
        if std::os::unix::net::UnixStream::connect(socket).is_ok() { "made" } else { "denied" }
    } else if let Some(file) = path.strip_prefix("write:") {
        if std::fs::File::options().append(true).open(file).is_ok() { "made" } else { "denied" }
    } else if std::fs::read_dir(path).is_ok() || std::fs::File::open(path).is_ok() { "readable" } else { "denied" };
    println!("{outcome:?}: {found}");
    0
}

/// As a package's process, its session directory granted (ADR-0167
/// amendment); then whether what `path` says can be made:
/// - `abstract:<name>`: a connection to that abstract socket (the bus's
///   address, kept from packages by their scope);
/// - `signal:<pid>`: signal 0 to that process (kept from packages outside
///   their domain);
/// - `*.sock`: a socket bound there (as a false broker would);
/// - else a file.
fn sandbox_check_as_package(path: &str, session: &str, env: &dyn Fn(&str) -> Option<PathBuf>) -> i32 {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
    let session = sandbox::Session { own: vec![PathBuf::from(session)], connect: Vec::new() };
    let outcome = sandbox::confine(&sandbox::policy(&[], &session, Some(sandbox::Program::Package(Path::new("/"))), env));
    let made = if let Some(pid) = path.strip_prefix("signal:") {
        crate::may_signal(pid)
    } else if let Some(socket) = path.strip_prefix("connect:") {
        UnixStream::connect(socket).is_ok()
    } else if let Some(name) = path.strip_prefix("abstract:") {
        SocketAddr::from_abstract_name(name.as_bytes()).and_then(|a| UnixStream::connect_addr(&a)).is_ok()
    } else if path.ends_with(".sock") {
        UnixListener::bind(path).is_ok()
    } else {
        std::fs::File::create(path).is_ok()
    };
    println!("{outcome:?}: {}", if made { "made" } else { "denied" });
    0
}

/// Whether the system-call filter works here (ADR-0124): install the role's
/// filter, then report the kernel's view and what still runs.
fn syscall_check(rest: &[String]) -> i32 {
    use syscall_filter::Role;
    let role = match rest.first().map(String::as_str) {
        Some("guest") => Role::Guest,
        Some("desktop-server") => Role::DesktopServer,
        Some("bus-server") => Role::BusServer,
        Some("input-service") => Role::InputService,
        Some("process-keeper") => Role::ProcessKeeper,
        Some("gpu") => Role::Gpu,
        _ => return refused(format_args!("{} needs a role: guest, desktop-server, bus-server, input-service, process-keeper or gpu",
                                         syscall_filter::CHECK_SWITCH)),
    };
    println!("{:?}", syscall_filter::apply(role));
    shown(&syscall_filter::check_report())
}
