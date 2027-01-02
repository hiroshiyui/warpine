// SPDX-License-Identifier: GPL-3.0-or-later
//
// End-to-end integration tests: run OS/2 sample binaries, capture stdout
// and exit code, and assert against known-good output.
//
// Requires /dev/kvm.  Tests are skipped (pass silently) when KVM is absent,
// so the suite stays green in restricted CI environments.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

/// What a program is given by whatever starts it.
#[path = "integration/child_starts.rs"]
mod child_starts;
/// Warpine's own commands, asked wrongly.
#[path = "integration/commands.rs"]
mod commands;
/// Programs of older releases.
#[path = "integration/old_programs.rs"]
mod old_programs;
#[path = "integration/old_data.rs"]
mod old_data;
/// The tests that build the programs they run.
#[path = "integration/own_builds.rs"]
mod own_builds;
/// The process manager's tests.
#[path = "integration/pdf_reader.rs"]
mod pdf_reader;

#[path = "integration/processes.rs"]
mod processes;
/// The C SDK those tests share.
#[path = "integration/shared_sdk.rs"]
mod shared_sdk;

// ── Helpers ──────────────────────────────────────────────────────────────────

/// A folder in memory for a scripted session's `XDG_RUNTIME_DIR`, as a login
/// session's is. On a disk that is busy a session waits there: a child's
/// record is rewritten just after its parent wrote it, and the file system
/// lets nobody truncate a file it is still writing out (4 seconds seen
/// 2026-12-27), while the script types on. A test of what a sandbox keeps
/// from a program has its own folder instead: a program with sound or a
/// display may write to `/dev/shm`.
fn runtime_dir() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).expect("a runtime folder")
}

/// Return the path to the compiled warpine binary.  Cargo sets
/// CARGO_BIN_EXE_warpine automatically when building integration tests.
/// After [`PINNED_ENV`]: a region and a language the session may change, as
/// Warpine's settings win over it (ADR-0233). An empty variable is none.
const NO_PINNED_LOCALE: &[(&str, &str)] = &[("WARPINE_COUNTRY", ""), ("WARPINE_LANGUAGE", "")];

/// Country and codepage for every run: Warpine takes them from the host
/// locale, so tests pin the US defaults to stay reproducible on any machine.
/// Pinned for every GUI run: the US country and codepage, and no crash box
/// (ADR-0151), so a program that traps on purpose does not wait for a click.
const PINNED_ENV: &[(&str, &str)] = &[("WARPINE_COUNTRY", "1"), ("WARPINE_CODEPAGE", "437"), ("WARPINE_LANGUAGE", "en_US"),
                                       ("WARPINE_CRASH_DIALOG", "off"),
                                       // ADR-0204: never the host settings of whoever
                                       // runs the tests (a file that does not exist).
                                       ("WARPINE_SETTINGS_FILE", "/nonexistent/warpine-settings.toml"),
                                       // ADR-0171: notifications never reach the
                                       // desktop of whoever runs the tests.
                                       ("WARPINE_NOTIFICATIONS", "desktop"),
                                       // ADR-0205: never the fonts of whoever runs
                                       // the tests.
                                       ("WARPINE_HOST_FONTS", "off"),
                                       // ADR-0216: golden pictures are of windows at
                                       // rest.
                                       ("WARPINE_ANIMATIONS", "off"),
                                       // ADR-0159: tests are drawn at scale 1.
                                       ("WARPINE_SCALE", "1"), ("WARPINE_TEXT_SCALE", "1"),
                                       // Never the display or the sound of whoever runs
                                       // the tests: a desktop server started by a sample
                                       // otherwise opened a real window on their Wayland
                                       // or X11 session, and hung there while it was
                                       // locked (2026-12-13).
                                       ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")];

/// The kernel's Landlock ABI (0: none).
fn landlock_abi() -> i64 {
    // SAFETY: the version query reads no memory (a NULL attribute, size 0).
    unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<libc::c_void>(), 0usize, 1u32) }.max(0)
}

fn warpine() -> &'static str {
    env!("CARGO_BIN_EXE_warpine")
}

/// The sample programs the tests run: the Open Watcom builds in
/// `samples/<name>/` by default, or with `WARPINE_SAMPLES=<tag>` the builds
/// of `samples/build_sdk.sh` in `samples/build/<tag>/<name>/` (`gcc`,
/// `clang`, or `gcc-pinned` / `clang-pinned` from the pinned compilers;
/// ADR-0101; `ci-gcc` / `ci-clang` from the CI matrix, ADR-0106). Only programs and DLLs move; the samples that script does
/// not build keep their Open Watcom binaries.
fn sample_path(path: impl AsRef<Path>) -> String {
    let path = path.as_ref().to_string_lossy().into_owned();
    let Ok(cc) = std::env::var("WARPINE_SAMPLES") else { return path };
    if cc.is_empty() || cc == "watcom" { return path; }
    let compiler = cc.strip_prefix("ci-").unwrap_or(&cc);
    let compiler = compiler.strip_suffix("-pinned").unwrap_or(compiler);
    assert!(compiler == "gcc" || compiler == "clang", "WARPINE_SAMPLES names gcc, clang or watcom, not {cc:?}");
    // As build_sdk.sh's SKIP, whose WE and Rust samples go by their names.
    const NOT_BUILT: &[&str] = &[
        "exepack_test", "xcpt16_test", "c_hello", "c_sdk_test", "c_socket_test", "c_socket6_test", "c_pm_test",
        "c_gdb_test", "c_msg_test", "c_som_test", "som_idl_test", "wps_object_test", "wps_dll_test", "wps_shell_test",
        "som_ir_test", "cxx_test", "cxx_callback_test", "libcxx_test", "wap_hello", "bus_test", "host_notify_test",
        "som_bus_test", "file_thread_test", "wrp_aio_test", "im_test", "dde_width_test", "shapes", "som_test",
        "wcxx_throw_test", "socket44_test", "c_locale_test", "c_lang_test",
    ];
    let Some(rest) = path.strip_prefix("samples/") else { return path };
    let Some((dir, _)) = rest.split_once('/') else { return path };
    // One that came from here already.
    if dir == "build" { return path; }
    let lower = rest.to_ascii_lowercase();
    if dir.starts_with("we_") || dir.starts_with("rust_") || NOT_BUILT.contains(&dir) || !(lower.ends_with(".exe") || lower.ends_with(".dll")) { return path; }
    format!("samples/build/{cc}/{rest}")
}

/// Whether the sample program `path` names (after [`sample_path`]) exists.
/// Whether the host has an IPv6 loopback (some containers do not). With
/// `WARPINE_REQUIRE_IPV6` set (CI, `ci/matrix.sh`), its absence fails the
/// test, so a green run shows the IPv6 paths ran.
fn have_ipv6_loopback() -> bool {
    let have = std::net::UdpSocket::bind("[::1]:0").is_ok();
    assert!(have || std::env::var_os("WARPINE_REQUIRE_IPV6").is_none(), "no IPv6 loopback here, and it is required");
    have
}

fn sample_exists(path: impl AsRef<Path>) -> bool {
    Path::new(&sample_path(path)).exists()
}

/// Read `pipe` (a child's output) to its end while the child runs. A child
/// whose output is read only once it has ended waits for ever when the pipe
/// fills: at 64 KB as a rule, but after a few writes when the user has many
/// pipes open (`/proc/sys/fs/pipe-user-pages-soft`), as with two test suites
/// at once.
fn read_while_it_runs(pipe: Option<impl std::io::Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    let mut pipe = pipe.expect("a piped output");
    std::thread::spawn(move || {
        let mut out = Vec::new();
        pipe.read_to_end(&mut out).ok();
        String::from_utf8_lossy(&out).into_owned()
    })
}

/// Return `true` if KVM is accessible on this machine.
fn kvm_available() -> bool {
    Path::new("/dev/kvm").exists()
}

/// Whether a test of `sample` can run: KVM is there and the sample is
/// built (they are git-ignored; a clean worktree has none). Says why not.
fn can_run(sample: &str) -> bool {
    let ok = kvm_available() && sample_exists(sample);
    if !ok {
        eprintln!("skipping: KVM or {} not available", sample_path(sample));
    }
    ok
}

/// Run `sample` (path relative to workspace root) with WARPINE_HEADLESS=1,
/// wait up to `timeout` seconds, and return `(stdout, exit_code)`.
///
/// Panics if the process cannot be spawned or times out.
fn run_sample(sample: &str, timeout_secs: u64) -> (String, i32) {
    run_sample_env(sample, timeout_secs, &[])
}

/// A program that failed may have left crash dumps in its state directory
/// (`$XDG_STATE_HOME/warpine`, the run's temporary directory): add them to
/// its output, so a failed assertion shows them (on CI too, where the
/// directory is gone afterwards).
fn append_crash_dumps(out: &mut String, state_home: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(state_home.join("warpine")) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("warpine-crash-")
            && let Ok(dump) = std::fs::read_to_string(entry.path()) {
            out.push_str(&format!("\n--- {name} ---\n{dump}"));
        }
    }
}

/// [`run_sample`] with extra environment variables (applied after the
/// pinned locale, so they can override it).
fn run_sample_env(sample: &str, timeout_secs: u64, env: &[(&str, &str)]) -> (String, i32) {
    run_sample_args(sample, &[], timeout_secs, env)
}

/// [`run_sample_env`] with command-line arguments for the program.
fn run_sample_args(sample: &str, args: &[&str], timeout_secs: u64, env: &[(&str, &str)]) -> (String, i32) {
    run_sample_with_input(sample, args, timeout_secs, env, b"")
}

/// [`run_sample_args`] with `input` piped to the program's standard input
/// (then its end).
fn run_sample_with_input(sample: &str, args: &[&str], timeout_secs: u64, env: &[(&str, &str)],
                         input: &[u8]) -> (String, i32) {
    run_sample_on_input(sample, args, timeout_secs, env, input, true)
}

/// [`run_sample_with_input`]; without `ends` the input stays open after
/// `input`, so a program that reads on waits.
fn run_sample_on_input(sample: &str, args: &[&str], timeout_secs: u64, env: &[(&str, &str)],
                       input: &[u8], ends: bool) -> (String, i32) {
    // A test skips a sample that is not built (`can_run`): say which.
    assert!(sample_exists(sample), "{} is not built: guard the test with can_run", sample_path(sample));
    // Drive C: is $XDG_DATA_HOME/warpine/drive_c: a fresh one per run, never
    // the user's own (`env` may still name another).
    let data_home = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine())
        .arg(sample_path(sample))
        .args(args)
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", data_home.path())
        .envs(PINNED_ENV.iter().copied())
        .envs(env.iter().copied())
        // Suppress tracing/log noise on stderr; we only care about stdout.
        .env("RUST_LOG", "error")
        // `input`, then the end of input: a sample that waits for a key
        // (audio_test's "Press ENTER") must not block on the test runner's
        // own stdin.
        .stdin(if input.is_empty() && ends { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("Failed to spawn warpine for {sample}: {e}"));
    let output = read_while_it_runs(child.stdout.take());
    let mut stdin = child.stdin.take();
    if let Some(stdin) = &mut stdin {
        use std::io::Write;
        stdin.write_all(input).expect("write the sample's input");
    }
    // Dropped: the end of input. Else held until this function returns.
    let _open = stdin.filter(|_| !ends);

    // Poll until the process exits or the deadline passes.
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait().expect("try_wait failed") {
            Some(status) => {
                let mut buf = output.join().unwrap();
                let code = status.code().unwrap_or(-1);
                if code != 0 {
                    append_crash_dumps(&mut buf, data_home.path());
                }
                return (buf, code);
            }
            None => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    panic!("{sample} did not complete within {timeout_secs}s");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

/// A child that writes more than its pipe holds ends, its output whole.
#[test]
fn a_childs_output_is_read_while_it_runs() {
    let mut child = Command::new("head").args(["-c", "1000000", "/dev/zero"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).spawn().expect("run head");
    let output = read_while_it_runs(child.stdout.take());
    assert!(child.wait().unwrap().success());
    assert_eq!(output.join().unwrap().len(), 1_000_000);
}

/// A test that builds its program is in `integration/own_builds.rs`, which
/// CI runs once: here it would run again in each entry of the prebuilt
/// samples. The one exception drags between a WE program it builds and the
/// entry's own 32-bit sample, so it says something new in each.
#[test]
fn tests_that_build_their_programs_are_in_own_builds() {
    const EXCEPTION: &str = "fn gui_pm_xdrag_test_drags_between_widths()";
    let source = include_str!("integration.rs");
    let started = |what: &str| source.matches(&format!("Command::new({what})")).count();
    // `make --version` only asks whether make is there.
    let asked = source.matches(&format!("Command::new({}).arg(\"--version\")", "\"make\"")).count();
    assert!(source.contains(EXCEPTION), "the exception is gone: let no test here build its program");
    assert_eq!(started("\"make\"") - asked, 1, "a test that runs make belongs in tests/integration/own_builds.rs");
    for tool in ["\"cargo\"", "\"gcc\"", "\"clang\"", "compiler"] {
        // `compiler_available` asks for the compiler's version.
        let allowed = usize::from(tool == "compiler");
        assert_eq!(started(tool), allowed, "a test that runs {tool} belongs in tests/integration/own_builds.rs");
    }
}

/// CPU milliseconds and voluntary context switches a second of a process.
struct IdleUse {
    /// The process's first argument.
    command: String,
    threads: usize,
    cpu_ms: f64,
    wakes: f64,
    /// Those of the thread that woke most.
    busiest: f64,
}

/// What each warpine process of the session in `home` (its
/// `XDG_RUNTIME_DIR`) used while the test watched it for `watched`.
fn idle_use(home: &Path, watched: Duration) -> Vec<IdleUse> {
    let mark = format!("XDG_RUNTIME_DIR={}", home.display()).into_bytes();
    let processes = || -> Vec<u32> { std::fs::read_dir("/proc").expect("/proc").flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .filter(|p| std::fs::read(format!("/proc/{p}/environ")).is_ok_and(|e| e.split(|&b| b == 0).any(|v| v == mark))
            && std::fs::read_to_string(format!("/proc/{p}/comm")).is_ok_and(|c| c.trim() == "warpine"))
        .collect() };
    let pids = processes();
    // Each thread's nanoseconds on a CPU and its waits so far.
    let threads = |pid: u32| -> std::collections::HashMap<String, (u64, u64)> {
        std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten().filter_map(|t| {
            let ns = std::fs::read_to_string(t.path().join("schedstat")).ok()?.split_whitespace().next()?.parse().ok()?;
            let status = std::fs::read_to_string(t.path().join("status")).ok()?;
            let waits = status.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))?.trim().parse().ok()?;
            Some((t.file_name().to_string_lossy().into_owned(), (ns, waits)))
        }).collect()
    };
    let started = std::time::Instant::now();
    let before: Vec<_> = pids.iter().map(|&p| threads(p)).collect();
    std::thread::sleep(watched);
    // One that ends and is started again would not be counted.
    let new: Vec<u32> = processes().into_iter().filter(|p| !pids.contains(p)).collect();
    assert!(new.is_empty(), "processes {new:?} were started in an idle session");
    pids.iter().zip(before).filter_map(|(&pid, before)| {
        let after = threads(pid);
        if after.is_empty() { return None; }
        let secs = started.elapsed().as_secs_f64();
        let (ns, waits, most) = after.iter().fold((0, 0, 0), |(ns, waits, most), (t, now)| {
            let was = before.get(t).copied().unwrap_or_default();
            (ns + (now.0 - was.0), waits + (now.1 - was.1), most.max(now.1 - was.1))
        });
        let command = std::fs::read_to_string(format!("/proc/{pid}/cmdline")).ok()?;
        Some(IdleUse { command: command.split('\0').skip(1).find(|a| *a != "--")?.to_string(), threads: after.len(),
                       cpu_ms: ns as f64 / 1e6 / secs, wakes: waits as f64 / secs, busiest: most as f64 / secs })
    }).collect()
}

/// ADR-0222's budgets for a process that only waits. CPU: 5 % of one, some
/// eight times what a debug build uses, so a loaded machine passes; a loop
/// that never waits uses all of one. Wake-ups: what `threads` waits that
/// look about them every 100 ms make, twice over, and for one thread four
/// times over: a single wait that polls every 10 ms makes up to 100.
fn assert_idle(use_of: &IdleUse, waiting_threads: usize) {
    const CPU_MS_A_SECOND: f64 = 50.0;
    const WAKES_A_THREAD: f64 = 20.0;
    // The threads every process has beside: input, services, the display.
    const OTHER_WAKES: f64 = 30.0;
    const WAKES_OF_ONE: f64 = 40.0;
    let IdleUse { command, threads, cpu_ms, wakes, busiest } = use_of;
    println!("{command}: {cpu_ms:.2} ms and {wakes:.0} wake-ups a second (one thread {busiest:.0}), {threads} threads");
    assert!(*busiest <= WAKES_OF_ONE, "a thread of {command} wakes {busiest:.0} times a second while it waits");
    assert!(*cpu_ms <= CPU_MS_A_SECOND, "{command} uses {cpu_ms:.1} ms of CPU a second while it waits");
    let budget = WAKES_A_THREAD * waiting_threads as f64 + OTHER_WAKES;
    assert!(*wakes <= budget, "{command} wakes {wakes:.0} times a second while it waits (at most {budget})");
}

/// Stop process `pid` of this test's, and wait until each of its threads
/// stands still: the signal wakes only one of them at first, and another
/// may go on for a moment, on a busy machine long enough to answer a call.
fn stop_process(pid: i32) {
    // SAFETY: a signal to a process this test or its session started.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    let stands = |task: std::fs::DirEntry| std::fs::read_to_string(task.path().join("stat"))
        // The state is behind the name, which is in brackets. One that is
        // gone does nothing more.
        .map_or(true, |s| s.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('T')));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !std::fs::read_dir(format!("/proc/{pid}/task")).expect("its threads").flatten().all(stands) {
        assert!(std::time::Instant::now() < deadline, "process {pid} does not stop");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The login's services folder stays until the logout, with nothing in it:
/// the sandbox of a program that runs holds to the folder itself (ADR-0111
/// addendum 2027-01-02).
fn is_the_logins_empty_services_folder(path: &Path) -> bool {
    // SAFETY: a plain call without arguments.
    let login = format!("warpine-pipes-{}-services", unsafe { libc::getuid() });
    path.file_name().is_some_and(|n| n == login.as_str()) && std::fs::read_dir(path).is_ok_and(|mut d| d.next().is_none())
}

/// Kill the processes of the session in `home`, all started by this test.
fn end_session(home: &Path) {
    for pid in session_processes(home, None) {
        // SAFETY: a signal to a process with this test's own temporary
        // directory in its environment.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

/// The processes with the runtime directory `home` in their environment
/// (this test's own temporary one); with `switch`, those of Warpine started
/// with it (`--bus-server`, ...).
fn session_processes(home: &Path, switch: Option<&str>) -> Vec<i32> {

    let mark = format!("XDG_RUNTIME_DIR={}", home.display()).into_bytes();
    std::fs::read_dir("/proc").expect("/proc").flatten().filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|e| e.split(|&b| b == 0).any(|v| v == mark)))
        .filter(|pid| switch.is_none_or(|s| std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|c| c.split('\0').nth(1) == Some(s))))
        .collect()
}

/// The parent of process `pid`.
fn parent_of(pid: i32) -> i32 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("the process's status");
    stat.rsplit_once(") ").unwrap().1.split(' ').nth(1).unwrap().parse().unwrap()
}

/// Whether process `pid` has a system call filter that this test has not
/// (a container gives every process one): its own, or its parent's.
fn is_filtered(pid: i32) -> bool {
    let filters = |pid: &str| -> u32 {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).expect("the process's status");
        status.lines().find_map(|l| l.strip_prefix("Seccomp_filters:")).expect("its filters").trim().parse().unwrap()
    };
    filters(&pid.to_string()) > filters("self")
}

/// Whether the session's package starter started process `pid`, which so is
/// in no program's sandbox (ADR-0111 addendum 2027-01-02).
fn is_by_the_starter(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{}/cmdline", parent_of(pid))).is_ok_and(|c| c.split('\0').nth(1) == Some("--package-starter"))
}

/// Kill the one process of `home`'s session started with `switch`, waiting
/// up to 15 s for it to be there, and see it end.
fn kill_session_process(home: &Path, switch: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let pid = loop {
        match session_processes(home, Some(switch)).as_slice() {
            [pid] => break *pid,
            other => assert!(std::time::Instant::now() < deadline, "{switch}: {other:?} run"),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // SAFETY: a signal to a process of this test's own session.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    assert!(process_ends_within(pid, Duration::from_secs(5)), "{switch} (pid {pid}) killed");
}

/// A program that waits costs the host next to nothing (ADR-0222): one
/// with a thread in each kind of wait (idle_test), a VIO window at its
/// prompt and a PM window, and the desktop server that shows each; and
/// CMD.EXE at a prompt on streams, and waiting for the program it runs.
/// `ci/measure_processes.py` prints the figures. The Shell's desktop:
/// `own_builds::the_idle_shell_uses_almost_no_cpu`.
#[test]
fn idle_programs_use_almost_no_cpu() {
    const WAITS: &str = "samples/idle_test/idle_test.exe";
    const PM: &str = "samples/pm_shapes_test/pm_shapes_test.exe";
    if !can_run(WAITS) || !can_run(PM) { return; }
    let (waits, pm) = (sample_path(WAITS), sample_path(PM));
    // (the program and its arguments, the threads of it that wait)
    let watch = |line: &[&str], waiting: usize, headless: bool| {
        let program = line[0];
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("log");
        let drive_c = dir.path().join("warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        std::fs::copy(&waits, drive_c.join("IDLE.EXE")).unwrap();
        let mut command = Command::new(warpine());
        if headless { command.env("WARPINE_HEADLESS", "1"); } else { command.env("WARPINE_VIO", "window"); }
        let mut child = command.args(line)
            .envs(PINNED_ENV.iter().copied()).env_remove("WARPINE_DESKTOP").env_remove("WARPINE_SESSION")
            .env("RUST_LOG", "error")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            // Open and silent for as long as the test holds it.
            .stdin(Stdio::piped()).stdout(std::fs::File::create(&log).unwrap()).stderr(Stdio::null())
            .spawn().expect("start warpine");
        let text = || std::fs::read_to_string(&log).unwrap_or_default();
        let says = line.iter().any(|a| a.to_lowercase().contains("idle"));
        for _ in 0..300 {
            if !says || text().contains("threads wait") { break; }
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_secs(4));
        let used = idle_use(dir.path(), Duration::from_secs(5));
        let running = child.try_wait().unwrap().is_none();
        end_session(dir.path());
        let _ = child.wait();
        let text = text();
        assert!(running, "{line:?} ended:\n{text}");
        assert!(!says || (text.contains("idle_test: 11 threads wait") && !text.contains("FAIL")), "{text}");
        assert!(used.iter().any(|u| u.command == program), "{program} was measured");
        assert!(headless || used.iter().any(|u| u.command == "--desktop-server"), "{program}'s desktop server was measured");
        for u in &used {
            let waiting = if u.command.to_lowercase().contains("idle") { 11 } else { waiting };
            assert_idle(u, if u.command.starts_with("--") { 1 } else { waiting });
        }
    };
    let programs = [(vec![waits.as_str()], 11, false), (vec!["CMD.EXE"], 1, false), (vec![pm.as_str()], 1, false),
                    (vec!["CMD.EXE"], 1, true), (vec!["CMD.EXE", "/C", "C:\\IDLE.EXE"], 1, true)];
    std::thread::scope(|s| {
        let watch = &watch;
        for (line, waiting, headless) in &programs {
            s.spawn(move || watch(line, *waiting, *headless));
        }
    });
}

/// What a program costs to start (ADR-0222): the CPU time and the peak
/// resident memory of `hello.exe` and of a PM program that opens a window
/// and ends. The best of a few runs, so that a loaded machine does not
/// count; CPU time rather than wall time for the same reason.
#[test]
// The child is waited for by wait4(2), which tells what it used.
#[allow(clippy::zombie_processes)]
fn a_program_starts_within_its_budgets() {
    const HELLO: &str = "samples/hello/hello.exe";
    const PM: &str = "samples/pm_shapes_test/pm_shapes_test.exe";
    if !can_run(HELLO) || !can_run(PM) { return; }
    // About ten times the CPU time (CI's image takes twice what this host
    // does, and its runners are slower) and one and a half times the memory
    // of a debug build (2026-12-23: 34 ms and 50 MB; 98 ms and 64 MB).
    for (program, cpu_budget_ms, peak_budget_mb) in [(HELLO, 350, 75), (PM, 1000, 95)] {
        let runs: Vec<(i64, i64)> = (0..3).map(|_| {
            let dir = tempfile::tempdir().expect("tempdir");
            let script = dir.path().join("quit.script");
            std::fs::write(&script, "800 key alt+f4\n").unwrap();
            let mut command = Command::new(warpine());
            if program == PM {
                command.env("WARPINE_GUI_SCRIPT", &script).env("WARPINE_DESKTOP", "local");
            } else {
                command.env("WARPINE_HEADLESS", "1");
            }
            let child = command.arg(sample_path(program))
                .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                .spawn().expect("start warpine");
            let mut status = 0;
            // SAFETY: rusage is plain integers, for which zero is a value.
            let mut used: libc::rusage = unsafe { std::mem::zeroed() };
            let started = std::time::Instant::now();
            loop {
                // SAFETY: looks at this test's own child, into two live
                // locals; the `Child` is not waited for again.
                let ended = unsafe { libc::wait4(child.id() as i32, &mut status, libc::WNOHANG, &mut used) };
                if ended == child.id() as i32 { break; }
                assert_eq!(ended, 0, "{program}");
                if started.elapsed() > Duration::from_secs(60) {
                    end_session(dir.path());
                    panic!("{program} does not end");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "{program}: status {status:#x}");
            let ms = |t: libc::timeval| t.tv_sec * 1000 + t.tv_usec / 1000;
            (ms(used.ru_utime) + ms(used.ru_stime), used.ru_maxrss / 1024)
        }).collect();
        println!("{program}: (CPU ms, peak MB) {runs:?}");
        let cpu = runs.iter().map(|r| r.0).min().unwrap();
        let peak = runs.iter().map(|r| r.1).min().unwrap();
        assert!(cpu <= cpu_budget_ms, "{program} takes {cpu} ms of CPU (at most {cpu_budget_ms})");
        assert!(peak <= peak_budget_mb, "{program} takes {peak} MB (at most {peak_budget_mb})");
    }
}

const CLOCK_CHANGE_TEST: &str = "samples/clock_change_test/clock_change_test.exe";

/// clock_change_test (ADR-0222): a program that runs while the host's time
/// zone is changed reports local time in the new one. The change is made as
/// the program sees it, by another file under `/etc/localtime`, in a mount
/// namespace of the test's own: the host's zone is never touched. (`TZ`
/// would not do: the C library looks at the file again only without it.)
#[test]
fn a_running_program_follows_the_hosts_time_zone() {
    if !can_run(CLOCK_CHANGE_TEST) { return; }
    const ZONES: [&str; 2] = ["/usr/share/zoneinfo/Asia/Tokyo", "/usr/share/zoneinfo/America/New_York"];
    // Exit 90: the mounts cannot be made here.
    const SCRIPT: &str = r#"
        # Copies: the zone mounted over may be one of the two.
        cp "$1" "$6/from" && cp "$2" "$6/to" || exit 1
        zone=$(readlink -f /etc/localtime) && mount --bind "$6/from" "$zone" || exit 90
        "$3" "$4" zone > "$5" &
        i=0
        until grep -q "ready 1" "$5" || [ $i -ge 600 ]; do sleep 0.1; i=$((i + 1)); done
        mount --bind "$6/to" "$zone" || exit 90
        wait $!
    "#;
    let dir = tempfile::tempdir().expect("tempdir");
    let log = dir.path().join("log");
    let out = Command::new("timeout").args(["100", "unshare", "--user", "--map-root-user", "--mount", "sh", "-c", SCRIPT, "sh"])
        .args(ZONES).arg(warpine()).arg(sample_path(CLOCK_CHANGE_TEST)).arg(&log).arg(dir.path())
        .envs(PINNED_ENV.iter().copied()).env_remove("TZ")
        .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .stdin(Stdio::null()).output().expect("run unshare");
    let err = String::from_utf8_lossy(&out.stderr);
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    if out.status.code() == Some(90) || err.contains("unshare:") {
        assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no other time zone could be mounted here:\n{err}");
        eprintln!("skipping: no other time zone can be mounted here: {err}");
        return;
    }
    assert!(text.contains("the time zone is another OK") && text.contains("the local time moved with it OK"), "{text}{err}");
    assert!(out.status.success(), "{:?}: {text}{err}", out.status);
}

/// `warpine --licenses` prints Warpine's licence and the notices of the
/// fonts built into the binary, and needs no KVM (ADR-0076).
#[test]
fn test_licenses_switch_prints_the_built_in_font_notices() {
    let out = Command::new(warpine())
        .arg("--licenses")
        .env("RUST_LOG", "error")
        .stdin(Stdio::null())
        .output()
        .expect("run warpine --licenses");
    assert!(out.status.success(), "exit status: {:?}", out.status);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with(&format!("Warpine {}", env!("CARGO_PKG_VERSION"))), "{text}");
    assert!(text.contains("IBM Corp. with Reserved Font Name \"Plex\""), "IBM Plex notice");
    assert!(text.contains("GNU Unifont 17.0.03"), "Unifont notice");
    assert!(text.contains("Terminus Font 4.49.1"), "Terminus notice (the 8 x 14 ROM font)");
    assert_eq!(text.matches("SIL OPEN FONT LICENSE Version 1.1").count(), 3, "the OFL for each font");
}

/// hello: DosWrite to stdout, clean exit.
#[test]
fn test_hello_world() {
    if !can_run("samples/hello/hello.exe") { return; }
    let (out, code) = run_sample("samples/hello/hello.exe", 15);
    assert_eq!(code, 0, "hello exited with {code}\nstdout:\n{out}");
    assert!(
        out.contains("Hello from Warpine OS/2 Environment!"),
        "unexpected output:\n{out}"
    );
}

/// som_test (ADR-0059): the Open Watcom SOM samples, their C sources
/// unchanged, on Warpine's SOM runtime. helloc: a class with one method;
/// classes: four classes in four DLLs (implicitly loaded, their
/// _DLL_InitTerm run before the program starts) — inheritance, overrides
/// dispatched by somResolve, parent calls through somClassResolve, instance
/// data through somDataResolve, ClassData imported across DLLs; animals
/// (ADR-0060): metaclasses, a derived metaclass, attributes, sequences,
/// somPrintf and SOMMalloc; hellocpp and sompp (ADR-0061): the C++
/// bindings; findcls (ADR-0062): class loading and the replaceable
/// runtime variables.
#[test]
fn test_som_samples_run_on_the_som_runtime() {
    if !kvm_available() || !sample_exists("samples/som_test/hello.exe") { return; }
    // Open Watcom's C library ends lines with CR LF on OS/2.
    let (out, code) = run_sample("samples/som_test/hello.exe", 15);
    assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, "Hello, World from SOM (C version)\n"));
    let (out, code) = run_sample("samples/som_test/classes.exe", 15);
    let out = out.replace("\r\n", "\n");
    // test.c's `void main(void)` leaves its exit code undefined.
    let _ = code;
    let want = concat!(
        " 303 Compilers\n",
        " Instructor Name : Dr. David Johnson\n",
        " Credit = 3, Capacity = 15, Enrollment = 2\n",
        "\n",
        " STUDENT LIST:\n",
        "\n",
        " Id : 423538\n",
        " Name : Jane Brown\n",
        " Type : Graduate\n",
        " Thesis : Code Optimization\n",
        " Degree : Ph.D.\n",
        "\n",
        " Id : 399542\n",
        " Name : Mark Smith\n",
        " Type : Undergraduate\n",
        " Grad Date : 12/17/92\n",
        "\n",
    );
    assert_eq!(out, want);
    // animals: metaclasses with data and constructors (M_Animal keeps the
    // instances), Dog's metaclass derived from Kennel and M_Animal,
    // attributes, sequences, somPrintf, SOMMalloc / SOMFree; every animal
    // is freed through its somFree override at the end.
    let (out, code) = run_sample("samples/som_test/animals.exe", 15);
    let want = concat!(
        "\nThe animal named Scary (Genus: <Unknown>, Species: <Unknown>) says:\n\tRoar!!!\n",
        "\nThe animal named Rover (Genus: Canis, Species: Familiaris) says:\n\tGrrr\n",
        "Its breed is Retriever and its color is yellow.\n",
        "\nThe animal named Pierre (Genus: Canis, Species: Familiaris) says:\n\twoof woof\n",
        "(and sometimes: yap yap)\nIts breed is French Poodle and its color is black.\n",
        "\nThe animal named Lassie (Genus: Canis, Species: Familiaris) says:\n\tWOOF WOOF\n",
        "Its breed is Collie and its color is tan.\n",
        "\nThe animal named Guffy (Genus: Canis, Species: Familiaris) says:\n\tWOOF WOOF\n",
        "Its breed is Retriever and its color is brown.\n",
        "\nThe animal named Waldo (Genus: Canis, Species: Familiaris) says:\n\tWOOF WOOF\n",
        "Its breed is German Shepherd and its color is black.\n",
        "\nThe animal named Pluto (Genus: Canis, Species: Familiaris) says:\n\tWOOF WOOF\n",
        "Its breed is Animated and its color is tan.\n",
        "\nThe animal named Elvis (Genus: Canis, Species: Familiaris) says:\n\tWOOF WOOF\n",
        "Its breed is Hounddog and its color is brown.\n",
        "\nThe animal named Spike (Genus: Canis, Species: Familiaris) says:\n\tWOOF WOOF\n",
        "Its breed is Bulldog and its color is black.\n",
        "Total animal population is currently 9.\n\n",
    );
    assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, want));
    // hellocpp: the C++ bindings (ADR-0061), `new` through somNewNoInit
    // and the constructor's somDefaultInit.
    let (out, code) = run_sample("samples/som_test/hellocpp.exe", 15);
    assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, "Hello, World from SOM (C++ version)\n"));
    // sompp: a C++ class derived from hellocpp's Hello. somInit runs once
    // however many C++ constructors run, overrides are reached through a
    // Hello pointer, `delete` calls somDestruct, and a stack object is no
    // SOM object.
    let (out, code) = run_sample("samples/som_test/sompp.exe", 15);
    let hello = "Hello, World from SOM (C++ version)\n";
    let want = [
        "Loud::somInit\n", "LOUD: ", hello,
        "class Loud, isA Hello 1, instance of Hello 0, of Loud 1\n",
        "Loud::somUninit after 1 greeting(s)\n", "deleted: 0\n",
        "Loud::somInit\n", "LOUD: ", hello, "LOUD: ", hello, "shout -> 2\n",
        "Loud::somUninit after 2 greeting(s)\n",
        hello, "a Hello is a Loud: 0\n",
        "stack object is a SOM object: 0\n", "done\n",
    ].concat();
    assert_eq!((code, out.replace("\r\n", "\n")), (0, want));
    // findcls (ADR-0062, ADR-0063): somFindClass loads greeter.dll by the
    // class's name and calls its SOMInitModule; somFindClsInFile through
    // the program's SOMLoadModule loads echoes.dll (EchoNewClass);
    // somUnregisterClass; somUnloadClassFile through the program's
    // SOMDeleteModule, then echoes.dll loaded afresh (its memory zeroed,
    // so EchoNewClass builds the class again); the program's
    // SOMOutCharRoutine and SOMError; the default SOMError ends the
    // program on the fatal code 49.
    let (out, code) = run_sample("samples/som_test/findcls.exe", 15);
    let want = concat!(
        "SOMInitModule(1, 2, Greeter)\n", "found Greeter\n", "Greeter Greeter says hello\n",
        "again: the same class\n",
        "SOMLoadModule(Echo, echoes, SOMInitModule, 3, 4)\n", "EchoNewClass(3, 4)\n", "  -> 0, a module\n",
        "found Echo\n", "echo echo\n",
        "Nowhere: not found, its file would be Nowhere\n",
        "unregister Greeter: 0\n", "unregister Greeter again: 1\n",
        "unload SOMObject: 1\n",
        "SOMDeleteModule(echoes) -> 0\n", "unload Echo's file: 0\n",
        "EchoNewClass(3, 4)\n", "found Echo again\n", "again again\n",
        "QUIET 7\n", "quiet 8\n", "my SOMError: code 20012, with a place\n", "a fatal error next\n",
    );
    assert_eq!((code, out.replace("\r\n", "\n").as_str()), (49, want));
}

/// som_ordinal_test (ADR-0070): a program that imports SOM.DLL by number,
/// as one linked against IBM's som.lib does — ordinals 1–47 are IBM's SOM
/// 1.0 exports as osFree lists them. The data imports (ClassData,
/// CClassData, SOMClassMgrObject, the runtime variables) and the functions
/// (NewClass, somParentResolve, the id registry, the printing calls) each
/// reach the right entry.
#[test]
fn test_som_imports_by_ibm_ordinal() {
    if !kvm_available() || !sample_exists("samples/som_ordinal_test/somord.exe") { return; }
    let (out, code) = run_sample("samples/som_ordinal_test/somord.exe", 15);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("som_ordinal_test: ") && !l.starts_with("som_ordinal_test: done")).collect();
    assert!(checks.len() >= 30, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("som_ordinal_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// som_layout_test (ADR-0072): IBM's SOM layouts as a program built with
/// IBM's bindings reads them — ClassData tokens at IBM's release-order
/// offsets, the somMethodTab header, CClassData.parentMtab as a
/// somParentMtabStruct (own table, then the parents'), somParentNumResolve,
/// the SOMClass methods of the release order, a lacking method raising
/// SOMERROR_NotImplementedYet as a warning, somTestCls and somCheckArgs.
#[test]
fn test_som_layouts_follow_ibm_s() {
    if !kvm_available() || !sample_exists("samples/som_layout_test/somlay.exe") { return; }
    let (out, code) = run_sample("samples/som_layout_test/somlay.exe", 15);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("som_layout_test: ") && !l.starts_with("som_layout_test: done")).collect();
    assert!(checks.len() >= 25, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("som_layout_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// som_build_test (ADR-0073): classes built by somBuildClass from static
/// class information, as code from IBM's SOM compiler builds them —
/// methods and their tokens, an override by descriptor, a public data
/// token, a procedure entry, a class init function, CClassData, a subclass
/// with a parent call, a class in a DLL that somFindClass loads, and
/// nonstatic (not overridden, reintroduced) and dynamic methods from a
/// general method table.
#[test]
fn test_som_classes_built_from_static_class_info() {
    if !kvm_available() || !sample_exists("samples/som_build_test/somb.exe") { return; }
    let (out, code) = run_sample("samples/som_build_test/somb.exe", 15);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("som_build_test: ") && !l.starts_with("som_build_test: done")).collect();
    assert!(checks.len() >= 28, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("som_build_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// dllinit_test (ADR-0063): goodinit.dll initializes before main;
/// DosLoadModule of badinit.dll fails with ERROR_INIT_ROUTINE_FAILED; a full
/// OS/2 path on drive C loads that very file, another module than the one
/// of its name beside the program (ADR-0247); DosQueryProcAddr by name
/// finds a resident-names export; names leading out of drive C are not
/// found. badstart.exe, which imports badinit.dll, does not start.
#[test]
fn test_dll_initialization_and_module_names() {
    if !can_run("samples/dllinit_test/dllinit.exe") || !can_run("samples/dllinit_test/goodinit.dll") { return; }
    let data = tempfile::tempdir().expect("tempdir");
    let libs = data.path().join("warpine/drive_c/LIBS");
    std::fs::create_dir_all(&libs).unwrap();
    std::fs::copy(sample_path("samples/dllinit_test/goodinit.dll"), libs.join("GOODINIT.DLL")).expect("goodinit.dll built");
    let home = data.path().to_str().unwrap();
    let (out, code) = run_sample_env("samples/dllinit_test/dllinit.exe", 15, &[("XDG_DATA_HOME", home)]);
    let want = concat!(
        "goodinit: initialized\n", "main: GoodValue() = 42\n",
        "DosLoadModule(BADINIT) = 295, handle 0\n",
        "DosLoadModule(BADINIT) again = 295, handle 0\n", "DosQueryModuleHandle(BADINIT) = 123\n", "goodinit: initialized\n",
        "DosLoadModule(C:\\LIBS\\GOODINIT.DLL) = 0, another module\n",
        "DosQueryProcAddr(GoodValue) = 0, value 42\n",
        "DosLoadModule(outside drive C) = 3\n", "DosLoadModule(..\\GOODINIT) = 3\n",
    );
    assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, want));
    // ERROR_INIT_ROUTINE_FAILED (295) as the process's result; the host
    // sees its low byte.
    let (out, code) = run_sample("samples/dllinit_test/badstart.exe", 15);
    assert_eq!((code, out.as_str()), (295 & 0xFF, ""));
}

/// dllload_test (ADR-0219): threads that load DLLs at the same time get
/// them initialized, once; a load that fails, on either thread or through
/// an import, leaves nothing; DLLs whose initializations load each other
/// do not block; imports go with their last importer.
#[test]
fn dlls_load_from_any_thread() {
    if !can_run("samples/dllload_test/dllload_test.exe") || !sample_exists("samples/dllload_test/circleb.dll") { return; }
    let (out, code) = run_sample("samples/dllload_test/dllload_test.exe", 30);
    assert!(!out.contains("FAIL") && out.contains("dllload_test: done"), "{out}");
    assert_eq!((code, out.matches("ok   ").count()), (0, 13), "{out}");
    // The importer's termination first, then its import's, each once a load.
    assert_eq!(out.matches("user: terminated\r\nslowa: terminated").count(), 2, "{out}");
    assert!(!out.contains("slowbad: terminated"), "never initialized:\n{out}");
}

/// What dll_circle_test and dll_circle_start say (ADR-0253), at either
/// width: each of a pair reaches the other, the one asked for is
/// initialized last and terminated first, and one that fails takes the
/// other with it.
const CIRCLE_OUTPUT: &str = "\
pairb: initialized, its partner is 1
paira: initialized, its partner is 2
ok   one of a pair loads
ok   and the other with it
ok   each calls the other
ok   only a load of its own can be freed
paira: terminated, its partner is 2
pairb: terminated, its partner is 1
ok   both go with the load
paira: initialized, its partner is 2
pairb: initialized, its partner is 1
ok   the other way round too
ok   both stay while the program uses one
pairb: terminated, its partner is 1
paira: terminated, its partner is 2
ok   and go then
badb: initialized, its partner is 1
bada: fails, its partner is 2
badb: terminated, its partner is 1
ok   one fails: the pair does not load
ok   nor stays anything of it
bada: fails, its partner is 2
ok   nor by the other one's name
dll_circle_test: done
";
const CIRCLE_START_OUTPUT: &str = "\
pairb: initialized, its partner is 1
paira: initialized, its partner is 2
ok   a program starts with a pair it imports
dll_circle_start: done
";

#[test]
fn dlls_import_from_each_other() {
    for (program, want) in [("dll_circle_test", CIRCLE_OUTPUT), ("dll_circle_start", CIRCLE_START_OUTPUT)] {
        let sample = format!("samples/dll_circle_test/{program}.exe");
        if !can_run(&sample) || !sample_exists("samples/dll_circle_test/badb.dll") { return; }
        let (out, code) = run_sample(&sample, 15);
        assert_eq!((out.replace("\r\n", "\n").as_str(), code), (want, 0), "{program}");
    }
}

/// Two threads load the two of a pair at the same time: each waits until
/// both are ready, or gets neither.
#[test]
fn two_threads_load_dlls_that_import_from_each_other() {
    let sample = "samples/dll_circle_test/dll_circle_test.exe";
    if !can_run(sample) || !sample_exists("samples/dll_circle_test/badb.dll") { return; }
    let (out, code) = run_sample_args(sample, &["threads"], 60, &[]);
    assert!(code == 0 && !out.contains("FAIL") && out.matches("ok   ").count() == 2, "{code}: {out}");
}

/// alloc_test: DosAllocMem / DosFreeMem round-trip.
#[test]
fn test_alloc_test() {
    if !can_run("samples/alloc_test/alloc_test.exe") { return; }
    let (out, code) = run_sample("samples/alloc_test/alloc_test.exe", 15);
    assert_eq!(code, 0, "alloc_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("Alloc succeeded"),        "missing 'Alloc succeeded':\n{out}");
    assert!(out.contains("Data in allocated memory"), "missing data check:\n{out}");
    assert!(out.contains("Free succeeded"),          "missing 'Free succeeded':\n{out}");
    assert!(out.contains("TIB free refused: ok"),    "DosFreeMem of the TIB (ADR-0193 rule 3):\n{out}");
}

/// Guest ASLR, opt-in (ADR-0125 addendum 2026-12-13): with
/// `WARPINE_ASLR=1` each process's allocator starts at a random page; the
/// allocation sample and a whole program run as before, twice.
#[test]
fn programs_run_with_guest_aslr() {
    for sample in ["samples/alloc_test/alloc_test.exe", "samples/hello/hello.exe"] {
        if !can_run(sample) { continue; }
        for _ in 0..2 {
            let (out, code) = run_sample_env(sample, 15, &[("WARPINE_ASLR", "1")]);
            assert_eq!(code, 0, "{sample} with WARPINE_ASLR=1 exited with {code}\n{out}");
        }
    }
    if can_run("samples/alloc_test/alloc_test.exe") {
        let (out, _) = run_sample_env("samples/alloc_test/alloc_test.exe", 15, &[("WARPINE_ASLR", "1")]);
        assert!(out.contains("Alloc succeeded") && out.contains("Free succeeded"), "{out}");
    }
}

/// nls_test: DosQueryCp, DosQueryCtryInfo, DosGetDateTime, DosMapCase.
#[test]
fn test_nls() {
    if !can_run("samples/nls_test/nls_test.exe") { return; }
    let (out, code) = run_sample("samples/nls_test/nls_test.exe", 15);
    assert_eq!(code, 0, "nls_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("All tests PASSED!"), "NLS tests failed:\n{out}");
    // Spot-check individual API results
    assert!(out.contains("DosQueryCp returns 0 OK"),       "DosQueryCp:\n{out}");
    assert!(out.contains("DosQueryCtryInfo returns 0 OK"), "DosQueryCtryInfo:\n{out}");
    assert!(out.contains("DosMapCase converts to HELLO OK"), "DosMapCase:\n{out}");
    // NLS ordinals 6 and 8 (<bseord.h>): DosQueryDBCSEnv used to be answered
    // with country information.
    assert!(out.contains("CP932 lead bytes 81-9F, E0-FC, then 0,0 OK"), "DosQueryDBCSEnv:\n{out}");
    assert!(out.contains("short buffer: ERROR_NLS_TABLE_TRUNCATED OK"), "truncation:\n{out}");
    assert!(out.contains("'a' and 'A' weigh the same OK"), "DosQueryCollate:\n{out}");
}

/// The country and starting codepage come from WARPINE_COUNTRY /
/// WARPINE_CODEPAGE (else the host locale): a non-US country and a DBCS
/// codepage reach DosQueryCp / DosQueryCtryInfo, and the Watcom C runtime
/// starts normally with them (its start-up DosQueryDBCSEnv call used to
/// hang it for every non-US country).
#[test]
fn test_country_and_codepage_from_the_environment() {
    if !can_run("samples/nls_test/nls_test.exe") { return; }
    let (out, code) = run_sample_env("samples/nls_test/nls_test.exe", 15,
                                     &[("WARPINE_COUNTRY", "81"), ("WARPINE_CODEPAGE", "932")]);
    assert_eq!(code, 0, "nls_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("codepage[0]=932"), "DosQueryCp:\n{out}");
    assert!(out.contains("country=81"), "DosQueryCtryInfo country:\n{out}");
    assert!(out.contains("All tests PASSED!"), "NLS tests failed:\n{out}");
    // The yen sign was code page 437's byte in all of them.
    let out = out.replace('\r', "");
    for line in ["currency in 437: 9D\n", "currency in 932: 81 8F\n", "currency in 950: A2 44\n", "currency in 1252: A5\n", "currency in 866: 4A 50 59\n"] {
        assert!(out.contains(line), "{line}{out}");
    }
}

/// locale_test (ADR-0233): texts in one language, dates and money of
/// another region, and the session's locale changed under the program.
#[test]
fn a_program_speaks_one_language_and_counts_in_another_region() {
    const SAMPLE: &str = "samples/locale_test/locale_test.exe";
    if !can_run(SAMPLE) { return; }
    check_locale_test(Path::new(&sample_path(SAMPLE)));
}

/// locale_test's checks, whatever built `exe`.
fn check_locale_test(exe: &Path) {
    let dir = tempfile::tempdir().expect("tempdir");
    // By CONFIG.SYS, whose place the session's locale takes: Warpine's
    // settings would win over what the program sets (ADR-0233).
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).expect("drive C");
    std::fs::write(drive_c.join("CONFIG.SYS"), "COUNTRY=081,C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\nSET LANG=zh_TW\r\n").expect("CONFIG.SYS");
    let out = Command::new("timeout").arg("30").arg(warpine()).arg("--codepage=1208").arg(exe)
        .envs(PINNED_ENV.iter().copied()).envs(NO_PINNED_LOCALE.iter().copied())
        .env("XDG_DATA_HOME", dir.path()).stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    for line in ["今天是 2026/12/26，餘額 ¥98,765。", "本日は26.12.2026、残高は¥98.765です。", "locale_test: done 21/21"] {
        assert!(text.contains(line), "{line}: {text}{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// thread_end_test (ADR-0248): what a thread runs when it ends
/// (`WrpAtThreadEnd`), each way for it to end.
#[test]
fn test_thread_end_routines() {
    const SAMPLE: &str = "samples/thread_end_test/thread_end_test.exe";
    if !can_run(SAMPLE) { return; }
    check_thread_end_test(Path::new(&sample_path(SAMPLE)));
}

/// thread_end_test's checks, whatever built `exe`: the last thread's exit
/// code is the process's.
fn check_thread_end_test(exe: &Path) {
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[]);
    assert!(!out.contains("FAIL") && out.matches("ok   ").count() == 9 && out.contains("thread_end_test: done"), "{out}");
    assert_eq!(code, 7, "{out}");
}

/// uni_test (ADR-0234): LIBUNI's locales, characters and strings.
#[test]
fn libuni_answers_in_the_users_locales() {
    const SAMPLE: &str = "samples/uni_test/uni_test.exe";
    if !can_run(SAMPLE) { return; }
    check_uni_test(Path::new(&sample_path(SAMPLE)), &[]);
}

/// uni_test's checks, whatever built `exe`, for a reader of Chinese in Japan.
fn check_uni_test(exe: &Path, env: &[(&str, &str)]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new("timeout").arg("60").arg(warpine()).args(["--language=zh_TW", "--country=JP", "--codepage=1208"]).arg(exe)
        .envs(PINNED_ENV.iter().copied()).envs(NO_PINNED_LOCALE.iter().copied()).envs(env.iter().copied())
        .env("XDG_DATA_HOME", dir.path()).stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    for line in ["中文, 日本: 土曜日, %Y年%m月%d日, ¥", "uni_test: done 72/72"] {
        assert!(text.contains(line), "{line}: {text}{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// A reader of Chinese who lives in Japan (ADR-0233), by the settings and
/// by the host's variables: Japan's country and formats, Chinese's code
/// page.
#[test]
fn a_language_and_a_region_reach_a_program_apart() {
    const SAMPLE: &str = "samples/nls_test/nls_test.exe";
    if !can_run(SAMPLE) { return; }
    let japan = ["LC_TIME", "LC_MONETARY", "LC_NUMERIC"].map(|v| (v, "ja_JP.UTF-8"));
    // With the languages after the first too (ADR-0236).
    for (options, host, list) in [(&["--language=zh_TW", "--country=JP"][..], &[("LANG", "en_US.UTF-8"), ("LANGUAGE", "de:fr")][..], None),
                                  (&["--language=zh_TW:ja:en", "--country=JP"], &[], Some("LANGUAGE=zh_TW:ja_JP:en_US\n")),
                                  (&[], &[&[("LANG", "zh_TW.UTF-8")], &japan[..]].concat(), None),
                                  (&[], &[&[("LANG", "zh_TW.UTF-8"), ("LANGUAGE", "zh_TW:ja_JP")], &japan[..]].concat(), Some("LANGUAGE=zh_TW:ja_JP\n"))] {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cmd = Command::new("timeout");
        cmd.arg("30").arg(warpine()).args(options).arg(sample_path(SAMPLE)).envs(PINNED_ENV.iter().copied())
            .env("XDG_DATA_HOME", dir.path()).stdin(Stdio::null());
        let output = |cmd: &mut Command| {
            for v in ["WARPINE_COUNTRY", "WARPINE_CODEPAGE", "WARPINE_LANGUAGE", "LANGUAGE", "LC_ALL", "LC_CTYPE", "LC_MESSAGES", "LC_COLLATE", "LC_TIME", "LC_MONETARY", "LC_NUMERIC"] {
                cmd.env_remove(v);
            }
            let out = cmd.envs(host.iter().copied()).output().expect("run warpine");
            String::from_utf8_lossy(&out.stdout).replace('\r', "")
        };
        let text = output(&mut cmd);
        for line in ["codepage[0]=950\n", "country=81\n", "fsDateFmt=2\n", "currency in 950: A2 44\n", "All tests PASSED!"] {
            assert!(text.contains(line), "{options:?} {line}{text}");
        }
        // The environment programs start with says it too.
        let mut cmd = Command::new("timeout");
        cmd.arg("30").arg(warpine()).args(options).args(["--headless=on", "CMD.EXE", "/C", "SET"]).envs(PINNED_ENV.iter().copied())
            .env("XDG_DATA_HOME", dir.path()).stdin(Stdio::null());
        let text = output(&mut cmd);
        for line in ["LANG=zh_TW\n", "LC_TIME=ja_JP\n", "LC_MONETARY=ja_JP\n", "LC_NUMERIC=ja_JP\n"] {
            assert!(text.contains(line), "{options:?} {line}{text}");
        }
        assert!(!text.contains("UTF-8") && !text.contains("LC_CTYPE"), "{text}");
        match list {
            Some(l) => assert!(text.contains(l), "{l}{text}"),
            None => assert!(!text.contains("LANGUAGE"), "{text}"),
        }
    }
}

/// A program built long ago, by Open Watcom's compilers, translated from
/// outside (ADR-0236): pm_frame_accel_test compares the texts it loads
/// with its own, so its checks name what it got instead.
#[test]
fn a_built_program_is_translated_by_files_beside_it() {
    let sample = sample_path("samples/pm_frame_accel_test/pm_frame_accel_test.exe");
    if !kvm_available() || !Path::new(&sample).exists() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::copy(&sample, dir.path().join("accel.exe")).unwrap();
    std::fs::create_dir_all(dir.path().join("lang/ja")).unwrap();
    let source = dir.path().join("accel.rc");
    std::fs::write(&source, "CODEPAGE 1208\nMESSAGETABLE\nBEGIN\n 17, \"十七\"\nEND\nSTRINGTABLE\nBEGIN\n 5, \"五番目の文字列\"\nEND\n").unwrap();
    let made = Command::new(env!("CARGO_BIN_EXE_os2rc")).arg(&source).arg("-o").arg(dir.path().join("lang/ja/Accel.res")).output().expect("os2rc");
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let run = |language: &str| {
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(format!("--language={language}")).arg(dir.path().join("accel.exe"))
            .envs(PINNED_ENV.iter().copied()).env("WARPINE_LANGUAGE", language).env("WARPINE_CODEPAGE", "932")
            .env("XDG_DATA_HOME", dir.path()).env("WARPINE_DESKTOP", "local").env("RUST_LOG", "error")
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env_remove("WARPINE_HEADLESS")
            .stdin(Stdio::null()).output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let english = run("en_US:ja");
    assert!(english.contains("WinLoadString: ok") && english.contains("WinLoadMessage: ok"), "{english}");
    let japanese = run("ja");
    assert!(japanese.contains("WinLoadString: FAIL got 14 want 11") && japanese.contains("WinLoadMessage: FAIL got 4 want 9"),
            "two bytes a character in code page 932:\n{japanese}");
}

/// CMD.EXE speaks the first of the user's languages that its code page can
/// write (ADR-0237): after `CHCP 437` that is English.
#[test]
fn cmd_speaks_the_users_language_where_the_code_page_can() {
    if !kvm_available() { return; }
    let run = |language: &str, codepage: &str| {
        let home = tempfile::tempdir().expect("tempdir");
        let drive = home.path().join("warpine/drive_c");
        std::fs::create_dir_all(&drive).unwrap();
        std::fs::write(drive.join("T.CMD"), "@echo off\r\nmd A\r\ntype NONE 2>&1\r\nnope {x} 2>&1\r\ntree\r\nchcp 437\r\ntype NONE 2>&1\r\nchcp\r\n").unwrap();
        let out = Command::new("timeout").arg("30").arg(warpine()).args(["--headless=on", "CMD.EXE", "/C", "T.CMD"])
            .envs(PINNED_ENV.iter().copied()).env("WARPINE_LANGUAGE", language).env("WARPINE_CODEPAGE", codepage)
            .env("XDG_DATA_HOME", home.path()).env("XDG_RUNTIME_DIR", home.path()).env("RUST_LOG", "error")
            .stdin(Stdio::null()).output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).replace('\r', "")
    };
    const ENGLISH: &str = "The system cannot find the file specified.\nActive code page: 437\n";
    let japanese = run("ja_JP", "932");
    assert!(japanese.starts_with("指定されたファイルが見つかりません。\n'nope' は内部コマンドでも外部コマンドでもありません。\n"), "{japanese}");
    // The names stand in one column, 18 cells in.
    assert!(japanese.contains("\nサブディレクトリ: A\n                  TMP\n"), "{japanese}");
    assert!(japanese.ends_with(ENGLISH), "{japanese}");
    // Its second language, where only that one can be written.
    let second = run("zh_TW:ja_JP", "932");
    assert!(second.starts_with("指定されたファイルが見つかりません。\n"), "{second}");
    let mandarin = run("zh_TW:ja_JP", "950");
    assert!(mandarin.starts_with("系統找不到指定的檔案。\n") && mandarin.ends_with(ENGLISH), "{mandarin}");
}

/// dbcs_test: DosQueryDBCSEnv after DosSetProcessCp(932) (NLS 6), then
/// VioWrtCellStr (VIOCALLS 10) of a Shift-JIS pair and VioCheckCharType
/// (VIOCALLS 75, os2386.lib VIO16CHECKCHARTYPE) classifying its cells.
#[test]
fn test_dbcs_env_and_vio_char_types() {
    if !kvm_available() || !sample_exists("samples/dbcs_test/dbcs_test.exe") { return; }
    let (out, code) = run_sample("samples/dbcs_test/dbcs_test.exe", 15);
    assert!(out.contains("All tests PASSED!"), "dbcs_test failed (exit {code}):\n{out}");
    for line in ["CP932 range (0x81,0x9F) present OK",
                 "col 0 classified as DBCS-lead (type==2) OK",
                 "col 1 classified as DBCS-trail (type==3) OK",
                 "VioWrtTTY of split SJIS returns 0 OK",
                 "DosSetProcessCp(943) returns 0 OK",
                 "CP1381 lead bytes 0x8C-0xFE OK"] {
        assert!(out.contains(line), "missing '{line}':\n{out}");
    }
    // Without a window VioWrtTTY's text goes to standard output, a pair
    // split over two writes whole; what is written to cells does not
    // (ADR-0221; `gui_vio_dbcs_screen` looks at the cells).
    assert!(out.contains("あ") && out.contains("→"), "VioWrtTTY's DBCS pairs not written:\n{out}");
    assert!(!out.contains("漢"), "VioWrtCharStrAtt wrote to standard output:\n{out}");
}

/// screen_test: the screen's mode and cursor, to a stream too.
#[test]
fn test_screen_mode_and_cursor() {
    let sample = "samples/screen_test/screen_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample(sample, 30);
    assert!(code == 0 && out.contains("All tests PASSED!"), "exit code {code}:\n{out}");
}

/// vio_palette_test: VioSetState's palette register and blink mode,
/// VioSetCp keeping the screen's bytes (ADR-0012 addendum).
#[test]
fn test_vio_palette_blink_and_code_page() {
    let sample = "samples/vio_palette_test/vio_palette_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 15);
    assert!(out.contains("Passed: 6") && out.contains("Failed: 0"), "vio_palette_test (exit {code}):\n{out}");
}

/// vio_palette_test full-screen: palette register 1 set to EGA 0x24 makes
/// background 1 bright red; in blink mode attribute 0x9F's background is 1
/// too (not bright 9).
#[test]
fn gui_vio_palette_and_blink_mode() {
    let sample = "samples/vio_palette_test/vio_palette_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script(sample, None, &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, _, rgb) = vio_cells(&frames.remove(0));
    let pel = |x: usize, y: usize| { let i = 3 * (y * w + x); [rgb[i], rgb[i + 1], rgb[i + 2]] };
    const BRIGHT_RED: [u8; 3] = [0xFF, 0x00, 0x00];
    assert_eq!(pel(1, 1), BRIGHT_RED, "row 0: background 1 from palette register 1");
    assert_eq!(pel(1, 17), BRIGHT_RED, "row 1: blink mode drops the background's bright bit");
}

/// vio_rows_test (round nine C1): a text mode of 50 rows is in 8 × 8 cells
/// (VioGetMode's vertical resolution 400, the current font's 8 × 8).
#[test]
fn test_vio_mode_of_50_rows() {
    let sample = "samples/vio_rows_test/vio_rows_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 15);
    assert!(out.contains("Passed: 4") && out.contains("Failed: 0"), "vio_rows_test (exit {code}):\n{out}");
}

/// vio_rows_test full-screen: the 80 × 50 screen is 640 × 400 pels of
/// 8 × 8 cells, "TOP" on blue in row 0, "MIDDLE" on green in row 25,
/// "BOTTOM" on red in row 49 (y 392), drawn in the 8 × 8 ROM font;
/// compared with `tests/golden/vio_rows_screen.sig`.
#[test]
fn gui_vio_rows_screen() {
    let sample = "samples/vio_rows_test/vio_rows_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script(sample, None, &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = vio_cells(&frames.remove(0));
    assert_eq!((w, h), (640, 400), "50 rows of 8 pels");
    let pel = |x: usize, y: usize| { let i = 3 * (y * w + x); [rgb[i], rgb[i + 1], rgb[i + 2]] };
    // A cell's background shows in its last column of pels.
    assert_eq!(pel(23, 0), [0x00, 0x00, 0xAA], "row 0 on blue");
    assert_eq!(pel(47, 25 * 8), [0x00, 0xAA, 0x00], "row 25 on green, at y 200");
    assert_eq!(pel(47, 49 * 8 + 7), [0xAA, 0x00, 0x00], "row 49 on red, at y 392");
    assert_eq!(pel(47, 26 * 8), [0x00, 0x00, 0x00], "row 26 blank");
    let sig = tile_signature(w, h, &rgb);
    let golden_path = Path::new("tests/golden/vio_rows_screen.sig");
    if std::env::var_os("WARPINE_UPDATE_GOLDEN").is_some() {
        std::fs::write(golden_path, signature_to_text(w, h, &sig)).unwrap();
        return;
    }
    let golden = std::fs::read_to_string(golden_path).expect("missing tests/golden/vio_rows_screen.sig");
    let (_, _, gsig) = signature_from_text(&golden);
    let diff = differing_tiles(&sig, &gsig);
    assert!(diff.is_empty(), "{} tiles differ from {}: {:?}", diff.len(), golden_path.display(), &diff[..diff.len().min(12)]);
}

/// dbcs_test full-screen: the DBCS screen of its test 9 drawn with GNU
/// Unifont — 漢 in its 16 × 16 glyph and ○ (8 × 16 only in Unifont) centred
/// in its double cell, both in white on row 0; あ→ on row 1 — compared with
/// `tests/golden/vio_dbcs_screen.sig` (`WARPINE_UPDATE_GOLDEN=1` rewrites it).
#[test]
fn gui_vio_dbcs_screen() {
    let sample = "samples/dbcs_test/dbcs_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script(sample, None, &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = vio_cells(&frames.remove(0));
    assert_eq!((w, h), (640, 400));
    // White pels in a cell span of row 0 (cells of 8 × 16 pels).
    let white_in = |cols: std::ops::Range<usize>| (0..16).flat_map(|y| cols.clone().map(move |x| (x, y)))
        .filter(|&(x, y)| { let i = 3 * (y * w + x); rgb[i..i + 3] == [0xFF; 3] }).count();
    assert!(white_in(0..16) > 40, "漢 not drawn");
    assert!(white_in(16..32) > 10, "○ (a narrow-only glyph) not drawn");
    assert_eq!(white_in(16..20) + white_in(28..32), 0, "○ centred: its outer 4 pels are blank");
    let sig = tile_signature(w, h, &rgb);
    let golden_path = Path::new("tests/golden/vio_dbcs_screen.sig");
    if std::env::var_os("WARPINE_UPDATE_GOLDEN").is_some() {
        std::fs::write(golden_path, signature_to_text(w, h, &sig)).unwrap();
        return;
    }
    let golden = std::fs::read_to_string(golden_path).expect("missing tests/golden/vio_dbcs_screen.sig");
    let (_, _, gsig) = signature_from_text(&golden);
    let diff = differing_tiles(&sig, &gsig);
    assert!(diff.is_empty(), "{} tiles differ from {}: {:?}", diff.len(), golden_path.display(), &diff[..diff.len().min(12)]);
}

/// kbd_relay_test (ADR-0014 addendum): a VIO program in a window starts
/// CMD.EXE with EXEC_SYNC — a child process — which gets the window's keys
/// while it runs: the typed `echo relayed> C:\RELAY.TXT` writes the file
/// and `exit` ends it; then the program reads `z` itself. Then the same for
/// a child started with EXEC_ASYNCRESULT (round four: an asynchronous
/// child read the host's input), and `y`; last (round nine C4) a child
/// `DosExecPgm` starts with a file on handle 0 (`ChildStdio::Host`) reads a
/// line of it and `w` from the window beside it. The bottom row green (red
/// on any failure). The picture was looked at.
#[test]
fn gui_a_child_gets_its_parents_window_keys() {
    let sample = "samples/kbd_relay_test/kbd_relay_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script(sample, None, &["screen"], |d| {
        // The sample on drive C, for the pipeline (round five: its first
        // program reads the window's keys).
        let drive_c = d[0].parent().unwrap().join("warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        std::fs::copy(sample_path(sample), drive_c.join("KRT.EXE")).unwrap();
        format!("2500 text echo relayed> C:\\RELAY.TXT\n4000 key enter\n\
                 5000 text C:\\KRT.EXE line | C:\\KRT.EXE copy > C:\\PIPE.TXT\n6500 key enter\n8000 text piped\n8600 key enter\n\
                 10000 text exit\n10600 key enter\n\
                 13000 text z\n15500 text echo async> C:\\ASYNC.TXT\n17000 key enter\n18000 text exit\n18600 key enter\n\
                 21000 text y\n24000 text w\n27000 dump {}\n27100 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = vio_cells(&frames.remove(0));
    let pel = |x: usize, y: usize| { let i = 3 * (y * w + x); [rgb[i], rgb[i + 1], rgb[i + 2]] };
    const CGA_GREEN: [u8; 3] = [0x00, 0xAA, 0x00];
    assert_eq!(pel(2, h - 2), CGA_GREEN, "the bottom row is green: the child got the keys, the parent the last one");
}

/// vio_utf8_test (ADR-0184 step 2): with `WARPINE_CODEPAGE=1208` VIO writes
/// split UTF-8 into characters, a wide one over two cells (VioCheckCharType
/// 2 / 3), and reads give the characters back in UTF-8; the TTY write's
/// text goes to standard output as it is.
#[test]
fn test_vio_in_utf8() {
    let sample = "samples/vio_utf8_test/vio_utf8_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample_env(sample, 15, &[("WARPINE_CODEPAGE", "1208")]);
    assert!(out.contains("Passed: 13") && out.contains("Failed: 0"), "vio_utf8_test (exit {code}):\n{out}");
    assert!(out.contains("→ é"), "VioWrtTTY's text not written:\n{out}");
}

/// vio_utf8_test keys (ADR-0184 step 3): typed UTF-8 reaches KbdCharIn as
/// a key packet a byte — अ's lead byte 0xE0 not taken for an extended
/// key's — and KbdStringIn's Backspace takes é back whole.
#[test]
fn test_kbd_in_utf8() {
    let sample = "samples/vio_utf8_test/vio_utf8_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample_with_input(sample, &["keys"], 20, &[("WARPINE_CODEPAGE", "1208")], "अ日é\x7fx\r".as_bytes());
    assert!(out.contains("Passed: 3") && out.contains("Failed: 0"), "vio_utf8_test keys (exit {code}):\n{out}");
}

/// vio_utf8_test linked with `lx-link --utf8` (ADR-0184 step 4, by
/// `samples/build_sdk.sh` for GCC and clang): the program opts in by itself,
/// over the pinned `WARPINE_CODEPAGE=437`.
#[test]
fn test_vio_in_utf8_by_link_flag() {
    let sample = "samples/vio_utf8_test/vio_utf8_test_u8.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 15);
    assert!(out.contains("codepage=1208") && out.contains("Passed: 13") && out.contains("Failed: 0"),
            "vio_utf8_test_u8 (exit {code}):\n{out}");
}

/// A package whose manifest says `codepage = "utf-8"` (ADR-0184 step 4):
/// vio_utf8_test, not linked with `--utf8`, runs opted in from its `.WAP`.
#[test]
fn a_package_opts_its_program_in_to_utf8() {
    const SAMPLE: &str = "samples/vio_utf8_test/vio_utf8_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, state, run) = (dir.path().join("home"), dir.path().join("state"), dir.path().join("run"));
    let drive_c = home.join("warpine/drive_c");
    for d in [drive_c.clone(), state.clone(), run.clone()] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("UTF8.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nformat = \"2\"\nid = \"org.warpine.tests.utf8\"\nname = \"UTF-8\"\n\
        version = \"1\"\nprogram = \"UTF8.EXE\"\ncodepage = \"utf-8\"\n").unwrap();
    let wap = drive_c.join("UTF8.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(&wap)
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("codepage=1208") && text.contains("Passed: 13") && text.contains("Failed: 0"),
            "the package's program:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
}

/// vio_utf8_test full-screen: 漢字 in Unifont's 16 × 16 glyphs over two
/// cells each, then " UTF-8", in white on row 0; → é on row 1 — compared
/// with `tests/golden/vio_utf8_screen.sig` (looked at).
#[test]
fn gui_vio_utf8_screen() {
    let sample = "samples/vio_utf8_test/vio_utf8_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script_env(sample, None, &[("WARPINE_CODEPAGE", "1208")], &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = vio_cells(&frames.remove(0));
    assert_eq!((w, h), (640, 400));
    let white_in = |cols: std::ops::Range<usize>| (0..16).flat_map(|y| cols.clone().map(move |x| (x, y)))
        .filter(|&(x, y)| { let i = 3 * (y * w + x); rgb[i..i + 3] == [0xFF; 3] }).count();
    assert!(white_in(0..16) > 40 && white_in(16..32) > 40, "漢字 not drawn over two cells each");
    assert!(white_in(40..48) > 10, "the U of UTF-8 not in cell 5");
    let sig = tile_signature(w, h, &rgb);
    let golden_path = Path::new("tests/golden/vio_utf8_screen.sig");
    if std::env::var_os("WARPINE_UPDATE_GOLDEN").is_some() {
        std::fs::write(golden_path, signature_to_text(w, h, &sig)).unwrap();
        return;
    }
    let golden = std::fs::read_to_string(golden_path).expect("missing tests/golden/vio_utf8_screen.sig");
    let (_, _, gsig) = signature_from_text(&golden);
    let diff = differing_tiles(&sig, &gsig);
    assert!(diff.is_empty(), "{} tiles differ from {}: {:?}", diff.len(), golden_path.display(), &diff[..diff.len().min(12)]);
}

/// vio_box_test (ADR-0178 and its addendum): code page 437's frames —
/// double, single and both mixed kinds — and its blocks and shades,
/// written with VioWrtCharStr and read back. In a window at 1× (GNU
/// Unifont) the screen matches `vio_box.sig`; at 1.5× (IBM Plex Mono, the
/// frames drawn as shapes) the host pixels match `vio_box_scale15.host.sig`.
/// Both looked at.
#[test]
fn gui_vio_box_drawing_matches_the_goldens() {
    let sample = "samples/vio_box_test/vio_box_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script(sample, Some("window"), &["screen"], |d| {
        format!("2500 dump {}\n2600 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = frames.remove(0);
    let sig = tile_signature(w, h, &rgb);
    let golden_path = Path::new("tests/golden/vio_box.sig");
    if std::env::var_os("WARPINE_UPDATE_GOLDEN").is_some() {
        std::fs::write(golden_path, signature_to_text(w, h, &sig)).unwrap();
    } else {
        let golden = std::fs::read_to_string(golden_path).expect("missing tests/golden/vio_box.sig");
        let (_, _, gsig) = signature_from_text(&golden);
        let diff = differing_tiles(&sig, &gsig);
        assert!(diff.is_empty(), "{} tiles differ from {}: {:?}", diff.len(), golden_path.display(), &diff[..diff.len().min(12)]);
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let host = dir.path().join("host.ppm");
    let env = [("WARPINE_SCALE", "1.5"), ("WARPINE_HOST_DUMP", host.to_str().unwrap())];
    let Some(_) = run_vio_script_env(sample, Some("window"), &env, &["screen"], |d| {
        format!("2500 dump {}\n2600 quit\n", d[0].display())
    }) else { return };
    let (hw, hh, hrgb) = parse_ppm(&std::fs::read(&host).expect("a host-pixel dump"));
    assert_host_golden("vio_box_scale15", hw, hh, &hrgb, 1.5);
}

/// ansi_test: ANSI escape sequences written with VioWrtTTY and DosWrite,
/// read back with VioReadCellStr / VioGetCurPos, and the cursor position
/// report (ESC[6n) read with KbdCharIn. Headless with a piped
/// standard output the bytes reach the pipe unchanged, and the VIO screen
/// still follows them.
#[test]
fn test_ansi_escape_sequences_headless() {
    let sample = "samples/ansi_test/ansi_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 15);
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "failures: {failures:?}\n{out}");
    assert!(out.contains("done: 0 failed"), "incomplete (exit {code}):\n{out}");
    assert!(out.contains("ok ESC[2J clears the screen") && out.contains("ok a sequence split across writes")
            && out.contains("ok ESC[6n reports ESC[7;12R"), "checks missing:\n{out}");
    assert!(out.contains("\x1b[2J"), "the escape bytes reach the pipe as they are");
    assert_eq!(code, 0);
}

/// Console output to a host pipe is text in the process codepage: CP850's
/// 0x9B reaches the pipe as "ø", CP437's as "¢".
#[test]
fn console_output_to_a_pipe_follows_the_codepage() {
    let sample = "samples/ansi_test/ansi_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, _) = run_sample_env(sample, 15, &[("WARPINE_CODEPAGE", "850")]);
    assert!(out.contains("high byte: ø"), "CP850:\n{out}");
    let (out, _) = run_sample(sample, 15);
    assert!(out.contains("high byte: ¢"), "CP437:\n{out}");
}

/// ansi_test in a VIO window (a pseudo-terminal; WARPINE_GUI_SCRIPT only
/// ends the session): the same checks on the screen the window shows. The
/// results are read from C:\ANSI_TEST.OUT.
#[test]
fn test_ansi_escape_sequences_in_a_vio_window() {
    let sample = "samples/ansi_test/ansi_test.exe";
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !sample_exists(sample) || !has_script { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_dir();
    let session = dir.path().join("session.script");
    std::fs::write(&session, "5000 quit\n").unwrap();
    let status = Command::new("script")
        .args(["-qec", &format!("timeout 30 {} {}", warpine(), sample_path(sample))])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        // Named-pipe and thread-session directories, never in the user's
        // own runtime directory.
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env("WARPINE_GUI_SCRIPT", &session)
        .env_remove("WARPINE_VIO")
        .env_remove("WARPINE_HEADLESS")
        .stdout(Stdio::null())
        .status()
        .expect("run script");
    assert!(status.success(), "ansi_test session failed: {status}");
    let drive_c = dir.path().join("warpine/drive_c");
    let file = std::fs::read_dir(&drive_c).expect("no C: drive").flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("ANSI_TEST.OUT"))
        .expect("ansi_test wrote no result file");
    let out = std::fs::read_to_string(file.path()).unwrap();
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "failures: {failures:?}\n{out}");
    assert!(out.contains("done: 0 failed"), "incomplete:\n{out}");
}

/// The built-in CMD.EXE reading commands from a pipe: once the input is
/// used up it ends (exit code 0) instead of waiting forever, `ver` names the
/// release version, and `echo … > file` writes the file on drive C.
#[test]
fn test_cmd_ends_at_the_end_of_piped_input() {
    let sample = "CMD.EXE";
    if !kvm_available() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine())
        .arg(sample_path(sample))
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env_remove("WARPINE_VIO")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn warpine");
    let output = read_while_it_runs(child.stdout.take());
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"echo piped-Qz7\r\nver\r\necho saved > out.txt\r\n").unwrap();
    } // closed: end of input
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() { break s; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("CMD.EXE kept waiting for keys after the end of its piped input");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = output.join().unwrap();
    assert_eq!(status.code(), Some(0), "exit status at the end of input:\n{out}");
    assert!(out.contains("piped-Qz7"), "the piped command ran:\n{out}");
    let ver = format!("[Builtin CMD.EXE] version {}", env!("CARGO_PKG_VERSION"));
    assert!(out.contains(&ver), "VER names the release version:\n{out}");
    let saved = std::fs::read_to_string(dir.path().join("warpine/drive_c/out.txt")).unwrap_or_default();
    assert_eq!(saved, "saved\r\n", "echo > file wrote the file");
}

/// The built-in CMD.EXE piping to an external program: `ver | find "…"`
/// starts FIND.EXE (npipe_test.exe under that name) with VER's output as
/// its standard input, which then ends; FIND prints only the matching
/// line, and the shell goes on with its own input (ADR-0077).
#[test]
fn test_cmd_pipe_to_an_external_program() {
    let sample = "CMD.EXE";
    let find = "samples/npipe_test/npipe_test.exe";
    if !kvm_available() || !sample_exists(find) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::copy(sample_path(find), drive_c.join("FIND.EXE")).unwrap();
    let mut child = Command::new(warpine())
        .arg(sample_path(sample))
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env_remove("WARPINE_VIO")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn warpine");
    let output = read_while_it_runs(child.stdout.take());
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"ver | find \"NoSuchTextZq\"\r\nver | find \"Builtin\"\r\necho pipes-done\r\n").unwrap();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() { break s; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("CMD.EXE hung in a pipeline");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = output.join().unwrap();
    assert_eq!(status.code(), Some(0), "{out}");
    assert!(out.contains("pipes-done"), "CMD.EXE went on after the pipelines:\n{out}");
    // VER's line comes out once, through the second FIND; the first finds
    // nothing.
    assert_eq!(out.matches("Compatibility Layer [Builtin CMD.EXE]").count(), 1, "VER's line through FIND:\n{out}");
}

/// samples/cmd_tool, the probe the shell's tests run as C:\\TOOL.EXE.
const CMD_TOOL: &str = "samples/cmd_tool/cmd_tool.exe";

/// Run the built-in CMD.EXE headless (`warpine CMD.EXE args…`) with `input`
/// as its piped standard input, on a drive C in a temporary directory that
/// holds C:\\TOOL.EXE (samples/cmd_tool) and whatever `prepare` puts there.
/// Returns its exit code, its output and the drive's directory; `None`
/// (test skipped) without KVM or the sample.
fn run_cmd_headless(args: &[&str], input: &[u8], prepare: impl FnOnce(&Path))
                    -> Option<(Option<i32>, String, tempfile::TempDir)> {
    if !kvm_available() || !sample_exists(CMD_TOOL) {
        eprintln!("skipping: KVM or {CMD_TOOL} not available");
        return None;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::copy(sample_path(CMD_TOOL), drive_c.join("TOOL.EXE")).unwrap();
    prepare(&drive_c);
    let mut child = Command::new(warpine())
        .arg("CMD.EXE")
        .args(args)
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env_remove("WARPINE_VIO")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn warpine");
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input).unwrap();
    } // closed: end of input
    let output = read_while_it_runs(child.stdout.take());
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() { break s; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("CMD.EXE did not end");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Some((status.code(), output.join().unwrap(), dir))
}

/// kbd_layout_test (ADR-0139): CONFIG.SYS `DEVINFO=KBD,GR,…` makes
/// KbdXlate translate with the German layout; CMD's `KEYB FR` switches to
/// the French one for the programs it starts afterwards, and `KEYB` alone
/// shows it; KEYB SG then gives the Swiss German one, KEYB DK and KEYB BR
/// the Danish and Brazilian ones, KEYB CZ and KEYB PL457 two Latin-2 ones
/// in code page 852 (round nine C2). Dead keys take several calls (ADR-0139
/// addendum 2026-12-16).
#[test]
fn test_keyboard_layouts_from_devinfo_and_keyb() {
    let sample = "samples/kbd_layout_test/kbd_layout_test.exe";
    if !sample_exists(sample) { return; }
    let line = "LAYOUT GR & KEYB FR & LAYOUT FR & KEYB & KEYB SG & LAYOUT SG & KEYB DK & LAYOUT DK & KEYB BR & LAYOUT BR \
                & KEYB CZ & LAYOUT CZ & KEYB PL457 & LAYOUT PL457";
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", line], b"", |c| {
        std::fs::copy(sample_path(sample), c.join("LAYOUT.EXE")).unwrap();
        std::fs::write(c.join("CONFIG.SYS"), "DEVINFO=KBD,GR,C:\\OS2\\BOOT\\KEYBOARD.DCP\r\n").unwrap();
    }) else { return };
    assert!(!out.contains("FAILED"), "{out}");
    assert!(out.contains("kbd_layout_test: GR done 10/10"), "{out}");
    assert!(out.contains("kbd_layout_test: FR done 6/6"), "KEYB's layout reached the child:\n{out}");
    assert!(out.contains("Keyboard layout FR"), "{out}");
    assert!(out.contains("kbd_layout_test: SG done 6/6"), "Swiss German after KEYB SG:\n{out}");
    // Two of round eight C7's layouts.
    assert!(out.contains("kbd_layout_test: DK done 6/6"), "Danish after KEYB DK:\n{out}");
    assert!(out.contains("kbd_layout_test: BR done 6/6"), "Brazilian after KEYB BR:\n{out}");
    // Round nine C2: a Latin-2 layout in code page 852, and Poland's second keyboard.
    assert!(out.contains("kbd_layout_test: CZ done 7/7"), "Czech after KEYB CZ:\n{out}");
    assert!(out.contains("kbd_layout_test: PL457 done 5/5"), "Polish programmers' after KEYB PL457:\n{out}");
    assert_eq!(code, Some(0), "{out}");
}

/// The return code of the last command: a program's exit code, 0 or 1
/// for a built-in; `&&` runs on 0, `||` on anything else, and `/C` ends the
/// shell with it (ADR-0077).
#[test]
fn test_cmd_return_codes_drive_and_or_and_the_shell() {
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", "TOOL exit 7"], b"", |_| {}) else { return };
    assert_eq!(code, Some(7), "/C returns the program's exit code:\n{out}");
    let input = b"TOOL exit 3 && echo and-ran || echo or-ran\r\n\
                  TOOL exit 0 && echo and-ok || echo or-wrong\r\n\
                  cd NOSUCH || echo cd-failed\r\n\
                  NOSUCHPROGRAM || echo not-found\r\n\
                  echo one & echo two\r\n\
                  REM a remark & echo not-a-command\r\n";
    let (code, out, _dir) = run_cmd_headless(&[], input, |_| {}).unwrap();
    assert_eq!(code, Some(0), "{out}");
    for line in ["or-ran", "and-ok", "cd-failed", "not-found", "one", "two"] {
        assert!(out.contains(line), "{line} is missing:\n{out}");
    }
    // As output lines of their own (the echoed command lines hold them).
    for line in ["and-ran", "or-wrong", "not-a-command"] {
        assert!(!out.contains(&format!("\n{line}\r\n")), "{line} ran:\n{out}");
    }
}

/// A program reads a pipe or a `< file` as its standard input, byte for
/// byte, and starts in the shell's current drive and directory; a bare
/// name is found in the current directory, then along PATH (ADR-0077).
#[test]
fn test_cmd_programs_get_pipes_files_and_the_current_directory() {
    let input = b"echo hi | TOOL count\r\n\
                  TOOL count < DATA.TXT\r\n\
                  ver | TOOL cat\r\n\
                  md WORK\r\n\
                  cd WORK\r\n\
                  TOOL cwd\r\n\
                  TOOL exec C:\\WORK\r\n\
                  cd \\\r\n\
                  TOOL cwd\r\n";
    let Some((code, out, _dir)) = run_cmd_headless(&[], input, |c| {
        std::fs::write(c.join("DATA.TXT"), b"1234567\r\n").unwrap();
    }) else { return };
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("cmd_tool: count 4\r\n"), "`hi` and CR LF through the pipe:\n{out}");
    assert!(out.contains("cmd_tool: count 9\r"), "the file's 9 bytes:\n{out}");
    assert!(out.contains("[Builtin CMD.EXE] version"), "VER through TOOL cat:\n{out}");
    assert_eq!(out.matches("cmd_tool: cwd C:\\WORK\r\n").count(), 2,
               "the shell's directory, and DosExecPgm's after DosSetCurrentDir; TOOL found along PATH:\n{out}");
    assert!(out.contains("cmd_tool: cwd C:\\\r\n"), "back at the root:\n{out}");
}

/// samples/cmd_scripts/basics.cmd: variables, chaining, a pipe into a
/// program and the directory a program starts in, in a script; the
/// script's last return code ends `/C` (ADR-0077).
#[test]
fn test_cmd_script_basics() {
    let script = "samples/cmd_scripts/basics.cmd";
    let Some((code, out, dir)) = run_cmd_headless(&["/C", "BASICS.CMD"], b"", |c| {
        std::fs::copy(script, c.join("BASICS.CMD")).unwrap();
    }) else { return };
    assert_eq!(code, Some(5), "the script's last command, TOOL exit 5:\n{out}");
    let expected = ["[hello] [] 100%\r\n", "or-ran\r\n", "and-after-0\r\n", "cmd_tool: count 7\r\n",
                    "cmd_tool: cwd C:\\WORK\r\n", "a&b\r\n"];
    let mut at = 0;
    for line in expected {
        let Some(i) = out[at..].find(line) else { panic!("{line:?} is missing, or out of order:\n{out}") };
        at += i + line.len();
    }
    assert!(!out.contains("and-ran"), "{out}");
    assert!(dir.path().join("warpine/drive_c/WORK").is_dir(), "MD WORK");
}

/// Round seven K5: `2>&1` sends a program's standard error into the pipe
/// with its output (the next command reads both), a program without it
/// sends only its output, and the shell's own messages go to its screen,
/// not into a redirected output, but into the pipe after `2>&1`.
#[test]
fn cmd_sends_standard_error_down_a_pipe_after_2_to_1() {
    let lines = "@ECHO OFF\r\nTOOL err 2>&1 | TOOL cat > BOTH.TXT\r\nTOOL err | TOOL cat > ONE.TXT\r\n\
                 CD \\NOSUCH > MSG.TXT\r\nCD \\NOSUCH 2>&1 | TOOL cat > PIPED.TXT\r\n";
    let Some((_, out, dir)) = run_cmd_headless(&["/C", "ERR.CMD"], b"", |c| {
        std::fs::write(c.join("ERR.CMD"), lines).unwrap();
    }) else { return };
    let read = |name: &str| std::fs::read_to_string(dir.path().join("warpine/drive_c").join(name)).unwrap_or_default();
    let both = read("BOTH.TXT");
    assert!(both.contains("cmd_tool: to stdout") && both.contains("cmd_tool: to stderr"), "2>&1 into the pipe: {both:?}\n{out}");
    let one = read("ONE.TXT");
    assert!(one.contains("cmd_tool: to stdout") && !one.contains("to stderr"), "without 2>&1: {one:?}");
    assert_eq!(read("MSG.TXT"), "", "the shell's message is not the output's");
    assert!(out.contains("The system cannot find the path specified."), "on the screen instead:\n{out}");
    assert!(read("PIPED.TXT").contains("The system cannot find the path specified."), "after 2>&1, down the pipe");
}

/// `text` without ANSI colour sequences (`ESC [ … m`), which the headless
/// shell writes around its prompt.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c in chars.by_ref() { if c.is_ascii_alphabetic() { break; } }
        } else {
            out.push(c);
        }
    }
    out
}

/// Find `lines` in `out` in this order; panic naming the first missing.
fn assert_in_order(out: &str, lines: &[&str]) {
    let mut at = 0;
    for line in lines {
        let Some(i) = out[at..].find(line) else { panic!("{line:?} is missing, or out of order:\n{out}") };
        at += i + line.len();
    }
}

/// samples/cmd_scripts/batch.cmd: batch control with a real OS/2 program
/// for ERRORLEVEL — parameters and SHIFT, IF, FOR, CALL, GOTO, SETLOCAL,
/// PAUSE (a byte of the shell's piped input) and EXIT ending the shell
/// with its code (ADR-0078).
#[test]
fn test_cmd_script_batch_control() {
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", "BATCH.CMD first second"], b"k", |c| {
        std::fs::copy("samples/cmd_scripts/batch.cmd", c.join("BATCH.CMD")).unwrap();
        std::fs::copy("samples/cmd_scripts/batchsub.cmd", c.join("BATCHSUB.CMD")).unwrap();
    }) else { return };
    assert_eq!(code, Some(6), "EXIT 6:\n{out}");
    assert_in_order(&out, &["args: BATCH.CMD first second\r\n", "shifted: second\r\n", "errorlevel-4\r\n",
                            "below-5\r\n", "tool-exists\r\n", "second-arg\r\n", "item-one\r\n", "item-two\r\n",
                            "item-three\r\n", "in-sub called\r\n", "back\r\n", "[]\r\n", "Press any key", "paused\r\n"]);
    for wrong in ["never", "not-after-exit", "[yes]", "BATCH.CMD first second\r\n[", "REM"] {
        assert!(!out.contains(wrong), "{wrong}:\n{out}");
    }
}

/// samples/cmd_scripts/files.cmd: COPY, REN and MOVE on drive C, checked
/// by running a copied OS/2 program and counting a joined file with it
/// (ADR-0079).
#[test]
fn test_cmd_script_file_commands() {
    let Some((code, out, dir)) = run_cmd_headless(&["/C", "FILES.CMD"], b"", |c| {
        std::fs::copy("samples/cmd_scripts/files.cmd", c.join("FILES.CMD")).unwrap();
    }) else { return };
    assert_eq!(code, Some(0), "the last command, the IF's ECHO:\n{out}");
    assert_in_order(&out, &["copied-tool-runs\r\n", "cmd_tool: count 10\r\n", "renamed\r\n", "moved\r\n",
                            "wildcard-copy\r\n", "onto itself", "not-onto-itself\r\n"]);
    let drive_c = dir.path().join("warpine/drive_c");
    assert_eq!(std::fs::read(drive_c.join("BIN/TWICE.OLD")).unwrap(), b"abc\r\nabc\r\n");
    assert_eq!(std::fs::read(drive_c.join("NOTE.TXT")).unwrap(), b"abc\r\n", "not emptied");
}

/// samples/cmd_scripts/session.cmd: PATH decides where programs are
/// found, DETACH runs one in the background (it makes a file after the
/// shell went on), and PROMPT's `$p$g` is the prompt the echoed lines show
/// (ADR-0080).
#[test]
fn test_cmd_script_path_detach_and_prompt() {
    let Some((code, out, dir)) = run_cmd_headless(&["/C", "SESSION.CMD"], b"", |c| {
        std::fs::copy("samples/cmd_scripts/session.cmd", c.join("SESSION.CMD")).unwrap();
    }) else { return };
    let out = strip_ansi(&out);
    assert_eq!(code, Some(0), "{out}");
    assert_in_order(&out, &["not-on-path\r\n", "found-on-path\r\n", "PATH=C:\\BIN\r\n",
                            "The Process Identification Number is ", "C:\\>ECHO prompt-shown\r\n", "prompt-shown\r\n"]);
    // The detached program ends by itself; its file shows it ran.
    let done = dir.path().join("warpine/drive_c/DONE.TXT");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !done.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Written once the file is closed; wait for the contents too.
    while std::fs::read(&done).map_or(true, |d| d.is_empty()) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(std::fs::read(&done).ok().as_deref(), Some(&b"cmd_tool: touched\r\n"[..]), "the detached program ran");
}

/// START begins sessions of their own and goes on: a program directly,
/// and a command line through a new CMD.EXE (/C); each leaves a file
/// (ADR-0082).
#[test]
fn test_cmd_start_begins_sessions() {
    let Some((code, out, dir)) = run_cmd_headless(&["/C", "START \"one\" /N TOOL touch ONE.TXT & START /C TOOL touch TWO.TXT & echo started"], b"", |_| {}) else { return };
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("started"), "the shell went on:\n{out}");
    let drive_c = dir.path().join("warpine/drive_c");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let touched = |name: &str| std::fs::read(drive_c.join(name)).is_ok_and(|d| d == b"cmd_tool: touched\r\n");
    while !(touched("ONE.TXT") && touched("TWO.TXT")) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(touched("ONE.TXT"), "the program started directly");
    assert!(touched("TWO.TXT"), "the command run by a new CMD.EXE");
}

/// A child's text stays in its codepage on its way through its parent, into
/// a file and through a pipe; only the host's own output is UTF-8 (0x82 is
/// CP437's é).
#[test]
fn a_childs_accented_text_reaches_screen_file_and_pipe_whole() {
    const TEXT: &[u8] = b"caf\x82\r\n";
    let line = "TOOL cat < IN.TXT & TOOL cat < IN.TXT > OUT.TXT & TOOL cat < IN.TXT | TOOL cat > PIPED.TXT";
    let Some((_, out, dir)) = run_cmd_headless(&["/C", line], b"", |c| std::fs::write(c.join("IN.TXT"), TEXT).unwrap()) else { return };
    assert!(out.contains("café"), "through the shell's screen to the host:\n{out}");
    let drive_c = dir.path().join("warpine/drive_c");
    for name in ["OUT.TXT", "PIPED.TXT"] {
        assert_eq!(std::fs::read(drive_c.join(name)).unwrap(), TEXT, "{name}");
    }
}

/// Ctrl+C at a terminal used as plain streams: the shell drops the line and
/// goes on, a program it waits for ends and the shell does not, a script
/// ends; a one-key answer takes its Enter with it.
#[test]
fn ctrl_c_at_a_terminal_leaves_the_shell_running() {
    const TOOL: &str = "samples/cmd_tool/cmd_tool.exe";
    const CTRL_C_ROUNDS: usize = 50;
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !can_run(TOOL) || !has_script { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::copy(sample_path(TOOL), drive_c.join("TOOL.EXE")).unwrap();
    std::fs::write(drive_c.join("ASK.CMD"), "@echo off\r\npause\r\necho answered\r\npause\r\necho not reached\r\n").unwrap();
    // `timeout` outside the terminal: in it, it would hand each Ctrl+C on to
    // the shell, which the terminal has sent it already. `exec`, as the
    // `sh` of `script` may stay and take the Ctrl+C too.
    let mut child = Command::new("timeout")
        .args(["60", "script", "-qec", &format!("exec {} CMD.EXE", warpine()), "/dev/null"])
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error").env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .stdin(Stdio::piped()).stdout(Stdio::piped())
        .spawn().expect("run script");
    // Each piece once the one before it was answered: Ctrl+C drops what
    // the terminal still holds.
    let (tx, rx) = std::sync::mpsc::channel();
    let mut out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = std::io::Read::read(&mut out, &mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() { return; }
        }
    });
    let mut text = String::new();
    let mut from = 0;
    let mut wait = |what: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(at) = text[from..].find(what) { from += at + what.len(); return; }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left) {
                Ok(b) => text.push_str(&String::from_utf8_lossy(&b)),
                Err(e) => panic!("no {what:?} ({e}) after {:?} in:\n{text}", &text[..from]),
            }
        }
    };
    let mut keys = child.stdin.take().unwrap();
    let mut send = |b: &[u8]| std::io::Write::write_all(&mut keys, b).unwrap();
    wait("[C:\\]");
    // One typed the moment the prompt is there is for that prompt: the shell
    // forgot it, as one for the command before (CI of round sixty a).
    for _ in 0..CTRL_C_ROUNDS {
        send(b"\x03");
        wait("[C:\\]");
    }
    send(b"echo dropped\x03");
    wait("[C:\\]");
    send(b"tool cat\nready\n");
    wait("ready\r\n");
    wait("ready"); // the program's own
    send(b"\x03");
    wait("[C:\\]");
    send(b"ask\n");
    wait("Press any key");
    send(b"x\n");
    wait("answered");
    wait("Press any key");
    send(b"\x03");
    wait("[C:\\]");
    send(b"echo still here\n");
    wait("still here\r\n"); // the terminal's echo
    wait("still here"); // the shell's answer
    send(b"exit\n");
    drop(keys);
    let status = child.wait().unwrap();
    assert!(status.success(), "{status}: {text}");
    assert!(!text.contains("not reached"), "{text}");
}

/// A child's standard error stays in its codepage too where OS/2 programs
/// read it: a file (`2>`), or the pipe its output goes to (`2>&1`).
#[test]
fn a_childs_standard_error_goes_to_a_file_as_written() {
    const TEXT: &[u8] = b"caf\x82\r\n";
    let line = "TOOL caterr < IN.TXT 2> ERR.TXT & TOOL caterr < IN.TXT 2>&1 | TOOL cat > PIPED.TXT";
    let Some((_, out, dir)) = run_cmd_headless(&["/C", line], b"", |c| std::fs::write(c.join("IN.TXT"), TEXT).unwrap()) else { return };
    for name in ["ERR.TXT", "PIPED.TXT"] {
        assert_eq!(std::fs::read(dir.path().join("warpine/drive_c").join(name)).unwrap(), TEXT, "{name}:\n{out}");
    }
}

/// START's window sessions share the session's desktop (round eight C1):
/// a CMD.EXE on a terminal starts `START "First"` and `START "Second"`,
/// then a third session that finds both in the session's switch list (the
/// desktop server's) as windowed VIO sessions of their own processes, with
/// START's titles.
#[test]
fn gui_start_sessions_share_the_sessions_desktop() {
    let sample = "samples/start_session_test/start_session_test.exe";
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !sample_exists(sample) || !has_script {
        eprintln!("skipping: KVM, {sample} or util-linux script not available");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::copy(sample_path(sample), drive_c.join("SST.EXE")).unwrap();
    let line = "START \"First\" /N SST hold & START \"Second\" /N SST hold & START /N SST list C:\\LIST.OUT & SST wait";
    let status = Command::new("script")
        .args(["-qec", &format!("timeout 60 {} CMD.EXE /C '{line}'", warpine())])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .env_remove("WARPINE_VIO").env_remove("WARPINE_DESKTOP").env_remove("WARPINE_HEADLESS")
        .env_remove("WARPINE_GUI_SCRIPT")
        .stdin(Stdio::null()).stdout(Stdio::null())
        .status().expect("run script");
    // The session's desktop server ends after its programs; one still
    // there after that is this test's to end.
    let marker = dir.path().display().to_string();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let left = loop {
        let left: Vec<i32> = std::fs::read_dir("/proc").expect("/proc").filter_map(Result::ok).filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let cmd = String::from_utf8_lossy(&std::fs::read(e.path().join("cmdline")).ok()?).replace('\0', " ");
            (cmd.contains("--desktop-server") && cmd.contains(&marker)).then_some(pid)
        }).collect();
        if left.is_empty() || std::time::Instant::now() > deadline { break left; }
        std::thread::sleep(Duration::from_millis(200));
    };
    for &pid in &left {
        // SAFETY: kill(2) on the desktop server this test's programs started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert_session_closed(status, "CMD.EXE");
    let out = std::fs::read_to_string(drive_c.join("LIST.OUT")).expect("the listing session's results");
    assert!(!out.contains("FAIL") && out.contains("start_session_test: 0 failed"), "{out}");
    assert_eq!(out.matches("ok ").count(), 6, "{out}");
}

/// Program stages of a pipeline run at the same time: a program writing
/// without end into a pipe stops when the command after it is done with
/// the pipe; three programs pass bytes through; a group feeds a program
/// (ADR-0082).
#[test]
fn test_cmd_pipeline_stages_run_together() {
    let line = "TOOL yes | echo stopped & TOOL cat < IN.TXT | TOOL cat | TOOL count & (echo a & echo bb) | TOOL count & TOOL yes | TOOL exit 4";
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", line], b"", |c| {
        std::fs::write(c.join("IN.TXT"), b"12345\r\n").unwrap();
    }) else { return };
    assert_eq!(code, Some(4), "the last program's code:\n{out}");
    assert_in_order(&out, &["stopped\r\n", "cmd_tool: count 7\r\n", "cmd_tool: count 7\r\n"]);
}

/// samples/rexx_scripts/rexxtest.cmd: a REXX script (its first line is a
/// comment) runs in the built-in CMD.EXE's interpreter — arguments, PARSE
/// SOURCE, arithmetic, strings, loops, stems, procedures, templates,
/// SELECT, INTERPRET, the queue, a command's RC from an OS/2 program, an
/// external REXX routine and SIGNAL — and ends with its EXIT value (R1,
/// ADR-0083).
#[test]
fn test_rexx_script_language_core() {
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", "REXXTEST.CMD alpha beta"], b"", |c| {
        for name in ["rexxtest.cmd", "rexxhelp.cmd"] {
            std::fs::copy(format!("samples/rexx_scripts/{name}"), c.join(name.to_ascii_uppercase())).unwrap();
        }
    }) else { return };
    let out = strip_ansi(&out);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("rexxtest: done 16/16"), "{out}");
    assert_eq!(code, Some(0), "EXIT total - passed:\n{out}");
    assert!(!out.contains("TOOL exit"), "'@echo off' hides the commands:\n{out}");
}

/// samples/rexx_scripts/rexxr2.cmd: R2 (ADR-0084) — SIGNAL ON SYNTAX
/// and NOVALUE, CALL ON ERROR for an OS/2 program's return code, streams
/// on drive C (LINEOUT, LINES, LINEIN, CHARIN, STREAM queries,
/// NOTREADY), REXXUTIL (SysFileTree, SysFileSearch, SysMkDir, …), NUMERIC
/// FORM ENGINEERING and TRACE R's output.
#[test]
fn test_rexx_conditions_streams_and_rexxutil() {
    let Some((code, out, dir)) = run_cmd_headless(&["/C", "REXXR2.CMD"], b"", |c| {
        std::fs::copy("samples/rexx_scripts/rexxr2.cmd", c.join("REXXR2.CMD")).unwrap();
    }) else { return };
    let out = strip_ansi(&out);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("rexxr2: done 14/14"), "{out}");
    assert_eq!(code, Some(0), "EXIT total - passed:\n{out}");
    assert_in_order(&out, &["*-* z = 6 * 7\r\n", "       >>>   \"42\"\r\n", "*-* trace off\r\n"]);
    let drive_c = dir.path().join("warpine/drive_c");
    assert!(!drive_c.join("R2DATA.TXT").exists() && !drive_c.join("R2DIR").exists(), "the script cleans up");
}

/// dos_misc_test: the DOSCALLS / QUECALLS calls of Tier 1 (ADR-0086) — the
/// high-resolution timer, DosQueryModFromEIP, DosErrClass,
/// DosQueryProcType, DosVerifyPidTid, the DosProtect* file calls,
/// DosCancelLockRequest, DosPeekQueue element codes and DosReadQueue's
/// DCWW_NOWAIT; DosQueryProcAddr on PMWIN / PMGPI by name and ordinal,
/// only for the calls Warpine dispatches.
#[test]
fn test_dos_misc_calls() {
    let sample = "samples/dos_misc_test/dos_misc_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 30);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("dos_misc_test: done 39/39"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// attr_test: hidden, system and archive are kept and reported,
/// DosFindFirst's filter sees them, writing archives a file again, DosCopy
/// and DosMove carry them (ADR-0091).
#[test]
fn test_file_attributes_are_kept() {
    let sample = "samples/attr_test/attr_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 30);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("attr_test: done 15/15"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// bigdata_test (ADR-0094): a program with 1.5 MB of static data owns all
/// of it; Warpine's GDT, IDT, TIB, PIB, thread-local page and information
/// segments are no longer inside it.
#[test]
fn test_large_static_data_is_the_programs_own() {
    let sample = "samples/bigdata_test/bigdata_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 30);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("bigdata_test: done 13/13"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// npipe_cut_test (ADR-0093): a pipe write blocked in the middle of a
/// message is interrupted by DosKillThread and by a signal to thread 1;
/// the reader still gets the message whole, and later ones after it.
#[test]
fn test_pipe_writes_interrupted_mid_message() {
    let sample = "samples/npipe_cut_test/npipe_cut_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 30);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("npipe_cut_test: done 15/15"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// libpath_test (ADR-0092): CONFIG.SYS's SET statements make the starting
/// environment; DLLs are found along BEGINLIBPATH, LIBPATH (`.` the
/// current directory) and ENDLIBPATH, in that order; `%BeginLIBPATH%`
/// expands to the current value, and a child inherits both extended
/// LIBPATHs and finds its DLLs along them.
#[test]
fn test_config_sys_libpath_and_set() {
    let sample = "samples/libpath_test/libpath_test.exe";
    let dll = "samples/dll_noinit/noinit.dll";
    if !kvm_available() || !sample_exists(sample) || !sample_exists(dll) { return; }
    let data = tempfile::tempdir().expect("tempdir");
    let c = data.path().join("warpine/drive_c");
    for dir in ["LIBA", "LIBB", "END", "BEGIN"] {
        std::fs::create_dir_all(c.join(dir)).unwrap();
    }
    for copy in ["LIBB/K3LIB.DLL", "K3DOT.DLL", "END/K3END.DLL", "BEGIN/K3BOTH.DLL", "LIBB/K3BOTH.DLL"] {
        std::fs::copy(sample_path(dll), c.join(copy)).unwrap();
    }
    std::fs::write(c.join("CONFIG.SYS"), concat!(
        "REM Warpine's libpath_test\r\n", "LIBPATH=C:\\LIBA;C:\\LIBB;.\r\n", "MAXWAIT=9\r\n",
        "SET K3VAR=from config.sys\r\n", "SET PATH=C:\\BIN;C:\\\r\n", "SET TMP=\r\n")).unwrap();
    let home = data.path().to_str().unwrap();
    let (out, code) = run_sample_env(sample, 30, &[("XDG_DATA_HOME", home)]);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("libpath_test: done 19/19"), "{out}");
    assert!(out.contains("libpath_test: child: done 4/4"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// proc_test: a child's whole exit code reaches its parent (EXEC_SYNC,
/// DosWaitChild for one child and for any), and DosSendSignalException
/// reaches the parent and a sibling of the session (ADR-0090), and
/// DCWA_PROCESSTREE waits for a child's own child too (ADR-0090 addendum
/// 2026-12-10). The sample starts copies of itself.
#[test]
fn test_whole_exit_codes_and_signals_between_processes() {
    let sample = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 60);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("proc_test: done 43/43"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// Code review of round 64: a package without a network starts one that asks
/// for it, and ends at once. The other one runs all the same, in a network
/// namespace of its own as its starter's, held to the file that was judged.
#[test]
fn a_package_passes_its_limits_on_and_may_end_first() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(drive_c.join("OTHER")).unwrap();
    let (starter, started) = (drive_c.join("STARTER.WAP"), drive_c.join("OTHER/STARTED.WAP"));
    for (id, extra, out) in [("limits", "read = [\"C:\\\\OTHER\"]\n", &starter), ("limited", "network = \"client\"\n", &started)] {
        let pkg = dir.path().join(id);
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), format!("[package]\nid = \"org.warpine.tests.{id}\"\nname = \"L\"\nversion = \"1\"\nprogram = \"PROC.EXE\"\n[permissions]\n{extra}")).unwrap();
        let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(out).output().expect("wap build");
        assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    }
    let run = |args: &[&std::ffi::OsStr]| {
        let out = Command::new("timeout").arg("60").arg(warpine()).args(args).env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied()).env("WARPINE_NAMESPACES", "on").env("RUST_LOG", "error").stdin(Stdio::null()).stderr(Stdio::null())
            .output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    run(&["--allow-package-start".as_ref(), "org.warpine.tests.limits".as_ref(), "org.warpine.tests.limited".as_ref()]);
    // The process inside, once the package runs: its environment, and its
    // network namespace.
    let home = format!("XDG_DATA_HOME={}", dir.path().display()).into_bytes();
    let inside = || std::fs::read_dir("/proc").into_iter().flatten().flatten().find_map(|e| {
        let env = std::fs::read(e.path().join("environ")).ok()?;
        let has = |want: &[u8]| env.split(|&b| b == 0).any(|v| v == want);
        let limited = std::fs::read(e.path().join("cmdline")).ok()?.windows(11).any(|w| w == b"STARTED.WAP");
        (limited && has(&home) && has(b"WARPINE_IN_NAMESPACE=1") && env.windows(23).any(|w| w == b"WARPINE_PACKAGE_SHA256=")).then_some(())?;
        Some((env, std::fs::read_link(e.path().join("ns/net")).ok()?))
    });
    let ours = std::fs::read_link("/proc/self/ns/net").unwrap();
    let find = || (0..100).find_map(|_| { std::thread::sleep(Duration::from_millis(30)); inside() });
    // By itself it has the network.
    let mut alone = Command::new("timeout").arg("60").arg(warpine()).arg(&started).args(["child", "nap", "2000", "0"]).env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied()).env("WARPINE_NAMESPACES", "on").env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("run warpine");
    let (_, net) = find().expect("the package by itself");
    assert_eq!(net, ours, "its manifest's network");
    alone.wait().unwrap();
    let text = run(&[starter.as_os_str(), "child".as_ref(), "leavewap".as_ref(), "C:\\OTHER\\STARTED.WAP".as_ref()]);
    assert!(text.contains("leavewap rc=0"), "{text}");
    let (env, net) = find().expect("the package its starter left");
    assert_ne!(net, ours, "no network, as its starter");
    let sum = Command::new("sha256sum").arg(&started).output().expect("sha256sum");
    let judged = format!("WARPINE_PACKAGE_SHA256={}", String::from_utf8_lossy(&sum.stdout).split_whitespace().next().unwrap());
    assert!(env.split(|&b| b == 0).any(|v| v.eq_ignore_ascii_case(judged.as_bytes())), "held to the file judged");
    while inside().is_some() { std::thread::sleep(Duration::from_millis(50)); }
}

/// The package file is read again inside the namespaces, after its signature
/// was judged and the user asked: one that is another by then is not
/// started (ADR-0226 addendum, stage 3).
#[test]
fn a_package_changed_since_it_was_judged_is_not_started() {
    const SAMPLE: &str = "samples/hello/hello.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("HELLO.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.judged\"\nname = \"J\"\nversion = \"1\"\nprogram = \"HELLO.EXE\"\n").unwrap();
    let wap = dir.path().join("J.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let refused = |vars: &[(&str, &str)], why: &str| {
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(&wap).env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied()).envs(vars.iter().copied()).output().expect("run warpine");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(why), "{why}: {err}");
    };
    // As its anchor starts it, the file judged having had another hash.
    refused(&[("WARPINE_IN_NAMESPACE", "1"), ("WARPINE_PACKAGE_SHA256", &"0".repeat(64))],
            "the package file changed while it was being started");
    // As the package starter starts it for a program of the same ID, whose
    // manifest may hold less (ADR-0200 addendum 2026-12-25).
    refused(&[("WARPINE_STARTED_FROM_PACKAGE", "1"), ("WARPINE_GUEST_READ_ONLY", "+C:\\WARPINE\\DATA\\org.warpine.tests.judged")],
            "a package starts its own programs in its own sandbox");
}

/// `samples/proc_test` as package `id` of `version`, with `more` of a
/// manifest, in the new file `to`.
fn proc_package(dir: &Path, id: &str, version: &str, more: &str, to: &Path) {
    let pkg = tempfile::tempdir_in(dir).expect("tempdir");
    std::fs::copy(sample_path("samples/proc_test/proc_test.exe"), pkg.path().join("PROC.EXE")).unwrap();
    std::fs::write(pkg.path().join("WAP.TOML"), format!("[package]\nid = \"{id}\"\nname = \"Updated\"\nversion = \"{version}\"\nprogram = \"PROC.EXE\"\n{more}")).unwrap();
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(pkg.path()).arg("-o").arg(to).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
}

/// A newer version of an installed package takes its place (ADR-0232):
/// only when somebody said so, not while it runs, and with its data and
/// grants kept; an older one does not start.
#[test]
fn a_newer_package_replaces_the_installed_one() {
    const ID: &str = "org.warpine.tests.updated";
    const SERVER: &str = "[permissions]\nnetwork = \"server\"\n";
    if !can_run("samples/proc_test/proc_test.exe") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    let apps = drive_c.join("WARPINE/APPS");
    std::fs::create_dir_all(&apps).unwrap();
    let installed = apps.join("MINE.WAP");
    proc_package(dir.path(), ID, "1.2", SERVER, &installed);
    let first = std::fs::read(&installed).unwrap();
    let file = |version: &str, more: &str| { let f = dir.path().join(format!("v{version}.wap")); proc_package(dir.path(), ID, version, more, &f); f };
    let (old, same, new) = (file("1.1", SERVER), file("1.2.0", SERVER), file("1.10", SERVER));
    let warpine_with = |args: &[&std::ffi::OsStr]| {
        let mut c = Command::new("timeout");
        c.arg("60").arg(warpine()).args(args).env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    };
    let says = |args: &[&std::ffi::OsStr]| {
        let out = warpine_with(args).output().expect("run warpine");
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let open = |f: &Path| says(&[f.as_os_str(), "child".as_ref(), "exit".as_ref(), "7".as_ref()]);
    let update = |f: &Path| says(&["--update-package".as_ref(), f.as_os_str()]);
    assert_eq!(says(&["--allow-grants".as_ref(), ID.as_ref()]).0, Some(0));
    let (code, said) = open(&installed);
    assert_eq!(code, Some(7), "{said}");
    let kept = drive_c.join("WARPINE/DATA").join(ID).join("KEPT.TXT");
    std::fs::write(&kept, "mine").unwrap();

    let (code, said) = open(&old);
    assert!(code == Some(1) && said.contains("version 1.1 is older than the installed one, 1.2"), "{code:?} {said}");
    let (code, said) = open(&same);
    assert_eq!(code, Some(7), "a build of the same version is tried out: {said}");
    let (code, said) = open(&new);
    assert!(code == Some(1) && said.contains("nobody could be asked") && said.contains("--update-package"), "{code:?} {said}");
    let (code, said) = update(&old);
    assert!(code == Some(1) && said.contains("older"), "{code:?} {said}");
    let (code, said) = update(&same);
    assert!(code == Some(0) && said.contains("installed already"), "{code:?} {said}");

    // While it runs nothing takes its place.
    let mut running = warpine_with(&[installed.as_os_str(), "child".as_ref(), "nap".as_ref(), "6000".as_ref(), "3".as_ref()]).spawn().expect("run warpine");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let refused = loop {
        // Its start takes a moment: weighed only, as this one is the same.
        let lock = std::fs::File::options().write(true).open(dir.path().join("state/warpine-package-grants").join(format!(".{ID}.run"))).expect("its lock");
        if lock.try_lock().is_err() { break update(&new); }
        drop(lock);
        assert!(std::time::Instant::now() < deadline, "it never ran");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(refused.0 == Some(1) && refused.1.contains("is running"), "{refused:?}");
    assert_eq!(running.wait().unwrap().code(), Some(3));
    assert_eq!(std::fs::read(&installed).unwrap(), first, "nothing of all that changed it");

    let (code, said) = update(&new);
    assert!(code == Some(0) && said.contains("version 1.10 replaces 1.2"), "{code:?} {said}");
    assert_eq!(std::fs::read(&installed).unwrap(), std::fs::read(&new).unwrap());
    assert_eq!(std::fs::read_dir(&apps).unwrap().count(), 1, "under its old name, and nothing beside it");
    let (code, said) = open(&installed);
    assert_eq!(code, Some(7), "what it was allowed stays: {said}");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "mine");
    // The one replaced, back beside it: the newer one counts.
    std::fs::write(apps.join("A.WAP"), &first).unwrap();
    let (code, said) = open(&apps.join("A.WAP"));
    assert!(code == Some(1) && said.contains("older than the installed one, 1.10"), "{code:?} {said}");
    std::fs::remove_file(apps.join("A.WAP")).unwrap();

    // A new dangerous grant is asked about, though the old one is allowed.
    let wider = file("2", "[permissions]\nnetwork = \"server\"\nwrite = [\"D:\\\\\"]\n");
    assert_eq!(update(&wider).0, Some(0));
    let (code, said) = open(&installed);
    assert!(code == Some(1) && said.contains("not allowed yet") && !said.contains("(network server"), "{code:?} {said}");
    let (code, said) = { std::fs::remove_file(&installed).unwrap(); update(&new) };
    assert!(code == Some(1) && said.contains("is not installed"), "{code:?} {said}");
}

/// Round eight K3: a package may start another, unsigned package of
/// another ID only once the user allowed it
/// (`warpine --allow-package-start STARTER TARGET`); refused before, with
/// the refusal naming that command, and again once taken back. In the
/// namespaces every package has, the other one gets its own by way of the
/// starter's anchor (ADR-0200 addendum 2026-12-25), never started before.
#[test]
fn a_package_starts_an_unsigned_one_only_when_the_user_allowed_it() {
    a_package_starts_an_unsigned_one(true);
}

/// The same without namespaces.
#[test]
fn a_package_without_namespaces_starts_an_unsigned_one_only_when_the_user_allowed_it() {
    a_package_starts_an_unsigned_one(false);
}

fn a_package_starts_an_unsigned_one(namespaces: bool) {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(drive_c.join("OTHER")).unwrap();
    for (id, name, extra, out) in [
        ("org.warpine.tests.starter", "Starter", "[permissions]\nread = [\"C:\\\\OTHER\"]\n", drive_c.join("STARTER.WAP")),
        ("org.warpine.tests.started", "Started", "", drive_c.join("OTHER/STARTED.WAP")),
    ] {
        let pkg = dir.path().join(name);
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), format!("[package]\nid = \"{id}\"\nname = \"{name}\"\nversion = \"1\"\nprogram = \"PROC.EXE\"\n{extra}")).unwrap();
        let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&out).output().expect("wap build");
        assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    }
    let env = |c: &mut Command| {
        c.env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("WARPINE_NAMESPACES", if namespaces { "on" } else { "off" })
            .env("RUST_LOG", "error")
            .stdin(Stdio::null());
    };
    // Without namespaces the other one's folders must be there: a package
    // cannot make them.
    if !namespaces {
        let mut c = Command::new("timeout");
        c.arg("60").arg(warpine()).arg(drive_c.join("OTHER/STARTED.WAP")).args(["child", "exit", "7"]);
        env(&mut c);
        assert_eq!(c.output().expect("run warpine").status.code(), Some(7));
    }
    let run = || {
        let mut c = Command::new("timeout");
        c.arg("60").arg(warpine()).arg(drive_c.join("STARTER.WAP")).args(["child", "runwap", "C:\\OTHER\\STARTED.WAP"]);
        env(&mut c);
        let out = c.output().expect("run warpine");
        (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let set = |switch: &str| {
        let mut c = Command::new(warpine());
        c.args([switch, "org.warpine.tests.starter", "org.warpine.tests.started"]);
        env(&mut c);
        let out = c.output().expect("run warpine");
        assert!(out.status.success(), "{switch}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let (text, err) = run();
    assert!(!text.contains("code=7"), "not started before the user allowed it:\n{text}\n{err}");
    assert!(err.contains("--allow-package-start org.warpine.tests.starter org.warpine.tests.started"),
            "the refusal names the way to allow it:\n{err}");
    set("--allow-package-start");
    let (text, err) = run();
    assert!(text.contains("proc_test: runwap rc=0 code=7"), "started once allowed:\n{text}\n{err}");
    set("--forbid-package-start");
    let (text, err) = run();
    assert!(!text.contains("code=7"), "refused again once taken back:\n{text}\n{err}");
}

/// A package that starts another signed by a key nobody has seen is
/// refused, and refused again (ADR-0226, stage 2): the first try must not
/// make the key known, or a package could start one of its own making
/// under another's ID at the second.
#[test]
fn a_package_starts_an_unknown_signers_never() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    const FRESH: &str = "org.warpine.tests.fresh";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let Some(home) = own_builds::GpgHome::new() else { return };
    home.gpg(&["--batch", "--quick-gen-key", "A Stranger", "ed25519", "cert,sign", "1y"], "");
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(drive_c.join("OTHER")).unwrap();
    let fresh = drive_c.join("OTHER/FRESH.WAP");
    for (id, extra, out) in [("org.warpine.tests.starter", "[permissions]\nread = [\"C:\\\\OTHER\"]\n", &drive_c.join("STARTER.WAP")), (FRESH, "", &fresh)] {
        let pkg = dir.path().join(id);
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), format!("[package]\nid = \"{id}\"\nname = \"T\"\nversion = \"1\"\nprogram = \"PROC.EXE\"\n{extra}")).unwrap();
        let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(out).output().expect("wap build");
        assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    }
    let signed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("sign").arg(&fresh).env("GNUPGHOME", home.path()).output().expect("wap sign");
    assert!(signed.status.success(), "wap sign: {}", String::from_utf8_lossy(&signed.stderr));
    let run = |package: &std::path::Path, args: &[&str]| {
        let out = Command::new("timeout").arg("60").arg(warpine()).arg(package).args(args).env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null()).output().expect("run warpine");
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let record = dir.path().join("state/warpine-package-keys").join(FRESH);
    for n in ["first", "second"] {
        let (_, text) = run(&drive_c.join("STARTER.WAP"), &["child", "runwap", "C:\\OTHER\\FRESH.WAP"]);
        assert!(text.contains("--allow-package-start") && !text.contains("code=7") && !record.exists(), "the {n} try:\n{text}");
    }
    // The user may, and then the key is known.
    let (code, text) = run(&fresh, &["child", "exit", "7"]);
    assert!(code == Some(7) && record.exists(), "{text}");
}

/// proc_test from a package (ADR-0169 decision 5): a program outside
/// packages starts the package, whose DosSendSignalException to it, its
/// parent, answers ERROR_INVALID_PROCID where Landlock scopes signals
/// (ABI 6), and nothing arrives; a sleeper the package started still gets
/// its signal, and an ordinary child still reaches the parent.
#[test]
fn a_package_signals_only_processes_in_its_domain() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("PROC_TEST.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.signal\"\nname = \"Signals\"\nversion = \"1\"\nprogram = \"PROC_TEST.EXE\"\n").unwrap();
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(drive_c.join("SIGNAL.WAP")).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let out = Command::new("timeout").arg("60").arg(warpine()).arg(sample_path(SAMPLE)).args(["child", "pkgparent", "C:\\SIGNAL.WAP"])
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("proc_test: done 3/3"), "{text}");
    assert_eq!(out.status.code(), Some(0), "{text}");
    if landlock_abi() >= 6 {
        // ERROR_INVALID_PROCID, as for a process that is not there.
        assert!(text.contains("proc_test: package's rc 303") && text.contains("signalled by the package no"), "{text}");
    } else {
        // No signal scope (best effort): the package reaches it.
        assert!(text.contains("proc_test: package's rc 0") && text.contains("signalled by the package yes"), "{text}");
    }
}

/// The settings file's values reach a program as their variables would,
/// and a variable wins over them (ADR-0225); a bad file is told, once, and
/// left out.
#[test]
fn the_settings_file_s_values_reach_a_program() {
    const SAMPLE: &str = "samples/nls_test/nls_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let settings = dir.path().join("settings.toml");
    let run = |text: &str, vars: &[(&str, &str)]| {
        std::fs::write(&settings, text).unwrap();
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(sample_path(SAMPLE))
            .env("XDG_DATA_HOME", dir.path()).envs(PINNED_ENV.iter().copied())
            .env_remove("WARPINE_COUNTRY").env_remove("WARPINE_CODEPAGE").env_remove("WARPINE_LANGUAGE").env_remove("RUST_LOG")
            .env("WARPINE_SETTINGS_FILE", &settings).envs(vars.iter().copied())
            .stdin(Stdio::null()).output().expect("run warpine");
        (String::from_utf8_lossy(&out.stdout).replace('\r', ""), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    const FILE: &str = "[locale]\ncountry = 49\ncodepage = 850\n[log]\nlevel = \"warn\"\n";
    let (out, err) = run(FILE, &[]);
    assert!(out.contains("country=49\n") && out.contains("codepage[0]=850\n"), "{out}\n{err}");
    assert!(!err.contains(" INFO "), "log.level: {err}");
    let (out, err) = run(FILE, &[("WARPINE_COUNTRY", "81")]);
    assert!(out.contains("country=81\n") && out.contains("codepage[0]=850\n"), "{out}\n{err}");
    // No protection is switched off there: the whole file is left out.
    let (out, err) = run(&format!("{FILE}[protection]\nsandbox = false\n"), &[("WARPINE_COUNTRY", "81")]);
    assert!(out.contains("country=81\n"), "a bad file keeps no program from starting: {out}\n{err}");
    assert_eq!(err.matches("set for one run only, with --sandbox").count(), 1, "{err}");
}

/// Options before the program's name (ADR-0225): they win over the
/// variables and the file, the programs it starts have them too, and what
/// follows the name is the program's; a mistyped one runs nothing.
#[test]
fn options_come_before_the_program_s_name() {
    const NLS: &str = "samples/nls_test/nls_test.exe";
    if !kvm_available() || !sample_exists(NLS) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::copy(sample_path(NLS), drive_c.join("NLS.EXE")).unwrap();
    let settings = dir.path().join("mine.toml");
    std::fs::write(&settings, "[locale]\ncountry = 49\ncodepage = 850\n").unwrap();
    let nls = std::fs::canonicalize(sample_path(NLS)).unwrap().display().to_string();
    let run = |args: &[&str]| {
        let out = Command::new("timeout").arg("30").arg(warpine()).args(args).current_dir(dir.path())
            .env("XDG_DATA_HOME", dir.path()).envs(PINNED_ENV.iter().copied()).env_remove("WARPINE_CODEPAGE").env("RUST_LOG", "warn")
            .stdin(Stdio::null()).output().expect("run warpine");
        (out.status.code(), String::from_utf8_lossy(&out.stdout).replace('\r', ""), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    // PINNED_ENV names country 1.
    let (_, out, err) = run(&["--country", "81", "--settings-file=mine.toml", &nls, "--country", "33"]);
    assert!(out.contains("country=81\n") && out.contains("codepage[0]=850\n"), "{out}\n{err}");
    // A program a program starts.
    let (_, out, err) = run(&["--country=81", "--headless", "on", "CMD.EXE", "/C", "C:\\NLS.EXE"]);
    assert!(out.contains("country=81\n"), "{out}\n{err}");
    for (args, what) in [(&["--countri", "81", &nls][..], "--countri: no such option"), (&["--country", "0", &nls], "--country takes two letters such as"),
                         (&["--settings-file", "none.toml", &nls], "no such settings file"), (&["--country", "81"], "Usage:")] {
        let (code, out, err) = run(args);
        assert_eq!((code, out.as_str()), (Some(1), ""), "{args:?} runs nothing");
        assert!(err.contains(what), "{args:?}: {err}");
    }
    let (code, out, _) = run(&["--help"]);
    assert!(code == Some(0) && out.contains("--scale N") && out.contains("--sandbox on|off") && !out.contains("WARPINE_"), "{out}");
}

/// A confined program's children cannot read the settings file: they get
/// its drives from their parent (they had drive C alone, 2026-12-23).
#[test]
fn a_child_program_keeps_the_settings_drives() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, run) = (dir.path().join("home"), dir.path().join("run"));
    let (drive_c, drive_d) = (home.join("warpine/drive_c"), dir.path().join("drive_d"));
    for d in [&drive_c, &drive_d, &run] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::write(drive_d.join("D.TXT"), "d").unwrap();
    std::fs::copy(sample_path(SAMPLE), drive_c.join("PROC.EXE")).unwrap();
    let settings = dir.path().join("settings.toml");
    std::fs::write(&settings, format!("[drive-D]\npath = \"{}\"\n", drive_d.display())).unwrap();
    let out = Command::new("timeout").arg("30").arg(warpine())
        .args(["CMD.EXE", "/C", "C:\\PROC.EXE child pathinfo D:\\D.TXT"])
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &run)
        .envs(PINNED_ENV.iter().copied()).env("WARPINE_SETTINGS_FILE", &settings).env("RUST_LOG", "warn")
        .stdin(Stdio::null()).output().expect("run warpine");
    let (said, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(said.contains("proc_test: pathinfo D:\\D.TXT 0"), "{said}\n{err}");
    assert!(!err.contains("using the defaults"), "{err}");
}

/// proc_test as a package in namespaces of its own (ADR-0169, step 1;
/// the default, asked for here by `WARPINE_NAMESPACES=on`): its read grant C:\\DOCS is there, a folder of
/// drive C beside it is not (ERROR_FILE_NOT_FOUND, where without
/// namespaces Landlock still lets it be seen), and its exit code passes
/// out through the process outside. Where namespaces cannot be made (a
/// container), the package is refused (ADR-0169 addendum 2026-12-15), and
/// the rest is skipped.
#[test]
fn a_package_in_its_namespaces_sees_only_its_grants() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, state, run) = (dir.path().join("home"), dir.path().join("state"), dir.path().join("run"));
    let drive_c = home.join("warpine/drive_c");
    for d in [drive_c.join("DOCS"), drive_c.join("OTHER"), state.clone(), run.clone()] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::write(drive_c.join("DOCS/A.TXT"), "a").unwrap();
    // Drive D of the host's settings (ADR-0204), a folder of it granted.
    let drive_d = dir.path().join("drive_d");
    for d in ["SHARED", "PRIVATE"] {
        std::fs::create_dir_all(drive_d.join(d)).unwrap();
        std::fs::write(drive_d.join(d).join("D.TXT"), "d").unwrap();
    }
    let settings = dir.path().join("settings.toml");
    std::fs::write(&settings, format!("[drive-D]\npath = \"{}\"\nread-only = true\n", drive_d.display())).unwrap();
    std::fs::write(drive_c.join("OTHER/B.TXT"), "b").unwrap();
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.ns\"\nname = \"NS\"\nversion = \"1\"\n\
        program = \"PROC.EXE\"\n[permissions]\nread = [\"C:\\\\DOCS\", \"D:\\\\SHARED\"]\n").unwrap();
    let wap = drive_c.join("NS.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let run_pkg = |namespaces: &str, args: &[&str]| Command::new("timeout").arg("30").arg(warpine()).arg(&wap).args(args)
        .env("WARPINE_NAMESPACES", namespaces)
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
        .envs(PINNED_ENV.iter().copied())
        .env("WARPINE_SETTINGS_FILE", &settings)
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let info = |namespaces: &str, path: &str| {
        let out = run_pkg(namespaces, &["child", "pathinfo", path]);
        (String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    // Without namespaces (as by default): Landlock refuses reading, not seeing.
    assert_eq!(info("off", "C:\\OTHER\\B.TXT").0, "proc_test: pathinfo C:\\OTHER\\B.TXT 0");
    let (out, err) = info("on", "C:\\OTHER\\B.TXT");
    if err.contains("no namespaces here") {
        // CI sets this, so a skip there fails rather than passes unseen.
        assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required:\n{err}");
        eprintln!("skipping: no namespaces here (the package was refused)");
        assert_eq!(out, "", "refused, it does not run\n{err}");
        return;
    }
    assert_eq!(out, "proc_test: pathinfo C:\\OTHER\\B.TXT 3", "beside its grant: no such folder\n{err}");
    // Its namespace registered with the bus as the package's (step 2).
    assert!(!err.contains("did not take the package's namespace") && !err.contains("namespace cannot be read"), "{err}");
    // Its package record written once, by its anchor: inside, the guarded
    // directory is read-only (found by ci/check_desktop.sh 2026-12-11).
    assert!(!err.contains("package record cannot be written"), "{err}");
    assert_eq!(info("on", "C:\\OTHER").0, "proc_test: pathinfo C:\\OTHER 2");
    assert_eq!(info("on", "C:\\DOCS\\A.TXT").0, "proc_test: pathinfo C:\\DOCS\\A.TXT 0", "its grant");
    // Code review 2026-12-17: a grant on a drive of the settings, which the
    // process inside cannot read, was no drive at all there.
    assert_eq!(info("on", "D:\\SHARED\\D.TXT").0, "proc_test: pathinfo D:\\SHARED\\D.TXT 0", "its grant on D:");
    assert_ne!(info("on", "D:\\PRIVATE\\D.TXT").0, "proc_test: pathinfo D:\\PRIVATE\\D.TXT 0", "beside it");
    assert_eq!(run_pkg("on", &["child", "exit", "7"]).status.code(), Some(7), "the exit code passes out");
    // The program inside ends with its anchor (code review 2026-12-16:
    // WinTerminateApp or a SAF_STARTCHILDAPP starter's end kills the
    // anchor, and the program went on): the anchor killed mid-nap, the
    // program is gone within seconds.
    let mut napping = Command::new(warpine()).arg(&wap).args(["child", "nap", "30000", "0"])
        .env("WARPINE_NAMESPACES", "on")
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("start the napping package");
    let parent_of = |pid: u32| -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    };
    let children_of = |pid: u32| -> Vec<u32> {
        std::fs::read_dir("/proc").into_iter().flatten().flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|&p| parent_of(p) == Some(pid)).collect()
    };
    let alive = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z')));
    // The program inside, once it runs: a child of its anchor in a mount
    // namespace of its own, with threads. The bus's processes are children
    // too, and one that only tries whether there are namespaces.
    let ours = std::fs::read_link("/proc/self/ns/mnt").unwrap();
    let runs_inside = |pid: u32| std::fs::read_link(format!("/proc/{pid}/ns/mnt")).is_ok_and(|m| m != ours)
        && std::fs::read_dir(format!("/proc/{pid}/task")).is_ok_and(|t| t.count() > 1);
    let anchor = napping.id();
    let inner = (0..400).find_map(|_| {
        std::thread::sleep(std::time::Duration::from_millis(25));
        children_of(anchor).into_iter().find(|&p| runs_inside(p))
    }).expect("the program inside started");
    // SAFETY: a signal to the anchor, which this test started and has not waited for.
    unsafe { libc::kill(anchor as i32, libc::SIGKILL) };
    let gone = (0..100).any(|_| { std::thread::sleep(std::time::Duration::from_millis(50)); !alive(inner) });
    // SAFETY: as above, the program this test started.
    if !gone { unsafe { libc::kill(inner as i32, libc::SIGKILL) }; }
    let _ = napping.kill();
    let _ = napping.wait();
    assert!(gone, "the program inside outlived its anchor");
}

/// A package whose namespaces cannot be made (`WARPINE_NAMESPACES_FAIL`,
/// as where the kernel refuses them) is refused when nothing confined
/// started it, with a message naming the opt-out; with the opt-out,
/// `WARPINE_NAMESPACES=off`, it runs (ADR-0169 addendum 2026-12-15).
#[test]
fn a_package_without_namespaces_is_refused_unless_asked() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, state, run, pkg) = (dir.path().join("home"), dir.path().join("state"), dir.path().join("run"), dir.path().join("pkg"));
    for d in [&home, &state, &run, &pkg] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.nons\"\nname = \"NoNS\"\nversion = \"1\"\nprogram = \"PROC.EXE\"\n").unwrap();
    let wap = dir.path().join("NONS.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let run_pkg = |namespaces: &str| Command::new("timeout").arg("30").arg(warpine()).arg(&wap).args(["child", "exit", "7"])
        .env("WARPINE_NAMESPACES", namespaces)
        .env("WARPINE_NAMESPACES_FAIL", "1")
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let refused = run_pkg("on");
    let err = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(1), "refused:\n{err}");
    assert!(err.contains("org.warpine.tests.nons: no namespaces here") && err.contains("WARPINE_NAMESPACES=off"), "{err}");
    assert!(String::from_utf8_lossy(&refused.stdout).is_empty(), "the program did not run");
    let asked = run_pkg("off");
    assert_eq!(asked.status.code(), Some(7), "with the opt-out it runs:\n{}", String::from_utf8_lossy(&asked.stderr));
}

/// A package started by a confined Warpine process (CMD.EXE here), whose
/// seccomp filter and Landlock domain it inherits, cannot make namespaces:
/// without the package starter (`WARPINE_PACKAGE_STARTER=off`, ADR-0200)
/// it runs without them, as before, rather than being refused (ADR-0169
/// addendum 2026-12-15); `WARPINE_NAMESPACES_FAIL` makes it so where the
/// host would let it make them.
#[test]
fn a_package_started_by_a_confined_program_runs_without_namespaces() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (pkg, drive_c) = (dir.path().join("pkg"), dir.path().join("warpine/drive_c"));
    for d in [&pkg, &drive_c] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.cmdns\"\nname = \"CmdNS\"\nversion = \"1\"\nprogram = \"PROC.EXE\"\n").unwrap();
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(drive_c.join("CMDNS.WAP"))
        .output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let out = Command::new("timeout").arg("60").arg(warpine()).args(["CMD.EXE", "/C", "C:\\CMDNS.WAP child exit 7"])
        .env("WARPINE_NAMESPACES", "on")
        .env("WARPINE_NAMESPACES_FAIL", "1")
        .env("WARPINE_PACKAGE_STARTER", "off")
        .env("WARPINE_HEADLESS", "1")
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "warn")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let (text, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(err.contains("started by a confined process, the package runs without them"), "the fallback:\n{err}");
    assert!(!err.contains("A package does not run without them"), "not refused:\n{err}");
    assert_eq!(out.status.code(), Some(7), "the package ran and ended with 7 (CMD /C's code):\n{text}\n{err}");
}

/// The package starter (ADR-0200): a package CMD.EXE starts is handed to
/// the session's unconfined helper, which starts it in its namespaces (its
/// mount namespace is not this test's), and its exit code comes back
/// through CMD; killing the relay CMD.EXE started ends the package too.
#[test]
fn a_package_started_by_a_confined_program_runs_in_its_namespaces() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (pkg, drive_c) = (dir.path().join("pkg"), dir.path().join("warpine/drive_c"));
    for d in [&pkg, &drive_c] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.cmdhelp\"\nname = \"CmdHelp\"\nversion = \"1\"\nprogram = \"PROC.EXE\"\n").unwrap();
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(drive_c.join("CMDHELP.WAP"))
        .output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let cmd = |line: &str| {
        let mut c = Command::new("timeout");
        c.arg("60").arg(warpine()).args(["CMD.EXE", "/C", line])
            .env("WARPINE_NAMESPACES", "on")
            .env("WARPINE_HEADLESS", "1")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "info")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null());
        c
    };
    let out = cmd("C:\\CMDHELP.WAP child exit 7").output().expect("run warpine");
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("no namespaces here") {
        // CI sets this, so a skip there fails rather than passes unseen.
        assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required:\n{err}");
        eprintln!("skipping: no namespaces here");
        return;
    }
    assert!(err.contains("runs in its namespaces"), "handed to the starter:\n{err}");
    assert!(!err.contains("runs without them"), "not without namespaces:\n{err}");
    assert_eq!(out.status.code(), Some(7), "its exit code back through CMD:\n{err}");

    // One that runs longer than a request to the starter may take to come
    // (found in round 64: every package a program started was killed after
    // ten seconds).
    let out = cmd("C:\\CMDHELP.WAP child nap 11500 7").output().expect("run warpine");
    assert_eq!(out.status.code(), Some(7), "it runs on:\n{}", String::from_utf8_lossy(&out.stderr));

    // START: CMD.EXE ends at once, the package it started still runs in
    // its namespaces (code review 2026-12-17: the helper ended with the
    // last program holding it, and the package ran without them).
    let ours = std::fs::read_link("/proc/self/ns/mnt").unwrap();
    let mark = format!("XDG_DATA_HOME={}", dir.path().display()).into_bytes();
    let started = cmd("START C:\\CMDHELP.WAP child nap 4000 0").stdout(Stdio::null()).stderr(Stdio::null())
        .status().expect("run START");
    assert!(started.success(), "START: {started:?}");
    let in_namespace = || std::fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .find(|p| std::fs::read_link(format!("/proc/{p}/ns/mnt")).is_ok_and(|m| m != ours)
            && std::fs::read(format!("/proc/{p}/environ")).is_ok_and(|e| e.split(|&b| b == 0).any(|v| v == mark)));
    let mut found = None;
    for _ in 0..80 {
        found = in_namespace();
        if found.is_some() { break; }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(found.is_some(), "START's package runs in namespaces of its own");
    for _ in 0..200 {
        if in_namespace().is_none() { break; }
        std::thread::sleep(Duration::from_millis(50));
    }

    // A napping one: its program inside in a mount namespace of its own;
    // the relay killed, it ends.
    let mut napping = cmd("C:\\CMDHELP.WAP child nap 30000 0").stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("start CMD");
    let comm = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    let mut found = None;
    for _ in 0..200 {
        let all = descendants(napping.id());
        // CMD.EXE (`timeout`'s child), and the relay: its child naming the
        // package (CMD.EXE's own command line names it too).
        let shell = descendants(napping.id()).first().copied();
        let parent_of = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()
            .and_then(|s| s.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse::<u32>().ok());
        let relay = all.iter().copied().find(|&p| comm(p).trim() == "warpine" && parent_of(p) == shell && shell.is_some()
            && std::fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| c.windows(11).any(|w| w == b"CMDHELP.WAP")));
        // The helper may be one an earlier command started, and the package
        // not under this CMD.EXE.
        let inner = in_namespace();
        if let (Some(r), Some(i)) = (relay, inner) { found = Some((r, i)); break; }
        std::thread::sleep(Duration::from_millis(50));
    }
    let Some((relay, inner)) = found else {
        let _ = napping.kill();
        let _ = napping.wait();
        panic!("no program in a namespace of its own under CMD.EXE");
    };
    // SAFETY: kill(2) on the relay this test's CMD.EXE started.
    unsafe { libc::kill(relay as i32, libc::SIGKILL) };
    let gone = process_ends_within(inner as i32, Duration::from_secs(5));
    // SAFETY: as above, the processes this test started.
    if !gone { unsafe { libc::kill(inner as i32, libc::SIGKILL) }; }
    let _ = napping.kill();
    let _ = napping.wait();
    assert!(gone, "the package outlived its killed relay");
}

/// shmem_test as a package: its copy, a program of the package, shares
/// memory with it through the session's shared-memory table, which a
/// package's process could not reach once its sandbox closed (found by
/// ci/check_desktop.sh 2026-12-07). Without namespaces and in them, where
/// the process inside goes on as its anchor's OS/2 process, in its
/// session; the anchor removes the session's directory at the end.
#[test]
fn a_package_shares_memory_with_its_own_programs() {
    const SAMPLE: &str = "samples/shmem_test/shmem_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, state, run, pkg) = (dir.path().join("home"), dir.path().join("state"), dir.path().join("run"), dir.path().join("pkg"));
    for d in [&home, &state, &run, &pkg] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("SHMEM.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.shmem\"\nname = \"Shm\"\nversion = \"1\"\nprogram = \"SHMEM.EXE\"\n").unwrap();
    let wap = dir.path().join("SHM.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    for namespaces in ["off", "on"] {
        let out = Command::new("timeout").arg("60").arg(warpine()).arg(&wap)
            .env("WARPINE_NAMESPACES", namespaces)
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "warn")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let (text, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if namespaces == "on" && err.contains("no namespaces here") {
            assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required:\n{err}");
            eprintln!("skipping the namespaces' run: no namespaces here");
            continue;
        }
        assert!(!text.contains("FAIL") && text.contains("shmem_test: done 51/51"), "namespaces {namespaces}:\n{text}\n{err}");
        assert!(!err.contains("cannot be used") && !err.contains("thread accounting"), "namespaces {namespaces}:\n{err}");
        assert_eq!(out.status.code(), Some(0), "namespaces {namespaces}:\n{text}\n{err}");
        if namespaces == "on" {
            let left: Vec<_> = std::fs::read_dir(&run).unwrap().flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("warpine-threads-")).collect();
            assert!(left.is_empty(), "the anchor removes the session's directory: {left:?}");
        }
    }
}

/// tlm_test: DosAllocThreadLocalMemory / DosFreeThreadLocalMemory
/// (ADR-0088) — one pointer, each thread's own words behind it under its
/// own page tables, also for what an API call writes there; 32 words in
/// all; the error codes.
#[test]
fn test_thread_local_memory() {
    let sample = "samples/tlm_test/tlm_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 30);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("tlm_test: done 16/16"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// Run a paging_abuse_test variant with its state directory in a fresh
/// directory (where Warpine writes its crash dump): stdout, the exit
/// code, and the crash dumps written.
fn run_paging_abuse(exe: &str, sigterm_after: Option<Duration>) -> Option<(String, i32, Vec<String>)> {
    let sample = std::fs::canonicalize(sample_path(format!("samples/paging_abuse_test/{exe}"))).ok()?;
    if !kvm_available() { return None; }
    let work = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine())
        .arg(sample_path(&sample))
        .current_dir(work.path())
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", work.path())
        .env("XDG_STATE_HOME", work.path())
        .env("XDG_RUNTIME_DIR", work.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn warpine");
    let output = read_while_it_runs(child.stdout.take());
    if let Some(after) = sigterm_after {
        std::thread::sleep(after);
        let sent = Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
        assert!(sent.success());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(st) = child.try_wait().expect("try_wait") { break st; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("{exe}: Warpine did not end the hostile guest within 20 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = output.join().unwrap();
    // Crash dumps go to $XDG_STATE_HOME/warpine (ADR-0111).
    let dumps = std::fs::read_dir(work.path().join("warpine")).into_iter().flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("warpine-crash-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect();
    Some((out, status.code().unwrap_or(-1), dumps))
}

/// A guest attacking its own paging (ADR-0088) never gets to it (ADR-0113):
/// each variant's first privileged instruction (reading CR3, to check it
/// runs paged) raises XCPT_PRIVILEGED_INSTRUCTION before the program has
/// registered its exit-list routine, and with no handler the process ends
/// by the exception (exit code 1), one crash dump showing a #GP and the
/// thread's own tables.
#[test]
fn a_guest_cannot_reach_its_paging() {
    for exe in ["pgabuse_zero.exe", "pgabuse_cr3.exe", "pgabuse_remap.exe", "pgabuse_off.exe"] {
        let Some((out, code, dumps)) = run_paging_abuse(exe, None) else { return };
        assert!(!out.contains("FAIL"), "{exe}:\n{out}");
        assert!(!out.contains("pgabuse: runs paged"), "{exe}: reading CR3 must fault:\n{out}");
        assert!(!out.contains("pgabuse: exit list"), "{exe}: no routine registered yet:\n{out}");
        assert_eq!(code, 1, "{exe}:\n{out}");
        assert_eq!(dumps.len(), 1, "{exe}: one crash dump:\n{dumps:#?}");
        assert!(dumps[0].contains("General Protection"), "{exe}:\n{}", dumps[0]);
        assert!(dumps[0].contains("Paging: on, the thread's own tables"), "{exe}:\n{}", dumps[0]);
    }
}

/// A guest reading past its memory in a loop (each read an exit to
/// Warpine) ends as a trap after MMIO_STORM_LIMIT of them: its exit list
/// once with TC_TRAP, exit code 1, one crash dump naming it.
#[test]
fn a_guest_reading_past_its_memory_ends_as_a_trap() {
    let Some((out, code, dumps)) = run_paging_abuse("pgabuse_past.exe", None) else { return };
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("pgabuse: reading past guest memory"), "{out}");
    assert_eq!(out.matches(&format!("pgabuse: exit list tc={TC_TRAP}")).count(), 1, "the exit list once, TC_TRAP:\n{out}");
    assert_eq!(code, 1, "{out}");
    assert_eq!(dumps.len(), 1, "one crash dump:\n{dumps:#?}");
    assert!(dumps[0].contains("accesses in a row to memory past guest RAM"), "{}", dumps[0]);
}

/// SIGTERM while the guest loops on memory past its RAM (before the
/// limit ends it): the exit list runs, once, with TC_KILLPROCESS. KVM
/// finishes each such access before the vCPU is pointed at the routine;
/// otherwise the pending access overrides the redirection.
#[test]
fn test_sigterm_during_accesses_past_guest_memory_runs_the_exit_list() {
    let Some((out, code, dumps)) = run_paging_abuse("pgabuse_past.exe", Some(Duration::from_millis(400))) else { return };
    assert!(out.contains("pgabuse: reading past guest memory"), "{out}");
    assert_eq!(out.matches("pgabuse: exit list tc=3").count(), 1, "the exit list once, TC_KILLPROCESS:\n{out}");
    assert!(!out.contains("tc=2"), "ended by the signal, not the limit:\n{out}");
    assert_eq!(code, 1, "{out}");
    assert!(dumps.is_empty(), "no crash:\n{dumps:#?}");
}

/// samples/rexx_api_test: the REXX API (ADR-0085) from an OS/2 program —
/// RexxStart in storage and from a file, a subcommand handler and an
/// external function (guest code called back from the interpreter),
/// RXINI / RXSIO / RXHLT exits using RexxVariablePool, the session queue
/// and named queues, and an error's negative return code.
#[test]
fn test_rexx_api_from_a_program() {
    let sample = "samples/rexx_api_test/rexx_api_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 30);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("rexx_api_test: done 17/17"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// samples/rexx_scripts/rexxask.cmd: PULL and PARSE PULL read the shell's
/// piped input, and a REXX error is reported with its line and number, as
/// OS/2 does; the error number is the script's return code (ADR-0083).
#[test]
fn test_rexx_pull_and_error_report() {
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", "echo first Line| REXXASK.CMD"], b"", |c| {
        std::fs::copy("samples/rexx_scripts/rexxask.cmd", c.join("REXXASK.CMD")).unwrap();
    }) else { return };
    let out = strip_ansi(&out);
    assert_in_order(&out, &["upper: FIRST LINE\r\n", "exact: \r\n", "    10 +++ say 1 + \"not a number\"\r\n",
                            "REX0041: Error 41 running C:\\REXXASK.CMD, line 10: Bad arithmetic conversion"]);
    assert_eq!(code, Some(41), "{out}");
}

/// A script's lines are shown after the prompt while ECHO is on, as the
/// shell runs them; `@` and ECHO OFF hide them (ADR-0078).
#[test]
fn test_cmd_script_lines_are_echoed() {
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", "SHOW.CMD"], b"", |c| {
        std::fs::write(c.join("SHOW.CMD"), b"echo shown\r\n@echo hidden-line\r\necho off\r\necho quiet\r\n").unwrap();
    }) else { return };
    let out = strip_ansi(&out);
    assert_eq!(code, Some(0), "{out}");
    assert_in_order(&out, &["[C:\\] echo shown\r\n", "shown\r\n", "hidden-line\r\n", "[C:\\] echo off\r\n", "quiet\r\n"]);
    assert!(!out.contains("] @echo") && !out.contains("] echo quiet"), "{out}");
}

/// audio_test: DosBeep and mciSendString through MDM loaded at run time
/// (`open waveaudio alias …` opens the device by name). Runs headless, so
/// no sound is played and DosBeep returns at once.
#[test]
fn test_audio() {
    if !kvm_available() || !sample_exists("samples/audio_test/audio_test.exe") { return; }
    let (out, code) = run_sample("samples/audio_test/audio_test.exe", 15);
    assert!(out.contains("Failed: 0"), "audio_test failed (exit {code}):\n{out}");
}

/// vio_kbd_test: the VIO text calls (string writes and reads that wrap,
/// scrolls inside a rectangle with limits beyond the screen, the pop-up
/// screen, the screen lock, VioGetState, the logical video buffer, the 8 × 16
/// font of VioGetFont / VioSetFont, the ROM fonts of 8 × 8 and 8 × 14 cells,
/// modes of 43 and 50 rows in 8 × 8 cells and their fonts, round nine C1)
/// and the
/// logical keyboard (status, codepage, hardware ID, handles, KbdPeek on the
/// keys "ab"), and extended keys: F1 in binary mode, Shift+F5, Ctrl+Left,
/// Del, and a reassigned F10; Del and Ins editing the KbdStringIn template.
/// The keys come as a parent's window gives them (`key_relay.rs`).
#[test]
fn test_vio_text_and_keyboard_calls() {
    if !can_run("samples/vio_kbd_test/vio_kbd_test.exe") { return; }
    const F1: Typed = Typed::Ext(0x3B, 0);
    const F3: Typed = Typed::Ext(0x3D, 0);
    const F10: Typed = Typed::Ext(0x44, 0);
    const INS: Typed = Typed::Ext(0x52, 0);
    const DEL: Typed = Typed::Ext(0x53, 0);
    const SHIFT_F5: Typed = Typed::Ext(0x58, 0x0002);
    const CTRL_LEFT: Typed = Typed::Ext(0x73, 0x0004);
    let keys = key_records(&[
        Typed::Text("abxz\x08y\r"), F3, Typed::Text("!\r"), F1, Typed::Text("Q"), F3, Typed::Text("\r"),
        DEL, INS, Typed::Text("Z"), INS, F3, Typed::Text("\rq\x08;"), F1, Typed::Text("kk"),
        SHIFT_F5, CTRL_LEFT, DEL, F10,
    ]);
    let (out, code) = run_sample_with_input("samples/vio_kbd_test/vio_kbd_test.exe", &[], 20,
                                            &[("WARPINE_KBD_RELAY", "0")], &keys);
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAILED")).collect();
    assert!(failures.is_empty(), "failures {failures:?} (exit {code}):\n{out}");
    assert!(out.contains("Passed: 112"), "vio_kbd_test did not run every check (exit {code}):\n{out}");
}

/// Keys as a window has them.
enum Typed {
    /// Characters.
    Text(&'static str),
    /// An extended key: its scan code and shift state.
    Ext(u8, u16),
}

/// `keys` as the records a parent's window passes to its child
/// (`key_relay.rs`): character, scan code, status, 0, shift state, 0, 0,
/// and the time it was pressed, here 0: not known, so that of the read.
fn key_records(keys: &[Typed]) -> Vec<u8> {
    let mut out = Vec::new();
    for key in keys {
        match *key {
            Typed::Text(s) => for b in s.bytes() { out.extend([b, 0, 0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0]); },
            Typed::Ext(scan, state) => out.extend([0, scan, 0x02, 0, state as u8, (state >> 8) as u8, 0, 0, 0, 0, 0, 0]),
        }
    }
    out
}

/// A terminal used as plain streams (ADR-0221): `WARPINE_HEADLESS` under a
/// pseudo-terminal in its own line mode. The host echoes what is typed,
/// once; the built-in CMD.EXE and a program's DosRead get whole lines, the
/// program's ended by CR LF, and Ctrl+D ends its input; Warpine writes no
/// escape sequence of its own.
#[test]
fn a_terminal_gives_and_takes_plain_streams() {
    const TOOL: &str = "samples/cmd_tool/cmd_tool.exe";
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !can_run(TOOL) || !has_script { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::copy(sample_path(TOOL), drive_c.join("TOOL.EXE")).unwrap();
    // `exec`: under an `sh` that stays, `timeout` is a background process
    // group of the terminal, which may not read it.
    let mut child = Command::new("script")
        .args(["-qec", &format!("exec timeout 40 {} CMD.EXE", warpine()), "/dev/null"])
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error").env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .stdin(Stdio::piped()).stdout(Stdio::piped())
        .spawn().expect("run script");
    std::io::Write::write_all(child.stdin.as_mut().unwrap(),
        b"echo one two\ntool count\nabc\nde\n\x04color 1f\ncls\nexit\n").unwrap();
    let out = child.wait_with_output().expect("wait for script");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert_eq!(text.matches("echo one two").count(), 1, "echoed once, by the terminal:\n{text}");
    assert_eq!(text.matches("one two").count(), 2, "and answered:\n{text}");
    assert!(text.contains("cmd_tool: count 9\r"), "CR LF ends each line the program read:\n{text}");
    assert!(!text.contains('\x1b'), "an escape sequence of Warpine's own: {text:?}");
}

/// uconv_test: UCONV loaded at run time, its calls resolved at the ordinals
/// of Open Watcom's `libconv.lib` (2 `UniUconvToUcs`, 3 `UniUconvFromUcs`,
/// 4 `UniFreeUconvObject`, 10 `UniMapCpToUcsCp`), a codepage round trip, and
/// an empty codepage name meaning the process codepage.
#[test]
fn test_uconv_ordinals_and_round_trip() {
    if !kvm_available() || !sample_exists("samples/uconv_test/uconv_test.exe") { return; }
    let (out, code) = run_sample("samples/uconv_test/uconv_test.exe", 15);
    for line in ["Ordinal 2 (UniUconvToUcs) resolved OK", "Ordinal 10 (UniMapCpToUcsCp) resolved OK",
                 "Ordinals 7, 8, 11, 12 resolved OK", "the substitution character is kept OK",
                 "UniFreeUconvObject(obj437) returns 0 OK", "the process codepage's 0x81 is U+00FC OK"] {
        assert!(out.contains(line), "missing '{line}' (exit {code}):\n{out}");
    }
    assert!(out.contains("Failed: 0"), "uconv_test failed (exit {code}):\n{out}");
}

/// netutil_test: the TCP/IP utility routines (address conversion, byte
/// order, the resolver's name packing, the protocol database) and SO32DLL's
/// ioctl / readv / writev, every call found by name (as a program linked
/// by name finds them, ADR-0123 / ADR-0173).
#[test]
fn test_tcpip_utility_routines_by_name() {
    if !can_run("samples/netutil_test/netutil_test.exe") { return; }
    let (out, code) = run_sample("samples/netutil_test/netutil_test.exe", 20);
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "failures {failures:?} (exit {code}):\n{out}");
    assert!(out.contains("netutil_test: 52 passed, 0 failed"), "netutil_test did not run every check:\n{out}");
}

/// etc_files_test: TCP/IP's database files in %ETC% (CONFIG.SYS's
/// `SET ETC=`): gethostbyname / gethostbyaddr / gethostent read HOSTS,
/// getnetbyname / getnetent NETWORKS, getservbyname / getservbyport /
/// getservent SERVICES, getprotobyname / getprotobynumber / getprotoent
/// PROTOCOL; other names still reach the host's resolver.
#[test]
fn tcpip_database_files_in_etc() {
    if !can_run("samples/etc_files_test/etc_files_test.exe") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine").join("drive_c");
    let etc = drive_c.join("MPTN").join("ETC");
    std::fs::create_dir_all(&etc).expect("mkdir");
    std::fs::write(drive_c.join("CONFIG.SYS"), "SET ETC=C:\\MPTN\\ETC\r\n").expect("config.sys");
    std::fs::write(etc.join("HOSTS"), "# test\r\n192.0.2.7 testbox.warpine.example tbox\r\n192.0.2.8 other\r\n192.0.2.9 tbox www\r\n")
        .expect("HOSTS");
    std::fs::write(etc.join("NETWORKS"), "warpine-net 198.51.100\r\n").expect("NETWORKS");
    std::fs::write(etc.join("SERVICES"), "warpinesvc 4711/tcp wsvc\r\n").expect("SERVICES");
    std::fs::write(etc.join("PROTOCOL"), "ip 0 IP\r\nwarpproto 99 WP\r\n").expect("PROTOCOL");
    let data_home = dir.path().display().to_string();
    let (out, code) = run_sample_env("samples/etc_files_test/etc_files_test.exe", 20,
                                     &[("XDG_DATA_HOME", data_home.as_str())]);
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "failures {failures:?} (exit {code}):\n{out}");
    assert!(out.contains("etc_files_test: 21 passed, 0 failed"), "etc_files_test did not run every check:\n{out}");
}

/// socket44_test: a program built with Open Watcom's own OS/2 TCP/IP
/// headers (BSD 4.4: `sin_len`, an 8-bit family) binds, connects and gets
/// its addresses back in that layout; `AF_INET6` is 24 (ADR-0181). It links
/// with Open Watcom's `tcpip32.lib`, so every call goes through TCPIP32
/// (ADR-0182), `select` and `FD_ISSET` on the headers' `fd_set` too, and
/// TCPIP32's own calls of its step 3, and `os2_ioctl`'s tables.
#[test]
fn bsd44_sockaddrs_from_open_watcoms_headers() {
    if !kvm_available() || !sample_exists("samples/socket44_test/socket44_test.exe") { return; }
    let (out, code) = run_sample("samples/socket44_test/socket44_test.exe", 20);
    assert!(!out.contains("FAIL"), "exit {code}:\n{out}");
    for line in ["ok bind(127.0.0.1:0) with sin_len and an 8-bit family", "ok getsockname gives BSD 4.4's layout back",
                 "ok accept gives the peer in BSD 4.4's layout", "ok select finds the accepted socket readable",
                 "ok data goes through", "ok inet_aton", "ok an AF_UNIX address is refused",
                 "ok IP_TTL set and read back", "ok SO_RCVTIMEO set and read back as a timeval",
                 "ok ... a recv with nothing to read times out", "ok SIOCGIFCONF lists the loopback in BSD 4.4's layout",
                 // TCP/IP 4.21's own calls (ADR-0182 step 3).
                 "ok socketpair(AF_UNIX) gives two connected sockets", "ok socketpair(AF_INET) is refused",
                 "ok accept_and_recv accepts and gives the first block",
                 "ok send_file sends the header, the file's part and the trailer", "ok send_file past the file's end is SOCEINVAL",
                 "ok send_file to the file's end with MSG_CLOSE closes the socket", "ok os2_ioctl(SIOSTATAT) lists the loopback's address",
                 "ok sock_strerror", "ok hstrerror", "ok gethostbyname2(AF_INET)", "ok gethostbyname2 of another family is NULL",
                 "ok h_errno says why", "ok h_errno keeps what the program sets",
                 "ok a kept address of h_errno has the next error", "ok h_errno is a thread's own", "ok an ended thread's h_errno is the next one's",
                 "ok inet_net_pton and inet_net_ntop", "ok inet_neta", "ok inet_nsap_addr and inet_nsap_ntoa",
                 // The kernel's tables and IPv6 networks (round eight C6).
                 "ok the tables' records have Open Watcom's sizes", "ok os2_ioctl(SIOSTATIF42) lists the loopback's statistics",
                 "ok os2_ioctl(SIOSTATIF) fills only the room given", "ok os2_ioctl(SIOSTATRT) gives IPv4 routes in BSD 4.4's layout",
                 "ok os2_ioctl(SIOSTATARP) takes room for one entry",
                 "ok os2_ioctl(SIOSTATARP) without room for an entry is SOCEINVAL", "ok os2_ioctl(SIOSTATSO) is not served",
                 "ok inet_net_pton and inet_net_ntop of AF_INET6"] {
        assert!(out.contains(line), "missing {line:?}:\n{out}");
    }
    assert!(out.contains(" passed, 0 failed"), "{out}");
}

/// socket_test: SO32DLL and TCP32DLL loaded at run time and their calls
/// found by TCP/IP 4.0's public ordinals (ADR-0173), sockets over loopback,
/// with `select` on the OS/2 TCP/IP `fd_set` (a count and socket numbers)
/// and `os2_select` on an array of socket numbers.
#[test]
fn test_sockets_over_loopback() {
    if !kvm_available() || !sample_exists("samples/socket_test/socket_test.exe") { return; }
    let (out, _code) = run_sample("samples/socket_test/socket_test.exe", 20);
    for line in ["PASS  setsockopt(SO_REUSEADDR)", "PASS  getsockopt(SO_TYPE)",
                 "PASS  connect(loopback)", "PASS  accept()", "PASS  select(srv readable)",
                 "PASS  select(fd_count is the ready count)",
                 "PASS  os2_select(srv readable, cli writable)", "PASS  os2_select(timeout gives 0)",
                 "PASS  os2_select(not ready set to -1)", "PASS  os2_select(no socket fails)",
                 "PASS  gethostbyname(localhost)", "PASS  getservbyname(http/tcp)",
                 "PASS  ... the next recv ends with SOCEINTR", "PASS  ... wakes it: -1 and SOCEINTR",
                 "PASS  removesocketfromlist()", "PASS  ... not twice",
                 "PASS  DosQueryProcAddr(\"SOCKET\") is socket",
                 "PASS  DosQueryProcAddr(\"SELECT\") is the OS/2-form select",
                 "PASS  socket numbers are small", "PASS  a closed number is given again",
                 "PASS  bsdselect: the socket with data is readable", "PASS  bsdselect: a closed socket's bit fails",
                 "66 passed, 0 failed"] {
        assert!(out.contains(line), "missing '{line}':\n{out}");
    }
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "failures {failures:?}:\n{out}");
}

/// thread_test: DosCreateThread / DosWaitThread.
#[test]
fn test_thread() {
    if !can_run("samples/thread_test/thread_test.exe") { return; }
    let (out, code) = run_sample("samples/thread_test/thread_test.exe", 15);
    assert_eq!(code, 0, "thread_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("Hello from child thread!"), "thread output:\n{out}");
}

/// thread_exit_test: a thread ending with DosExit(EXIT_THREAD) or by
/// returning ends only itself; DosWaitThread reports it (once, by id or as
/// "any thread"; not thread 1 or the caller); 100 threads come and go; the
/// main thread carries on and the exit code is that of its final
/// DosExit(EXIT_PROCESS, 3).
#[test]
fn test_thread_exit_ends_only_the_thread() {
    const SAMPLE: &str = "samples/thread_exit_test/thread_exit_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("thread_exit_test: ") && !l.contains(": done")).collect();
    assert!(checks.len() >= 21, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("thread_exit_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 3, "exit code of DosExit(EXIT_PROCESS, 3)\n{out}");
}

/// thread_control_test: a thread spinning in a pure loop is stopped at once
/// by DosSuspendThread, a critical section and DosKillThread (its vCPU is
/// kicked out of the guest); suspend counts, CREATE_SUSPENDED, a killed
/// suspended thread ending on resume; DosSendSignalException reaches
/// thread 1's handler (also while it spins), and — with the program copied
/// to drive C as two child programs — a child process that asked for
/// signals handles XCPT_SIGNAL_INTR (exit code 7) while one that did not is
/// ended by it (exit code 1).
#[test]
fn test_thread_control_and_signal_exceptions() {
    const SAMPLE: &str = "samples/thread_control_test/thread_control_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let data_home = tempfile::tempdir().expect("tempdir");
    let drive_c = data_home.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    for name in ["THRDCF.EXE", "THRDCN.EXE"] {
        std::fs::copy(sample_path(SAMPLE), drive_c.join(name)).unwrap();
    }
    let home = data_home.path().to_str().unwrap();
    let (out, code) = run_sample_env(SAMPLE, 90, &[("XDG_DATA_HOME", home)]);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("thread_control_test: ") && !l.contains(": done")).collect();
    assert!(checks.len() >= 51, "every check reported, the child ones too:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("thread_control_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

const KILL_TEST: &str = "samples/kill_test/kill_test.exe";

/// Run kill_test as child `mode` (WARPINE_OS2ARGS = "child <mode>") with
/// `stdin` as its piped input; (stdout, exit code, drive C).
fn run_kill_test_mode(mode: &str, stdin: &[u8]) -> (String, i32, tempfile::TempDir) {
    use std::io::Write;
    let data_home = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine())
        .arg(sample_path(KILL_TEST))
        .env("WARPINE_HEADLESS", "1")
        .env("WARPINE_OS2ARGS", format!("child {mode}"))
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        .env("XDG_RUNTIME_DIR", data_home.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn warpine");
    let output = read_while_it_runs(child.stdout.take());
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("kill_test {mode} did not end within 30s");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let status = child.wait().unwrap();
    (output.join().unwrap(), status.code().unwrap_or(-1), data_home)
}

/// The file `name` on drive C under `data_home`, if any.
fn drive_c_file(data_home: &Path, name: &str) -> Option<String> {
    std::fs::read_dir(data_home.join("warpine/drive_c")).ok()?.flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .and_then(|e| std::fs::read_to_string(e.path()).ok())
}

/// kill_test: DosSleep / DosWaitEventSem interrupted by a signal with
/// ERROR_INTERRUPT, DosRead of a pipe made again after it; DosKillProcess
/// to child processes: the exit list runs with TC_KILLPROCESS and the
/// parent sees TC_KILLPROCESS, a handler that continues makes DosSleep fail
/// with ERROR_INTERRUPT, a child that ignores the signal is ended after the
/// grace period, DKP_PROCESSTREE reaches the grandchild.
#[test]
fn test_kill_process_and_interrupted_waits() {
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    let (out, code) = run_sample(KILL_TEST, 90);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("kill_test: ") && !l.contains(": done")).collect();
    assert!(checks.len() >= 28, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("kill_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// Ctrl+C in piped keyboard input is XCPT_SIGNAL_INTR for KbdCharIn, which
/// returns the next key.
#[test]
fn test_ctrl_c_from_the_keyboard_is_a_signal() {
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    let (out, code, _c) = run_kill_test_mode("kbd", b"\x03x");
    assert!(!out.contains("FAIL") && out.matches(": ok").count() == 3, "{out}");
    assert_eq!(code, 0, "{out}");
}

/// Ctrl+C at the terminal reaches every process of its process group (the
/// screen group); only the one holding the group's signal focus takes it
/// (ADR-0093 addendum, `DosSetSignalExceptionFocus`): kill_test's "focus"
/// parent, without the focus, survives the SIGINT and sees its child, which
/// set the focus, take XCPT_SIGNAL_INTR and end by itself. Before, the
/// parent was ended by the default action.
#[test]
fn test_ctrl_c_at_the_terminal_goes_to_the_signal_focus() {
    use std::os::unix::process::CommandExt;
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    let data_home = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine())
        .arg(sample_path(KILL_TEST))
        .env("WARPINE_HEADLESS", "1")
        .env("WARPINE_OS2ARGS", "child focus")
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        .env("XDG_RUNTIME_DIR", data_home.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        // A process group of its own, as a terminal's foreground job.
        .process_group(0)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let group = child.id() as i32;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while drive_c_file(data_home.path(), "KT_FOCUS.RDY").is_none() {
        if std::time::Instant::now() >= deadline || child.try_wait().unwrap().is_some() {
            // SAFETY: killpg on the group this test made.
            unsafe { libc::killpg(group, libc::SIGKILL) };
            panic!("the processes never got ready");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // SAFETY: killpg on the group this test made.
    assert_eq!(unsafe { libc::killpg(group, libc::SIGINT) }, 0);
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() { break s; }
        if std::time::Instant::now() >= deadline {
            // SAFETY: as above.
            unsafe { libc::killpg(group, libc::SIGKILL) };
            panic!("kill_test focus did not end");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(drive_c_file(data_home.path(), "KT_FOCUSCHILD.OUT").as_deref(), Some("intr;"), "the focus took it");
    assert_eq!(drive_c_file(data_home.path(), "KT_FOCUS.OUT").as_deref(), Some("parent:0;"), "the parent lived on");
    assert_eq!(status.code(), Some(0));
}

/// The end of piped keyboard input ends the process like DosExit: its exit
/// list runs with TC_EXIT.
#[test]
fn test_exit_list_runs_at_the_end_of_piped_input() {
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    let (out, code, c) = run_kill_test_mode("eof", b"");
    assert!(out.contains("kill_test: eof waiting") && !out.contains("FAIL"), "{out}");
    assert_eq!(drive_c_file(c.path(), "KT_EOF.OUT").as_deref(), Some("tc=0;"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// SIGTERM from the host is XCPT_SIGNAL_KILLPROC: the exit list runs with
/// TC_KILLPROCESS and the process ends with code 1.
#[test]
fn test_sigterm_runs_the_exit_list() {
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    let data_home = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine())
        .arg(sample_path(KILL_TEST))
        .env("WARPINE_HEADLESS", "1")
        .env("WARPINE_OS2ARGS", "child exitlist")
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        .env("XDG_RUNTIME_DIR", data_home.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while drive_c_file(data_home.path(), "KT_EXITLIST.RDY").is_none() {
        if std::time::Instant::now() >= deadline || child.try_wait().unwrap().is_some() {
            let _ = child.kill();
            panic!("the child never got ready");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let sent = Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    assert!(sent.success());
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() { break s; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("SIGTERM did not end the process");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(1));
    assert_eq!(drive_c_file(data_home.path(), "KT_EXITLIST.OUT").as_deref(), Some("tc=3;"));
}

/// SIGTERM ends a process that waits for standard input nobody feeds
/// (found by `ci/check_desktop.sh`): DosRead of a pipe left open polls in
/// steps and sees the end, where a blocking read() kept the process alive
/// past its forced end.
#[test]
fn test_sigterm_ends_a_process_waiting_for_standard_input() {
    let sample = "samples/audio_test/audio_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let data_home = tempfile::tempdir().expect("tempdir");
    let out_path = data_home.path().join("out.txt");
    let out = std::fs::File::create(&out_path).unwrap();
    let mut child = Command::new(warpine())
        .arg(sample_path(sample))
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        .env("XDG_RUNTIME_DIR", data_home.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::piped()).stdout(out).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let _stdin_kept_open = child.stdin.take();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !std::fs::read_to_string(&out_path).unwrap_or_default().contains("Press ENTER") {
        if std::time::Instant::now() >= deadline || child.try_wait().unwrap().is_some() {
            let _ = child.kill();
            panic!("audio_test never waited for input:\n{}", std::fs::read_to_string(&out_path).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let sent = Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    assert!(sent.success());
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if child.try_wait().unwrap().is_some() { break; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("SIGTERM did not end a process waiting for standard input");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A confined process runs with the GPU drivers' shader caches off
/// (`__GL_SHADER_DISK_CACHE=0`, `MESA_SHADER_CACHE_DISABLE=true`; ADR-0111
/// addendum), set by running itself again at its start; unconfined, not.
#[test]
fn a_confined_process_runs_with_the_shader_caches_off() {
    let sample = "samples/audio_test/audio_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    for (sandbox, want) in [(None, true), (Some("off"), false)] {
        let data_home = tempfile::tempdir().expect("tempdir");
        let out_path = data_home.path().join("out.txt");
        let mut cmd = Command::new(warpine());
        cmd.arg(sample_path(sample))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", data_home.path())
            .env("XDG_STATE_HOME", data_home.path())
            .env("XDG_RUNTIME_DIR", data_home.path())
            .env_remove("__GL_SHADER_DISK_CACHE").env_remove("MESA_SHADER_CACHE_DISABLE")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::piped()).stdout(std::fs::File::create(&out_path).unwrap()).stderr(Stdio::null());
        if let Some(v) = sandbox { cmd.env("WARPINE_SANDBOX", v); }
        let mut child = cmd.spawn().expect("spawn warpine");
        let _stdin = child.stdin.take();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !std::fs::read_to_string(&out_path).unwrap_or_default().contains("Press ENTER") {
            assert!(std::time::Instant::now() < deadline && child.try_wait().unwrap().is_none(), "audio_test never started");
            std::thread::sleep(Duration::from_millis(50));
        }
        let environ = std::fs::read(format!("/proc/{}/environ", child.id())).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let vars: Vec<&[u8]> = environ.split(|&b| b == 0).collect();
        for var in [&b"__GL_SHADER_DISK_CACHE=0"[..], b"MESA_SHADER_CACHE_DISABLE=true"] {
            assert_eq!(vars.contains(&var), want, "{} with WARPINE_SANDBOX={sandbox:?}", String::from_utf8_lossy(var));
        }
    }
}

/// Ctrl+\\ in piped keyboard input, a terminal's stand-in for Ctrl+Break,
/// is XCPT_SIGNAL_BREAK for KbdCharIn, which returns the next key (ADR-0093).
#[test]
fn test_ctrl_backslash_from_the_keyboard_is_ctrl_break() {
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    let (out, code, _c) = run_kill_test_mode("kbdbrk", b"\x1Cx");
    assert!(!out.contains("FAIL") && out.matches(": ok").count() == 3, "{out}");
    assert_eq!(code, 0, "{out}");
}

/// SIGQUIT from the host (Ctrl+\\ at a terminal) is
/// XCPT_SIGNAL_BREAK: a handler that continues it sees the break, and the
/// process goes on (ADR-0093).
#[test]
fn test_sigquit_is_ctrl_break() {
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    let data_home = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine())
        .arg(sample_path(KILL_TEST))
        .env("WARPINE_HEADLESS", "1")
        .env("WARPINE_OS2ARGS", "child brk")
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        .env("XDG_RUNTIME_DIR", data_home.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while drive_c_file(data_home.path(), "KT_BRK.RDY").is_none() {
        if std::time::Instant::now() >= deadline || child.try_wait().unwrap().is_some() {
            let _ = child.kill();
            panic!("the child never got ready");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let sent = Command::new("kill").args(["-QUIT", &child.id().to_string()]).status().unwrap();
    assert!(sent.success());
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() { break s; }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("the child did not end after SIGQUIT");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(0), "handled, so not a core dump or a kill");
    assert_eq!(drive_c_file(data_home.path(), "KT_BRK.OUT").as_deref(), Some("break;"));
}

/// A named-pipe session directory left behind by a killed Warpine process
/// is removed when a new session starts; one whose process lives (here: a
/// record naming the test itself) is kept, and so is anything that is not
/// a pipe directory.
#[test]
fn test_stale_pipe_directories_are_removed() {
    if !kvm_available() || !sample_exists(KILL_TEST) { return; }
    use std::os::unix::fs::DirBuilderExt;
    let runtime = tempfile::tempdir().expect("tempdir");
    let uid = std::fs::metadata("/proc/self").map(|m| { use std::os::unix::fs::MetadataExt; m.uid() }).unwrap();
    let make = |pid: u32| {
        let p = runtime.path().join(format!("warpine-pipes-{uid}-{pid}"));
        std::fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
        p
    };
    // A process that has ended (spawned and reaped: its pid is free).
    let mut gone = Command::new("true").spawn().unwrap();
    let gone_pid = gone.id();
    gone.wait().unwrap();
    let stale = make(gone_pid);
    std::fs::write(stale.join(format!("p-{gone_pid}")), format!("{gone_pid} 1\n")).unwrap();
    std::fs::write(stale.join("np-0123456789abcdef"), b"").unwrap();
    // A live session: the record names this test process and its start time.
    let me = std::process::id();
    let stat = std::fs::read_to_string(format!("/proc/{me}/stat")).unwrap();
    let start = stat[stat.rfind(')').unwrap() + 2..].split(' ').nth(19).unwrap().to_string();
    let live = make(me);
    std::fs::write(live.join(format!("p-{me}")), format!("{me} {start}\n")).unwrap();
    // Not Warpine's.
    let foreign = make(gone_pid + 1);
    std::fs::write(foreign.join("notes.txt"), b"keep").unwrap();

    // Any program: the sweep runs when a session starts ("eof" ends at once).
    let (out, code) = run_sample_env(KILL_TEST, 15,
                                     &[("XDG_RUNTIME_DIR", runtime.path().to_str().unwrap()),
                                       ("WARPINE_OS2ARGS", "child eof")]);
    assert_eq!(code, 0, "{out}");
    assert!(!stale.exists(), "the dead session's directory is removed");
    assert!(live.join(format!("p-{me}")).exists(), "a live session's directory is kept");
    assert!(foreign.join("notes.txt").exists(), "a directory with other files is kept");
}

/// run kill_test as "child win" in a VIO display (`vio`: None = the PM
/// window, or "fullscreen") under a GUI script that types Ctrl+C and then
/// closes the session; returns C:\KT_WIN.OUT.
fn run_kill_test_window(vio: Option<&str>) -> Option<String> {
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !sample_exists(KILL_TEST) || !has_script {
        eprintln!("skipping: KVM, {KILL_TEST} or util-linux script not available");
        return None;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_dir();
    let session = dir.path().join("session.script");
    std::fs::write(&session, "2000 key ctrl+c\n3500 quit\n").unwrap();
    let mut cmd = Command::new("script");
    cmd.args(["-qec", &format!("timeout 30 {} {}", warpine(), sample_path(KILL_TEST))])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env("RUST_LOG", "error")
        .env("WARPINE_OS2ARGS", "child win")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env("WARPINE_GUI_SCRIPT", &session)
        .env_remove("WARPINE_VIO")
        .env_remove("WARPINE_HEADLESS")
        .stdout(Stdio::null());
    if let Some(vio) = vio {
        cmd.env("WARPINE_VIO", vio);
    }
    // Ended by XCPT_SIGNAL_KILLPROC: exit code 1 (signals.rs).
    let status = cmd.status().expect("run script");
    assert_eq!(status.code(), Some(1), "kill_test session: {status}");
    drive_c_file(dir.path(), "KT_WIN.OUT").or(Some(String::new()))
}

/// Ctrl+C typed in a VIO window is XCPT_SIGNAL_INTR; closing the window
/// asks the program to end: its exit list runs with TC_KILLPROCESS.
#[test]
fn gui_ctrl_c_and_close_in_a_vio_window() {
    let Some(out) = run_kill_test_window(None) else { return };
    assert_eq!(out, "intr;tc=3;");
}

/// npipe_test: named pipes in one process and across processes, pipes
/// passed to child processes (an inherited handle, standard input,
/// standard output), the environment given to DosExecPgm, and
/// DosGiveSharedMem. The sample starts copies of itself.
#[test]
fn test_named_pipes_and_child_pipes() {
    const SAMPLE: &str = "samples/npipe_test/npipe_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("npipe_test: ") && !l.contains(": done")).collect();
    assert!(checks.len() >= 60, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("npipe_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// shmem_test: shared memory between a parent and a child (two Warpine
/// processes): named, gettable and giveable blocks at the same address in
/// both, a given block outliving the giver's DosFreeMem, a child's block
/// gone when it ends, one it gave kept by the parent (ADR-0049); guest
/// code reaches only the blocks its process holds, with the access it
/// holds them with (ADR-0049 addendum); a suballocation pool in a shared
/// block is one pool for both, ending with its last attach or its block
/// (ADR-0133).
#[test]
fn test_shared_memory_between_processes() {
    const SAMPLE: &str = "samples/shmem_test/shmem_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("shmem_test: ") && !l.contains(": done")).collect();
    assert!(checks.iter().filter(|l| l.contains(": child: ")).count() >= 28, "the child's checks:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains("shmem_test: done 51/51"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// shsem_test: shared semaphores between a parent and a child: named and
/// DC_SEM_SHARED events and mutexes opened by name and by handle, waits
/// woken from the other process, a muxwait list of shared events, a mutex
/// left owned by the ended child (ERROR_SEM_OWNER_DIED), a semaphore only
/// the child had open gone with it, and a named muxwait list the child
/// opens, reads and adds to (ADR-0050 and its addendum).
#[test]
fn test_shared_semaphores_between_processes() {
    const SAMPLE: &str = "samples/shsem_test/shsem_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("shsem_test: ") && !l.contains(": done")).collect();
    assert!(checks.iter().filter(|l| l.contains(": child: ")).count() >= 24, "the child's checks:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains("shsem_test: done 33/33"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// xcpt_thread_test: every thread has its own exception-handler chain (a
/// created thread starts with an empty one; exceptions reach only the
/// raising thread's handlers), and XCPT_CONTINUE_EXECUTION returns from
/// DosRaiseException with the caller's registers intact.
#[test]
fn test_exception_chains_are_per_thread() {
    const SAMPLE: &str = "samples/xcpt_thread_test/xcpt_thread_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("xcpt_thread_test: ") && !l.contains(": done")).collect();
    assert!(checks.len() >= 17, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("xcpt_thread_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ring_test (ADR-0113): every 32-bit thread's task register names its
/// TSS, and its segments are the flat ones (code 0x08, data 0x10, the
/// TIB at 0x18) with RPL 3; FS reaches its TIB. CLI raises
/// XCPT_PRIVILEGED_INSTRUCTION, a context record cannot raise IOPL, the
/// GDT, the ring-0 window, the paging arena, the process tables and the
/// PDPTs cannot be read, the API thunks' 4 MB cannot be written, and
/// DosQueryMem refuses output pointers into the thunks, tables and PDPTs.
#[test]
fn every_thread_has_a_tss_and_the_flat_segments() {
    let Some(out) = text_checks_pass_env("samples/ring_test/ring_test.exe", "ring_test", 21, &[]) else { return };
    assert!(out.contains("ring_test info: running at ring 3"), "{out}");
    assert!(out.contains("ring_test info: thread 2: running at ring 3"), "{out}");
}

/// xcpt_breakpoint_test: a program's own INT3 (and INT 3, CD 03) raises
/// XCPT_BREAKPOINT, continuable, with EIP and ExceptionAddress past the
/// instruction; with no handler it ends the process as an unhandled
/// exception, its exit list run with TC_EXCEPTION.
#[test]
fn a_programs_breakpoint_raises_xcpt_breakpoint() {
    const SAMPLE: &str = "samples/xcpt_breakpoint_test/xcpt_breakpoint_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 20);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("xcpt_breakpoint_test: done 8/8"), "{out}");
    assert!(out.contains("xcpt_breakpoint_test: INT3 with no handler"), "{out}");
    assert_eq!(out.matches("xcpt_breakpoint_test: exit list tc=4").count(), 1, "TC_EXCEPTION once:\n{out}");
    assert_eq!(code, 1, "{out}");
}

/// mem_protect_test (ADR-0114): DosAllocMem / DosSetMem / DosQueryMem page
/// states held by the page tables: reserved, read-only and decommitted
/// pages fault, committed pages start zeroed, guard pages raise
/// XCPT_GUARD_PAGE_VIOLATION once, the calls' errors, and a page made
/// read-only faults on another thread whose TLB held it writable, and on
/// one writing it all the time, none of whose writes lands after DosSetMem
/// returns (a TLB shootdown, ADR-0114 addendum), the
/// program's code object cannot be written, and freed or never allocated
/// memory cannot be read.
#[test]
fn page_states_of_allocated_memory_hold() {
    text_checks_pass_env("samples/mem_protect_test/mem_protect_test.exe", "mem_protect_test", 49, &[]);
}

/// stack_grow_test (ADR-0114): a thread's stack is sparse, grows as it is
/// used (also by a frame larger than a page), and raises
/// XCPT_UNABLE_TO_GROW_STACK near its bottom, which a handler leaves by
/// longjmp; STACK_COMMITTED commits it whole. The main thread's stack
/// too: its bounds in the TIB, sparse, growing and running out.
#[test]
fn thread_stacks_grow_and_run_out() {
    text_checks_pass_env("samples/stack_grow_test/stack_grow_test.exe", "stack_grow_test", 18, &[]);
}

/// The checks a text-mode sample with `<prefix>: <name>: ok` lines
/// reported, all passed, at least `min` of them, and exit code 0.
fn assert_text_checks_pass(sample: &str, prefix: &str, min: usize) {
    text_checks_pass_env(sample, prefix, min, &[]);
}

/// [`assert_text_checks_pass`] with extra environment variables; the
/// output, or None when the sample cannot run here.
fn text_checks_pass_env(sample: &str, prefix: &str, min: usize, env: &[(&str, &str)]) -> Option<String> {
    if !kvm_available() || !sample_exists(sample) { return None; }
    let (out, code) = run_sample_env(sample, 30, env);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with(&format!("{prefix}: ")) && !l.contains(": done")).collect();
    assert!(checks.len() >= min, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("{prefix}: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
    Some(out)
}

/// An exception in 16-bit code reaches a 32-bit handler in flat mode
/// (ADR-0110 addendum): the handler runs with the flat code selector,
/// sees the 16-bit selector in its context record, and continuing
/// restores it, so the 16-bit code returns to its caller. A guard page
/// touched from 16-bit code that no handler takes goes on there with the
/// 16-bit segments (code review 2026-12-09).
#[test]
fn exceptions_in_16_bit_code_reach_flat_handlers() {
    text_checks_pass_env("samples/xcpt16_test/xcpt16_test.exe", "xcpt16_test", 6, &[]);
}

/// A fault in 16-bit code that nothing handles ends the program with its
/// exit list, whose routines are 32-bit code (review of round 47b).
#[test]
fn an_unhandled_fault_in_16_bit_code_runs_the_exit_list() {
    const SAMPLE: &str = "samples/xcpt16_test/xcpt16_test.exe";
    if !can_run(SAMPLE) { return; }
    let (out, _) = run_sample_args(SAMPLE, &["unhandled"], 15, &[]);
    assert!(out.contains("xcpt16_test: exit routine: ok"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
}

/// Ported software as regression inputs (ADR-0175 addendum): the tools of
/// bitwiseworks' LIBCn package (`vendor/setup_ported.sh`; the test skips
/// without them, CI's watcom entry fetches them). Each loads with every
/// module it needs (pages packed with EXEPACK:2 by another linker,
/// LIBCN0.DLL without an MZ stub, fixup records with source lists and
/// selectors, imports from `doscalls`, by name and of DOS32TIB) and runs
/// to its end without a crash: LIBCn's start-up calls 16-bit APIs through
/// its Far16 thunk, which needs code tiles. Run without arguments, each
/// says how to use it, or ends with 0; `emxexp` given an Open Watcom
/// object lists its exports and `listomf` dumps its records. `dllar.exe` runs the REXX script it carries;
/// `ld.exe`'s 24 MB stack object is placed in the allocator (ADR-0094).
#[test]
fn ported_libcn_tools_load() {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/ported/bin");
    if !kvm_available() || !bin.join("libcn0.dll").exists() { return; }
    let run = |tool: &Path, args: &[&str], files: &[(&str, &[u8])]| {
        let home = tempfile::tempdir().expect("tempdir");
        let drive_c = home.path().join("warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        for (name, data) in files { std::fs::write(drive_c.join(name), data).unwrap(); }
        let mut child = Command::new(warpine()).arg(tool).args(args)
            .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", home.path()).env("XDG_STATE_HOME", home.path())
            .env("XDG_RUNTIME_DIR", home.path()).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "warn")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("run warpine");
        let output = read_while_it_runs(child.stdout.take());
        let errors = read_while_it_runs(child.stderr.take());
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() {
            if std::time::Instant::now() > deadline { let _ = child.kill(); }
            std::thread::sleep(Duration::from_millis(50));
        }
        let status = child.wait().unwrap();
        let crashed = std::fs::read_dir(home.path().join("warpine")).into_iter().flatten().flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("warpine-crash"));
        (output.join().unwrap(), errors.join().unwrap(), status.code(), crashed)
    };
    let mut tools: Vec<_> = std::fs::read_dir(&bin).unwrap().filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "exe")).collect();
    tools.sort();
    assert!(tools.len() >= 18, "LIBCn's and LIBCx's tools: {tools:?}");
    for tool in &tools {
        let (stdout, stderr, code, crashed) = run(tool, &[], &[]);
        let name = tool.file_name().unwrap().to_string_lossy();
        // LIBCX0.DLL's 13 TCPIP32 imports (ADR-0182) and its DosStartSession resolve too.
        for refused in ["Failed to load executable", "' failed:", "needs calls that", "needs what its modules", "needs modules that"] {
            assert!(!stderr.contains(refused), "{name}: {refused}\n{stderr}");
        }
        assert!(!crashed, "{name} crashed\n{stderr}");
        // dllar.exe runs the REXX script it carries (DIRECTORY() first).
        assert!(!stderr.contains("REX00"), "{name}: a REXX error\n{stderr}");
        assert!(!(stdout.trim().is_empty() && stderr.trim().is_empty()) || code == Some(0), "{name}: neither output nor success\n{stderr}");
    }
    let obj = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/dll_noinit/noinit.obj"));
    if let Ok(obj) = obj {
        let (stdout, stderr, code, _) = run(&bin.join("emxexp.exe"), &["C:\\NOINIT.OBJ"], &[("NOINIT.OBJ", &obj)]);
        let exports: Vec<&str> = stdout.lines().filter_map(|l| l.trim().strip_prefix('"')?.split('"').next()).collect();
        assert_eq!((exports, code), (vec!["NoInitAdd", "NoInitTwice", "NoInitAnswer"], Some(0)), "{stdout}{stderr}");
        // listomf dumps its OMF records: the public definitions at their offsets.
        let (stdout, stderr, code, _) = run(&bin.join("listomf.exe"), &["C:\\NOINIT.OBJ"], &[("NOINIT.OBJ", &obj)]);
        let publics: Vec<&str> = stdout.lines().filter(|l| l.trim_start().starts_with('#') && l.contains("offset:")).map(str::trim).collect();
        assert_eq!((publics, code), (vec!["#1: \"NoInitAdd\", offset: 0, type: 0", "#2: \"NoInitTwice\", offset: 0x9, type: 0",
                                         "#3: \"NoInitAnswer\", offset: 0x10, type: 0"], Some(0)), "{stdout}{stderr}");
        assert!(stdout.contains("PUBDEF32") && stdout.trim_end().ends_with("MODEND:"), "{stdout}");
    }
}

/// Packed pages (EXEPACK, ADR-0176): exepack_test and its DLL as Open
/// Watcom linked them, then with every page that shrinks packed by
/// `lx-link --repack`, iterated (1) and compressed (2): each run passes
/// every check, so each packed page expanded exactly, the DLL's too.
#[test]
fn packed_pages_load_as_they_were_linked() {
    let (exe, dll) = ("samples/exepack_test/exepack_test.exe", "samples/exepack_test/exepkdll.dll");
    if text_checks_pass_env(exe, "exepack_test", 8, &[]).is_none() { return; }
    for method in ["1", "2"] {
        let dir = tempfile::tempdir().expect("tempdir");
        for file in [exe, dll] {
            let out = dir.path().join(Path::new(file).file_name().unwrap());
            let status = Command::new(env!("CARGO_BIN_EXE_lx_link"))
                .args(["--exepack", method, "--repack", file, "-o"]).arg(&out).status().expect("run lx-link");
            assert!(status.success(), "lx-link --exepack {method} --repack {file}");
            let (before, after) = (std::fs::read(file).unwrap(), std::fs::read(&out).unwrap());
            assert_eq!(before.len(), after.len(), "packed in place");
            assert_ne!(before, after, "{file}: some page packed by method {method}");
        }
        let packed = dir.path().join("exepack_test.exe");
        text_checks_pass_env(packed.to_str().unwrap(), "exepack_test", 8, &[]).expect("the packed program ran");
    }
}

/// The Landlock sandbox (ADR-0111): a confined process cannot read the
/// home directory, can read the system's files, and is not confined with
/// WARPINE_SANDBOX=off. Skipped on a kernel without Landlock.
#[test]
fn the_sandbox_keeps_the_home_directory_out_of_reach() {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|h| h.is_dir()) else { return };
    let check = |path: &std::path::Path, sandbox: Option<&str>| {
        let mut cmd = Command::new(warpine());
        cmd.arg("--sandbox-check").arg(path).env("RUST_LOG", "error");
        match sandbox {
            Some(v) => { cmd.env("WARPINE_SANDBOX", v); }
            None => { cmd.env_remove("WARPINE_SANDBOX"); }
        }
        String::from_utf8_lossy(&cmd.output().expect("run warpine").stdout).into_owned()
    };
    let out = check(&home, None);
    if out.starts_with("Ok(Unsupported)") { return; }
    assert_eq!(out.trim(), "Ok(Confined { fully: true }): denied", "the home directory");
    assert_eq!(check(std::path::Path::new("/usr"), None).trim(), "Ok(Confined { fully: true }): readable");
    assert_eq!(check(&home, Some("off")).trim(), "Ok(Disabled): readable");
}

/// Which sockets and devices a process reaches should its guest escape
/// (ADR-0111 addendum 2027-01-02): a program its session's, and nobody
/// else's in the runtime directory, where it writes nothing either. The
/// sockets need Landlock ABI 9; the rest holds on every kernel that has it.
#[test]
fn a_confined_process_reaches_only_its_own_sockets() {
    let runtime = tempfile::tempdir().expect("tempdir");
    let at = |n: &str| runtime.path().join(n);
    for d in ["warpine-pipes-1", "warpine-pipes-1-services", "systemd"] { std::fs::create_dir(at(d)).unwrap(); }
    std::fs::write(at("systemd/a.service"), "").unwrap();
    std::fs::write(at("warpine-pipes-1/f"), "").unwrap();
    let names = ["warpine-pipes-1/np-1", "warpine-pipes-1-services/desktop.sock", "bus", "systemd/private", "wayland-0"];
    let _listeners: Vec<_> = names.iter().map(|n| std::os::unix::net::UnixListener::bind(at(n)).unwrap()).collect();
    let check = |what: &str, role: &[&str]| {
        let out = Command::new(warpine()).args(["--sandbox-check", what]).args(role).env("RUST_LOG", "error")
            .env("XDG_RUNTIME_DIR", runtime.path()).env("WAYLAND_DISPLAY", "wayland-0").env_remove("DISPLAY")
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", at("bus").display())).env_remove("WARPINE_SANDBOX").output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let (session, services) = (at("warpine-pipes-1"), at("warpine-pipes-1-services"));
    let (session, services) = (session.to_str().unwrap(), services.to_str().unwrap());
    let program = ["program", session, services];
    let write = |f: &str, role: &[&str]| check(&format!("write:{}", at(f).display()), role);
    let first = write("warpine-pipes-1/f", &program);
    if first.starts_with("Ok(Unsupported)") { return; }
    assert_eq!(first, "Ok(Confined { fully: true }): made");
    assert_eq!(write("systemd/a.service", &program), "Ok(Confined { fully: true }): denied", "what the user's service manager reads");
    for device in ["/dev/dri", "/dev/uinput", "/dev/input"] {
        assert_eq!(check(device, &program), "Ok(Confined { fully: true }): denied", "{device}");
    }
    // That no starter answers widens nothing, as who broke out could see to
    // that: only the host's word does.
    let alone = |off: bool| {
        let mut c = Command::new(warpine());
        c.args(["--sandbox-check", &format!("write:{}", at("systemd/a.service").display())]).env("RUST_LOG", "error")
            .env("XDG_RUNTIME_DIR", runtime.path()).env_remove("WARPINE_SANDBOX").env_remove("WARPINE_GUI_SCRIPT").env_remove("WARPINE_PACKAGE_STARTER");
        if off { c.env("WARPINE_PACKAGE_STARTER", "off"); }
        String::from_utf8_lossy(&c.output().expect("run warpine").stdout).trim().to_string()
    };
    assert_eq!(alone(false), "Ok(Confined { fully: true }): denied", "no starter answers");
    assert_eq!(alone(true), "Ok(Confined { fully: true }): made", "the host switched it off");
    if landlock_abi() < 9 { return; }
    let may = |role: &[&str]| -> Vec<bool> {
        names.iter().map(|n| match check(&format!("connect:{}", at(n).display()), role).rsplit(": ").next() {
            Some("made") => true, Some("denied") => false, other => panic!("{n} {role:?}: {other:?}"),
        }).collect()
    };
    assert_eq!(may(&program), [true, true, false, false, false], "a program");
    assert_eq!(may(&["desktop-server", services]), [true, true, true, false, true], "the desktop server");
    assert_eq!(may(&["bus-server", services]), [true, true, false, false, false], "the bus (its system-call filter refuses these too)");
    assert_eq!(may(&["package", session]), [true, false, false, false, false], "a package");
    assert_eq!(may(&["gpu"]), [false; 5], "a graphics process");
    assert_eq!(may(&["input-service"]), [false; 5], "the input service");
}

/// A package's process makes no file beside its session directory
/// (ADR-0167 amendment): its Landlock rules grant its session directory, not
/// the runtime directory, so the services directory where the bus and the
/// desktop server keep their sockets and locks stays out of its reach; a
/// program outside packages still makes files there.
#[test]
fn a_package_makes_no_file_in_the_services_directory() {
    let runtime = tempfile::tempdir().expect("tempdir");
    let session = runtime.path().join("warpine-pipes-1");
    let services = runtime.path().join("warpine-pipes-1-services");
    for d in [&session, &services] { std::fs::create_dir(d).unwrap(); }
    let check = |path: &std::path::Path, package: bool| {
        let mut cmd = Command::new(warpine());
        cmd.arg("--sandbox-check").arg(path).env("RUST_LOG", "error").env("XDG_RUNTIME_DIR", runtime.path())
            .env_remove("WARPINE_SANDBOX");
        if package { cmd.arg("package").arg(&session); }
        String::from_utf8_lossy(&cmd.output().expect("run warpine").stdout).trim().to_string()
    };
    let out = check(&services.join("bus.sock"), true);
    if out.starts_with("Ok(Unsupported)") { return; }
    assert_eq!(out, "Ok(Confined { fully: true }): denied", "the services directory");
    assert_eq!(check(&runtime.path().join("bus.sock"), true), "Ok(Confined { fully: true }): denied", "the runtime directory");
    assert_eq!(check(&session.join("np-1"), true), "Ok(Confined { fully: true }): made", "its session directory");
    assert_eq!(check(&session.join("np-2.sock"), true), "Ok(Confined { fully: true }): made", "a pipe's socket there");
    assert_eq!(check(&services.join("desktop.lock"), true), "Ok(Confined { fully: true }): denied", "no lock in the services directory");
    // The bus's kind of address, an abstract socket: out of a package's
    // reach where Landlock scopes them (ABI 6), within an ordinary one's.
    use std::os::linux::net::SocketAddrExt;
    let name = format!("warpine-test-{}", std::process::id());
    let _listener = std::os::unix::net::UnixListener::bind_addr(
        &std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap()).unwrap();
    let target = std::path::PathBuf::from(format!("abstract:{name}"));
    if landlock_abi() >= 6 {
        assert_eq!(check(&target, true), "Ok(Confined { fully: true }): denied", "a package reaches no abstract socket outside");
    }
    let unscoped = Command::new(warpine()).arg("--sandbox-check").arg(&target).arg("package").arg(&session)
        .env("RUST_LOG", "error").env("XDG_RUNTIME_DIR", runtime.path()).env("WARPINE_SANDBOX", "off").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&unscoped.stdout).trim(), "Ok(Disabled): made", "without the sandbox it connects");
    // Signals (ADR-0169, decision 5): a package's process signals no
    // process outside its domain, here one this test started; an ordinary
    // program's still does.
    let mut other = Command::new("sleep").arg("30").spawn().expect("sleep");
    let target = std::path::PathBuf::from(format!("signal:{}", other.id()));
    if landlock_abi() >= 6 {
        assert_eq!(check(&target, true), "Ok(Confined { fully: true }): denied", "a package signals no process outside");
    }
    assert!(check(&target, false).ends_with(": made"), "an ordinary program signals it");
    let _ = other.kill();
    let _ = other.wait();
}

/// The system-call filter (ADR-0124): the kernel holds one seccomp filter
/// for each role; threads still start (`clone3` answers ENOSYS, the C
/// library falls back to `clone`); a program may start processes, the
/// desktop server may not. Every other integration test runs filtered too.
#[test]
fn the_syscall_filter_is_installed_per_role() {
    let check = |role: &str| {
        let out = Command::new(warpine()).arg("--syscall-check").arg(role).env("RUST_LOG", "error")
            .output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let guest = check("guest");
    if guest.starts_with("Ok(Unsupported)") { return; }
    // One filter more than this test runs under (a container may add its own).
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let ours: u32 = status.lines().find_map(|l| l.strip_prefix("Seccomp_filters:"))
        .and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    let filters = ours + 1;
    assert_eq!(guest, format!("Ok(Filtered)\nseccomp: 2\nfilters: {filters}\nthread: ok\nexec: ok\n"));
    assert_eq!(check("desktop-server"),
               format!("Ok(Filtered)\nseccomp: 2\nfilters: {filters}\nthread: ok\nexec: EPERM\n"));
    for role in ["input-service", "process-keeper", "gpu"] { assert_eq!(check(role), check("desktop-server"), "{role}"); }
}

/// The input service (ADR-0215) reads everything typed into text fields: it
/// reaches no file, not even those every program may read.
#[test]
fn the_input_service_reaches_no_file() {
    let check = |path: &str, role: &[&str]| {
        let out = Command::new(warpine()).args(["--sandbox-check", path]).args(role).env("RUST_LOG", "error")
            .env_remove("WARPINE_SANDBOX").output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    if check("/usr", &[]) != "Ok(Confined { fully: true }): readable" { return; }
    for path in ["/usr", "/etc/hostname", "/dev/null", "/tmp"] {
        assert_eq!(check(path, &["input-service"]), "Ok(Confined { fully: true }): denied", "{path}");
    }
}

/// A graphics process (ADR-0217) reaches the system's files, and nothing of
/// the user's nor the session's.
#[test]
fn the_graphics_process_reaches_no_file_of_the_users() {
    let elsewhere = tempfile::tempdir().unwrap();
    let check = |path: &std::path::Path| {
        let out = Command::new(warpine()).arg("--sandbox-check").arg(path).arg("gpu").env("RUST_LOG", "error")
            .env_remove("WARPINE_SANDBOX").output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    if check(std::path::Path::new("/usr")) != "Ok(Confined { fully: true }): readable" { return; }
    for path in [elsewhere.path(), std::path::Path::new("/dev/kvm"), std::path::Path::new("/tmp"), std::path::Path::new("/run")] {
        assert_eq!(check(path), "Ok(Confined { fully: true }): denied", "{}", path.display());
    }
}

/// `--gpu-check` (ADR-0217): with Vulkan off there is no device and no
/// graphics process; with it on, a host with a driver names its devices.
#[test]
fn the_gpu_check_names_the_hosts_devices() {
    let run = tempfile::tempdir().unwrap();
    let check = |gpu: &str| Command::new(warpine()).arg("--gpu-check").env("RUST_LOG", "error").env("WARPINE_GPU", gpu)
        .env("XDG_RUNTIME_DIR", run.path()).env("XDG_DATA_HOME", run.path()).env("XDG_STATE_HOME", run.path()).output().expect("run warpine");
    let off = check("off");
    assert_eq!((off.status.code(), off.stdout.len()), (Some(1), 0), "{}", String::from_utf8_lossy(&off.stderr));
    let on = check("on");
    let (text, why) = (String::from_utf8_lossy(&on.stdout), String::from_utf8_lossy(&on.stderr));
    if on.status.success() {
        assert!(!text.is_empty() && text.lines().all(|l| l.contains(": Vulkan 1.")), "{text}");
    } else {
        // A host without a driver, or without the loader library.
        assert!(why.contains("Result(-9)") || why.contains("Result(-3)") || why.is_empty(), "{why}");
        assert!(std::env::var_os("WARPINE_REQUIRE_VULKAN").is_none(), "no Vulkan here: {why}");
    }
}

/// A new session removes the thread-accounting directories that killed
/// sessions left in the runtime directory (`session_threads::sweep_stale`):
/// one whose creator is gone goes, one of a live process stays.
#[test]
fn a_new_session_sweeps_stale_session_directories() {
    use std::os::unix::fs::MetadataExt;
    const SAMPLE: &str = "samples/hello/hello.exe";
    if !can_run(SAMPLE) { return; }
    let run = tempfile::tempdir().unwrap();
    let uid = std::fs::metadata(run.path()).unwrap().uid();
    // PID_MAX_LIMIT: never a live process; this test's own pid: alive.
    let stale = run.path().join(format!("warpine-threads-{uid}-4194304"));
    let live = run.path().join(format!("warpine-threads-{uid}-{}", std::process::id()));
    for dir in [&stale, &live] {
        std::fs::create_dir(dir).unwrap();
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let (out, code) = run_sample_args(SAMPLE, &[], 20, &[("XDG_RUNTIME_DIR", run.path().to_str().unwrap())]);
    assert_eq!(code, 0, "{out}");
    assert!(!stale.exists(), "the stale directory is gone");
    assert!(live.exists(), "a live process's directory stays");
}

/// xcpt_unwind_test (ADR-0110): DosUnwindException calls the handlers
/// above its target with EH_UNWINDING, newest first, and unlinks them
/// (to a record, END_OF_CHAIN, UNWIND_ALL; a stray target refused);
/// longjmp unwinds the handlers registered since setjmp; a handler leaves
/// a NULL-pointer access violation by longjmp, three times over (FS still
/// reaches the TIB after Open Watcom's longjmp reloads it); and
/// DosRaiseException fills in ExceptionAddress. From Open Watcom, GCC
/// and clang alike.
#[test]
fn test_dos_unwind_exception_longjmp_and_null_traps() {
    assert_text_checks_pass("samples/xcpt_unwind_test/xcpt_unwind_test.exe", "xcpt_unwind_test", 28);
}

/// wcxx_throw_test (ADR-0110): Open Watcom's C++ runtime throws by
/// DosRaiseException and unwinds by DosUnwindException, whose handler
/// calls run the destructors: through three frames, a rethrow, an inner
/// catch, past an OS/2 handler, after an access violation under a try.
#[test]
fn test_open_watcom_cxx_exceptions_run_destructors() {
    assert_text_checks_pass("samples/wcxx_throw_test/wcxx_throw_test.exe", "wcxx_throw_test", 12);
}

/// thread_last_test: thread 1 ends with DosExit(EXIT_THREAD) while another
/// thread runs; the process goes on until that last thread ends with
/// DosExit(EXIT_THREAD, 5), whose result becomes the exit code.
#[test]
fn test_thread_exit_of_the_last_thread_ends_the_process() {
    const SAMPLE: &str = "samples/thread_exit_test/thread_last_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 15);
    assert!(out.contains("thread_exit_test: DosCreateThread(last thread): ok"), "{out}");
    assert!(out.contains("thread_exit_test: main thread ends"), "{out}");
    assert!(out.contains("thread_exit_test: last thread ends the process"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 5, "exit code of the last thread's DosExit(EXIT_THREAD, 5)\n{out}");
}

/// Termination codes exit-list routines get (bsedos.h).
const TC_EXIT: u32 = 0;
const TC_TRAP: u32 = 2;
const TC_EXCEPTION: u32 = 4;

/// Run one exitlist_test variant: every check before the process ends and
/// (when `runs` is set) in the exit-list routines passes, the routines
/// getting termination code `tc`; returns stdout.
fn run_exitlist_variant(exe: &str, code_want: i32, runs: bool, tc: u32) -> Option<String> {
    let sample = format!("samples/exitlist_test/{exe}");
    if !kvm_available() || !sample_exists(&sample) { return None; }
    let (out, code) = run_sample(&sample, 20);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.lines().any(|l| l.starts_with("exitlist_test: done ")), "{out}");
    if runs {
        assert!(out.contains("exitlist_test: sequence BCAL"), "routines in order:\n{out}");
        assert!(out.contains("exitlist_test: exit list done "), "{out}");
        assert!(!out.contains("routine N"), "a removed routine ran:\n{out}");
        assert!(out.contains("B: runs on thread 1: ok"), "{out}");
        let tc = format!("tc={tc}");
        assert!(out.lines().filter(|l| l.contains(": routine ")).all(|l| l.ends_with(&tc)), "{tc}:\n{out}");
    } else {
        assert!(!out.contains(": routine "), "no exit list once thread 1 has ended:\n{out}");
    }
    assert_eq!(code, code_want, "{out}");
    Some(out)
}

/// missing_call_test (ADR-0245): a 32-bit program that imports calls and a
/// DLL Warpine lacks starts, and ends when it makes such a call, by
/// ordinal or by name: the report names it, the exit list runs, and
/// nothing after the call does. With `calls.missing = "fail"` it gets an
/// error, or 0, and goes on. DosQueryProcAddr finds none of them.
#[test]
fn test_a_missing_call_ends_a_32_bit_program() {
    let sample = "samples/missing_call_test/missing_call_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    for (mode, says, answer) in [
        (None, format!("It called DOSCALLS.114 DosSuppressPopUps, which Warpine {} does not have", env!("CARGO_PKG_VERSION")), 1),
        (Some("thread"), format!("It called DOSCALLS.114 DosSuppressPopUps, which Warpine {} does not have", env!("CARGO_PKG_VERSION")), 1),
        (Some("module"), "It called NOWHERE.7, whose module was not found".to_string(), 0),
        (Some("name"), "It called NOWHERE.GoneByName, whose module was not found".to_string(), 0)] {
        let args: Vec<&str> = mode.into_iter().collect();
        let (out, code) = run_sample_args(sample, &args, 20, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert_eq!(out.matches(": ok").count(), 12, "{mode:?}:\n{out}");
        assert!(!out.contains("FAIL") && !out.contains("answered"), "{mode:?}:\n{out}");
        assert!(out.contains(&says) && out.contains("the exit list runs, after an exception: ok") && code != 0, "{mode:?}: {code}\n{out}");
        let (out, code) = run_sample_args(sample, &args, 20, &[("WARPINE_MISSING_CALLS", "fail")]);
        assert!(out.contains(&format!("missing_call_test: answered {answer}\r\n")) && code == 0, "{mode:?}: {code}\n{out}");
        assert_eq!((out.matches(": ok").count(), out.contains("FAIL")), (11, false), "{mode:?}:\n{out}");
    }
    // Called by an exit-list routine: the process ends already, with its own
    // code, and the next routine still runs.
    for (setting, answered) in [("stop", false), ("fail", true)] {
        let (out, code) = run_sample_args(sample, &["exit"], 20, &[("WARPINE_CRASH_DIALOG", "off"), ("WARPINE_MISSING_CALLS", setting)]);
        assert_eq!(out.contains("answered 1 to an exit routine"), answered, "{setting}:\n{out}");
        assert!(out.contains("the exit list goes on, at the end: ok") && !out.contains("FAIL") && code == 0, "{setting}: {code}\n{out}");
    }
}

/// exitlist_test: DosExitList error codes; DosExit(EXIT_PROCESS, 3) from
/// thread 1 runs the routines (by order, last added first, one added and
/// one removed while the list runs) before the process ends with code 3.
#[test]
fn test_exit_list_runs_at_dos_exit_process() {
    let Some(out) = run_exitlist_variant("exitlist_test.exe", 3, true, TC_EXIT) else { return };
    let routines = out.find("routine B").unwrap();
    assert!(out.find("exitlist_test: done ").unwrap() < routines, "the routines run at the end:\n{out}");
}

/// exitlist_thread: thread 2 ends the process (DosExit(EXIT_PROCESS, 4))
/// while thread 1 waits; the exit list runs, on thread 1.
#[test]
fn test_exit_list_runs_when_another_thread_ends_the_process() {
    run_exitlist_variant("exitlist_thread.exe", 4, true, TC_EXIT);
}

/// exitlist_hlt: thread 1 executes HLT, a privileged instruction at ring
/// 3 (ADR-0113), as on OS/2; unhandled, it ends the process with
/// TC_EXCEPTION, its exit list run, exit code 1.
#[test]
fn test_exit_list_runs_after_hlt() {
    let Some(out) = run_exitlist_variant("exitlist_hlt.exe", 1, true, TC_EXCEPTION) else { return };
    assert!(!out.contains("went on after HLT"), "{out}");
}

/// exitlist_mainlast: thread 1 is the last thread and ends with
/// DosExit(EXIT_THREAD, 6); the exit list runs.
#[test]
fn test_exit_list_runs_when_thread_1_ends_last() {
    run_exitlist_variant("exitlist_mainlast.exe", 6, true, TC_EXIT);
}

/// exitlist_nomain: thread 1 ends first; the last thread ending the
/// process does not run the exit list (thread 1 is gone).
#[test]
fn test_exit_list_does_not_run_after_thread_1_ended() {
    run_exitlist_variant("exitlist_nomain.exe", 5, false, TC_EXIT);
}

/// semquery_test: post counts (DosResetEventSem / DosQueryEventSem),
/// DosQueryMutexSem, DosOpenMuxWaitSem / DosAddMuxWaitSem /
/// DosDeleteMuxWaitSem / DosQueryMuxWaitSem and their error codes.
#[test]
fn test_semaphore_queries() {
    const SAMPLE: &str = "samples/semquery_test/semquery_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("semquery_test: ") && !l.contains(": done")).collect();
    assert!(checks.len() >= 70, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("semquery_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// semfollow_test: DCE_POSTONE / DCE_AUTORESET, ERROR_SEM_OWNER_DIED for a
/// mutex whose owner thread ended, ERROR_SEM_BUSY, muxwait wake-ups, pipe
/// semaphores (DosSetNPipeSem / DosQueryNPipeSemState), and a suballocation
/// pool freed with DosFreeMem without DosSubUnsetMem.
#[test]
fn test_semaphore_pipe_and_suballoc_follow_ups() {
    const SAMPLE: &str = "samples/semfollow_test/semfollow_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("semfollow_test: ") && !l.contains(": done")).collect();
    assert!(checks.len() >= 60, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("semfollow_test: done {n}/{n}", n = checks.len())), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// kernel2_test: DosEnterCritSec / DosExitCritSec, DosAsyncTimer /
/// DosStartTimer / DosStopTimer, DosSearchPath, DosQueryModuleName and the
/// DosSub* suballocator. Drive C is a temporary directory (the sample
/// creates and removes `K2DIR` in its current directory).
#[test]
fn test_kernel_batch2() {
    const SAMPLE: &str = "samples/kernel2_test/kernel2_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let xdg = dir.path().to_string_lossy().into_owned();
    let (out, code) = run_sample_env(SAMPLE, 60, &[("XDG_DATA_HOME", xdg.as_str())]);
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with("kernel2_test: ") && !l.contains(": done") && !l.contains(": note "))
        .collect();
    assert!(checks.len() >= 90, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("kernel2_test: done {n}/{n}", n = checks.len())), "{out}");
    assert!(out.contains("kernel2_test: note exe = C:\\KERNEL2_TEST.EXE"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// pipe_test: DosCreatePipe, DosWrite, DosRead.
#[test]
fn test_pipe() {
    if !can_run("samples/pipe_test/pipe_test.exe") { return; }
    let (out, code) = run_sample("samples/pipe_test/pipe_test.exe", 15);
    assert_eq!(code, 0, "pipe_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("DosCreatePipe rc=0"), "pipe create:\n{out}");
    assert!(out.contains("Read from pipe: 'Pipe Test Data'"), "pipe read:\n{out}");
}

/// pipe_block_test: a thread blocked in DosWrite on a full anonymous pipe
/// is ended by DosKillThread (the write waits in steps a kill can stop,
/// ADR-0035 addendum), and one whose reader closes gets ERROR_BROKEN_PIPE;
/// a reader whose handle is closed gets ERROR_INVALID_HANDLE; a named
/// pipe's server that waits to write is ended by DosDisConnectNPipe.
/// Before, the killed thread stayed in its write and DosWaitThread never
/// returned: the 30-s limit catches that.
#[test]
fn test_pipe_block() {
    const SAMPLE: &str = "samples/pipe_block_test/pipe_block_test.exe";
    if !can_run(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    assert_eq!(code, 0, "pipe_block_test exited with {code}\nstdout:\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("pipe_block_test: done 17/17"), "{out}");
}

/// mutex_test: DosCreateMutexSem, recursive locking, inter-thread handoff.
#[test]
fn test_mutex() {
    if !can_run("samples/mutex_test/mutex_test.exe") { return; }
    let (out, code) = run_sample("samples/mutex_test/mutex_test.exe", 15);
    assert_eq!(code, 0, "mutex_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("Recursive locks OK"), "recursive lock:\n{out}");
    assert!(out.contains("Child: Got mutex!"),  "child lock:\n{out}");
}

/// xqueue_test: a queue between processes (ADR-0172). The child opens the
/// parent's queue, writes an element pointing at shared memory it gave the
/// parent, counts it, and may not read, peek at or purge it; the parent
/// reads it with the child's process id and the data at the given address.
#[test]
fn test_queue_between_processes() {
    const SAMPLE: &str = "samples/xqueue_test/xqueue_test.exe";
    if !can_run(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    assert_eq!(code, 0, "xqueue_test exited with {code}\nstdout:\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("xqueue_test: done 33/33"), "{out}");
}

/// queue_test: DosCreateQueue, DosWriteQueue, DosReadQueue.
#[test]
fn test_queue() {
    if !can_run("samples/queue_test/queue_test.exe") { return; }
    let (out, code) = run_sample("samples/queue_test/queue_test.exe", 15);
    assert_eq!(code, 0, "queue_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("DosCreateQueue rc=0"), "queue create:\n{out}");
    assert!(out.contains("DosReadQueue rc=0"),   "queue read:\n{out}");
    assert!(out.contains("msg='Queue Message'"), "queue message:\n{out}");
    assert!(out.contains("same pointer: yes"), "the writer's pointer:\n{out}");
    assert!(out.contains("writer pid: yes"), "REQUESTDATA.pid:\n{out}");
    assert!(out.contains("value passed: yes"), "a count of 0:\n{out}");
    assert!(out.contains("a closed queue's reader woken: ok"), "ADR-0193 rule 1:\n{out}");
}

/// far16_test (ADR-0134 addendum, ADR-0220): a 32-bit program calls 16-bit
/// APIs through Open Watcom's Far16 thunks: the calls of LIBCn's start-up
/// and kill() (DOS16GETINFOSEG, DOS16GETVERSION, DOS16GETPID,
/// DOS16SETSIGHANDLER, DOS16FLAGPROCESS), then VIO, KBD and MOU, which the
/// headers declare as 16-bit calls: cells written and read back, the logical
/// video buffer, the refusals of the full-screen protocol, the font, and a
/// key read from piped input. Then the program runs itself as a child, which
/// finds its OBJ_TILE shared memory at a tile's start.
#[test]
fn a_32_bit_program_calls_16_bit_apis_through_far16_thunks() {
    const SAMPLE: &str = "samples/far16_test/far16_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample_with_input(SAMPLE, &[], 15, &[], b"k");
    assert!(out.contains("far16_test: done 64/64"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ADR-0220: a 32-bit program that makes a 16-bit call Warpine no longer
/// provides ends at once with a report naming the call, after its exit
/// list (`TC_EXCEPTION`), and never gets an answer.
#[test]
fn a_16_bit_call_that_is_gone_ends_the_program_by_name() {
    const SAMPLE: &str = "samples/far16_test/far16_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample_args(SAMPLE, &["removed"], 15, &[]);
    assert!(out.contains("DOSCALLS.49 is a 16-bit OS/2 call Warpine does not provide"), "{out}");
    assert!(out.contains("far16_test: exit routine ran, code 4"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 1, "{out}");
}

/// Review of round 47b: thread 1 waits in a 16-bit `KbdCharIn`. Ctrl+C ends
/// the program (it span for ever), so does the end of the piped input, and
/// so does another thread, each with the exit list; a handler that continues
/// has the call made again.
#[test]
fn a_wait_in_a_16_bit_call_is_interrupted_as_a_32_bit_one() {
    const SAMPLE: &str = "samples/far16_test/far16_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    // (mode, input, whether it ends, the exit routine's code, the exit code)
    for (mode, input, ends, tc, want) in [("wait", &b"\x03"[..], false, 3, 1), ("wait", b"", true, 0, 0),
                                          ("thread", b"", false, 0, 5)] {
        let (out, code) = run_sample_on_input(SAMPLE, &[mode], 15, &[], input, ends);
        assert!(out.contains(&format!("far16_test: exit routine ran, code {tc}")), "{mode} {input:?}: {out}");
        assert!(!out.contains("FAIL"), "{mode} {input:?}: {out}");
        assert_eq!(code, want, "{mode} {input:?}: {out}");
    }
    let (out, code) = run_sample_with_input(SAMPLE, &["caught"], 15, &[], b"\x03x");
    assert!(out.contains("far16_test: done 3/3"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ADR-0220: a 16-bit OS/2 1.x program is refused by its header, saying
/// what it is, on the command line and when a package is built with it.
/// (`DosExecPgm`, `WinStartApp` and `DosLoadModule`: unit tests.)
#[test]
fn a_16_bit_program_is_refused_by_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut ne = vec![0u8; 0x90];
    ne[..2].copy_from_slice(b"MZ");
    ne[0x3C] = 0x80;
    ne[0x80..0x82].copy_from_slice(b"NE");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir(&pkg).unwrap();
    std::fs::write(pkg.join("OLD.EXE"), &ne).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.old\"\nname = \"Old\"\nversion = \"1\"\nprogram = \"OLD.EXE\"\n").unwrap();
    let run = Command::new("timeout").arg("30").arg(warpine()).arg(pkg.join("OLD.EXE"))
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let said = String::from_utf8_lossy(&run.stderr);
    assert_eq!(run.status.code(), Some(1), "{said}");
    assert!(said.contains("OLD.EXE") && said.contains("16-bit OS/2 1.x program"), "{said}");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(dir.path().join("old.wap"))
        .output().expect("wap build");
    let said = String::from_utf8_lossy(&packed.stderr);
    assert!(!packed.status.success() && said.contains("OLD.EXE is a 16-bit OS/2 1.x executable"), "{said}");
    assert!(!dir.path().join("old.wap").exists());
}

/// thunk_test: TIB/PIB layout, DosGetInfoBlocks, DosQuerySysInfo.
#[test]
fn test_thunk() {
    if !can_run("samples/thunk_test/thunk_test.exe") { return; }
    let (out, code) = run_sample("samples/thunk_test/thunk_test.exe", 15);
    assert_eq!(code, 0, "thunk_test exited with {code}\nstdout:\n{out}");
    assert!(out.contains("All tests PASSED!"), "thunk tests failed:\n{out}");
    assert!(out.contains("DosGetInfoBlocks returns 0 OK"), "DosGetInfoBlocks:\n{out}");
    assert!(out.contains("DosQuerySysInfo returns 0 OK"),  "DosQuerySysInfo:\n{out}");
}

/// Whether `compiler` runs here.
fn compiler_available(compiler: &str) -> bool {
    Command::new(compiler).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// we_input_test's session: the client's origin is screen (102, 567).
const WE_INPUT_STEPS: &str = "\
    1000 move 160 436\n\
    1300 click 125 298\n\
    1900 click 125 318\n\
    2500 rdrag 152 467 352 467\n\
    3300 rdrag 322 349 122 467\n\
    4100 rdrag 154 387 239 387\n\
    4900 dblclick 322 349\n\
    5700 rclick 322 349\n\
    6300 drag 498 566 380 500\n\
    7300 key alt+f4\n\
    9500 quit\n";

/// The file of the checks known to fail when a WE program's `OBJ_ANY`
/// memory comes from the reservation area first (ADR-0213 addendum).
const WE_AREA_GAPS: &str = "tests/we_area_gaps.txt";

/// The calls samples/we_places makes: DOSCALLS', and PMWIN's with PMGPI's
/// (its calls.inc, which `loader::we_places` writes; a call that becomes
/// native joins it, and these counts with it).
const WE_PLACES_DOS_CALLS: usize = 206;
const WE_PLACES_PM_CALLS: usize = 310;

/// The resources of a classic OS/2 .res file, by (type, name): memory
/// flags and data.
fn parse_classic_res(path: &Path) -> std::collections::BTreeMap<(u16, u16), (u16, Vec<u8>)> {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut out = std::collections::BTreeMap::new();
    let mut i = 0;
    while i + 12 <= b.len() {
        assert!(b[i] == 0xFF && b[i + 3] == 0xFF, "{}: numeric type and name at {i}", path.display());
        let w = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let size = u32::from_le_bytes([b[i + 8], b[i + 9], b[i + 10], b[i + 11]]) as usize;
        out.insert((w(i + 1), w(i + 4)), (w(i + 6), b[i + 12..i + 12 + size].to_vec()));
        i += 12 + size;
    }
    assert_eq!(i, b.len(), "{}: trailing bytes", path.display());
    out
}

/// ADR-0099: os2rc against the oracle — every resource script in samples/
/// and tests/rc/, compiled by Open Watcom's wrc -zm (with Open Watcom's
/// headers) and by os2rc (with the SDK's), gives the same resources,
/// byte for byte. Skips when Open Watcom is not installed.
#[test]
fn os2rc_matches_open_watcom_wrc() {
    let watcom = std::fs::canonicalize("vendor/watcom").ok();
    let Some(wrc) = watcom.as_ref().map(|w| w.join("binl64/wrc")).filter(|p| p.exists()) else {
        eprintln!("skipping os2rc_matches_open_watcom_wrc: Open Watcom not installed (vendor/setup_watcom.sh)");
        return;
    };
    let watcom = watcom.unwrap();
    let sdk = std::fs::canonicalize("sdk/include").expect("sdk/include");
    let mut scripts: Vec<std::path::PathBuf> = Vec::new();
    for dir in std::fs::read_dir("samples").expect("samples").flatten().map(|e| e.path()).chain([std::path::PathBuf::from("tests/rc")]) {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            scripts.extend(entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rc")));
        }
    }
    scripts.sort();
    assert!(scripts.len() >= 20, "found only {} scripts", scripts.len());
    let out = tempfile::tempdir().expect("tempdir");
    for (n, script) in scripts.iter().enumerate() {
        let script = std::fs::canonicalize(script).expect("canonicalize");
        let dir = script.parent().expect("a directory");
        let file = script.file_name().expect("a name");
        let (a, b) = (out.path().join(format!("{n}.wrc.res")), out.path().join(format!("{n}.os2rc.res")));
        let r = Command::new(&wrc).current_dir(dir).env("WATCOM", &watcom)
            .args(["-q", "-r", "-zm", "-bt=os2"])
            .arg(format!("-i={}", watcom.join("h/os2").display())).arg(format!("-i={}", watcom.join("h").display()))
            .arg(file).arg(format!("-fo={}", a.display())).output().expect("run wrc");
        assert!(r.status.success(), "wrc {}:\n{}", script.display(), String::from_utf8_lossy(&r.stdout));
        let r = Command::new(env!("CARGO_BIN_EXE_os2rc")).current_dir(dir).arg("-I").arg(&sdk)
            .arg(file).arg("-o").arg(&b).output().expect("run os2rc");
        assert!(r.status.success(), "os2rc {}:\n{}", script.display(), String::from_utf8_lossy(&r.stderr));
        let (want, got) = (parse_classic_res(&a), parse_classic_res(&b));
        for key in want.keys().chain(got.keys()) {
            assert_eq!(got.get(key), want.get(key), "{}: resource type {} id {}", script.display(), key.0, key.1);
        }
    }
}

/// `--gdb unix:PATH` (code review 2026-12-08): the stub listens on a Unix
/// socket of mode 0600, which a package's mount namespace does not hold,
/// instead of a TCP port any process of the user can reach; a client there
/// is answered, and the socket's file goes once it is in.
#[test]
fn gdb_listens_on_a_unix_socket() {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    let sample = "samples/hello/hello.exe";
    if !can_run(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let sock = dir.path().join("gdb.sock");
    let mut child = Command::new(warpine())
        // `--gdb=` as it stands, where nothing makes Warpine run itself
        // again (code review 2026-12-23).
        .arg(format!("--gdb=unix:{}", sock.display())).arg(sample_path(sample))
        .env("WARPINE_SANDBOX", "off")
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut conn = loop {
        match std::os::unix::net::UnixStream::connect(&sock) {
            Ok(c) => break c,
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => { let _ = child.kill(); panic!("no stub at {}: {e}", sock.display()); }
        }
    };
    let mode = std::fs::metadata(&sock).map(|m| m.permissions().mode() & 0o777);
    conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    conn.write_all(b"$?#3f").unwrap();
    let mut reply = [0u8; 2];
    let answered = conn.read_exact(&mut reply).is_ok() && reply == *b"+$";
    let gone = !sock.exists();
    let _ = conn.write_all(b"+$k#6b");
    let ended = (0..100).any(|_| { std::thread::sleep(Duration::from_millis(50)); child.try_wait().ok().flatten().is_some() });
    if !ended { let _ = child.kill(); }
    assert!(matches!(mode, Ok(0o600) | Err(_)), "the socket's mode: {mode:?}");
    assert!(answered, "the client was not answered: {reply:?}");
    assert!(gone, "the socket's file is still there");
}

/// A `SIGTERM` ends a program waiting for its debugger's first command:
/// the process's end wakes the vCPU waiting there (it ignored the end
/// before, and only SIGKILL ended it). Within the kill grace (5 s) and a
/// margin.
#[test]
fn a_program_waiting_for_its_debugger_ends_on_sigterm() {
    let sample = "samples/hello/hello.exe";
    if !can_run(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let sock = dir.path().join("gdb.sock");
    let mut child = Command::new(warpine())
        .arg("--gdb").arg(format!("unix:{}", sock.display())).arg(sample_path(sample))
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !sock.exists() {
        if std::time::Instant::now() > deadline { let _ = child.kill(); panic!("no stub at {}", sock.display()); }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The socket is bound before the program loads: give it time to reach
    // its wait (and its signal handling), as a stub left running would.
    std::thread::sleep(Duration::from_secs(1));
    let asked = std::time::Instant::now();
    let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
    let ended = (0..200).any(|_| { std::thread::sleep(Duration::from_millis(50)); child.try_wait().ok().flatten().is_some() });
    let took = asked.elapsed();
    if !ended { let _ = child.kill(); let _ = child.wait(); }
    assert!(ended, "still running {took:?} after SIGTERM");
}

/// The built-in CMD.EXE's system and file tools (IBM's Command Reference):
/// VER-style settings (VERIFY, CHCP, DPATH, VOL, LABEL), ATTRIB, TREE and XCOPY /S
/// on drive C, XCOPY's return code through IF ERRORLEVEL, and DATE / TIME
/// moving the session clock only.
#[test]
fn cmd_system_and_file_tools() {
    if !kvm_available() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine").join("drive_c");
    std::fs::create_dir_all(drive_c.join("SRC/SUB")).unwrap();
    std::fs::write(drive_c.join("SRC/A.TXT"), "a").unwrap();
    std::fs::write(drive_c.join("SRC/SUB/B.TXT"), "b").unwrap();
    let line = "VERIFY ON & VERIFY & CHCP 850 & CHCP & DPATH C:\\DATA & DPATH & VOL & \
                LABEL C:Work Disk & VOL C: & LABEL C:MUCH_TOO_LONG & LABEL C:A*B & \
                ATTRIB +R C:\\SRC\\A.TXT & ATTRIB C:\\SRC\\*.* /S & TREE C:\\SRC & \
                XCOPY C:\\SRC C:\\DST /S & IF ERRORLEVEL 1 ECHO xcopy failed & \
                XCOPY C:\\SRC\\*.NONE C:\\DST3 & IF ERRORLEVEL 1 ECHO none found & TIME 12:34:56 & TIME";
    let out = Command::new("timeout").arg("30").arg(warpine()).arg("CMD.EXE").arg("/C").arg(line)
        .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    for want in ["VERIFY is on.", "Active code page: 850", "DPATH=C:\\DATA", " The Volume Serial Number is ",
                 " The volume label in drive C is Work Disk.", "The volume label is longer than 11 characters.",
                 "The volume label has characters a label cannot hold.",
                 "A    R  C:\\SRC\\A.TXT", "A       C:\\SRC\\SUB\\B.TXT", "Path: C:\\SRC\\SUB",
                 "2 file(s) copied.", "none found", "The current time is: 12:34:"] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    assert!(!text.contains("xcopy failed"), "{text}");
    assert_eq!(std::fs::read_to_string(drive_c.join("DST/SUB/B.TXT")).unwrap(), "b");
}

/// XCOPY's /T, /H, /R, /O and /P (round eight C2, as IBM's Command
/// Reference describes them): a system file copied only with /T, a hidden
/// one only with /H, a read-only target overwritten only with /O, and /P
/// asking before each file, its answers from the shell's piped input (N,
/// then Y), and return code 3 when the answers run out.
#[test]
fn cmd_xcopy_attributes_overlays_and_prompts() {
    let line = "ATTRIB +S C:\\SRC\\S.SYS & ATTRIB +H C:\\SRC\\H.TXT & ATTRIB +R C:\\SRC\\R.TXT & \
                XCOPY C:\\SRC C:\\D1 & XCOPY C:\\SRC C:\\D2 /T /H /R & \
                XCOPY C:\\SRC\\R.TXT C:\\D2 & IF ERRORLEVEL 2 ECHO not-overwritten & \
                XCOPY C:\\SRC\\R.TXT C:\\D2 /O & IF NOT ERRORLEVEL 1 ECHO overwritten & \
                XCOPY C:\\SRC C:\\D3 /P & XCOPY C:\\SRC C:\\D4 /P & IF ERRORLEVEL 3 ECHO ended-by-user";
    let Some((_code, out, dir)) = run_cmd_headless(&["/C", line], b"NYY", |c| {
        std::fs::create_dir_all(c.join("SRC")).unwrap();
        for (name, text) in [("A.TXT", "a"), ("H.TXT", "h"), ("R.TXT", "r"), ("S.SYS", "s")] {
            std::fs::write(c.join("SRC").join(name), text).unwrap();
        }
    }) else { return };
    let c = dir.path().join("warpine/drive_c");
    assert!(c.join("D1/A.TXT").exists() && !c.join("D1/S.SYS").exists() && !c.join("D1/H.TXT").exists(), "{out}");
    assert!(c.join("D2/S.SYS").exists() && c.join("D2/H.TXT").exists(), "/T and /H:\n{out}");
    assert_in_order(&out, &["not-overwritten", "overwritten", "C:\\SRC\\A.TXT (Y/N)?N", "C:\\SRC\\R.TXT (Y/N)?Y",
                            "C:\\SRC\\A.TXT (Y/N)?Y", "ended-by-user"]);
    assert!(!c.join("D3/A.TXT").exists() && c.join("D3/R.TXT").exists(), "/P: N then Y:\n{out}");
    assert!(c.join("D4/A.TXT").exists() && !c.join("D4/R.TXT").exists(), "the answers ran out:\n{out}");
}

/// REXXUTIL's screen, EA and INI functions (ADR-0084 addendum) in a REXX
/// script CMD.EXE runs: SysPutEA / SysGetEA on a file of drive C,
/// SysIni writing and reading the user profile (C:\OS2\OS2.INI) and a
/// profile of its own, its 'ALL:' and 'DELETE:' modes and 'ERROR:',
/// SysTextScreenSize and SysTextScreenRead of what SAY wrote, SysCurPos.
#[test]
fn rexxutil_screen_eas_and_ini_files_through_cmd() {
    if !kvm_available() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine").join("drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::write(drive_c.join("F.TXT"), "data").unwrap();
    std::fs::write(drive_c.join("T.CMD"), "/* REXXUTIL */\r\n\
        say 'size:' SysTextScreenSize()\r\n\
        say 'ea:' SysPutEA('C:\\F.TXT', 'NOTE', 'hello ea') SysGetEA('C:\\F.TXT', 'NOTE', 'v') v\r\n\
        call SysIni , 'MYAPP', 'NAME', 'Warp'\r\n\
        say 'query:' SysIni('USER', 'MYAPP', 'NAME')\r\n\
        call SysIni 'USER', 'MYAPP', 'ALL:', 'keys.'\r\n\
        say 'keys:' keys.0 keys.1\r\n\
        call SysIni 'C:\\MY.INI', 'A', 'K', 'V'\r\n\
        say 'file:' SysIni('C:\\MY.INI', 'A', 'K')\r\n\
        say 'deleted:' '['SysIni(, 'MYAPP', 'NAME', 'DELETE:')']' SysIni(, 'MYAPP', 'NAME')\r\n\
        call SysCls\r\n\
        say 'abcdefghijklmnop'\r\n\
        say 'read:' SysTextScreenRead(0, 0, 12)\r\n\
        call SysCurPos 5, 7\r\n\
        say 'moved:' SysCurPos()\r\n").unwrap();
    let out = Command::new("timeout").arg("30").arg(warpine()).arg("CMD.EXE").arg("/C").arg("C:\\T.CMD")
        .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    for want in ["size: 25 80", "ea: 0 0 hello ea", "query: Warp", "keys: 1 NAME", "file: V",
                 "deleted: [] ERROR:", "read: abcdefghijkl", "moved: 5 7"] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    assert!(drive_c.join("OS2/OS2.INI").is_file() && drive_c.join("MY.INI").is_file(), "the profiles were written");
}

/// A 16 × 16 monochrome OS/2 icon file (`IC`, a 12-byte info header, two
/// colours, the AND and XOR masks): 160 bytes, small enough for any host's
/// extended attributes.
fn small_icon_file() -> Vec<u8> {
    let mut f = Vec::new();
    f.extend(0x4349u16.to_le_bytes());        // 'IC'
    f.extend(26u32.to_le_bytes());
    f.extend([0u8; 4]);                       // the hot spot
    f.extend(32u32.to_le_bytes());            // the bits' offset
    f.extend(12u32.to_le_bytes());
    f.extend(16u16.to_le_bytes());
    f.extend(32u16.to_le_bytes());            // both masks
    f.extend(1u16.to_le_bytes());
    f.extend(1u16.to_le_bytes());
    f.extend([0, 0, 0, 0xFF, 0xFF, 0xFF]);
    f.extend([0u8; 4 * 32]);
    f
}

/// REXXUTIL's SysSetIcon, SysWaitNamedPipe, SysGetMessage and
/// SysSaveObject (round seven K7) in a REXX script CMD.EXE runs: an icon
/// file's icon made a file's own `.ICON` EA (EAT_ICON) and a file that is
/// no icon refused; a pipe nobody serves; a message of a file of
/// `os2msg`'s along DPATH with its insertion, the default OSO001.MSG
/// missing; a file object saved, an object that is not there not.
#[test]
fn rexxutil_icons_pipes_messages_and_saves_through_cmd() {
    if !kvm_available() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine").join("drive_c");
    std::fs::create_dir_all(drive_c.join("MSG")).unwrap();
    std::fs::write(drive_c.join("F.TXT"), "data").unwrap();
    std::fs::write(drive_c.join("PIC.ICO"), small_icon_file()).unwrap();
    std::fs::write(drive_c.join("NOTICON.ICO"), "plain text").unwrap();
    // A multi-size icon past ext4's limit for one extended attribute (about
    // 4 KB), kept in the drive's sidecar (round eight R2).
    std::fs::write(drive_c.join("G.TXT"), "data").unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/apps/textedit/textedit.ico"), drive_c.join("BIG.ICO")).unwrap();
    std::fs::write(drive_c.join("CONFIG.SYS"), "SET DPATH=C:\\MSG\r\n").unwrap();
    let source = dir.path().join("rx.txt");
    std::fs::write(&source, "RXT\nRXT0001I: Hello from %1.\n").unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_os2msg")).arg(&source).arg("-o").arg(drive_c.join("MSG").join("RX.MSG"))
        .output().expect("os2msg");
    assert!(built.status.success(), "os2msg: {}", String::from_utf8_lossy(&built.stderr));
    std::fs::write(drive_c.join("K.CMD"), "/* REXXUTIL, round seven K7 */\r\n\
        say 'icon:' SysSetIcon('C:\\F.TXT', 'C:\\PIC.ICO') SysSetIcon('C:\\F.TXT', 'C:\\NOTICON.ICO')\r\n\
        call SysGetEA 'C:\\F.TXT', '.ICON', 'v'\r\n\
        say 'ea:' c2x(left(v, 2)) (length(v) > 4)\r\n\
        say 'big:' SysSetIcon('C:\\G.TXT', 'C:\\BIG.ICO') (stream('C:\\BIG.ICO', 'c', 'query size') + 4)\r\n\
        call SysGetEA 'C:\\G.TXT', '.ICON', 'w'\r\n\
        say 'bigea:' length(w)\r\n\
        say 'pipe:' SysWaitNamedPipe('\\PIPE\\NOBODY', 100)\r\n\
        say 'message:' SysGetMessage(1, 'RX.MSG', 'REXX')\r\n\
        say 'default:' left(SysGetMessage(34), 7)\r\n\
        say 'save:' SysSaveObject('C:\\F.TXT', 0) SysSaveObject('<NO_SUCH_OBJECT>', 1)\r\n").unwrap();
    let out = Command::new("timeout").arg("30").arg(warpine()).arg("CMD.EXE").arg("/C").arg("C:\\K.CMD")
        .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    let big = std::fs::metadata(concat!(env!("CARGO_MANIFEST_DIR"), "/apps/textedit/textedit.ico")).unwrap().len() + 4;
    let big_set = format!("big: 1 {big}");
    let big_read = format!("bigea: {big}");
    for want in [big_set.as_str(), big_read.as_str()] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    for want in ["icon: 1 0", "ea: F9FF 1", "pipe: 2", "message: Hello from REXX.", "default: SYS0002", "save: 1 0"] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
}

/// rxSock (ADR-0153) in a REXX script CMD.EXE runs: registered through
/// RxFuncAdd and SockLoadFuncs, a listening socket on the loopback address
/// (SockBind with port 0, SockGetSockName), a client connecting to it,
/// SockAccept with the peer's address, SockSend / SockRecv, SockGetHostByName
/// of localhost, H_ERRNO for a name that does not resolve, ERRNO's
/// ECONNREFUSED once the listener is closed, and SockGetHostByName /
/// SockGetHostByAddr answered from %ETC%\HOSTS (CONFIG.SYS's SET ETC=).
#[test]
fn rxsock_talks_over_the_loopback_address_through_cmd() {
    if !kvm_available() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine").join("drive_c");
    std::fs::create_dir_all(drive_c.join("ETC")).unwrap();
    std::fs::write(drive_c.join("CONFIG.SYS"), "SET ETC=C:\\ETC\r\n").unwrap();
    std::fs::write(drive_c.join("ETC").join("HOSTS"), "192.0.2.7 testbox.warpine.example tbox\r\n").unwrap();
    std::fs::write(drive_c.join("S.CMD"), "/* rxSock */\r\n\
        call RxFuncAdd 'SockLoadFuncs', 'rxSock', 'SockLoadFuncs'\r\n\
        call SockLoadFuncs 'quiet'\r\n\
        srv = SockSocket('AF_INET', 'SOCK_STREAM', '0')\r\n\
        a.!family = 'AF_INET'; a.!port = 0; a.!addr = '127.0.0.1'\r\n\
        say 'bind:' SockBind(srv, 'a.!') 'listen:' SockListen(srv, 5)\r\n\
        call SockGetSockName srv, 'me.!'\r\n\
        say 'name:' me.!family me.!addr (me.!port > 0)\r\n\
        cli = SockSocket('AF_INET', 'SOCK_STREAM', 'IPPROTO_TCP')\r\n\
        say 'connect:' SockConnect(cli, 'me.!')\r\n\
        new = SockAccept(srv, 'peer.!')\r\n\
        say 'accepted:' (new > 0) peer.!addr\r\n\
        say 'send:' SockSend(cli, 'hello rexx')\r\n\
        say 'recv:' SockRecv(new, 'got', 100) got\r\n\
        say 'host:' SockGetHostByName('localhost', 'h.!') h.!addr h.!addrtype\r\n\
        say 'nohost:' SockGetHostByName('no-such-host.invalid', 'x.!') h_errno\r\n\
        call SockSoClose new; call SockSoClose cli; call SockSoClose srv\r\n\
        c2 = SockSocket('AF_INET', 'SOCK_STREAM', '0')\r\n\
        say 'refused:' SockConnect(c2, 'me.!') errno\r\n\
        say 'own:' SockGetHostByName('TBOX', 't.!') t.!addr t.!name\r\n\
        say 'ownaddr:' SockGetHostByAddr('192.0.2.7', 'r.!') r.!name\r\n").unwrap();
    let out = Command::new("timeout").arg("30").arg(warpine()).arg("CMD.EXE").arg("/C").arg("C:\\S.CMD")
        .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    for want in ["bind: 0 listen: 0", "name: AF_INET 127.0.0.1 1", "connect: 0", "accepted: 1 127.0.0.1",
                 "send: 10", "recv: 10 hello rexx", "host: 0 127.0.0.1 AF_INET", "nohost: 1 HOST_NOT_FOUND",
                 "refused: -1 ECONNREFUSED", "own: 0 192.0.2.7 testbox.warpine.example",
                 "ownaddr: 0 testbox.warpine.example"] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
}

/// The Text Editor's help library (ADR-0150): `apps/textedit/textedit.hlp`
/// is what the pinned wipfc compiles from `textedit.ipf`, byte for byte.
#[test]
fn textedit_hlp_matches_its_ipf_source() {
    let watcom = Path::new("vendor/watcom").canonicalize();
    let Ok(watcom) = watcom else { return };
    let wipfc = watcom.join("binl64/wipfc");
    if !wipfc.exists() { return; }
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new("apps/textedit/textedit.ipf").canonicalize().unwrap();
    let ok = Command::new(&wipfc).arg("-q").arg(&source).args(["-o", "textedit.hlp"])
        .current_dir(dir.path()).env("WATCOM", &watcom).env("WIPFC", watcom.join("wipfc"))
        .status().unwrap().success();
    assert!(ok, "wipfc compiled the library");
    let built = std::fs::read(dir.path().join("textedit.hlp")).unwrap();
    let committed = std::fs::read("apps/textedit/textedit.hlp").unwrap();
    assert!(built == committed, "apps/textedit/textedit.hlp is stale: run make -C apps/textedit help");
}

/// wps_object_test (ADR-0129): the SDK's WPObject (libwps, built with
/// somidl) under a class of the program's own, built by GCC and clang:
/// wpclsNew with a setup string, class and object initialization, titles,
/// styles, object IDs, save / restore, wpAllocMem, wpDelete; WPAbstract in
/// the user profile (handles, WinQueryObject, awakening), and an object
/// stored by one process ("save") and found by the next ("load").
/// A ZIP of stored entries (APPNOTE 6.3.10), for packages `wap build`
/// would refuse.
fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |crc, &b| (0..8).fold(crc ^ u32::from(b), |c, _| if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }))
    }
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let (offset, crc, len, name_len) = (out.len() as u32, crc32(data), data.len() as u32, name.len() as u16);
        let common = [&20u16.to_le_bytes()[..], &0u16.to_le_bytes(), &0u16.to_le_bytes(), &0u16.to_le_bytes(), &0x21u16.to_le_bytes(),
                      &crc.to_le_bytes(), &len.to_le_bytes(), &len.to_le_bytes(), &name_len.to_le_bytes(), &0u16.to_le_bytes()].concat();
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&common);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&common);
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let (at, size, count) = (out.len() as u32, central.len() as u32, entries.len() as u16);
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&[&count.to_le_bytes()[..], &count.to_le_bytes(), &size.to_le_bytes(), &at.to_le_bytes(), &0u16.to_le_bytes()].concat());
    out
}

/// The service manager (ADR-0186): a program started in a session with
/// services starts the manager, which starts the session services — DB
/// before WEB, which names it in `after`, and CONFIG.SYS's `RUN=` line —
/// restarts FLAKY (exit code 3, `on-failure`) once and gives it up at its
/// limit of 2, and leaves LATER (`demand`) until `--start LATER` asks over
/// the bus; `--status` answers over the bus.
#[test]
fn the_service_manager_starts_orders_and_restarts_services() {
    const SAMPLE: &str = "samples/svc_test/svc_test.exe";
    const HELLO: &str = "samples/hello/hello.exe";
    if !kvm_available() || !sample_exists(SAMPLE) || !sample_exists(HELLO) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (run, state) = (dir.path().join("run"), dir.path().join("state"));
    let drive_c = dir.path().join("warpine/drive_c");
    let services = drive_c.join("WARPINE/SERVICES");
    for d in [services.clone(), run.clone(), state.clone()] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::copy(sample_path(SAMPLE), drive_c.join("SVC.EXE")).unwrap();
    let svc = |name: &str, body: &str| std::fs::write(services.join(format!("{name}.SVC")),
        format!("[service]\nprogram = 'C:\\SVC.EXE'\n{body}")).unwrap();
    svc("DB", "arguments = \"DB 0\"\nstart = \"session\"\n");
    svc("WEB", "arguments = \"WEB 0\"\nstart = \"session\"\nafter = [\"DB\"]\n");
    svc("FLAKY", "arguments = \"FLAKY 3\"\nstart = \"session\"\nrestart = \"on-failure\"\nrestart-limit = \"2\"\n");
    svc("LATER", "arguments = \"LATER 0\"\n");
    std::fs::write(drive_c.join("CONFIG.SYS"), "RUN=C:\\SVC.EXE RUN 0\r\n").unwrap();
    let warpine_cmd = |args: &[&str]| {
        let mut cmd = Command::new("timeout");
        cmd.arg("30").arg(warpine()).args(args)
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
            // A service that tried to open a window would end with code 1.
            .env("SDL_VIDEODRIVER", "no-such-driver").env_remove("WARPINE_HEADLESS")
            .env_remove("WARPINE_SERVICES").env_remove("WARPINE_BUS_LAUNCHER").stdin(Stdio::null());
        cmd.output().expect("run warpine")
    };
    let hello = sample_path(HELLO);
    assert!(warpine_cmd(&[hello.as_str()]).status.success());
    let log_path = state.join("warpine/services.log");
    let log = || std::fs::read_to_string(&log_path).unwrap_or_default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !log().contains("FLAKY: ended (exit code 3); failed") {
        assert!(std::time::Instant::now() < deadline, "FLAKY was not given up:\n{}", log());
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let text = log();
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("no {what:?} in:\n{text}"));
    assert!(at("DB: started") < at("WEB: started"), "DB starts before WEB:\n{text}");
    assert!(text.contains("RUN-1: started"), "{text}");
    assert_eq!(text.matches("FLAKY: started").count(), 2, "started once, restarted once:\n{text}");
    assert!(!text.contains("LATER"), "a demand service waits:\n{text}");
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let services_dir = run.join(format!("warpine-pipes-{uid}-services"));
    let sd = services_dir.to_str().unwrap();
    let status = warpine_cmd(&["--services", sd, "--status", "FLAKY"]);
    assert_eq!(String::from_utf8_lossy(&status.stdout).trim(), "FLAKY: failed", "{}", String::from_utf8_lossy(&status.stderr));
    assert!(warpine_cmd(&["--services", sd, "--start", "LATER"]).status.success());
    assert!(log().contains("LATER: started"), "{}", log());
    assert!(!warpine_cmd(&["--services", sd, "--status", "NOSUCH"]).status.success());
}

/// A service manager that dies (ADR-0223): its services go on, and the
/// manager the session's next program starts takes them on — LONG, still
/// running, is not started twice; AGAIN, killed while there was no manager,
/// is started again (`on-failure`). A call that waits when the manager dies
/// gets an error at once, and the next one starts a manager. When the bus
/// dies, the manager goes back on it.
#[test]
fn a_killed_service_manager_s_services_are_taken_on() {
    const SAMPLE: &str = "samples/svc_test/svc_test.exe";
    const HELLO: &str = "samples/hello/hello.exe";
    if !kvm_available() || !sample_exists(SAMPLE) || !sample_exists(HELLO) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (run, state) = (dir.path().join("run"), dir.path().join("state"));
    let drive_c = dir.path().join("warpine/drive_c");
    let services = drive_c.join("WARPINE/SERVICES");
    for d in [&services, &run, &state] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::copy(sample_path(SAMPLE), drive_c.join("SVC.EXE")).unwrap();
    for (name, policy) in [("LONG", "no"), ("AGAIN", "on-failure")] {
        std::fs::write(services.join(format!("{name}.SVC")), format!("[service]\nprogram = 'C:\\SVC.EXE'\n\
            arguments = \"{name} 0 120000\"\nstart = \"session\"\nrestart = \"{policy}\"\n")).unwrap();
    }
    let warpine_cmd = |args: &[&str]| {
        let mut cmd = Command::new("timeout");
        cmd.arg("60").arg(warpine()).args(args)
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION")
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
            .env("SDL_VIDEODRIVER", "no-such-driver").env_remove("WARPINE_HEADLESS")
            .env_remove("WARPINE_SERVICES").env_remove("WARPINE_BUS_LAUNCHER")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd
    };
    let log = || std::fs::read_to_string(state.join("warpine/services.log")).unwrap_or_default();
    // The log once `done` says it has what is waited for.
    let logged = |what: &str, times: usize| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while log().matches(what).count() < times {
            assert!(std::time::Instant::now() < deadline, "{what:?} not logged {times} times:\n{}", log());
            std::thread::sleep(Duration::from_millis(50));
        }
        log()
    };
    // The process id in the log's last line that has `what`.
    let pid_in = |what: &str| -> i32 {
        log().lines().rfind(|l| l.contains(what)).and_then(|l| l.rsplit_once("(pid ")?.1.trim_end_matches(')').parse().ok())
            .unwrap_or_else(|| panic!("no pid of {what:?}:\n{}", log()))
    };
    // SAFETY (each use): a signal to a process of this test's own session.
    let signal = |pid: i32, sig: i32| assert_eq!(unsafe { libc::kill(pid, sig) }, 0, "signal {sig} to {pid}");
    let manager = || {
        let of = session_processes(&run, Some("--services")).into_iter()
            .filter(|p| std::fs::read_to_string(format!("/proc/{p}/cmdline")).is_ok_and(|c| !c.contains("--status"))).collect::<Vec<_>>();
        assert_eq!(of.len(), 1, "one manager: {of:?}\n{}", log());
        of[0]
    };
    let hello = sample_path(HELLO);
    assert!(warpine_cmd(&[hello.as_str()]).output().unwrap().status.success());
    logged("LONG: started", 1);
    logged("AGAIN: started", 1);
    let (long, again) = (pid_in("LONG: started"), pid_in("AGAIN: started"));

    // The manager dies, then one of its services.
    let first = manager();
    signal(first, libc::SIGKILL);
    assert!(process_ends_within(first, Duration::from_secs(5)));
    signal(again, libc::SIGKILL);
    assert!(process_ends_within(again, Duration::from_secs(5)));
    assert!(!process_ends_within(long, Duration::from_millis(300)), "LONG goes on without a manager");
    assert!(warpine_cmd(&[hello.as_str()]).output().unwrap().status.success());
    logged("LONG: taken on", 1);
    assert_eq!(pid_in("LONG: taken on"), long);
    logged("AGAIN: ended (how is not known); restarting", 1);
    logged("AGAIN: started", 2);
    // SAFETY: getuid has no preconditions.
    let services_dir = run.join(format!("warpine-pipes-{}-services", unsafe { libc::getuid() }));
    let status = ["--services", services_dir.to_str().unwrap(), "--status", "LONG"];
    let running = |when: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let out = warpine_cmd(&status).output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if said == "LONG: running" { return; }
            assert!(std::time::Instant::now() < deadline, "{when}: {said} {}\n{}", String::from_utf8_lossy(&out.stderr), log());
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    running("the second manager");

    // It dies in the middle of a call: stopped, so that the call waits.
    let second = manager();
    stop_process(second);
    let mut call = warpine_cmd(&status).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert!(call.try_wait().unwrap().is_none(), "the call waits");
    signal(second, libc::SIGKILL);
    let died = std::time::Instant::now();
    let out = call.wait_with_output().unwrap();
    assert!(died.elapsed() < Duration::from_secs(5), "an error at once: {:?}", died.elapsed());
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stderr).contains("NoReply"), "{}", String::from_utf8_lossy(&out.stderr));
    // The next call starts the third, which takes both on.
    running("the third manager");
    let text = logged("AGAIN: taken on", 1);
    assert_eq!((text.matches("LONG: taken on").count(), text.matches("LONG: started").count(), text.matches("AGAIN: started").count()), (2, 1, 2), "{text}");

    // The bus dies: the same manager goes back on a new one.
    let third = manager();
    kill_session_process(&run, "--bus-server");
    running("after the bus died");
    // One the launcher started meanwhile finds the lock held, and ends.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while session_processes(&run, Some("--services")) != [third] {
        assert!(std::time::Instant::now() < deadline, "the same manager: {}", log());
        std::thread::sleep(Duration::from_millis(50));
    }
    // LONG ends: seen by a manager that is not its parent.
    signal(long, libc::SIGKILL);
    // Linux tells how since 6.15.
    let text = logged("LONG: ended (", 1);
    assert!(text.contains("LONG: ended (killed); stopped") || text.contains("LONG: ended (how is not known); stopped"), "{text}");
    end_session(&run);
}

/// A program started from outside with a session service's own command line
/// is that service: the manager it starts does not start another (a login
/// session starts the Workplace Shell's desktop, which has a service file;
/// the second of two ends, and the login with it when that is the first).
#[test]
fn a_program_that_is_a_session_service_is_not_started_twice() {
    const SAMPLE: &str = "samples/svc_test/svc_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (run, state) = (dir.path().join("run"), dir.path().join("state"));
    let drive_c = dir.path().join("warpine/drive_c");
    let services = drive_c.join("WARPINE/SERVICES");
    for d in [&services, &run, &state] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let program = drive_c.join("SVC.EXE");
    std::fs::copy(sample_path(SAMPLE), &program).unwrap();
    // OTHER needs ONCE, which would start it again when it fails.
    for (name, more) in [("ONCE", "restart = \"always\""), ("OTHER", "after = [\"ONCE\"]")] {
        std::fs::write(services.join(format!("{name}.SVC")),
                       format!("[service]\nprogram = 'C:\\SVC.EXE'\narguments = \"{name} 0 3000\"\nstart = \"session\"\n{more}\n")).unwrap();
    }
    let out = Command::new("timeout").arg("60").arg(warpine()).arg(&program).args(["ONCE", "0", "3000"])
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
        .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION")
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .env("SDL_VIDEODRIVER", "no-such-driver").env_remove("WARPINE_HEADLESS")
        .env_remove("WARPINE_SERVICES").env_remove("WARPINE_BUS_LAUNCHER").stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // Past the second a restart would wait.
    std::thread::sleep(Duration::from_millis(2500));
    let log = std::fs::read_to_string(state.join("warpine/services.log")).unwrap_or_default();
    end_session(&run);
    assert!(log.contains("ONCE: taken on") && !log.contains("ONCE: started"), "{log}");
    assert!(log.lines().any(|l| l.contains("ONCE: ended") && l.ends_with("stopped")), "{log}");
    assert!(log.contains("OTHER: started"), "{log}");
}

/// A package's services (ADR-0186 decision 5, manifest format 3): a
/// `.WAP` in C:\WARPINE\APPS declaring a session service brings it; the
/// session's first program starts the manager, which runs it as the
/// package — in its data folder, under its grants: without a write grant
/// it cannot add to C:\SVCLOG.TXT, which a `.SVC` file's service, outside
/// packages, writes.
#[test]
fn a_package_s_service_runs_as_the_package() {
    const SAMPLE: &str = "samples/svc_test/svc_test.exe";
    const HELLO: &str = "samples/hello/hello.exe";
    if !kvm_available() || !sample_exists(SAMPLE) || !sample_exists(HELLO) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (run, state) = (dir.path().join("run"), dir.path().join("state"));
    let drive_c = dir.path().join("warpine/drive_c");
    let (services, apps, pkg) = (drive_c.join("WARPINE/SERVICES"), drive_c.join("WARPINE/APPS"), dir.path().join("pkg"));
    for d in [services.clone(), apps.clone(), pkg.clone(), run.clone(), state.clone()] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::copy(sample_path(SAMPLE), drive_c.join("SVC.EXE")).unwrap();
    std::fs::write(services.join("FILE.SVC"), "[service]\nprogram = 'C:\\SVC.EXE'\narguments = \"FILE 0\"\nstart = \"session\"\n").unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("SVC.EXE")).unwrap();
    std::fs::copy(sample_path(HELLO), pkg.join("HELLO.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nformat = \"3\"\nid = \"org.warpine.tests.svc\"\nname = \"Svc\"\nversion = \"1\"\n\
        program = \"HELLO.EXE\"\n[permissions]\nnetwork = \"none\"\n\
        [service-mark]\nprogram = \"SVC.EXE\"\narguments = \"PKG 0\"\nstart = \"session\"\n").unwrap();
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(apps.join("SVCPKG.WAP")).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(sample_path(HELLO))
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("WARPINE_HEADLESS", "1")
        .env_remove("WARPINE_SERVICES").env_remove("WARPINE_BUS_LAUNCHER").stdin(Stdio::null())
        .output().expect("run warpine");
    assert!(out.status.success());
    let log_path = state.join("warpine/services.log");
    let log = || std::fs::read_to_string(&log_path).unwrap_or_default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(log().contains("org.warpine.tests.svc:MARK: ended") && log().contains("FILE: ended")) {
        assert!(std::time::Instant::now() < deadline, "the services did not run:\n{}", log());
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(log().contains("org.warpine.tests.svc:MARK: started SVC.EXE (pid"), "its program, from its package:\n{}", log());
    let written = std::fs::read_to_string(drive_c.join("SVCLOG.TXT")).unwrap_or_default();
    assert!(written.contains("FILE"), "the service outside packages wrote: {written:?}\n{}", log());
    assert!(!written.contains("PKG"), "the package's service has no write grant there: {written:?}");
    assert!(drive_c.join("WARPINE/DATA/org.warpine.tests.svc").is_dir(), "it ran as the package, in its data folder");
}

// ── GUI regression tests ─────────────────────────────────────────────────────
//
// These drive a PM sample with a scripted session (`WARPINE_GUI_SCRIPT`, see
// `src/gui/gui_script.rs`) on SDL's dummy video driver, so no display is
// needed, and compare the dumped desktop against a stored reference.
//
// The reference is not an image but a *tile signature*: the average colour of
// every 16×16-pixel tile. It is a few kilobytes of text, survives 1-pixel
// anti-aliasing differences, and a mismatch names the tiles that changed, so
// a failure says where on the desktop to look.
//
// After an intentional rendering change, regenerate the references with
//   WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_
// and review the diff of `tests/golden/*.sig`.

const TILE: usize = 16;
/// Largest per-channel difference of a tile average that still counts as equal.
const TILE_TOLERANCE: i32 = 6;

/// Run `sample` under a GUI script that captures the desktop `count` times,
/// with extra environment variables `env` for warpine, and return the
/// captures in order as `(width, height, rgb bytes)`. `steps` are script
/// lines; `{dump0}`, `{dump1}`, … name the capture paths (`{dump}` is
/// `{dump0}`).
fn run_gui_sample_dumps_env(sample: &str, steps: &str, count: usize, env: &[(&str, &str)])
                            -> Vec<(usize, usize, Vec<u8>)> {
    let dir = tempfile::tempdir().expect("tempdir");
    let dumps: Vec<_> = (0..count).map(|i| dir.path().join(format!("desktop{i}.ppm"))).collect();
    let script = dir.path().join("session.script");
    let mut text = steps.replace("{dump}", "{dump0}");
    for (i, dump) in dumps.iter().enumerate() {
        text = text.replace(&format!("{{dump{i}}}"), dump.to_str().unwrap());
    }
    std::fs::write(&script, text).unwrap();
    run_gui_script_env(sample, &script, false, env);

    dumps.iter().map(|dump| {
        let ppm = std::fs::read(dump)
            .unwrap_or_else(|e| panic!("{sample} wrote no desktop dump {}: {e}", dump.display()));
        parse_ppm(&ppm)
    }).collect()
}

/// Run `sample` on SDL's dummy driver under the GUI script file `script` and
/// wait for it to exit (30 s at most). Returns its stdout when `capture` is
/// set, an empty string otherwise.
fn run_gui_script(sample: &str, script: &Path, capture: bool) -> String {
    run_gui_script_env(sample, script, capture, &[])
}

/// [`run_gui_script`] with extra environment variables for warpine.
fn run_gui_script_env(sample: &str, script: &Path, capture: bool, env: &[(&str, &str)]) -> String {
    run_gui_script_args(sample, &[], script, capture, env)
}

/// [`run_gui_script_env`] with command-line arguments for the program.
fn run_gui_script_args(sample: &str, args: &[&str], script: &Path, capture: bool, env: &[(&str, &str)]) -> String {
    // A fresh drive C: per run, never the user's own (`env` may name another).
    let data_home = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_dir();
    let mut child = Command::new(warpine())
        .arg(sample_path(sample))
        .args(args)
        .env_remove("WARPINE_COMPOSITOR")
        .env_remove("WARPINE_DESKTOP")
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        // Named-pipe and thread-session directories, never in the user's
        // own runtime directory.
        .env("XDG_RUNTIME_DIR", runtime.path())
        .envs(PINNED_ENV.iter().copied())
        .envs(env.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env("WARPINE_GUI_SCRIPT", script)
        .env_remove("WARPINE_HEADLESS")
        .env_remove("WARPINE_DESKTOP_W")
        .env_remove("WARPINE_DESKTOP_H")
        .env("RUST_LOG", "error")
        .stdout(if capture { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("Failed to spawn warpine for {sample}: {e}"));
    let reader = child.stdout.take().map(|out| read_while_it_runs(Some(out)));
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while child.try_wait().expect("try_wait failed").is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("{sample} did not finish its GUI script within 30s");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    reader.map(|r| r.join().unwrap()).unwrap_or_default()
}

/// Colour of desktop pixel `(x, y)` (origin top-left) as `0xRRGGBB`.
fn gui_pixel(desktop: &(usize, usize, Vec<u8>), x: usize, y: usize) -> u32 {
    let (w, h, rgb) = desktop;
    assert!(x < *w && y < *h, "pixel ({x}, {y}) is outside the {w}x{h} desktop");
    let i = (y * w + x) * 3;
    (rgb[i] as u32) << 16 | (rgb[i + 1] as u32) << 8 | rgb[i + 2] as u32
}

/// Decode a binary PPM (P6, maxval 255) into `(width, height, rgb bytes)`.
fn parse_ppm(data: &[u8]) -> (usize, usize, Vec<u8>) {
    // Header: "P6\n<w> <h>\n255\n" — three newline-terminated lines.
    let mut pos = 0;
    let mut line = || {
        let end = pos + data[pos..].iter().position(|&b| b == b'\n').expect("truncated PPM header");
        let text = std::str::from_utf8(&data[pos..end]).expect("PPM header is not ASCII");
        pos = end + 1;
        text
    };
    assert_eq!(line(), "P6", "not a binary PPM");
    let dims: Vec<usize> = line().split_whitespace().map(|n| n.parse().unwrap()).collect();
    assert_eq!(line(), "255");
    let (w, h) = (dims[0], dims[1]);
    assert_eq!(data.len() - pos, w * h * 3, "PPM pixel data has the wrong length");
    (w, h, data[pos..].to_vec())
}

/// Average colour of each `TILE`×`TILE` tile, row by row.
fn tile_signature(w: usize, h: usize, rgb: &[u8]) -> Vec<Vec<[u8; 3]>> {
    (0..h.div_ceil(TILE)).map(|ty| {
        (0..w.div_ceil(TILE)).map(|tx| {
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for y in ty * TILE..((ty + 1) * TILE).min(h) {
                for x in tx * TILE..((tx + 1) * TILE).min(w) {
                    for c in 0..3 { sum[c] += rgb[(y * w + x) * 3 + c] as u32; }
                    n += 1;
                }
            }
            [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
        }).collect()
    }).collect()
}

fn signature_to_text(w: usize, h: usize, sig: &[Vec<[u8; 3]>]) -> String {
    let mut out = format!("{w} {h} {TILE}\n");
    for row in sig {
        for t in row { out.push_str(&format!("{:02x}{:02x}{:02x}", t[0], t[1], t[2])); }
        out.push('\n');
    }
    out
}

fn signature_from_text(text: &str) -> (usize, usize, Vec<Vec<[u8; 3]>>) {
    let mut lines = text.lines();
    let head: Vec<usize> = lines.next().unwrap_or("").split_whitespace()
        .map(|n| n.parse().expect("bad golden header")).collect();
    assert_eq!(head.get(2), Some(&TILE), "golden file uses a different tile size");
    let rows = lines.map(|l| {
        l.as_bytes().chunks(6).map(|c| {
            let v = u32::from_str_radix(std::str::from_utf8(c).unwrap(), 16).expect("bad golden tile");
            [(v >> 16) as u8, (v >> 8) as u8, v as u8]
        }).collect()
    }).collect();
    (head[0], head[1], rows)
}

/// Tiles whose averages differ by more than the tolerance, as `(tile x, tile y)`.
fn differing_tiles(a: &[Vec<[u8; 3]>], b: &[Vec<[u8; 3]>]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (ty, (ra, rb)) in a.iter().zip(b).enumerate() {
        for (tx, (ta, tb)) in ra.iter().zip(rb).enumerate() {
            if (0..3).any(|c| (ta[c] as i32 - tb[c] as i32).abs() > TILE_TOLERANCE) {
                out.push((tx, ty));
            }
        }
    }
    out
}

/// Run `sample` under `steps` and compare its desktop with `tests/golden/<name>.sig`.
/// Skipped when KVM or the (git-ignored, Open Watcom-built) sample is missing.
fn check_gui_golden(name: &str, sample: &str, steps: &str) {
    check_gui_golden_env(name, sample, steps, &[]);
}

/// [`check_gui_golden`] with extra environment variables for warpine. The
/// golden files are written by runs without them.
fn check_gui_golden_env(name: &str, sample: &str, steps: &str, env: &[(&str, &str)]) {
    check_gui_golden_with(name, sample, steps, env, env.is_empty());
}

/// The golden-picture check; `writes`: a `WARPINE_UPDATE_GOLDEN` run writes
/// this run's picture as the golden.
fn check_gui_golden_with(name: &str, sample: &str, steps: &str, env: &[(&str, &str)], writes: bool) {
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping {name}: KVM or {sample} not available");
        return;
    }
    let (w, h, rgb) = run_gui_sample_dumps_env(sample, steps, 1, env).remove(0);
    assert_matches_golden(name, w, h, &rgb, writes);
}

/// A desktop dump against the golden `tests/golden/<name>.sig` (written
/// instead under `WARPINE_UPDATE_GOLDEN` when `writes`).
fn assert_matches_golden(name: &str, w: usize, h: usize, rgb: &[u8], writes: bool) {
    // WARPINE_GOLDEN_DUMP_DIR keeps the picture (a PPM) to look at before
    // a golden is trusted or regenerated.
    if let Some(dir) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") {
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        ppm.extend_from_slice(rgb);
        let _ = std::fs::write(Path::new(&dir).join(format!("{name}.ppm")), ppm);
    }
    let sig = tile_signature(w, h, rgb);
    let golden_path = Path::new("tests/golden").join(format!("{name}.sig"));

    if std::env::var_os("WARPINE_UPDATE_GOLDEN").is_some() && writes {
        std::fs::create_dir_all("tests/golden").unwrap();
        std::fs::write(&golden_path, signature_to_text(w, h, &sig)).unwrap();
        eprintln!("updated {}", golden_path.display());
        return;
    }
    let golden = std::fs::read_to_string(&golden_path).unwrap_or_else(|_| panic!(
        "missing {}; create it with WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_",
        golden_path.display()));
    let (gw, gh, gsig) = signature_from_text(&golden);
    assert_eq!((w, h), (gw, gh), "{name}: desktop size changed");
    let diff = differing_tiles(&sig, &gsig);
    assert!(diff.is_empty(),
        "{name}: {} of {} tiles differ from {} (first, as tile x,y of {TILE}px tiles: {:?}). \
         If the change is intended, regenerate with WARPINE_UPDATE_GOLDEN=1.",
        diff.len(), sig.len() * sig[0].len(), golden_path.display(),
        &diff[..diff.len().min(12)]);
}

// ── Host-pixel goldens (ADR-0159) ────────────────────────────────────────────
//
// The pel golden of a session at a scale reads the cells' centres back, so a
// picture enlarged from pels and one drawn at the scale can sample alike.
// The host golden measures the difference: per HOST_TILE × HOST_TILE tile of
// the host pixels (`WARPINE_HOST_DUMP`), how many neighbouring pixels inside
// one pel cell (`round(i·dp)` grid) differ. An enlarged pel fills its cell
// with one colour, so it counts none; drawing at the scale counts some.

const HOST_TILE: usize = 32;
/// Largest difference of a tile's count that still counts as equal.
const HOST_TOLERANCE: i32 = 8;

/// Per tile, the pairs of neighbouring host pixels in one pel cell that differ.
fn host_detail_signature(w: usize, h: usize, rgb: &[u8], dp: f64) -> Vec<Vec<u16>> {
    // The cell each host coordinate falls in: cell i spans round(i·dp) .. round((i+1)·dp).
    let cells = |n: usize| -> Vec<usize> {
        let mut out = Vec::with_capacity(n);
        let mut i = 0usize;
        for x in 0..n {
            while ((i + 1) as f64 * dp).round() as usize <= x { i += 1; }
            out.push(i);
        }
        out
    };
    let (cx, cy) = (cells(w), cells(h));
    let px = |x: usize, y: usize| &rgb[(y * w + x) * 3..(y * w + x) * 3 + 3];
    let mut sig = vec![vec![0u16; w.div_ceil(HOST_TILE)]; h.div_ceil(HOST_TILE)];
    for y in 0..h {
        for x in 0..w {
            let n = (x + 1 < w && cx[x + 1] == cx[x] && px(x, y) != px(x + 1, y)) as u16
                  + (y + 1 < h && cy[y + 1] == cy[y] && px(x, y) != px(x, y + 1)) as u16;
            let t = &mut sig[y / HOST_TILE][x / HOST_TILE];
            *t = t.saturating_add(n);
        }
    }
    sig
}

fn host_signature_to_text(w: usize, h: usize, sig: &[Vec<u16>]) -> String {
    let mut out = format!("{w} {h} {HOST_TILE} host\n");
    for row in sig {
        for t in row { out.push_str(&format!("{t:04x}")); }
        out.push('\n');
    }
    out
}

fn host_signature_from_text(text: &str) -> (usize, usize, Vec<Vec<u16>>) {
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
    assert_eq!(head.get(2..), Some(&[&*HOST_TILE.to_string(), "host"][..]), "not a host golden of {HOST_TILE}-pixel tiles");
    let rows = lines.map(|l| l.as_bytes().chunks(4)
        .map(|c| u16::from_str_radix(std::str::from_utf8(c).unwrap(), 16).expect("bad host golden tile"))
        .collect()).collect();
    (head[0].parse().unwrap(), head[1].parse().unwrap(), rows)
}

/// [`check_gui_golden_with`] for a session at the scale `dp` (in `env`):
/// the pel golden `<name>.sig`, and the host golden `<name>.host.sig` from
/// the CPU compositor's host pixels at the same dump. Both are written by
/// a `WARPINE_UPDATE_GOLDEN` run through the desktop server (`env` naming
/// no other desktop or compositor).
fn check_gui_golden_scaled(name: &str, sample: &str, steps: &str, env: &[(&str, &str)], dp: f64) {
    let writes = !env.iter().any(|(k, _)| matches!(*k, "WARPINE_DESKTOP" | "WARPINE_COMPOSITOR"));
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping {name}: KVM or {sample} not available");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let host_dump = dir.path().join("host.ppm");
    let mut env = env.to_vec();
    env.push(("WARPINE_HOST_DUMP", host_dump.to_str().unwrap()));
    check_gui_golden_with(name, sample, steps, &env, writes);

    let ppm = std::fs::read(&host_dump).unwrap_or_else(|e| panic!("{name}: no host-pixel dump: {e}"));
    let (w, h, rgb) = parse_ppm(&ppm);
    if std::env::var_os("WARPINE_UPDATE_GOLDEN").is_some() && !writes { return; }
    assert_host_golden(name, w, h, &rgb, dp);
}

/// Compare host pixels `rgb` (`w` × `h`, at scale `dp`) with
/// `tests/golden/<name>.host.sig` by detail per tile, or rewrite it under
/// `WARPINE_UPDATE_GOLDEN`.
fn assert_host_golden(name: &str, w: usize, h: usize, rgb: &[u8], dp: f64) {
    let sig = host_detail_signature(w, h, rgb, dp);
    let golden_path = Path::new("tests/golden").join(format!("{name}.host.sig"));
    if std::env::var_os("WARPINE_UPDATE_GOLDEN").is_some() {
        std::fs::write(&golden_path, host_signature_to_text(w, h, &sig)).unwrap();
        eprintln!("updated {}", golden_path.display());
        return;
    }
    let golden = std::fs::read_to_string(&golden_path).unwrap_or_else(|_| panic!(
        "missing {}; create it with WARPINE_UPDATE_GOLDEN=1", golden_path.display()));
    let (gw, gh, gsig) = host_signature_from_text(&golden);
    assert_eq!((w, h), (gw, gh), "{name}: host desktop size changed");
    let diff: Vec<(usize, usize, u16, u16)> = sig.iter().zip(&gsig).enumerate().flat_map(|(ty, (r, g))| {
        r.iter().zip(g).enumerate().filter(|(_, (a, b))| (**a as i32 - **b as i32).abs() > HOST_TOLERANCE)
            .map(move |(tx, (a, b))| (tx, ty, *a, *b))
    }).collect();
    assert!(diff.is_empty(),
        "{name}: {} host tiles differ in detail from {} (tile x, y of {HOST_TILE}px, now, golden: {:?}). \
         If the change is intended, regenerate with WARPINE_UPDATE_GOLDEN=1.",
        diff.len(), golden_path.display(), &diff[..diff.len().min(12)]);
}

/// The detail count: an enlarged picture has none, one drawn inside the
/// cells has some, and the cells follow the fractional grid.
#[test]
fn host_detail_counts_differences_inside_pel_cells() {
    // 4×2 host pixels at 2: two cells across, one down.
    let flat = [[9u8, 9, 9]; 8].concat();
    assert_eq!(host_detail_signature(4, 2, &flat, 2.0), vec![vec![0]]);
    let mut enlarged = flat.clone();
    for y in 0..2 { for x in 2..4 { enlarged[(y * 4 + x) * 3] = 200; } }
    assert_eq!(host_detail_signature(4, 2, &enlarged, 2.0), vec![vec![0]], "a cell edge is not detail");
    let mut sharp = flat.clone();
    sharp[0] = 200; // one host pixel inside the first cell
    assert_eq!(host_detail_signature(4, 2, &sharp, 2.0), vec![vec![2]]);
    // At 1.5 the cells are 0..2, 2..3, 3..5: pixels 2 and 3 are in different cells.
    let mut frac = [[9u8, 9, 9]; 5].concat();
    frac[3 * 3] = 200;
    assert_eq!(host_detail_signature(5, 1, &frac, 1.5), vec![vec![1]], "only the pair 3,4 is inside a cell");
}

/// A scripted VIO session that ends with `quit` closes the program's window
/// or screen: a guest program gets `XCPT_SIGNAL_KILLPROC` and runs its exit
/// list (ADR-0034), and its own handler chooses the exit code.
/// So any ordinary exit is a closed session; being killed by a signal or by
/// the `timeout` wrapper (124) is a failure. The callers check the dumps and
/// files the session produced, which catches a crash before `quit`.
fn assert_session_closed(status: std::process::ExitStatus, what: &str) {
    const TIMEOUT_EXIT: i32 = 124;
    match status.code() {
        Some(code) if code != TIMEOUT_EXIT => {}
        _ => panic!("{what} session did not end by its quit step: {status}"),
    }
}

/// Run the built-in CMD.EXE on a pseudo-terminal (`script` from util-linux;
/// with a pipe as stdout a VIO program runs on its streams)
/// with `WARPINE_VIO` set to `vio` (None: the default), type `ver` and
/// Enter, and return the dumped screen. `None` when KVM or `script` is
/// missing.
fn run_cmd_session(vio: Option<&str>) -> Option<(usize, usize, Vec<u8>)> {
    run_cmd_script(vio, &["screen"], |dumps| {
        format!("1500 text ver\n1700 key enter\n3000 dump {}\n3100 quit\n", dumps[0].display())
    }).map(|mut frames| frames.remove(0))
}

/// Run the built-in CMD.EXE under a pseudo-terminal with the GUI script
/// `script` makes from the paths of the `dumps` it writes; returns each dump
/// decoded, in order. `None` (test skipped) without KVM or util-linux
/// `script`.
fn run_cmd_script(vio: Option<&str>, dumps: &[&str], script: impl FnOnce(&[std::path::PathBuf]) -> String)
                   -> Option<Vec<(usize, usize, Vec<u8>)>> {
    run_vio_script("CMD.EXE", vio, dumps, script)
}

/// [`run_cmd_script`] for any VIO `sample`.
fn run_vio_script(sample: &str, vio: Option<&str>, dumps: &[&str], script: impl FnOnce(&[std::path::PathBuf]) -> String)
                  -> Option<Vec<(usize, usize, Vec<u8>)>> {
    run_vio_script_env(sample, vio, &[], dumps, script)
}

/// [`run_vio_script`] with extra environment variables for warpine.
fn run_vio_script_env(sample: &str, vio: Option<&str>, env: &[(&str, &str)], dumps: &[&str],
                      script: impl FnOnce(&[std::path::PathBuf]) -> String) -> Option<Vec<(usize, usize, Vec<u8>)>> {
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_script {
        eprintln!("skipping: KVM or util-linux script not available");
        return None;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_dir();
    let paths: Vec<_> = dumps.iter().map(|name| dir.path().join(format!("{name}.ppm"))).collect();
    let session = dir.path().join("session.script");
    std::fs::write(&session, script(&paths)).unwrap();
    let mut cmd = Command::new("script");
    cmd.args(["-qec", &format!("timeout 30 {} {}", warpine(), sample_path(sample))])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env("RUST_LOG", "error")
        .env("WARPINE_GUI_SCRIPT", &session)
        // Drive C: in the session's temporary directory, not the user's own.
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        // Named-pipe and thread-session directories, never in the user's
        // own runtime directory.
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env_remove("WARPINE_VIO")
        .envs(env.iter().copied())
        .stdout(Stdio::null());
    if let Some(vio) = vio {
        cmd.env("WARPINE_VIO", vio);
    }
    let status = cmd.status().expect("run script");
    assert_session_closed(status, sample);
    Some(paths.iter().map(|path| {
        let ppm = std::fs::read(path).unwrap_or_else(|_| panic!("no dump {} was written", path.display()));
        parse_ppm(&ppm)
    }).collect())
}

/// The text cells (640 × 400 pels) of the VIO window in a desktop dump: the
/// window at its first place, at one pel a pel.
fn vio_cells(shot: &(usize, usize, Vec<u8>)) -> (usize, usize, Vec<u8>) {
    const CELLS: (usize, usize) = (640, 400);
    let (w, _, rgb) = shot;
    let rows = (VIO_CELLS_Y..VIO_CELLS_Y + CELLS.1).flat_map(|y| {
        let at = 3 * (y * w + VIO_CELLS_X);
        rgb[at..at + 3 * CELLS.0].iter().copied()
    });
    (CELLS.0, CELLS.1, rows.collect())
}

/// What asks for full screen gets the window (ADR-0221): a program whose LX
/// module flags say it is not compatible with PM windowing, with the old
/// `WARPINE_VIO=fullscreen` in the environment.
#[test]
fn a_program_that_asks_for_full_screen_gets_the_window() {
    /// The module flags in the LX header, and the application type in them.
    const MODULE_FLAGS: usize = 0x10;
    const TYPE_MASK: u32 = 0x300;
    const NOT_WINDOW_COMPATIBLE: u32 = 0x100;
    let sample = "samples/vio_rows_test/vio_rows_test.exe";
    if !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut exe = std::fs::read(sample_path(sample)).unwrap();
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let flags = word(&exe, 0x3C) as usize + MODULE_FLAGS;
    let marked = word(&exe, flags) & !TYPE_MASK | NOT_WINDOW_COMPATIBLE;
    exe[flags..flags + 4].copy_from_slice(&marked.to_le_bytes());
    let path = dir.path().join("marked.exe");
    std::fs::write(&path, exe).unwrap();
    let Some(mut frames) = run_vio_script(path.to_str().unwrap(), Some("fullscreen"), &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let shot = frames.remove(0);
    assert!(title_in_row(&shot, VIO_TITLE_Y) > 300, "the window's title bar");
    let (w, _, rgb) = vio_cells(&shot);
    let at = 3 * (49 * 8 * w + 47);
    assert_eq!(rgb[at..at + 3], [0xAA, 0x00, 0x00], "its last row on red");
}

/// `START /FS` opens a window too, on the desktop its starter is on
/// (ADR-0221): the new session's, active and with nothing but its prompt,
/// over its starter's, as each program's first frame has the same place.
#[test]
fn start_with_full_screen_opens_a_window() {
    let Some((shots, _, _dir)) = run_cmd_windowed("\
        900 text ver\n1000 key enter\n1600 text start /fs \"Full\"\n2000 dump {dump0}\n2100 key enter\n\
        4800 dump {dump1}\n4900 quit\n", 2) else { return };
    let lines = |shot: &Screen| (0..25).filter(|&row| lit_in_cell_row(shot, row) > 0).count();
    assert!(lines(&shots[0]) > 2, "the starter's screen: {} lines", lines(&shots[0]));
    assert_eq!(lines(&shots[1]), 1, "the new session's prompt only");
    assert!(title_in_row(&shots[1], VIO_TITLE_Y) > 300, "in an active window");
}

/// Fewest light-grey pels that mean text is on the screen: the shell's
/// prompt and one `ver` line give about 900; a blank screen none.
const MIN_TEXT_PELS: usize = 500;

/// Pels of CGA light grey, the colour of the shell's text.
fn light_grey_pels(rgb: &[u8]) -> usize {
    const LIGHT_GREY: [u8; 3] = [0xAA, 0xAA, 0xAA];
    rgb.chunks(3).filter(|p| *p == LIGHT_GREY).count()
}

/// Run samples/mou_test under a pseudo-terminal (as
/// `run_cmd_session`), windowed or with `WARPINE_VIO`
/// = `vio`, clicking, right-clicking and dragging on the cells the sample
/// expects. `origin` is the desktop point of the top-left corner of the
/// cells. Returns the sample's result file (C:\MOU_TEST.OUT), or `None`
/// when the test cannot run here.
fn run_mou_session(vio: Option<&str>, origin: (i32, i32)) -> Option<String> {
    let sample = "samples/mou_test/mou_test.exe";
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !sample_exists(sample) || !has_script {
        eprintln!("skipping: KVM, {sample} or util-linux script not available");
        return None;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_dir();
    // The centre of cell (row, col): cells are 8 × 16 pels.
    let at = |row: i32, col: i32| (origin.0 + col * 8 + 4, origin.1 + row * 16 + 8);
    let ((x1, y1), (x2, y2), (x3, y3), (x4, y4)) = (at(5, 10), at(7, 20), at(9, 30), at(9, 40));
    let session = dir.path().join("session.script");
    std::fs::write(&session, format!(
        "2000 click {x1} {y1}\n2400 rclick {x2} {y2}\n2800 drag {x3} {y3} {x4} {y4}\n4500 quit\n")).unwrap();
    let mut cmd = Command::new("script");
    cmd.args(["-qec", &format!("timeout 30 {} {}", warpine(), sample_path(sample))])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env("RUST_LOG", "error")
        // C: is $XDG_DATA_HOME/warpine/drive_c: the sample's file lands here.
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        // Named-pipe and thread-session directories, never in the user's
        // own runtime directory.
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env("WARPINE_GUI_SCRIPT", &session)
        .env_remove("WARPINE_VIO")
        .stdout(Stdio::null());
    if let Some(vio) = vio {
        cmd.env("WARPINE_VIO", vio);
    }
    let status = cmd.status().expect("run script");
    assert_session_closed(status, "mou_test");
    let drive_c = dir.path().join("warpine/drive_c");
    let file = std::fs::read_dir(&drive_c).expect("no C: drive").flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case("MOU_TEST.OUT"))
        .expect("mou_test wrote no result file");
    Some(std::fs::read_to_string(file.path()).unwrap())
}

/// Every check of the sample passed and it saw all the scripted events.
fn assert_mou_results(out: &str) {
    let failures: Vec<&str> = out.lines().filter(|l| l.starts_with("FAIL")).collect();
    assert!(failures.is_empty(), "failures: {failures:?}\n{out}");
    assert!(out.contains("ok drag: release at (9, 40)"), "events missing:\n{out}");
    assert!(out.contains("done: 0 failed"), "incomplete:\n{out}");
}

/// MOUCALLS in a windowed VIO session: the pointer over the frame's cells
/// reaches MouReadEventQue in text cells. The frame is the first cascaded
/// one (32, 32 from the desktop's top-left: FRAME_CASCADE_ORIGIN); its
/// cells start inside the 2-pel border, below the 20-pel title bar.
#[test]
fn mouse_events_reach_a_windowed_vio_program() {
    let Some(out) = run_mou_session(None, (32 + 2, 32 + 20)) else { return };
    assert_mou_results(&out);
}

/// `warpine` in a drive C and session of its own under `dir`, a GUI script
/// dumping the desktop to `dir`/screen.ppm; no variable of the test's own
/// choosing a window or streams.
fn text_program_env(cmd: &mut Command, dir: &Path) {
    let session = dir.join("session.script");
    std::fs::write(&session, format!("2500 dump {}\n2600 quit\n", dir.join("screen.ppm").display())).unwrap();
    cmd.envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir).env("XDG_STATE_HOME", dir).env("XDG_RUNTIME_DIR", dir)
        .env("WARPINE_GUI_SCRIPT", &session)
        .env_remove("WARPINE_VIO").env_remove("WARPINE_HEADLESS").env_remove("WARPINE_STREAMS")
        .stdin(Stdio::null()).stderr(Stdio::null());
}

/// Whether the desktop [`text_program_env`]'s script dumped shows an active
/// window; `None` when it dumped none.
fn dumped_a_window(dir: &Path) -> Option<bool> {
    let shot = parse_ppm(&std::fs::read(dir.join("screen.ppm")).ok()?);
    Some(title_in_row(&shot, VIO_TITLE_Y) > 300)
}

/// The host's menu entry of the Command Prompt opens its window without a
/// terminal, with a log file for its standard output as some desktops give
/// (ADR-0221; before, it ended at once without one).
#[test]
fn a_menu_entry_opens_the_command_prompts_window() {
    if !kvm_available() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut install = Command::new(warpine());
    text_program_env(&mut install, dir.path());
    assert!(install.arg("--install-desktop-entries").stdout(Stdio::null()).status().expect("run warpine").success());
    let entry = std::fs::read_to_string(dir.path().join("applications/warpine-cmd.desktop")).expect("the entry");
    // Its quoting is the shell's for these arguments.
    let exec = entry.lines().find_map(|l| l.strip_prefix("Exec=")).expect("an Exec line");
    let log = std::fs::File::create(dir.path().join("xsession-errors")).unwrap();
    let mut run = Command::new("timeout");
    text_program_env(&mut run, dir.path());
    let status = run.args(["30", "sh", "-c", exec]).stdout(log).status().expect("run the entry");
    assert_session_closed(status, exec);
    assert_eq!(dumped_a_window(dir.path()), Some(true));
}

/// Where a text program runs (ADR-0221 decisions 4 and 5): a window with
/// `/dev/null` for its standard output; its streams with a pipe or a regular
/// file, and with WARPINE_HEADLESS whatever a launcher asked for; without a
/// display, an error that names the variable.
#[test]
fn a_text_program_opens_a_window_unless_it_has_streams() {
    if !kvm_available() { return; }
    let run = |stdout: Stdio, env: &[(&str, &str)]| {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cmd = Command::new("timeout");
        text_program_env(&mut cmd, dir.path());
        cmd.args(["30", warpine(), "CMD.EXE", "/K", "echo hello"]).envs(env.iter().copied()).stdout(stdout).stderr(Stdio::piped());
        let out = cmd.output().expect("run CMD.EXE");
        (dumped_a_window(dir.path()), out)
    };
    std::thread::scope(|s| {
        s.spawn(|| assert_eq!(run(Stdio::null(), &[]).0, Some(true), "/dev/null"));
        s.spawn(|| {
            let (window, out) = run(Stdio::piped(), &[]);
            assert_eq!(window, None, "a pipe");
            assert!(String::from_utf8_lossy(&out.stdout).contains("hello"));
        });
        s.spawn(|| {
            let file = tempfile::NamedTempFile::new().unwrap();
            assert_eq!(run(file.reopen().unwrap().into(), &[]).0, None, "a file");
            assert!(std::fs::read_to_string(file.path()).unwrap().contains("hello"));
        });
        s.spawn(|| assert_eq!(run(Stdio::null(), &[("WARPINE_HEADLESS", "1"), ("WARPINE_VIO", "window")]).0, None, "headless"));
        s.spawn(|| {
            // No compositor there.
            let (window, out) = run(Stdio::null(), &[("SDL_VIDEODRIVER", "wayland"), ("WAYLAND_DISPLAY", "none"),
                                                     ("WARPINE_DESKTOP", "local")]);
            assert_eq!((window, out.status.code()), (None, Some(1)), "no display");
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(said.contains("WARPINE_HEADLESS=1"), "{said}");
        });
    });
}

/// By default a window-compatible VIO program runs in a window on the PM
/// desktop: the dump is the whole desktop, with the active frame's purple
/// title bar and the shell's text in it.
#[test]
fn vio_program_runs_in_a_pm_window_by_default() {
    let Some((w, h, rgb)) = run_cmd_session(None) else { return };
    assert!((w, h) != (640, 400), "the PM desktop, not the text window");
    let lit = light_grey_pels(&rgb);
    assert!(lit > MIN_TEXT_PELS, "only {lit} light-grey pels: no text in the window");
    const PURPLE: [u8; 3] = [0x40, 0x00, 0x80];
    let title = rgb.chunks(3).filter(|p| *p == PURPLE).count();
    assert!(title > 1000, "only {title} purple pels: no active title bar");
}

/// A desktop dump: width, height and RGB pels.
type Screen = (usize, usize, Vec<u8>);
/// What [`run_cmd_windowed`] returns: the dumps, drive C:'s host directory
/// and the temporary directory holding it.
type WindowedSession = (Vec<Screen>, std::path::PathBuf, tempfile::TempDir);

/// Run the built-in CMD.EXE in a window on the PM desktop, on a
/// pseudo-terminal like [`run_cmd_session`], under the GUI script `steps`
/// (`{dumpN}` stands for the N-th of `dumps` screen dumps), with drive C: in
/// a fresh directory. Returns the dumps and C:'s host directory (removed
/// when the `TempDir` is dropped); `None` when KVM or `script` is missing.
fn run_cmd_windowed(steps: &str, dumps: usize) -> Option<WindowedSession> {
    run_cmd_windowed_with(steps, dumps, &[])
}

/// [`run_cmd_windowed`] with `files` (host paths) copied to drive C:'s root
/// first; `None` also when one of them is missing.
fn run_cmd_windowed_with(steps: &str, dumps: usize, files: &[&str]) -> Option<WindowedSession> {
    run_cmd_windowed_env(steps, dumps, files, &[])
}

/// [`run_cmd_windowed_with`] with `env` set too.
fn run_cmd_windowed_env(steps: &str, dumps: usize, files: &[&str], env: &[(&str, &str)]) -> Option<WindowedSession> {
    let sample = "CMD.EXE";
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_script || files.iter().any(|f| !sample_exists(f)) {
        eprintln!("skipping: KVM, {files:?} or util-linux script not available");
        return None;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_dir();
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    for f in files {
        let name = Path::new(f).file_name().unwrap();
        std::fs::copy(sample_path(f), drive_c.join(name)).unwrap();
    }
    let paths: Vec<_> = (0..dumps).map(|i| dir.path().join(format!("screen{i}.ppm"))).collect();
    let mut text = steps.to_string();
    for (i, p) in paths.iter().enumerate() {
        text = text.replace(&format!("{{dump{i}}}"), p.to_str().unwrap());
    }
    let session = dir.path().join("session.script");
    std::fs::write(&session, text).unwrap();
    let status = Command::new("script")
        .args(["-qec", &format!("timeout 40 {} {}", warpine(), sample_path(sample))])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env("RUST_LOG", "error")
        .env("WARPINE_GUI_SCRIPT", &session)
        // Drive C: is $XDG_DATA_HOME/warpine/drive_c.
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        // Named-pipe and thread-session directories, never in the user's
        // own runtime directory.
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env_remove("WARPINE_VIO")
        .env_remove("WARPINE_COMPOSITOR")
        .env_remove("WARPINE_DESKTOP")
        .env_remove("WARPINE_DESKTOP_W")
        .env_remove("WARPINE_DESKTOP_H")
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .status()
        .expect("run script");
    assert_session_closed(status, "CMD.EXE");
    let shots = paths.iter().map(|p| {
        parse_ppm(&std::fs::read(p).unwrap_or_else(|e| panic!("no screen dump {}: {e}", p.display())))
    }).collect();
    // `drive_c` was created above.
    Some((shots, drive_c, dir))
}

/// Whether drive C: (host directory `drive_c`) holds a directory named
/// `name`, in any case.
fn has_dir(drive_c: &Path, name: &str) -> bool {
    std::fs::read_dir(drive_c).map(|d| d.flatten().any(|e| {
        e.file_name().to_string_lossy().eq_ignore_ascii_case(name) && e.path().is_dir()
    })).unwrap_or(false)
}

/// Pels of the active title bar's colour in desktop row `y`.
fn title_in_row(shot: &(usize, usize, Vec<u8>), y: usize) -> usize {
    (0..shot.0).filter(|&x| gui_pixel(shot, x, y) == GUI_TITLE_ACTIVE).count()
}

/// Geometry of the VIO window on the default 1024 × 768 desktop: the frame
/// of an 80 × 25 screen (644 × 422 with its 2-pel border and 20-pel title
/// bar) at the first cascade position, 32 pels from the top-left corner.
const VIO_FRAME_X: usize = 32;
const VIO_FRAME_TOP: usize = 32;
const VIO_FRAME_CX: usize = 644;
const VIO_FRAME_CY: usize = 422;
/// The top-left of the text cells, and a cell's size.
const VIO_CELLS_X: usize = VIO_FRAME_X + 2;
const VIO_CELLS_Y: usize = VIO_FRAME_TOP + 20;
/// A row of the title bar, clear of its buttons' pictograms.
const VIO_TITLE_Y: usize = VIO_FRAME_TOP + 3;

/// The VIO window has minimize and maximize buttons and a sizing border:
/// dragging its bottom-right corner makes it smaller (scroll bars appear),
/// dragging it past the screen's size stops at the whole screen, the
/// maximize button fits it to the screen, Alt+F5 restores and Alt+F9
/// minimizes it to a title bar along the bottom of the desktop.
#[test]
fn vio_window_resizes_maximizes_restores_and_minimizes() {
    let corner = (VIO_FRAME_X + VIO_FRAME_CX - 2, VIO_FRAME_TOP + VIO_FRAME_CY - 2);
    // Shrunk by 275 × 150 pels: the maximize button of the smaller frame
    // (close, then maximize, 16 pels each with 2-pel gaps).
    let small_right = VIO_FRAME_X + VIO_FRAME_CX - 275;
    let max_button = small_right - 2 - 16 - 2 - 8;
    let steps = format!("\
        1500 text ver\n1600 key enter\n\
        2000 drag {cx} {cy} {sx} {sy}\n\
        2300 dump {{dump0}}\n\
        2400 drag {sx} {sy} 1000 760\n\
        2700 dump {{dump1}}\n\
        2800 drag {cx} {cy} {sx} {sy}\n\
        3100 click {max_button} {ty}\n\
        3400 dump {{dump2}}\n\
        3500 key alt+f5\n\
        3800 dump {{dump3}}\n\
        3900 key alt+f9\n\
        4200 dump {{dump4}}\n\
        4300 quit\n",
        cx = corner.0, cy = corner.1, sx = corner.0 - 275, sy = corner.1 - 150, ty = VIO_FRAME_TOP + 10);
    let Some((shots, _, _dir)) = run_cmd_windowed(&steps, 5) else { return };
    let full = title_in_row(&shots[1], VIO_TITLE_Y);
    let small = title_in_row(&shots[0], VIO_TITLE_Y);
    assert!(small + 200 < full, "shrunk: {small} title-bar pels, {full} at full size");
    // Scroll bars: the grey track and the light-grey buttons inside the frame.
    let track = |s: &(usize, usize, Vec<u8>)| (VIO_FRAME_X..small_right).flat_map(|x| {
        (VIO_CELLS_Y..VIO_FRAME_TOP + VIO_FRAME_CY - 150).map(move |y| (x, y))
    }).filter(|&(x, y)| gui_pixel(s, x, y) == 0xA0_A0A0).count();
    assert!(track(&shots[0]) > 300, "scroll bars in the smaller window: {}", track(&shots[0]));
    // Dragged past the screen: the whole screen, no larger.
    // Past the frame's shadow (ADR-0195: it reaches 20 pels right).
    assert_eq!(gui_pixel(&shots[1], VIO_FRAME_X + VIO_FRAME_CX + 24, VIO_TITLE_Y), GUI_DESKTOP_BG,
               "the desktop right of the full-size frame");
    assert_eq!(track(&shots[1]), 0, "no scroll bars at full size");
    // Maximized: the whole screen again; restored: the smaller window.
    let maxed = title_in_row(&shots[2], VIO_TITLE_Y);
    assert!(maxed + 50 > full, "maximized: {maxed} title-bar pels, full size {full}");
    assert_eq!(title_in_row(&shots[3], VIO_TITLE_Y), small, "restored to the smaller size");
    // Minimized: no title bar at the top any more, one along the bottom.
    assert_eq!(title_in_row(&shots[4], VIO_TITLE_Y), 0, "minimized");
    let bottom = (shots[4].1 - 40..shots[4].1).map(|y| title_in_row(&shots[4], y)).sum::<usize>();
    assert!(bottom > 500, "a minimized title bar at the bottom: {bottom} title-bar pels");
}

/// The system menu's Copy All copies the screen and Paste types it back:
/// after `cls` and `echo md Mq9`, one of the pasted lines is the command
/// `md Mq9`, which creates the directory (the prompt lines around it are
/// harmless unknown commands).
#[test]
fn vio_window_copy_all_and_paste_round_trip() {
    let steps = "\
        1500 text cls\n1600 key enter\n\
        1900 text echo md Mq9\n2000 key enter\n\
        2800 key alt+space\n2900 key y\n\
        3000 key esc\n\
        3100 dump {dump0}\n\
        3200 key alt+space\n3300 key p\n\
        5000 key enter\n\
        5600 quit\n";
    let Some((_, drive_c, _dir)) = run_cmd_windowed(steps, 1) else { return };
    assert!(has_dir(&drive_c, "Mq9"), "the pasted `md Mq9` ran: {:?}",
            std::fs::read_dir(&drive_c).map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>()));
}

/// Pels of row `row` of the VIO window's cells that are not black, from the
/// second cell on.
fn lit_in_cell_row(shot: &(usize, usize, Vec<u8>), row: usize) -> usize {
    (VIO_CELLS_Y + row * 16..VIO_CELLS_Y + row * 16 + 16).flat_map(|y| {
        (VIO_CELLS_X + 8..VIO_CELLS_X + 80 * 8).map(move |x| (x, y))
    }).filter(|&(x, y)| gui_pixel(shot, x, y) != 0).count()
}

/// The built-in CMD.EXE in a VIO window: `echo … > file`, `>>` and an
/// external program's `> file` write the file on drive C; `cls` clears the
/// screen, leaving the prompt at the top.
#[test]
fn vio_window_cmd_cls_and_redirection() {
    let steps = "\
        1500 text echo one > a.txt\n1600 key enter\n\
        1900 text echo two >> a.txt\n2000 key enter\n\
        2300 text hello.exe > c.txt\n2400 key enter\n\
        3300 dump {dump0}\n\
        3400 text cls\n3500 key enter\n\
        3900 dump {dump1}\n\
        4000 quit\n";
    let Some((shots, drive_c, _dir)) = run_cmd_windowed_with(steps, 2, &["samples/hello/hello.exe"]) else { return };
    let read = |name: &str| std::fs::read(drive_c.join(name)).unwrap_or_default();
    assert_eq!(read("a.txt"), b"one\r\ntwo\r\n", "echo > and >> wrote the file");
    assert!(read("c.txt").starts_with(b"Hello from Warpine OS/2 Environment!\r\n"),
            "the child's output went to the file: {:?}", String::from_utf8_lossy(&read("c.txt")));
    // Before cls: the three command lines on rows 0-2; after: blank rows
    // below the prompt.
    assert!(lit_in_cell_row(&shots[0], 2) > 200, "the command lines before cls");
    assert!(lit_in_cell_row(&shots[1], 0) + lit_in_cell_row(&shots[1], 1) > 50, "the prompt after cls");
    for row in 2..8 {
        assert_eq!(lit_in_cell_row(&shots[1], row), 0, "row {row} is blank after cls");
    }
}

/// A command window ends as soon as its session does, at its prompt and
/// with a program running in it, which is asked to end and runs its exit
/// list. Before, the built-in CMD.EXE was ended five seconds later
/// (`signals::KILL_GRACE`), it and the desktop waiting for nothing.
#[test]
fn vio_window_cmd_ends_with_its_session() {
    const LIMIT: Duration = Duration::from_millis(4500);
    let ended_after = |dir: &tempfile::TempDir| {
        let asked = std::fs::metadata(dir.path().join("screen0.ppm")).and_then(|m| m.modified()).expect("the dump before the quit");
        asked.elapsed().expect("the dump is older than now")
    };
    let Some((_, _, dir)) = run_cmd_windowed("1500 dump {dump0}\n1510 quit\n", 1) else { return };
    let took = ended_after(&dir);
    assert!(took < LIMIT, "at its prompt: {took:?}");
    let steps = "1500 text kill_test child win\n1600 key enter\n3500 dump {dump0}\n3510 quit\n";
    let Some((_, drive_c, dir)) = run_cmd_windowed_with(steps, 1, &[KILL_TEST]) else { return };
    let took = ended_after(&dir);
    assert!(took < LIMIT, "with a program: {took:?}");
    assert_eq!(std::fs::read_to_string(drive_c.join("KT_WIN.OUT")).ok().as_deref(), Some("tc=3;"), "the program ran its exit list");
}

/// Mark a rectangle with the mouse (shown inverted, title "Marking: "),
/// Copy it, and Paste it: the marked `md Zk4` runs.
#[test]
fn vio_window_mark_copy_and_paste() {
    // Row 1 holds `md Zk4`, echoed below the command on row 0; mark its
    // first 11 cells, copy them and paste them at the prompt on row 2.
    let row_y = VIO_CELLS_Y + 16 + 8;
    let steps = format!("\
        1500 text echo md Zk4\n1600 key enter\n\
        2300 key alt+space\n2400 key a\n\
        2600 drag {x0} {row_y} {x1} {row_y}\n\
        2900 dump {{dump0}}\n\
        3000 key alt+space\n3100 key o\n\
        3300 dump {{dump1}}\n\
        3400 key esc\n\
        3500 key alt+space\n3600 key p\n\
        3900 key enter\n\
        4500 quit\n",
        x0 = VIO_CELLS_X + 4, x1 = VIO_CELLS_X + 10 * 8 + 4);
    let Some((shots, drive_c, _dir)) = run_cmd_windowed(&steps, 2) else { return };
    let white = |s: &(usize, usize, Vec<u8>)| (VIO_CELLS_X..VIO_CELLS_X + 88)
        .filter(|&x| gui_pixel(s, x, row_y) == 0xFF_FFFF).count();
    assert!(white(&shots[0]) > 50, "the marked cells are inverted: {}", white(&shots[0]));
    assert!(white(&shots[1]) < 10, "Copy left Mark mode: {}", white(&shots[1]));
    assert!(has_dir(&drive_c, "Zk4"), "the pasted `md Zk4` ran");
}

/// Mark from the keyboard (Ctrl+Home, Down, Shift+End), copy with Enter and
/// paste: the marked `md Kb7` runs. Font Size 8 × 8 (the list's first
/// item) halves the frame's height; Alt+F11 hides the window and the
/// window list (Ctrl+Esc, Enter on its only entry) brings it back.
#[test]
fn vio_window_keyboard_mark_font_size_hide_and_window_list() {
    let steps = "\
        1500 text echo md Kb7\n1600 key enter\n\
        2300 key alt+space\n2400 key a\n\
        2500 key ctrl+home\n2600 key down\n2700 key shift+end\n2800 key enter\n\
        2900 key alt+space\n3000 key p\n\
        3300 key enter\n\
        3800 key alt+space\n3900 key f\n4000 key enter\n\
        4300 dump {dump0}\n\
        4400 key alt+f11\n\
        4700 dump {dump1}\n\
        4800 key ctrl+esc\n4900 key enter\n\
        5200 dump {dump2}\n\
        5300 quit\n";
    // On a desktop of its own: on the session's, Ctrl+Esc opens the
    // session's Window List, not the window's own (round eight C1).
    let Some((shots, drive_c, _dir)) = run_cmd_windowed_env(steps, 3, &[], &[("WARPINE_DESKTOP", "local")]) else { return };
    assert!(has_dir(&drive_c, "Kb7"), "the keyboard-marked, pasted `md Kb7` ran");
    // 8 × 8 cells: the 25 rows take 200 pels, so below them is the desktop.
    let below = VIO_CELLS_Y + 25 * 8 + 40;
    assert_eq!(gui_pixel(&shots[0], VIO_CELLS_X + 100, below), GUI_DESKTOP_BG, "the desktop below the smaller frame");
    let full = title_in_row(&shots[0], VIO_TITLE_Y);
    assert!(full > 400, "the title bar keeps the 80 columns' width: {full}");
    // Hidden: no title bar; back from the window list: the same frame.
    assert_eq!(title_in_row(&shots[1], VIO_TITLE_Y), 0, "hidden");
    assert_eq!(title_in_row(&shots[2], VIO_TITLE_Y), full, "shown and active again");
}

/// On the session's desktop (round nine C4): Alt+F11 hides the window and
/// the session's Window List (Ctrl+Esc, Enter on its only entry) brings it
/// back, as the window's own list does on a desktop of its own.
#[test]
fn vio_window_hidden_comes_back_from_the_sessions_window_list() {
    let steps = "\
        1500 dump {dump0}\n\
        1600 key alt+f11\n\
        1900 dump {dump1}\n\
        2000 key ctrl+esc\n\
        2400 dump {dump2}\n\
        2500 key enter\n\
        2900 dump {dump3}\n\
        3000 quit\n";
    let Some((shots, _drive_c, _dir)) = run_cmd_windowed_env(steps, 4, &[], &[]) else { return };
    let full = title_in_row(&shots[0], VIO_TITLE_Y);
    assert!(full > 400, "the window's title bar: {full}");
    assert_eq!(title_in_row(&shots[1], VIO_TITLE_Y), 0, "hidden");
    assert_eq!(title_in_row(&shots[3], VIO_TITLE_Y), full, "shown and active again");
}

/// The tile comparison itself: identical signatures match, a visible change
/// is reported at the right tile, and sub-tolerance noise is ignored.
#[test]
fn gui_tile_signature_detects_local_changes() {
    let (w, h) = (64usize, 48usize);
    let base = vec![200u8; w * h * 3];
    let sig = tile_signature(w, h, &base);
    assert_eq!((sig.len(), sig[0].len()), (3, 4));
    let text = signature_to_text(w, h, &sig);
    let (rw, rh, parsed) = signature_from_text(&text);
    assert_eq!((rw, rh), (w, h));
    assert!(differing_tiles(&sig, &parsed).is_empty());

    // Blacken an 8×8 block inside tile (2, 1): a quarter of the tile.
    let mut changed = base.clone();
    for y in 20..28 { for x in 36..44 { for c in 0..3 { changed[(y * w + x) * 3 + c] = 0; } } }
    assert_eq!(differing_tiles(&tile_signature(w, h, &changed), &sig), vec![(2, 1)]);

    // One slightly different pixel is below the tolerance.
    let mut noisy = base;
    noisy[0] = 190;
    assert!(differing_tiles(&tile_signature(w, h, &noisy), &sig).is_empty());
}

/// Fonts: every Plex family, style and size plus CJK text in four codepages.
#[test]
fn gui_pm_font_test_matches_golden() {
    check_gui_golden("pm_font_test", "samples/pm_font_test/pm_font_test.exe",
        "2500 dump {dump}\n2600 quit\n");
}

/// Built-in controls stay visible after the client paints its background.
#[test]
fn gui_pm_controls_test_matches_golden() {
    check_gui_golden("pm_controls_test", "samples/pm_controls_test/pm_controls_test.exe",
        "2500 dump {dump}\n2600 quit\n");
}

/// Menu bar from FCF_MENU, pull-down open under the File item.
#[test]
fn gui_menu_pulldown_matches_golden() {
    check_gui_golden("pm_menu_pulldown", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n3000 dump {dump}\n3100 quit\n");
}

/// pm_menu_dlg_test replaces its FCF_MENU menu bar the way the PM
/// reference describes — WinDestroyWindow of the FID_MENU window,
/// WinLoadMenu, WM_UPDATEFRAME(FCF_MENU) sent to the frame — and every one
/// of its checks passes (its "Results: n/n passed" line).
#[test]
fn gui_menu_dlg_test_replaces_the_menu_bar() {
    let sample = "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe";
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping gui_menu_dlg_test_replaces_the_menu_bar: KVM or {sample} not available");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    std::fs::write(&script, "2000 quit\n").unwrap();
    let out = run_gui_script(sample, &script, true);
    assert!(!out.contains("FAILED"), "{out}");
    assert!(out.contains("Results: 9/9 passed"), "{out}");
}

/// File → About…: pull-down gone, modal dialog shown and active.
#[test]
fn gui_menu_about_dialog_matches_golden() {
    check_gui_golden("pm_menu_about_dialog", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n2500 click 62 80\n4000 dump {dump}\n4100 quit\n");
}

/// pm_menukey_test: the menu bar from the keyboard. F10 starts menu mode
/// (`SC_APPMENU`), the arrows move along the bar and its pull-downs (skipping
/// separators and disabled items), Enter and a mnemonic choose (WM_COMMAND
/// with CMDSRC_MENU), Esc leaves, F1 posts WM_HELP; keys typed in menu mode
/// never reach the client.
const MENUKEY_STEPS: &str = "\
    1000 key f10\n\
    1200 key right\n\
    1400 key down\n\
    1600 key down\n\
    1800 key enter\n\
    2000 key f1\n\
    2200 key f10\n\
    2300 text f\n\
    2400 key down\n\
    2500 key enter\n\
    2700 key f10\n\
    2800 key esc\n\
    2900 text x\n\
    3000 key f10\n\
    3050 key right\n\
    3100 key right\n\
    3200 key down\n\
    3400 key esc\n\
    3500 key esc\n\
    3600 key f10\n\
    3650 key right\n\
    3700 key right\n\
    3800 key down\n\
    3900 key down\n\
    4000 key right\n\
    4100 key down\n\
    4200 key enter\n\
    4500 click 110 62\n\
    4800 click 110 114\n\
    5100 click 260 108\n";

#[test]
fn gui_pm_menukey_test_drives_the_menu_bar_with_keys() {
    // Then the pointer over View's owner-drawn item and off it again; then
    // File / New, an MIA_NODISMISS item: chosen with Enter, menu mode goes
    // on until the two Escs.
    let steps = format!("{MENUKEY_STEPS}5300 click 110 62\n5400 move 110 85\n5500 move 110 114\n5600 click 110 62\n\
                         5800 key f10\n5900 key enter\n6000 key enter\n6200 key esc\n6300 key esc\n\
                         6600 key alt+f4\n9000 quit\n");
    assert_scripted_checks_pass("samples/pm_menukey_test/pm_menukey_test.exe", "pm_menukey_test", 72, &steps);
}

/// audio_capture_test: sound in a headless run (round eight C10). With
/// WARPINE_AUDIO_CAPTURE naming a directory, each voice is played in real
/// time into a WAV file there: the program's 1 s stereo file of constant
/// samples, its left level halved 0.4 s in while it plays, comes out with
/// the left channel at 8000 before and 4000 after (within the backend's
/// tick and the program's timing) and the right at 8000 throughout; its
/// DosBeep of 100 ms is 100 ms of samples.
#[test]
fn audio_is_captured_headless_and_a_level_change_is_heard_at_once() {
    let sample = "samples/audio_capture_test/audio_capture_test.exe";
    if !can_run(sample) { return; }
    let dir = std::env::temp_dir().join(format!("warpine-audio-capture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_AUDIO_CAPTURE", &dir_s)]);
    assert!(!out.contains("FAIL") && out.contains("audio_capture_test: done 9/9"), "{out}");
    assert_eq!(code, 0, "{out}");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).expect("the capture directory")
        .flatten().map(|e| e.path()).collect();
    files.sort_by_key(|p| p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit('-').next()).and_then(|n| n.parse::<u32>().ok()));
    assert_eq!(files.len(), 2, "the file and the beep: {files:?}");
    let wav = |p: &std::path::Path| {
        let b = std::fs::read(p).unwrap();
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        assert_eq!(&b[..4], b"RIFF");
        assert_eq!(u32_at(40) as usize, b.len() - 44, "the header's length is the data's");
        (u16_at(22), u32_at(24), b[44..].to_vec())
    };
    let (channels, rate, data) = wav(&files[0]);
    assert_eq!((channels, rate, data.len()), (2, 8000, 32000), "all of the file, in its format");
    let frames: Vec<(i16, i16)> = data.as_chunks::<4>().0.iter()
        .map(|f| (i16::from_le_bytes([f[0], f[1]]), i16::from_le_bytes([f[2], f[3]]))).collect();
    assert!(frames.iter().all(|f| f.1 == 8000), "the right channel stays");
    let first_half = frames.iter().position(|f| f.0 == 4000).expect("the left channel halves");
    assert!(frames[..first_half].iter().all(|f| f.0 == 8000) && frames[first_half..].iter().all(|f| f.0 == 4000), "once");
    // Set 0.4 s in: heard within the program's sleep and the backend's tick.
    let at_ms = first_half * 1000 / 8000;
    assert!((380..=700).contains(&at_ms), "the change heard {at_ms} ms in");
    let (channels, rate, beep) = wav(&files[1]);
    assert_eq!((channels, rate), (1, 44100));
    assert_eq!(beep.len(), 44100 / 10 * 2, "100 ms of the beep");
    let _ = std::fs::remove_dir_all(&dir);
}

/// audio_record_test: MCI_RECORD and MCI_SAVE (round nine C3). With
/// WARPINE_AUDIO_SOURCE naming a WAV file (8 kHz, 16-bit mono, every
/// sample 1234), a waveaudio device records from it in real time in its
/// own format (44.1 kHz stereo): 200 ms with MCI_WAIT, 100 ms over its
/// start, saved as a WAV of the source's samples and opened again; then
/// through the string commands until `stop`. Without a source, recording
/// is refused.
#[test]
fn a_device_records_from_the_source_and_saves_a_wav() {
    let sample = "samples/audio_record_test/audio_record_test.exe";
    if !can_run(sample) { return; }
    let source = std::env::temp_dir().join(format!("warpine-audio-source-{}.wav", std::process::id()));
    let data: Vec<u8> = std::iter::repeat_n(1234i16.to_le_bytes(), 8000).flatten().collect();
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    for v in [16u32.to_le_bytes(), [1, 0, 1, 0], 8000u32.to_le_bytes(), 16000u32.to_le_bytes(), [2, 0, 16, 0]] {
        wav.extend_from_slice(&v);
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    std::fs::write(&source, &wav).expect("the source file");
    let source_s = source.to_string_lossy().into_owned();
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_AUDIO_SOURCE", &source_s)]);
    let _ = std::fs::remove_file(&source);
    assert!(!out.contains("FAIL") && out.contains("audio_record_test: done 18/18"), "{out}");
    assert_eq!(code, 0, "{out}");
    let (out, code) = run_sample_args(sample, &["none"], 30, &[]);
    assert!(!out.contains("FAIL") && out.contains("audio_record_test: done 3/3"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// vio_ps_test: advanced VIO (round eight C9). A PM program's VIO
/// presentation spaces: VioCreatePS's checks, the VIO calls writing and
/// reading the space their handle names (not the other space), VioWrtTTY
/// moving its cursor, VioAssociate with a window's device context (twice,
/// a second space, a DC of no window refused), the cells drawn into the
/// client in their colours from the origin VioSetOrg names, VioShowPS,
/// VioGetDeviceCellSize, and VioDestroyPS refused while associated.
#[test]
fn avio_presentation_spaces_draw_into_their_window() {
    let sample = "samples/vio_ps_test/vio_ps_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_DESKTOP", "local"), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")]);
    assert!(!out.contains("FAIL") && out.contains("vio_ps_test: done 30/30"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// pm_box_test: GpiBox's rounded corners (quarter ellipses of lHRound ×
/// lVRound; none when either is 0; a negative one refused), drawn into a
/// memory presentation space and read back by GpiQueryPel.
#[test]
fn gpi_box_rounded_corners() {
    let sample = "samples/pm_box_test/pm_box_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_DESKTOP", "local"), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")]);
    assert!(!out.contains("FAIL") && out.contains("pm_box_test: done 9/9"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// pm_drawing_test: the GPI's drawing model on a memory bitmap: colours and
/// mixes of each kind of primitive (ADR-0250).
#[test]
fn gui_pm_drawing_test_draws_by_the_reference() {
    let sample = "samples/pm_drawing_test/pm_drawing_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_DESKTOP", "local"), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")]);
    assert!(!out.contains("FAIL") && out.contains("pm_drawing_test: done 202/202"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// pm_psdefault_test: a presentation space's defaults (GpiSetDef*): a
/// current value at the default follows a new one, a set one stays, and
/// GpiResetPS restores the defaults, which it keeps.
#[test]
fn pm_presentation_space_defaults() {
    let sample = "samples/pm_psdefault_test/pm_psdefault_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_DESKTOP", "local"), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")]);
    assert!(!out.contains("FAIL") && out.contains("pm_psdefault_test: done 21/21"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// pm_print_test: Warpine's PDF printer (ADR-0202): a queued printer DC,
/// a document of two pages through DevEscape, and the PDF file the job
/// becomes. Its text is read back from the file, and its lines are lines
/// (ADR-0239).
#[test]
fn pm_printing_makes_a_pdf_in_the_spool_folder() {
    let sample = "samples/pm_print_test/pm_print_test.exe";
    if !can_run(sample) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_DESKTOP", "local"), ("WARPINE_PAPER", "a4"), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy"),
                                                   ("XDG_DATA_HOME", home.path().to_str().unwrap())]);
    assert!(!out.contains("FAIL") && out.contains("pm_print_test: done 21/21"), "{out}");
    assert_eq!(code, 0, "{out}");
    let spool = home.path().join("warpine/drive_c/SPOOL");
    let file = std::fs::read_dir(&spool).expect("the spool folder").next().expect("a file").unwrap().path();
    let (title, pages) = pdf_reader::read(&std::fs::read(&file).unwrap());
    assert_eq!((title.as_str(), pages.len()), ("(Report)", 2));
    let [first, second] = &pages[..] else { unreachable!() };
    assert_eq!((first.text().as_str(), second.text().as_str()), ("Page one.", "The second page"));
    let place = (first.shown[0].x, first.shown[0].y);
    assert_eq!((place, first.size), ((100.0, 1000.0), (595.5, 842.25)), "where GpiCharStringAt put it");
    for part in ["0 0 1 rg\n", "1 0 0 RG\n", "100 990.5 m\n601 990.5 l\nS\n", "q 100 0 0 100 550 850 cm /Im0 Do Q\n"] {
        assert!(first.content.contains(part), "{part:?} in\n{}", first.content);
    }
    let (w, h, rgb) = &first.pictures[0];
    assert_eq!((*w, *h, second.pictures.len()), (100, 100, 0));
    let pel = |x: usize, y: usize| &rgb[3 * (y * 100 + x)..][..3];
    assert_eq!((pel(0, 99), pel(99, 0)), (&[255, 0, 255][..], &[0, 255, 255][..]), "red XOR blue, red XOR white");
}

/// pm_printer_test (ADR-0238): in the first job properties dialog the next
/// paper (A5) on its side, taken with Enter; the second one is cancelled.
const PRINTER_STEPS: &str = "\
    1800 key down\n\
    2000 key tab\n\
    2200 key right\n\
    2500 key enter\n\
    3200 key down\n\
    3400 key esc\n\
    20000 quit\n";

/// pm_printer_test: the PDF printer's job properties and their dialog, its
/// forms and information context, a page of the paper chosen there, what
/// the spooler tells of it, and jobs of raw data.
#[test]
fn gui_pm_printer_test_sets_up_a_job() {
    assert_scripted_checks_pass_env("samples/pm_printer_test/pm_printer_test.exe", "pm_printer_test", 68, PRINTER_STEPS, &[("WARPINE_PAPER", "a4")]);
}

/// pm_metafile_test: metafiles as recorded pictures (ADR-0212): a metafile
/// device context, DevCloseDC's handle, copy and delete, the handles that
/// are none, and GpiPlayMetaFile into a memory bitmap: the picture without
/// its page, the description, PMF_SUPPRESS and PMF_RESET; the stored bits
/// read and set in parts, GpiSaveMetaFile deleting its handle and
/// replacing no file, GpiLoadMetaFile, and a file of another format.
#[test]
fn pm_metafiles_record_a_picture() {
    let sample = "samples/pm_metafile_test/pm_metafile_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_DESKTOP", "local"), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")]);
    assert!(!out.contains("FAIL") && out.contains("pm_metafile_test: done 57/57"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// pm_metafile_test once looked at: a grey window with the recorded
/// picture (a blue box, a red line and "Metafile") played pel for pel at
/// its bottom left and doubled beside it, the page's white not drawn.
#[test]
fn gui_pm_metafile_test_matches_golden() {
    check_gui_golden("pm_metafile_test", "samples/pm_metafile_test/pm_metafile_test.exe",
                     "1500 dump {dump}\n1600 quit\n");
}

/// fs_ops_test: DosMove refuses an existing target, a directory below
/// itself and the current directory's ancestors; a case change renames;
/// the volume label; DosQueryFSAttach by name and by the lists' places.
#[test]
fn fs_ops_test_dos_move_refusals() {
    assert_sample_checks_pass("samples/fs_ops_test/fs_ops_test.exe", "fs_ops_test", 21);
}

/// pm_framectl_test: a standard frame's title bar, system menu and min /
/// max control are FID_* windows (ADR-0142); destroyed and announced with
/// WM_UPDATEFRAME, the client takes their room; WinCreateFrameControls
/// brings the title bar back.
#[test]
fn gui_pm_framectl_test_frame_controls_are_windows() {
    assert_scripted_checks_pass("samples/pm_framectl_test/pm_framectl_test.exe", "pm_framectl_test", 20, "6000 quit\n");
}

/// pm_swapbutton_test: with SV_SWAPBUTTON TRUE a left click arrives as
/// WM_BUTTON2DOWN / UP; set FALSE again, the next is WM_BUTTON1DOWN (the
/// frame at PM (32, 32), 400 × 300: desktop (200, 600) is in its client).
#[test]
fn gui_pm_swapbutton_test_trades_the_buttons() {
    let steps = "1500 click 200 600\n2500 click 220 600\n6000 quit\n";
    assert_scripted_checks_pass("samples/pm_swapbutton_test/pm_swapbutton_test.exe", "pm_swapbutton_test", 6, steps);
}

/// pm_cascade_test: cascades more than one level deep. By keyboard, Right
/// opens Level 1, then Level 2, and Enter chooses Other; Left closes Level 2
/// only, and Mid is chosen; by the pointer (the frame at (32, 32): Tools at
/// (55, 62), the pull-down's first row at y 80, each level 118 pels to the
/// right), resting on Level 1 and then Level 2 opens them, and a click
/// chooses Deep.
#[test]
fn gui_pm_cascade_test_opens_cascades_level_by_level() {
    let steps = "1000 key f10\n1200 key down\n1400 key right\n1600 key right\n1800 key down\n2000 key enter\n\
                 2400 key f10\n2600 key down\n2800 key right\n3000 key right\n3200 key left\n3400 key down\n3600 key enter\n\
                 4000 click 55 62\n4300 move 90 80\n4600 move 210 80\n4900 click 330 80\n\
                 5500 key alt+f4\n8000 quit\n";
    assert_scripted_checks_pass("samples/pm_cascade_test/pm_cascade_test.exe", "pm_cascade_test", 7, steps);
}

/// Tools / Level 1 / Level 2 open from the keyboard, three menus side by side.
#[test]
fn gui_deep_cascades_match_golden() {
    check_gui_golden("pm_cascade_deep", "samples/pm_cascade_test/pm_cascade_test.exe",
        "1000 key f10\n1200 key down\n1400 key right\n1600 key right\n2200 dump {dump}\n2300 quit\n");
}

/// pm_popupcascade_test: cascades in a pop-up menu (WinPopupMenu). The
/// letter p opens it at the client's (20, 150): Open, Sort and View at
/// screen x 54-120, rows from y 313, 16 pels each; Sort's cascade beside it
/// at x 120-204. By keyboard Right opens Sort, then More, and Enter
/// chooses By date; View, a conditional cascade, chooses its default Tree
/// on Enter, and Right opens it for Icon; Esc closes the cascade, then the
/// menu. By the pointer, resting on Sort opens its cascade and a click
/// chooses By size.
const POPUP_CASCADE_STEPS: &str = "1000 text p\n1200 key down\n1400 key right\n1600 key down\n1800 key down\n2000 key right\n2200 key enter\n\
    2600 text p\n2800 key down\n3000 key down\n3200 key enter\n\
    3600 text p\n3800 key down\n4000 key down\n4200 key right\n4400 key enter\n\
    4800 text p\n5000 key down\n5200 key right\n5400 key esc\n5600 key esc\n5800 text p\n6000 key enter\n\
    6400 text p\n6600 move 80 337\n6900 move 160 353\n7200 click 160 353\n\
    7800 text q\n8100 rclick 80 321\n8800 key alt+f4\n11000 quit\n";

#[test]
fn gui_pm_popupcascade_test_opens_cascades_in_a_popup_menu() {
    assert_scripted_checks_pass("samples/pm_popupcascade_test/pm_popupcascade_test.exe", "pm_popupcascade_test", 17,
                                POPUP_CASCADE_STEPS);
}

/// Sort / More open from the keyboard: the pop-up menu and two cascades
/// side by side, each level's highlighted row with its arrow.
#[test]
fn gui_popup_cascades_match_golden() {
    check_gui_golden("pm_popup_cascade", "samples/pm_popupcascade_test/pm_popupcascade_test.exe",
        "1000 text p\n1200 key down\n1400 key right\n1600 key down\n1800 key down\n2000 key right\n2400 dump {dump}\n2500 quit\n");
}

/// View, a conditional cascade, opened with Right: its default Tree has a
/// check mark.
#[test]
fn gui_popup_conditional_default_matches_golden() {
    check_gui_golden("pm_popup_conditional", "samples/pm_popupcascade_test/pm_popupcascade_test.exe",
        "1000 text p\n1200 key down\n1400 key down\n1600 key right\n2000 dump {dump}\n2100 quit\n");
}

/// pm_dlgmenu_test: a dialog given a menu bar in WM_INITDLG (WinLoadMenu
/// with the dialog as frame, WinSetOwner, WM_UPDATEFRAME(FCF_MENU)); its
/// items are chosen: Choose by click, then by F10 Enter Enter (keyboard
/// menu mode), then Close by click, which ends the dialog. The dialog
/// lies at (100, 300), 300 x 200, so its menu bar is 20 pels below its top
/// edge at screen y 268.
#[test]
fn gui_pm_dlgmenu_test_takes_a_menu_in_a_dialog() {
    let steps = "1500 click 116 298\n1800 click 116 316\n2000 key f10\n2200 key enter\n2400 key enter\n\
                 2800 click 116 298\n3100 click 116 332\n6000 quit\n";
    assert_scripted_checks_pass("samples/pm_dlgmenu_test/pm_dlgmenu_test.exe", "pm_dlgmenu_test", 12, steps);
}

/// pm_dlgmenu_test: the dialog's menu bar below its title bar, its File
/// pull-down open.
#[test]
fn gui_dialog_menu_matches_golden() {
    check_gui_golden("pm_dlgmenu", "samples/pm_dlgmenu_test/pm_dlgmenu_test.exe",
        "1500 click 116 298\n2500 dump {dump}\n2600 quit\n");
}

/// Keyboard menu mode: Edit highlighted on the bar, its pull-down dropped
/// with Paste highlighted.
#[test]
fn gui_pm_menukey_test_matches_golden() {
    check_gui_golden("pm_menukey", "samples/pm_menukey_test/pm_menukey_test.exe",
        "1000 key f10\n1200 key right\n1400 key down\n1600 key down\n2200 dump {dump}\n2300 quit\n");
}

/// The menu cascade in-process, software and layered: the same picture
/// as the desktop server's.
#[test]
fn gui_menu_cascade_is_the_same_in_every_compositor() {
    for comp in ["software", "layered"] {
        check_gui_golden_with("pm_menukey_cascade", "samples/pm_menukey_test/pm_menukey_test.exe", CASCADE_STEPS,
            &[("WARPINE_DESKTOP", "local"), ("WARPINE_COMPOSITOR", comp)], false);
    }
}

/// pm_circslider_test (default frame at desktop (32, 32)): Volume's − / +
/// buttons at (80, 329) / (248, 329), Heading's centre at (434, 233).
const CIRCSLIDER_STEPS: &str = "\
    1000 key right\n\
    1080 key right\n\
    1160 key right\n\
    1240 key right\n\
    1320 key right\n\
    1400 key right\n\
    1480 key pagedown\n\
    1600 click 248 329\n\
    1900 click 80 329\n\
    2300 drag 484 233 434 283\n";

#[test]
fn gui_pm_circslider_test_turns_its_dials() {
    let steps = format!("{CIRCSLIDER_STEPS}2900 key alt+f4\n5000 quit\n");
    assert_scripted_checks_pass("samples/pm_circslider_test/pm_circslider_test.exe", "pm_circslider_test", 33, &steps);
}

/// The circular sliders after the session.
#[test]
fn gui_circslider_matches_golden() {
    let steps = format!("{CIRCSLIDER_STEPS}2800 dump {{dump}}\n2900 quit\n");
    check_gui_golden("pm_circslider", "samples/pm_circslider_test/pm_circslider_test.exe", &steps);
}

/// Keyboard menu mode into a cascade: View dropped, Zoom's cascade open
/// beside its row with Zoom out highlighted (pm_menukey_test).
const CASCADE_STEPS: &str =
    "1000 key f10\n1100 key right\n1200 key right\n1400 key down\n1600 key down\n1800 key right\n2000 key down\n2600 dump {dump}\n2700 quit\n";

/// The cascade, as the desktop server draws it (the other compositors are
/// held to it by `gui_menu_cascade_is_the_same_in_every_compositor`).
#[test]
fn gui_menu_cascade_matches_golden() {
    check_gui_golden("pm_menukey_cascade", "samples/pm_menukey_test/pm_menukey_test.exe", CASCADE_STEPS);
}

/// Workplace Shell drag and drop with the mouse (ADR-0129 addendum):
/// `wps_object_test dragview` opens folder A (moveme.txt) and folder B in
/// icon views side by side; a button-2 drag from the file's icon into B's
/// view starts CN_INITDRAG -> DrgDrag, and CN_DROP moves the file.
#[test]
fn gui_wps_drag_between_folder_views_moves_the_file() {
    let exe = Path::new("samples/wps_object_test/build/wps_object_test.exe");
    if !kvm_available() || !exe.exists() {
        eprintln!("skipping: KVM or {} not available", exe.display());
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    std::fs::write(&script, "1500 rdrag 88 412 470 470\n7000 quit\n").unwrap();
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(exe.canonicalize().unwrap()).arg("dragview")
        .env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_DESKTOP")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .env("WARPINE_GUI_SCRIPT", &script).env_remove("WARPINE_HEADLESS")
        .env_remove("WARPINE_DESKTOP_W").env_remove("WARPINE_DESKTOP_H").env("RUST_LOG", "error")
        .output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("wps_object_test: dragview moved"), "{text}");
}

/// The pointer resting on a frame's sizing corner shows the diagonal
/// sizing pointer (its mouse moves reach the client, whose default
/// processing tests the frame's border): a `pdump` draws it in, its teal
/// centre at the hot spot, where the arrow would be black and white.
#[test]
fn gui_the_sizing_pointer_shows_on_a_frame_corner() {
    let sample = "samples/pm_shapes_test/pm_shapes_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let shot = run_gui_sample_dumps_env(sample,
        "1200 move 400 300\n1500 move 668 508\n1600 move 669 509\n1900 pdump {dump}\n2000 quit\n", 1, &[]).remove(0);
    let c = gui_pixel(&shot, 669, 509);
    let (r, g, b) = (c >> 16, (c >> 8) & 0xFF, c & 0xFF);
    assert!(b > 0xA0 && g > 0x80 && r < 0x80, "the sizing pointer's teal centre, got {c:06X}");
}

/// A conditional cascade (`c` makes View / Zoom one, Zoom in its default):
/// Right still opens it, and its default shows a check mark.
#[test]
fn gui_conditional_cascade_marks_its_default() {
    check_gui_golden("pm_menukey_conditional", "samples/pm_menukey_test/pm_menukey_test.exe",
        &format!("800 text c\n{CASCADE_STEPS}"));
}

/// pm_bench: the self-benchmark runs every measurement, reports each with a
/// non-zero count and duration, and runs again when R is pressed. Only the
/// shape of the report is checked; the numbers depend on the machine.
#[test]
fn gui_pm_bench_reports_every_measurement() {
    let sample = "samples/pm_bench/pm_bench.exe";
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping gui_pm_bench_reports_every_measurement: KVM or {sample} not available");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    // One run takes about 3 s; leave room for a loaded test machine.
    std::fs::write(&script, "6000 text r\n12000 quit\n").unwrap();
    let out = run_gui_script(sample, &script, true);

    assert_eq!(out.matches("pm_bench: done").count(), 2, "two complete runs:\n{out}");
    for name in ["GpiBox", "GpiLine", "GpiText", "GpiPathToRegion", "WinSendMsg", "WinPostMsg", "Paint", "Timer"] {
        let lines: Vec<&str> = out.lines()
            .filter(|l| l.starts_with(&format!("pm_bench: {name}: "))).collect();
        assert_eq!(lines.len(), 2, "{name} reported once per run:\n{out}");
        for line in lines {
            // "pm_bench: <name>: <ops> ops in <ms> ms = ..."
            let words: Vec<&str> = line.split_whitespace().collect();
            let ops: u32 = words[2].parse().unwrap_or_else(|_| panic!("ops in {line:?}"));
            let ms: u32 = words[5].parse().unwrap_or_else(|_| panic!("ms in {line:?}"));
            assert!(ops > 0 && ms > 0, "{line}");
        }
    }
}

/// Run a self-checking sample that prints `<prefix>: <check>: ok` / `FAIL`
/// lines and `<prefix>: done <passed>/<total>`, and require every check to
/// pass. `min_checks` guards against a run that stopped early.
fn assert_sample_checks_pass(sample: &str, prefix: &str, min_checks: usize) {
    assert_scripted_checks_pass(sample, prefix, min_checks, "5000 quit\n");
}

/// [`assert_sample_checks_pass`] for a sample driven by GUI script `steps`.
fn assert_scripted_checks_pass(sample: &str, prefix: &str, min_checks: usize, steps: &str) {
    assert_scripted_checks_pass_env(sample, prefix, min_checks, steps, &[]);
}

/// [`assert_scripted_checks_pass`] with extra environment variables for
/// warpine. Returns whether the sample ran (false: KVM or the sample is
/// not available).
fn assert_scripted_checks_pass_env(sample: &str, prefix: &str, min_checks: usize, steps: &str,
                                   env: &[(&str, &str)]) -> bool {
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping {prefix}: KVM or {sample} not available");
        return false;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    std::fs::write(&script, steps).unwrap();
    let out = run_gui_script_env(sample, &script, true, env);

    let done = format!("{prefix}: done");
    let checks: Vec<&str> = out.lines()
        .filter(|l| l.starts_with(&format!("{prefix}: ")) && !l.starts_with(&done)).collect();
    assert!(checks.len() >= min_checks, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}");
    assert!(out.contains(&format!("{done} {n}/{n}", n = checks.len())), "{out}");
    true
}

/// login_session_test (ADR-0206): `warpine --login-session` sizes the
/// desktop from the display (SDL's dummy display, 1024 x 768, at scale 2:
/// 512 x 384 pels) before its program starts, full screen; the program
/// sees that screen, and a maximized frame fills it.
#[test]
fn a_login_session_sizes_the_desktop_from_the_display() {
    const SAMPLE: &str = "samples/login_session_test/login_session_test.exe";
    if !can_run(SAMPLE) { return; }
    let home = tempfile::tempdir().unwrap();
    let out = Command::new("timeout").arg("60").arg(warpine()).arg("--login-session").arg(sample_path(SAMPLE))
        .args(["512", "384"])
        .env("XDG_DATA_HOME", home.path()).env("XDG_STATE_HOME", home.path()).env("XDG_RUNTIME_DIR", home.path())
        .envs(PINNED_ENV.iter().copied()).env("WARPINE_SCALE", "2").env("WARPINE_DESKTOP", "local")
        .env("WARPINE_SESSION", "private").env("RUST_LOG", "error")
        .env_remove("WARPINE_DESKTOP_W").env_remove("WARPINE_DESKTOP_H")
        .stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}{}", String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("login_session_test: done 2/2"), "{text}");
    // The start script (dist/session/warpine-session) under a stand-in
    // cage that runs what follows its `--`: the same session.
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let cage = bin.join("cage");
    std::fs::write(&cage, "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n").unwrap();
    std::fs::set_permissions(&cage, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new("timeout").arg("60").arg("dist/session/warpine-session").arg(sample_path(SAMPLE))
        .args(["512", "384"]).env("PATH", &path).env("WARPINE", warpine())
        .env("XDG_DATA_HOME", home.path()).env("XDG_STATE_HOME", home.path()).env("XDG_RUNTIME_DIR", home.path())
        .envs(PINNED_ENV.iter().copied()).env("WARPINE_SCALE", "2").env("WARPINE_DESKTOP", "local")
        .env("WARPINE_SESSION", "private").env("RUST_LOG", "error")
        .env_remove("WARPINE_DESKTOP_W").env_remove("WARPINE_DESKTOP_H")
        .stdin(Stdio::null()).output().expect("run warpine-session");
    assert!(String::from_utf8_lossy(&out.stdout).contains("login_session_test: done 2/2"),
            "warpine-session:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // Without a program and without the installed Shell: refused, named.
    let out = Command::new("timeout").arg("30").arg(warpine()).arg("--login-session")
        .env("XDG_DATA_HOME", home.path()).env("XDG_STATE_HOME", home.path()).env("XDG_RUNTIME_DIR", home.path())
        .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Workplace Shell is not installed"));
}

/// IBM Plex Mono with its family renamed to `to` (the same length, so its
/// `name` table stays whole): a font only the host has.
fn renamed_plex_mono(to: &str) -> Vec<u8> {
    renamed_plex_mono_face("Regular", to)
}

/// [`renamed_plex_mono`] of IBM Plex Mono's face `style` ("Bold" …).
fn renamed_plex_mono_face(style: &str, to: &str) -> Vec<u8> {
    assert_eq!(to.len(), "IBM Plex Mono".len());
    let mut data = std::fs::read(format!("vendor/ibm-plex/IBMPlexMono-{style}.ttf")).expect("IBM Plex Mono");
    for (from, to) in [("IBM Plex Mono".as_bytes().to_vec(), to.as_bytes().to_vec()),
                       ("IBM Plex Mono".encode_utf16().flat_map(u16::to_be_bytes).collect(),
                        to.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>())] {
        let mut i = 0;
        while i + from.len() <= data.len() {
            if data[i..i + from.len()] == from[..] { data[i..i + from.len()].copy_from_slice(&to); i += from.len(); } else { i += 1; }
        }
    }
    data
}

/// host_font_test (ADR-0205): GpiQueryFonts' counts and families, and a
/// host family offered from the font directory it is given, listed and
/// drawn by its name, each of its faces listed apart (round nine D1);
/// with the host's fonts off (the tests' pin), not. A third run finds the
/// directory through a fontconfig configuration (`FONTCONFIG_FILE`: an
/// `<include>` of a directory whose `.conf` names it in a `<dir>`).
#[test]
fn host_fonts_are_listed_and_drawn_by_their_names() {
    const SAMPLE: &str = "samples/host_font_test/host_font_test.exe";
    if !can_run(SAMPLE) { return; }
    let fonts = tempfile::tempdir().unwrap();
    std::fs::write(fonts.path().join("wrptest.ttf"), renamed_plex_mono("WRP Test Mono")).unwrap();
    std::fs::write(fonts.path().join("wrptestb.ttf"), renamed_plex_mono_face("Bold", "WRP Test Mono")).unwrap();
    // An installed IBM Plex, which only the embedded face may answer for.
    std::fs::copy("vendor/ibm-plex/IBMPlexMono-Regular.ttf", fonts.path().join("plexmono.ttf")).unwrap();
    let dirs = fonts.path().to_str().unwrap();
    let (out, code) = run_sample_args(SAMPLE, &["host"], 30, &[("WARPINE_HOST_FONTS", "on"), ("WARPINE_HOST_FONT_DIRS", dirs)]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("host_font_test: done 15/15"), "{out}");
    let (out, code) = run_sample_args(SAMPLE, &[], 30, &[("WARPINE_HOST_FONT_DIRS", dirs)]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("host_font_test: done 11/11"), "host fonts off:\n{out}");
    // Through fontconfig's configuration, with no home of fonts of its own.
    let conf = tempfile::tempdir().unwrap();
    std::fs::create_dir(conf.path().join("conf.d")).unwrap();
    std::fs::write(conf.path().join("fonts.conf"),
                   "<?xml version=\"1.0\"?>\n<fontconfig><!-- <dir>/nowhere</dir> -->\
                    <include ignore_missing=\"yes\">conf.d</include></fontconfig>\n").unwrap();
    std::fs::write(conf.path().join("conf.d/50-test.conf"), format!("<fontconfig><dir>{dirs}</dir></fontconfig>")).unwrap();
    std::fs::write(conf.path().join("conf.d/README"), "<fontconfig><dir>/ignored</dir></fontconfig>").unwrap();
    let file = conf.path().join("fonts.conf");
    let home = conf.path().to_str().unwrap();
    let (out, code) = run_sample_args(SAMPLE, &["host"], 60, &[("WARPINE_HOST_FONTS", "on"), ("FONTCONFIG_FILE", file.to_str().unwrap()),
                                                              ("HOME", home), ("XDG_DATA_HOME", home), ("XDG_CONFIG_HOME", home)]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("host_font_test: done 15/15"), "through the configuration:\n{out}");
}

/// pm_pel_test: drawing is rasterised on the calling thread, so the guest
/// reads back with GpiQueryPel what GpiSetPel / GpiBox / GpiLine just drew,
/// and XOR / invert / leave-alone mixes combine with the pels already there.
#[test]
fn gui_pm_pel_test_reads_back_pels_and_mixes() {
    assert_sample_checks_pass("samples/pm_pel_test/pm_pel_test.exe", "pm_pel_test", 16);
}

/// pm_textpos_test: GPI text layout — GpiQueryCharStringPos(At) with and
/// without increments, GpiQueryWidthTable, GpiQueryTextBox (TXTBOX_* order,
/// angle, alignment, shear), the character attributes and their queries,
/// GpiCharStringPosAt with CHS_OPAQUE / CHS_CLIP and rotated text read back
/// with GpiQueryPel — checked by the guest itself.
#[test]
fn gui_pm_textpos_test_checks_text_layout() {
    assert_sample_checks_pass("samples/pm_textpos_test/pm_textpos_test.exe", "pm_textpos_test", 40);
}

/// pm_textpos_test's picture: text at six angles around a mark, sheared,
/// top to bottom, right to left, spaced by an increment vector and
/// underscored, centred and struck out on an opaque box.
#[test]
fn gui_pm_textpos_test_matches_golden() {
    check_gui_golden("pm_textpos_test", "samples/pm_textpos_test/pm_textpos_test.exe",
        "6000 dump {dump}\n6100 quit\n");
}

/// pm_rect_text_test: the rectangle helpers, WinDrawText (counts, extent,
/// word break, erasing) and GpiPolyLine (from the current position, read
/// back with GpiQueryPel), checked by the guest itself.
#[test]
fn gui_pm_rect_text_test_checks_rectangles_draw_text_and_polylines() {
    assert_sample_checks_pass("samples/pm_rect_text_test/pm_rect_text_test.exe", "pm_rect_text_test", 39);
}

/// The script for pm_track_test: a drag tracks a move, then keyboard
/// trackings (k: size, c: cancel, g: grid and boundary), then q.
const PM_TRACK_STEPS: &str = "\
1000 drag 300 300 340 270
1500 text k
1700 key right
1800 key right
1900 key up
2000 key enter
2400 text c
2600 key right
2700 key esc
3000 text g
3100 key right
3200 key right
3300 key right
3400 key right
3500 key enter
3900 text q
6000 quit
";

/// pm_track_test's tracking on the desktop (round nine P5): `d`, two
/// steps right, a dump of the desktop mid-track, Enter, then `q`.
#[test]
fn gui_pm_track_test_draws_its_desktop_outline() {
    const SAMPLE: &str = "samples/pm_track_test/pm_track_test.exe";
    if !can_run(SAMPLE) { return; }
    let dir = tempfile::tempdir().unwrap();
    let (during, after) = (dir.path().join("during.ppm"), dir.path().join("after.ppm"));
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("1000 text d\n1300 key right\n1400 key right\n1900 dump {}\n2100 key enter\n\
                                     2600 dump {}\n2900 text q\n5000 quit\n", during.display(), after.display())).unwrap();
    let out = run_gui_script(SAMPLE, &script, true);
    assert!(out.contains("pm_track_test: a tracking on the desktop accepts with Enter: ok"), "{out}");
    assert!(out.contains("pm_track_test: ... moved two steps right: ok"), "{out}");
    let (during, after) = (parse_ppm(&std::fs::read(&during).unwrap()), parse_ppm(&std::fs::read(&after).unwrap()));
    // The outline's top strip, PM y 298..299 (border 2), at x 310..509,
    // on the screen's top-left rows: black and white in turn.
    let h = during.1;
    let row = h - 1 - 299;
    let pels: Vec<u32> = (320..330).map(|x| gui_pixel(&during, x, row)).collect();
    assert!(pels.iter().all(|&p| p == 0 || p == 0xFF_FFFF), "a halftone outline: {pels:x?}");
    assert!(pels.windows(2).all(|w| w[0] != w[1]), "black and white in turn: {pels:x?}");
    // Inside it, nothing of it; afterwards, gone.
    let inside = gui_pixel(&during, 400, h - 1 - 250);
    assert!(inside != 0 && inside != 0xFF_FFFF || gui_pixel(&during, 401, h - 1 - 250) == inside, "inside untouched");
    let gone: Vec<u32> = (320..330).map(|x| gui_pixel(&after, x, row)).collect();
    assert!(!gone.windows(2).all(|w| w[0] != w[1]), "the outline is gone afterwards: {gone:x?}");
}

/// pm_track_test: WinTrackRect / WinShowTrackRect (ADR-0089) — a drag's
/// offset moves the rectangle and the release accepts; arrows size the
/// right and top edges and Enter accepts; Esc cancels with the starting
/// rectangle; TF_GRID and TF_ALLINBOUNDARY; the outline gone afterwards.
#[test]
fn gui_pm_track_test_tracks_with_the_pointer_and_the_keyboard() {
    assert_scripted_checks_pass("samples/pm_track_test/pm_track_test.exe", "pm_track_test", 9, PM_TRACK_STEPS);
}

/// pm_winutil_test: the PMWIN utility calls of Tier 1 (ADR-0086) — string
/// helpers in a codepage, WinGetCurrentTime, WinCreateDlg from a template
/// in memory with WinGetDlgMsg, dialog units, WinGetClipPS /
/// WinGetScreenPS / WinInvertRect, WinIsWindowShowing, the clipboard's
/// owner, viewer and formats, WinWaitMuxWaitSem, pointers made from a
/// bitmap and drawn, error information, libraries, user message types,
/// min / max positions, and PMWP's WinStoreWindowPos / WinRestoreWindowPos
/// — checked by the guest itself.
#[test]
fn gui_pm_winutil_test_checks_the_tier_one_pm_calls() {
    assert_sample_checks_pass("samples/pm_winutil_test/pm_winutil_test.exe", "pm_winutil_test", 102);
}

/// pm_paint_test: update rectangles (WinInvalidateRect / WinValidateRect /
/// WinQueryUpdateRect / WinBeginPaint, one WM_PAINT for two invalidations,
/// none once valid), WinScrollWindow (moved pels read back with
/// GpiQueryPel, uncovered area, SW_INVALIDATERGN, clip rectangle,
/// SW_SCROLLCHILDREN) and WinDrawBorder (sides, interior, DB_DESTINVERT,
/// DB_STANDARD, errors) — checked by the guest itself.
#[test]
fn gui_pm_paint_test_checks_update_rectangles_scrolling_and_borders() {
    assert_sample_checks_pass("samples/pm_paint_test/pm_paint_test.exe", "pm_paint_test", 59);
}

/// The picture of pm_paint_test: borders (plain, standard, dialog,
/// inverted) and a stripe pattern whose lower half was scrolled.
#[test]
fn gui_pm_paint_test_matches_golden() {
    check_gui_golden("pm_paint_test", "samples/pm_paint_test/pm_paint_test.exe",
        "2500 dump {dump}\n2600 quit\n");
}

/// `data`, an LX module, with its first resource's size made to reach far
/// past its object (offset + 0x7FFF_0000 bytes): what a damaged or hostile
/// file may claim.
fn stretch_first_resource(data: &mut [u8]) {
    let word = |d: &[u8], at: usize| u32::from_le_bytes(d[at..at + 4].try_into().unwrap()) as usize;
    let lx = word(data, 0x3C);
    assert_eq!(&data[lx..lx + 2], b"LX");
    assert!(word(data, lx + 0x54) > 0, "the module has resources");
    // Each entry: type, name (2 bytes each), size (4), object (2), offset (4).
    let size_at = lx + word(data, lx + 0x50) + 4;
    data[size_at..size_at + 4].copy_from_slice(&0x7FFF_0000u32.to_le_bytes());
}

/// Round eleven K3: a module whose resource reaches past its object is
/// refused when it loads, before a reader of the resource could read past
/// the object: the program at its start, naming the resource, and a DLL
/// at `DosLoadModule` with ERROR_BAD_EXE_FORMAT (193), the program going on.
#[test]
fn gui_a_resource_past_its_object_is_refused_at_load() {
    let (exe, dll) = ("samples/pm_dlgres_test/pm_dlgres_test.exe", "samples/pm_dlgres_test/dlgres.dll");
    if !can_run(exe) || !sample_exists(dll) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    // The program, stretched.
    let mut data = std::fs::read(sample_path(exe)).unwrap();
    stretch_first_resource(&mut data);
    let bad_exe = dir.path().join("BADRES.EXE");
    std::fs::write(&bad_exe, &data).unwrap();
    let out = Command::new(warpine()).arg(&bad_exe)
        .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path()).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .env("SDL_VIDEODRIVER", "dummy").stdin(Stdio::null()).output().expect("run the stretched program");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("reaches past its object"), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("pm_dlgres_test:"), "none of the program ran");
    // The program as built, beside its DLL stretched.
    let both = dir.path().join("both");
    std::fs::create_dir(&both).unwrap();
    std::fs::copy(sample_path(exe), both.join("PM_DLGRES_TEST.EXE")).unwrap();
    let mut data = std::fs::read(sample_path(dll)).unwrap();
    stretch_first_resource(&mut data);
    std::fs::write(both.join("DLGRES.DLL"), &data).unwrap();
    let script = dir.path().join("session.script");
    std::fs::write(&script, "5000 quit\n").unwrap();
    let out = run_gui_script_env(both.join("PM_DLGRES_TEST.EXE").to_str().unwrap(), &script, true, &[]);
    assert!(out.contains("pm_dlgres_test: DosLoadModule DLGRES: FAIL got 11 want 0"), "{out}");
    assert!(out.contains("the program's dialog: its control takes the program's 8 x 8 bitmap: ok"), "the program goes on: {out}");
}

/// The code review of round eleven: a DLL a program imports that is
/// found but refused (here its LX header damaged) stops the program from
/// starting, naming the module; it was only logged, and the program ran
/// with its imports from it left at 0.
#[test]
fn a_refused_static_import_stops_the_program() {
    let (exe, dll) = ("samples/cxx_test/cxx_test.exe", "samples/cxx_test/cxxdll.dll");
    if !can_run(exe) || !sample_exists(dll) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::copy(sample_path(exe), dir.path().join("CXX_TEST.EXE")).unwrap();
    let mut data = std::fs::read(sample_path(dll)).unwrap();
    let lx = u32::from_le_bytes(data[0x3C..0x40].try_into().unwrap()) as usize;
    assert_eq!(&data[lx..lx + 2], b"LX");
    data[lx + 1] = b'Q';
    std::fs::write(dir.path().join("CXXDLL.DLL"), &data).unwrap();
    let out = Command::new(warpine()).arg(dir.path().join("CXX_TEST.EXE"))
        .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path()).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .stdin(Stdio::null()).output().expect("run cxx_test with a damaged CXXDLL");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("its module CXXDLL"), "{out:?}");
    assert!(out.stdout.is_empty(), "none of the program ran: {out:?}");
}

/// pm_dlgres_test (round seven P5): the program and DLGRES.DLL hold the
/// same dialog, whose SS_BITMAP control names bitmap 2 without a size, and
/// each its own bitmap 2 (8 x 8, 16 x 4): the dialog loaded from the DLL
/// finds its control at the DLL's bitmap's size, the program's at its own.
#[test]
fn gui_pm_dlgres_test_takes_pictures_from_the_dialogs_module() {
    assert_sample_checks_pass("samples/pm_dlgres_test/pm_dlgres_test.exe", "pm_dlgres_test", 3);
}

/// pm_bitmap_test: a memory PS drawing into a bitmap, GpiBitBlt (1:1,
/// stretched, ROP_DSTINVERT), GpiQueryBitmapBits, GpiLoadBitmap from an
/// RT_BITMAP resource with WinDrawBitmap, the same-id RLE8 bitmap of a
/// resource DLL (DosLoadModule + GpiLoadBitmap with its module handle),
/// logical colour tables, line types and bitmap selection rules — checked
/// from the guest side.
#[test]
fn gui_pm_bitmap_test_blits_bitmaps() {
    assert_sample_checks_pass("samples/pm_bitmap_test/pm_bitmap_test.exe", "pm_bitmap_test", 39);
}

/// DevQueryCaps's resolution is 96 dpi times the session's display scale
/// (ADR-0159 step 7): 3780 pels a metre at scale 1, 7560 at 2.
#[test]
fn gui_dev_query_caps_follows_the_display_scale() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    for (scale, want) in [("1", "3780"), ("2", "7560")] {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("session.script");
        std::fs::write(&script, "5000 quit\n").unwrap();
        let out = run_gui_script_env(sample, &script, true, &[("WARPINE_SCALE", scale)]);
        assert!(out.contains(&format!("pm_bitmap_info: resolution {want}\r")), "scale {scale}:\n{out}");
    }
}

/// pm_shapes_test: arcs (GpiFullArc / GpiPartialArc / GpiPointArc and arc
/// parameters), area patterns in fills and ROP_PATCOPY blits, and cosmetic /
/// geometric line widths — checked from the guest side.
#[test]
fn gui_pm_shapes_test_draws_arcs_patterns_and_wide_lines() {
    assert_sample_checks_pass("samples/pm_shapes_test/pm_shapes_test.exe", "pm_shapes_test", 52);
}

/// The picture half of pm_shapes_test: circle, ellipse, pie wedge, pattern
/// swatches and line widths.
#[test]
fn gui_pm_shapes_test_matches_golden() {
    check_gui_golden("pm_shapes_test", "samples/pm_shapes_test/pm_shapes_test.exe",
        "2500 dump {dump}\n2600 quit\n");
}

/// The same at a display scale of 2 (ADR-0159 addendum): the circle, the
/// ellipse, the wedge and the wide lines drawn again in host pixels, their
/// edges stepping inside the pels' cells; the patterned swatches still
/// their pels enlarged. Looked at in host pixels.
#[test]
fn gui_pm_shapes_test_at_scale_two_matches_the_golden() {
    check_gui_golden_scaled("pm_shapes_test_scale2", "samples/pm_shapes_test/pm_shapes_test.exe",
        "2500 dump {dump}\n2600 quit\n", &[("WARPINE_SCALE", "2")], 2.0);
}

/// The host's OpenGL without its GPU: Mesa's software renderer, which every
/// host with Mesa has and CI's image pins.
const MESA_EGL: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
const SOFTWARE_OPENGL: [(&str, &str); 2] = [("__EGL_VENDOR_LIBRARY_FILENAMES", MESA_EGL), ("LIBGL_ALWAYS_SOFTWARE", "1")];

/// Whether the OpenGL tests can run here. With `WARPINE_REQUIRE_VULKAN` set
/// (CI, `ci/matrix.sh`), a missing Mesa fails them.
fn can_run_opengl() -> bool {
    if Path::new(MESA_EGL).exists() { return kvm_available(); }
    assert!(std::env::var_os("WARPINE_REQUIRE_VULKAN").is_none(), "no {MESA_EGL}, and it is required");
    eprintln!("skipping: no {MESA_EGL}");
    false
}

/// Run gl_test's build `exe`: its checks, and the scene it ends with.
fn check_opengl_scene(exe: &str, env: &[(&str, &str)]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (script, dump) = (dir.path().join("s.script"), dir.path().join("d.ppm"));
    std::fs::write(&script, format!("9000 dump {}\n9300 key alt+f4\n17000 quit\n", dump.display())).unwrap();
    let out = run_gui_script_env(exe, &script, true, &[env, &SOFTWARE_OPENGL].concat());
    assert!(!out.contains("FAIL") && out.contains("on llvmpipe") && out.contains("gl_test: all checks passed"), "{env:?}\n{out}");
    assert!(out.contains("ok   the context ends") && out.contains("gl_test: closed"), "{env:?}\n{out}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the dump"));
    assert_matches_golden("gl_test", w, h, &rgb, env.is_empty());
}

/// gl_test (ADR-0217): OpenGL 1.1, PGL and GLU for a 32-bit program, its
/// pels read back, and a lit scene in its window as the golden has it.
#[test]
fn gui_opengl_in_a_window() {
    let sample = "samples/gl_test/gl_test.exe";
    if can_run(sample) && can_run_opengl() { check_opengl_scene(sample, &[]); }
}

/// Run a build `exe` of `sample` (gl_glu_test or gl_pgl_test): its checks,
/// and the scene it ends with.
fn check_opengl_sample(sample: &str, exe: &str, env: &[(&str, &str)]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (script, dump) = (dir.path().join("s.script"), dir.path().join("d.ppm"));
    std::fs::write(&script, format!("9000 dump {}\n9300 key alt+f4\n17000 quit\n", dump.display())).unwrap();
    let out = run_gui_script_env(exe, &script, true, &[env, &SOFTWARE_OPENGL].concat());
    assert!(!out.contains("FAIL") && out.contains(&format!("{sample}: all checks passed")) && out.contains(&format!("{sample}: closed")), "{env:?}\n{out}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the dump"));
    assert_matches_golden(sample, w, h, &rgb, env.is_empty());
}

/// gl_glu_test (ADR-0217): GLU's tessellator calls a 32-bit program back,
/// which draws, tessellates and leaves by longjmp in it; NURBS.
#[test]
fn gui_glu_calls_the_program_back() {
    let sample = "samples/gl_glu_test/gl_glu_test.exe";
    if can_run(sample) && can_run_opengl() { check_opengl_sample("gl_glu_test", sample, &[]); }
}

/// gl_pgl_test (ADR-0217): GPI and OpenGL by turns in one window, fonts as
/// display lists, state copied between contexts, accumulation buffers.
#[test]
fn gui_opengl_and_gpi_share_a_window() {
    let sample = "samples/gl_pgl_test/gl_pgl_test.exe";
    if can_run(sample) && can_run_opengl() { check_opengl_sample("gl_pgl_test", sample, &[]); }
}

/// The settings of a run with window effects (ADR-0216), in the one
/// compositor that has them so far.
const EFFECTS_ON: &[(&str, &str)] = &[("WARPINE_ANIMATIONS", "on"), ("WARPINE_DESKTOP", "local"),
                                      ("WARPINE_COMPOSITOR", "software")];

/// An opening window under a stepped clock (ADR-0216): not seen at first,
/// smaller and translucent half-way (a golden picture, looked at), then pel
/// for pel the window of a run without effects; so it is with the clock
/// running, too.
#[test]
fn gui_an_opening_window_zooms_and_fades_in() {
    let sample = "samples/pm_shapes_test/pm_shapes_test.exe";
    if !can_run(sample) { return; }
    let shots = run_gui_sample_dumps_env(sample,
        "1800 dump {dump0}\n1900 effects 30\n2000 dump {dump1}\n2100 effects 150\n2200 dump {dump2}\n2300 quit\n",
        3, EFFECTS_ON);
    let one = |env: &[(&str, &str)]| run_gui_sample_dumps_env(sample, "2200 dump {dump}\n2300 quit\n", 1, env).remove(0).2;
    // Moved while it opens it leaves nothing where it was.
    let moved = |effects: &str| {
        let mut env = EFFECTS_ON.to_vec();
        env.push(("WARPINE_ANIMATIONS", effects));
        run_gui_sample_dumps_env(sample, "1800 effects 60\n1900 drag 300 42 420 160\n2200 effects 1000\n2300 dump {dump}\n2400 quit\n",
                                 1, &env).remove(0).2
    };
    let (on, off) = (moved("on"), moved("off"));
    assert!(on == off, "moved during its effect");
    let still = one(&[("WARPINE_DESKTOP", "local"), ("WARPINE_COMPOSITOR", "software")]);
    assert!(shots[0].2.chunks(3).all(|p| p == &shots[0].2[..3]), "the desktop alone at the start");
    assert_matches_golden("window_opening", shots[1].0, shots[1].1, &shots[1].2, true);
    assert!(off != still, "the drag moved it");
    assert!(shots[2].2 == still, "the last picture is the window's own");
    assert!(one(EFFECTS_ON) == still, "at rest under the running clock");
}

/// A dismissed dialog fades out from its last picture, over the owner the
/// program works on already (ADR-0216; a golden picture, looked at), and
/// nothing of it stays: pel for pel the desktop of a run without effects,
/// at a scale too.
#[test]
fn gui_a_closed_dialog_fades_out() {
    let sample = "samples/pm_dialog_test/pm_dialog_test.exe";
    if !can_run(sample) { return; }
    let steps = "1300 effects 1000\n1500 key ctrl+d\n2100 effects 1000\n2200 dump {dump0}\n2300 key esc\n\
                 2900 effects 40\n3000 dump {dump1}\n3100 effects 110\n3200 dump {dump2}\n3300 quit\n";
    let run = |scale: &str, effects: &str| {
        let mut env = EFFECTS_ON.to_vec();
        env.extend([("WARPINE_SCALE", scale), ("WARPINE_ANIMATIONS", effects)]);
        run_gui_sample_dumps_env(sample, steps, 3, &env)
    };
    for scale in ["1", "2"] {
        let (on, off) = (run(scale, "on"), run(scale, "off"));
        assert!(on[0].2 == off[0].2, "the dialog at rest, at scale {scale}");
        assert!(off[1].2 == off[2].2 && on[1].2 != off[1].2, "it is still seen, at scale {scale}");
        assert!(on[2].2 == off[2].2, "nothing of it stays, at scale {scale}");
        if scale == "1" { assert_matches_golden("window_closing", on[1].0, on[1].1, &on[1].2, true); }
    }
}

/// The steps of a window opening and a dialog closing under a stepped
/// clock, with two pictures of each: in the effect and at rest. The clock
/// stands while the program opens and draws the dialog, so it has time for
/// that: 600 ms were too few on a busy machine at scale 2.
const EFFECT_SHOTS: &str = "1800 effects 30\n1900 dump {dump0}\n1950 effects 1000\n2000 key ctrl+d\n4000 effects 40\n\
    4150 dump {dump1}\n4200 effects 1000\n4250 key esc\n5750 effects 40\n5900 dump {dump2}\n\
    5950 effects 110\n6050 dump {dump3}\n6100 quit\n";

/// The steps of a window maximized, made its own size again, minimized into
/// its icon and restored from it, a picture in each effect, then one at
/// rest.
const SIZE_EFFECT_SHOTS: &str = "1400 effects 1000\n1700 key alt+f10\n2400 effects 40\n2500 dump {dump0}\n2600 effects 1000\n\
    2900 key alt+f5\n3600 effects 40\n3700 dump {dump1}\n3800 effects 1000\n\
    4100 key alt+f9\n4800 effects 40\n4900 dump {dump2}\n5000 effects 1000\n\
    5300 dblclick 80 752\n6000 effects 40\n6100 dump {dump3}\n6200 effects 1000\n6500 dump {dump4}\n6600 quit\n";

/// The steps of the View menu fading in, once more after its highlight has
/// moved, which must not start it again, then of Zoom's cascade beside it;
/// the last picture is at rest.
const MENU_FADE_SHOTS: &str = "1400 effects 1000\n1500 key f10\n1600 key right\n1700 key right\n1900 key down\n2300 effects 20\n2400 dump {dump0}\n\
    2500 key down\n2800 effects 20\n2900 dump {dump1}\n2950 effects 1000\n3000 key right\n3400 effects 30\n3500 dump {dump2}\n\
    3550 effects 1000\n3600 key down\n3900 dump {dump3}\n4000 quit\n";

/// The steps of a pop-up menu fading in, then of its cascade, then of that
/// one's, which opens while the first is still fading; the last picture is
/// at rest.
const POPUP_FADE_SHOTS: &str = "1400 effects 1000\n1500 text p\n1900 effects 20\n2000 dump {dump0}\n2050 effects 1000\n\
    2100 key down\n2200 key right\n2600 effects 20\n2700 dump {dump1}\n2800 key down\n2900 key down\n3000 key right\n\
    3400 effects 20\n3500 dump {dump2}\n3550 effects 1000\n3900 dump {dump3}\n4000 quit\n";

/// A session under a stepped clock: its sample, steps, number of pictures,
/// the last one at rest, and the whole scales it is compared at. (Not the
/// maximized window at scale 2: a debug build's CPU path takes longer to
/// draw one than the script waits on a busy machine.)
type EffectSession = (&'static str, &'static str, usize, &'static [&'static str]);
const EFFECT_SESSIONS: [EffectSession; 4] = [("samples/pm_menukey_test/pm_menukey_test.exe", MENU_FADE_SHOTS, 4, &["1", "2"]),
                                             ("samples/pm_popupcascade_test/pm_popupcascade_test.exe", POPUP_FADE_SHOTS, 4, &["1", "2"]),
                                             ("samples/pm_dialog_test/pm_dialog_test.exe", EFFECT_SHOTS, 4, &["1", "2"]),
                                             ("samples/pm_minmax_test/pm_minmax_test.exe", SIZE_EFFECT_SHOTS, 5, &["1"])];

/// The steps `steps` with `factor` times as long between them. The effects
/// go by the stepped clock, so the pictures are of the same moments.
fn slower(steps: &str, factor: u64) -> String {
    steps.lines().map(|line| {
        let (at, what) = line.split_once(' ').expect("a time and a step");
        format!("{} {what}\n", at.parse::<u64>().expect("a time") * factor)
    }).collect()
}

/// The pictures of `session` on the compositor `env` names, with the
/// effects `on` or `off`. It has twice the steps' time: a debug build draws
/// a maximized window slowly, and in the whole suite a cascade was once not
/// open yet after 400 ms (its picture was, value for value, the one without
/// it).
fn effect_shots((sample, steps, count, _): EffectSession, env: &[(&str, &str)], scale: &str, effects: &str) -> Vec<Vec<u8>> {
    let mut env = env.to_vec();
    env.extend([("WARPINE_SCALE", scale), ("WARPINE_ANIMATIONS", effects)]);
    let steps = slower(steps, 2);
    run_gui_sample_dumps_env(sample, &steps, count, &env).into_iter().map(|d| d.2).collect()
}

/// A texture path's picture of an effect is the software compositor's, up
/// to the renderer's rounding. SDL's software renderer, which the tests
/// run on, scales with coarse weights: a few values in a thousand are two
/// or three levels off, some at the sharp edges of a stretched picture up
/// to five, all others at most one.
fn assert_same_effect(textures: &[u8], cpu: &[u8], what: &str) {
    assert_eq!(textures.len(), cpu.len());
    let apart = |levels: u8| textures.iter().zip(cpu).filter(|(a, b)| a.abs_diff(**b) > levels).count();
    // Where and how much, for a failure that does not come again.
    let worst = textures.iter().zip(cpu).enumerate().map(|(i, (a, b))| (a.abs_diff(*b), i / 3, *a, *b)).max();
    let far = |i: &usize| textures[*i].abs_diff(cpu[*i]) > 5;
    let (first, last) = ((0..cpu.len()).find(far).map(|i| i / 3), (0..cpu.len()).rfind(far).map(|i| i / 3));
    assert_eq!(apart(5), 0, "{what}: more than five levels apart, from pixel {first:?} to {last:?}; the most (levels, pixel, texture, software): {worst:?}");
    assert!(apart(1) * 200 < cpu.len(), "{what}: {} of {} values more than one level apart", apart(1), cpu.len());
}

/// `session`'s pictures by the software compositor in-process, taken once
/// for all the paths compared with them (which come one after another).
fn software_shots(session: EffectSession, scale: &'static str) -> Arc<Vec<Vec<u8>>> {
    type Shots = Vec<((&'static str, &'static str), Arc<Vec<Vec<u8>>>)>;
    static TAKEN: std::sync::Mutex<Shots> = std::sync::Mutex::new(Vec::new());
    let taken = || TAKEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let of = (session.0, scale);
    if let Some((_, shots)) = taken().iter().find(|(s, _)| *s == of) { return shots.clone(); }
    let shots = Arc::new(effect_shots(session, EFFECTS_ON, scale, "on"));
    taken().push((of, shots.clone()));
    shots
}

/// The compositor `env` names draws the effects as the software compositor
/// in-process does, by `same`, and what is at rest as without them.
fn check_effects_against_software(env: &[(&str, &str)], same: fn(&[u8], &[u8], &str)) {
    // The sessions side by side: each waits for its script most of the time.
    // One path's at a time: all of them drawing at once were too slow for
    // the scripts' times on CI's runner.
    static ONE_PATH: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE_PATH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    std::thread::scope(|threads| {
        for session in EFFECT_SESSIONS.into_iter().filter(|s| can_run(s.0)) {
            threads.spawn(move || check_effect_session(session, env, same));
        }
    });
}

fn check_effect_session(session: EffectSession, env: &[(&str, &str)], same: fn(&[u8], &[u8], &str)) {
    let (sample, _, count, scales) = session;
    let rest = count - 1;
    for &scale in scales {
        let cpu = software_shots(session, scale);
        let (on, off) = (effect_shots(session, env, scale, "on"), effect_shots(session, env, scale, "off"));
        for i in 0..rest {
            let what = format!("{sample}: picture {i} at scale {scale}");
            assert!(on[i] != off[i], "{what}: in no effect");
            same(&on[i], &cpu[i], &what);
        }
        assert!(on[rest] == off[rest], "{sample}: at rest, at scale {scale}");
    }
    // At a fractional scale the paths differ by their grids: seen in the
    // effects, and nothing of them stays.
    let (on, off) = (effect_shots(session, env, "1.5", "on"), effect_shots(session, env, "1.5", "off"));
    for i in 0..rest { assert!(on[i] != off[i], "{sample}: picture {i} at scale 1.5: in no effect"); }
    assert!(on[rest] == off[rest], "{sample}: at rest, at scale 1.5");
}

/// A window maximized, made its own size again, minimized into its icon
/// and restored from it, in the middle of each effect (ADR-0216, stage 3).
#[test]
fn gui_a_window_grows_shrinks_and_comes_back() {
    let session = EFFECT_SESSIONS[3];
    if !can_run(session.0) { return; }
    let shots = run_gui_sample_dumps_env(session.0, session.1, session.2, EFFECTS_ON);
    for ((w, h, rgb), name) in shots.iter().zip(["maximize", "unmaximize", "minimize", "restore"]) {
        assert_matches_golden(&format!("effect_{name}"), *w, *h, rgb, true);
    }
}

/// Menus fade in level by level (ADR-0216, stage 4; golden pictures,
/// looked at): a pull-down that goes on fading as its highlight moves, a
/// cascade beside its menu at rest, and two levels fading at once.
#[test]
fn gui_menus_fade_in() {
    let shots = |session: EffectSession| run_gui_sample_dumps_env(session.0, session.1, session.2, EFFECTS_ON);
    let [menu, popup, ..] = EFFECT_SESSIONS;
    if !can_run(menu.0) || !can_run(popup.0) { return; }
    let (menu, popup) = std::thread::scope(|t| {
        let popup = t.spawn(|| shots(popup));
        (shots(menu), popup.join().expect("the pop-up menu's session"))
    });
    for ((w, h, rgb), name) in [(&menu[1], "pulldown"), (&menu[2], "cascade"), (&popup[2], "popup")] {
        assert_matches_golden(&format!("menu_fade_{name}"), *w, *h, rgb, true);
    }
}

/// Without a setting of Warpine's own, the host's reduced-motion preference
/// decides, asked of the Settings portal on the session bus (here a fake
/// one): by the desktop server and by a program that draws its own desktop,
/// each from its confinement. Warpine's own setting wins over it.
#[test]
fn gui_the_hosts_reduced_motion_preference_is_followed() {
    let (sample, steps, count, _) = EFFECT_SESSIONS[0];
    if !can_run(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let address = |name: &str, caps: &'static [&'static str]| {
        let socket = dir.path().join(name);
        own_builds::fake_host_bus(&socket, caps);
        format!("unix:path={}", socket.display())
    };
    let (reduced, not) = (address("reduced", &["reduced-motion"]), address("not", &[]));
    let shots = |desktop: Option<&str>, address: &str, setting: &str| {
        let mut env = vec![("WARPINE_COMPOSITOR", "software"), ("DBUS_SESSION_BUS_ADDRESS", address), ("WARPINE_ANIMATIONS", setting)];
        env.extend(desktop.map(|d| ("WARPINE_DESKTOP", d)));
        run_gui_sample_dumps_env(sample, steps, count, &env).into_iter().map(|d| d.2).collect::<Vec<_>>()
    };
    std::thread::scope(|threads| {
        for desktop in [None, Some("local")] {
            let (shots, reduced, not) = (&shots, &reduced, &not);
            threads.spawn(move || {
                let still = shots(desktop, not, "off");
                assert!(shots(desktop, reduced, "") == still, "{desktop:?}: nothing moves");
                for (address, setting) in [(not, ""), (reduced, "on")] {
                    let on = shots(desktop, address, setting);
                    assert!(on[0] != still[0] && on[count - 1] == still[count - 1], "{desktop:?}: menus fade, set to {setting:?}");
                }
            });
        }
    });
}

/// The host answers late (here after 2.4 s): a menu open by then stays as
/// it is, and the first window or menu after it is animated.
#[test]
fn gui_a_late_answer_of_the_host_starts_the_effects() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("late");
    own_builds::fake_host_bus(&socket, &["late"]);
    let address = format!("unix:path={}", socket.display());
    let menu = ("samples/pm_menukey_test/pm_menukey_test.exe",
                "1200 key f10\n1300 key right\n1400 key right\n1600 key down\n3400 key down\n3800 dump {dump0}\n3900 key esc\n4100 key esc\n\
                 4300 key f10\n4400 key right\n4500 key right\n4700 key down\n5100 effects 30\n5200 dump {dump1}\n5300 quit\n");
    let dialog = ("samples/pm_dialog_test/pm_dialog_test.exe",
                  "2000 dump {dump0}\n3600 key ctrl+d\n4200 effects 40\n4300 dump {dump1}\n4400 quit\n");
    std::thread::scope(|threads| {
        for (sample, steps) in [menu, dialog].into_iter().filter(|s| can_run(s.0)) {
            for desktop in ["shared", "local"] {
                let address = address.as_str();
                threads.spawn(move || {
                    let shots = |setting| run_gui_sample_dumps_env(sample, steps, 2, &[
                        ("WARPINE_COMPOSITOR", "software"), ("WARPINE_DESKTOP", desktop),
                        ("DBUS_SESSION_BUS_ADDRESS", address), ("WARPINE_ANIMATIONS", setting)]);
                    let (late, off) = (shots(""), shots("off"));
                    assert!(late[0].2 == off[0].2, "{sample}, {desktop}: what was there stays");
                    assert!(late[1].2 != off[1].2, "{sample}, {desktop}: what comes is animated");
                });
            }
        }
    });
}

/// The layered compositor draws the effects from its textures (ADR-0216,
/// stage 2).
#[test]
fn gui_layered_compositor_draws_the_effects() {
    check_effects_against_software(LAYERED, assert_same_effect);
}

/// The desktop server draws the effects of its programs' windows from
/// their pixmaps: on the CPU pel for pel as the software compositor does
/// in-process, from textures up to the renderer's rounding.
#[test]
fn gui_the_desktop_server_draws_the_effects() {
    check_effects_against_software(&[("WARPINE_COMPOSITOR", "software")], |server, cpu, what| assert!(server == cpu, "{what}"));
}

#[test]
fn gui_server_textures_draw_the_effects() {
    check_effects_against_software(SERVER_TEXTURES, assert_same_effect);
}

/// pm_figures_test: a pie filled through an area, an arch filled and
/// outlined through paths with an arc, a dashed circle and XOR rubber
/// bands (one drawn twice, leaving nothing), checked with GpiQueryPel at 1×
/// and at a display scale of 2 (the pels' meaning does not change).
#[test]
fn gui_pm_figures_test_checks_areas_paths_and_xor_at_both_scales() {
    let sample = "samples/pm_figures_test/pm_figures_test.exe";
    for scale in ["1", "2"] {
        assert_scripted_checks_pass_env(sample, "pm_figures_test", 13, "5000 quit\n", &[("WARPINE_SCALE", scale)]);
    }
}

/// Its picture at 1×, and at 2× in host pixels (ADR-0159 addenda): the
/// area's and the path's arcs through their exact points, the dashes at
/// their scaled length, and the XOR bands mixed with the host pixels, the
/// band drawn twice leaving no trace at either scale.
#[test]
fn gui_pm_figures_test_matches_the_goldens_at_one_and_two() {
    let sample = "samples/pm_figures_test/pm_figures_test.exe";
    check_gui_golden("pm_figures_test", sample, "2500 dump {dump}\n2600 quit\n");
    check_gui_golden_scaled("pm_figures_test_scale2", sample, "2500 dump {dump}\n2600 quit\n",
        &[("WARPINE_SCALE", "2")], 2.0);
}

/// pm_xform_test: model transforms (GpiTranslate / GpiScale / GpiRotate,
/// TRANSFORM_ADD), GpiConvert / GpiConvertWithMatrix, the page viewport,
/// PU_LOENGLISH page units, clip rectangles and viewing limits in world
/// coordinates, GpiSavePS / GpiRestorePS / GpiResetPS and attribute
/// bundles — checked from the guest side with GpiQueryPel and GpiConvert.
#[test]
fn gui_pm_xform_test_transforms_and_saves_state() {
    assert_sample_checks_pass("samples/pm_xform_test/pm_xform_test.exe", "pm_xform_test", 39);
}

/// The picture half of pm_xform_test: a rosette of rotated squares, an
/// ellipse scaled from a circle, a sheared box, a star of rotated lines and
/// a centimetre grid in a PU_LOMETRIC presentation space.
#[test]
fn gui_pm_xform_test_matches_golden() {
    check_gui_golden("pm_xform_test", "samples/pm_xform_test/pm_xform_test.exe",
        "2500 dump {dump}\n2600 quit\n");
}

/// pm_region_test: regions (create / combine / query / offset / equal,
/// GpiQueryRegionRects, paint and frame), clipping (clip rectangles, clip
/// region ownership, clip box, clip path), areas (alternate / winding /
/// exclusive edges), paths (fill / outline / stroke / path to region),
/// polygons, curves and window update regions — checked from the guest side
/// with GpiQueryPel.
#[test]
fn gui_pm_region_test_clips_fills_and_strokes() {
    assert_sample_checks_pass("samples/pm_region_test/pm_region_test.exe", "pm_region_test", 53);
}

/// The picture half of pm_region_test: pentagrams (alternate / winding),
/// a patterned and framed region, stripes clipped to a circle path and to
/// a region with a hole, a stroked zigzag and a spline.
#[test]
fn gui_pm_region_test_matches_golden() {
    check_gui_golden("pm_region_test", "samples/pm_region_test/pm_region_test.exe",
        "2500 dump {dump}\n2600 quit\n");
}

/// pm_longjmp_test (ADR-0110): window procedures left by longjmp, more
/// often than calls may nest and out of a trap too, are still called; one
/// left into another that sent it a message does not return in its place;
/// a dialog left as it starts or in its loop is gone, its owner enabled.
#[test]
fn gui_procedures_left_by_longjmp_are_called_again() {
    assert_sample_checks_pass("samples/pm_longjmp_test/pm_longjmp_test.exe", "pm_longjmp_test", 12);
}

/// pm_extras_test (ADR-0218, Warpine's own designs): elliptic, rounded and
/// polygon regions against what GpiBox and GpiPolygons paint, raised and
/// sunken borders, DosSysCtl, the font dialog's FNTM_COLORCHANGED, the file
/// dialog's read-only box.
#[test]
fn gui_pm_extras_test_checks_the_calls_warpine_designed() {
    assert_sample_checks_pass("samples/pm_extras_test/pm_extras_test.exe", "pm_extras_test", 45);
}

/// The picture of pm_extras_test: the three shapes, filled and framed, and
/// under them a raised, a sunken and a wide raised border.
#[test]
fn gui_pm_extras_test_matches_golden() { check_extras_picture("pm_extras_test", "picture"); }

/// pm_extras_test's Open dialog with the read-only check box (ADR-0218),
/// checked as its `fl` says, between the lists and the buttons.
#[test]
fn gui_pm_extras_test_open_dialog_with_the_read_only_box_matches_golden() { check_extras_picture("pm_extras_test_dialog", "dialog"); }

/// What pm_extras_test shows with `argument`, without its checks: they took
/// longer than a picture is waited for on a busy machine.
fn check_extras_picture(golden: &str, argument: &str) {
    let sample = "samples/pm_extras_test/pm_extras_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = dir.path().join("picture.ppm");
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("3500 dump {}\n3600 quit\n", dump.display())).unwrap();
    let out = run_gui_script_args(sample, &[argument], &script, true, &[]);
    let ppm = std::fs::read(&dump).unwrap_or_else(|e| panic!("no screen dump: {e}\n{out}"));
    let (w, h, rgb) = parse_ppm(&ppm);
    assert_matches_golden(golden, w, h, &rgb, true);
}

/// Keyboard steps of the pm_dialog_test session up to the open dialog with a
/// name typed and the second list item selected.
const DIALOG_TEST_FILL_IN: &str = "1500 key ctrl+d\n2500 text Warp\n2800 key tab\n3000 key down\n3200 key down\n";

/// pm_dialog_test: a modal dialog driven from the keyboard only — Ctrl+D
/// from the frame's accelerator table (FCF_ACCELTABLE) opens it, typing goes
/// to the entry field that has the focus, Tab moves to the list box, Enter
/// presses the default push button (WM_COMMAND DID_OK, CMDSRC_PUSHBUTTON),
/// Esc cancels, Right moves within the OK / Cancel group, Alt+N (the ~Name
/// label) focuses the entry field and Alt+C presses ~Cancel, and Alt+F4
/// (system accelerator) closes the main window through
/// WM_SYSCOMMAND(SC_CLOSE) and WM_CLOSE. The sample also checks WinPeekMsg,
/// the disabled owner and that WinDlgBox destroys the dialog.
#[test]
fn gui_pm_dialog_test_is_driven_by_the_keyboard() {
    let steps = format!("{DIALOG_TEST_FILL_IN}3700 key enter\n\
        4500 key ctrl+d\n5100 text ro\n5300 key esc\n\
        6000 key ctrl+d\n6800 key tab\n7000 key tab\n7200 key right\n7500 key enter\n\
        8200 key ctrl+d\n9000 key tab\n9200 key tab\n9400 key alt+n\n9700 text Zz\n10000 key alt+c\n\
        10800 key ctrl+d\n11600 text Hello\n11800 key shift+left\n11900 key shift+left\n12000 text p!\n\
        12200 key shift+home\n12300 key ctrl+insert\n12400 key end\n12500 key shift+insert\n12700 key enter\n\
        13500 key alt+f4\n17000 quit\n");
    assert_scripted_checks_pass("samples/pm_dialog_test/pm_dialog_test.exe", "pm_dialog_test", 37, &steps);
}

/// pm_list_test driven with the mouse and keyboard: two clicks and Down,
/// Space in the multiple-selection list, a click, Shift+click and Ctrl+click
/// in the extended-selection list, a double-click and Enter in the single
/// list (row y = 123 + 16 * row).
const LIST_TEST_STEPS: &str = "700 click 100 123\n1000 click 100 155\n1300 key down\n1500 key space\n\
    1800 click 300 139\n2100 shift+click 300 171\n2400 ctrl+click 300 155\n\
    2700 dblclick 500 187\n3000 key enter\n";

/// List box selection modes, LN_ENTER and MLE word wrap, checked by the
/// guest: LM_SELECTITEM / LM_QUERYSELECTION on a multiple selection, the
/// clicks and keys of [`LIST_TEST_STEPS`], LIT_CURSOR, MLM_SETWRAP. F3 makes
/// the sample report and exit, checking the message queue lifecycle on the
/// way out (one queue per thread, WinDestroyMsgQueue, a new queue).
#[test]
fn gui_pm_list_test_selects_with_mouse_and_keyboard() {
    let steps = format!("{LIST_TEST_STEPS}3600 key f3\n8000 quit\n");
    assert_scripted_checks_pass("samples/pm_list_test/pm_list_test.exe", "pm_list_test", 17, &steps);
}

/// Built-in controls follow their frame when it is dragged: the
/// pm_list_test window is moved by (+100, +100) by its title bar, then
/// [`LIST_TEST_STEPS`] are replayed 100 px further right and down. Every
/// click must land on the same list rows as without the move.
#[test]
fn gui_controls_follow_a_dragged_window() {
    let moved = shift_script(LIST_TEST_STEPS, 1000, 100, 100);
    let steps = format!("500 drag 300 42 400 142\n{moved}4600 key f3\n9000 quit\n");
    assert_scripted_checks_pass("samples/pm_list_test/pm_list_test.exe", "pm_list_test", 17, &steps);
}

/// `steps` (one GUI script step per line) delayed by `dt` ms with the
/// coordinates of every click moved by `(dx, dy)`.
fn shift_script(steps: &str, dt: u64, dx: i32, dy: i32) -> String {
    steps.lines().map(|line| {
        let mut words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        words[0] = (words[0].parse::<u64>().unwrap() + dt).to_string();
        if words[1].ends_with("click") {
            words[2] = (words[2].parse::<i32>().unwrap() + dx).to_string();
            words[3] = (words[3].parse::<i32>().unwrap() + dy).to_string();
        }
        words.join(" ") + "\n"
    }).collect()
}

/// The lists of pm_list_test after [`LIST_TEST_STEPS`]: several items
/// highlighted in the multiple and extended lists, one in the single list,
/// and the MLE text wrapped at word boundaries.
#[test]
fn gui_pm_list_test_matches_golden() {
    check_gui_golden("pm_list_test", "samples/pm_list_test/pm_list_test.exe",
        &format!("{LIST_TEST_STEPS}3600 dump {{dump}}\n3700 quit\n"));
}

/// The pm_dialog_test dialog filled in: entry field text, list selection,
/// default and focus marks, dialog chrome.
#[test]
fn gui_pm_dialog_test_matches_golden() {
    check_gui_golden("pm_dialog_test", "samples/pm_dialog_test/pm_dialog_test.exe",
        &format!("{DIALOG_TEST_FILL_IN}4000 dump {{dump}}\n4100 quit\n"));
}

/// pm_button_test session up to the last state of its dialog: Space on the
/// auto check box, Space twice on the auto three-state button, Space on the
/// plain check box, Tab into the auto-radio group (onto the button checked
/// in WM_INITDLG) and Space, Down twice (past the BS_NOCURSORSELECT button,
/// wrapping to the first), Tab into the plain radio group and Space, Up and
/// Space, Alt+B, a click on the Right radio button (desktop (240, 468)).
const BUTTON_TEST_STEPS: &str = "1600 key space\n1700 key tab\n1800 key space\n1900 key space\n\
    2000 key tab\n2100 key space\n2200 key tab\n2300 key space\n2400 key down\n2500 key down\n\
    2600 key tab\n2700 key space\n2800 key up\n2900 key space\n3000 key alt+b\n3200 click 240 468\n";

/// pm_button_test: check boxes and radio buttons — BM_SETCHECK /
/// BM_QUERYCHECK / BM_QUERYCHECKINDEX, auto check boxes toggling, an auto
/// three-state button cycling, auto-radio buttons unchecking each other, the
/// arrow keys checking auto-radio buttons unless BS_NOCURSORSELECT, Tab
/// landing on a group's checked radio button, plain buttons left to their
/// owner, BN_CLICKED for each selection, then Enter.
#[test]
fn gui_pm_button_test_checks_boxes_and_radio_buttons() {
    let steps = format!("{BUTTON_TEST_STEPS}3500 key enter\n7000 quit\n");
    assert_scripted_checks_pass("samples/pm_button_test/pm_button_test.exe", "pm_button_test", 55, &steps);
}

/// The pm_button_test dialog after [`BUTTON_TEST_STEPS`]: unchecked, ticked
/// and indeterminate check boxes, radio buttons with and without the dot,
/// the focus mark around the Right label.
/// The buttons at 2x (ADR-0159): check marks and radio buttons, the
/// controls' anti-aliased shapes, drawn at the scale.
#[test]
fn gui_pm_button_test_at_scale_two_matches_the_golden() {
    check_gui_golden_scaled("pm_button_test_scale2", "samples/pm_button_test/pm_button_test.exe",
        &format!("{BUTTON_TEST_STEPS}3400 dump {{dump}}\n3500 quit\n"), &[("WARPINE_SCALE", "2")], 2.0);
}

/// Icons from pointer handles at 2x (ADR-0159 step 5): the container's
/// system icons and the picture buttons' drawn from their 64-pel renders.
#[test]
fn gui_icons_from_handles_at_scale_two_match_the_golden() {
    check_gui_golden_scaled("pm_cnricon_test_scale2", "samples/pm_cnricon_test/pm_cnricon_test.exe",
        &format!("{CNRICON_STEPS}2500 dump {{dump}}\n2600 quit\n"), &[("WARPINE_SCALE", "2")], 2.0);
    check_gui_golden_scaled("pm_picbutton_test_scale2", "samples/pm_picbutton_test/pm_picbutton_test.exe",
        &format!("{PICBUTTON_STEPS}1700 dump {{dump}}\n1900 quit\n"), &[("WARPINE_SCALE", "2")], 2.0);
}

/// pm_hidpi_test (ADR-0159 step 5, addendum 2026-12-13): an icon of a
/// bitmap array shows its 32-pel picture and, with DP_MINI, its 16-pel mini
/// icon; a memory bitmap stretched by GpiBitBlt doubles its pels. Alt+F4
/// closes the window the goldens show.
#[test]
fn gui_pm_hidpi_test_draws_icons_and_bitmaps() {
    assert_scripted_checks_pass("samples/pm_hidpi_test/pm_hidpi_test.exe", "pm_hidpi_test", 15,
        "1500 key alt+f4\n5000 quit\n");
}

/// pm_hidpi_test's window at scales 1 and 2: at 2 the icon is drawn from
/// its 64-pel entry (a one-host-pixel border and a diagonal the 32-pel one
/// lacks), the mini icon from its own pels, and the memory bitmap's text,
/// as it is and stretched, from the bitmap's host pixels.
#[test]
fn gui_pictures_at_scale_two_match_the_golden() {
    check_gui_golden("pm_hidpi_test", "samples/pm_hidpi_test/pm_hidpi_test.exe", "2000 dump {dump}\n2200 quit\n");
    check_gui_golden_scaled("pm_hidpi_test_scale2", "samples/pm_hidpi_test/pm_hidpi_test.exe",
        "2000 dump {dump}\n2200 quit\n", &[("WARPINE_SCALE", "2")], 2.0);
}

#[test]
fn gui_pm_button_test_matches_golden() {
    check_gui_golden("pm_button_test", "samples/pm_button_test/pm_button_test.exe",
        &format!("{BUTTON_TEST_STEPS}3400 dump {{dump}}\n3500 quit\n"));
}

/// Answers to the first three message boxes of pm_msgbox_test: Enter on the
/// MB_DEFBUTTON2 default, Esc, a click on Yes (desktop (468, 416): the box
/// is centred on the desktop).
const MSGBOX_TEST_STEPS: &str = "1500 key enter\n2200 key esc\n2900 click 468 416\n";

/// WinMessageBox is a modal PM dialog: the default button, Esc for Cancel and
/// clicks pick its result, while the owner's frame is disabled and its
/// window procedure keeps getting timer messages. Then Enter on OK, and in
/// the last box a click on Help (desktop (600, 416); the box stays open)
/// and one on the close button (desktop (643, 334)), which ends it with
/// MBID_CANCEL although it has no Cancel button (MB_MOVEABLE gives it the
/// close button). Then WinMessageBox2: Enter on its BS_DEFAULT button, and
/// on a non-modal box, which returned at once and tells its owner with
/// WM_MSGBOXINIT / WM_MSGBOXDISMISS.
#[test]
fn gui_pm_msgbox_test_answers_message_boxes() {
    let steps = format!("{MSGBOX_TEST_STEPS}3700 key enter\n4400 click 600 416\n5100 click 643 334\n\
                         5900 key enter\n6700 key enter\n9000 quit\n");
    assert_scripted_checks_pass("samples/pm_msgbox_test/pm_msgbox_test.exe", "pm_msgbox_test", 18, &steps);
}

/// pm_frame_state_test (round seven P2): a dialog minimized, maximized and
/// restored by WinSetWindowPos, asked with WM_MINMAXFRAME and told of its
/// sizes; QWS_FLAGS; WinSetActiveWindow on disabled and minimized frames;
/// WinSetMultWindowPos asking the client before a state change; SWP_ZORDER
/// of a child, and from a subclassed WM_FORMATFRAME.
#[test]
fn gui_pm_frame_state_test_dialogs_flags_activation_and_zorder() {
    assert_sample_checks_pass("samples/pm_frame_state_test/pm_frame_state_test.exe", "pm_frame_state_test", 23);
}

/// pm_playback_test (round seven P3): WinSetMsgInterest and
/// WinSetClassMsgInterest asking the message-control hook, a message of no
/// interest never reaching the loop and one to be auto-dispatched reaching
/// only the window procedure; a journal-playback hook playing keys to the
/// focus window, waiting as it asks.
#[test]
fn gui_pm_playback_test_message_interest_and_journal_playback() {
    assert_sample_checks_pass("samples/pm_playback_test/pm_playback_test.exe", "pm_playback_test", 19);
}

/// pm_destroy_test: WinDestroyWindow sends WM_DESTROY to the window and then
/// to its children while they all still exist, a frame destroys the
/// windows it and its children own, nested WinDestroyWindow calls from a
/// WM_DESTROY handler send nothing twice, and WinDlgBox destroys its
/// dialog with WM_DESTROY before it returns.
#[test]
fn gui_pm_destroy_test_sends_wm_destroy() {
    assert_sample_checks_pass("samples/pm_destroy_test/pm_destroy_test.exe", "pm_destroy_test", 35);
}

/// pm_dlg_signal_test (ADR-0093): DosSetSignalExceptionFocus refuses a PM
/// program (ERROR_INVALID_PROCID); XCPT_SIGNAL_INTR and XCPT_SIGNAL_BREAK
/// reach thread 1's handler while it waits in WinDlgBox; the dialog takes
/// messages between them and returns its result afterwards.
#[test]
fn gui_pm_dlg_signal_test_signals_reach_a_modal_dialog() {
    assert_sample_checks_pass("samples/pm_dlg_signal_test/pm_dlg_signal_test.exe", "pm_dlg_signal_test", 8);
}

/// The fourth box of pm_msgbox_test: the information icon left of two
/// lines of text, the OK button with the default outline, centred on the
/// desktop over its inactive owner.
#[test]
fn gui_pm_msgbox_test_matches_golden() {
    check_gui_golden("pm_msgbox_test", "samples/pm_msgbox_test/pm_msgbox_test.exe",
        &format!("{MSGBOX_TEST_STEPS}3600 dump {{dump}}\n3700 quit\n"));
}

/// The message box at 2x (ADR-0159 step 5): its information icon drawn
/// from the 64-pel render, its text and chrome at the scale.
#[test]
fn gui_pm_msgbox_test_at_scale_two_matches_the_golden() {
    check_gui_golden_scaled("pm_msgbox_test_scale2", "samples/pm_msgbox_test/pm_msgbox_test.exe",
        &format!("{MSGBOX_TEST_STEPS}3600 dump {{dump}}\n3700 quit\n"), &[("WARPINE_SCALE", "2")], 2.0);
}

/// pm_error_test: failing PM calls leave their PMERR_* code (with
/// SEVERITY_ERROR) for WinGetLastError, which resets it; a later success
/// keeps it; each thread has its own last error. Covers PMERR_INVALID_HWND
/// from the window, dialog-item and message calls, PMERR_PARAMETER_OUT_OF_RANGE,
/// PMERR_INVALID_FLAG and PMERR_INVALID_HACCEL. WinSetSysValue sets the
/// caret blink rate (SV_CURSORRATE) and rejects a rate of 0 / a bad desktop.
#[test]
fn gui_pm_error_test_reports_last_errors() {
    assert_sample_checks_pass("samples/pm_error_test/pm_error_test.exe", "pm_error_test", 146);
}

/// pm_help_test (ADR-0143 addendum): context-sensitive help through help
/// tables — an RT_HELPTABLE / RT_HELPSUBTABLE resource read for WM_HELP
/// reaching the frame (the focus window's item, a menu item's), the
/// active window set by HM_SET_ACTIVE_WINDOW, HM_HELPSUBITEM_NOT_FOUND and
/// HM_EXT_HELP_UNDEFINED, HM_EXT_HELP, HM_KEYS_HELP / HM_QUERY_KEYS_HELP,
/// HM_HELP_CONTENTS and HM_HELP_INDEX, a message box's Help through the
/// HK_HELP hook and its subtable item; panels from WPHELP.HLP, read back
/// as the help window's title.
#[test]
fn gui_pm_help_test_follows_the_help_tables() {
    assert_scripted_checks_pass_env("samples/pm_help_test/pm_help_test.exe", "pm_help_test", 60, "8000 quit\n", &[]);
}

/// pm_ddf_test (ADR-0254): help text the program makes itself
/// (HM_QUERY_DDF_DATA, HM_INVALIDATE_DDF_DATA, HM_SET_OBJCOM_WINDOW), what
/// the help window tells it (HM_NOTIFY, HM_CONTROL), its own menu bar and
/// keys (HM_ACTIONBAR_COMMAND, HM_TUTORIAL), HM_SET_USERDATA.
#[test]
fn gui_pm_ddf_test_makes_its_help_text() {
    assert_scripted_checks_pass("samples/pm_ddf_test/pm_ddf_test.exe", "pm_ddf_test", 36, "6000 key f7\n9000 quit\n");
}

/// The program's text among the help file's, and the push buttons below.
#[test]
fn gui_pm_ddf_test_matches_golden() {
    let sample = "samples/pm_ddf_test/pm_ddf_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (script, dump) = (dir.path().join("session.script"), dir.path().join("desktop.ppm"));
    std::fs::write(&script, format!("3000 dump {}\n3200 quit\n", dump.display())).unwrap();
    run_gui_script_args(sample, &["look"], &script, false, &[]);
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the desktop's dump"));
    assert_matches_golden("pm_ddf_test", w, h, &rgb, true);
}

/// pm_wcmenu_test: `WinCreateWindow(WC_MENU)` makes a menu from the
/// template its pCtlData points to (NULL: an empty one), which as
/// `FID_MENU` becomes the frame's menu bar; F10 Enter chooses its first
/// item (`WM_COMMAND` with `CMDSRC_MENU`).
#[test]
fn gui_pm_wcmenu_test_makes_a_menu_bar_from_a_template() {
    assert_scripted_checks_pass("samples/pm_wcmenu_test/pm_wcmenu_test.exe", "pm_wcmenu_test", 10,
        "1500 key f10\n1800 key enter\n9000 quit\n");
}

/// pm_mlefont_test: an MLE's font (MLM_SETFONT / MLM_QUERYFONT), its
/// colours in MLE_INDEX and MLE_RGB modes, and MLFFMTRECT_LIMITVERT; a
/// click and a typed Tab, "x" and three Enters: the Tab goes into the
/// text; the second Enter overflows, its owner makes room and answers
/// TRUE so it is typed after all, and the third is refused
/// (MLN_PIXVERTOVERFLOW twice); a rectangle the text passes is refused.
/// Then a font whose rows do not fit and an import past the text limit are
/// refused (MLN_OVERFLOW: MLFEFR_FONT, MLFETL_TEXTBYTES), and a key past it
/// sends MLN_TEXTOVERFLOW.
#[test]
fn gui_pm_mlefont_test_sets_fonts_colours_tabs_and_the_vertical_limit() {
    assert_scripted_checks_pass("samples/pm_mlefont_test/pm_mlefont_test.exe", "pm_mlefont_test", 33,
        "1200 click 200 380\n1500 key tab\n1700 text x\n1900 key enter\n2100 key enter\n2300 key enter\n9000 quit\n");
}

/// pm_mle_test (ADR-0148): the MLE's text messages — the changed flag,
/// MLM_INSERT / MLM_DELETE, MLM_QUERYTEXTLENGTH, the text limit,
/// MLM_SEARCH (find, select, change all), one level of undo (undone twice:
/// redone) and MLN_CHANGE; import and export through a transfer buffer in
/// CR LF and LF formats, the formatted lengths, MLM_QUERYSELTEXT, the tab
/// stop, refresh off and on and the format rectangle (word wrap at its
/// width) — then "xyz" typed
/// into it (at (200, 380)) undone in one step.
#[test]
fn gui_pm_mle_test_edits_searches_and_undoes() {
    assert_scripted_checks_pass("samples/pm_mle_test/pm_mle_test.exe", "pm_mle_test", 58,
        "1200 click 200 380\n1500 text xyz\n6000 quit\n");
}

/// The crash box (ADR-0151): pm_crash_test writes through NULL a second
/// after it starts. With the box on, Warpine shows "Program ended" over
/// the desktop (its face at the desktop's centre), Tab and Enter open the
/// details, and the process ends only when Enter closes them; with
/// `WARPINE_CRASH_DIALOG=off` (the tests' default) it ends at once.
#[test]
fn gui_crash_box_holds_the_ended_program_until_closed() {
    let sample = "samples/pm_crash_test/pm_crash_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let run = |on: bool| {
        let dump = dir.path().join(format!("crash-{on}.ppm"));
        let script = dir.path().join("session.script");
        std::fs::write(&script, format!("3000 dump {}\n3500 key tab\n3800 key enter\n4500 key enter\n9000 quit\n",
                                        dump.display())).unwrap();
        let env: &[(&str, &str)] = if on { &[("WARPINE_CRASH_DIALOG", "on")] } else { &[] };
        let start = std::time::Instant::now();
        let out = run_gui_script_env(sample, &script, true, env);
        (start.elapsed(), out, dump)
    };
    let (quick, out, _) = run(false);
    assert!(out.contains("pm_crash_test: about to trap") && !out.contains("FAIL"), "{out}");
    assert!(quick < std::time::Duration::from_millis(2800), "without the box it ends at once: {quick:?}");
    let (held, out, dump) = run(true);
    assert!(out.contains("pm_crash_test: about to trap") && !out.contains("FAIL"), "{out}");
    assert!(held > std::time::Duration::from_millis(4300) && held < std::time::Duration::from_millis(8500),
            "it waits until the details box is closed: {held:?}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the dump while the box is up"));
    let at = |x: usize, y: usize| { let i = (y * w + x) * 3; (rgb[i] as u32) << 16 | (rgb[i + 1] as u32) << 8 | rgb[i + 2] as u32 };
    let square: Vec<u32> = (0..40).flat_map(|dy| (0..40).map(move |dx| (w / 2 - 20 + dx, h / 2 - 20 + dy)))
        .map(|(x, y)| at(x, y)).collect();
    let face = square.iter().filter(|&&p| p == 0x00CC_CCCC).count();
    assert!(face > square.len() / 2, "the box's face over the desktop's centre ({face} of {})", square.len());
}

/// The crash box (ADR-0151 addendum) also for a trap the program's own
/// exception handler passes on: `pm_crash_test handler` registers one that
/// answers XCPT_CONTINUE_SEARCH; with the box on the process waits for it
/// (closed by Enter), and the crash report names the exception, passed on.
#[test]
fn gui_crash_box_for_a_trap_the_handlers_pass_on() {
    let sample = "samples/pm_crash_test/pm_crash_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    std::fs::write(&script, "3500 key enter\n9000 quit\n").unwrap();
    let state = dir.path().display().to_string();
    let run = |on: &str| {
        let start = std::time::Instant::now();
        let out = run_gui_script_args(sample, &["handler"], &script, true,
                                      &[("WARPINE_CRASH_DIALOG", on), ("XDG_STATE_HOME", state.as_str())]);
        (start.elapsed(), out)
    };
    let (quick, out) = run("off");
    assert!(out.contains("pm_crash_test: handler passed it on") && !out.contains("FAIL"), "{out}");
    assert!(quick < std::time::Duration::from_millis(3300), "without the box it ends at once: {quick:?}");
    let (held, out) = run("on");
    assert!(out.contains("pm_crash_test: handler passed it on") && !out.contains("FAIL"), "{out}");
    assert!(held > std::time::Duration::from_millis(3300) && held < std::time::Duration::from_millis(8500),
            "it waits until the box is closed: {held:?}");
    let report = std::fs::read_dir(dir.path().join("warpine")).expect("the crash reports")
        .filter_map(Result::ok).find(|e| e.file_name().to_string_lossy().starts_with("warpine-crash-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap()).expect("a crash report");
    assert!(report.contains("XCPT_ACCESS_VIOLATION") && report.contains("passed on"), "{report}");
}

/// The desktop server a program started under runtime directory `dir`:
/// `warpine --desktop-server <dir>/warpine-…`.
fn session_server_pid(dir: &std::path::Path) -> i32 {
    let marker = dir.display().to_string();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let found = std::fs::read_dir("/proc").expect("/proc").filter_map(Result::ok).find_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let cmd = std::fs::read(e.path().join("cmdline")).ok()?;
            let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
            (cmd.contains("--desktop-server") && cmd.contains(&marker)).then_some(pid)
        });
        if let Some(pid) = found { return pid; }
        assert!(std::time::Instant::now() < deadline, "no desktop server started");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether process `pid` is gone (or a zombie) within `limit`.
fn process_ends_within(pid: i32, limit: Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < limit {
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()
            .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| rest.chars().next().unwrap_or('?')));
        if matches!(state, None | Some('Z') | Some('X')) { return true; }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// A desktop server ends on SIGTERM, SIGINT and SIGHUP (ADR-0052 addendum
/// 2026-12-05; seen 2026-12-04, servers ignored SIGTERM): started alone,
/// each signal ends it within 3 s, its socket removed.
#[test]
fn desktop_server_ends_on_each_end_signal() {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let dir = tempfile::tempdir().expect("tempdir");
        let session = dir.path().join("session");
        std::fs::create_dir(&session).unwrap();
        let mut server = Command::new(warpine()).arg("--desktop-server").arg(&session)
            .env("XDG_RUNTIME_DIR", dir.path()).env("XDG_STATE_HOME", dir.path())
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped())
            .spawn().expect("run the desktop server");
        let socket = session.join("desktop.sock");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(std::time::Instant::now() < deadline, "the server never listened");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(500));
        // SAFETY: kill(2) on the server this test started.
        assert_eq!(unsafe { libc::kill(server.id() as i32, signal) }, 0);
        let sent = std::time::Instant::now();
        let status = loop {
            if let Some(status) = server.try_wait().expect("try_wait") { break status; }
            if sent.elapsed() > Duration::from_secs(3) {
                let _ = server.kill();
                panic!("signal {signal}: the server did not end");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(status.code(), Some(0), "signal {signal}: it ends as when its window closes");
        assert!(!socket.exists(), "signal {signal}: its socket is removed");
    }
}

/// SIGTERM to a session's server ends its programs as closing the desktop
/// does (they are told to end), then the server; and a second signal ends
/// a server at once while a program it waits for does not answer (stopped
/// here, as a server blocked in SDL would be ended after its grace period).
#[test]
fn gui_a_desktop_server_told_to_end_ends_its_programs() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let start = |dir: &std::path::Path| Command::new(warpine()).arg(sample_path(sample))
        .env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_DESKTOP").env_remove("WARPINE_HEADLESS")
        .env("XDG_DATA_HOME", dir).env("XDG_STATE_HOME", dir).env("XDG_RUNTIME_DIR", dir)
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("run warpine");

    // Told once: the program ends, then the server.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = start(dir.path());
    let server = session_server_pid(dir.path());
    std::thread::sleep(Duration::from_secs(2));
    // SAFETY: kill(2) on the server this test's program started.
    assert_eq!(unsafe { libc::kill(server, libc::SIGTERM) }, 0);
    let program_ended = process_ends_within(child.id() as i32, Duration::from_secs(8));
    if !program_ended { let _ = child.kill(); }
    let _ = child.wait();
    assert!(program_ended, "the program was told to end");
    assert!(process_ends_within(server, Duration::from_secs(3)), "the server ended after it");

    // A program that does not answer (stopped): a second signal ends the
    // server at once, before its 5 s wait for the program is over.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = start(dir.path());
    let server = session_server_pid(dir.path());
    std::thread::sleep(Duration::from_secs(2));
    let program = child.id() as i32;
    stop_process(program);
    // SAFETY: kill(2) on a process this test started.
    assert_eq!(unsafe { libc::kill(server, libc::SIGTERM) }, 0);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!process_ends_within(server, Duration::from_millis(100)), "it waits for the stopped program");
    // SAFETY: as above.
    assert_eq!(unsafe { libc::kill(server, libc::SIGTERM) }, 0);
    let forced = process_ends_within(server, Duration::from_secs(2));
    // SAFETY: as above.
    unsafe { libc::kill(program, libc::SIGKILL); }
    let _ = child.wait();
    assert!(forced, "a second signal ends the server at once");
}

/// Kill desktop server `pid` as a crash does, and wait until it is gone.
fn kill_server(pid: i32) {
    // SAFETY: kill(2) on a server a program of this test started.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    assert!(process_ends_within(pid, Duration::from_secs(5)), "the server is gone");
}

/// The program on `sample` in a session of its own at `dir`.
fn spawn_in_session(sample: &str, args: &[&str], dir: &std::path::Path, env: &[(&str, &str)]) -> std::process::Child {
    Command::new(warpine()).arg(sample_path(sample)).args(args)
        .env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_DESKTOP").env_remove("WARPINE_HEADLESS")
        .env("XDG_DATA_HOME", dir).env("XDG_STATE_HOME", dir).env("XDG_RUNTIME_DIR", dir)
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
        .envs(env.iter().copied())
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("run warpine")
}

/// The file at `path` once it is there and its size stands still, or
/// nothing after 30 s.
fn picture_at(path: &std::path::Path) -> Vec<u8> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut last = 0;
    while std::time::Instant::now() < deadline {
        let n = std::fs::metadata(path).map_or(0, |m| m.len());
        if n > 0 && n == last { return std::fs::read(path).unwrap(); }
        last = n;
        std::thread::sleep(Duration::from_millis(100));
    }
    Vec::new()
}

/// `program`'s window, in a session of its own at `dir`, is on the desktop
/// server after a killed one as it was before, the same picture to the pel.
/// `as_it_starts`: the next one, which the program starts, cannot start.
fn comes_back(program: &str, dir: &std::path::Path, as_it_starts: bool, env: &[(&str, &str)]) -> std::process::Child {
    let (before, after) = (dir.join("before.ppm"), dir.join("after.ppm"));
    let script = dir.join("s.script");
    // The effects' clock stands on each server but for these lines: a window
    // that opened again would not be seen in the later pictures.
    std::fs::write(&script, format!("4000 effects 1000\n4500 dump {}\n10500 dump {}\n15500 dump {}\n22000 effects 1\n", before.display(), after.display(), dir.join("third.ppm").display())).unwrap();
    let mut env = env.to_vec();
    env.push(("WARPINE_GUI_SCRIPT", script.to_str().unwrap()));
    let mut child = spawn_in_session(program, &[], dir, &env);
    let old = picture_at(&before);
    let shows_a_window = |ppm: &[u8]| !ppm.is_empty() && { let (.., rgb) = parse_ppm(ppm); rgb.chunks(3).any(|p| p != &rgb[..3]) };
    assert!(shows_a_window(&old), "no window yet after 4.5 s");
    let first = session_server_pid(dir);
    if !old.is_empty() {
        if as_it_starts {
            let services = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path())
                .find(|p| p.join("desktop.sock").exists()).expect("the services directory");
            let record = || std::fs::metadata(services.join("desktop.state")).and_then(|m| m.modified()).ok();
            // A folder in the socket's place: the next server cannot start.
            let socket = services.join("desktop.sock");
            std::fs::remove_file(&socket).unwrap();
            std::fs::create_dir(&socket).unwrap();
            let was = record();
            // Not waited for: three failed starts are over in a moment.
            // SAFETY: kill(2) on the server this session started.
            unsafe { libc::kill(first, libc::SIGKILL); }
            // It wrote the death down, so it is ending (or a second went by).
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while record() == was && std::time::Instant::now() < deadline {}
            // Its bind comes right after; the next start no sooner than 10 ms.
            std::thread::sleep(Duration::from_millis(5));
            let _ = std::fs::remove_dir(&socket);
        } else {
            kill_server(first);
        }
    }
    let new = picture_at(&after);
    let alive = child.try_wait().expect("try_wait").is_none();
    if !alive || old.is_empty() || old != new {
        let _ = child.kill();
        let out = child.wait_with_output().unwrap();
        if let Some(keep) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") {
            for (name, bytes) in [("before", &old), ("after", &new)] {
                let _ = std::fs::write(std::path::Path::new(&keep).join(format!("comes_back_{name}.ppm")), bytes);
            }
        }
        // Where they differ: the box around it, and how many pels.
        let apart = (!old.is_empty() && old.len() == new.len()).then(|| {
            let ((w, _, a), (.., b)) = (parse_ppm(&old), parse_ppm(&new));
            let at: Vec<_> = (0..a.len() / 3).filter(|i| a[i * 3..i * 3 + 3] != b[i * 3..i * 3 + 3]).map(|i| (i % w, i / w)).collect();
            let ends = |v: &dyn Fn(&(usize, usize)) -> usize| (at.iter().map(v).min(), at.iter().map(v).max());
            (at.len(), ends(&|p| p.0), ends(&|p| p.1))
        });
        panic!("alive {alive}, pictures {} and {} bytes, pels apart, columns, rows: {apart:?}; stderr:\n{}", old.len(), new.len(), String::from_utf8_lossy(&out.stderr));
    }
    assert_ne!(first, session_server_pid(dir));
    child
}

/// A session's desktop has the scale it started with: a program too late
/// to give one is told, and runs (ADR-0225 decision 7); one with a desktop
/// or a session of its own is not.
#[test]
fn gui_an_option_too_late_for_the_session_s_desktop_is_told() {
    let (sample, other) = ("samples/pm_bitmap_test/pm_bitmap_test.exe", "samples/hello/hello.exe");
    if !kvm_available() || !sample_exists(sample) || !sample_exists(other) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let run = |options: &[&str]| {
        let out = Command::new("timeout").arg("30").arg(warpine()).args(options).arg(sample_path(other))
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "warn").stdin(Stdio::null()).output().expect("run warpine");
        assert!(out.status.success(), "{options:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    const TOLD: &str = "without effect, the session's desktop runs already";
    assert!(!run(&["--scale", "2"]).contains(TOLD), "no desktop yet");
    let mut child = spawn_in_session(sample, &[], dir.path(), &[]);
    let server = session_server_pid(dir.path());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let listens = || std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| e.path().join("desktop.sock").exists());
    while !listens() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    let (late, own, quiet) = (run(&["--scale", "2", "--country", "81"]), run(&["--scale", "2", "--session", "private"]), run(&["--country", "81"]));
    let _ = child.kill();
    let _ = child.wait();
    process_ends_within(server, Duration::from_secs(20));
    assert!(late.contains("--scale: without effect") && !late.contains("--country"), "{late}");
    assert!(!own.contains(TOLD) && !quiet.contains(TOLD), "{own}{quiet}");
}

/// The session's package starter starts the desktop server, the first and the
/// one after it died, so that no program has the display (ADR-0111 addendum
/// 2027-01-02). Without a starter the program starts it.
#[test]
fn gui_the_starter_starts_the_desktop_server() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = spawn_in_session(sample, &[], dir.path(), &[]);
    let first = session_server_pid(dir.path());
    std::thread::sleep(Duration::from_secs(2)); // The program is on it.
    let starter = parent_of(first);
    let by_the_starter = is_by_the_starter(first);
    kill_server(first);
    let second = session_server_pid(dir.path());
    let again = parent_of(second);
    end_session(dir.path());
    let _ = child.wait();
    assert!(by_the_starter, "the first server's parent is {starter}, the program {}", child.id());
    assert!(second != first && again == starter, "the next server's parent: {again}, not {starter}");

    for (name, value) in [("WARPINE_PACKAGE_STARTER", "off"), ("WARPINE_NAMESPACES", "off")] {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut child = spawn_in_session(sample, &[], dir.path(), &[(name, value)]);
        let parent = parent_of(session_server_pid(dir.path()));
        end_session(dir.path());
        let _ = child.wait();
        assert_eq!(parent, child.id() as i32, "{name}={value}: the program starts it");
    }
}

/// A desktop server that dies is followed by another (ADR-0224):
/// pm_bitmap_test's window comes back; the third death within a minute
/// ends the program, soon and not by a time-out, with exit code 1 and the
/// reason on stderr.
#[test]
fn gui_a_killed_desktop_server_comes_back_with_its_programs() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = comes_back(sample, dir.path(), false, &[]);
    kill_server(session_server_pid(dir.path()));
    // On the third server too, before that dies.
    let (third, after) = (picture_at(&dir.path().join("third.ppm")), std::fs::read(dir.path().join("after.ppm")).unwrap());
    assert!(child.try_wait().unwrap().is_none() && third == after, "back after a second death");
    kill_server(session_server_pid(dir.path()));
    let ended = process_ends_within(child.id() as i32, Duration::from_secs(8));
    if !ended { let _ = child.kill(); }
    let out = child.wait_with_output().expect("output");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(ended, "a third death ends it; stderr:\n{err}");
    assert_eq!(out.status.code(), Some(1), "stderr:\n{err}");
    assert!(err.contains("the desktop server has ended"), "stderr:\n{err}");
}

/// With the window effects on, a window that is back on the next server is
/// there at once: it does not open again (ADR-0216, stage 2).
#[test]
fn gui_a_window_back_on_a_new_desktop_server_does_not_open_again() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = comes_back(sample, dir.path(), false, &[("WARPINE_ANIMATIONS", "on")]);
    let server = session_server_pid(dir.path());
    let _ = child.kill();
    let _ = child.wait();
    assert!(process_ends_within(server, Duration::from_secs(20)));
}

/// A program that is killed can say nothing to the desktop server, which
/// lets its window fade out all the same (ADR-0216, stage 2), and leaves
/// the bare desktop.
#[test]
fn gui_a_killed_program_s_window_fades_out() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dumps: Vec<_> = (0..3).map(|i| dir.path().join(format!("{i}.ppm"))).collect();
    let script = dir.path().join("s.script");
    std::fs::write(&script, format!("2000 effects 1000\n2100 dump {}\n3400 effects 40\n3450 dump {}\n3500 effects 1000\n3550 dump {}\n3600 quit\n",
                                    dumps[0].display(), dumps[1].display(), dumps[2].display())).unwrap();
    let env = [("WARPINE_ANIMATIONS", "on"), ("WARPINE_GUI_SCRIPT", script.to_str().unwrap())];
    let mut child = spawn_in_session(sample, &[], dir.path(), &env);
    let whole = picture_at(&dumps[0]);
    let _ = child.kill();
    let _ = child.wait();
    let (half, gone) = (picture_at(&dumps[1]), picture_at(&dumps[2]));
    let bare = |ppm: &[u8]| { let (_, _, rgb) = parse_ppm(ppm); rgb.chunks(3).all(|p| p == &rgb[..3]) };
    assert!(!whole.is_empty() && !half.is_empty() && !gone.is_empty(), "three pictures");
    assert!(!bare(&whole) && !bare(&half) && half != whole, "still seen, fading");
    assert!(bare(&gone), "nothing of it stays");
}

/// A server that dies as it starts is followed by the next (review of round
/// fifty-three: the program that had started it waited for it, and every
/// program ended).
#[test]
fn gui_a_program_outlives_a_desktop_server_that_dies_as_it_starts() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = comes_back(sample, dir.path(), true, &[]);
    let _ = child.kill();
    let _ = child.wait();
}

/// The same for a package's program, the only one of its session, in its
/// namespaces and without them: it may start no server itself.
#[test]
fn gui_a_package_s_program_comes_back_on_a_new_desktop_server() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    std::thread::scope(|s| for namespaces in ["on", "off"] { s.spawn(move || {
        let dir = tempfile::tempdir().expect("tempdir");
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(sample_path(sample), pkg.join("PM.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.back\"\nname = \"Back\"\nversion = \"1\"\n\
            program = \"PM.EXE\"\n").unwrap();
        let wap = dir.path().join("BACK.WAP");
        let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
        assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
        if namespaces == "on" {
            let probe = Command::new("unshare").args(["-Ur", "true"]).status();
            if !probe.is_ok_and(|s| s.success()) && std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none() {
                eprintln!("skipping: no namespaces here");
                return;
            }
        }
        let mut child = comes_back(wap.to_str().unwrap(), dir.path(), false, &[("WARPINE_NAMESPACES", namespaces)]);
        // Ended with its desktop, as the user closing it.
        // SAFETY: kill(2) on the server this session started.
        unsafe { libc::kill(session_server_pid(dir.path()), libc::SIGTERM); }
        let ended = process_ends_within(child.id() as i32, Duration::from_secs(20));
        if !ended { let _ = child.kill(); }
        let _ = child.wait();
        assert!(ended, "namespaces {namespaces}: a server ended on purpose ends it");
    }); });
}

/// Two programs on a new desktop server (ADR-0224): pm_recover_test says
/// when to kill it; the handles it holds, the atom, the switch list, the
/// colours and the clipboard are as before, for a program started after
/// too, messages pass between the programs and keys arrive. Run a second
/// time, it empties the clipboard before the server dies, which stays empty
/// (review of round fifty-three).
#[test]
fn gui_two_programs_keep_what_they_had_on_a_new_desktop_server() {
    use std::io::{BufRead, BufReader};
    let sample = "samples/pm_recover_test/pm_recover_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    std::thread::scope(|s| for args in [&[][..], &["empty"]] { s.spawn(move || {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("s.script");
    let keys: String = (3..90).map(|s| format!("{s}000 text k\n")).collect();
    std::fs::write(&script, keys + "100000 quit\n").unwrap();
    let mut child = spawn_in_session(sample, args, dir.path(), &[("WARPINE_GUI_SCRIPT", script.to_str().unwrap())]);
    let mut out = String::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap_or_default();
        out += &line;
        out.push('\n');
        if line.contains("kill the desktop server") {
            kill_server(session_server_pid(dir.path()));
            std::fs::write(dir.path().join("warpine/drive_c/KILLED"), "").unwrap();
        }
        if line.contains(": done ") { break; }
    }
    let ended = process_ends_within(child.id() as i32, Duration::from_secs(20));
    if !ended { let _ = child.kill(); }
    let left = child.wait_with_output().unwrap();
    assert!(ended && !out.contains("FAIL") && out.contains("done 11/11"),
            "ended {ended}; {out}\nstderr:\n{}", String::from_utf8_lossy(&left.stderr));
    }); });
}

/// pm_syscolor_test (ADR-0149 addendum): after WinSetSysColors the built-in
/// controls draw in the new system colours — a push button's face
/// (SYSCLR_BUTTONMIDDLE), an entry field (SYSCLR_ENTRYFIELD), a list box's
/// selection (SYSCLR_HILITEBACKGROUND) and a scroll bar's shaft
/// (SYSCLR_SCROLLBAR), read back with GpiQueryPel — and the client gets
/// WM_SYSCOLORCHANGE.
#[test]
fn gui_pm_syscolor_test_controls_follow_the_system_colours() {
    assert_scripted_checks_pass("samples/pm_syscolor_test/pm_syscolor_test.exe", "pm_syscolor_test", 9,
        "14000 quit\n");
}

/// The session's system colours (ADR-0154): pm_session_colors_test starts
/// itself again as a second program that calls WinSetSysColors; the first,
/// which never does, gets WM_SYSCOLORCHANGE and reads the new colours, and
/// the desktop server draws the desktop in the new SYSCLR_BACKGROUND.
#[test]
fn gui_system_colours_are_the_sessions() {
    let sample = "samples/pm_session_colors_test/pm_session_colors_test.exe";
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = dir.path().join("desktop.ppm");
    let steps = format!("8000 dump {}\n8500 quit\n", dump.display());
    if !assert_scripted_checks_pass_env(sample, "pm_session_colors_test", 5, &steps, &[]) { return; }
    let (w, _h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the desktop dump"));
    let at = |x: usize, y: usize| { let i = (y * w + x) * 3; (rgb[i] as u32) << 16 | (rgb[i + 1] as u32) << 8 | rgb[i + 2] as u32 };
    assert_eq!(at(w - 5, 5), 0x0040_5060, "the desktop in the setter's SYSCLR_BACKGROUND");
}

/// pm_syscolor_test's window after the change: the menu bar in SYSCLR_MENU
/// as well as the controls in their new colours.
#[test]
fn gui_system_colours_match_golden() {
    check_gui_golden("pm_syscolor_test", "samples/pm_syscolor_test/pm_syscolor_test.exe",
        "6000 dump {dump}\n6100 quit\n");
}

/// `sample` under the GUI script `script` in a session of its own in `dir`,
/// run to its end: what it said. `during` runs meanwhile.
fn said_in_session(sample: &str, dir: &std::path::Path, script: &str, env: &[(&str, &str)], during: impl FnOnce()) -> String {
    let file = dir.join("session.script");
    std::fs::write(&file, script).unwrap();
    let mut env = env.to_vec();
    env.push(("WARPINE_GUI_SCRIPT", file.to_str().unwrap()));
    let mut child = spawn_in_session(sample, &[], dir, &env);
    let out = read_while_it_runs(child.stdout.take());
    during();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(50)); }
    let _ = child.kill();
    let _ = child.wait();
    out.join().unwrap()
}

/// The on-screen keyboard (ADR-0215 stage 7): a finger's tap on a text field
/// opens it, what is tapped on it is typed there, and it hides with its key
/// (golden pictures). A window it would cover moves up with the desktop, and
/// fingers find what they see then. It has digits alone for a numeric field.
#[test]
fn gui_the_on_screen_keyboard_types_where_a_finger_taps() {
    const SAMPLE: &str = "samples/pm_ime_test/pm_ime_test.exe";
    if !can_run(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = |n: &str| dir.path().join(format!("{n}.ppm"));
    // Shift, h, i; the password's; Hide. The program's own window with "k";
    // the MLE, seen where the desktop is moved to, with "o"; a real key.
    let script = format!("1000 tap 140 316\n1900 tap 70 692\n2100 tap 494 644\n2300 tap 612 597\n2800 dump {}\n3000 tap 140 356\n3700 tap 612 597\n\
        4000 tap 986 692\n4400 dump {}\n4600 tap 140 548\n5400 tap 630 644\n6000 dump {}\n6300 tap 140 386\n7100 tap 680 597\n7500 key right\n8000 dump {}\n8300 key alt+f4\n30000 quit\n",
        dump("typed").display(), dump("hidden").display(), dump("moved").display(), dump("closed").display());
    let out = said_in_session(SAMPLE, dir.path(), &script, &[], || {});
    for held in ["entry [Hi]", "password [i]", "mle [o]", "own [k]"] { assert!(out.contains(&format!("pm_ime_test: {held}")), "{held}:\n{out}"); }
    for n in ["typed", "hidden", "moved", "closed"] {
        let (w, h, rgb) = parse_ppm(&std::fs::read(dump(n)).unwrap());
        assert_matches_golden(&format!("screen_keyboard_{n}"), w, h, &rgb, true);
    }
    const SPIN: &str = "samples/pm_combo_spin_test/pm_combo_spin_test.exe";
    if !can_run(SPIN) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = dir.path().join("digits.ppm");
    said_in_session(SPIN, dir.path(), &format!("1500 tap 94 299\n2500 dump {}\n2700 key alt+f4\n6000 quit\n", dump.display()), &[], || {});
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).unwrap());
    assert_matches_golden("screen_keyboard_digits", w, h, &rgb, true);
}

/// `WARPINE_SCREEN_KEYBOARD`: "on" opens it for a mouse too, whose clicks
/// type; "off" for nobody.
#[test]
fn gui_the_on_screen_keyboard_follows_its_setting() {
    const SAMPLE: &str = "samples/pm_ime_test/pm_ime_test.exe";
    if !can_run(SAMPLE) { return; }
    for (setting, script, held) in [("on", "1000 click 140 316\n1900 click 494 644\n2300 click 612 597\n2800 key alt+f4\n30000 quit\n", "entry [hi]"),
                                    ("off", "1000 tap 140 316\n1900 tap 494 644\n2800 key alt+f4\n30000 quit\n", "entry []")] {
        let dir = tempfile::tempdir().expect("tempdir");
        let out = said_in_session(SAMPLE, dir.path(), script, &[("WARPINE_SCREEN_KEYBOARD", setting)], || {});
        assert!(out.contains(&format!("pm_ime_test: {held}")), "{setting}:\n{out}");
    }
}

/// A finger's tap on a field of another program opens it there: that program
/// is asked what it takes once it is active, and the one before has none.
#[test]
fn gui_the_on_screen_keyboard_opens_in_the_program_tapped() {
    const SAMPLE: &str = "samples/pm_ime_test/pm_ime_test.exe";
    if !can_run(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    // The second one's window comes over the first's: moved beside it.
    let script = "4000 drag 200 278 660 278\n4800 tap 140 316\n5700 tap 494 644\n6100 tap 600 316\n7000 tap 612 597\n\
        7500 key alt+f4\n8100 click 240 278\n8600 key alt+f4\n30000 quit\n";
    let mut other = None;
    let out = said_in_session(SAMPLE, dir.path(), script, &[], || {
        std::thread::sleep(Duration::from_millis(500));
        let mut child = spawn_in_session(SAMPLE, &[], dir.path(), &[]);
        other = Some((read_while_it_runs(child.stdout.take()), child));
    });
    let (said, mut child) = other.unwrap();
    let _ = child.kill();
    let _ = child.wait();
    let said = said.join().unwrap();
    assert!(out.contains("pm_ime_test: entry [h]") && said.contains("pm_ime_test: entry [i]"), "{out}\n{said}");
}

/// The fingers of [`gui_pm_touch_test_gets_fingers_as_the_mouse`]: a tap, a
/// double tap, a rest, a rest and a drag, and a drag on the client's own
/// area; a swipe and a tap on the list box; one finger, two, and one along a
/// line on the text; one across the frame's right border; one that rests until the
/// host takes it (no second `WM_CONTEXTMENU`); a tap a little beside the dialog's button.
const TOUCH_STEPS: &str = "1800 tap 224 483\n2600 dbltap 300 500\n3400 hold 224 483 700\n4500 holdswipe 224 483 300 483 200\n\
    5700 swipe 224 483 284 483 200\n6300 swipe 454 293 454 229 200\n6900 tap 454 293\n7500 swipe 224 293 224 229 200\n\
    8100 swipe2 150 293 150 245 200\n8700 swipe 120 293 190 293 200\n9300 swipe 590 483 650 483 200\n9600 holdtaken 224 483 600\n10500 tap 752 412\n30000 quit\n";

/// pm_touch_test (ADR-0240): what a program gets of fingers on the screen,
/// from the desktop server, which tells their gestures apart, and in a
/// program that draws its desktop itself.
#[test]
fn gui_pm_touch_test_gets_fingers_as_the_mouse() {
    for desktop in ["session", "local"] {
        assert_scripted_checks_pass_env("samples/pm_touch_test/pm_touch_test.exe", "pm_touch_test", 15, TOUCH_STEPS, &[("WARPINE_DESKTOP", desktop)]);
    }
}

/// pm_mle_scroll_test (ADR-0148 addendum): an MLE with scroll bars holding
/// the Universal Declaration of Human Rights — the line messages
/// (MLM_QUERYLINECOUNT, MLM_CHARFROMLINE, MLM_LINEFROMCHAR,
/// MLM_QUERYLINELENGTH, MLM_SETFIRSTCHAR / MLM_QUERYFIRSTCHAR) without and
/// with word wrap, WM_VSCROLL to it and MLN_VSCROLL to its owner; then a
/// click on the vertical scroll bar's down arrow (at (540, 583)) moves the
/// view a line and the wheel over the text (at (280, 440)) further, the
/// caret left where it was.
#[test]
fn gui_pm_mle_scroll_test_scrolls_a_long_text() {
    assert_scripted_checks_pass("samples/pm_mle_scroll_test/pm_mle_scroll_test.exe", "pm_mle_scroll_test", 25,
        // The sample posts WM_QUIT itself after its 7th one-second tick,
        // counted from the end of its set-up; the script's quit is only a
        // safety net, late enough for a slow runner's set-up. The wheel's
        // tilt (round six) scrolls the text sideways.
        "1800 click 540 583\n3800 wheel 280 440 -1\n5000 wheel 280 440 0 2\n30000 quit\n");
}

/// pm_mle_scroll_test's window at Article 1: the MLE's text area beside its
/// vertical and above its horizontal scroll bar, which meet at a face-
/// coloured corner.
#[test]
fn gui_mle_scroll_bars_match_golden() {
    check_gui_golden("pm_mle_scroll_bars", "samples/pm_mle_scroll_test/pm_mle_scroll_test.exe",
        "6000 dump {dump}\n6100 quit\n");
}

/// pm_helpart_test (ADR-0146 addendum): a help panel with a fitted
/// picture and a hypergraphic one (`:artlink.`); Tab selects the picture's
/// first link and Enter follows it to the panel "Two".
#[test]
fn gui_pm_helpart_test_follows_a_pictures_link() {
    assert_scripted_checks_pass("samples/pm_helpart_test/pm_helpart_test.exe", "pm_helpart_test", 6,
        "1600 key tab\n1800 key enter\n9000 quit\n");
}

/// pm_helpview_test (ADR-0146 phase 2): the help window's viewer shows
/// WPHELP.HLP's Objects panel; Tab selects its first link and Enter shows
/// Folders, Esc goes back, Tab Tab Enter shows Data files, and a click on
/// that panel's link (at (372, 378), below the menu bar) shows Objects. A timer reads the help
/// window's title once a second. Then a second library's panel (bound as a
/// resource, written to C:) has a launch link to the program itself, whose
/// "launched" mode leaves C:\HVLAUNCH.TXT: Tab, Enter follows it; then
/// Tab, Enter follows its link into WPHELP.HLP (database=, refid=).
#[test]
fn gui_pm_helpview_test_follows_links() {
    assert_scripted_checks_pass("samples/pm_helpview_test/pm_helpview_test.exe", "pm_helpview_test", 13,
        "1500 key tab\n1600 key enter\n2500 key esc\n3500 key tab\n3600 key tab\n3700 key enter\n4400 click 372 378\n\
         5500 key tab\n5700 key enter\n7500 key tab\n7700 key enter\n15000 quit\n");
}

/// The second library's panel: a :font. line in a large Courier, a launch
/// link selected, and a link into WPHELP.HLP; each row as tall as its own
/// tallest face, its runs on one baseline.
#[test]
fn gui_help_viewer_fonts_match_golden() {
    check_gui_golden("pm_helpview_fonts", "samples/pm_helpview_test/pm_helpview_test.exe",
        "5500 key tab\n6200 dump {dump}\n6300 quit\n");
}

/// The Objects panel in the viewer: paragraphs wrapped to the window, the
/// "See also" links underlined in their colour, the first one selected.
#[test]
fn gui_help_viewer_matches_golden() {
    check_gui_golden("pm_helpview", "samples/pm_helpview_test/pm_helpview_test.exe",
        "700 key tab\n900 dump {dump}\n1000 quit\n");
}

/// The help window's menu bar (round nine P8, replacing round six's row):
/// "data" typed into the search field and Services → Search chosen lists
/// the Data files panel as a link, then the Objects panel, whose text
/// holds the word (round eight P5's full-text search); Options → Previous
/// then brings the Objects panel back; Help → Using help shows WPHELP's
/// panel. The pull-downs lie over the viewer, which does not take their
/// clicks.
#[test]
fn gui_help_viewer_searches_and_goes_back() {
    const SEARCH: &str = "700 click 380 525\n900 text data\n1100 click 327 254\n1400 click 330 272\n";
    check_gui_golden("pm_help_search", "samples/pm_helpview_test/pm_helpview_test.exe",
        &format!("{SEARCH}1800 dump {{dump}}\n1900 quit\n"));
    check_gui_golden("pm_help_previous", "samples/pm_helpview_test/pm_helpview_test.exe",
        &format!("{SEARCH}1700 click 390 254\n2000 click 395 272\n2400 dump {{dump}}\n2500 quit\n"));
    check_gui_golden("pm_help_using", "samples/pm_helpview_test/pm_helpview_test.exe",
        "700 click 440 254\n1000 click 450 272\n1400 dump {dump}\n1500 quit\n");
}

/// pm_profile_test: PMSHAPI profiles — PrfWriteProfileString / Data,
/// PrfQueryProfileString / Int / Size / Data with defaults, truncation,
/// enumeration and deletion, PrfOpenProfile / PrfCloseProfile and their
/// PMERR_* codes, PrfQueryProfile and PrfReset (a new user profile made
/// and used, PL_ALTERED posted, back to OS2.INI) — and the HELPMGR calls
/// (help instance, association, help tables, HM_* messages accepted).
/// Drive C: is a temporary directory; the profiles left there are
/// Warpine's text format.
#[test]
fn gui_pm_profile_test_reads_and_writes_profiles() {
    let drive = tempfile::tempdir().expect("tempdir");
    let xdg = drive.path().to_str().unwrap();
    if !assert_scripted_checks_pass_env("samples/pm_profile_test/pm_profile_test.exe",
                                        "pm_profile_test", 101, "5000 quit\n",
                                        &[("XDG_DATA_HOME", xdg)]) {
        return;
    }
    let drive_c = drive.path().join("warpine/drive_c");
    let user = std::fs::read_to_string(drive_c.join("OS2/OS2.INI")).expect("user profile");
    assert!(user.starts_with("; warpine-profile 1\n"), "{user}");
    assert!(user.contains("[\"PrfTest\"]\n\"Greeting\" = \"hello\\0\"\n"), "{user}");
    assert!(user.contains("\"Blob\" = \"\\0\\x01\\x02\\xff\\\"\\0\"\n"), "{user}");
    assert!(!user.contains("PrfTemp"), "the deleted application is gone: {user}");
    let private = std::fs::read_to_string(drive_c.join("PRFTEST.INI")).expect("private profile");
    assert!(private.contains("[\"Private\"]\n\"Key\" = \"private value\\0\""), "{private}");
    // Only the profiles: the temporary files were renamed over them (and
    // the empty TMP folder Warpine makes on drive C, round nine T3).
    let mut names: Vec<_> = std::fs::read_dir(&drive_c).unwrap().flatten()
        .map(|e| e.file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["NEWUSER.INI", "OS2", "PRFTEST.INI", "TMP"]);
    assert_eq!(std::fs::read_dir(drive_c.join("TMP")).map(|d| d.count()).ok(), Some(0), "no temporary file left in TMP");
    let new_user = std::fs::read_to_string(drive_c.join("NEWUSER.INI")).expect("PrfReset's user profile");
    assert!(new_user.contains("[\"NewUser\"]\n\"Key\" = \"new\\0\"\n"), "{new_user}");
}

/// nest_test: a program that starts itself without end stops at the
/// process nesting limit (`inherit::MAX_PROCESS_DEPTH`, 8): the deepest copy
/// gets ERROR_NO_PROC_SLOTS (89) from DosExecPgm, every copy above it
/// reports its child, and the first copy's exit code counts the copies
/// below it. No Warpine process is left running.
#[test]
fn test_nest_test_stops_at_the_nesting_limit() {
    if !kvm_available() || !sample_exists("samples/nest_test/nest_test.exe") { return; }
    let (out, code) = run_sample("samples/nest_test/nest_test.exe", 120);
    assert_eq!(code, 8, "exit code (copies started below the first)\nstdout:\n{out}");
    assert_eq!(out.matches("nest_test: DosExecPgm refused rc=89").count(), 1, "{out}");
    assert_eq!(out.matches("nest_test: child ended with").count(), 8, "{out}");
}

/// Whether `exe` was linked with the start-up code of the Open Watcom
/// snapshots that read the entry stack one slot off (Open Watcom #1649,
/// fixed 2026-08-11): `__OS2Main`'s `mov eax,[ebp+0x10]; mov ebx,[ebp+4];
/// push eax`. Such a program sees no argv and no environment on any system.
fn built_with_shifted_ow_startup(exe: &str) -> bool {
    const SHIFTED_ARGS: [u8; 7] = [0x8B, 0x45, 0x10, 0x8B, 0x5D, 0x04, 0x50];
    std::fs::read(exe).is_ok_and(|b| b.windows(SHIFTED_ARGS.len()).any(|w| w == SHIFTED_ARGS))
}

/// Run an ok/FAIL sample and check that every check passed (its last line is
/// "<name>: done <passed>/<total>" and its exit code the failures).
fn assert_all_checks_pass(sample: &str, env: &[(&str, &str)]) {
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample_args(sample, &[], 60, env);
    assert_eq!(code, 0, "exit code\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    let done = out.lines().find_map(|l| l.split_once(": done ").map(|(_, n)| n.to_owned()))
        .unwrap_or_else(|| panic!("no done line\n{out}"));
    let (passed, total) = done.split_once('/').expect("passed/total");
    assert_eq!(passed, total, "{out}");
}

/// infoseg_test: DosGetInfoSeg's GINFOSEG (time kept current, date, time
/// zone, version) and LINFOSEG (ids), through their selectors.
#[test]
fn test_info_segments() {
    assert_all_checks_pass("samples/infoseg_test/infoseg_test.exe", &[("TZ", "JST-9")]);
}

/// fileattr_test: FILE_READONLY set and cleared by path, by handle and with
/// DosSetFileMode; a read-only file cannot be written or deleted.
#[test]
fn test_file_attributes() {
    assert_all_checks_pass("samples/fileattr_test/fileattr_test.exe", &[]);
}

/// file_rules_test: a file one program has open, asked for by another
/// (ADR-0247 decision 3): sharing modes, deleting, moving, its information;
/// the calls on an open file; the files a child program inherits.
#[test]
fn test_the_file_calls_rules() {
    assert_all_checks_pass("samples/file_rules_test/file_rules_test.exe", &[]);
}

/// A host file whose name the program's codepage lacks: found, read and
/// deleted under its stand-in (ADR-0247 decision 4).
#[test]
fn test_a_host_name_the_program_cannot_write() {
    let sample = "samples/file_rules_test/file_rules_test.exe";
    if !can_run(sample) { return; }
    let data = tempfile::tempdir().expect("tempdir");
    let drive_c = data.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::write(drive_c.join("報告2026.TXT"), "report").unwrap();
    let env = [("XDG_DATA_HOME", data.path().to_str().unwrap()), ("WARPINE_CODEPAGE", "437")];
    let (out, code) = run_sample_args(sample, &["standin"], 30, &env);
    assert!(out.contains("seen as __2026~Z17S.TXT") && out.contains("done 3/3"), "{out}");
    assert_eq!(code, 0, "{out}");
    assert!(!drive_c.join("報告2026.TXT").exists());
}

/// ea_test: extended attributes set by handle (DosSetFileInfo level 2),
/// sizes at level 2, level 3 queries by handle and by path that never write
/// past the FEA2LIST's cbList, DosEnumAttribute by handle and by path,
/// DosOpen's EAOP2 on a new file, DosFindFirst's cbList, and a moved file's
/// EAs, which go with it.
#[test]
fn test_extended_attributes_by_handle_and_path() {
    const SAMPLE: &str = "samples/ea_test/ea_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("ea_test: done 47/47"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// Warpine's built-in help library (ADR-0143): `assets/help/wphelp.hlp` is
/// what the pinned wipfc compiles from `assets/help/wphelp.ipf`, byte for
/// byte, so the embedded file always matches its source.
#[test]
fn wphelp_hlp_matches_its_ipf_source() {
    let watcom = Path::new("vendor/watcom").canonicalize();
    let Ok(watcom) = watcom else { return };
    let wipfc = watcom.join("binl64/wipfc");
    if !wipfc.exists() { return; }
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new("assets/help/wphelp.ipf").canonicalize().unwrap();
    let ok = Command::new(&wipfc).arg("-q").arg(&source).args(["-o", "wphelp.hlp"])
        .current_dir(dir.path()).env("WATCOM", &watcom).env("WIPFC", watcom.join("wipfc"))
        .status().unwrap().success();
    assert!(ok, "wipfc compiled the library");
    let built = std::fs::read(dir.path().join("wphelp.hlp")).unwrap();
    let committed = std::fs::read("assets/help/wphelp.hlp").unwrap();
    assert!(built == committed, "assets/help/wphelp.hlp is stale: run assets/src/help.sh");
}

/// The INF reader (ADR-0132) on a book Open Watcom's wipfc compiles from
/// Warpine's own IPF source: `warpine --inf-toc` lists its title and
/// table of contents, levels and the hidden panel, an extended entry too;
/// `--inf-panel` the panels' formatted text.
#[test]
fn inf_toc_reads_a_book_compiled_by_wipfc() {
    let watcom = Path::new("vendor/watcom").canonicalize();
    let Ok(watcom) = watcom else { return };
    let wipfc = watcom.join("binl64/wipfc");
    if !wipfc.exists() { return; }
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new("tests/ipf/book.ipf").canonicalize().unwrap();
    let ok = Command::new(&wipfc).args(["-q", "-inf"]).arg(&source).args(["-o", "book.inf"])
        .current_dir(dir.path()).env("WATCOM", &watcom).env("WIPFC", watcom.join("wipfc"))
        .status().unwrap().success();
    assert!(ok, "wipfc compiled the book");
    let out = Command::new(warpine()).arg("--inf-toc").arg(dir.path().join("book.inf")).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout),
               "INF 2.2: Warpine Test Book\nIntroduction\n  Details\n  Positioned panel\nHidden panel (hidden)\nFormatting\n");
    // The panels' text, by title and by TOC number.
    let panel = |which: &str| {
        let out = Command::new(warpine()).arg("--inf-panel").arg(dir.path().join("book.inf")).arg(which).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    assert_eq!(panel("details"), (Some(0), "== 1: Details\nA second panel, nested under the first.\n\n".into()));
    assert_eq!(panel("3"), (Some(0), "== 3: Hidden panel\nNot in the contents.\n\n".into()));
    assert!(panel("Introduction").1.contains("Hello from Warpine's own IPF source."));
    assert_eq!(panel("no such panel").0, Some(1));
    // Formatted (ADR-0146): :lm. margins, an :xmp. example's own spacing,
    // a link's text, :hide. text left out.
    assert_eq!(panel("Formatting"), (Some(0), "== 4: Formatting\nPlain, bold and italic words.\n\n    An indented paragraph.\n\
        two  spaces kept\n\nSee the details.\n\nDone.\n\n".into()));
    let junk = dir.path().join("junk.inf");
    std::fs::write(&junk, b"not a help file").unwrap();
    assert_eq!(Command::new(warpine()).arg("--inf-toc").arg(&junk).output().unwrap().status.code(), Some(1));
}

/// The INF reader takes a book's codepage from its NLS table (ADR-0132
/// addendum): wipfc -l ja_JA compiles a Shift-JIS source into a book of
/// codepage 932, whose title and text `--inf-panel` decodes as such.
#[test]
fn inf_panel_reads_the_books_codepage() {
    let Ok(watcom) = Path::new("vendor/watcom").canonicalize() else { return };
    let wipfc = watcom.join("binl64/wipfc");
    if !wipfc.exists() { return; }
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new("tests/ipf/japanese.ipf").canonicalize().unwrap();
    let ok = Command::new(&wipfc).args(["-q", "-i", "-l", "ja_JA"]).arg(&source).args(["-o", "ja.inf"])
        .current_dir(dir.path()).env("WATCOM", &watcom).env("WIPFC", watcom.join("wipfc"))
        .status().unwrap().success();
    assert!(ok, "wipfc compiled the book");
    let out = Command::new(warpine()).arg("--inf-panel").arg(dir.path().join("ja.inf")).arg("0").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "== 0: 日本語\n日本語のヘルプです。\n\n");
}

/// device_test: DosOpen of NUL (also C:\NUL.TXT), CON and KBD$, and of a
/// file name whose seventh byte lies inside a codepage character (code
/// review 2026-12-04: device names failed with ERROR_INVALID_PARAMETER and
/// such a name ended the process).
#[test]
fn test_dos_open_of_devices_and_non_ascii_names() {
    const SAMPLE: &str = "samples/device_test/device_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("device_test: done 17/17"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// search_test: DosFindFirst / DosFindNext return what did not fit the
/// buffer in later calls, honour *phdir (HDIR_SYSTEM reused, numbers reused
/// once closed, no handle kept by a failed search), DosDeleteDir refuses
/// the root and the current directory, and another handle's locked range
/// refuses DosRead / DosWrite (code review 2026-12-04).
#[test]
fn test_searches_directory_removal_and_locked_ranges() {
    const SAMPLE: &str = "samples/search_test/search_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("search_test: done 21/21"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// largefile_test: a sparse file grown past 4 GB, data written and read
/// back past 4 GB, 64-bit sizes at levels 11 / 12 and in FILEFINDBUF3L,
/// FILELOCKL ranges, the DosProtect*L forms (DOSCALLS 981–989), and
/// DosListIOL / DosListIO (990, 996).
#[test]
fn test_large_files() {
    const SAMPLE: &str = "samples/largefile_test/largefile_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("largefile_test: done 49/49"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// datetime_test: dates after 2038 (ADR-0039). The session starts at
/// 2040-03-01 (`WARPINE_CLOCK`) in a fixed zone nine hours east of UTC
/// (`TZ=JST-9`, no daylight saving): DosGetDateTime / QSV_TIME / the C
/// runtime's time() past 2038, DosSetDateTime to 2110 (a child started
/// afterwards inherits it, and one already running sees it: the session's clock), file times up to 2107 and WARPINE.DLL's 64-bit
/// time calls. A second run starts on the host's clock.
#[test]
fn test_dates_after_2038() {
    const SAMPLE: &str = "samples/datetime_test/datetime_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let env = [("TZ", "JST-9"), ("WARPINE_CLOCK", "2040-03-01T12:00:00")];
    let (out, code) = run_sample_args(SAMPLE, &["2040"], 120, &env);
    assert_eq!(code, 0, "exit code\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("datetime_test: timezone=-540"), "minutes west of UTC\n{out}");
    assert!(out.contains("datetime_test: start year from WARPINE_CLOCK: ok"), "{out}");
    assert!(out.contains("datetime_test: child started afterwards sees 2110: ok"), "{out}");
    assert!(out.contains("datetime_test: child running before sees 2110: ok"), "the session's clock\n{out}");
    let done = out.lines().find(|l| l.starts_with("datetime_test: done ")).expect("done line");
    let (passed, total) = done["datetime_test: done ".len()..].split_once('/').unwrap();
    assert_eq!(passed, total, "{out}");

    let (out, code) = run_sample_args(SAMPLE, &[], 120, &[("TZ", "JST-9")]);
    assert_eq!(code, 0, "host clock\n{out}");
    assert!(out.contains("datetime_test: done ") && !out.contains("FAIL"), "{out}");
}

/// Warpine's own options end at the program's path (code review
/// 2026-12-03): "--gdb 4444" after it are the program's arguments, not a
/// request for a debugger port, so the program runs at once and sees them.
#[test]
fn options_after_the_program_are_its_arguments() {
    const SAMPLE: &str = "samples/argv_test/argv_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) || built_with_shifted_ow_startup(SAMPLE) { return; }
    let (out, code) = run_sample_args(SAMPLE, &["alpha", "--gdb", "4444"], 120, &[]);
    assert_eq!(code, 0, "exit code\n{out}");
    for line in ["argv_test: parent argv[2]=--gdb", "argv_test: parent argv[3]=4444"] {
        assert!(out.contains(line), "missing {line:?}\n{out}");
    }
}

/// argv_test, started with arguments: the C runtime's argc / argv and
/// environment come from the entry stack ([esp+12] environment, [esp+16]
/// command line) in the first process and in its DosExecPgm children; every
/// process of the session has its own id, which its parent also uses
/// (EXEC_ASYNC's result, DosWaitChild, DosKillProcess) and which its
/// children see as `pib_ulppid`.
#[test]
fn test_argv_and_process_ids() {
    const SAMPLE: &str = "samples/argv_test/argv_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    if built_with_shifted_ow_startup(SAMPLE) {
        eprintln!("skipped: {SAMPLE} was built with an Open Watcom snapshot older than 2026-08-11 \
                   (#1649); rebuild it with a newer one (vendor/setup_watcom.sh --refresh)");
        return;
    }
    let (out, code) = run_sample_args(SAMPLE, &["alpha", "beta", "gamma"], 120, &[]);
    assert_eq!(code, 0, "exit code\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("argv_test: done, 0 failed"), "{out}");
    for line in ["argv_test: parent argv[1]=alpha", "argv_test: parent argv[3]=gamma",
                 "argv_test: child argv[1]=child", "argv_test: child argv[5]=three",
                 "argv_test: childsync argv[3]=x", "argv_test: grandchild argv[1]=grandchild",
                 "argv_test: ok child environment from DosExecPgm",
                 "argv_test: parent argv[0]=C:\\ARGV_TEST.EXE"] {
        assert!(out.contains(line), "missing {line:?}\n{out}");
    }
    // "argv_test: <who> pid=<pid> ppid=<ppid> argc=<n>"
    let ids: std::collections::HashMap<&str, (u32, u32)> = out.lines().filter_map(|l| {
        let rest = l.strip_prefix("argv_test: ")?;
        let (who, rest) = rest.split_once(" pid=")?;
        let (pid, rest) = rest.split_once(" ppid=")?;
        let (ppid, _) = rest.split_once(' ')?;
        Some((who, (pid.parse().ok()?, ppid.parse().ok()?)))
    }).collect();
    assert_eq!(ids.len(), 4, "{out}");
    let (parent, child, sync, grand) = (ids["parent"], ids["child"], ids["childsync"], ids["grandchild"]);
    assert_eq!(parent, (42, 0), "the first process of a session");
    assert_eq!(child.1, parent.0);
    assert_eq!(sync.1, parent.0);
    assert_eq!(grand.1, sync.0, "a grandchild's parent is the child that started it");
    let mut pids = vec![parent.0, child.0, sync.0, grand.0];
    pids.sort_unstable();
    pids.dedup();
    assert_eq!(pids.len(), 4, "process ids are unique in the session: {ids:?}");
    assert!(out.contains(&format!("child's own pid is the one DosExecPgm returned ({}, exit {})",
                                  child.0, child.0 & 0xFF)), "{out}");
}

/// threads_limit_test with `THREADS=70` in drive C's CONFIG.SYS: the limit
/// covers the whole session — DosCreateThread fails with
/// ERROR_MAX_THRDS_REACHED (164) after 69 threads besides thread 1, a child
/// running beside 10 threads of its parent gets 59, DosExecPgm fails with
/// ERROR_NO_PROC_SLOTS (89) when no slot is left, and the slots of ended
/// threads and processes come back. No Warpine process or accounting
/// record is left.
#[test]
fn test_threads_limit_from_config_sys() {
    const SAMPLE: &str = "samples/threads_limit_test/threads_limit_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let drive_c = data.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    let config = b"REM THREADS=500\r\nthreads = 300\r\nTHREADS=70\r\n";
    std::fs::write(drive_c.join("CONFIG.SYS"), config).unwrap();
    let (out, code) = run_sample_env(SAMPLE, 120, &[
        ("XDG_DATA_HOME", data.path().to_str().unwrap()),
        ("XDG_RUNTIME_DIR", run.path().to_str().unwrap()),
    ]);
    assert_eq!(code, 0, "stdout:\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    for line in ["ok DosCreateThread at the limit rc=164", "ok created threads=69",
                 "ok child created threads=59", "ok children started=2",
                 "ok DosExecPgm without a slot rc=89",
                 "ok synchronous DosExecPgm without a slot rc=89",
                 "ok child after the slots came back result=7", "ok created again threads=69"] {
        assert!(out.contains(line), "missing {line:?}:\n{out}");
    }
    // CONFIG.SYS is only read; the session directory is gone.
    assert_eq!(std::fs::read(drive_c.join("CONFIG.SYS")).unwrap(), config);
    // (The login's services directory stays until the logout.)
    let left: Vec<_> = std::fs::read_dir(run.path()).unwrap().flatten().map(|e| e.path())
        .filter(|p| !is_the_logins_empty_services_folder(p)).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// `WARPINE_THREADS` overrides CONFIG.SYS (and is clamped to 64 … 4095).
#[test]
fn test_threads_limit_from_the_environment() {
    const SAMPLE: &str = "samples/threads_limit_test/threads_limit_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let run = tempfile::tempdir().unwrap();
    let (out, code) = run_sample_env(SAMPLE, 120, &[
        ("WARPINE_THREADS", "66"),
        ("XDG_RUNTIME_DIR", run.path().to_str().unwrap()),
    ]);
    assert_eq!(code, 0, "stdout:\n{out}");
    assert!(out.contains("ok created threads=65"), "{out}");
    assert!(out.contains("ok child created threads=55"), "{out}");
    let (out, _) = run_sample_env(SAMPLE, 120, &[
        ("WARPINE_THREADS", "5"),
        ("XDG_RUNTIME_DIR", run.path().to_str().unwrap()),
    ]);
    assert!(out.contains("ok created threads=63"), "clamped to 64:\n{out}");
}

/// nx_test: execute protection (ADR-0131). Code copied into read-write
/// memory, onto the stack or into a data object traps with
/// XCPT_ACCESS_VIOLATION / XCPT_EXECUTE_ACCESS at its address; with
/// PAG_EXECUTE (DosAllocMem or DosSetMem) it runs, and losing it traps
/// again. With WARPINE_NX=off every copy runs.
#[test]
fn test_no_execute_memory() {
    const SAMPLE: &str = "samples/nx_test/nx_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("nx_test: done 24/24"), "{out}");
    assert_eq!(code, 0, "{out}");
    let (out, code) = run_sample_args(SAMPLE, &["off"], 60, &[("WARPINE_NX", "off")]);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("nx_test: done 16/16"), "WARPINE_NX=off: every copy runs\n{out}");
    assert_eq!(code, 0, "{out}");
    // A permissions file's `execute-protection = false` (ADR-0211 decision
    // 6) does the same for the one program it lies beside; with `true`,
    // or for a program without the file, the protection holds.
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("nx_test.exe");
    std::fs::copy(sample_path(SAMPLE), &copy).unwrap();
    for (line, mode, done) in [("execute-protection = false", "off", "nx_test: done 16/16"),
                               ("execute-protection = true", "", "nx_test: done 24/24")] {
        std::fs::write(dir.path().join("nx_test.permissions"), format!("[permissions]\n{line}\n")).unwrap();
        let args: &[&str] = if mode.is_empty() { &[] } else { &[mode] };
        let (out, code) = run_sample_args(copy.to_str().unwrap(), args, 60, &[]);
        assert!(!out.contains("FAIL") && out.contains(done), "{line}:\n{out}");
        assert_eq!(code, 0, "{line}:\n{out}");
    }
}

/// threads_limit_test's `cap` mode (ADR-0115 2026-12-08 addendum): one
/// process gets 1200 threads, thread 1 and 1199 more, past the old caps of
/// the paging arena (751) and the PDPT area (1024), each on its own paging
/// block, until the session's `THREADS=1200` stops it with
/// ERROR_MAX_THRDS_REACHED (164); ended threads give their blocks back, so
/// a second round gets as many. (A process's own cap, 4096 blocks, is
/// checked by `paging.rs` and `session_threads.rs`: reaching it would take
/// more host threads than the test's scope allows.)
#[test]
fn a_process_gets_more_threads_than_the_old_caps() {
    const SAMPLE: &str = "samples/threads_limit_test/threads_limit_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let run = tempfile::tempdir().unwrap();
    let (out, code) = run_sample_args(SAMPLE, &["cap"], 240, &[
        ("WARPINE_THREADS", "1200"),
        ("XDG_RUNTIME_DIR", run.path().to_str().unwrap()),
    ]);
    // A kernel allowing fewer vCPUs a VM ends the round sooner, with the
    // same code: then only the code is checked.
    let max_vcpus = kvm_max_vcpus();
    assert_eq!(code, 0, "stdout:\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(out.matches("ok process cap rc=164").count(), 2, "{out}");
    if max_vcpus.is_none_or(|m| m >= 1200) {
        assert_eq!(out.matches("ok process cap: created threads=1199").count(), 2, "{out}");
    }
}

/// `KVM_CAP_MAX_VCPUS` of this machine's KVM, if it can be asked.
fn kvm_max_vcpus() -> Option<u32> {
    use std::os::fd::AsRawFd;
    const KVM_CHECK_EXTENSION: libc::c_ulong = 0xAE03;
    const KVM_CAP_MAX_VCPUS: libc::c_int = 66;
    let kvm = std::fs::File::open("/dev/kvm").ok()?;
    // SAFETY: KVM_CHECK_EXTENSION on an open /dev/kvm takes an integer.
    let n = unsafe { libc::ioctl(kvm.as_raw_fd(), KVM_CHECK_EXTENSION, KVM_CAP_MAX_VCPUS) };
    (n > 0).then_some(n as u32)
}

/// A process joining a session whose threads are all in use ends with
/// ERROR_NO_PROC_SLOTS (89) before running guest code; a record of a dead
/// process does not count.
#[test]
fn test_threads_limit_refuses_a_process_without_a_slot() {
    use std::os::unix::fs::PermissionsExt;
    if !can_run("samples/hello/hello.exe") { return; }
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("s");
    std::fs::create_dir(&session).unwrap();
    std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o700)).unwrap();
    // This test process, holding every slot.
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let start = stat[stat.rfind(')').unwrap() + 1..].split_whitespace().nth(19).unwrap().to_string();
    let me = std::process::id();
    let record = session.join(format!("p-{me}"));
    std::fs::write(&record, format!("{me} {start} 4095 1\n")).unwrap();
    let dir_s = session.to_str().unwrap();
    let (out, code) = run_sample_env("samples/hello/hello.exe", 30, &[("WARPINE_THREAD_DIR", dir_s)]);
    assert_eq!(code, 89, "stdout:\n{out}");
    assert!(!out.contains("Hello"), "{out}");
    // The same record with another start time is a dead process.
    std::fs::write(&record, format!("{me} 1 4095 1\n")).unwrap();
    let (out, code) = run_sample_env("samples/hello/hello.exe", 30, &[("WARPINE_THREAD_DIR", dir_s)]);
    assert_eq!(code, 0, "stdout:\n{out}");
    assert!(out.contains("Hello"), "{out}");
    assert!(!record.exists(), "the stale record is removed");
}

/// pm_startchild_test (round seven P6): WinStartApp's pszIcon becomes the
/// started copy's first frame's icon (WM_QUERYICON), and of two copies a
/// host started, the one started with SAF_STARTCHILDAPP ends with the host
/// (its named pipe closes) while the other runs on — checked by the guest.
#[test]
fn gui_pm_startchild_test_icons_and_ends_child_applications() {
    assert_scripted_checks_pass("samples/pm_startchild_test/pm_startchild_test.exe", "pm_startchild_test",
                                9, "60000 quit\n");
}

/// The host processes below `pid` (its children, theirs …).
fn descendants(pid: u32) -> Vec<u32> {
    let mut found = Vec::new();
    let mut todo = vec![pid];
    while let Some(p) = todo.pop() {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{p}/task")) else { continue };
        for task in tasks.flatten() {
            let kids = std::fs::read_to_string(task.path().join("children")).unwrap_or_default();
            for kid in kids.split_whitespace().filter_map(|k| k.parse::<u32>().ok()) {
                if !found.contains(&kid) { found.push(kid); todo.push(kid); }
            }
        }
    }
    found
}

/// pm_startchild_test's `killhost` copy (round eight R7): a starter killed
/// by SIGKILL, so never reaching its normal end, still takes its
/// SAF_STARTCHILDAPP application with it, and that one's own child
/// application too.
#[test]
fn gui_a_killed_starter_takes_its_child_applications_with_it() {
    use std::io::BufRead;
    let sample = "samples/pm_startchild_test/pm_startchild_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut host = Command::new("timeout").arg("60").arg(warpine()).arg(sample_path(sample)).arg("killhost")
        .env("WARPINE_HEADLESS", "1").env("WARPINE_DESKTOP", "local")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().expect("run warpine");
    let mut lines = std::io::BufReader::new(host.stdout.take().unwrap()).lines();
    let ready = lines.any(|l| l.is_ok_and(|l| l.contains("pm_startchild_test: killhost ready")));
    // `timeout` runs warpine as its one child.
    let starter = descendants(host.id()).first().copied();
    // Not the session's package starter it started (ADR-0200), which ends
    // on its own once nothing holds it.
    let apps: Vec<u32> = starter.map(descendants).unwrap_or_default().into_iter()
        .filter(|p| !std::fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| c.windows(17).any(|w| w == b"--package-starter")))
        .collect();
    if let Some(p) = starter {
        // SAFETY: kill(2) on the warpine process this test started.
        unsafe { libc::kill(p as i32, libc::SIGKILL) };
    }
    let ended: Vec<bool> = apps.iter().map(|&p| process_ends_within(p as i32, Duration::from_secs(5))).collect();
    for &p in &apps {
        // SAFETY: as above, the processes it started (left over on failure).
        unsafe { libc::kill(p as i32, libc::SIGKILL) };
    }
    let _ = host.kill();
    let _ = host.wait();
    assert!(ready, "the starter's two copies opened their pipes");
    assert!(apps.len() >= 2, "the child application and its own: {apps:?}");
    assert!(ended.iter().all(|&e| e), "every child application ended with its killed starter: {apps:?} {ended:?}");
}

/// pm_switch_dde_test: the switch list (FCF_TASKLIST entry, WinAddSwitchEntry
/// … WinSwitchToProgram, the entry gone with its frame), atom tables
/// (string and integer atoms, usage counts, the system table), a DDE
/// conversation between two frames of the process (initiate / respond,
/// request → data, execute → ack, terminate), WinStartApp of a second copy
/// of the program (parameters, environment, swpInitial and pszTitle on its
/// first frame, WM_APPTERMINATENOTIFY with its
/// return code), WinTerminateApp of a sleeping copy, and the MSG.DLL calls
/// (DosInsertMessage, DosPutMessage, DosGetMessage, DosQueryMessageCP) —
/// checked by the guest itself.
#[test]
fn gui_pm_switch_dde_test_checks_switch_list_atoms_dde_and_start_app() {
    assert_scripted_checks_pass("samples/pm_switch_dde_test/pm_switch_dde_test.exe", "pm_switch_dde_test",
                                107, "20000 quit\n");
}

/// pm_window_test: WinIsWindowVisible (the window and all its parents),
/// WinQueryWindowTextLength, WinSetParent (to another window, the desktop
/// and back; not under a descendant), WinSetOwner, and WinQueryWindowPtr /
/// WinSetWindowPtr (application words shared with WinQueryWindowULong,
/// QWP_PFNWP, the cbWindowData bound).
#[test]
fn gui_pm_window_test_checks_the_window_tree_calls() {
    assert_sample_checks_pass("samples/pm_window_test/pm_window_test.exe", "pm_window_test", 36);
}

/// pm_frame_accel_test: frame scroll bars from FCF_VERTSCROLL and
/// WinCreateFrameControls (on a WC_FRAME window with an FID_CLIENT
/// client), WinCalcFrameRect, WM_QUERYFRAMECTLCOUNT / WM_FORMATFRAME /
/// WM_CALCFRAMERECT, WinCreateAccelTable / WinCopyAccelTable /
/// WinQueryAccelTable / WinDestroyAccelTable, WinLoadMessage /
/// WinLoadString from wrc bundles, WinQueryVersion, WinFlashWindow,
/// WinSetWindowBits, WinSetMultWindowPos and WinSetDlgItemShort /
/// WinQueryDlgItemShort.
#[test]
fn gui_pm_frame_accel_test_checks_frames_accelerators_and_window_calls() {
    assert_sample_checks_pass("samples/pm_frame_accel_test/pm_frame_accel_test.exe", "pm_frame_accel_test", 72);
}

/// pm_query_test: window lookups (WinMapWindowPoints, WinWindowFromPoint,
/// WinIsChild, WinMultWindowFromIDs, WinEnumDlgItem, WinQueryClassName /
/// WinQueryClassInfo …), system colours (WinSetSysColors changes the title
/// bar and SYSCLR_WINDOW, WM_SYSCOLORCHANGE arrives) and input state: a
/// Shift+click in the client (frame at (100, 100), 500×400: screen
/// (400, 600) is client (298, 67), away from the buttons) and Shift+F5 —
/// WinGetKeyState as of the message being processed, WinQueryMsgPos at the
/// click, WinGetPhysKeyState of the Shift key after its second release;
/// Caps Lock on in the host's modifiers, so VK_CAPSLOCK is toggled.
#[test]
fn gui_pm_query_test_checks_lookups_input_state_and_system_colours() {
    let steps = "1000 caps+shift+click 400 600\n1500 key shift+f5\n6000 quit\n";
    assert_scripted_checks_pass("samples/pm_query_test/pm_query_test.exe", "pm_query_test", 85, steps);
}

/// pm_pointer_test: system pointer handles and copies, WinSetPointer /
/// WinQueryPointer (NULLHANDLE removes the pointer), the WinShowPointer
/// display level, WinLoadPointer from RT_POINTER resources (a
/// black-and-white pointer and a bitmap array written by make_ptr.py),
/// WinDestroyPointer, the arrow (or a sizing arrow over a frame's sizing
/// border) set by WinDefWindowProc on WM_MOUSEMOVE, and the pointers of
/// controls: the I-beam over an entry field, the arrow over a button, and
/// the owner's answer to WM_CONTROLPOINTER. The host cursor follows; the dummy video driver has none,
/// which the program must not notice.
#[test]
fn gui_pm_pointer_test_sets_and_loads_pointers() {
    assert_sample_checks_pass("samples/pm_pointer_test/pm_pointer_test.exe", "pm_pointer_test", 57);
}

/// pm_typeahead_test: keyboard input is routed when the program reads it.
/// The client is busy for 600 ms after 'n' and then focuses the first entry
/// field; "ab" typed meanwhile goes there, and "cd" typed after a click on
/// the second entry field (client (20, 330, 200, 24): desktop y 161–185)
/// goes to that one. The sample also checks the order of a queue: posted
/// messages, then WM_PAINT, then WM_TIMER.
#[test]
fn gui_pm_typeahead_test_routes_keys_when_they_are_read() {
    let steps = "1000 text n\n1100 text ab\n1300 click 120 173\n1400 text cd\n6000 quit\n";
    assert_scripted_checks_pass("samples/pm_typeahead_test/pm_typeahead_test.exe", "pm_typeahead_test", 5, steps);
}

/// pm_inputorder_test: pointer input is routed when the program reads it
/// (ADR-0051). Frame A (desktop x 40–340) is active, frame B (x 400–700)
/// beside it, both at PM y 400–600 (script y 168–367). While the program is
/// busy, 'a', a click on B's client and 'b' arrive: 'a' goes to A, B is
/// activated when the click is read, before it, and 'b' goes to B. Then a
/// click at the same point and 'c' wait while the program swaps the frames:
/// the click goes to A, now under the pointer, and activates it.
#[test]
fn gui_pm_inputorder_test_routes_clicks_when_they_are_read() {
    let steps = "1500 text a\n1600 click 550 287\n1700 text b\n4500 click 550 287\n4600 text c\n14000 quit\n";
    assert_scripted_checks_pass("samples/pm_inputorder_test/pm_inputorder_test.exe", "pm_inputorder_test", 3, steps);
}

/// pm_utf8_test (ADR-0184 step 5): with `WARPINE_CODEPAGE=1208` a PM
/// program's queue starts in codepage 1208, which `WinQueryCpList` lists;
/// window text is UTF-8 both ways; 日é typed into an entry field comes as a
/// WM_CHAR a UTF-8 byte and reads back whole.
#[test]
fn gui_pm_utf8_test_types_utf8_into_an_entry_field() {
    let steps = "2000 text 日é\n12000 quit\n";
    assert_scripted_checks_pass_env("samples/pm_utf8_test/pm_utf8_test.exe", "pm_utf8_test", 6, steps,
                                    &[("WARPINE_CODEPAGE", "1208")]);
}

/// pm_twoproc_test: two PM programs — a parent and the child it starts —
/// on the one desktop of the session's desktop server (ADR-0052). Frame A
/// (the parent, desktop x 40–340) and frame B (the child, x 400–700) at PM
/// y 400–600 (script y 168–367). A click on A, then 'w' (A stays busy 2 s),
/// 'x', a click on B and 'y': B gets the click and 'y' only after A has read
/// 'x'. A click on A and 'z' take activation back; 'q' ends both.
#[test]
fn gui_pm_twoproc_test_shares_one_desktop_with_input_in_order() {
    let steps = "3000 click 190 287\n3300 text w\n3500 text x\n3700 click 550 287\n3900 text y\n\
                 6500 click 190 287\n6700 text z\n7300 text q\n15000 quit\n";
    assert_scripted_checks_pass("samples/pm_twoproc_test/pm_twoproc_test.exe", "pm_twoproc_test", 6, steps);
}

/// pm_twoproc_test sysmodal (round six): while program A's MB_SYSTEMMODAL
/// box shows, the desktop server gives A the session's input: a click on
/// program B is dropped, Enter ends A's box; then B takes clicks again.
#[test]
fn gui_a_system_modal_box_holds_other_programs_input() {
    let sample = "samples/pm_twoproc_test/pm_twoproc_test.exe";
    if !can_run(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    std::fs::write(&script, "4500 click 550 287\n5200 key enter\n6500 click 550 287\n7200 click 190 287\n7800 text q\n15000 quit\n").unwrap();
    let out = run_gui_script_args(sample, &["sysmodal"], &script, true, &[]);
    let checks: Vec<&str> = out.lines().filter(|l| l.starts_with("pm_twoproc_test: ") && !l.contains(": done ")).collect();
    assert!(checks.len() >= 2, "every check reported:\n{out}");
    let failed: Vec<&&str> = checks.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(failed.is_empty(), "failed checks: {failed:#?}\n{out}");
    assert!(out.contains(&format!("pm_twoproc_test: done {n}/{n}", n = checks.len())), "{out}");
}

/// pm_twoproc_test's desktop with both programs' frames: A active (its
/// title bar purple), B inactive.
#[test]
fn gui_pm_twoproc_test_matches_golden() {
    check_gui_golden("pm_twoproc_test", "samples/pm_twoproc_test/pm_twoproc_test.exe",
        "3000 click 550 287\n3300 click 190 287\n4000 dump {dump}\n4100 quit\n");
}

/// pm_ends_test (ADR-0249): the mouse capture goes with its window or
/// thread, and a thread's (HWND_THREADCAPTURE) gets messages for no window;
/// a thread that ends unlocks what WinLockWindowUpdate locked; a dialog
/// without a template fails instead of leaving its owner disabled; WM_QUIT
/// ends a message box and WinGetDlgMsg and is there again for the program's
/// loop. The script moves the pointer over the window.
#[test]
fn gui_pm_ends_test_nothing_waits_for_what_has_ended() {
    let moves: String = (0..8).map(|i| format!("{} glide {} 300 {} 340 400\n", 1500 + 1000 * i, 200 + 60 * (i % 2), 260 - 60 * (i % 2))).collect();
    assert_scripted_checks_pass("samples/pm_ends_test/pm_ends_test.exe", "pm_ends_test", 34, &format!("{moves}20000 quit\n"));
}

/// pm_send_test (ADR-0249): a window's procedure runs on its own thread,
/// whoever sends; threads that send to each other both go on; the three
/// PM semaphore waits run sent messages and wait on; a thread that ends
/// answers its waiting senders; WinDefWindowProc's message to the owner
/// goes there with a send hook set.
#[test]
fn gui_pm_send_test_runs_messages_on_the_windows_thread() {
    assert_scripted_checks_pass("samples/pm_send_test/pm_send_test.exe", "pm_send_test", 55, "30000 quit\n");
}

/// pm_over_test (ADR-0249): what is hidden or destroyed is painted over,
/// and clipping keeps windows out of each other.
#[test]
fn gui_pm_over_test_paints_over_what_is_gone() {
    assert_scripted_checks_pass("samples/pm_over_test/pm_over_test.exe", "pm_over_test", 27, "15000 quit\n");
}

/// pm_place_test (ADR-0249): what windows are asked before they are placed
/// and told before the call returns, and what stays of their picture.
#[test]
fn gui_pm_place_test_asks_and_tells_the_windows() {
    assert_scripted_checks_pass("samples/pm_place_test/pm_place_test.exe", "pm_place_test", 44, "15000 quit\n");
}

/// pm_asked_test (ADR-0249): what PM's windows answer about themselves, and
/// the arrow keys from the menu bar to the system menu and back.
#[test]
fn gui_pm_asked_test_asks_the_windows() {
    assert_scripted_checks_pass("samples/pm_asked_test/pm_asked_test.exe", "pm_asked_test", 46, ASKED_STEPS);
}

/// The keys of pm_asked_test.
pub(crate) const ASKED_STEPS: &str = "1500 key f10\n1700 key left\n2000 key right\n2300 key enter\n\
    2700 key f10\n2900 key right\n3100 key right\n3400 key left\n3700 key enter\n9000 quit\n";

/// pm_fields_test (ADR-0249): list boxes that scroll sideways, overtyping,
/// the characters an entry field takes, what an MLE asks its owner and can
/// undo, the styles of scroll bars and spin buttons.
#[test]
fn gui_pm_fields_test_tells_and_takes() {
    assert_sample_checks_pass("samples/pm_fields_test/pm_fields_test.exe", "pm_fields_test", 45);
}

/// pm_journal_test (ADR-0249): what WinGetPhysKeyState and
/// WinQueryQueueStatus tell is recorded and played, and the buttons of the
/// mouse are mapped.
#[test]
fn gui_pm_journal_test_records_and_plays_more_than_input() {
    assert_sample_checks_pass("samples/pm_journal_test/pm_journal_test.exe", "pm_journal_test", 20);
}

/// pm_class_test (ADR-0249): classes and dialogs without a procedure, class
/// and window styles, the commands a frame looks beyond itself for, and the
/// messages only programs send.
#[test]
fn gui_pm_class_test_registers_classes_and_looks_beyond_a_frame() {
    assert_scripted_checks_pass("samples/pm_class_test/pm_class_test.exe", "pm_class_test", 46, "15000 quit\n");
}

/// pm_ctlcolor_test (ADR-0249): the colours of controls, for the application
/// and globally, and WM_CTLCOLORCHANGE.
#[test]
fn gui_pm_ctlcolor_test_sets_the_colours_of_controls() {
    assert_scripted_checks_pass("samples/pm_ctlcolor_test/pm_ctlcolor_test.exe", "pm_ctlcolor_test", 28, "15000 quit\n");
}

/// pm_notice_test (ADR-0249): a control's owner hears WM_CONTROL before the
/// call that caused it returns, whichever thread made it.
#[test]
fn gui_pm_notice_test_hears_controls_at_once() {
    assert_scripted_checks_pass("samples/pm_notice_test/pm_notice_test.exe", "pm_notice_test", 16, "9000 quit\n");
}

/// pm_ctls_test (ADR-0249): what the messages of buttons, entry fields,
/// list and combination boxes, MLEs, spin buttons and scroll bars answer.
#[test]
fn gui_pm_ctls_test_answers_as_the_pages_say() {
    assert_scripted_checks_pass("samples/pm_ctls_test/pm_ctls_test.exe", "pm_ctls_test", 62, "15000 quit\n");
}

/// pm_dlgloop_test (ADR-0249): when a dialog is seen, whose window it
/// disables, how its loop ends, and what its default procedure does.
#[test]
fn gui_pm_dlgloop_test_shows_and_ends_dialogs() {
    assert_scripted_checks_pass("samples/pm_dlgloop_test/pm_dlgloop_test.exe", "pm_dlgloop_test", 55, "9000 quit\n");
}

/// pm_menus_test's steps: a click on Go, on the disabled Off, on Fill and
/// its row; Alt+G; Alt+F and Enter; File clicked, Down and Enter; File
/// again, which the program closes; a pop-up menu, which it works itself.
const MENUS_STEPS: &str = "1000 click 82 62\n1300 click 116 62\n1600 click 51 62\n2000 click 60 84\n\
    2400 key alt+g\n2800 key alt+f\n3100 key enter\n3500 click 150 62\n3800 key down\n4000 key enter\n\
    4400 click 150 62\n5200 rclick 300 300\n6600 key alt+f4\n9000 quit\n";

/// pm_menus_test (ADR-0249): menus a program builds from the top down, and
/// works with the pointer, the keys and MM_* messages.
#[test]
fn gui_pm_menus_test_builds_and_works_menus() {
    assert_scripted_checks_pass("samples/pm_menus_test/pm_menus_test.exe", "pm_menus_test", 61, MENUS_STEPS);
}

/// What the test clicks and types for pm_menulook_test.
const MENULOOK_STEPS: &str = "1000 key f10\n1200 key down\n1400 key right\n1600 key down\n1800 key enter\n\
    2200 key alt+f\n2400 key end\n2600 key enter\n3000 key alt+f\n3300 text x\n\
    3800 click 135 66\n4400 rclick 400 160\n4900 key down\n5100 key right\n5300 key enter\n\
    6000 click 200 300\n6800 rclick 380 256\n7200 key end\n7400 key enter\n8200 key alt+f4\n10000 quit\n";

/// pm_menulook_test (ADR-0249): pictures, columns, buttons and the owner's
/// drawing in menus; the place of a container's selected icons; the page
/// list of a notebook.
#[test]
fn gui_pm_menulook_test_lays_out_and_draws_menus() {
    assert_scripted_checks_pass("samples/pm_menulook_test/pm_menulook_test.exe", "pm_menulook_test", 29, MENULOOK_STEPS);
}

/// The menus of pm_menulook_test: the bar's two rows, and File open.
#[test]
fn gui_pm_menulook_test_matches_golden() {
    check_gui_golden("pm_menulook_test", "samples/pm_menulook_test/pm_menulook_test.exe",
        "1000 key f10\n1200 key down\n2000 dump {dump}\n2200 quit\n");
}

/// Its pop-up menu, the owner's item lit.
#[test]
fn gui_pm_menulook_popup_matches_golden() {
    check_gui_golden("pm_menulook_popup", "samples/pm_menulook_test/pm_menulook_test.exe",
        "1000 rclick 400 160\n1500 key down\n1700 key right\n2500 dump {dump}\n2700 quit\n");
}

/// pm_boxes_test (ADR-0249): what message boxes and the standard dialogs
/// tell the program, and the program them.
#[test]
fn gui_pm_boxes_test_hears_what_boxes_tell() {
    assert_scripted_checks_pass("samples/pm_boxes_test/pm_boxes_test.exe", "pm_boxes_test", 29, "15000 quit\n");
}

/// pm_sysbitmap_test (ADR-0249): the system's bitmaps, the window behind a
/// device context, what pointers are made of, and the lock on the visible
/// regions.
#[test]
fn gui_pm_sysbitmap_test_gives_the_systems_pictures() {
    assert_scripted_checks_pass("samples/pm_sysbitmap_test/pm_sysbitmap_test.exe", "pm_sysbitmap_test", 34, "4000 quit\n");
}

/// Every one of the system's bitmaps, and two of its pointers, drawn in
/// the window.
#[test]
fn gui_pm_sysbitmap_test_matches_golden() {
    check_gui_golden("pm_sysbitmap_test", "samples/pm_sysbitmap_test/pm_sysbitmap_test.exe",
        "3500 dump {dump}\n3600 quit\n");
}

/// pm_clipshare_test (ADR-0249): the clipboard is the session's: every
/// format reaches every program, promised data is asked for, opening waits,
/// and what a program promised is there after its end.
#[test]
fn gui_pm_clipshare_test_gives_every_format_to_every_program() {
    assert_scripted_checks_pass("samples/pm_clipshare_test/pm_clipshare_test.exe", "pm_clipshare_test", 40, "30000 quit\n");
}

/// A package's program has the clipboard only while it is active
/// (ADR-0249): the text of a program outside it is there, gone once that
/// program is active, and there again.
#[test]
fn gui_a_package_reads_the_clipboard_only_while_it_is_active() {
    use std::io::{BufRead, BufReader};
    let sample = "samples/pm_clipshare_test/pm_clipshare_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(sample_path(sample), pkg.join("PM.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.looker\"\nname = \"Looker\"\nversion = \"1\"\n\
        program = \"PM.EXE\"\n").unwrap();
    let wap = dir.path().join("LOOKER.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let script = dir.path().join("s.script");
    // The holder's client, then the looker's, again and again: the package
    // may take its time to start.
    let clicks: String = (2..20).map(|i| format!("{} click {} 330\n", i * 1000, if i % 2 == 0 { 550 } else { 150 })).collect();
    std::fs::write(&script, clicks + "21000 quit\n").unwrap();
    let mut holder = spawn_in_session(sample, &["holder"], dir.path(), &[("WARPINE_GUI_SCRIPT", script.to_str().unwrap())]);
    let mut said = String::new();
    BufReader::new(holder.stdout.take().unwrap()).read_line(&mut said).unwrap();
    let mut looker = spawn_in_session(wap.to_str().unwrap(), &["looker"], dir.path(), &[]);
    let lines: Vec<String> = BufReader::new(looker.stdout.take().unwrap()).lines().map_while(Result::ok).collect();
    for c in [&mut holder, &mut looker] { let _ = c.kill(); let _ = c.wait(); }
    let (reads, nothing) = ("pm_clipshare_test: looker reads", "pm_clipshare_test: looker has nothing");
    assert!(said.contains("holder ready") && lines.len() >= 3, "{said}{lines:?}");
    // (A click between its two looks at the clipboard refuses one of them.)
    let clear: Vec<&str> = lines.iter().map(|l| l.trim_end()).filter(|l| *l == reads || *l == nothing).collect();
    assert!(clear.windows(3).any(|w| w == [reads, nothing, reads]), "{lines:?}");
}

/// pm_newwin_test (ADR-0249): how windows and standard windows are made and
/// go, what a frame passes to its client, WM_ENABLE and the desktop's place.
#[test]
fn gui_pm_newwin_test_makes_windows_and_frames() {
    assert_scripted_checks_pass("samples/pm_newwin_test/pm_newwin_test.exe", "pm_newwin_test", 48, "15000 quit\n");
}

/// The click pm_focus_test waits for, on its second frame's client.
const FOCUS_TEST_SCRIPT: &str = "4000 click 500 600\n6000 click 500 600\n8000 click 500 600\n30000 quit\n";

/// pm_focus_test (ADR-0249): whatever changes the focus or the active
/// window, the windows are told by the same messages in the order of
/// WinFocusChange's page, before the call returns; its flags leave messages
/// out; a frame gives the focus back; a dialog that goes activates its owner.
#[test]
fn gui_pm_focus_test_tells_the_windows_in_order() {
    assert_scripted_checks_pass("samples/pm_focus_test/pm_focus_test.exe", "pm_focus_test", 28, FOCUS_TEST_SCRIPT);
}

/// What pm_input_test's client is played, F5 after each group: its frame is
/// at (40, 100), 400 by 300, with a child window at the right.
const INPUT_TEST_SCRIPT: &str = "\
1000 click 200 517\n1100 key f5\n2400 dblclick 200 517\n2500 key f5\n2800 rclick 200 517\n2900 key f5\n\
3200 drag 150 517 220 480\n3500 key f5\n3800 rdrag 150 517 220 480\n4100 key f5\n4400 chord 200 517\n4500 key f5\n\
4800 alt+click 200 517\n4900 key f5\n5700 click 230 547\n5800 key f5\n6400 ctrl+click 200 517\n6500 key f5\n\
6800 drag 150 517 190 517\n7100 key f5\n8200 click 340 567\n8300 rclick 340 567\n8400 key f5\n\
8700 key shift+f10\n8800 key shift+f9\n8900 key f5\n9200 text aB\n9300 key f5\n9600 key f6\n9700 key f5\n\
10000 text x y\n10100 key f5\n\
10400 mdrag 150 517 230 440\n10900 mdblclick 200 517\n11200 key f5\n30000 quit\n";

/// pm_input_test (ADR-0249): clicks, motions and chords, what is asked for
/// with them by the system values, by the keyboard too, one WM_CHAR for a key
/// with its character, and the owner's share of what a window leaves.
#[test]
fn gui_pm_input_test_tells_what_the_buttons_and_keys_do() {
    assert_scripted_checks_pass("samples/pm_input_test/pm_input_test.exe", "pm_input_test", 25, INPUT_TEST_SCRIPT);
}

/// pm_queue_test (ADR-0249): WM_SEM1 to WM_SEM4 merged and in their
/// places, the time of the post, stopped timers, WM_TRANSLATEACCEL and the
/// accelerator tables of windows and queues, WinCheckInput for a waiting
/// thread, and calls that refuse what they took without a word.
#[test]
fn gui_pm_queue_test_keeps_the_queues_order_and_words() {
    assert_scripted_checks_pass("samples/pm_queue_test/pm_queue_test.exe", "pm_queue_test", 34, "30000 quit\n");
}

/// What pm_sysmodal_test is played, F5 after each group: clicks on the
/// client of its first frame (left) and second, and a key.
const SYSMODAL_TEST_SCRIPT: &str = "\
3000 click 160 600\n3100 text k\n3300 click 500 600\n3500 key f5\n4000 click 160 600\n4300 key f5\n\
5200 click 160 600\n5300 text k\n8500 click 160 600\n8800 key f5\n30000 quit\n";

/// pm_sysmodal_test (ADR-0249): with a system-modal window clicks and keys
/// go to it only, the others neither disabled nor told; a window made active
/// takes the state over; no physical input is queued while it is off; the
/// keyboard's state table, a queue's information, WinCancelShutdown, and
/// the message-control hook's modes.
#[test]
fn gui_pm_sysmodal_test_keeps_input_to_one_window() {
    assert_scripted_checks_pass("samples/pm_sysmodal_test/pm_sysmodal_test.exe", "pm_sysmodal_test", 52, SYSMODAL_TEST_SCRIPT);
}

/// pm_xproc_test: calls on another program's windows through the desktop
/// server (ADR-0052 phase B). The parent takes activation back from the
/// child's frame B, then queries B (WinIsWindow, WinQueryWindowProcess,
/// text, position, rectangle, visibility, class name, window words,
/// WinQueryWindow), lists the desktop's windows and B's (WinBeginEnumWindows),
/// sends to it — B's send hook and thread run the window procedure, and a
/// message B sends back meanwhile runs in the waiting parent —, sets its
/// text, posts and broadcasts to both programs, moves and sizes it,
/// activates it, maximizes it (refused by B's WM_MINMAXFRAME), minimizes and
/// hides it — each change seen in the child — and once the child ended B's
/// handle is no window and sends to it fail. No input: the script only ends
/// a stuck run.
#[test]
fn gui_pm_xproc_test_calls_on_another_programs_windows() {
    assert_scripted_checks_pass("samples/pm_xproc_test/pm_xproc_test.exe", "pm_xproc_test", 82, "20000 quit\n");
}

/// pm_xcountry_test (ADR-0233): WrpSetSessionLocale changes the
/// session's country. The caller's DosQueryCtryInfo gives it at once, with
/// its formats; a running program's within a few of its messages, through
/// the desktop server; and a program started afterwards gets it from the
/// server when it connects. A country of 0 or past 999 is refused. No
/// input: the script only ends a stuck run.
#[test]
fn gui_pm_xcountry_test_running_programs_follow_the_sessions_country() {
    assert_scripted_checks_pass_env("samples/pm_xcountry_test/pm_xcountry_test.exe", "pm_xcountry_test", 17, "20000 quit\n", NO_PINNED_LOCALE);
}

/// pm_password_test (ADR-0197 addendum 2026-12-16): the host's input
/// method is told what the focused control takes as the focus moves (each
/// dump's `.input` record: a plain entry field's text, an ES_UNREADABLE
/// field's password, a list box's text again), the password field shows
/// an asterisk per character (`tests/golden/pm_password_test.sig`), its
/// EM_COPY leaves the clipboard alone, and a list box still gets its keys.
#[test]
fn gui_pm_password_test_tells_the_input_method_what_the_focus_takes() {
    let sample = "samples/pm_password_test/pm_password_test.exe";
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping gui_pm_password_test: KVM or {sample} not available");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = |i: usize| dir.path().join(format!("desktop{i}.ppm"));
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!(
        "2000 click 140 336\n2300 text x\n2600 dump {}\n2900 click 140 376\n3200 text abc\n3500 dump {}\n\
         3800 click 140 500\n4000 key down\n4200 key down\n4500 dump {}\n4800 quit\n",
        dump(0).display(), dump(1).display(), dump(2).display())).unwrap();
    let out = run_gui_script(sample, &script, true);
    assert!(out.contains("pm_password_test: done 4/4") && !out.contains("FAIL"), "{out}");
    let kinds: Vec<String> = (0..3).map(|i| {
        let mut record = dump(i).into_os_string();
        record.push(".input");
        std::fs::read_to_string(&record).unwrap_or_else(|e| panic!("no record beside dump {i}: {e}")).trim().to_string()
    }).collect();
    assert_eq!(kinds, ["text", "password", "text"], "{out}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(dump(1)).unwrap());
    assert_matches_golden("pm_password_test", w, h, &rgb, true);
}

/// pm_xclip_test: the clipboard between programs (ADR-0108 addendum
/// 2026-12-15). A parent and a child, each with an entry field: one puts
/// text on the clipboard (WinSetClipbrdData(CF_TEXT), a control's EM_COPY)
/// and says so in shared memory, and the other's EM_PASTE right after
/// gives it, as the call that took the text returned only once the desktop
/// server had it; of two texts set one after the other the second. A
/// program's own CF_TEXT handle comes back from WinQueryClipbrdData until
/// the other program's text replaces it. No input: the script only ends a
/// stuck run.
#[test]
fn gui_pm_xclip_test_reads_another_programs_clipboard_text_at_once() {
    assert_scripted_checks_pass("samples/pm_xclip_test/pm_xclip_test.exe", "pm_xclip_test", 9, "20000 quit\n");
}

/// pm_metaclip_test: a metafile on the clipboard between programs
/// (ADR-0212 step 4). The program records one, puts it on the clipboard
/// and waits for itself as a child, which finds CF_METAFILE there as a
/// metafile of its own that plays the picture and has the description;
/// once the parent emptied the clipboard, a second child finds none. No
/// input: the script only ends a stuck run.
#[test]
fn gui_pm_metaclip_test_carries_a_metafile_between_programs() {
    assert_scripted_checks_pass("samples/pm_metaclip_test/pm_metaclip_test.exe", "pm_metaclip_test", 20, "30000 quit\n");
}

/// pm_xshell_test: the session's shell services (ADR-0056). A parent and a
/// child with FCF_TASKLIST frames share one switch list (each sees the
/// other's entries, changes only its own, the child's go when it ends) and
/// one system atom table, talk DDE (WinDdeInitiate answered by the child's
/// WinDdeRespond before it returns, WM_DDE_REQUEST → WM_DDE_DATA in shared
/// memory), and the window list — Ctrl+Esc, Down, Enter from the script,
/// typed once the parent is active again — switches to the child.
#[test]
fn gui_pm_xshell_test_shares_the_sessions_shell_services() {
    assert_scripted_checks_pass("samples/pm_xshell_test/pm_xshell_test.exe", "pm_xshell_test", 28,
                                "9000 key ctrl+esc\n9600 key down\n10000 key enter\n30000 quit\n");
}

/// pm_paint_input_test (ADR-0058): update regions (two parts and a hole,
/// WinBeginPaint painting exactly the region), a grandchild's PS clipped to
/// its parent, WinQueryQueueStatus, must-complete sections holding a signal;
/// then clicks routed to the deepest window (through a static, to a
/// grandchild, to a disabled grandchild's parent, button 2 too), WM_HITTEST
/// asked of CS_HITTEST windows (HT_TRANSPARENT passes the click beneath,
/// HT_DISCARD drops it). The client lies at desktop (40, 288), top-left.
#[test]
fn gui_pm_paint_input_test_routes_pointer_input_and_paints_regions() {
    assert_scripted_checks_pass("samples/pm_paint_input_test/pm_paint_input_test.exe", "pm_paint_input_test", 40,
        "3000 click 70 517\n4000 click 135 532\n5000 click 290 517\n6000 click 390 517\n\
         7000 click 190 367\n8000 rclick 70 517\n9500 click 135 532\n20000 quit\n");
}

/// pm_xdrag_test: drag and drop between programs (ADR-0057). A button-2
/// drag from the parent's client ("Drag A", desktop x 40–340) to the
/// child's ("Drag B", x 500–800): DM_DRAGOVER / DM_DRAGLEAVE at the source,
/// DM_DRAGOVER and DM_DROP in the other program reading the DRAGINFO and the
/// session's string handles, DM_RENDER sent back to the dragging thread
/// while DrgDrag waits, DrgDrag returning the child's client, and the
/// blocks and handles freed on both sides. The drag takes 2 s, as a hand
/// would: in a 100-ms drag a loaded machine could start DrgDrag only after
/// the pointer had left the source, which then rightly saw neither
/// DM_DRAGOVER nor DM_DRAGLEAVE (a flake seen 2026-12-05). A second drag
/// the same way, with F1 pressed near its end over the child's client,
/// ends with drop help: DrgDrag returns NULLHANDLE and the child is
/// posted DM_DROPHELP with a DRAGINFO it can still read. A third one is
/// DrgDragFiles', whose file the parent makes when the child asks for it.
#[test]
fn gui_pm_xdrag_test_drags_between_programs() {
    assert_scripted_checks_pass("samples/pm_xdrag_test/pm_xdrag_test.exe", "pm_xdrag_test", 42,
                                "7000 rdrag 190 290 650 290 2000\n11000 rdrag 190 290 650 290 2000\n\
                                 12800 dragkey f1\n16000 rdrag 190 290 650 290 2000\n30000 quit\n");
}

/// Round nine follow-ups: pm_xdrag_test's drags between a 32-bit and a WE
/// program, both ways (the parent starts the other width's build, its
/// argument, as the child). The DRAGTRANSFER the target allocates for
/// DM_RENDER is of its width; the source's window gets a copy at its own
/// (`pm_drag.rs` `transfer_for_receiver`), so "its DRAGTRANSFER names the
/// item and the target file" holds as within one width.
#[test]
fn gui_pm_xdrag_test_drags_between_widths() {
    const SAMPLE: &str = "samples/pm_xdrag_test/pm_xdrag_test.exe";
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make || !sample_exists(SAMPLE) { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let build = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", build.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/pm_xdrag_test", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make we ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    for (parent, child) in [("pm_xdrag_test.exe", "pm_xdrag_test_we.exe"), ("pm_xdrag_test_we.exe", "pm_xdrag_test.exe")] {
        // Both on drive C, where the parent finds its child by its own path.
        let home = tempfile::tempdir().expect("tempdir");
        let dir = home.path().join("warpine/drive_c/XD");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(sample_path(SAMPLE), dir.join("pm_xdrag_test.exe")).unwrap();
        std::fs::copy(build.path().join("pm_xdrag_test_we.exe"), dir.join("pm_xdrag_test_we.exe")).unwrap();
        let script = home.path().join("session.script");
        std::fs::write(&script, "7000 rdrag 190 290 650 290 2000\n11000 rdrag 190 290 650 290 2000\n\
                                 12800 dragkey f1\n16000 rdrag 190 290 650 290 2000\n30000 quit\n").unwrap();
        let exe = dir.join(parent);
        let data_home = home.path().to_str().unwrap();
        let out = run_gui_script_args(exe.to_str().unwrap(), &[child], &script, true, &[("XDG_DATA_HOME", data_home)]);
        let failed: Vec<&str> = out.lines().filter(|l| l.starts_with("pm_xdrag_test: ") && l.contains("FAIL")).collect();
        assert!(failed.is_empty(), "{parent} with {child}: {failed:#?}\n{out}");
        assert!(out.contains("pm_xdrag_test: done 42/42"), "{parent} with {child}:\n{out}");
    }
}

/// The desktop kept in the process (`WARPINE_DESKTOP=local`, no desktop
/// server) shows what the server shows: pm_minmax_test's golden picture and
/// pm_inputorder_test's checks.
#[test]
fn gui_in_process_desktop_matches_the_server() {
    let local: &[(&str, &str)] = &[("WARPINE_DESKTOP", "local")];
    check_gui_golden_env("pm_minmax_test", "samples/pm_minmax_test/pm_minmax_test.exe",
        "1500 dblclick 300 42\n2000 dblclick 300 8\n2500 key alt+f9\n3000 dump {dump}\n3100 quit\n", local);
    let steps = "1500 text a\n1600 click 550 287\n1700 text b\n4500 click 550 287\n4600 text c\n14000 quit\n";
    assert_scripted_checks_pass_env("samples/pm_inputorder_test/pm_inputorder_test.exe", "pm_inputorder_test", 3,
                                    steps, local);
}

/// pm_minmax_test: frames are minimized, maximized and restored through
/// WinSetWindowPos and WM_SYSCOMMAND (checked from the guest), then with
/// the mouse and the system keys. Frame A is the default 640×480 frame at
/// desktop (32, 32): title bar y 32–51, minimize button x 618–633, maximize
/// x 636–651, system menu x 35–50. Maximized it covers the desktop with its
/// 2-px border outside (title bar y −2–17, restore button x 990–1005);
/// minimized it is a 96×57 icon in the first icon slot, desktop (4, 707).
/// The first restore from the icon is a single click, which opens the
/// system menu just above it, then its Restore item (y 631); the second
/// is a double click, which passes through the menu its first click
/// opened.
#[test]
fn gui_pm_minmax_test_minimizes_maximizes_and_restores() {
    let steps = "\
        1500 dblclick 300 42\n\
        2000 dblclick 300 8\n\
        2500 key alt+f10\n\
        3000 key alt+f5\n\
        3500 key alt+f9\n\
        4000 click 80 752\n\
        4200 click 40 615\n\
        4500 click 626 42\n\
        5000 dblclick 80 752\n\
        5500 click 644 42\n\
        6000 click 998 8\n\
        6200 click 903 527\n\
        6500 dblclick 43 42\n\
        9000 quit\n";
    assert_scripted_checks_pass("samples/pm_minmax_test/pm_minmax_test.exe", "pm_minmax_test", 64, steps);
}

/// pm_minmax_test with frame A minimized by Alt+F9: an icon (the program
/// icon, the title below) in the first icon slot at the bottom-left of the
/// desktop, frame B unchanged.
#[test]
fn gui_pm_minmax_test_matches_golden() {
    check_gui_golden("pm_minmax_test", "samples/pm_minmax_test/pm_minmax_test.exe",
        "1500 dblclick 300 42\n2000 dblclick 300 8\n2500 key alt+f9\n3000 dump {dump}\n3100 quit\n");
}

/// pm_sysmenu_test: a frame's system menu opened by a click on its icon,
/// Shift+Esc and Alt+Space; items chosen by mnemonic and by a click arrive
/// as WM_SYSCOMMAND(SC_*, CMDSRC_MENU, fPointer) — one the client
/// intercepts —; Alt+F7 / Alt+F8 and the menu's Move / Size move and size
/// the frame with the arrow keys (Esc restores); WinPopupMenu with
/// PU_POSITIONONITEM puts the item under the pointer and a click on it
/// posts WM_COMMAND. The frame is the default one at desktop (32, 32):
/// system-menu icon around (43, 42); after the keyboard moves it is at
/// (40, 40) and its menu's Close item at y 165–180.
#[test]
fn gui_pm_sysmenu_test_opens_the_system_menu_and_tracks_with_the_keyboard() {
    let steps = "\
        1000 click 43 42\n\
        1500 key m\n\
        1800 key right\n\
        1900 key right\n\
        2000 key down\n\
        2100 key enter\n\
        2500 key alt+f8\n\
        2800 key right\n\
        2900 key right\n\
        3000 key down\n\
        3100 key down\n\
        3200 key esc\n\
        3600 key alt+f7\n\
        3900 key left\n\
        4000 key enter\n\
        4400 key shift+esc\n\
        4700 key x\n\
        5100 key alt+space\n\
        5400 key s\n\
        5700 key right\n\
        5800 key right\n\
        5900 key enter\n\
        6300 rclick 310 300\n\
        6700 click 316 300\n\
        7100 key alt+space\n\
        7400 click 60 173\n\
        9000 quit\n";
    assert_scripted_checks_pass("samples/pm_sysmenu_test/pm_sysmenu_test.exe", "pm_sysmenu_test", 44, steps);
}

/// pm_sysmenu_test with its system menu open (a click on the icon): Restore
/// and Hide greyed, accelerator texts right-aligned, Window list enabled.
#[test]
fn gui_pm_sysmenu_test_matches_golden() {
    check_gui_golden("pm_sysmenu_test", "samples/pm_sysmenu_test/pm_sysmenu_test.exe",
        "1000 click 43 42\n1300 dump {dump}\n1400 quit\n");
}

/// Warpine's own windows in the languages of the program (ADR-0237): a
/// system menu in Japanese, the file dialog in Taiwanese Mandarin, for a
/// 32-bit program in either language's code page.
#[test]
fn gui_own_texts_in_japanese_and_mandarin_match_goldens() {
    let japanese = [("WARPINE_LANGUAGE", "ja_JP"), ("WARPINE_CODEPAGE", "932")];
    let mandarin = [("WARPINE_LANGUAGE", "zh_TW:ja_JP"), ("WARPINE_CODEPAGE", "950")];
    check_gui_golden_with("pm_sysmenu_ja", "samples/pm_sysmenu_test/pm_sysmenu_test.exe", "1000 click 43 42\n1300 dump {dump}\n1400 quit\n", &japanese, true);
    check_gui_golden_with("pm_stddlg_zh_tw", "samples/pm_stddlg_test/pm_stddlg_test.exe", "1800 dump {dump}\n1900 quit\n", &mandarin, true);
}

/// pm_scroll_test: the client (default frame at desktop (32, 32), title bar
/// only, client from (34, 52): PM y = 511 − screen y) holds a vertical
/// scroll bar at client (400, 100) 16 × 200 — screen x 434–449, y 212–411 —
/// and a horizontal one at (50, 40) 200 × 16 — screen x 84–283, y 456–471.
/// Clicks on the up and down arrows and the shaft, a slider drag 70 pels
/// down (position 40 → 90) and clicks on the horizontal bar's right arrow
/// and shaft arrive as WM_VSCROLL / WM_HSCROLL (SB_LINE*, SB_PAGE*,
/// SB_SLIDERTRACK, SB_SLIDERPOSITION, SB_ENDSCROLL), which the client
/// answers with SBM_SETPOS; SBM_* messages, SBCDATA, keys sent to the bars,
/// SV_FIRSTSCROLLRATE / SV_SCROLLRATE and the PM text cursor calls are
/// checked from the guest side.
const SCROLL_TEST_STEPS: &str = "\
    1000 click 441 218\n\
    1300 click 441 404\n\
    1600 click 441 250\n\
    1900 drag 441 290 441 360\n\
    2400 click 276 463\n\
    2700 click 200 463\n";

#[test]
fn gui_pm_scroll_test_scrolls_with_the_mouse() {
    let steps = format!("{SCROLL_TEST_STEPS}3200 key alt+f4\n6000 quit\n");
    assert_scripted_checks_pass("samples/pm_scroll_test/pm_scroll_test.exe", "pm_scroll_test", 115, &steps);
}

/// pm_scroll_test after the session: the vertical slider (thumb size 20 of
/// 120) near the bottom, the horizontal one at 4 of 10, and the frame
/// cursor inverted over the blue box.
#[test]
fn gui_pm_scroll_test_matches_golden() {
    check_gui_golden("pm_scroll_test", "samples/pm_scroll_test/pm_scroll_test.exe",
        &format!("{SCROLL_TEST_STEPS}3000 dump {{dump}}\n3100 quit\n"));
}

/// pm_frame_scroll_test: a frame at desktop (100, 200), 400 × 300, with
/// FCF_VERTSCROLL | FCF_HORZSCROLL and a sizing border (screen y = 767 − PM
/// y). The vertical bar lies at screen x 484–499 (its right edge under the
/// border) from y 296 (up arrow) to 542 (down arrow), the horizontal bar at
/// screen y 550–565 from x 104 (left arrow) to 483 (right arrow), the
/// client above it from screen (102, 268) to (483, 549). Clicks on the
/// vertical bar's arrows, a slider drag 100 pels down, a click on the
/// shaft below the slider, on the horizontal bar's right arrow and shaft,
/// and on the client at its (50, 50) arrive as WM_VSCROLL / WM_HSCROLL at
/// the client (and WM_BUTTON1DOWN in client coordinates); the client's
/// drawing lies above the horizontal bar (GpiQueryPel inside and outside
/// it), all checked from the guest side.
const FRAME_SCROLL_STEPS: &str = "\
    1000 click 490 296\n\
    1300 click 490 542\n\
    1600 drag 490 313 490 413\n\
    2100 click 490 527\n\
    2400 click 476 557\n\
    2700 click 300 557\n\
    3000 click 152 499\n";

#[test]
fn gui_pm_frame_scroll_test_takes_the_pointer_on_frame_scroll_bars() {
    let steps = format!("{FRAME_SCROLL_STEPS}3400 key alt+f4\n6000 quit\n");
    assert_scripted_checks_pass("samples/pm_frame_scroll_test/pm_frame_scroll_test.exe",
                                "pm_frame_scroll_test", 68, &steps);
}

/// pm_frame_scroll_test after the session: the client (pale grey, a blue
/// box at its (0, 0), a red one at its top-right corner) above the
/// horizontal frame scroll bar and left of the vertical one, the sliders
/// where the clicks left them.
#[test]
fn gui_pm_frame_scroll_test_matches_golden() {
    check_gui_golden("pm_frame_scroll_test", "samples/pm_frame_scroll_test/pm_frame_scroll_test.exe",
        &format!("{FRAME_SCROLL_STEPS}3300 dump {{dump}}\n3400 quit\n"));
}

/// pm_child_dialog_test: a dialog loaded with the client as parent is
/// embedded in it (ADR-0042). The frame is at desktop (100, 200), 400 × 300,
/// the client's (0, 0) at screen (102, 567); the dialog at client (20, 20),
/// 300 × 200, its push button at dialog (10, 10), 100 × 30, its entry field
/// at (10, 150), 200 × 24. The steps click the button, click the entry field
/// and type, click the dialog's own area at its (250, 100); the guest checks
/// the messages, focus, text, activation and destruction.
const CHILD_DIALOG_STEPS: &str = "\
    1000 click 182 522\n\
    1300 click 232 385\n\
    1500 text abc\n\
    1800 click 372 447\n";

#[test]
fn gui_pm_child_dialog_test_embeds_a_dialog_in_a_client() {
    let steps = format!("{CHILD_DIALOG_STEPS}2100 key alt+f4\n4000 quit\n");
    assert_scripted_checks_pass("samples/pm_child_dialog_test/pm_child_dialog_test.exe",
                                "pm_child_dialog_test", 15, &steps);
}

/// pm_child_dialog_test's picture: the dialog face with its entry field
/// ("abc") and push button inside the grey client, below the title bar.
#[test]
fn gui_pm_child_dialog_test_matches_golden() {
    check_gui_golden("pm_child_dialog_test", "samples/pm_child_dialog_test/pm_child_dialog_test.exe",
        &format!("{CHILD_DIALOG_STEPS}2000 dump {{dump}}\n2100 quit\n"));
}

/// pm_embdlg_test: a dialog embedded in a client asks for a title bar and
/// a dialog border, which it draws inside its rectangle (ADR-0069). The
/// frame is at desktop (100, 200), 400 × 300, the client's (0, 0) at screen
/// (102, 567); the client has an entry field at (10, 240) and a push button
/// at (200, 240); the dialog lies at client (20, 20), 300 × 200, with an
/// entry field, a push button and a "pad" window of the program's own class
/// at dialog (150, 10), 100 × 60. The steps click the pad and the dialog's
/// title bar, click the client's entry field, Tab into the dialog and type,
/// Tab out of it back to the client's entry field and type, Shift+Tab back
/// into the dialog's button and press Space.
const EMBDLG_STEPS: &str = "\
    1000 click 292 507\n\
    1200 click 222 357\n\
    1400 click 162 315\n\
    1600 key tab\n\
    1700 key tab\n\
    1800 text xy\n\
    2000 key tab\n\
    2100 key tab\n\
    2200 text q\n\
    2400 key shift+tab\n\
    2500 key space\n";

/// pm_embdlg_test: the dialog dragged by its title bar, then (SC_MOVE,
/// posted by its procedure after the release) moved with the keyboard;
/// then its title bar's system-menu button (Move, by its mnemonic, and a
/// step left) and Close button (ADR-0069 addendum).
const EMBDLG_MOVES: &str = "\
    2600 drag 222 357 252 377\n\
    3000 key right\n\
    3100 key right\n\
    3200 key up\n\
    3300 key enter\n\
    3500 click 180 369\n\
    3800 text m\n\
    4000 key left\n\
    4100 key enter\n\
    4400 click 447 369\n";

#[test]
fn gui_pm_embdlg_test_draws_chrome_and_tabs_across_the_dialog() {
    let steps = format!("{EMBDLG_STEPS}{EMBDLG_MOVES}4800 key alt+f4\n6500 quit\n");
    assert_scripted_checks_pass("samples/pm_embdlg_test/pm_embdlg_test.exe", "pm_embdlg_test", 23, &steps);
}

/// pm_embdlg_test on the in-process desktop (`WARPINE_DESKTOP=local`).
#[test]
fn gui_pm_embdlg_test_on_the_local_desktop() {
    let steps = format!("{EMBDLG_STEPS}{EMBDLG_MOVES}4800 key alt+f4\n6500 quit\n");
    assert_scripted_checks_pass_env("samples/pm_embdlg_test/pm_embdlg_test.exe", "pm_embdlg_test", 23, &steps,
                                    &[("WARPINE_DESKTOP", "local")]);
}

/// pm_embdlg_test's picture: the embedded dialog's inactive title bar
/// ("Inner dialog") and border inside the client, its entry field ("xy"),
/// button and blue pad, and the client's entry field ("q") and button.
#[test]
fn gui_pm_embdlg_test_matches_golden() {
    check_gui_golden("pm_embdlg_test", "samples/pm_embdlg_test/pm_embdlg_test.exe",
        &format!("{EMBDLG_STEPS}2700 dump {{dump}}\n2800 quit\n"));
}

/// pm_notebook_test: a WC_NOTEBOOK (client (8, 8), 380 × 250, major tabs on
/// the right) with three pages, each an embedded dialog. The steps click the
/// "First" major tab, the "Sub" minor tab, "First" again, and the entry
/// field on page 1, and type; the guest checks the BKM_* messages, that
/// BKN_PAGESELECTED arrives (with its PAGESELECTNOTIFY) before the turn
/// returns, the shown and hidden page windows, the typed text and
/// BKN_PAGEDELETED.
const NOTEBOOK_STEPS: &str = "\
    1000 click 446 325\n\
    1300 click 144 545\n\
    1600 click 446 325\n\
    1900 click 175 422\n\
    2100 text xyz\n";

#[test]
fn gui_pm_notebook_test_turns_pages_and_notifies() {
    let steps = format!("{NOTEBOOK_STEPS}2400 key alt+f4\n4500 quit\n");
    assert_scripted_checks_pass("samples/pm_notebook_test/pm_notebook_test.exe", "pm_notebook_test", 44, &steps);
}

/// pm_notebook_test's picture: page 1 (a label and "xyz" in its entry
/// field) with the status line and page buttons below it, the "First" and
/// "Second" major tabs on the right, the "Sub" minor tab at the bottom.
#[test]
fn gui_pm_notebook_test_matches_golden() {
    check_gui_golden("pm_notebook_test", "samples/pm_notebook_test/pm_notebook_test.exe",
        &format!("{NOTEBOOK_STEPS}2300 dump {{dump}}\n2400 quit\n"));
}

/// pm_notebook_dlg_test: "Settings", a dialog holding a BKS_TABBEDDIALOG
/// notebook with six pages set up by BKM_SETPAGEINFO (dialogs loaded at
/// once, on the first turn, from a template in memory), a tab colour, a
/// tab bitmap and two notebook buttons; three tabs fit, so it has scroll
/// arrows (right one at screen (371, 439)). The steps click Undo (P1 gets
/// its WM_COMMAND), the "Colour" tab, Default (P2 gets its), the "Locked"
/// tab (the owner refuses it through BKN_PAGESELECTEDPENDING), the right
/// arrow twice and the third tab shown (P5), then "Memory"; Home turns
/// back to P1, Tab moves into its entry field, "abc" is typed, Tab leaves
/// the page for Close and Enter presses it.
const NOTEBOOK_DLG_STEPS: &str = "\
    1000 click 70 668\n\
    1300 click 160 439\n\
    1600 click 135 668\n\
    1900 click 240 439\n\
    2200 click 371 439\n\
    2500 click 371 439\n\
    2800 click 240 439\n";

#[test]
fn gui_pm_notebook_dlg_test_pages_buttons_and_tab() {
    let steps = format!("{NOTEBOOK_DLG_STEPS}3100 click 160 439\n3300 key end\n3400 key home\n3500 text c\n3600 text g\n\
                         3700 key tab\n3800 text abc\n3900 key alt+up\n4000 key alt+down\n4100 key tab\n\
                         4300 key enter\n6000 quit\n");
    assert_scripted_checks_pass("samples/pm_notebook_dlg_test/pm_notebook_dlg_test.exe", "pm_notebook_dlg_test", 38, &steps);
}

/// pm_notebook_dlg_test's picture after the arrows: the tabs "Locked",
/// "Memory" and the red bitmap tab of the top page P5 (no window), the
/// scroll arrows, the notebook buttons and Close.
#[test]
fn gui_pm_notebook_dlg_test_matches_golden() {
    check_gui_golden("pm_notebook_dlg_test", "samples/pm_notebook_dlg_test/pm_notebook_dlg_test.exe",
        &format!("{NOTEBOOK_DLG_STEPS}3000 dump {{dump}}\n3100 quit\n"));
}

/// pm_cnrdetail_test: a WC_CONTAINER details view (client (8, 8), 380 ×
/// 250) wider than the container, split after its first column at 80
/// pels, with an owner-drawn column. The steps drag the split bar 40 pels
/// right, click the right pane's scroll arrow, Alt+click the title and
/// type "Report", click a row to keep it, Alt+click the "Note" heading and
/// type "Remark", click a row; the guest checks CNRINFO, the viewport of
/// both panes, CN_SCROLL across, WM_DRAWITEM with its CNRDRAWITEMINFO and
/// the edited title and heading.
const CNRDETAIL_STEPS: &str = "\
    1000 drag 192 430 232 430\n\
    1500 click 480 549\n\
    1800 alt+click 130 320\n\
    2100 text Report\n\
    2400 click 290 395\n\
    2700 alt+click 455 339\n\
    3000 text Remark\n\
    3300 click 290 395\n";

#[test]
fn gui_pm_cnrdetail_test_split_scroll_owner_draw_and_title_edits() {
    let steps = format!("{CNRDETAIL_STEPS}3600 key alt+f4\n6000 quit\n");
    assert_scripted_checks_pass("samples/pm_cnrdetail_test/pm_cnrdetail_test.exe", "pm_cnrdetail_test", 38, &steps);
}

/// pm_cnrdetail_test's picture: the title "Report", the left pane with
/// Name, the split bar, the right pane scrolled by one arrow step with the
/// owner's coloured Kind bars (beta's "source" drawn by the container)
/// and the "Remark" heading, a scroll bar under each pane.
#[test]
fn gui_pm_cnrdetail_test_matches_golden() {
    check_gui_golden("pm_cnrdetail_test", "samples/pm_cnrdetail_test/pm_cnrdetail_test.exe",
        &format!("{CNRDETAIL_STEPS}3500 dump {{dump}}\n3600 quit\n"));
}

/// pm_cnrgrid_test: a tree-view container with tree lines, a picture
/// expander and a CM_MOVETREE (client (8, 8), 230 × 300), and an icon-view
/// container arranged on a grid with a record stacked at the bottom
/// (client (246, 8), 240 × 300). The steps click button 2 on the first
/// icon (CN_CONTEXTMENU with it), click "Beta" in the tree and press
/// Shift+F10 (CN_CONTEXTMENU with Beta), and turn the wheel two notches
/// down over the tree (CN_SCROLL).
const CNRGRID_STEPS: &str = "\
    1000 rclick 387 282\n\
    1300 click 150 360\n\
    1500 key shift+f10\n\
    1800 wheel 210 465 -2\n";

#[test]
fn gui_pm_cnrgrid_test_trees_grids_context_menus_and_the_wheel() {
    let steps = format!("{CNRGRID_STEPS}2300 key alt+f4\n4500 quit\n");
    assert_scripted_checks_pass("samples/pm_cnrgrid_test/pm_cnrgrid_test.exe", "pm_cnrgrid_test", 76, &steps);
}

/// pm_cnrgrid_test's picture before the session: the tree with its lines,
/// Alpha's folder expander and Gamma moved under Alpha; the icons on a
/// three-column grid.
#[test]
fn gui_pm_cnrgrid_test_matches_golden() {
    check_gui_golden("pm_cnrgrid_test", "samples/pm_cnrgrid_test/pm_cnrgrid_test.exe",
        "1500 dump {dump}\n1600 quit\n");
}

/// pm_container_test: a WC_CONTAINER (client (8, 8), 380 × 250, extended
/// selection) with five records in the detail view (a title, column
/// titles, name / size / date columns). The guest checks record and field
/// allocation, insertion orders, queries, CNRINFO, CM_SEARCHSTRING,
/// CN_EMPHASIS before CM_SETRECORDEMPHASIS returns and
/// PMERR_RECORD_CURRENTLY_INSERTED; the steps click row 1, shift+click
/// row 3 (three selected), double click row 0 (CN_ENTER from the mouse),
/// press Down and Enter (CN_ENTER from the keyboard); at the end a 20-point
/// PP_FONTNAMESIZE makes the rows 34 pels high, and in the icon view a
/// one-line label too.
const CONTAINER_STEPS: &str = "\
    1000 click 140 376\n\
    1300 shift+click 140 412\n\
    1600 dblclick 140 358\n\
    1900 key down\n\
    2100 key enter\n";

#[test]
fn gui_pm_container_test_selects_and_notifies() {
    let steps = format!("{CONTAINER_STEPS}2400 key alt+f4\n4500 quit\n");
    assert_scripted_checks_pass("samples/pm_container_test/pm_container_test.exe", "pm_container_test", 49, &steps);
}

/// pm_container_test's picture: the "Files" title, the column titles over
/// a separator, five rows with column separators, alpha.txt selected and
/// cursored.
#[test]
fn gui_pm_container_test_matches_golden() {
    check_gui_golden("pm_container_test", "samples/pm_container_test/pm_container_test.exe",
        &format!("{CONTAINER_STEPS}2300 dump {{dump}}\n2400 quit\n"));
}

/// pm_cnrtree_test: a WC_CONTAINER in the tree view with twenty items and a
/// folder of three children inserted out of order. The guest checks that
/// CM_SORTRECORD calls its comparison function (through call chains) and
/// sorts each level, that a CNRINFO sort function places a new record and
/// that CM_EXPANDTREE / CM_COLLAPSETREE notify before they return; the
/// steps click the folder's expander and the scroll bar's down arrow twice
/// (CN_EXPANDTREE, CN_SCROLL).
const CNRTREE_STEPS: &str = "\
    1000 click 119 320\n\
    1300 click 481 550\n\
    1600 click 481 550\n";

#[test]
fn gui_pm_cnrtree_test_sorts_expands_and_scrolls() {
    let steps = format!("{CNRTREE_STEPS}2000 key alt+f4\n4500 quit\n");
    assert_scripted_checks_pass("samples/pm_cnrtree_test/pm_cnrtree_test.exe", "pm_cnrtree_test", 27, &steps);
}

/// pm_cnrtree_test's picture: the expanded tree scrolled by two rows
/// (child b on top, indented), the items below, the scroll bar on the right.
#[test]
fn gui_pm_cnrtree_test_matches_golden() {
    check_gui_golden("pm_cnrtree_test", "samples/pm_cnrtree_test/pm_cnrtree_test.exe",
        &format!("{CNRTREE_STEPS}1900 dump {{dump}}\n2000 quit\n"));
}

/// pm_cnricon_test: the container's icon view with system icons, CM_FILTER
/// through a guest filter function, CM_ARRANGE, the record-rectangle
/// queries and CM_OPENEDIT / CM_CLOSEEDIT in the guest; the steps edit the
/// folder's text directly (Alt+click, typing, a click on white space keeps
/// it through CN_REALLOCPSZ) and discard a second edit with Esc.
const CNRICON_STEPS: &str = "\
    1000 alt+click 157 417\n\
    1300 text Archive\n\
    1600 click 410 329\n\
    1900 alt+click 277 417\n\
    2100 text zzz\n\
    2300 key esc\n";

#[test]
fn gui_pm_cnricon_test_filters_arranges_and_edits() {
    let steps = format!("{CNRICON_STEPS}2600 key alt+f4\n5000 quit\n");
    assert_scripted_checks_pass("samples/pm_cnricon_test/pm_cnricon_test.exe", "pm_cnricon_test", 34, &steps);
}

/// pm_cnricon_test's picture: two rows of icons (folder, program, file,
/// several files, application) with their texts, the folder renamed
/// "Archive".
#[test]
fn gui_pm_cnricon_test_matches_golden() {
    check_gui_golden("pm_cnricon_test", "samples/pm_cnricon_test/pm_cnricon_test.exe",
        &format!("{CNRICON_STEPS}2500 dump {{dump}}\n2600 quit\n"));
}

/// pm_subclass_test: WinUpdateWindow and the WinBeginPaint clip, a child
/// window's presentation space, WinShowWindow invalidating, subclassing an
/// entry field and a standard frame (WM_QUERYFRAMECTLCOUNT /
/// WM_FORMATFRAME placing a tool bar), WM_QUERYDLGCODE / WM_MATCHMNEMONIC,
/// a thread's windows going with it; the steps drive a dialog whose own
/// "Dial" control takes a mnemonic (Alt+Z, asked through WM_MATCHMNEMONIC)
/// and passes Tab and Alt+O on to the dialog through WinDefWindowProc.
const SUBCLASS_STEPS: &str = "\
    1500 key alt+z\n\
    1800 key tab\n\
    2100 key shift+tab\n";

/// Then the frame's title bar is dragged: the subclassed frame is asked
/// WM_HITTEST first and refuses it (ADR-0058 addendum 2026-12-11), so the
/// frame stays at (100, 200).
#[test]
fn gui_pm_subclass_test_paints_subclasses_and_formats() {
    // The title bar's middle, measured from a dump (screen y 249..268); the
    // drag comes before Alt+O, which ends the program, and misses the
    // dialog, which keeps the focus as the press is refused.
    // Then the bottom-right corner (screen 497, 565) dragged far in,
    // slowly, so the frame's own tracking (ADR-0089 phase 2) holds the
    // pointer before the button comes up; its WM_QUERYTRACKINFO keeps it
    // at least 300 x 250. The press activated the frame: a click on the
    // dialog's title bar gives it the keys back for Alt+O.
    // Then a keyboard size of the frame (Alt+F8, round six: WM_TRACKFRAME
    // on its own thread): four steps out, twenty in past its minimum,
    // Enter.
    let mut keys = String::from("4300 key alt+f8\n");
    let mut at = 4500;
    for k in std::iter::repeat_n("right", 4).chain(std::iter::repeat_n("left", 20)).chain(["enter"]) {
        keys += &format!("{at} key {k}\n");
        at += 60;
    }
    let steps = format!("{SUBCLASS_STEPS}2200 drag 300 258 500 378\n2500 drag 497 565 200 300 1500\n\
                         {keys}{} click 150 538\n{} key alt+o\n{} quit\n", at + 400, at + 800, at + 3000);
    assert_scripted_checks_pass("samples/pm_subclass_test/pm_subclass_test.exe", "pm_subclass_test", 90, &steps);
}

/// pm_subclass_test's picture: the frame with the subclass's "Tools" bar
/// above the blue client, the green child window and the entry field, and
/// the dialog with the cyan Dial control focused.
#[test]
fn gui_pm_subclass_test_matches_golden() {
    check_gui_golden("pm_subclass_test", "samples/pm_subclass_test/pm_subclass_test.exe",
        &format!("{SUBCLASS_STEPS}2300 dump {{dump}}\n2400 quit\n"));
}

/// pm_drag_test: drag and drop within a process. The guest checks the
/// PMDRAG data calls (string handles, DRAGINFO items, DrgVerify*); the
/// steps drag with button 2 from the client onto a container (WM_BEGINDRAG,
/// DrgDrag, CN_DRAGAFTER with CMA_FIRST in its ordered text view,
/// DrgSetDragImage, CN_DROP inserting a record, DrgFreeDraginfo refused
/// during the drop), from that record onto the client's left half
/// (CN_INITDRAG, DOR_NEVERDROP, DM_DRAGLEAVE, NULLHANDLE), and in a value set
/// from its draggable item onto its droponable one (VN_INITDRAG,
/// VN_DRAGOVER, VN_DROP with the items' rows and columns). The full run
/// adds two drags ended by F1: DM_DROPHELP on the client, and
/// VN_DROPHELP from the value set to its owner.
const DRAG_STEPS: &str = "\
    1000 rdrag 152 467 352 467\n\
    1800 rdrag 322 319 130 520\n\
    2400 rdrag 154 367 239 367\n";

/// A fourth drag within the client's left half, F1 pressed during it
/// (`dragkey`, which does not wait for the drag to end): it
/// ends without a drop and the client is posted DM_DROPHELP with the
/// DRAGINFO, which it reads after the source freed it.
#[test]
fn gui_pm_drag_test_drags_and_drops() {
    let steps = format!("{DRAG_STEPS}3200 rdrag 152 467 182 467 2000\n3800 dragkey f1\n\
                         6000 rdrag 152 467 239 367 2000\n7800 dragkey f1\n10000 key alt+f4\n12500 quit\n");
    assert_scripted_checks_pass("samples/pm_drag_test/pm_drag_test.exe", "pm_drag_test", 58, &steps);
}

/// pm_lazydrag_test: the lazy drag (ADR-0045 addendum). The client
/// (screen (102, 567) its (0, 0)) picks objects up on Alt+button 2
/// (WM_PICKUP, DrgLazyDrag, DrgReallocDraginfo for the second); the
/// pointer then moves freely over the "Target" window (screen x 352–472,
/// y 367–517), which gets DM_DRAGOVER and WM_MOUSEMOVE; Ctrl+button 2
/// drops there (DM_DROP with DO_COPY, DM_DROPNOTIFY to the source); a
/// third pick-up is cancelled with the "Cancel" button (DrgCancelLazyDrag)
/// and a fourth dropped with "Drop" (DrgLazyDrop, DO_MOVE).
const LAZYDRAG_STEPS: &str = "\
    1000 alt+rclick 152 417\n\
    1300 alt+rclick 162 427\n\
    1600 move 300 300\n\
    1800 move 412 442\n\
    2000 move 415 445\n\
    2400 ctrl+rclick 415 445\n\
    2800 alt+rclick 152 417\n\
    3000 click 162 532\n\
    3300 alt+rclick 152 417\n\
    3500 click 252 532\n\
    4000 key alt+f4\n\
    5500 quit\n";

#[test]
fn gui_pm_lazydrag_test_picks_up_and_drops() {
    assert_scripted_checks_pass("samples/pm_lazydrag_test/pm_lazydrag_test.exe", "pm_lazydrag_test", 29, LAZYDRAG_STEPS);
}

/// pm_lazydrag_test on the in-process desktop (`WARPINE_DESKTOP=local`).
#[test]
fn gui_pm_lazydrag_test_on_the_local_desktop() {
    assert_scripted_checks_pass_env("samples/pm_lazydrag_test/pm_lazydrag_test.exe", "pm_lazydrag_test", 29,
                                    LAZYDRAG_STEPS, &[("WARPINE_DESKTOP", "local")]);
}

/// pm_widemenu_test: pull-downs as wide as their items (PM Reference:
/// WM_MEASUREITEM gives "the height and width of an item"). The "Wide"
/// menu (screen 125, 298) opens a pull-down of a long text item and an
/// owner-drawn one measured 260 pels wide; a click on the long item at
/// x 370, far past where a 120-pel pull-down ended, chooses it.
#[test]
fn gui_pm_widemenu_test_sizes_pulldowns_to_their_items() {
    assert_scripted_checks_pass("samples/pm_widemenu_test/pm_widemenu_test.exe", "pm_widemenu_test", 4,
                                "1200 click 125 298\n1700 click 370 318\n2400 key alt+f4\n3500 quit\n");
}

/// pm_widemenu_test on the in-process desktop (`WARPINE_DESKTOP=local`).
#[test]
fn gui_pm_widemenu_test_on_the_local_desktop() {
    assert_scripted_checks_pass_env("samples/pm_widemenu_test/pm_widemenu_test.exe", "pm_widemenu_test", 4,
                                    "1200 click 125 298\n1700 click 370 318\n2400 key alt+f4\n3500 quit\n",
                                    &[("WARPINE_DESKTOP", "local")]);
}

/// pm_widemenu_test's picture: the open "Wide" pull-down as wide as its
/// long item with its key text, the owner's teal bar across it.
#[test]
fn gui_pm_widemenu_test_matches_golden() {
    check_gui_golden("pm_widemenu_test", "samples/pm_widemenu_test/pm_widemenu_test.exe",
                     "1200 click 125 298\n1800 dump {dump}\n1900 quit\n");
}

/// pm_mleundo_test: an MLE's undo history (ADR-0174): OS/2's single undo
/// by default (a second MLM_UNDO redoes), and with MLM_WRPSETUNDOLEVELS
/// three changes stepped back and forward (MLM_WRPREDO), a new change
/// ending redo, MLM_RESETUNDO forgetting it all.
#[test]
fn gui_pm_mleundo_test_keeps_an_undo_history() {
    assert_sample_checks_pass("samples/pm_mleundo_test/pm_mleundo_test.exe", "pm_mleundo_test", 16);
}

/// pm_picbutton_test: push buttons with pictures (PM Reference: BS_ICON,
/// BS_MINIICON, BS_BITMAP, BS_TEXT, BS_NOBORDER; BTNCDATA.hImage). Clicks
/// on the icon button (screen 146, 363) and the borderless one (364, 375)
/// give WM_COMMAND, the second taking no focus; the disabled one (404, 375)
/// gives none.
const PICBUTTON_STEPS: &str = "\
    800 click 146 363\n\
    1100 click 364 375\n\
    1400 click 404 375\n";

#[test]
fn gui_pm_picbutton_test_clicks_picture_buttons() {
    assert_scripted_checks_pass("samples/pm_picbutton_test/pm_picbutton_test.exe", "pm_picbutton_test", 7,
                                &format!("{PICBUTTON_STEPS}1900 key alt+f4\n3500 quit\n"));
}

/// pm_picbutton_test's picture: the information icon, the warning
/// mini-icon above "Warn", the red-square bit map, the borderless question
/// mini-icon and the stippled (disabled) error mini-icon.
#[test]
fn gui_pm_picbutton_test_matches_golden() {
    check_gui_golden("pm_picbutton_test", "samples/pm_picbutton_test/pm_picbutton_test.exe",
        &format!("{PICBUTTON_STEPS}1700 dump {{dump}}\n1900 quit\n"));
}

/// pm_cnrlazy_test: the lazy drag between containers (PM Reference,
/// ADR-0045 addendum). Alt+button 2 over the source container's "alpha"
/// (screen 140, 315) and over its white space (140, 440) give the owner
/// CN_PICKUP with the record and with NULL; the owner marks the record
/// CRA_PICKED and calls DrgLazyDrag; over the target container's "bin"
/// (342, 315) it answers CN_DRAGOVER with DOR_DROP; Shift+button 2 drops
/// there: CN_DROPNOTIFY (not CN_DROP) with the CNRLAZYDRAGINFO, then
/// DM_DROPNOTIFY to the source.
const CNRLAZY_STEPS: &str = "\
    1000 alt+rclick 140 315\n\
    1300 alt+rclick 140 440\n\
    1600 move 300 300\n\
    1800 move 340 314\n\
    2000 move 342 315\n\
    2400 shift+rclick 342 315\n\
    3000 key alt+f4\n\
    4500 quit\n";

#[test]
fn gui_pm_cnrlazy_test_picks_up_from_and_drops_on_containers() {
    assert_scripted_checks_pass("samples/pm_cnrlazy_test/pm_cnrlazy_test.exe", "pm_cnrlazy_test", 15, CNRLAZY_STEPS);
}

/// pm_cnrlazy_test on the in-process desktop (`WARPINE_DESKTOP=local`).
#[test]
fn gui_pm_cnrlazy_test_on_the_local_desktop() {
    assert_scripted_checks_pass_env("samples/pm_cnrlazy_test/pm_cnrlazy_test.exe", "pm_cnrlazy_test", 15,
                                    CNRLAZY_STEPS, &[("WARPINE_DESKTOP", "local")]);
}

/// pm_drag_test's picture: the dark source half of the client with the
/// value set, and the container holding the dropped "dropped.txt" record.
#[test]
fn gui_pm_drag_test_matches_golden() {
    check_gui_golden("pm_drag_test", "samples/pm_drag_test/pm_drag_test.exe",
        &format!("{DRAG_STEPS}3100 dump {{dump}}\n3200 quit\n"));
}

/// pm_dropfiles_test: files dragged and dropped (ADR-0068). The guest
/// checks DrgQueryDraginfoPtr / DrgQueryDraginfoPtrFromHwnd /
/// DrgReallocDraginfo; the steps drop the host file behind C:\DROPME.TXT
/// on the client's right half (DM_DRAGOVER, DM_DROP, the file read through
/// its container and source names), a host directory outside the drives
/// (nothing arrives) and the file on the left half (refused, DM_DRAGLEAVE);
/// drag with Ctrl held from the left half to the right (DrgDragFiles,
/// DO_COPY, TRUE); click button 2 on a child window and drag inside it
/// (WM_CONTEXTMENU, WM_BEGINDRAG and WM_ENDDRAG passed on to its owner by
/// WinDefWindowProc); press Alt+F8, set as SV_BEGINDRAGKB (WM_BEGINDRAG
/// with fPointer FALSE); drag twice with DrgDragFiles' fSourceRender
/// (DM_RENDERFILE, DM_FILERENDERED, DM_DRAGFILECOMPLETE with DF_SOURCE).
/// `{c}` is drive C's host directory.
const DROPFILES_STEPS: &str = "\
    1000 drop 352 467 {c}/DROPME.TXT\n\
    1300 drop 352 467 /etc\n\
    1600 drop 152 467 {c}/DROPME.TXT\n\
    2000 ctrl+rdrag 152 467 352 467\n\
    2600 rclick 170 340\n\
    2900 rdrag 150 340 200 335\n\
    3300 key alt+f8\n\
    3700 rdrag 152 467 352 467\n\
    4700 rdrag 152 467 352 467\n";

/// Run pm_dropfiles_test's session with drive C holding DROPME.TXT, with
/// extra environment `env`.
fn run_dropfiles_session(env: &[(&str, &str)]) {
    let home = tempfile::tempdir().expect("tempdir");
    let drive_c = home.path().join("warpine").join("drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::write(drive_c.join("DROPME.TXT"), "dropped!").unwrap();
    let steps = DROPFILES_STEPS.replace("{c}", drive_c.to_str().unwrap());
    let steps = format!("{steps}5700 key alt+f4\n7700 quit\n");
    let mut env = env.to_vec();
    env.push(("XDG_DATA_HOME", home.path().to_str().unwrap()));
    assert_scripted_checks_pass_env("samples/pm_dropfiles_test/pm_dropfiles_test.exe", "pm_dropfiles_test", 71,
                                    &steps, &env);
}

#[test]
fn gui_pm_dropfiles_test_drops_files_on_the_sessions_desktop() {
    run_dropfiles_session(&[]);
}

/// The same on the in-process desktop (`WARPINE_DESKTOP=local`), where the
/// renderer hands the drop to the window itself.
#[test]
fn gui_pm_dropfiles_test_drops_files_on_the_local_desktop() {
    run_dropfiles_session(&[("WARPINE_DESKTOP", "local")]);
}

/// pm_dropfiles_test's picture: the dark source half of the client with
/// the cyan child window in it.
#[test]
fn gui_pm_dropfiles_test_matches_golden() {
    check_gui_golden("pm_dropfiles_test", "samples/pm_dropfiles_test/pm_dropfiles_test.exe",
        "1500 dump {dump}\n1600 quit\n");
}

/// pm_charbundle_test: GpiSetAttrs / GpiQueryAttrs with a CHARBUNDLE set
/// and report the character mode, angle, shear, direction, alignment,
/// extra and break extra that the single GpiSetChar* calls use, reject
/// invalid values and reset to the defaults.
#[test]
fn gui_pm_charbundle_test_maps_the_character_bundle() {
    assert_sample_checks_pass("samples/pm_charbundle_test/pm_charbundle_test.exe", "pm_charbundle_test", 37);
}

/// pm_modal_filter_test: message-filter hooks in the modal loops of
/// WinMessageBox (MSGF_MESSAGEBOX: a swallowed, a changed message) and the
/// standard dialogs (MSGF_DIALOGBOX); FDM_FILTER / FDM_ERROR / FDM_VALIDATE
/// and FNTM_FILTERLIST (families and styles, by their FNTI_* field) /
/// FNTM_FACENAMECHANGED / FNTM_UPDATEPREVIEW sent to the dialog
/// procedures, which drive the dialogs themselves.
#[test]
fn gui_pm_modal_filter_test_filters_modal_loops_and_answers_standard_dialogs() {
    assert_sample_checks_pass("samples/pm_modal_filter_test/pm_modal_filter_test.exe", "pm_modal_filter_test", 33);
}

/// pm_combo_spin_test (same frame placement as pm_scroll_test: client from
/// screen (34, 52), PM y = 511 − screen y): clicks the drop-down arrow of
/// the CBS_DROPDOWN combination box (client (162..180, 348..370)) and the
/// second item of its dropped list (client y 314..330), the up arrow of the
/// numeric spin button (client (104..120, 212..224)), the down arrow of the
/// day spin button (client (244..260, 200..212)) and the second 24-pel item
/// of the owner-drawn list box (client y 130..154), then drops the
/// combination box again. Notifications (CBN_*, SPBN_*, LN_SELECT,
/// WM_MEASUREITEM / WM_DRAWITEM, BN_PAINT) and the values reached are
/// checked from the guest side.
const COMBO_SPIN_STEPS: &str = "\
    1000 click 205 152\n\
    1400 click 94 189\n\
    1800 click 146 293\n\
    2100 click 286 305\n\
    2400 click 94 369\n\
    2800 click 205 152\n";

#[test]
fn gui_pm_combo_spin_test_drops_picks_spins_and_owner_draws() {
    let steps = format!("{COMBO_SPIN_STEPS}3300 key alt+f4\n6000 quit\n");
    assert_scripted_checks_pass("samples/pm_combo_spin_test/pm_combo_spin_test.exe", "pm_combo_spin_test", 59, &steps);
}

/// pm_msg_hook_test: input, send, message-filter and help hooks on the
/// calling queue (a swallowed, a changed message; SMHSTRUCT; an inter-task
/// send from a second thread seen by WinInSendMsg), the destroy-window,
/// code-page changed and find-word hooks (round eight P2), WinPostQueueMsg,
/// WinBroadcastMsg (BMSG_FRAMEONLY through the frame's own procedure),
/// WinWaitMsg, WinWaitEventSem and WinRequestMutexSem.
#[test]
fn gui_pm_msg_hook_test_calls_hooks_and_broadcasts() {
    assert_sample_checks_pass("samples/pm_msg_hook_test/pm_msg_hook_test.exe", "pm_msg_hook_test", 126);
}

/// pm_combo_spin_test after the session: "Green" picked and the list
/// dropped again over the client, the spin buttons at 6 and "Sun", the
/// owner-drawn colour swatches with item 1 selected (drawn by the owner)
/// and item 3 drawn by the list box, the cyan user button.
#[test]
fn gui_pm_combo_spin_test_matches_golden() {
    check_gui_golden("pm_combo_spin_test", "samples/pm_combo_spin_test/pm_combo_spin_test.exe",
        &format!("{COMBO_SPIN_STEPS}3200 dump {{dump}}\n3300 quit\n"));
}

/// pm_stddlg_test: the Open dialog starts on "C:\STDDLG\*.TXT" with the
/// filter selected in its entry field: "beta.txt" replaces it and Enter
/// presses OK; the font dialog then has the focus on its name list: Down
/// picks the next family (IBM Plex Serif) and Enter is OK. Keys typed
/// before a dialog is up wait for it (type-ahead). The owner-drawn font
/// dialog after it is closed with Enter.
const STDDLG_STEPS: &str = "\
    2000 text beta.txt\n\
    2400 key enter\n\
    3400 key down\n\
    3800 key enter\n\
    5000 key enter\n";

/// pm_stddlg_test: WinFileDlg (subclassed by a dialog procedure that
/// passes on to WinDefFileDlgProc) returns the typed file in its on-disk
/// case and WinFontDlg the picked family and an FATTRS GpiCreateLogFont
/// takes; a font dialog with FNTS_OWNERDRAWPREVIEW has its owner draw the
/// sample (WM_DRAWITEM) and writes flStyleMask back; the spooler reports the PDF printer alone, SplQm* / DevOpenDC
/// (OD_QUEUED / OD_DIRECT) / DevEscape / DevPostDeviceModes fail with the
/// documented errors — checked from the guest side.
#[test]
fn gui_pm_stddlg_test_picks_a_file_and_a_font() {
    let steps = format!("{STDDLG_STEPS}9000 quit\n");
    assert_scripted_checks_pass("samples/pm_stddlg_test/pm_stddlg_test.exe", "pm_stddlg_test", 56, &steps);
}

/// pm_stddlg_test: the Open dialog, centred on the desktop over the
/// program's window — file name, current directory, type and drive lists,
/// the directory and file lists, OK / Cancel.
#[test]
fn gui_pm_stddlg_test_open_dialog_matches_golden() {
    check_gui_golden("pm_stddlg_test", "samples/pm_stddlg_test/pm_stddlg_test.exe",
        "6000 dump {dump}\n6100 quit\n");
}

/// pm_presparam_test: presentation parameters (WinSetPresParam /
/// WinQueryPresParam with inheritance and colour indices /
/// WinRemovePresParam, the PRESPARAMS of WinCreateWindow and of a dialog
/// template, WM_PRESPARAMCHANGED), built-in controls drawn in them, the
/// SS_* static styles, class styles (CS_SIZEREDRAW, CS_SYNCPAINT,
/// CS_CLIPCHILDREN), WM_ERASEBACKGROUND and WinLockWindowUpdate.
#[test]
fn gui_pm_presparam_test_checks_presentation_parameters_and_painting() {
    assert_sample_checks_pass("samples/pm_presparam_test/pm_presparam_test.exe", "pm_presparam_test", 56);
}

/// pm_ctlpp_test: a slider's ribbon strip, button arrows and shaft and arm
/// edges, a value set's item borders and selection box, and a circular
/// slider's ticks, knob and buttons in their presentation parameters (the
/// PM Guide's tables), counted in a screen dump.
#[test]
fn gui_pm_ctlpp_test_colours_a_slider_and_a_value_set() {
    let sample = "samples/pm_ctlpp_test/pm_ctlpp_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = dir.path().join("ctl.ppm");
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("2000 dump {}\n2200 quit\n", dump.display())).unwrap();
    let out = run_gui_script(sample, &script, true);
    assert!(!out.contains("FAIL") && out.contains("pm_ctlpp_test: done 9/9"), "{out}");
    let desktop = parse_ppm(&std::fs::read(&dump).expect("the screen dump"));
    let count = |rgb: u32| (0..desktop.1).flat_map(|y| (0..desktop.0).map(move |x| (x, y)))
        .filter(|&(x, y)| gui_pixel(&desktop, x, y) == rgb).count();
    assert!(count(0x00C000) > 800, "the ribbon: {} green pels", count(0x00C000));
    assert!(count(0xFF0000) > 6, "the arrows: {} red pels", count(0xFF0000));
    assert!(count(0x0000FF) > 1000, "the borders: {} blue pels", count(0x0000FF));
    assert!(count(0xFF00FF) > 200, "the selection: {} magenta pels", count(0xFF00FF));
    assert!(count(0xFFFF00) > 100 && count(0x000080) > 100, "the slider's edges: {} yellow, {} navy pels",
            count(0xFFFF00), count(0x000080));
    assert!(count(0xFF8000) > 20, "the circular slider's ticks and knob: {} orange pels", count(0xFF8000));
    assert!(count(0x00FFFF) > 50, "its buttons: {} cyan pels", count(0x00FFFF));
}

/// pm_background_test: controls over backgrounds of the program's choice
/// (ADR-0208): a dark navy PP_BACKGROUNDCOLOR behind one frame's controls,
/// a tiled checkerboard WRP_PP_BACKGROUNDIMAGE behind the other's, the
/// sample's checks of the attribute, then the screen holds the navy and the
/// picture's black and white, and white text (the default labels over
/// navy, WCAG 1.4.3).
#[test]
fn gui_pm_background_test_draws_colours_and_wallpapers_behind_controls() {
    let sample = "samples/pm_background_test/pm_background_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = dir.path().join("background.ppm");
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("2000 dump {}\n2200 quit\n", dump.display())).unwrap();
    let out = run_gui_script(sample, &script, true);
    assert!(!out.contains("FAIL") && out.contains("pm_background_test: done 10/10"), "{out}");
    let desktop = parse_ppm(&std::fs::read(&dump).expect("the screen dump"));
    let count_in = |x0: usize, x1: usize, rgb: u32| (0..desktop.1).flat_map(|y| (x0..x1.min(desktop.0)).map(move |x| (x, y)))
        .filter(|&(x, y)| gui_pixel(&desktop, x, y) == rgb).count();
    // The left frame lies at x 20..360, the right one at 380..720.
    assert!(count_in(20, 360, 0x000040) > 20_000, "the navy: {} pels", count_in(20, 360, 0x000040));
    assert!(count_in(20, 360, 0xFFFFFF) > 100, "white labels over navy: {} pels", count_in(20, 360, 0xFFFFFF));
    assert!(count_in(380, 720, 0x000000) > 10_000 && count_in(380, 720, 0xFFFFFF) > 10_000,
            "the checkerboard: {} black, {} white pels", count_in(380, 720, 0x000000), count_in(380, 720, 0xFFFFFF));
}

/// The palette's script: a drag of the Red swatch (button 2) onto the
/// sample's left frame (its client: a label lets the pointer through),
/// then Beige by End, Enter (Apply to...), Down (the second window listed,
/// the left frame, below the active right one) and Enter.
const PALETTE_STEPS: &str = "6000 rdrag 174 259 60 449 1500\n8500 click 600 330\n8800 key end\n9100 key enter\n10000 key down\n10300 key enter\n";
/// Two swatches dragged onto the font dialog's sample.
const SAMPLE_DROP_STEPS: &str = "6000 rdrag 174 259 400 440 1000\n7800 rdrag 270 259 400 440 1000\n";
/// What pm_extras_test says of them: CLR_RED, then the RGB value or CLR_* of
/// Purple, both CLRC_BACKGROUND (2); OK leaves the text CLR_BLACK (-1).
const SAMPLE_DROP_SAID: [&str; 3] = ["pm_extras_test: told 2 2", "pm_extras_test: told 11 2", "pm_extras_test: written -1 11"];
const PALETTE_DROPPED: u32 = 0xFF0000;
const PALETTE_APPLIED: u32 = 0xF5F5DC;

/// pm_background_test once looked at: the navy frame with white labels and
/// the outlined navy text, the checkerboard frame with outlined labels, a
/// scaled checkerboard in its entry field and a plain list box.
#[test]
fn gui_pm_background_test_matches_golden() {
    check_gui_golden("pm_background_test", "samples/pm_background_test/pm_background_test.exe",
                     "2000 dump {dump}\n2100 quit\n");
}

/// pm_chrome_font_test: a title bar's and a menu bar's PP_FONTNAMESIZE
/// (the menu's items laid out in its font) and a WinPopupMenu menu in its
/// own PP_MENUBACKGROUNDCOLOR (counted in a screen dump while it is open)
/// and PP_FONTNAMESIZE; a pop-up's rows growing with a larger font (round
/// seven P5).
#[test]
fn gui_pm_chrome_font_test_fonts_the_bars_and_colours_a_popup() {
    let sample = "samples/pm_chrome_font_test/pm_chrome_font_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = dir.path().join("chrome.ppm");
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("2000 dump {}\n2200 quit\n", dump.display())).unwrap();
    let out = run_gui_script(sample, &script, true);
    assert!(!out.contains("FAIL") && out.contains("pm_chrome_font_test: done 15/15"), "{out}");
    let desktop = parse_ppm(&std::fs::read(&dump).expect("the screen dump"));
    let green = (0..desktop.1).flat_map(|y| (0..desktop.0).map(move |x| (x, y)))
        .filter(|&(x, y)| gui_pixel(&desktop, x, y) == 0x00C000).count();
    // A pop-up of two rows, about 64 by 32 pels.
    assert!(green > 1000, "the pop-up's face: {green} green pels");
}

/// pm_chrome_pp_test: a frame's title bar and menu bar in its presentation
/// parameters (PP_ACTIVETEXTBGNDCOLOR / PP_ACTIVETEXTFGNDCOLOR on the frame,
/// inherited by its title bar; PP_MENUBACKGROUNDCOLOR /
/// PP_MENUFOREGROUNDCOLOR on its menu): the sample's checks, then the
/// screen holds the title bar's green and its yellow text, and the menu
/// bar's blue and its white text, in the frame's top rows.
#[test]
fn gui_pm_chrome_pp_test_colours_the_title_and_menu_bars() {
    let sample = "samples/pm_chrome_pp_test/pm_chrome_pp_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let dump = dir.path().join("chrome.ppm");
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("2000 dump {}\n2200 quit\n", dump.display())).unwrap();
    let out = run_gui_script(sample, &script, true);
    assert!(!out.contains("FAIL") && out.contains("pm_chrome_pp_test: done 6/6"), "{out}");
    let desktop = parse_ppm(&std::fs::read(&dump).expect("the screen dump"));
    let count = |rgb: u32| (0..desktop.1).flat_map(|y| (0..desktop.0).map(move |x| (x, y)))
        .filter(|&(x, y)| gui_pixel(&desktop, x, y) == rgb).count();
    // A title bar about 400 by 18 pels, a menu bar about 400 by 20.
    assert!(count(0x00C000) > 4000, "the title bar's face: {} green pels", count(0x00C000));
    assert!(count(0xFFFF00) > 30, "the title's text: {} yellow pels", count(0xFFFF00));
    assert!(count(0x0000C0) > 4000, "the menu bar's face: {} blue pels", count(0x0000C0));
}

/// pm_presparam_test once checked: red Courier text, the rectangle,
/// halftone and frame statics, the information icon and the green bitmap,
/// the yellow button and cyan entry field, the magenta group box, and the
/// dialog with its red label in the template's smaller font.
#[test]
fn gui_pm_presparam_test_matches_golden() {
    check_gui_golden("pm_presparam_test", "samples/pm_presparam_test/pm_presparam_test.exe",
                     "2000 dump {dump}\n2100 quit\n");
}

/// pm_create_test (round twelve P1): WM_CREATE's CREATESTRUCT from
/// WinCreateWindow and WinCreateStdWindow, a client answering TRUE failing
/// WinCreateStdWindow, and a dialog template's items of the program's
/// classes getting WM_CREATE before WM_INITDLG, the refusing one left out.
#[test]
fn gui_pm_create_test_gives_createstruct_and_honours_a_refusal() {
    assert_sample_checks_pass("samples/pm_create_test/pm_create_test.exe", "pm_create_test", 58);
}

/// pm_ctldata_test: a wrc dialog whose slider and value set take SLDCDATA /
/// VSCDATA from CTLDATA, VN_HELP from a value set, and a circular slider
/// asking its owner for the background (CSN_QUERYBACKGROUNDCOLOR).
#[test]
fn gui_pm_ctldata_test_reads_control_data_and_asks_the_owner() {
    assert_sample_checks_pass("samples/pm_ctldata_test/pm_ctldata_test.exe", "pm_ctldata_test", 8);
}

/// pm_slider_valueset_test (same frame placement as pm_scroll_test: client
/// from screen (34, 52), PM y = 511 − screen y): slider 10 at client
/// (20, 330) 300 × 60 has its shaft across client y 360, its two buttons at
/// client x 22..54 and increments 40 pels apart from client x 56. The
/// session clicks the shaft right of the arm (→ 40), drags the arm from
/// client x 100 to 207 (snaps to 160), clicks the right button (→ 200),
/// presses Left (→ 160) and Shift+Right (→ the detent at 180); clicks item
/// (2, 3) of value set 20 (client (20, 40) 240 × 100, 2 × 4 items) and
/// presses Right, double-clicks its item (1, 1) and clicks the leftmost item
/// of the right-to-left value set 21 (column 3). Notifications (SLN_*,
/// VN_*) and owner drawing (WM_DRAWITEM for the slider arm and a value set
/// item) are checked from the guest side.
const SLIDER_VALUESET_STEPS: &str = "\
    1000 click 204 151\n\
    1300 drag 134 151 241 151\n\
    1800 click 79 151\n\
    2100 key left\n\
    2300 key shift+right\n\
    2600 click 198 444\n\
    2900 key right\n\
    3200 dblclick 80 394\n\
    3600 click 324 451\n";

#[test]
fn gui_pm_slider_valueset_test_drags_steps_and_selects() {
    let steps = format!("{SLIDER_VALUESET_STEPS}4000 key alt+f4\n7000 quit\n");
    assert_scripted_checks_pass("samples/pm_slider_valueset_test/pm_slider_valueset_test.exe",
                                "pm_slider_valueset_test", 104, &steps);
}

/// pm_slider_valueset_test after the session: slider 10 on its detent at
/// 180 with the ribbon strip up to it, the progress slider at 6 of 10, the
/// owner-drawn red arm, the vertical slider with scale 2 on the left, the
/// colour grid with item (1, 1) selected, the owner-drawn colour-index
/// item and "Three" selected with the dotted cursor.
#[test]
fn gui_pm_slider_valueset_test_matches_golden() {
    check_gui_golden("pm_slider_valueset_test", "samples/pm_slider_valueset_test/pm_slider_valueset_test.exe",
        &format!("{SLIDER_VALUESET_STEPS}3900 dump {{dump}}\n4000 quit\n"));
}

/// pm_codepage_test: PM text follows the message queue's codepage
/// (WinSetCp, including CP1004, which DosSetProcessCp refuses), WinQueryCpList
/// lists the queue codepages, and a presentation space starts with its queue's
/// codepage (GpiQueryCp) until GpiSetCp changes it.
#[test]
fn gui_pm_codepage_test_follows_the_queue_codepage() {
    assert_sample_checks_pass("samples/pm_codepage_test/pm_codepage_test.exe", "pm_codepage_test", 21);
}

/// pm_audio_test: DosBeep and MMPM/2 waveaudio played through the main-thread
/// SDL3 audio service (dummy audio driver): playback blocks for the file's
/// length with "wait", "notify" posts MM_MCINOTIFY, aliases and the
/// mciSendCommand parameter blocks follow the toolkit headers, and
/// mciGetErrorString answers at mmpm2.lib's ordinal (MDM 3).
#[test]
fn gui_pm_audio_test_plays_through_the_audio_service() {
    assert_sample_checks_pass("samples/pm_audio_test/pm_audio_test.exe", "pm_audio_test", 30);
}

/// A package's `sound` grant (ADR-0165 addendum): pm_audio_test, packed
/// with it, plays as on its own; packed without it, its process gets no
/// audio (DosBeep returns at once, mciPlay fails), as without a backend.
#[test]
fn a_package_without_the_sound_grant_plays_nothing() {
    let sample = "samples/pm_audio_test/pm_audio_test.exe";
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping a_package_without_the_sound_grant_plays_nothing: KVM or {sample} not available");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    std::fs::write(&script, "5000 quit\n").unwrap();
    let run = |name: &str, devices: &str| {
        let pkg = dir.path().join(name);
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(sample_path(sample), pkg.join("APP.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), format!("[package]\nid = \"org.warpine.tests.{name}\"\nname = \"Audio\"\nversion = \"1\"\n\
                                                    program = \"APP.EXE\"\n[permissions]\ndevices = [{devices}]\n")).unwrap();
        let wap = dir.path().join(format!("{name}.wap"));
        let out = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
        assert!(out.status.success(), "wap build: {}", String::from_utf8_lossy(&out.stderr));
        run_gui_script_env(&wap.to_string_lossy(), &script, true, &[])
    };
    let granted = run("sound", "\"sound\"");
    assert!(granted.contains("pm_audio_test: done") && !granted.contains("FAIL"), "with the grant:\n{granted}");
    let kept = run("silent", "");
    // (It stops before its end: the notification it waits for never comes.)
    assert!(kept.contains("pm_audio_test: open with alias: ok"), "without the grant:\n{kept}");
    assert!(kept.lines().any(|l| l.contains("DosBeep") && l.contains("FAIL")), "DosBeep did not block:\n{kept}");
    assert!(kept.lines().any(|l| l.contains("play wait: FAIL got 5010")), "mciPlay played:\n{kept}");
}

// Colours the compositor draws with (`src/gui/sdl_renderer.rs`).
const GUI_DESKTOP_BG: u32 = 0x00_8080;
const GUI_TITLE_ACTIVE: u32 = 0x40_0080;
const GUI_WHITE: u32 = 0xFF_FFFF;

/// `drag` on the title bar moves the frame: the default 640×480 frame sits at
/// desktop (32, 32) with a 20-px title bar, and is dragged by (+200, +200).
/// Checked on the pixels themselves, before and after, so the test fails if
/// the drag does nothing, lands elsewhere, or leaves the old image behind.
#[test]
fn gui_drag_title_bar_moves_window() {
    check_drag_title_bar_moves_window(&[]);
}

fn check_drag_title_bar_moves_window(env: &[(&str, &str)]) {
    let sample = "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe";
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping gui_drag_title_bar_moves_window: KVM or {sample} not available");
        return;
    }
    let dumps = run_gui_sample_dumps_env(sample,
        "1500 dump {dump0}\n1600 drag 300 42 500 242\n2600 dump {dump1}\n2700 quit\n", 2, env);
    let (before, after) = (&dumps[0], &dumps[1]);

    // Before: title bar across y 32..52, client below, bare desktop elsewhere.
    assert_eq!(gui_pixel(before, 600, 42), GUI_TITLE_ACTIVE, "title bar at its initial position");
    assert_eq!(gui_pixel(before, 600, 242), GUI_WHITE, "client area under the initial title bar");
    assert_eq!(gui_pixel(before, 800, 600), GUI_DESKTOP_BG, "desktop right of / below the frame");

    // After: the frame spans x 232..872 from y 232; its title bar is 200 px lower.
    // Left of the centred title text (ADR-0140), past the system menu.
    assert_eq!(gui_pixel(after, 300, 242), GUI_TITLE_ACTIVE, "title bar at the new position");
    assert_eq!(gui_pixel(after, 800, 242), GUI_TITLE_ACTIVE, "title bar reaches the new right edge");
    assert_eq!(gui_pixel(after, 800, 600), GUI_WHITE, "client area moved with the frame");
    // Clear of the frame's shadow too (ADR-0195: it reaches 16 pels left).
    for (x, y) in [(600, 42), (100, 42), (100, 400), (600, 220), (200, 600)] {
        assert_eq!(gui_pixel(after, x, y), GUI_DESKTOP_BG,
            "({x}, {y}) should show the desktop once the frame has left");
    }
}

/// `drag` on a sizing border resizes the frame: the right edge of the
/// FCF_SIZEBORDER frame of pm_controls_test (x 32..672) is pulled 100 px to
/// the right, so title bar and client extend to x ≈ 772 and no further.
#[test]
fn gui_drag_sizing_border_resizes_window() {
    check_drag_sizing_border_resizes_window(&[]);
}

fn check_drag_sizing_border_resizes_window(env: &[(&str, &str)]) {
    let sample = "samples/pm_controls_test/pm_controls_test.exe";
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping gui_drag_sizing_border_resizes_window: KVM or {sample} not available");
        return;
    }
    let dumps = run_gui_sample_dumps_env(sample,
        "1500 dump {dump0}\n1600 drag 669 300 769 300\n2600 dump {dump1}\n2700 quit\n", 2, env);
    let (before, after) = (&dumps[0], &dumps[1]);

    assert_eq!(gui_pixel(before, 600, 42), GUI_TITLE_ACTIVE, "title bar before the resize");
    assert_eq!(gui_pixel(before, 700, 42), GUI_DESKTOP_BG, "desktop right of the frame");
    assert_eq!(gui_pixel(before, 720, 300), GUI_DESKTOP_BG, "desktop right of the frame");

    assert_eq!(gui_pixel(after, 700, 42), GUI_TITLE_ACTIVE, "title bar grew to the right");
    assert_ne!(gui_pixel(after, 720, 300), GUI_DESKTOP_BG, "frame now covers the widened area");
    assert_eq!(gui_pixel(after, 790, 300), GUI_DESKTOP_BG, "frame grew by the drag distance only");
    assert_eq!(gui_pixel(after, 790, 42), GUI_DESKTOP_BG, "frame grew by the drag distance only");
    // The left edge did not move.
    // Past the frame's shadow (ADR-0195: it reaches 16 pels left).
    assert_eq!(gui_pixel(after, 10, 300), GUI_DESKTOP_BG, "left edge stayed in place");
    assert_eq!(gui_pixel(after, 200, 42), gui_pixel(before, 200, 42), "left part of the title bar unchanged");
}

/// Editing built-in controls end to end: click an entry field and type
/// (including a shifted and a non-ASCII character), Home then more text at the
/// start, then click the multi-line field and add a line. The sample ends
/// itself 3 s after start, so every step happens before that.
#[test]
fn gui_typing_into_controls_matches_golden() {
    check_gui_golden("pm_controls_typing", "samples/pm_controls_test/pm_controls_test.exe",
        "700 click 230 300\n900 text  Hello, W\u{f6}rld!\n1300 key home\n1400 text >>\n\
         1600 click 200 470\n1800 key enter\n1900 text three\n2500 dump {dump}\n2600 quit\n");
}

/// Inline preedit (ADR-0197): an input method's composition shows
/// underlined at the entry field's caret, over the window, and the program
/// sees nothing of it; once committed (`text`), the field holds the text and
/// the composition is gone.
#[test]
fn gui_an_input_methods_composition_shows_at_the_caret() {
    let sample = "samples/pm_controls_test/pm_controls_test.exe";
    if !kvm_available() || !sample_exists(sample) {
        eprintln!("skipping: KVM or {sample} not available");
        return;
    }
    // café: codepage 437 has é, so the commit lands in the field.
    let steps = "700 click 230 300\n900 text Hi\n1200 compose caf\u{e9}\n1600 dump {dump0}\n\
                 1700 text caf\u{e9}\n2100 dump {dump1}\n2200 quit\n";
    // Through the desktop server (Input::Compose, protocol 24), then the
    // in-process desktop: the same pictures.
    for (env, writes) in [(&[][..], true), (&[("WARPINE_DESKTOP", "local")][..], false)] {
        let frames = run_gui_sample_dumps_env(sample, steps, 2, env);
        let (w, h, composing) = &frames[0];
        let (_, _, committed) = &frames[1];
        assert_ne!(composing, committed, "the composition is drawn, then gone once committed ({env:?})");
        assert_matches_golden("pm_preedit_composing", *w, *h, composing, writes);
        assert_matches_golden("pm_preedit_committed", *w, *h, committed, writes);
    }
}

/// Round six (ADR-0197 addendum): the composition takes the control's own
/// colours: in pm_presparam_test's cyan entry field (its
/// PP_BACKGROUNDCOLOR) it is drawn on cyan, not on white.
#[test]
fn gui_a_composition_takes_the_controls_colours() {
    check_gui_golden("pm_preedit_presparam", "samples/pm_presparam_test/pm_presparam_test.exe",
                     "1500 click 230 159\n1800 compose kana\n2200 dump {dump}\n2300 quit\n");
}

/// Round six (ADR-0197 addendum): in a VIO window the composition shows
/// at the cursor's cell, in the cells' monospaced face, light grey on
/// black; the program sees nothing of it.
#[test]
fn gui_a_vio_windows_composition_shows_at_its_cursor() {
    let sample = "samples/vio_box_test/vio_box_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script(sample, Some("window"), &["screen"], |d| {
        format!("2000 compose kana\n2500 dump {}\n2600 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = frames.remove(0);
    assert_matches_golden("vio_preedit", w, h, &rgb, true);
}

/// A frame being moved from the keyboard (Alt+F7) shows no text cursor:
/// after typing into pm_controls_test's multi-line field, the desktop
/// before Alt+F7 and while the move runs differ only in a few pels (the
/// caret), and Enter, which keeps the frame where it is, brings the caret
/// back.
#[test]
fn gui_a_tracked_frame_hides_its_cursor() {
    let sample = "samples/pm_controls_test/pm_controls_test.exe";
    if !can_run(sample) { return; }
    let dumps = run_gui_sample_dumps_env(sample,
        "700 click 200 470\n900 text three\n1300 dump {dump0}\n1400 key alt+f7\n1700 dump {dump1}\n\
         1800 key enter\n2100 dump {dump2}\n2200 quit\n", 3, &[]);
    let differing = |a: &[u8], b: &[u8]| a.chunks(3).zip(b.chunks(3)).filter(|(x, y)| x != y).count();
    let (before, tracking, after) = (&dumps[0].2, &dumps[1].2, &dumps[2].2);
    let hidden = differing(before, tracking);
    assert!(hidden > 0 && hidden < 64, "only the caret's pels differ while tracking: {hidden}");
    assert_eq!(differing(before, after), 0, "the caret is back once the move ends");
}

/// The pointer takes a keyboard move over (round seven P4, ADR-0089
/// addendum): after Alt+F7 on pm_controls_test's frame, the pointer moving
/// (40, 30) pels on the screen moves the frame as far; Enter keeps it
/// there. The frame's pels are found shifted by that much.
#[test]
fn gui_the_pointer_takes_a_keyboard_move_over() {
    let sample = "samples/pm_controls_test/pm_controls_test.exe";
    if !can_run(sample) { return; }
    let dumps = run_gui_sample_dumps_env(sample,
        "1000 dump {dump0}\n1100 key alt+f7\n1400 move 300 300\n1500 move 340 330\n\
         1700 key enter\n2000 dump {dump1}\n2100 quit\n", 2, &[]);
    let (w, before, after) = (dumps[0].0, &dumps[0].2, &dumps[1].2);
    let px = |d: &[u8], x: usize, y: usize| -> [u8; 3] { let i = (y * w + x) * 3; [d[i], d[i + 1], d[i + 2]] };
    // A block inside the frame, away from its edges.
    let same = |dx: usize, dy: usize| (150..250).flat_map(|y| (100..250).map(move |x| (x, y)))
        .filter(|&(x, y)| px(before, x, y) == px(after, x + dx, y + dy)).count();
    let (moved, stayed) = (same(40, 30), same(0, 0));
    assert!(moved > 14_000 && moved > stayed, "the frame followed the pointer: {moved} shifted, {stayed} in place");
}

/// A selection in an entry field: text typed after a click, then Shift+Home
/// selects back to the start and Shift+Right gives one character back; the
/// selected characters are drawn highlighted.
#[test]
fn gui_entry_field_selection_matches_golden() {
    check_gui_golden("pm_controls_selection", "samples/pm_controls_test/pm_controls_test.exe",
        "700 click 230 300\n900 key end\n1000 text  selected\n1300 key shift+home\n1400 key shift+right\n2500 dump {dump}\n2600 quit\n");
}

// ── Layered compositor ───────────────────────────────────────────────────────
//
// `WARPINE_COMPOSITOR=layered` keeps one texture per frame and draws them with
// the SDL renderer (on the dummy driver, SDL's software renderer). It must
// show the same desktop as the software compositor the golden files come
// from: frames, chrome, an open pull-down, overlapping frames, moves and
// resizes.

// These run in-process; the desktop server's own GPU path has its tests
// below (ADR-0161).
const LAYERED: &[(&str, &str)] = &[("WARPINE_COMPOSITOR", "layered"), ("WARPINE_DESKTOP", "local")];

#[test]
fn gui_layered_compositor_matches_golden_fonts() {
    check_gui_golden_env("pm_font_test", "samples/pm_font_test/pm_font_test.exe",
        "2500 dump {dump}\n2600 quit\n", LAYERED);
}

#[test]
fn gui_layered_compositor_matches_golden_pulldown() {
    check_gui_golden_env("pm_menu_pulldown", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n3000 dump {dump}\n3100 quit\n", LAYERED);
}

#[test]
fn gui_layered_compositor_matches_golden_dialog() {
    check_gui_golden_env("pm_menu_about_dialog", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n2500 click 62 80\n4000 dump {dump}\n4100 quit\n", LAYERED);
}

#[test]
fn gui_layered_compositor_matches_golden_dialog_controls() {
    check_gui_golden_env("pm_dialog_test", "samples/pm_dialog_test/pm_dialog_test.exe",
        &format!("{DIALOG_TEST_FILL_IN}4000 dump {{dump}}\n4100 quit\n"), LAYERED);
}

/// Built-in controls painted over the client's background.
#[test]
fn gui_layered_compositor_matches_golden_controls() {
    check_gui_golden_env("pm_controls_test", "samples/pm_controls_test/pm_controls_test.exe",
        "2500 dump {dump}\n2600 quit\n", LAYERED);
}

/// Typing changes small parts of a window that already has its texture,
/// so only the changed rows are uploaded (`Surface::take_changes`).
#[test]
fn gui_layered_compositor_matches_golden_typing() {
    check_gui_golden_env("pm_controls_typing", "samples/pm_controls_test/pm_controls_test.exe",
        "700 click 230 300\n900 text  Hello, W\u{f6}rld!\n1300 key home\n1400 text >>\n\
         1600 click 200 470\n1800 key enter\n1900 text three\n2500 dump {dump}\n2600 quit\n", LAYERED);
}

#[test]
fn gui_layered_compositor_matches_golden_shapes() {
    check_gui_golden_env("pm_shapes_test", "samples/pm_shapes_test/pm_shapes_test.exe",
        "2500 dump {dump}\n2600 quit\n", LAYERED);
}

/// WinScrollWindow moves pels inside a surface the layered compositor
/// already holds as a texture: the moved area must reach it (partial upload).
#[test]
fn gui_layered_compositor_matches_golden_paint() {
    check_gui_golden_env("pm_paint_test", "samples/pm_paint_test/pm_paint_test.exe",
        "2500 dump {dump}\n2600 quit\n", LAYERED);
}

/// Scroll bars repainted in place and the PM text cursor laid over a
/// texture that already exists (partial uploads with the cursor applied).
#[test]
fn gui_layered_compositor_matches_golden_scroll_bars_and_cursor() {
    check_gui_golden_env("pm_scroll_test", "samples/pm_scroll_test/pm_scroll_test.exe",
        &format!("{SCROLL_TEST_STEPS}3000 dump {{dump}}\n3100 quit\n"), LAYERED);
}

#[test]
fn gui_layered_compositor_moves_windows() {
    check_drag_title_bar_moves_window(LAYERED);
}

#[test]
fn gui_layered_compositor_resizes_windows() {
    check_drag_sizing_border_resizes_window(LAYERED);
}

// ── One session per login (ADR-0163) ─────────────────────────────────────────

/// Two PM programs started on their own (no Warpine parent, no
/// `WARPINE_PIPE_DIR`) in one login's runtime directory share one desktop
/// server: the first starts it, the second joins it, and the server's quit
/// ends both.
#[test]
fn independent_programs_share_one_desktop() {
    let sample = "samples/pm_icon_library_test/pm_icon_library_test.exe";
    if !can_run(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::set_permissions(dir.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let script = dir.path().join("session.script");
    std::fs::write(&script, "5000 quit\n").unwrap();
    let log = dir.path().join("desktop.log");
    let start = |scripted: bool| {
        let mut c = Command::new("timeout");
        c.arg("40").arg(warpine()).arg(sample_path(sample))
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .env("WARPINE_DESKTOP_LOG", &log)
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "info")
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if scripted { c.env("WARPINE_GUI_SCRIPT", &script); } else { c.env_remove("WARPINE_GUI_SCRIPT"); }
        c.spawn().expect("start a program")
    };
    let first = start(true);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let second = start(false);
    let (a, b) = (first.wait_with_output().unwrap(), second.wait_with_output().unwrap());
    for out in [&a, &b] {
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("pm_icon_library_test: done 8/8"), "{text}");
    }
    let started = std::fs::read_to_string(&log).unwrap_or_default().matches("desktop server: SDL video driver").count();
    assert_eq!(started, 1, "one desktop server for both programs");
}

/// OS/2 process ids are unique in the login session (ADR-0163 addendum):
/// a program started on its own while another runs does not take the
/// first program's id, 42, but the session's next one.
#[test]
fn independent_programs_get_their_own_process_ids() {
    let (pm, argv) = ("samples/pm_icon_library_test/pm_icon_library_test.exe", "samples/argv_test/argv_test.exe");
    if !can_run(pm) || !can_run(argv) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::set_permissions(dir.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let script = dir.path().join("session.script");
    std::fs::write(&script, "4000 quit\n").unwrap();
    let run = |sample: &str| {
        let mut c = Command::new("timeout");
        c.arg("30").arg(warpine()).arg(sample_path(sample))
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        c
    };
    let first = run(pm).env("WARPINE_GUI_SCRIPT", &script).spawn().expect("start the PM program");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let out = run(argv).env_remove("WARPINE_GUI_SCRIPT").output().expect("run argv_test");
    let _ = first.wait_with_output();
    let text = String::from_utf8_lossy(&out.stdout);
    let pid = text.lines().find_map(|l| l.split("pid=").nth(1)?.split(' ').next()?.parse::<u32>().ok());
    assert!(pid.is_some_and(|p| p != 42), "the second program took its own id:\n{text}");
}

/// login_share_test: two programs started on their own, with no Warpine
/// parent passing them anything, share a named block, shared event
/// semaphores and a named queue through the login session (ADR-0049 /
/// ADR-0050 / ADR-0163 addenda 2026-12-11); a program of a private
/// session finds none of them.
#[test]
fn independent_programs_share_memory_semaphores_and_queues() {
    const SAMPLE: &str = "samples/login_share_test/login_share_test.exe";
    if !can_run(SAMPLE) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::set_permissions(dir.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let run = |mode: &str| {
        let mut c = Command::new("timeout");
        c.arg("60").arg(warpine()).arg(sample_path(SAMPLE)).arg(mode)
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_THREAD_DIR")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    };
    let mut owner = run("owner").spawn().expect("start the owner");
    // Wait for its "ready" line before the others start.
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(owner.stdout.take().unwrap()));
    let mut seen = String::new();
    for line in lines.by_ref() {
        let line = line.expect("the owner's output");
        seen.push_str(&line);
        seen.push('\n');
        if line.ends_with("owner: ready") || line.contains(": done ") { break; }
    }
    assert!(seen.ends_with("owner: ready\n"), "the owner did not get ready:\n{seen}");
    let stranger = run("stranger").env("WARPINE_SESSION", "private").output().expect("run the stranger");
    let visitor = run("visitor").output().expect("run the visitor");
    let rest: Vec<String> = lines.map_while(Result::ok).collect();
    let status = owner.wait().expect("the owner ends");
    let owner_out = seen + &rest.join("\n");
    for (name, out) in [("stranger", &stranger), ("visitor", &visitor)] {
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && !text.contains("FAIL"), "{name}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
    }
    assert!(String::from_utf8_lossy(&visitor.stdout).contains("visitor: done 8/8"));
    assert!(String::from_utf8_lossy(&stranger.stdout).contains("stranger: done 3/3"));
    assert!(status.success() && owner_out.contains("owner: done 8/8"), "owner:\n{owner_out}");
}

// ── HiDPI (ADR-0159, step 2a) ────────────────────────────────────────────────
//
// A session at a scale draws its windows' client areas in host pixels as
// well (ADR-0159 step 2b): the desktop server composes them at the scale
// and the dump reads the cells' centres back as pels, so a scale has a
// golden picture of its own (looked at in host pixels with
// WARPINE_HOST_DUMP); a scripted click (in pels) lands where it does at 1x.

#[test]
fn gui_at_scale_two_matches_the_golden() {
    // The scale's own golden: this run writes it under WARPINE_UPDATE_GOLDEN.
    check_gui_golden_scaled("pm_font_test_scale2", "samples/pm_font_test/pm_font_test.exe",
        "2500 dump {dump}\n2600 quit\n", &[("WARPINE_SCALE", "2")], 2.0);
}

/// The GPU paths read the frame back in pels (code review 2026-12-05):
/// the desktop server's textures at 2x, drawn from the clients' pixmaps in
/// host pixels (ADR-0159 step 2b part 3), give the CPU path's picture.
#[test]
fn gui_server_textures_at_scale_two_match_the_golden() {
    check_gui_golden_env("pm_font_test_scale2", "samples/pm_font_test/pm_font_test.exe",
        "2500 dump {dump}\n2600 quit\n", &[("WARPINE_SCALE", "2"), ("WARPINE_COMPOSITOR", "layered")]);
}

#[test]
fn gui_at_a_fractional_scale_takes_clicks_in_pels() {
    // The text scale enlarges the system font and the title and menu bars
    // (ADR-0159 step 3), so the picture is the scales' own golden; the
    // click in pels still opens the File pull-down.
    check_gui_golden_scaled("pm_menu_pulldown_scaled", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n3000 dump {dump}\n3100 quit\n", &[("WARPINE_SCALE", "1.5"), ("WARPINE_TEXT_SCALE", "1.25")], 1.5);
}

/// The in-process desktop at a scale (`WARPINE_DESKTOP=local`, ADR-0159
/// step 2b part 3 and step 4) composes host pixels as the server does:
/// the same pictures, in pels and in host pixels, with both of its
/// compositors (the layered one read back in pels).
#[test]
fn gui_in_process_desktop_at_scale_two_matches_the_golden() {
    let steps = "2500 dump {dump}\n2600 quit\n";
    check_gui_golden_scaled("pm_font_test_scale2", "samples/pm_font_test/pm_font_test.exe", steps,
        &[("WARPINE_SCALE", "2"), ("WARPINE_DESKTOP", "local")], 2.0);
    check_gui_golden_env("pm_font_test_scale2", "samples/pm_font_test/pm_font_test.exe", steps,
        &[("WARPINE_SCALE", "2"), ("WARPINE_DESKTOP", "local"), ("WARPINE_COMPOSITOR", "layered")]);
}

#[test]
fn gui_in_process_desktop_at_a_fractional_scale_matches_the_golden() {
    check_gui_golden_scaled("pm_menu_pulldown_scaled", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n3000 dump {dump}\n3100 quit\n",
        &[("WARPINE_SCALE", "1.5"), ("WARPINE_TEXT_SCALE", "1.25"), ("WARPINE_DESKTOP", "local")], 1.5);
}

#[test]
fn gui_in_process_popup_cascades_at_scale_two_match_the_golden() {
    let steps = "1000 text p\n1200 key down\n1400 key right\n1600 key down\n1800 key down\n2000 key right\n2400 dump {dump}\n2500 quit\n";
    check_gui_golden_scaled("pm_popup_cascade_scale2", "samples/pm_popupcascade_test/pm_popupcascade_test.exe", steps,
        &[("WARPINE_SCALE", "2"), ("WARPINE_DESKTOP", "local")], 2.0);
    check_gui_golden_env("pm_popup_cascade_scale2", "samples/pm_popupcascade_test/pm_popupcascade_test.exe", steps,
        &[("WARPINE_SCALE", "2"), ("WARPINE_DESKTOP", "local"), ("WARPINE_COMPOSITOR", "layered")]);
}

/// A VIO window's text at a fractional scale: by default in IBM Plex Mono
/// at the host pixels (ADR-0178), with `WARPINE_VIO_FONT=unifont` Unifont
/// drawn at the next whole scale and reduced (ADR-0159 step 2b part 4).
/// Either way the text view holds the greys between the screen's black and
/// its light grey text (enlarged pels would hold those two alone), and the
/// two fonts give different pictures.
#[test]
fn vio_window_text_is_smooth_at_a_fractional_scale_in_either_font() {
    let text_at = |font: &str| -> Option<(std::collections::HashSet<u8>, Vec<u8>)> {
        let dir = tempfile::tempdir().expect("tempdir");
        let host = dir.path().join("host.ppm");
        let env = [("WARPINE_SCALE", "1.5"), ("WARPINE_HOST_DUMP", host.to_str().unwrap()), ("WARPINE_VIO_FONT", font)];
        let frames = run_vio_script_env("CMD.EXE", None, &env, &["screen"], |d| {
            format!("1500 text ver\n1700 key enter\n3000 dump {}\n3100 quit\n", d[0].display())
        })?;
        let (w, h, rgb) = &frames[0];
        // The text: its light grey pels' bounding box, in pels.
        let grey = |x: usize, y: usize| rgb[(y * w + x) * 3..(y * w + x) * 3 + 3] == [0xAA, 0xAA, 0xAA];
        let (mut x0, mut y0, mut x1, mut y1) = (*w, *h, 0, 0);
        for y in 0..*h { for x in 0..*w { if grey(x, y) { x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y); } } }
        assert!(x0 < x1 && y0 < y1, "{font}: the shell's text shows");
        let (hw, _, hrgb) = parse_ppm(&std::fs::read(&host).expect("a host-pixel dump"));
        let area: Vec<(usize, usize)> = ((y0 * 3 / 2)..=(y1 * 3 / 2)).flat_map(|y| ((x0 * 3 / 2)..=(x1 * 3 / 2)).map(move |x| (x, y))).collect();
        let levels = area.iter().map(|&(x, y)| &hrgb[(y * hw + x) * 3..(y * hw + x) * 3 + 3])
            .filter(|p| p[0] == p[1] && p[1] == p[2] && p[0] > 0 && p[0] < 0xAA)
            .map(|p| p[0]).collect();
        let picture = area.iter().flat_map(|&(x, y)| hrgb[(y * hw + x) * 3..(y * hw + x) * 3 + 3].to_vec()).collect();
        Some((levels, picture))
    };
    let Some((plex, plex_picture)) = text_at("auto") else { return };
    let Some((unifont, unifont_picture)) = text_at("unifont") else { return };
    assert!(plex.len() >= 4, "Plex Mono: greys between black and the text's: {plex:?}");
    assert!(unifont.len() >= 4, "Unifont reduced: greys between black and the text's: {unifont:?}");
    assert_ne!(plex_picture, unifont_picture, "the two fonts draw differently");
}

/// The pop-up menu and its cascades at 2x: the desktop server's overlay
/// drawn at the scale (ADR-0159 step 4), as the chrome is.
#[test]
fn gui_popup_cascades_at_scale_two_match_the_golden() {
    check_gui_golden_scaled("pm_popup_cascade_scale2", "samples/pm_popupcascade_test/pm_popupcascade_test.exe",
        "1000 text p\n1200 key down\n1400 key right\n1600 key down\n1800 key down\n2000 key right\n2400 dump {dump}\n2500 quit\n",
        &[("WARPINE_SCALE", "2")], 2.0);
}

// ── The icon library (ADR-0164) ──────────────────────────────────────────────

/// pm_icon_library_test: KDE's Breeze Icons by name through WrpLoadIcon
/// (WARPINE.11): 32 and 16 pels, an alias, an unknown name failing,
/// WinDestroyPointer; the named packs, `tango:` and `oxygen:` (ADR-0194),
/// and an unknown pack's prefix failing.
#[test]
fn icon_library_gives_breeze_icons_by_name() {
    let sample = "samples/pm_icon_library_test/pm_icon_library_test.exe";
    if !can_run(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("session.script");
    std::fs::write(&script, "1500 quit\n").unwrap();
    let out = run_gui_script_env(sample, &script, true, &[]);
    assert!(!out.contains("FAIL") && out.contains("pm_icon_library_test: done 8/8"), "{out}");
}

/// The icons drawn with WinDrawPointer: a row at 32 pels, one at 16, then
/// the same names from Tango and from Oxygen at 32.
#[test]
fn gui_icon_library_matches_golden() {
    check_gui_golden("pm_icon_library", "samples/pm_icon_library_test/pm_icon_library_test.exe",
        "1500 dump {dump}\n1700 quit\n");
}

/// The same at a display scale of 2 (ADR-0164 addendum): each icon drawn
/// from its 64-pel render, the 16-pel row too, not its pels enlarged;
/// looked at in host pixels.
#[test]
fn gui_icon_library_at_scale_two_matches_the_golden() {
    check_gui_golden_scaled("pm_icon_library_scale2", "samples/pm_icon_library_test/pm_icon_library_test.exe",
        "1500 dump {dump}\n1700 quit\n", &[("WARPINE_SCALE", "2")], 2.0);
}

// ── The desktop server on the GPU (ADR-0161) ─────────────────────────────────
//
// `WARPINE_COMPOSITOR=layered` without `WARPINE_DESKTOP=local`: the desktop
// server keeps one texture per pixmap, brought up to date from the clients'
// reported changes, and draws them (on the dummy driver, with SDL's software
// renderer). It must show what the CPU path shows: the golden pictures.

const SERVER_TEXTURES: &[(&str, &str)] = &[("WARPINE_COMPOSITOR", "layered")];

#[test]
fn gui_server_textures_match_golden_fonts() {
    check_gui_golden_env("pm_font_test", "samples/pm_font_test/pm_font_test.exe",
        "2500 dump {dump}\n2600 quit\n", SERVER_TEXTURES);
}

#[test]
fn gui_server_textures_match_golden_pulldown() {
    check_gui_golden_env("pm_menu_pulldown", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n3000 dump {dump}\n3100 quit\n", SERVER_TEXTURES);
}

/// Typing changes small parts of a pixmap whose texture exists: only the
/// reported areas are uploaded.
#[test]
fn gui_server_textures_match_golden_typing() {
    check_gui_golden_env("pm_controls_typing", "samples/pm_controls_test/pm_controls_test.exe",
        "700 click 230 300\n900 text  Hello, W\u{f6}rld!\n1300 key home\n1400 text >>\n\
         1600 click 200 470\n1800 key enter\n1900 text three\n2500 dump {dump}\n2600 quit\n", SERVER_TEXTURES);
}

/// Scroll bars repainted in place and the text cursor over a texture.
#[test]
fn gui_server_textures_match_golden_scroll_bars_and_cursor() {
    check_gui_golden_env("pm_scroll_test", "samples/pm_scroll_test/pm_scroll_test.exe",
        &format!("{SCROLL_TEST_STEPS}3000 dump {{dump}}\n3100 quit\n"), SERVER_TEXTURES);
}

#[test]
fn gui_server_textures_match_golden_dialog() {
    check_gui_golden_env("pm_menu_about_dialog", "samples/pm_menu_dlg_test/pm_menu_dlg_test.exe",
        "1500 click 52 62\n2500 click 62 80\n4000 dump {dump}\n4100 quit\n", SERVER_TEXTURES);
}

#[test]
fn gui_server_textures_move_windows() {
    check_drag_title_bar_moves_window(SERVER_TEXTURES);
}

#[test]
fn gui_server_textures_resize_windows() {
    check_drag_sizing_border_resizes_window(SERVER_TEXTURES);
}

/// somidl (ADR-0122, the front end): Open Watcom's SOM sample IDL files,
/// read in place, preprocess and parse; `--dump` prints their syntax
/// trees, and without it somidl writes the C bindings. The root classes'
/// IDL are the SDK's.
/// Skips when Open Watcom is not installed.
#[test]
fn somidl_parses_open_watcom_s_som_samples() {
    let samples = std::path::Path::new("vendor/watcom/samples/os2/som");
    if !samples.is_dir() {
        eprintln!("skipping somidl_parses_open_watcom_s_som_samples: Open Watcom not installed (vendor/setup_watcom.sh)");
        return;
    }
    // The SDK's root IDL (somobj.idl, somcls.idl).
    let roots = std::path::Path::new("sdk/include");
    for (idl, want) in [("helloc/hello.idl", "interface Hello : SOMObject\n"),
                        ("hellocpp/hello.idl", "interface Hello : SOMObject\n"),
                        ("animals/animals.idl", "  interface Kennel : SOMClass\n")] {
        let out = Command::new(env!("CARGO_BIN_EXE_somidl")).arg("-I").arg(roots).arg("--dump")
            .arg(samples.join(idl)).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{idl}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(text.contains(want), "{idl}:\n{text}");
    }
    // Without --dump: the C bindings, into -o's directory.
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_somidl")).arg("-I").arg(roots).args(["-s", "h,ih,def", "-o"]).arg(dir.path())
        .arg(samples.join("helloc/hello.idl")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(std::fs::read_to_string(dir.path().join("hello.h")).unwrap().contains("HelloNewClass"));
    assert!(std::fs::read_to_string(dir.path().join("hello.ih")).unwrap().contains("somBuildClass( 1, &somSCI_Hello"));
    assert_eq!(std::fs::read_to_string(dir.path().join("hello.def")).unwrap(), "HelloNewClass\nHelloClassData\nHelloCClassData\n");
}

// ── Security review 2026-12-08: host frames of same-thread sends ─────────

/// pm_sendnest_test: a window procedure sending itself a message without
/// end nests host frames only up to Warpine's limit; the send past it
/// returns 0, every level unwinds, and the program goes on (security
/// review 2026-12-08).
#[test]
fn gui_pm_sendnest_test_stops_runaway_nesting() {
    assert_sample_checks_pass("samples/pm_sendnest_test/pm_sendnest_test.exe", "pm_sendnest_test", 13);
}

// ── Code review 2026-12-08: links in a drive (findings 3, 4, 21; 37b) ──

/// link_copy_test: DosCopy copies from and onto a link inside the drive
/// (its target), as DosOpen does; a link out of the drive is neither
/// copied, changed by DosSetPathInfo, nor written as the volume label
/// file. The files outside stay as they were.
#[test]
fn test_links_in_a_drive_are_copied_and_links_out_refused() {
    let sample = "samples/link_copy_test/link_copy_test.exe";
    if !can_run(sample) { return; }
    use std::os::unix::fs::{symlink, PermissionsExt};
    let data = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("tempdir");
    let drive_c = data.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::write(drive_c.join("REAL.TXT"), b"linked data").unwrap();
    symlink("REAL.TXT", drive_c.join("LINK.TXT")).unwrap();
    let secret = outside.path().join("secret");
    std::fs::write(&secret, b"secret").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&secret, drive_c.join("OUT.TXT")).unwrap();
    let label = outside.path().join("label");
    std::fs::write(&label, b"KEEP").unwrap();
    symlink(&label, drive_c.join(".vol_label")).unwrap();
    let home = data.path().to_str().unwrap();
    let (out, code) = run_sample_env(sample, 30, &[("XDG_DATA_HOME", home)]);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("link_copy_test: done 9/9"), "{out}");
    assert_eq!(code, 0, "{out}");
    assert!(std::fs::symlink_metadata(drive_c.join("LINK.TXT")).unwrap().file_type().is_symlink(), "the link kept");
    assert_eq!(std::fs::read(drive_c.join("REAL.TXT")).unwrap(), b"new data");
    assert_eq!(std::fs::read(&secret).unwrap(), b"secret");
    assert_eq!(std::fs::metadata(&secret).unwrap().permissions().mode() & 0o777, 0o644, "not made read-only");
    assert_eq!(std::fs::read(&label).unwrap(), b"KEEP");
    assert!(!drive_c.join("GOT.TXT").exists());
}

// ── Review 2026-12-08: crafted input that stalled or crashed host processes ──

/// Review findings 8b and 8c: a CMD.EXE line nesting IF 10,000 times ends
/// with an error, and a REXX clause of 300,000 terms with error 11
/// (control stack full), where they had used gigabytes or overflowed the
/// host stack and aborted the shell; the shell goes on to the next command.
#[test]
fn cmd_and_rexx_refuse_very_deep_input_and_go_on() {
    let Some((code, out, _dir)) = run_cmd_headless(&["/C", "DEEP.CMD & REXXBIG.CMD & echo survived"], b"", |c| {
        let deep = format!("@echo off\r\n{}echo too-deep\r\necho deep-done\r\n", "if a==a ".repeat(10_000));
        std::fs::write(c.join("DEEP.CMD"), deep).unwrap();
        let big = format!("/* big */\r\nx = {}\r\nsay 'not reached'\r\n", vec!["1"; 300_000].join("+"));
        std::fs::write(c.join("REXXBIG.CMD"), big).unwrap();
    }) else { return };
    let out = strip_ansi(&out);
    assert!(out.contains("Too many IF and FOR commands") && !out.contains("too-deep\r\n"), "{out}");
    assert!(out.contains("deep-done") && !out.contains("not reached"), "{out}");
    assert!(out.contains("REX0011: Error 11 running"), "REXX error 11: {out}");
    assert!(out.contains("survived"), "the shell went on: {out}");
    assert!(code.is_some(), "ended by itself: {out}");
}

// ── Code review 2026-12-08: loader, processes, UCONV, VIO ───────────────────

/// uconv_test, Test 5b (code review 2026-12-08): UniUconvToUcs and
/// UniUconvFromUcs stream: a full buffer stops them part-way with
/// ULS_BUFFERFULL, the pointers and counts advanced past what they
/// converted, and a second call goes on from there.
#[test]
fn uconv_conversions_stop_part_way_and_go_on() {
    if !kvm_available() || !sample_exists("samples/uconv_test/uconv_test.exe") { return; }
    let (out, code) = run_sample("samples/uconv_test/uconv_test.exe", 15);
    for line in ["UniUconvToUcs with room for 3 returns ULS_BUFFERFULL OK", "-> 3 bytes taken, 2 left OK",
                 "-> 3 UniChars made, no room left OK", "-> going on converts the rest OK",
                 "UniUconvFromUcs with room for 2 returns ULS_BUFFERFULL OK", "-> 2 UniChars taken, 2 bytes made OK"] {
        assert!(out.contains(line), "missing '{line}' (exit {code}):\n{out}");
    }
}

/// proc_test's last part (code review 2026-12-08): DCWA_PROCESSTREE waits
/// for the child its pid names, a wait for any child skips one started with
/// EXEC_ASYNC, and CMD.EXE takes the environment given (EXEC_SYNC) and runs
/// as a child with a process id of its own (EXEC_ASYNCRESULT).
#[test]
fn dos_wait_child_and_cmd_exe_starts() {
    let sample = "samples/proc_test/proc_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 60);
    for line in ["-> the napper, not the child that ended first: ok", "-> a wait for any child does not return it: ok",
                 "-> it saw the environment (exit code 7): ok", "-> it has a process id: ok", "-> its exit code 42: ok"] {
        assert!(out.contains(line), "missing '{line}' (exit {code}):\n{out}");
    }
}

// ── Review of c390ac8f: group V (modal loop at the nesting limit) ───────────

/// pm_sendnest_test (review of c390ac8f, V1): a modal dialog run where
/// calls into the program are nested to Warpine's limit ends at once with
/// DID_ERROR, where its loop had dispatched for ever to a procedure it
/// could not call; a dialog at the top level is dismissed as usual.
#[test]
fn gui_a_modal_dialog_at_the_nesting_limit_ends_with_did_error() {
    let sample = "samples/pm_sendnest_test/pm_sendnest_test.exe";
    if !can_run(sample) { return; }
    // SDL's dummy driver, as for every PM test: on a real display the
    // test's fresh session hung (the pre-commit hook sets no driver).
    let (out, code) = run_sample_env(sample, 15, &[("SDL_VIDEODRIVER", "dummy")]);
    for line in ["a modal dialog at the deepest level ends with DID_ERROR: ok",
                 "a modal dialog at the top level is dismissed by its procedure: ok"] {
        assert!(out.contains(line), "missing '{line}' (exit {code}):\n{out}");
    }
}

/// Copy directory `from` and everything in it to `to` (made).
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() { copy_tree(&e.path(), &dest); } else { std::fs::copy(e.path(), &dest).unwrap(); }
    }
}
