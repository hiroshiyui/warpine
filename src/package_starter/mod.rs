// SPDX-License-Identifier: GPL-3.0-or-later

//! The package starter (ADR-0200): an unconfined helper per login session
//! that starts, in their namespaces, the packages a confined Warpine
//! process starts, for which the confined child that would run them
//! without namespaces is only a relay.
//!
//! - [`hold`]: a program the host started starts the helper if none runs,
//!   before it confines itself, and keeps a connection to it while it
//!   runs, which keeps the helper alive.
//! - [`run_helper`]: `warpine --package-starter <services dir>`, listening
//!   in the services directory (packages' Landlock rules leave it out).
//! - [`hand_over`]: in the relay, the confined child started for a
//!   package: sends its command line, its passed-on variables, its
//!   inherited descriptors and the package file's descriptor, passes on
//!   the signals it gets and ends as the package ends.
//! - [`start_input`]: the desktop server's input methods (ADR-0215) are
//!   looked after outside its sandbox too.
//! - [`start_desktop`], [`start_graphics`]: the session's desktop server and a
//!   program's graphics process, which have to reach the display and the GPU,
//!   are in no program's sandbox, so that no program's sandbox needs to let
//!   them (ADR-0111 addendum 2027-01-02). Each closes its own.

pub mod request;

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::desktop::transport::{Conn, Listener};
use crate::loader::session_threads::CannotTell;
use request::{Reader, Step};

/// `warpine --package-starter <services dir>`.
pub const STARTER_SWITCH: &str = "--package-starter";
/// `off`: no helper is started or asked; packages that confined programs
/// start run without namespaces.
pub const STARTER_ENV: &str = "WARPINE_PACKAGE_STARTER";
/// The helper's socket and lock in the services directory.
pub const SOCKET_NAME: &str = "package-starter.sock";
pub const LOCK_NAME: &str = "package-starter.lock";
/// How long the helper stays with nothing held or running: long enough
/// for a program that started a package and ended to have its next
/// program take the hold, short enough that a session's (and a test's)
/// helper is gone soon after its programs.
pub const IDLE: Duration = Duration::from_secs(5);
/// How long a request may take to come whole.
const REQUEST_WAIT: Duration = Duration::from_secs(10);
/// Connections served at once: one for each program of the session that
/// runs, and the packages running. More are closed at once.
const MAX_CONNECTIONS: usize = 512;
/// The pause after a failed accept.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// The refusal when this host keeps namespaces from being made: the relay
/// then runs the package without them.
const NO_NAMESPACES: &str = "no namespaces can be made here";
/// How long a relay waits for the helper's answer.
pub const ANSWER_WAIT: Duration = Duration::from_secs(15);

/// How the relay's program shows itself, passed on from the relay with its
/// locale (`locale::LOCALE_VARS`) so that a
/// package gets its starter's, not those of the program that happened to
/// start the helper (code review 2026-12-17). They name no host path.
const SHOWN_ENV: [&str; 3] = ["WARPINE_HEADLESS", crate::desktop::client::DESKTOP_ENV, crate::gui::vio_window::SESSION_TITLE_ENV];
/// Test aids of the program that started the helper, never a package's:
/// each names a host file its policy would grant.
const NOT_PASSED_ENV: [&str; 2] = [crate::gui::gui_script::SCRIPT_ENV, crate::gui::sdl_renderer::HOST_DUMP_ENV];

/// The variables a relay passes on: those a Warpine parent gives its child
/// (its OS/2 identity, handles, session), its locale and [`SHOWN_ENV`], no other
/// setting of Warpine's own.
pub fn passed_on_vars() -> Vec<&'static str> {
    use crate::loader::{clock, config_sys, inherit, key_relay, npipe, session_threads, signals};
    let mut vars: Vec<&'static str> = crate::bus::launcher::PROCESS_ENV.into_iter()
        .filter(|v| ![crate::namespace::INSIDE_ENV, crate::bus::client::LINK_FD_ENV, LINK_FD_ENV, FROM_PACKAGE_ENV, inherit::PACKAGE_SHA256_ENV].contains(v)).collect();
    vars.extend([inherit::PACKAGE_IDENTITY_ENV, signals::DETACHED_ENV, crate::text_screen::VIO_ENV,
                 npipe::PIPE_DIR_ENV, key_relay::KBD_RELAY_ENV, key_relay::KBD_RELAY_NOECHO_ENV,
                 session_threads::THREAD_DIR_ENV, clock::CLOCK_OFFSET_ENV, config_sys::THREADS_ENV]);
    vars.extend(SHOWN_ENV);
    vars.extend(crate::loader::locale::LOCALE_VARS);
    vars
}

/// Those a relay inside a package's namespaces passes on: not whether the
/// started package has a desktop of its own (the anchor says that), nor
/// that it is an input method engine, nor folders of the package's own to
/// look for DLLs in, nor what the package itself passes on (its anchor's
/// word). A request naming one of them is refused.
pub fn passed_on_from_inside() -> Vec<&'static str> {
    use crate::loader::inherit::{BEGINLIBPATH_ENV, ENDLIBPATH_ENV};
    passed_on_vars().into_iter()
        .filter(|v| !ANCHOR_ENV.contains(v) && ![crate::input::engine::MARK_ENV, BEGINLIBPATH_ENV, ENDLIBPATH_ENV].contains(v)).collect()
}

fn wanted() -> bool {
    std::env::var_os(STARTER_ENV).is_none_or(|v| v != "off")
}

// ---------- the holder ----------

/// Start the session's helper when none runs (`dir`: the services
/// directory), and hold a connection to it for this process's life. Called
/// by a program the host started, before it confines itself.
pub fn hold(dir: &Path) {
    if !wanted() { return; }
    let conn = reach(dir);
    if conn.is_none() { log::warn!("[package starter] no helper: this program can start no desktop, no graphics process and no package in namespaces"); }
    keep(conn, dir);
}

/// Hold the session's helper if one runs: a program another one started,
/// which may outlive it and need the helper then.
pub fn join(dir: &Path) {
    if wanted() { keep(connect(dir), dir); }
}

fn keep(conn: Option<Held>, dir: &Path) {
    *HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = conn.map(|h| (h, dir.to_path_buf()));
}

/// Whether the helper this process holds starts its desktop server and its
/// graphics process.
pub fn serves() -> bool {
    HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().is_some_and(|(h, _)| h.serves)
}

/// Whether this process starts its servers itself, by the host's word alone:
/// its switches, or a file it named for this program ([`FILE_ENV`]). A helper
/// that does not answer is no reason: a program that broke out could see to
/// that, and the next one would have wide rules.
pub fn starts_servers_itself() -> bool {
    !serves() && (!wanted() || !crate::namespace::wanted() || FILE_ENV.iter().any(|v| std::env::var_os(v).is_some()))
}

/// The services directory of the helper, when it [`serves`].
fn serving() -> Option<std::path::PathBuf> {
    HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().filter(|(h, _)| h.serves).map(|(_, d)| d.clone())
}

/// A connection held, and whether the helper starts this process's servers.
struct Held { conn: Conn, serves: bool }

/// The variables of the desktop server that name files of the host. Its
/// sandbox opens them, so no program may choose one: the helper takes only
/// those it was itself started with, by the host.
const FILE_ENV: [&str; 6] = [
    crate::gui::gui_script::SCRIPT_ENV, crate::gui::sdl_renderer::HOST_DUMP_ENV, crate::desktop::client::DESKTOP_LOG_ENV,
    crate::input::client::ENGINE_ENV, crate::gui::host_fonts::HOST_FONT_DIRS_ENV, crate::gui::audio_capture::CAPTURE_ENV,
];

/// Environment block of those of `names` this process has.
fn own_block<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    let mut block = Vec::new();
    for name in names {
        let Some(value) = std::env::var_os(name) else { continue };
        block.extend_from_slice(name.as_bytes());
        block.push(b'=');
        block.extend_from_slice(value.as_bytes());
        block.push(0);
    }
    block
}

/// Whether each file `vars` names is the one this process was started with.
fn files_are_the_hosts(vars: &[(&str, &[u8])], own: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    use std::os::unix::ffi::OsStrExt;
    vars.iter().filter(|(n, _)| FILE_ENV.contains(n)).all(|(n, v)| own(n).is_some_and(|o| o.as_bytes() == *v))
}

/// A hold on the helper of `dir` if one runs. It counts once the helper has
/// answered it: one that is ending answers none.
fn connect(dir: &Path) -> Option<Held> {
    let conn = Conn::connect_named(dir, SOCKET_NAME).ok()?;
    conn.send(&request::packet(request::HOLD, &own_block(FILE_ENV)), None).ok()?;
    conn.set_recv_timeout(Some(HOLD_WAIT)).ok()?;
    let (answer, _) = conn.recv().ok()??;
    conn.set_recv_timeout(None).ok()?;
    (answer.first() == Some(&request::HOLD)).then(|| Held { conn, serves: answer[1..] == *SERVES })
}

/// A hold on the helper of `dir`, started if none runs.
fn reach(dir: &Path) -> Option<Held> {
    // Until one listens (it binds within a moment); started again while
    // an ending one still holds the lock.
    connect(dir).or_else(|| {
        let begun = Instant::now();
        let mut spawns = 0;
        while begun.elapsed() < START_WAIT {
            if begun.elapsed() >= SPAWN_AGAIN * spawns {
                spawn_helper(dir);
                spawns += 1;
            }
            std::thread::sleep(START_POLL);
            if let Some(c) = connect(dir) { return Some(c); }
        }
        None
    })
}

// ---------- from inside a package's namespaces (addendum 2026-12-25) ----------
//
// A package's process reaches no socket of the helper's. Its anchor, the
// process outside that started it, passes it a link in; every process of the
// package gets one of its own from the process that starts it, and a relay
// there asks for its connection to the helper over it. The anchor says to
// the helper what the package passes on to what it starts, so nothing from
// inside is believed about that.

/// The variable naming a package process's link to its anchor:
/// `<fd>:<parent's pid>`, as the bus link's.
pub const LINK_FD_ENV: &str = "WARPINE_START_FD";
/// Set by the helper for a package another package started from inside its
/// namespaces: never one of the starter's own ID.
pub const FROM_PACKAGE_ENV: &str = "WARPINE_STARTED_FROM_PACKAGE";
/// This process's link.
static LINK: std::sync::OnceLock<Option<Conn>> = std::sync::OnceLock::new();
/// The most links one package's processes have at once, and the most
/// packages it has running that it started.
const MAX_LINKS: usize = 256;
const MAX_RELAYS: usize = 8;

/// Take the link this process's parent passed; called once, before any
/// child is started, which must not inherit it.
pub fn take_link() {
    let _ = LINK.set(std::env::var(LINK_FD_ENV).ok().and_then(|v| crate::loader::inherit::inherited_socket(&v)).map(Conn::from_fd));
}

/// The link of a child process of this one, its other end sent to the
/// anchor; none outside a package's namespaces.
pub fn link_for_child() -> Option<OwnedFd> {
    let link = LINK.get()?.as_ref()?;
    let (theirs, ours) = Conn::pair().map_err(|e| log::warn!("[package starter] no link: {e}")).ok()?;
    link.send(&[request::LINK], Some(theirs.as_fd())).map_err(|e| log::warn!("[package starter] the anchor is gone: {e}")).ok()?;
    Some(ours.into_fd())
}

/// This relay's connection to the helper, which the anchor made and brought
/// there: no socket a package's process ever held is read by the helper.
fn relay_through_anchor() -> Option<Conn> {
    let link = LINK.get()?.as_ref()?;
    link.set_recv_timeout(Some(ANSWER_WAIT)).ok()?;
    link.send(&[request::RELAY], None).ok()?;
    match link.recv() {
        Ok(Some((p, Some(fd)))) if p == [request::RELAY] => Some(Conn::from_fd(fd)),
        other => { log::warn!("[package starter] the anchor brought no connection: {:?}", other.map(|_| ())); None }
    }
}

/// The anchor's side of its package's links.
pub struct Anchor {
    /// The services directory.
    dir: std::path::PathBuf,
    /// The restrictions the package passes on, as [`request::FOR_PACKAGE`]
    /// has them.
    passes: Vec<u8>,
    /// Links open, those of relays whose request is on its way among them.
    links: AtomicUsize,
    /// Packages started and running.
    relays: AtomicUsize,
    /// Held while a request is brought, one at a time: each takes a second
    /// of the helper's connections for that moment.
    bringing: std::sync::Mutex<()>,
}

/// One more of at most `most`.
fn take(count: &AtomicUsize, most: usize) -> bool {
    count.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < most).then_some(n + 1)).is_ok()
}

impl Anchor {
    pub fn new(dir: std::path::PathBuf, passes: Vec<(String, String)>) -> Arc<Anchor> {
        let mut block = Vec::new();
        for (name, value) in passes { block.extend_from_slice(format!("{name}={value}\0").as_bytes()); }
        Arc::new(Anchor { dir, passes: block, links: AtomicUsize::new(0), relays: AtomicUsize::new(0), bringing: std::sync::Mutex::new(()) })
    }

    /// Serve link `conn` on a thread of its own, until the last process that
    /// has the other end closed it or asked for a relay. Past the most
    /// links it closes, and that process starts no other package.
    pub fn serve(self: &Arc<Self>, conn: Conn) {
        if !take(&self.links, MAX_LINKS) { return; }
        let at = Arc::clone(self);
        let spawned = std::thread::Builder::new().name("package-link".into()).spawn(move || {
            while let Ok(Some((packet, fd))) = conn.recv() {
                match (packet.as_slice(), fd) {
                    ([request::LINK], Some(fd)) => at.serve(Conn::from_fd(fd)),
                    ([request::RELAY], None) => {
                        let brought = at.bring(&conn);
                        at.links.fetch_sub(1, Ordering::AcqRel);
                        // The helper holds its end while the package runs.
                        if let Some(helper) = brought { while let Ok(Some(_)) = helper.recv() {} at.relays.fetch_sub(1, Ordering::AcqRel); }
                        return;
                    }
                    _ => break,
                }
            }
            at.links.fetch_sub(1, Ordering::AcqRel);
        });
        if spawned.is_err() { self.links.fetch_sub(1, Ordering::AcqRel); }
    }

    /// Bring a connection of the relay at the other end of `link` to the
    /// helper, started if none runs. This one's own connection there, kept
    /// while the package runs: it holds the helper too.
    fn bring(&self, link: &Conn) -> Option<Conn> {
        if !wanted() { return None; }
        if !take(&self.relays, MAX_RELAYS) { log::warn!("[package starter] the package has {MAX_RELAYS} others running that it started"); return None; }
        let brought = || -> std::io::Result<Conn> {
            let _one = self.bringing.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let _hold = reach(&self.dir).ok_or_else(|| std::io::Error::other("no helper"))?;
            let (theirs, ours) = Conn::pair()?;
            let helper = Conn::connect_named(&self.dir, SOCKET_NAME)?;
            helper.send(&request::packet(request::FOR_PACKAGE, &self.passes), Some(ours.as_fd()))?;
            helper.set_recv_timeout(Some(HOLD_WAIT))?;
            match helper.recv()? {
                Some((p, _)) if p.first() == Some(&request::FOR_PACKAGE) => {}
                other => return Err(std::io::Error::other(format!("refused: {}", other.map_or(String::new(), |(p, _)| String::from_utf8_lossy(&p).into_owned())))),
            }
            helper.set_recv_timeout(None)?;
            // A package's end, which it may have filled: not waited for.
            if !link.try_send_with(&[request::RELAY], Some(theirs.as_fd()))? { return Err(std::io::Error::other("the link is full")); }
            Ok(helper)
        }();
        if brought.is_err() { self.relays.fetch_sub(1, Ordering::AcqRel); }
        brought.map_err(|e| log::warn!("[package starter] a package's request not taken: {e}")).ok()
    }

    /// The package's first process ended: wait a little for one it started
    /// and left (`CMD /C START X.WAP`) to have its request brought, as after
    /// this process nobody brings it.
    pub fn finish(&self) {
        let begun = Instant::now();
        while self.links.load(Ordering::Acquire) > 0 && begun.elapsed() < LINGER { std::thread::sleep(START_POLL); }
    }
}

/// How long an anchor waits for its package's processes that go on without
/// its first.
const LINGER: Duration = Duration::from_secs(2);

/// Ask the helper of the services directory `dir` to start the input
/// methods' launcher (ADR-0215) with `link`, for engine `id` alone or, if
/// that is empty, for those the user chose. False without a helper, or when
/// it refuses.
pub fn start_input(dir: &Path, id: &str, link: std::os::fd::BorrowedFd) -> bool {
    if !wanted() { return false; }
    let Ok(conn) = Conn::connect_named(dir, SOCKET_NAME) else { return false };
    conn.send(&request::packet(request::INPUT, id.as_bytes()), Some(link)).is_ok()
        && conn.set_recv_timeout(Some(HOLD_WAIT)).is_ok()
        && matches!(conn.recv(), Ok(Some((p, _))) if matches!(request::answer(&p), Some((request::STARTED, _))))
}

/// Ask the helper of the services directory `dir` to start the process
/// keeper (ADR-0231) with `link`, for the session with thread directory
/// `threads`. False without a helper; one that refuses closes the link.
pub fn start_keeper(dir: &Path, threads: &Path, link: std::os::fd::BorrowedFd) -> bool {
    use std::os::unix::ffi::OsStrExt;
    if !wanted() { return false; }
    let Ok(conn) = Conn::connect_named(dir, SOCKET_NAME) else { return false };
    conn.send(&request::packet(request::KEEPER, threads.as_os_str().as_bytes()), Some(link)).is_ok()
        && conn.set_recv_timeout(Some(HOLD_WAIT)).is_ok()
        && matches!(conn.recv(), Ok(Some((p, _))) if matches!(request::answer(&p), Some((request::STARTED, _))))
}

/// Ask this process's helper to start the session's desktop server with
/// `colors`, its saved system colours. Its process ID; `None` when it does
/// not serve this process, or refuses.
pub fn start_desktop(colors: Option<&str>) -> Option<u32> {
    let dir = serving()?;
    let mut block = own_block(desktop_vars().into_iter().filter(|v| *v != crate::desktop::client::DESKTOP_COLORS_ENV
                                                                  && *v != crate::loader::session_threads::THREAD_DIR_ENV));
    for (name, value) in [(crate::desktop::client::DESKTOP_COLORS_ENV, colors.map(str::to_owned)),
                          (crate::loader::session_threads::THREAD_DIR_ENV,
                           crate::loader::session_threads::SessionDir::named_by_env().0.path().to_str().map(str::to_owned))] {
        if let Some(value) = value { block.extend_from_slice(format!("{name}={value}\0").as_bytes()); }
    }
    asked(&Conn::connect_named(&dir, SOCKET_NAME).ok()?, &request::packet(request::DESKTOP, &block), None)
}

/// Ask this process's helper to start a graphics process with `link`. Its
/// process ID, as [`start_desktop`]'s.
pub fn start_graphics(link: std::os::fd::BorrowedFd) -> Option<u32> {
    asked(&Conn::connect_named(&serving()?, SOCKET_NAME).ok()?, &[request::GRAPHICS], Some(link))
}

/// Ask this process's helper to start the message bus of `dir`, whose address
/// is written there, with its launcher. False when it did not.
pub fn start_bus(dir: &Path) -> bool {
    serving().is_some_and(|d| d == dir) && Conn::connect_named(dir, SOCKET_NAME).is_ok_and(|c| asked(&c, &[request::BUS], None).is_some())
}

/// The process started for `packet`, sent on `conn`.
fn asked(conn: &Conn, packet: &[u8], link: Option<std::os::fd::BorrowedFd>) -> Option<u32> {
    conn.send(packet, link).ok()?;
    conn.set_recv_timeout(Some(HOLD_WAIT)).ok()?;
    let (said, _) = conn.recv().ok()??;
    match request::answer(&said) {
        Some((request::STARTED, pid)) => u32::try_from(pid).ok(),
        _ => { log::warn!("[package starter] refused: {}", String::from_utf8_lossy(&said)); None }
    }
}

/// What the desktop server takes from the program that has it started: the
/// settings that are plain values, the session's locale, and the files the
/// host named ([`FILE_ENV`]).
fn desktop_vars() -> Vec<&'static str> {
    use crate::settings::table::{Kind, SETTINGS};
    let plain = |k: Kind| !matches!(k, Kind::Directories | Kind::Path | Kind::PackageId | Kind::Debugger);
    let mut vars: Vec<&'static str> = SETTINGS.iter().filter(|s| plain(s.kind) && !s.is_run_protection()).flat_map(|s| s.variables()).collect();
    vars.extend(crate::loader::locale::LOCALE_VARS);
    vars.extend(FILE_ENV);
    vars.extend(DISPLAY_ENV);
    vars.extend([crate::desktop::client::DESKTOP_COLORS_ENV, crate::loader::session_threads::THREAD_DIR_ENV]);
    vars.sort_unstable();
    vars.dedup();
    vars
}

/// Where the display is: taken from a program only by a helper that was
/// started without one (from a remote login, say).
const DISPLAY_ENV: [&str; 3] = ["WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY"];

/// Whether `value` is a display on this host by its usual name (Wayland's by
/// its socket in the runtime directory, X11's `:0`), or the X authority file
/// in a directory where login managers put it.
fn is_a_display(name: &str, value: &[u8], runtime: &Path, home: Option<&Path>) -> bool {
    let Ok(text) = std::str::from_utf8(value) else { return false };
    match name {
        "WAYLAND_DISPLAY" => !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "DISPLAY" => text.strip_prefix(':').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'.')),
        "XAUTHORITY" => {
            let file = Path::new(text);
            let named = file.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().contains("auth"));
            named && file.parent().is_some_and(|d| d == runtime || d == std::env::temp_dir() || Some(d) == home)
        }
        _ => false,
    }
}

/// This process's hold on the helper.
static HELD: Mutex<Option<(Held, std::path::PathBuf)>> = Mutex::new(None);
/// The pause between two looks for a helper that is starting: every
/// session's first program waits for it (it listens after about 15 ms), so
/// as short as the desktop server's and the broker's.
const START_POLL: Duration = Duration::from_millis(10);
/// How long the helper is waited for before it is given up, and how long
/// before another is started.
const START_WAIT: Duration = Duration::from_secs(10);
const SPAWN_AGAIN: Duration = Duration::from_millis(500);
/// How long a holder waits for the helper's answer.
const HOLD_WAIT: Duration = Duration::from_secs(2);

/// This process ends: let go of the helper, and wait while it ends, if
/// this was its last hold, so its files are gone with this process. With
/// `children` still running (`CMD /C START X.WAP`), one of which may be
/// about to ask it for a package, the helper ends by its idle rule instead
/// (code review 2026-12-17: the package then ran without namespaces).
pub fn release(children: bool) {
    let Some((Held { conn, .. }, dir)) = HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() else { return };
    if children { return; }
    if conn.send(&request::packet(request::RELEASE, b""), None).is_ok() && conn.set_recv_timeout(Some(HOLD_WAIT)).is_ok()
        && let Ok(Some((answer, _))) = conn.recv() && answer == request::packet(request::RELEASE, ENDED) {
        // It ended with its files gone: the services directory goes too
        // when nothing else is in it (a failure is harmless).
        crate::loader::npipe::remove_services_dir(&dir);
    }
}

/// `RELEASE`'s answer when the helper ends with it.
const ENDED: &[u8] = b"ended";
/// `HOLD`'s answer when the helper starts the holder's servers.
const SERVES: &[u8] = b"serves";

fn spawn_helper(dir: &Path) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = std::process::Command::new(exe);
    for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
    cmd.env_remove(crate::namespace::STARTED_CONFINED_ENV);
    crate::settings::start::without_run_only(&mut cmd);
    cmd.arg(STARTER_SWITCH).arg(dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    // It outlives this program: a pipe kept open would hold up whoever
    // reads it to its end, `$(warpine a.exe 2>&1)` (code review 2026-12-17).
    if !std::io::IsTerminal::is_terminal(&std::io::stderr()) { cmd.stderr(std::process::Stdio::null()); }
    // Its own process group: the terminal's Ctrl+C is not its.
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    match cmd.spawn() {
        Ok(mut child) => { let _ = std::thread::Builder::new().name("starter-reaper".into()).spawn(move || { let _ = child.wait(); }); }
        Err(e) => log::warn!("[package starter] the helper did not start: {e}"),
    }
}

// ---------- the helper ----------

/// Variables, each a name and its value.
type Vars = Vec<(String, Vec<u8>)>;

/// What keeps the helper alive: connections held and packages running.
struct Life {
    state: Mutex<LifeState>,
    /// The socket and lock, removed as it ends.
    files: [std::path::PathBuf; 2],
}

struct LifeState {
    busy: usize,
    last: Instant,
    /// It is ending: no connection is taken any more.
    ending: bool,
}

impl Life {
    fn lock(&self) -> std::sync::MutexGuard<'_, LifeState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// A connection taken; false once it is ending, or with
    /// [`MAX_CONNECTIONS`] taken.
    fn enter(&self) -> bool {
        let mut s = self.lock();
        let taken = !s.ending && s.busy < MAX_CONNECTIONS;
        if taken { s.busy += 1; }
        taken
    }
    fn leave(&self) {
        let mut s = self.lock();
        s.last = Instant::now();
        s.busy = s.busy.saturating_sub(1);
    }
    /// End now if only `held` connections keep it (0 for the idle check,
    /// 1 for a holder that releases): its files removed while it still
    /// holds the lock, so a new helper starts only after.
    fn end_if_idle(&self, held: usize, after: Duration) -> bool {
        let mut s = self.lock();
        if s.ending || s.busy != held || s.last.elapsed() < after { return false; }
        s.ending = true;
        for f in &self.files { let _ = std::fs::remove_file(f); }
        true
    }
}

/// `warpine --package-starter <dir>`: serve until nothing has been held or
/// running for [`IDLE`]. Its exit code: 0, or 1 when it cannot listen.
pub fn run_helper(dir: &Path) -> i32 {
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(lock) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW).open(dir.join(LOCK_NAME)) else { return 1 };
    // SAFETY: flock on a descriptor this function owns.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 { return 0; }
    // Requests hold descriptors until they start: as many as the host allows.
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: getrlimit / setrlimit on a struct owned here.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            limit.rlim_cur = limit.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
    let listener = match Listener::bind_named(dir, SOCKET_NAME) {
        Ok(l) => l,
        Err(e) => { log::warn!("[package starter] cannot listen: {e}"); return 1; }
    };
    let life = Arc::new(Life {
        state: Mutex::new(LifeState { busy: 0, last: Instant::now(), ending: false }),
        files: [dir.join(SOCKET_NAME), dir.join(LOCK_NAME)],
    });
    {
        let life = Arc::clone(&life);
        let _ = std::thread::Builder::new().name("starter-idle".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            if life.end_if_idle(0, IDLE) { std::process::exit(0); }
        });
    }
    let own = crate::desktop::transport::own_uid();
    loop {
        let conn = match listener.accept() {
            Ok(c) => c,
            // Out of descriptors, say: not a busy loop.
            Err(_) => { std::thread::sleep(ACCEPT_BACKOFF); continue; }
        };
        if conn.peer_uid().ok() != Some(own) { continue; }
        // A package's process reaches the socket too (its namespace holds
        // the services directory, for the desktop server's): it would get
        // a package with other grants started outside its own (code review
        // 2026-12-17).
        if !outside_packages(&conn) {
            log::warn!("[package starter] refused: a peer in another mount namespace");
            continue;
        }
        if !life.enter() {
            // Told, so the relay says why it runs without namespaces.
            refuse(&conn, "too many requests at once, or the starter is ending");
            continue;
        }
        let spawned = std::thread::Builder::new().name("starter-request".into()).spawn({
            let (life, dir) = (Arc::clone(&life), dir.to_path_buf());
            move || { serve(&conn, &life, &dir); life.leave(); }
        });
        if spawned.is_err() { life.leave(); }
    }
}

/// Whether the process at the other end is in this helper's own mount
/// namespace, so in no package's. One that cannot be looked at, or has
/// ended, is not.
fn outside_packages(conn: &Conn) -> bool {
    use crate::bus::server::namespace_of;
    let Ok(pid) = conn.peer_pid() else { return false };
    let peer = match conn.peer_pidfd() {
        Ok(fd) => Some(fd),
        // A kernel before 6.5: its process ID alone.
        Err(e) if e.raw_os_error() == Some(libc::ENOPROTOOPT) => None,
        Err(_) => return false,
    };
    let theirs = namespace_of(pid);
    // Looked at while the peer still ran, so `pid` was no other's.
    if peer.is_some_and(|fd| ended(&fd)) { return false; }
    theirs.is_some() && theirs == namespace_of(std::process::id())
}

/// Whether the process of `pidfd` has ended (it is readable then).
fn ended(pidfd: &OwnedFd) -> bool {
    let mut p = libc::pollfd { fd: pidfd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: poll on one valid pollfd, without waiting.
    unsafe { libc::poll(&mut p, 1, 0) != 0 }
}

/// One connection: a hold, or a request carried out.
fn serve(conn: &Conn, life: &Life, dir: &Path) { serve_for(conn, life, dir, None); }

/// [`serve`], for the package whose restrictions are `package_passes` when a
/// package's anchor brought the connection: a request alone, then.
fn serve_for(conn: &Conn, life: &Life, dir: &Path, package_passes: Option<Vars>) {
    let inside = package_passes.is_some();
    // A request comes whole within this, however many packets it has; a
    // hold then waits without it.
    let begun = Instant::now();
    let allowed = if inside { passed_on_from_inside() } else { passed_on_vars() };
    let mut reader = Reader::new(&allowed);
    let mut fds: Vec<(u32, OwnedFd)> = Vec::new();
    let mut package = None;
    let request = loop {
        let left = REQUEST_WAIT.saturating_sub(begun.elapsed());
        if left.is_zero() || conn.set_recv_timeout(Some(left)).is_err() { return; }
        let (packet, fd) = match conn.recv() {
            Ok(Some(p)) => p,
            _ => return,
        };
        if packet.first() == Some(&request::HOLD) && fds.is_empty() && package.is_none() && !inside {
            // Held until the holder ends: it says so (`RELEASE`), or its
            // connection closes.
            let serves = request::block(&packet[1..], &FILE_ENV).is_some_and(|files| files_are_the_hosts(&files, &|n| std::env::var_os(n)));
            if conn.send(&request::packet(request::HOLD, if serves { SERVES } else { b"" }), None).is_err() || conn.set_recv_timeout(None).is_err() { return; }
            while let Ok(Some((p, _))) = conn.recv() {
                if p.first() != Some(&request::RELEASE) { continue; }
                // The last hold, nothing running: end with it.
                let ending = life.end_if_idle(1, Duration::ZERO);
                let _ = conn.send(&request::packet(request::RELEASE, if ending { ENDED } else { b"" }), None);
                if ending { std::process::exit(0); }
                return;
            }
            return;
        }
        if packet.first() == Some(&request::FOR_PACKAGE) && fds.is_empty() && package.is_none() && !inside {
            match for_package(conn, dir, &packet, fd) {
                Ok((relay, passes)) => {
                    if !take(&FOR_PACKAGES, MAX_FOR_PACKAGES) { refuse(conn, "too many packages started by packages"); return; }
                    // Its anchor holds the other end until this returns.
                    let _ = conn.send(&request::packet(request::FOR_PACKAGE, b""), None);
                    serve_for(&relay, life, dir, Some(passes));
                    FOR_PACKAGES.fetch_sub(1, Ordering::AcqRel);
                }
                Err(why) => refuse(conn, &why),
            }
            return;
        }
        if packet.first() == Some(&request::INPUT) && fds.is_empty() && package.is_none() && !inside {
            match launch_input(conn, dir, &packet, fd) {
                Ok(pid) => { let _ = conn.send(&request::packet(request::STARTED, &pid.to_le_bytes()), None); }
                Err(why) => refuse(conn, &why),
            }
            return;
        }
        if packet.first() == Some(&request::KEEPER) && fds.is_empty() && package.is_none() && !inside {
            match launch_keeper(conn, dir, &packet, fd) {
                Ok(pid) => { let _ = conn.send(&request::packet(request::STARTED, &pid.to_le_bytes()), None); }
                Err(why) => refuse(conn, &why),
            }
            return;
        }
        if let Some(&kind @ (request::DESKTOP | request::GRAPHICS | request::BUS)) = packet.first() && fds.is_empty() && package.is_none() && !inside {
            let started = match kind {
                request::DESKTOP => launch_desktop(conn, dir, &packet, fd),
                request::GRAPHICS => launch_graphics(conn, dir, &packet, fd),
                _ => launch_bus(conn, dir, &packet, fd),
            };
            match started {
                Ok(pid) => { let _ = conn.send(&request::packet(request::STARTED, &pid.to_le_bytes()), None); }
                Err(why) => refuse(conn, &why),
            }
            return;
        }
        match reader.push(&packet, fd.is_some()) {
            Ok(Step::More(None)) => {}
            Ok(Step::More(Some(u32::MAX))) => package = fd,
            Ok(Step::More(Some(target))) => if let Some(fd) = fd { fds.push((target, fd)) },
            Ok(Step::Done(r)) => break r,
            Err(why) => { refuse(conn, why); return; }
        }
    };
    let mut request = request;
    match package_passes {
        Some(passes) => hold_to(&mut request, passes),
        None => if let Err(why) = keep_package_restrictions(conn, dir, &mut request) { refuse(conn, &why); return; }
    }
    match start(dir, &request, fds, package, inside) {
        Ok((child, handle, report)) => run(conn, child, handle, report),
        Err(why) => refuse(conn, &why),
    }
}

/// Requests of packages served at once, few beside [`MAX_CONNECTIONS`]: the
/// programs outside them need theirs.
const MAX_FOR_PACKAGES: usize = 32;
static FOR_PACKAGES: AtomicUsize = AtomicUsize::new(0);

/// A package's request its anchor brought: the relay's connection and what
/// the package passes on. Only from a process outside every package, and
/// only with the folders kept from the package's guest, by which the
/// started package is known as started by it.
fn for_package(conn: &Conn, dir: &Path, packet: &[u8], relay: Option<OwnedFd>) -> Result<(Conn, Vars), String> {
    let relay = relay.ok_or("no relay's connection")?;
    let pid = conn.peer_pid().map_err(|e| e.to_string())?;
    let guarded = guarded_dirs(dir, &request::Request::default());
    let package = |p: u32| package_among(&guarded, p);
    if ancestry(pid, std::process::id(), &crate::loader::session_threads::proc_parent, &package) != Ancestry::Outside {
        return Err("a package's process speaks for a package".into());
    }
    let passes = vars_of(&packet[1..], &ANCHOR_ENV);
    if !passes.iter().any(|(n, v)| n == crate::loader::inherit::GUEST_READ_ONLY_ENV && !v.is_empty()) {
        return Err("a package's request without its restrictions".into());
    }
    Ok((Conn::from_fd(relay), passes))
}

/// The most input launchers at once: a session's desktop has one, and the
/// next may start before that has ended.
const MAX_INPUT_LAUNCHERS: usize = 4;
static INPUT_LAUNCHERS: AtomicUsize = AtomicUsize::new(0);
/// The most process keepers at once, and those running.
const MAX_KEEPERS: usize = MAX_INPUT_LAUNCHERS;
static KEEPERS: AtomicUsize = AtomicUsize::new(0);

/// Start the input methods' launcher (ADR-0215 addendum 2026-12-25), which
/// a desktop server inside a program's sandbox asks for: the launcher has to
/// read the user's choice and the engines' packages, and to delete what an
/// engine learned, which no program may. It gets the link and an engine's
/// ID, no path and no variable, and starts installed engines only. It ends
/// with the desktop server, whose link then ends. Its process ID.
fn launch_input(conn: &Conn, dir: &Path, packet: &[u8], link: Option<OwnedFd>) -> Result<u32, String> {
    let id = request::input_engine(packet).filter(|id| id.is_empty() || crate::wap::manifest::check_id(id).is_ok()).ok_or("no engine's ID")?;
    let link = link.ok_or("no link for the input methods")?;
    not_from_a_package(conn, dir).map_err(|()| "a package asks for the input methods")?;
    let mut args = vec![crate::input::launcher::LAUNCHER_SWITCH.into(), dir.as_os_str().to_owned()];
    args.extend((!id.is_empty()).then(|| id.into()));
    launch_own(&INPUT_LAUNCHERS, MAX_INPUT_LAUNCHERS, &args, |cmd| { cmd.stdin(link); Ok(()) })
}

/// Start the process keeper (ADR-0231), which a desktop server inside a
/// program's sandbox asks for: Landlock would let one it starts look at no
/// other program. It gets the link and the session's thread directory, and
/// ends with the desktop server. What it ends for its link is a program of
/// this user's session, which any process outside packages could end by itself.
fn launch_keeper(conn: &Conn, dir: &Path, packet: &[u8], link: Option<OwnedFd>) -> Result<u32, String> {
    use std::os::unix::ffi::OsStrExt;
    let link = link.ok_or("no link for the process keeper")?;
    not_from_a_package(conn, dir).map_err(|()| "a package asks for the process keeper")?;
    let threads = Path::new(std::ffi::OsStr::from_bytes(&packet[1..]));
    if !is_thread_dir(threads) { return Err("no thread directory of this user".into()); }
    launch_own(&KEEPERS, MAX_KEEPERS, &[crate::keeper::KEEPER_SWITCH.into(), dir.into(), threads.into()], |cmd| { cmd.stdin(link); Ok(()) })
}

/// The most desktop servers at once (one may end as the next starts), and
/// those running.
const MAX_DESKTOPS: usize = MAX_INPUT_LAUNCHERS;
static DESKTOPS: AtomicUsize = AtomicUsize::new(0);
/// The most graphics processes at once, and those running.
const MAX_GRAPHICS: usize = 64;
static GRAPHICS: AtomicUsize = AtomicUsize::new(0);
/// The processes of a message bus (the broker and its launcher), the most of
/// them at once, and those running.
const BUS_PROCESSES: usize = 2;
const MAX_BUSES: usize = BUS_PROCESSES * MAX_DESKTOPS;
static BUSES: AtomicUsize = AtomicUsize::new(0);

/// Start the session's message bus at the address in `dir`, and its launcher,
/// whose programs so are held by their own rules and by no other program's.
fn launch_bus(conn: &Conn, dir: &Path, packet: &[u8], fd: Option<OwnedFd>) -> Result<u32, String> {
    if packet.len() != 1 || fd.is_some() { return Err("the message bus takes nothing".into()); }
    not_from_a_package(conn, dir).map_err(|()| "a package asks for the message bus")?;
    let address = crate::bus::client::ADDRESS.read(dir).map_err(|e| e.to_string())?;
    if Conn::connect_abstract(&address).is_ok() { return Err("it runs already".into()); }
    if BUSES.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n + BUS_PROCESSES <= MAX_BUSES).then_some(n + BUS_PROCESSES)).is_err() {
        return Err("too many of them".into());
    }
    let children = crate::bus::client::spawn_broker(dir, &address, false);
    BUSES.fetch_sub(BUS_PROCESSES - children.as_ref().map_or(0, Vec::len), Ordering::AcqRel);
    let children = children.map_err(|e| e.to_string())?;
    let pid = children[0].id();
    for mut child in children {
        let _ = std::thread::Builder::new().name("bus-reaper".into()).spawn(move || {
            let _ = child.wait();
            BUSES.fetch_sub(1, Ordering::AcqRel);
        });
    }
    Ok(pid)
}

/// Start the session's desktop server, for a program in whose sandbox it
/// would reach no display. It takes the program's settings, this session's
/// thread directory, and no file but the host's ([`FILE_ENV`]).
fn launch_desktop(conn: &Conn, dir: &Path, packet: &[u8], fd: Option<OwnedFd>) -> Result<u32, String> {
    use std::os::unix::ffi::OsStrExt;
    use std::process::Stdio;
    if fd.is_some() { return Err("the desktop server takes no descriptor".into()); }
    let allowed = desktop_vars();
    let vars = request::block(&packet[1..], &allowed).ok_or("a variable the desktop server does not take")?;
    not_from_a_package(conn, dir).map_err(|()| "a package asks for the desktop server")?;
    if !files_are_the_hosts(&vars, &|n| std::env::var_os(n)) { return Err("a file the host did not name".into()); }
    let value = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| std::ffi::OsStr::from_bytes(v));
    let threads = value(crate::loader::session_threads::THREAD_DIR_ENV).map(Path::new);
    if !threads.is_some_and(|t| is_this_sessions(t, dir)) { return Err("a thread directory not of this session".into()); }
    let have_display = ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|v| std::env::var_os(v).is_some());
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let (runtime, home) = (crate::sandbox::runtime_dir(&env), env("HOME"));
    let log = value(crate::desktop::client::DESKTOP_LOG_ENV);
    launch_own(&DESKTOPS, MAX_DESKTOPS, &[crate::desktop::client::SERVER_SWITCH.into(), dir.into()], |cmd| {
        for name in &allowed { if !DISPLAY_ENV.contains(name) { cmd.env_remove(name); } }
        for (name, v) in &vars {
            if DISPLAY_ENV.contains(name) && (have_display || !is_a_display(name, v, &runtime, home.as_deref())) { continue; }
            cmd.env(name, std::ffi::OsStr::from_bytes(v));
        }
        cmd.stdin(Stdio::null());
        cmd.stderr(match log {
            Some(file) => open_log(Path::new(file)).map_or_else(|e| { log::warn!("[package starter] no desktop log: {e}"); Stdio::null() }, Stdio::from),
            None => Stdio::null(),
        });
        Ok(())
    })
}

/// The desktop server's log to append to. Programs may write its directory,
/// so what lies there is no way to another file, and not waited for.
fn open_log(file: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let log = std::fs::File::options().create(true).append(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file)?;
    if log.metadata()?.is_file() { Ok(log) } else { Err(std::io::Error::other("no regular file")) }
}

/// Start a program's graphics process (ADR-0217) with the link it brought.
fn launch_graphics(conn: &Conn, dir: &Path, packet: &[u8], link: Option<OwnedFd>) -> Result<u32, String> {
    let link = link.filter(|_| packet.len() == 1).ok_or("no link for the graphics process")?;
    not_from_a_package(conn, dir).map_err(|()| "a package asks for a graphics process")?;
    launch_own(&GRAPHICS, MAX_GRAPHICS, &[crate::gpu::SERVER_SWITCH.into()], |cmd| {
        crate::gpu::client::prepare(cmd);
        cmd.stdin(link);
        Ok(())
    })
}

/// Whether the process at the other end is outside every package, those run
/// without namespaces too.
fn not_from_a_package(conn: &Conn, dir: &Path) -> Result<(), ()> {
    use crate::loader::session_threads;
    let pid = conn.peer_pid().map_err(|_| ())?;
    let guarded = guarded_dirs(dir, &request::Request::default());
    let package = |p: u32| package_among(&guarded, p);
    let outside = ancestry(pid, std::process::id(), &session_threads::proc_parent, &package) == Ancestry::Outside;
    // Looked at while the peer still ran: one that has ended has no parent.
    let gone = conn.peer_pidfd().is_ok_and(|fd| ended(&fd));
    if outside && !gone { Ok(()) } else { Err(()) }
}

/// Start one of Warpine's own processes with `args`, its standard input and
/// what else it needs set by `with`, unless `most` of `running` run. Its
/// process ID.
fn launch_own(running: &'static AtomicUsize, most: usize, args: &[std::ffi::OsString],
              with: impl FnOnce(&mut std::process::Command) -> std::io::Result<()>) -> Result<u32, String> {
    let count = |n: usize| (n < most).then_some(n + 1);
    if running.try_update(Ordering::AcqRel, Ordering::Acquire, count).is_err() { return Err("too many of them".into()); }
    let over = || { running.fetch_sub(1, Ordering::AcqRel); };
    let started = std::env::current_exe().and_then(|exe| {
        let mut cmd = std::process::Command::new(exe);
        for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
        for var in NOT_PASSED_ENV { cmd.env_remove(var); }
        cmd.env_remove(crate::namespace::STARTED_CONFINED_ENV);
        cmd.args(args).stdout(std::process::Stdio::null());
        with(&mut cmd)?;
        cmd.spawn()
    });
    let mut child = started.map_err(|e| { over(); e.to_string() })?;
    let pid = child.id();
    // The helper may end before it: it is no package, and holds nothing.
    let _ = std::thread::Builder::new().name("own-reaper".into()).spawn(move || {
        let _ = child.wait();
        running.fetch_sub(1, Ordering::AcqRel);
    });
    Ok(pid)
}

/// The restrictions a package's process passes to every process it starts
/// (ADR-0165 step 6): kept from the requester's own start, never the
/// request's word.
const RESTRICTION_ENV: [&str; 5] = crate::loader::inherit::RESTRICTIONS;
/// What a package's anchor says of the packages it starts: those, and
/// whether the session's programs have the desktop to themselves.
const ANCHOR_ENV: [&str; 6] = [RESTRICTION_ENV[0], RESTRICTION_ENV[1], RESTRICTION_ENV[2], RESTRICTION_ENV[3], RESTRICTION_ENV[4], crate::desktop::client::DESKTOP_ENV];
/// Whether `threads` is a thread directory of the session whose services
/// directory is `dir`: named as Warpine names them, beside its pipes or in
/// the runtime directory, or the one the host started this helper with. The
/// desktop server gets it whole.
fn is_this_sessions(threads: &Path, dir: &Path) -> bool {
    if std::env::var_os(crate::loader::session_threads::THREAD_DIR_ENV).is_some_and(|own| own == threads.as_os_str()) { return true; }
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let pipes = crate::loader::npipe::session_of_services_dir(dir);
    let places = [pipes.as_deref().and_then(Path::parent).map(Path::to_path_buf), Some(crate::sandbox::runtime_dir(&env))];
    places.iter().flatten().any(|p| threads.parent() == Some(p)) && is_thread_dir(threads)
}

/// The most ancestors looked at for a package's process.
const MAX_ANCESTRY: usize = 64;
/// The most bytes of a process's environment read.
const MAX_ENVIRON_BYTES: u64 = 1024 * 1024;

/// Where a requester stands to packages run without namespaces (in their
/// namespaces it is refused before: [`outside_packages`]).
#[derive(Debug, PartialEq, Eq)]
enum Ancestry {
    /// Neither it nor a process above it is a package's.
    Outside,
    /// It is a package's own process: a relay never is (it hands over
    /// before writing its record), so this is a request forged from inside
    /// the package.
    Package(String),
    /// A process above it is package `.0`'s: it was started from there.
    StartedBy(String),
}

/// The package whose record in one of `guarded` names process `pid`. One
/// that cannot be told is taken as a package's: nothing is let through for
/// want of a descriptor (ADR-0244).
fn package_among(guarded: &[std::path::PathBuf], pid: u32) -> Option<String> {
    use crate::loader::session_threads::{package_of, proc_life};
    guarded.iter().find_map(|g| package_of(g, pid, &proc_life).unwrap_or_else(|_| Some(UNTOLD.into())))
}

/// A package that cannot be told.
const UNTOLD: &str = "?";

/// The ancestry of process `pid`: `parent` gives a process's parent,
/// `package` the package a process's record names. Walked up to the
/// helper's own process or the first without a parent, at most
/// [`MAX_ANCESTRY`] steps.
fn ancestry(pid: u32, own: u32, parent: &dyn Fn(u32) -> Result<Option<u32>, CannotTell>, package: &dyn Fn(u32) -> Option<String>) -> Ancestry {
    if let Some(p) = package(pid) { return Ancestry::Package(p); }
    let mut at = pid;
    for _ in 0..MAX_ANCESTRY {
        match parent(at) {
            Ok(Some(p)) if p > 1 && p != own && p != at => at = p,
            Ok(_) => return Ancestry::Outside,
            Err(CannotTell) => return Ancestry::StartedBy(UNTOLD.into()),
        }
        if let Some(p) = package(at) { return Ancestry::StartedBy(p); }
    }
    // Deeper than any start chain Warpine makes: taken as a package's.
    Ancestry::StartedBy(UNTOLD.into())
}

/// The guarded directories whose package records name the session's
/// packages: those of every thread directory of this user there, a private
/// session's too, and the request's own (held to the session already,
/// [`session_vars`]).
fn guarded_dirs(dir: &Path, req: &request::Request) -> Vec<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    use crate::loader::{npipe, session_threads};
    let Some(pipes) = npipe::session_of_services_dir(dir) else { return Vec::new() };
    let Some(parent) = pipes.parent() else { return Vec::new() };
    let mut out: Vec<_> = session_threads::own_sessions(parent).iter().map(|d| session_threads::guarded_of_session(d)).collect();
    if let Some((_, v)) = req.vars.iter().find(|(n, _)| n == session_threads::THREAD_DIR_ENV) {
        let g = session_threads::guarded_of_session(Path::new(std::ffi::OsStr::from_bytes(v)));
        if !out.contains(&g) { out.push(g); }
    }
    out
}

/// The variables of `names` in environment block `environ` (`NAME=value`
/// entries, NUL-separated).
fn vars_of(environ: &[u8], names: &[&str]) -> Vars {
    environ.split(|&b| b == 0).filter_map(|e| {
        let eq = e.iter().position(|&b| b == b'=')?;
        let name = std::str::from_utf8(&e[..eq]).ok()?;
        names.contains(&name).then(|| (name.to_owned(), e[eq + 1..].to_vec()))
    }).collect()
}

/// A request from a process a package run without namespaces started keeps
/// that package's restrictions: those the process itself was started with,
/// read from `/proc`, in place of whatever the request says. A request from
/// a package's own process is refused (round nine K2, ADR-0200 addendum).
fn keep_package_restrictions(conn: &Conn, dir: &Path, req: &mut request::Request) -> Result<(), String> {
    use crate::loader::session_threads;
    let pid = conn.peer_pid().map_err(|e| e.to_string())?;
    let guarded = guarded_dirs(dir, req);
    let package = |p: u32| package_among(&guarded, p);
    match ancestry(pid, std::process::id(), &session_threads::proc_parent, &package) {
        Ancestry::Outside => Ok(()),
        Ancestry::Package(p) => Err(format!("a request from package {p}'s own process")),
        Ancestry::StartedBy(p) => {
            use std::io::Read;
            let mut environ = Vec::new();
            std::fs::File::open(format!("/proc/{pid}/environ"))
                .and_then(|f| f.take(MAX_ENVIRON_BYTES).read_to_end(&mut environ))
                .map_err(|e| format!("started from package {p}, its restrictions unreadable: {e}"))?;
            // Read while it still ran, so `pid` was no other's.
            if conn.peer_pidfd().is_ok_and(|fd| ended(&fd)) { return Err("the requester ended".into()); }
            let kept = vars_of(&environ, &RESTRICTION_ENV);
            log::info!("[package starter] a request started from package {p}: its restrictions {:?} kept",
                       kept.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>());
            hold_to(req, kept);
            Ok(())
        }
    }
}

/// Request `req` with a package's restrictions `kept`, in place of whatever
/// it says about them.
fn hold_to(req: &mut request::Request, kept: Vars) {
    req.vars.retain(|(n, _)| !kept.iter().any(|(k, _)| k == n) && !RESTRICTION_ENV.contains(&n.as_str()));
    req.vars.extend(kept);
}

fn refuse(conn: &Conn, why: &str) {
    log::warn!("[package starter] refused: {why}");
    let _ = conn.send(&request::packet(request::REFUSED, why.as_bytes()), None);
}

/// Start the request's package: checked to be the file the relay opened.
fn start(dir: &Path, req: &request::Request, fds: Vec<(u32, OwnedFd)>, package: Option<OwnedFd>, from_package: bool)
         -> Result<(std::process::Child, crate::loader::host_signal::ProcessHandle, std::fs::File), String> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::CommandExt;
    let path = Path::new(std::ffi::OsStr::from_bytes(&req.args[0]));
    // Where the host keeps namespaces from being made, the relay runs the
    // package without them, as before the starter (ADR-0200 addendum).
    if !crate::namespace::can_make() { return Err(NO_NAMESPACES.into()); }
    // The relay proves it could read the package: a descriptor opened for
    // reading (Landlock checks that; it does not check `O_PATH`).
    let opened = std::fs::File::from(package.ok_or("no package descriptor")?);
    // SAFETY: F_GETFL on a descriptor owned here.
    let mode = unsafe { libc::fcntl(opened.as_raw_fd(), libc::F_GETFL) };
    if mode < 0 || mode & libc::O_PATH != 0 || mode & libc::O_ACCMODE == libc::O_WRONLY {
        return Err(format!("{}: the relay did not open it for reading", path.display()));
    }
    let theirs = opened.metadata().map_err(|e| e.to_string())?;
    let ours = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !ours.is_file() || (ours.dev(), ours.ino()) != (theirs.dev(), theirs.ino()) {
        return Err(format!("{}: not the file the starter opened", path.display()));
    }
    let session_vars = session_vars(dir, &req.vars)?;
    // The descriptors, first moved above every number they go to, so that
    // placing one never closes another still to be placed.
    let above = fds.iter().map(|(t, _)| *t).max().map_or(0, |m| m + 1);
    let mut placed = Vec::with_capacity(fds.len());
    for (target, fd) in fds {
        // SAFETY: fcntl F_DUPFD_CLOEXEC on a descriptor owned here.
        let raw = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, above as libc::c_int) };
        if raw < 0 { return Err(std::io::Error::last_os_error().to_string()); }
        // SAFETY: fcntl returned a new descriptor owned by nobody else.
        placed.push((target as libc::c_int, unsafe { OwnedFd::from_raw_fd(raw) }));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    for var in crate::bus::launcher::PROCESS_ENV { cmd.env_remove(var); }
    for var in passed_on_vars().into_iter().chain(NOT_PASSED_ENV) { cmd.env_remove(var); }
    cmd.env_remove(crate::namespace::STARTED_CONFINED_ENV).env_remove(STARTER_ENV);
    for (name, value) in &req.vars { cmd.env(name, std::ffi::OsStr::from_bytes(value)); }
    // What the helper itself checked, never the relay's word: the file the
    // package must be when it is opened again (a file swapped in since is
    // refused), and the session's directories.
    cmd.env(crate::loader::inherit::PACKAGE_IDENTITY_ENV,
            crate::loader::inherit::package_identity_value((theirs.dev(), theirs.ino())));
    for (name, value) in session_vars { cmd.env(name, value); }
    if from_package { cmd.env(FROM_PACKAGE_ENV, "1"); } else { cmd.env_remove(FROM_PACKAGE_ENV); }
    cmd.arg(crate::settings::start::END_OF_OPTIONS).args(req.args.iter().map(|a| std::ffi::OsStr::from_bytes(a)));
    let raws: Vec<(libc::c_int, libc::c_int)> = placed.iter().map(|(t, fd)| (*t, fd.as_raw_fd())).collect();
    // Placed by the started process itself, first thing in its `main`:
    // here, before exec, a target could be the number of the pipe through
    // which the standard library learns of a failed exec, and placing it
    // there would put that report into the passed descriptor (full review
    // 2026-12-17).
    cmd.env(PLACE_FDS_ENV, place_fds_value(std::process::id(), &raws));
    let group = req.process_group;
    // SAFETY: the hook runs in the forked child before exec and makes only
    // async-signal-safe calls (fcntl, setpgid) on descriptors kept open
    // here until the child started.
    unsafe {
        cmd.pre_exec(move || {
            // Ends with the helper (it forks from the thread that waits for
            // it), and inherits nothing but what it is given below.
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 { return Err(std::io::Error::last_os_error()); }
            libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC);
            for &(_, raw) in &raws {
                if libc::fcntl(raw, libc::F_SETFD, 0) != 0 { return Err(std::io::Error::last_os_error()); }
            }
            // The relay's process group, where the kernel lets it join
            // (the same session); its own otherwise.
            if group > 0 { libc::setpgid(0, group); }
            Ok(())
        });
    }
    // Its whole exit code, as a Warpine parent gets it (ADR-0090): the
    // relay's parent gets it through the relay. After the hook above, which
    // leaves only what it placed open.
    let report = crate::loader::exit_report::ExitPipe::new_at_least(above as i32 + 1).map_err(|e| e.to_string())?;
    report.pass_to(&mut cmd);
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    drop(placed);
    let crate::loader::exit_report::ExitPipe { read: report, .. } = report;
    let handle = crate::loader::host_signal::ProcessHandle::open(child.id()).ok_or("no pidfd for the package")?;
    log::info!("[package starter] started {} as {} (descriptors {:?}, {} variables)", path.display(), child.id(),
               req.fds, req.vars.len());
    Ok((child, handle, report))
}

/// The descriptors a started package places itself: `<helper's PID>:`
/// then `raw=target` pairs, comma-separated.
pub const PLACE_FDS_ENV: &str = "WARPINE_PLACE_FDS";

fn place_fds_value(helper: u32, raws: &[(libc::c_int, libc::c_int)]) -> String {
    let pairs: Vec<String> = raws.iter().map(|(target, raw)| format!("{raw}={target}")).collect();
    format!("{helper}:{}", pairs.join(","))
}

/// The pairs `(raw, target)` of a [`PLACE_FDS_ENV`] value given by the
/// process `parent`: none when another process gave it (a variable this
/// process's own children inherit), or when it is malformed, a target is
/// out of range or named twice, or a raw descriptor is not above every
/// target (so placing one never closes another still to be placed).
fn place_fds_of(value: &str, parent: u32) -> Vec<(i32, i32)> {
    let parse = || -> Option<Vec<(i32, i32)>> {
        let (pid, pairs) = value.split_once(':')?;
        if pid.parse::<u32>().ok()? != parent { return None; }
        if pairs.is_empty() { return Some(Vec::new()); }
        let out: Vec<(i32, i32)> = pairs.split(',').map(|p| {
            let (raw, target) = p.split_once('=')?;
            Some((raw.parse().ok()?, target.parse().ok()?))
        }).collect::<Option<_>>()?;
        if out.len() > request::MAX_FDS { return None; }
        let highest = out.iter().map(|&(_, t)| t).max()?;
        let mut targets: Vec<i32> = out.iter().map(|&(_, t)| t).collect();
        targets.sort_unstable();
        targets.dedup();
        let sound = targets.len() == out.len()
            && out.iter().all(|&(raw, t)| t >= 0 && (t as u32) < request::MAX_TARGET_FD && raw > highest);
        sound.then_some(out)
    };
    parse().unwrap_or_default()
}

/// First thing in `main`: the descriptors the package starter passed,
/// moved to the numbers the relay had them at. A raw descriptor no longer
/// open (this process ran again in place, after placing them) is skipped.
pub fn place_passed_fds() {
    let Some(value) = std::env::var_os(PLACE_FDS_ENV) else { return };
    let Some(value) = value.to_str() else { return };
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() } as u32;
    place(&place_fds_of(value, parent));
}

/// Move each `(raw, target)` pair's descriptor to its target.
fn place(pairs: &[(i32, i32)]) {
    for &(raw, target) in pairs {
        // SAFETY: fcntl / dup2 / close on descriptor numbers only; no
        // thread runs yet, so none of them is in use elsewhere.
        unsafe {
            // Only a descriptor as the helper left it, close-on-exec
            // clear: after a re-exec in place every descriptor Warpine
            // opened since has the flag, so a number reused is not moved
            // (code review of round nine K).
            let flags = libc::fcntl(raw, libc::F_GETFD);
            if flags < 0 || flags & libc::FD_CLOEXEC != 0 { continue; }
            if libc::dup2(raw, target) >= 0 { libc::close(raw); }
        }
    }
}

/// The session's directories for the started package: the pipe session the
/// helper serves (its services directory's), and a thread directory of
/// this user beside it, named as Warpine names them. A relay asking for
/// others is refused: the package's grants and binds take them (review of
/// round eight K1: `$HOME` passed as a session directory).
fn session_vars(dir: &Path, vars: &[(String, Vec<u8>)]) -> Result<Vec<(&'static str, std::ffi::OsString)>, String> {
    use std::os::unix::ffi::OsStrExt;
    use crate::loader::{npipe, session_threads};
    let pipes = npipe::session_of_services_dir(dir).ok_or("the helper serves no session")?;
    let given = |name: &str| vars.iter().find(|(n, _)| n == name).map(|(_, v)| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(v)));
    if given(npipe::PIPE_DIR_ENV).is_some_and(|p| p != pipes) {
        return Err("a pipe session not the helper's".into());
    }
    let mut out = vec![(npipe::PIPE_DIR_ENV, pipes.clone().into_os_string())];
    if let Some(threads) = given(session_threads::THREAD_DIR_ENV) {
        let beside = threads.parent().is_some_and(|p| Some(p) == pipes.parent());
        if !(beside && is_thread_dir(&threads)) { return Err("a thread directory not of this session".into()); }
        out.push((session_threads::THREAD_DIR_ENV, threads.into_os_string()));
    }
    Ok(out)
}

/// Whether `dir` is a session's thread directory of this user, named as
/// Warpine names them and closed to others.
fn is_thread_dir(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let uid = crate::desktop::transport::own_uid();
    let login = format!("{}{uid}", crate::loader::session_threads::SESSION_PREFIX);
    dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n == login || n.strip_prefix(&login).and_then(|r| r.strip_prefix('-')).is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
    }) && std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
}

/// The started package: signals passed on, killed when the relay goes,
/// its end told.
fn run(conn: &Conn, mut child: std::process::Child, handle: crate::loader::host_signal::ProcessHandle, report: std::fs::File) {
    // The request came whole: its time limit is over. Left on, it killed
    // every package after ten seconds, as if the relay had gone.
    let _ = conn.set_recv_timeout(None);
    if conn.send(&request::packet(request::STARTED, &child.id().to_le_bytes()), None).is_err() {
        handle.send(libc::SIGKILL);
    }
    let handle = Arc::new(handle);
    let ended = Arc::new(AtomicBool::new(false));
    let listener = {
        let (handle, ended) = (Arc::clone(&handle), Arc::clone(&ended));
        let conn = conn.as_fd().try_clone_to_owned().map(Conn::from_fd);
        std::thread::Builder::new().name("starter-relay".into()).spawn(move || {
            let Ok(conn) = conn else { return };
            let passed = crate::loader::host_signal::passed_on_signals();
            let later = crate::loader::host_signal::InTurn::default();
            loop {
                match conn.recv() {
                    Ok(Some((packet, _))) => if let Some((sig, value)) = request::signal(&packet)
                        && passed.contains(&sig) {
                        let to = Arc::clone(&handle);
                        // The end does not wait for what a starting program is to take first.
                        if crate::loader::host_signal::ends_a_process(sig) { to.pass_on(sig, value as usize); }
                        else { later.run(move || { to.pass_on(sig, value as usize); }); }
                    },
                    // The relay went: so does the package (its program
                    // inside follows its anchor).
                    _ => { if !ended.load(Ordering::SeqCst) { handle.send(libc::SIGKILL); } return; }
                }
            }
        })
    };
    let status = child.wait();
    ended.store(true, Ordering::SeqCst);
    use std::os::unix::process::ExitStatusExt;
    let raw = status.as_ref().map(|s| s.into_raw()).unwrap_or(libc::SIGKILL);
    log::info!("[package starter] {} ended: wait status {raw:#x}", child.id());
    let mut body = raw.to_le_bytes().to_vec();
    if let Some(end) = status.ok().and_then(|s| crate::loader::exit_report::end_of(Some(report), s)) {
        body.extend_from_slice(&end.to_bytes());
    }
    let _ = conn.send(&request::packet(request::EXITED, &body), None);
    conn.shutdown();
    if let Ok(t) = listener { let _ = t.join(); }
}

// ---------- the relay ----------

/// In the confined child started for package `file` (a host path) with
/// `args`: hand it to the session's helper, which starts it in its
/// namespaces, and end as it ends. Returns only when there is no helper or
/// it refused, before anything was started; the caller runs the package
/// without namespaces then.
pub fn hand_over(file: &str, args: &[&str]) {
    if !wanted() { return; }
    // Inside a package's namespaces, by way of its anchor.
    let conn = if crate::namespace::inside() { relay_through_anchor() } else {
        // The session's directory as every Warpine process finds it (a
        // parent's `WARPINE_PIPE_DIR`, else the login's).
        let Some(session) = crate::loader::npipe::PipeDir::started_in().path().cloned() else { return };
        Conn::connect_named(&crate::loader::npipe::services_dir(&session), SOCKET_NAME).ok()
    };
    // No starter: the usual case where none was started, not worth a word.
    let Some(conn) = conn else { return };
    let absolute = match std::fs::canonicalize(file) {
        Ok(a) => a,
        Err(e) => { log::warn!("[package starter] {file}: {e}; run without namespaces"); return; }
    };
    let passed = crate::loader::host_signal::passed_on_signals();
    let mask = sigset(&passed);
    let mut signals = match Signals::of(&mask) {
        Ok(signals) => signals,
        Err(e) => { log::warn!("[package starter] no signals to pass on: {e}; run without namespaces"); return; }
    };
    match send_request(&conn, &absolute, args) {
        Ok(()) => {}
        Err(e) => { log::warn!("[package starter] the request did not go: {e}"); return; }
    }
    // Signals blocked before the answer, so none is lost between: this
    // thread is the process's only one here.
    // SAFETY: pthread_sigmask on a valid set; the old mask is not needed.
    unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut()); }
    let unblock = || {
        // SAFETY: as above.
        unsafe { libc::pthread_sigmask(libc::SIG_UNBLOCK, &mask, std::ptr::null_mut()); }
    };
    let _ = conn.set_recv_timeout(Some(ANSWER_WAIT));
    let packet = conn.recv().ok().flatten().map(|(p, _)| p);
    match packet.as_deref().and_then(request::answer) {
        Some((request::STARTED, pid)) => log::info!("[package starter] {} runs in its namespaces as {pid}", absolute.display()),
        other => {
            // Every hand-over that fails says so, and why where the
            // starter told (full review 2026-12-17).
            let why = match (other, packet.as_deref()) {
                (Some((request::REFUSED, _)), Some(p)) => String::from_utf8_lossy(&p[1..]).into_owned(),
                _ => "no answer".to_owned(),
            };
            log::warn!("[package starter] {} not handed over ({why}); run without namespaces", absolute.display());
            unblock();
            return;
        }
    }
    let _ = conn.set_recv_timeout(None);
    // The end, waited for on a thread; signals passed on here.
    let status = Arc::new(Mutex::new(None::<(i32, Option<crate::loader::exit_report::End>)>));
    let done = Arc::new(AtomicBool::new(false));
    {
        let (status, done) = (Arc::clone(&status), Arc::clone(&done));
        let reader = conn.as_fd().try_clone_to_owned().map(Conn::from_fd);
        let _ = std::thread::Builder::new().name("relay-end".into()).spawn(move || {
            if let Ok(reader) = reader {
                while let Ok(Some((p, _))) = reader.recv() {
                    if let Some((request::EXITED, raw)) = request::answer(&p) {
                        *status.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((raw as i32, request::end(&p).map(crate::loader::exit_report::End::from_bytes)));
                        break;
                    }
                }
            }
            done.store(true, Ordering::SeqCst);
        });
    }
    while !done.load(Ordering::SeqCst) {
        if let Some((sig, value)) = signals.next(Duration::from_millis(100)) {
            let mut body = sig.to_le_bytes().to_vec();
            body.extend_from_slice(&value.to_le_bytes());
            let _ = conn.send(&request::packet(request::SIGNAL, &body), None);
        }
    }
    let (raw, end) = status.lock().unwrap_or_else(std::sync::PoisonError::into_inner).unwrap_or((libc::SIGKILL, None));
    // The whole code for this process's Warpine parent, then the same end.
    if let Some(end) = end { crate::loader::exit_report::report(end); }
    end_as(raw, &mask);
}

/// Blocked signals, read from a descriptor. They stay blocked while this is
/// waited for, by which others see that the relay takes them
/// (`host_signal`'s `takes_signal`); `sigtimedwait` unblocks them as it
/// waits, and who asked a running package for something then gave up.
struct Signals(std::fs::File);

impl Signals {
    fn of(mask: &libc::sigset_t) -> std::io::Result<Self> {
        // SAFETY: a valid set; a new descriptor or -1 comes back.
        let fd = unsafe { libc::signalfd(-1, mask, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK) };
        if fd < 0 { return Err(std::io::Error::last_os_error()); }
        // SAFETY: the kernel just returned `fd`, and nothing else owns it.
        Ok(Signals(unsafe { OwnedFd::from_raw_fd(fd) }.into()))
    }

    /// The next signal with its value (0 for one without), waited for up
    /// to `timeout`.
    fn next(&mut self, timeout: Duration) -> Option<(i32, i64)> {
        use std::io::Read;
        use std::mem::{offset_of, size_of};
        type Info = libc::signalfd_siginfo;
        let mut p = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: `p` is one valid pollfd for the duration of the call.
        unsafe { libc::poll(&mut p, 1, i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX)); }
        let mut info = [0u8; size_of::<Info>()];
        self.0.read_exact(&mut info).ok()?;
        let sig = info[offset_of!(Info, ssi_signo)..].first_chunk().map(|b| i32::from_ne_bytes(*b))?;
        let value = info[offset_of!(Info, ssi_ptr)..].first_chunk().map(|b| i64::from_ne_bytes(*b))?;
        Some((sig, value))
    }
}

/// End this process as a process with wait status `raw` ended.
fn end_as(raw: i32, mask: &libc::sigset_t) -> ! {
    if libc::WIFEXITED(raw) { std::process::exit(libc::WEXITSTATUS(raw)); }
    let sig = if libc::WIFSIGNALED(raw) { libc::WTERMSIG(raw) } else { libc::SIGKILL };
    // SAFETY: plain calls: the signal's default action, then raised with
    // it unblocked, so this process ends by it as the package did.
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, mask, std::ptr::null_mut());
        libc::raise(sig);
    }
    std::process::exit(128 + sig);
}

fn sigset(sigs: &[i32]) -> libc::sigset_t {
    // SAFETY: sigset_t is plain old data; sigemptyset initialises it.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: valid set and signal numbers.
    unsafe {
        libc::sigemptyset(&mut set);
        for &s in sigs { libc::sigaddset(&mut set, s); }
    }
    set
}

fn send_request(conn: &Conn, file: &Path, args: &[&str]) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use request::packet;
    conn.send(&packet(request::ARG, file.as_os_str().as_bytes()), None)?;
    for a in args { conn.send(&packet(request::ARG, a.as_bytes()), None)?; }
    let allowed = if crate::namespace::inside() { passed_on_from_inside() } else { passed_on_vars() };
    for (name, value) in std::env::vars_os() {
        let Some(name) = name.to_str() else { continue };
        if !allowed.contains(&name) { continue; }
        let mut body = format!("{name}=").into_bytes();
        body.extend_from_slice(value.as_bytes());
        conn.send(&packet(request::VAR, &body), None)?;
    }
    // The descriptors this process inherited: open, not close-on-exec. Not
    // its links to the bus and to its anchor, which speak for the
    // package it was started in.
    let own = conn.as_fd().as_raw_fd();
    let links: Vec<i32> = [crate::bus::client::LINK_FD_ENV, crate::loader::portal::PORTAL_FD_ENV, crate::gpu::client::ASK_FD_ENV].iter()
        .filter_map(|v| std::env::var(v).ok()?.split(':').next()?.parse().ok()).collect();
    let mut sent = 0;
    for fd in 0..request::MAX_TARGET_FD as libc::c_int {
        if fd == own || links.contains(&fd) || sent >= request::MAX_FDS { continue; }
        // SAFETY: F_GETFD on a number; -1 when nothing is open there.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || flags & libc::FD_CLOEXEC != 0 { continue; }
        // SAFETY: the descriptor is open (F_GETFD succeeded) and is only
        // borrowed for the send.
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
        conn.send(&packet(request::FD, &(fd as u32).to_le_bytes()), Some(borrowed))?;
        sent += 1;
    }
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_CLOEXEC).open(file)?;
    conn.send(&packet(request::PACKAGE, b""), Some(opened.as_fd()))?;
    // SAFETY: getpgrp takes nothing and cannot fail.
    let group = unsafe { libc::getpgrp() };
    conn.send(&packet(request::GO, &group.to_le_bytes()), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// The desktop server takes a program's settings, no path and no
    /// protection switched off; a file only as the host named it.
    #[test]
    fn the_desktop_server_takes_settings_and_no_file_of_a_programs() {
        let vars = desktop_vars();
        for taken in ["WARPINE_SCALE", "WARPINE_DESKTOP_W", "WARPINE_LANGUAGE", "WAYLAND_DISPLAY", "WARPINE_THREAD_DIR"] { assert!(vars.contains(&taken), "{taken}"); }
        for not in ["WARPINE_SANDBOX", "WARPINE_NAMESPACES", "WARPINE_SETTINGS_FILE", "XDG_RUNTIME_DIR", "HOME", "LD_PRELOAD", "DBUS_SESSION_BUS_ADDRESS"] {
            assert!(!vars.contains(&not), "{not}");
        }
        let own = |n: &str| (n == "WARPINE_GUI_SCRIPT").then(|| "/t/a.script".into());
        assert!(files_are_the_hosts(&[], &own));
        assert!(files_are_the_hosts(&[("WARPINE_GUI_SCRIPT", b"/t/a.script"), ("WARPINE_SCALE", b"2")], &own));
        assert!(!files_are_the_hosts(&[("WARPINE_GUI_SCRIPT", b"/home/u/x")], &own));
        assert!(!files_are_the_hosts(&[("WARPINE_HOST_DUMP", b"/home/u/x")], &own), "one the host did not name");
    }

    /// A folder of the user's that only looks like a session's is not given
    /// to the desktop server.
    #[test]
    fn the_desktop_server_gets_this_sessions_thread_directory_only() {
        let t = tempfile::tempdir().unwrap();
        let services = t.path().join("warpine-pipes-1-services");
        let name = format!("{}{}", crate::loader::session_threads::SESSION_PREFIX, crate::desktop::transport::own_uid());
        let make = |p: std::path::PathBuf| { std::fs::DirBuilder::new().recursive(true).create(&p).unwrap(); std::fs::set_permissions(&p, PermissionsExt::from_mode(0o700)).unwrap(); p };
        let (own, ssh, inside) = (make(t.path().join(&name)), make(t.path().join(".ssh")), make(services.join(&name)));
        assert!(is_this_sessions(&own, &services));
        assert!(!is_this_sessions(&ssh, &services), "another private folder");
        assert!(!is_this_sessions(&inside, &services), "a place programs write");
        let link = t.path().join(format!("{name}-7"));
        std::os::unix::fs::symlink(&ssh, &link).unwrap();
        assert!(!is_this_sessions(&link, &services), "a link");
    }

    #[test]
    fn the_desktops_log_is_no_way_to_another_file() {
        let t = tempfile::tempdir().unwrap();
        let (log, other) = (t.path().join("log"), t.path().join("other"));
        std::io::Write::write_all(&mut open_log(&log).unwrap(), b"a").unwrap();
        std::io::Write::write_all(&mut open_log(&log).unwrap(), b"b").unwrap();
        assert_eq!(std::fs::read(&log).unwrap(), b"ab");
        std::fs::write(&other, "").unwrap();
        std::fs::remove_file(&log).unwrap();
        std::os::unix::fs::symlink(&other, &log).unwrap();
        assert!(open_log(&log).is_err(), "a link");
        std::fs::remove_file(&log).unwrap();
        make_fifo(&log);
        assert!(open_log(&log).is_err(), "a pipe, not waited for");
    }

    fn make_fifo(path: &Path) {
        assert!(std::process::Command::new("mkfifo").arg(path).status().unwrap().success());
    }

    #[test]
    fn a_display_is_taken_by_its_usual_name_only() {
        let (run, home) = (Path::new("/run/user/1000"), Some(Path::new("/home/u")));
        let is = |n: &str, v: &str| is_a_display(n, v.as_bytes(), run, home);
        assert!(is("WAYLAND_DISPLAY", "wayland-0") && is("DISPLAY", ":1") && is("DISPLAY", ":0.0"));
        assert!(is("XAUTHORITY", "/run/user/1000/xauth_JbnILd") && is("XAUTHORITY", "/home/u/.Xauthority"));
        for (n, v) in [("WAYLAND_DISPLAY", "/tmp/w"), ("WAYLAND_DISPLAY", "../w"), ("WAYLAND_DISPLAY", ""), ("DISPLAY", "host:0"), ("DISPLAY", ":"),
                       ("XAUTHORITY", "/home/u/.ssh/auth"), ("XAUTHORITY", "/home/u/secret"), ("LD_PRELOAD", "x")] {
            assert!(!is(n, v), "{n}={v}");
        }
    }

    /// Who asks a package that runs reads from the relay's status that it
    /// takes signals: all the time it waits, and each comes with its value.
    #[test]
    fn the_relay_is_seen_to_take_signals_while_it_waits() {
        let sig = crate::loader::host_signal::flag_signal();
        let (tell, told) = std::sync::mpsc::channel();
        let relay = std::thread::spawn(move || {
            let mask = sigset(&[sig]);
            let mut signals = Signals::of(&mask).unwrap();
            // SAFETY: a valid set, this thread's own mask.
            unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut()); }
            // SAFETY: plain calls without arguments.
            tell.send(unsafe { (libc::gettid(), libc::pthread_self()) }).unwrap();
            assert_eq!(signals.next(Duration::from_millis(1)), None);
            signals.next(Duration::from_secs(30))
        });
        let (tid, thread) = told.recv().unwrap();
        for _ in 0..50 {
            let status = std::fs::read_to_string(format!("/proc/self/task/{tid}/status")).unwrap();
            let blocked = status.lines().find_map(|l| l.strip_prefix("SigBlk:")).unwrap().trim();
            assert_ne!(u64::from_str_radix(blocked, 16).unwrap() >> (sig - 1) & 1, 0, "{status}");
            std::thread::sleep(Duration::from_millis(1));
        }
        // SAFETY: the thread is not joined yet; the value is a number.
        assert_eq!(unsafe { libc::pthread_sigqueue(thread, sig, libc::sigval { sival_ptr: 0x3_0403 as *mut _ }) }, 0);
        assert_eq!(relay.join().unwrap(), Some((sig, 0x3_0403)));
    }

    /// Round nine K2: a requester under a package run without namespaces
    /// is known by the package records of its ancestors.
    #[test]
    fn a_requester_is_known_by_its_ancestors_package_records() {
        let parents = |p: u32| Ok(match p { 30 => Some(20), 20 => Some(10), 10 => Some(1), 41 => Some(40), 40 => Some(9), _ => None });
        let package = |p: u32| (p == 20).then(|| "org.example.p".to_owned());
        assert_eq!(ancestry(30, 9, &parents, &package), Ancestry::StartedBy("org.example.p".into()));
        assert_eq!(ancestry(20, 9, &parents, &package), Ancestry::Package("org.example.p".into()));
        assert_eq!(ancestry(10, 9, &parents, &package), Ancestry::Outside, "init ends the walk");
        assert_eq!(ancestry(41, 9, &parents, &package), Ancestry::Outside, "the helper ends the walk");
        let looping = |p: u32| Ok(Some(p + 2));
        assert_eq!(ancestry(5, 4, &looping, &|_| None), Ancestry::StartedBy("?".into()), "too deep");
        assert_eq!(ancestry(10, 9, &|_| Err(CannotTell), &package), Ancestry::StartedBy("?".into()), "not told is not outside");
        let env = b"PATH=/bin\0WARPINE_NO_SOUND=1\0WARPINE_GUEST_READ_ONLY=C:\\OS2\0WARPINE_NO_SOUNDX=2\0junk\0";
        assert_eq!(vars_of(env, &RESTRICTION_ENV), vec![("WARPINE_NO_SOUND".to_owned(), b"1".to_vec()),
                                              ("WARPINE_GUEST_READ_ONLY".to_owned(), b"C:\\OS2".to_vec())]);
    }

    /// Full review 2026-12-17: the started package places the passed
    /// descriptors itself, only from its own parent's value, and only when
    /// every raw descriptor lies above every target.
    #[test]
    fn passed_descriptors_are_placed_only_as_their_starter_said() {
        let value = place_fds_value(77, &[(0, 40), (5, 41)]);
        assert_eq!(value, "77:40=0,41=5");
        assert_eq!(place_fds_of(&value, 77), vec![(40, 0), (41, 5)]);
        assert!(place_fds_of(&value, 78).is_empty(), "another parent's value: a child of the package");
        assert_eq!(place_fds_of("77:", 77), vec![], "nothing passed");
        for bad in ["77:4=5", "77:40=0,41=0", "77:40=-1", "77:2000=1999", "77:40=0,", "x:40=0", "77"] {
            assert!(place_fds_of(bad, 77).is_empty(), "{bad}");
        }
        // Placed in this process: a pipe moved from a high number to a low
        // one that was free.
        let mut ends = [0; 2];
        // SAFETY: pipe2 into an array of two; fcntl / close on its ends.
        unsafe {
            assert_eq!(libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC), 0);
            let high = libc::fcntl(ends[1], libc::F_DUPFD, 900);
            let kept = libc::fcntl(ends[1], libc::F_DUPFD_CLOEXEC, 950);
            place(&place_fds_of(&format!("1:{kept}=700"), 1));
            assert!(libc::fcntl(700, libc::F_GETFD) < 0 && libc::fcntl(kept, libc::F_GETFD) >= 0,
                    "a close-on-exec descriptor is not one the helper passed");
            libc::close(kept);
            let low = libc::fcntl(ends[1], libc::F_DUPFD_CLOEXEC, 800);
            libc::close(low);
            place(&place_fds_of(&format!("1:{high}={low}"), 1));
            assert!(libc::fcntl(low, libc::F_GETFD) >= 0, "placed");
            assert!(libc::fcntl(high, libc::F_GETFD) < 0, "the raw one closed");
            assert_eq!(libc::write(low, b"k".as_ptr().cast(), 1), 1);
            let mut b = [0u8; 1];
            assert_eq!(libc::read(ends[0], b.as_mut_ptr().cast(), 1), 1);
            for fd in [low, ends[0], ends[1]] { libc::close(fd); }
        }
    }

    /// Review of round eight K1: a relay may name only the helper's own
    /// pipe session and a thread directory of this user beside it, else
    /// the package's grants would take what it named (`$HOME`, say).
    #[test]
    fn a_relay_names_only_its_session_directories() {
        use crate::loader::{npipe, session_threads};
        let runtime = tempfile::tempdir().unwrap();
        let uid = crate::desktop::transport::own_uid();
        let pipes = runtime.path().join(format!("warpine-pipes-{uid}"));
        let services = npipe::services_dir(&pipes);
        let threads = runtime.path().join(format!("{}{uid}", session_threads::SESSION_PREFIX));
        let private = runtime.path().join(format!("{}{uid}-42", session_threads::SESSION_PREFIX));
        let home = runtime.path().join("home");
        for d in [&threads, &private, &home] {
            std::fs::create_dir(d).unwrap();
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let var = |name: &str, p: &Path| (name.to_string(), p.as_os_str().as_encoded_bytes().to_vec());
        // Nothing named: the helper's pipe session.
        let got = session_vars(&services, &[]).unwrap();
        assert_eq!(got, vec![(npipe::PIPE_DIR_ENV, pipes.clone().into_os_string())]);
        assert!(session_vars(&services, &[var(npipe::PIPE_DIR_ENV, &pipes), var(session_threads::THREAD_DIR_ENV, &threads)]).is_ok());
        assert!(session_vars(&services, &[var(session_threads::THREAD_DIR_ENV, &private)]).is_ok(), "a private session's");
        assert!(session_vars(&services, &[var(npipe::PIPE_DIR_ENV, &home)]).is_err(), "another pipe session");
        assert!(session_vars(&services, &[var(session_threads::THREAD_DIR_ENV, &home)]).is_err(), "not a thread directory's name");
        let open = runtime.path().join(format!("{}{uid}-7", session_threads::SESSION_PREFIX));
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(session_vars(&services, &[var(session_threads::THREAD_DIR_ENV, &open)]).is_err(), "open to others");
        let elsewhere = home.join(format!("{}{uid}", session_threads::SESSION_PREFIX));
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(session_vars(&services, &[var(session_threads::THREAD_DIR_ENV, &elsewhere)]).is_err(), "not beside the session");
    }

    /// Code review 2026-12-17: a package's process holds the services
    /// directory's way in through what it inherits, so the helper looks at
    /// the mount namespace of whoever connected.
    #[test]
    fn a_process_in_a_package_is_not_served() {
        use std::os::unix::process::CommandExt;
        let (ours, _other) = Conn::pair().unwrap();
        assert!(outside_packages(&ours), "this process itself");
        if !crate::namespace::can_make() {
            assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required");
            eprintln!("skipping: no namespaces here");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = std::ffi::CString::new(dir.path().join("s").as_os_str().as_encoded_bytes()).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(dir.path().join("s")).unwrap();
        let mut child = std::process::Command::new("sleep");
        child.arg("30");
        // SAFETY: only system calls between fork and exec (unshare, socket,
        // connect), on data made before.
        unsafe {
            child.pre_exec(move || {
                if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 { return Err(std::io::Error::last_os_error()); }
                let mut addr: libc::sockaddr_un = std::mem::zeroed();
                addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
                for (to, from) in addr.sun_path.iter_mut().zip(path.as_bytes()) { *to = *from as libc::c_char; }
                // Kept over the exec: no SOCK_CLOEXEC.
                let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
                if s < 0 || libc::connect(s, (&raw const addr).cast(), len) != 0 { return Err(std::io::Error::last_os_error()); }
                Ok(())
            });
        }
        let mut child = child.spawn().expect("sleep in a namespace of its own");
        let conn = Conn::from_fd(listener.accept().unwrap().0.into());
        let served = outside_packages(&conn);
        let _ = child.kill();
        let _ = child.wait();
        assert!(!served, "in another mount namespace");
        assert!(!outside_packages(&conn), "ended: not looked at");
    }

    /// ADR-0200 addendum 2026-12-25: a process inside a package's
    /// namespaces reaches the helper only by its anchor's hand, at any
    /// depth of the package's processes, and what the package passes on
    /// comes from the anchor, never from the request.
    #[test]
    fn a_packages_request_is_held_to_what_its_anchor_says() {
        use crate::gpu::GPU_ENV;
        use crate::loader::inherit::{GUEST_READ_ONLY_ENV, NO_SOUND_ENV};
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lock = std::fs::File::create(dir.path().join(LOCK_NAME)).unwrap();
        // SAFETY: flock on a descriptor owned here: no real helper starts.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        let listener = Listener::bind_named(dir.path(), SOCKET_NAME).unwrap();
        let (anchor, first) = Conn::pair().unwrap();
        let passes = vec![(GUEST_READ_ONLY_ENV.to_string(), "C:\\OS2".to_string()), (NO_SOUND_ENV.to_string(), "1".to_string()),
                          (GPU_ENV.to_string(), "off".to_string())];
        let served = std::thread::spawn({ let dir = dir.path().to_path_buf(); move || Anchor::new(dir, passes) }).join().unwrap();
        served.serve(anchor);
        // One that filled its own link and never reads keeps nothing.
        let (full, never_read) = Conn::pair().unwrap();
        while full.try_send(&[request::RELAY]).unwrap() {}
        first.send(&[request::LINK], Some(full.as_fd())).unwrap();
        never_read.send(&[request::RELAY], None).unwrap();
        let hold = listener.accept().unwrap();
        assert!(hold.recv().unwrap().is_some());
        hold.send(&request::packet(request::HOLD, b""), None).unwrap();
        let conn = listener.accept().unwrap();
        assert!(conn.recv().unwrap().is_some());
        conn.send(&request::packet(request::FOR_PACKAGE, b""), None).unwrap();
        conn.set_recv_timeout(Some(Duration::from_secs(5))).unwrap();
        assert!(matches!(conn.recv(), Ok(None)), "given up");
        drop((full, never_read));
        // A link for a child of the first process, and a relay from that.
        let (theirs, child) = Conn::pair().unwrap();
        first.send(&[request::LINK], Some(theirs.as_fd())).unwrap();
        drop(theirs);
        child.send(&[request::RELAY], None).unwrap();
        // The helper: the anchor's hold, then the relay it brings.
        let hold = listener.accept().unwrap();
        assert_eq!(hold.recv().unwrap().unwrap().0, request::packet(request::HOLD, b""));
        hold.send(&request::packet(request::HOLD, b""), None).unwrap();
        let conn = listener.accept().unwrap();
        let (packet, fd) = conn.recv().unwrap().unwrap();
        assert_eq!(packet.first(), Some(&request::FOR_PACKAGE));
        let (brought, kept) = for_package(&conn, dir.path(), &packet, fd).expect("an anchor's request");
        conn.send(&request::packet(request::FOR_PACKAGE, b""), None).unwrap();
        let (answer, relay) = child.recv().unwrap().unwrap();
        let relay = Conn::from_fd(relay.expect("made by the anchor"));
        assert_eq!(answer, [request::RELAY]);
        // The hold was for that moment: the helper serves one connection
        // for each package that runs, or packages could take them all.
        hold.set_recv_timeout(Some(Duration::from_secs(5))).unwrap();
        assert!(matches!(hold.recv(), Ok(None)), "the hold is over");
        relay.send(b"x", None).unwrap();
        assert_eq!(brought.recv().unwrap().unwrap().0, b"x", "the relay's own connection");
        let mut req = request::Request { vars: vec![(GUEST_READ_ONLY_ENV.into(), b"D:\\".to_vec()), ("WARPINE_PID".into(), b"9".to_vec())],
                                         ..Default::default() };
        hold_to(&mut req, kept);
        assert_eq!(req.vars, vec![("WARPINE_PID".into(), b"9".to_vec()), (GUEST_READ_ONLY_ENV.into(), b"C:\\OS2".to_vec()),
                                  (NO_SOUND_ENV.into(), b"1".to_vec()), (GPU_ENV.into(), b"off".to_vec())]);
        // Without the folders kept from its guest the started package
        // would count as the user's own start.
        let bare = request::packet(request::FOR_PACKAGE, b"WARPINE_NO_SOUND=1\0");
        assert!(for_package(&conn, dir.path(), &bare, Some(relay.into_fd())).is_err());
        assert!(for_package(&conn, dir.path(), &packet, None).is_err(), "no connection");
        // The package runs while the helper has the anchor's connection.
        assert_eq!(served.relays.load(Ordering::Acquire), 1);
        drop((conn, hold));
        // Its last process gone, the anchor's side ends.
        drop((first, child));
        served.finish();
        let begun = Instant::now();
        while served.relays.load(Ordering::Acquire) > 0 && begun.elapsed() < Duration::from_secs(5) { std::thread::sleep(START_POLL); }
        assert_eq!((served.links.load(Ordering::Acquire), served.relays.load(Ordering::Acquire)), (0, 0));
    }

    /// Code review of round 64: what would widen the started package, or
    /// is its anchor's to say, is refused in a request from inside.
    #[test]
    fn a_request_from_inside_names_nothing_that_widens() {
        let inside = passed_on_from_inside();
        let mut reader = Reader::new(&inside);
        for v in ANCHOR_ENV.into_iter().chain([crate::input::engine::MARK_ENV, FROM_PACKAGE_ENV, LINK_FD_ENV,
                                               crate::loader::inherit::BEGINLIBPATH_ENV, crate::loader::inherit::ENDLIBPATH_ENV]) {
            assert!(!inside.contains(&v), "{v}");
            assert!(reader.push(&request::packet(request::VAR, format!("{v}=x").as_bytes()), false).is_err(), "{v}");
        }
        assert!(inside.contains(&crate::loader::inherit::ARGS_ENV));
    }

    /// Code review 2026-12-17: how a program shows itself comes from the
    /// relay, the test aids of whoever started the helper from nobody.
    #[test]
    fn a_package_shows_itself_as_its_starter_does() {
        let passed = passed_on_vars();
        assert!(SHOWN_ENV.iter().chain(&crate::loader::locale::LOCALE_VARS).all(|v| passed.contains(v)));
        assert!(NOT_PASSED_ENV.iter().all(|v| !passed.contains(v)));
    }
}
