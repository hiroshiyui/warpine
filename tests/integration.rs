// SPDX-License-Identifier: GPL-3.0-or-later
//
// End-to-end integration tests: run OS/2 sample binaries, capture stdout
// and exit code, and assert against known-good output.
//
// Requires /dev/kvm.  Tests are skipped (pass silently) when KVM is absent,
// so the suite stays green in restricted CI environments.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Return the path to the compiled warpine binary.  Cargo sets
/// CARGO_BIN_EXE_warpine automatically when building integration tests.
/// Country and codepage for every run: Warpine takes them from the host
/// locale, so tests pin the US defaults to stay reproducible on any machine.
/// Pinned for every GUI run: the US country and codepage, and no crash box
/// (ADR-0151), so a program that traps on purpose does not wait for a click.
const PINNED_ENV: &[(&str, &str)] = &[("WARPINE_COUNTRY", "1"), ("WARPINE_CODEPAGE", "437"),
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
    const NOT_BUILT: &[&str] = &["exepack_test", "xcpt16_test", "ne_hello", "ne_ring_test", "c_hello", "c_sdk_test", "c_socket_test", "c_socket6_test", "we_socket_test", "c_pm_test", "c_gdb_test", "c_msg_test", "c_som_test", "som_idl_test", "wps_object_test", "wps_dll_test", "wps_shell_test", "som_ir_test", "cxx_test", "cxx_callback_test", "libcxx_test", "wap_hello", "bus_test", "host_notify_test", "som_bus_test", "file_thread_test", "wrp_aio_test", "we_xcpt_test", "we_struct_test", "we_vio_test", "we_pm_test", "we_callin_test", "we_input_test", "dde_width_test", "we_pm_controls", "we_cnr_test", "we_xproc_test", "we_hello", "we_dll_test", "rust_we_hello", "rust_we_socket",
                                  "rust_hello", "rust_pm_hello", "rust_pm_controls", "rust_pm_more", "shapes", "som_test", "wcxx_throw_test", "socket44_test"];
    let Some(rest) = path.strip_prefix("samples/") else { return path };
    let Some((dir, _)) = rest.split_once('/') else { return path };
    let lower = rest.to_ascii_lowercase();
    if NOT_BUILT.contains(&dir) || !(lower.ends_with(".exe") || lower.ends_with(".dll")) { return path; }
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
        .stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("Failed to spawn warpine for {sample}: {e}"));
    let output = read_while_it_runs(child.stdout.take());
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin.write_all(input).expect("write the sample's input");
    } // closed: the end of input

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
/// OS/2 path on drive C finds the loaded module; DosQueryProcAddr by name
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
        "DosLoadModule(C:\\LIBS\\GOODINIT.DLL) = 0, the loaded module\n",
        "DosQueryProcAddr(GoodValue) = 0, value 42\n",
        "DosLoadModule(outside drive C) = 126\n", "DosLoadModule(..\\GOODINIT) = 126\n",
    );
    assert_eq!((code, out.replace("\r\n", "\n").as_str()), (0, want));
    // ERROR_INIT_ROUTINE_FAILED (295) as the process's result; the host
    // sees its low byte.
    let (out, code) = run_sample("samples/dllinit_test/badstart.exe", 15);
    assert_eq!((code, out.as_str()), (295 & 0xFF, ""));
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
    // On the terminal each DBCS pair is one character (ADR-0012 addendum):
    // the cell write as a whole, the TTY one once its trail byte arrives.
    assert!(out.contains("漢○"), "VioWrtCharStrAtt's DBCS pairs not shown:\n{out}");
    assert!(out.contains("あ") && out.contains("→"), "VioWrtTTY's DBCS pairs not shown:\n{out}");
}

/// vio_palette_test: VioSetState's palette register and blink mode,
/// VioSetCp keeping the screen's bytes (ADR-0012 addendum).
#[test]
fn test_vio_palette_blink_and_code_page() {
    let sample = "samples/vio_palette_test/vio_palette_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample(sample, 15);
    assert!(out.contains("Passed: 6") && out.contains("Failed: 0"), "vio_palette_test (exit {code}):\n{out}");
    assert!(out.contains('ø'), "VioSetCp(850) shows the 0x9B cell again as CP850's ø:\n{out}");
}

/// vio_palette_test full-screen: palette register 1 set to EGA 0x24 makes
/// background 1 bright red; in blink mode attribute 0x9F's background is 1
/// too (not bright 9).
#[test]
fn gui_vio_palette_and_blink_mode() {
    let sample = "samples/vio_palette_test/vio_palette_test.exe";
    if !sample_exists(sample) { return; }
    let Some(mut frames) = run_vio_script(sample, Some("fullscreen"), &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, _, rgb) = frames.remove(0);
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
    let Some(mut frames) = run_vio_script(sample, Some("fullscreen"), &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = frames.remove(0);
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
    let Some(mut frames) = run_vio_script(sample, Some("fullscreen"), &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = frames.remove(0);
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
    let Some(mut frames) = run_vio_script(sample, Some("fullscreen"), &["screen"], |d| {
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
    let (w, h, rgb) = frames.remove(0);
    let pel = |x: usize, y: usize| { let i = 3 * (y * w + x); [rgb[i], rgb[i + 1], rgb[i + 2]] };
    const CGA_GREEN: [u8; 3] = [0x00, 0xAA, 0x00];
    assert_eq!(pel(2, h - 2), CGA_GREEN, "the bottom row is green: the child got the keys, the parent the last one");
}

/// vio_utf8_test (ADR-0184 step 2): with `WARPINE_CODEPAGE=1208` VIO writes
/// split UTF-8 into characters, a wide one over two cells (VioCheckCharType
/// 2 / 3), and reads give the characters back in UTF-8; on a terminal the
/// cells show as their characters, the TTY write's split one once whole.
#[test]
fn test_vio_in_utf8() {
    let sample = "samples/vio_utf8_test/vio_utf8_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let (out, code) = run_sample_env(sample, 15, &[("WARPINE_CODEPAGE", "1208")]);
    assert!(out.contains("Passed: 13") && out.contains("Failed: 0"), "vio_utf8_test (exit {code}):\n{out}");
    assert!(out.contains("漢字 UTF-8") && out.contains("→ é"), "the UTF-8 screen not shown:\n{out}");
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
    let Some(mut frames) = run_vio_script_env(sample, Some("fullscreen"), &[("WARPINE_CODEPAGE", "1208")], &["screen"], |d| {
        format!("3000 dump {}\n3100 quit\n", d[0].display())
    }) else { return };
    let (w, h, rgb) = frames.remove(0);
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
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", dir.path())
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
    assert!(out.contains("cmd_tool: count 9\r\n"), "the file's 9 bytes:\n{out}");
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

/// Round eight K3: a package may start another, unsigned package of
/// another ID only once the user allowed it
/// (`warpine --allow-package-start STARTER TARGET`); refused before, with
/// the refusal naming that command, and again once taken back.
#[test]
fn a_package_starts_an_unsigned_one_only_when_the_user_allowed_it() {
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
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null());
    };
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
    assert_eq!(out, "proc_test: pathinfo C:\\OTHER\\B.TXT 2", "beside its grant: not there\n{err}");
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
    // The program inside: the deepest process under the one started.
    let mut inner = None;
    for _ in 0..100 {
        let (mut at, mut depth) = (napping.id(), 0);
        while let Some(&c) = children_of(at).first() { at = c; depth += 1; }
        if depth > 0 { inner = Some(at); break; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let inner = inner.expect("the program inside started");
    let anchor = parent_of(inner).expect("its anchor");
    // SAFETY: a signal to the anchor this test started (a descendant of it).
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
        assert!(!text.contains("FAIL") && text.contains("shmem_test: done 47/47"), "namespaces {namespaces}:\n{text}\n{err}");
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
/// logical keyboard (status,
/// codepage, hardware ID, handles, KbdPeek on the piped keys "ab"), and
/// a terminal's escape sequences as extended keys (term_keys.rs): F1 in
/// binary mode, Shift+F5, Ctrl+Left, Del, and a reassigned F10; Del and Ins
/// editing the KbdStringIn template.
#[test]
fn test_vio_text_and_keyboard_calls() {
    if !can_run("samples/vio_kbd_test/vio_kbd_test.exe") { return; }
    let (out, code) = run_sample_with_input("samples/vio_kbd_test/vio_kbd_test.exe", &[], 20, &[], b"abxz\x08y\r\x1bOR!\r\x1bOPQ\x1b[13~\r\x1b[3~\x1b[2~Z\x1b[2~\x1b[13~\rq\x08;\x1bOPkk\x1b[15;2~\x1b[1;5D\x1b[3~\x1b[21~");
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAILED")).collect();
    assert!(failures.is_empty(), "failures {failures:?} (exit {code}):\n{out}");
    assert!(out.contains("Passed: 109"), "vio_kbd_test did not run every check (exit {code}):\n{out}");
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
    assert!(out.contains("netutil_test: 50 passed, 0 failed"), "netutil_test did not run every check:\n{out}");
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

/// SIGQUIT from the host (Ctrl+\\ at a terminal not in raw mode) is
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
        .env("XDG_RUNTIME_DIR", dir.path())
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

/// The same in the full-screen text window.
#[test]
fn gui_ctrl_c_and_close_in_the_full_screen_text_window() {
    let Some(out) = run_kill_test_window(Some("fullscreen")) else { return };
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
    assert!(out.contains("shmem_test: done 47/47"), "{out}");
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
        // LIBCX0.DLL's 13 TCPIP32 imports resolve too (ADR-0182).
        for refused in ["Failed to load executable", "' failed:", "Unknown import module", "no such ordinal", "resolve_import_by_name"] {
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
/// ADR-0035 addendum), and one whose reader closes gets ERROR_BROKEN_PIPE.
/// Before, the killed thread stayed in its write and DosWaitThread never
/// returned: the 30-s limit catches that.
#[test]
fn test_pipe_block() {
    const SAMPLE: &str = "samples/pipe_block_test/pipe_block_test.exe";
    if !can_run(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    assert_eq!(code, 0, "pipe_block_test exited with {code}\nstdout:\n{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("pipe_block_test: done 8/8"), "{out}");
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
    assert!(out.contains("xqueue_test: done 24/24"), "{out}");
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

/// ne_ring_test (ADR-0113): a 16-bit program runs at ring 3, its data and
/// stack selectors at its code's RPL, and CLI ends it as an unhandled
/// #GP, its page tables intact.
#[test]
fn a_16_bit_program_runs_at_ring_3() {
    const SAMPLE: &str = "samples/ne_ring_test/ne_ring_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 15);
    assert!(out.contains("ne_ring_test info: running at ring 3"), "{out}");
    assert!(out.contains("ne_ring_test: data and stack at the code's ring: ok"), "{out}");
    assert!(out.contains("ne_ring_test info: executing CLI"), "{out}");
    assert!(!out.contains("went on after CLI"), "CLI is privileged at ring 3:\n{out}");
    assert_ne!(code, 0, "{out}");
    // A program that ends by a fault leaves a crash dump, which a failed
    // run's output carries (`append_crash_dumps`).
    assert!(out.contains("--- warpine-crash-") && out.contains("General Protection"), "{out}");
}

/// ne_arena_test: a 16-bit program reads its own data, then tries the
/// session's shared arena through the GDT data tile that covers it; the
/// arena's pages are present only for blocks the process holds (ADR-0049
/// addendum), so the read traps and ends the program before it can say
/// it got through.
#[test]
fn a_16_bit_program_cannot_reach_the_shared_arena() {
    const SAMPLE: &str = "samples/ne_arena_test/ne_arena_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 15);
    assert!(out.contains("ne_arena_test: own data read: ok"), "{out}");
    assert!(out.contains("ne_arena_test info: reading the arena"), "{out}");
    assert!(!out.contains("read the arena: FAIL"), "the arena was reachable:\n{out}");
    assert_ne!(code, 0, "{out}");
}

/// ne_startup_test: a 16-bit program's selectors are LDT tiles at RPL 3
/// (ADR-0134); it starts with AX = its environment's
/// selector and BX = the command line's offset (as DosGetEnv and the
/// LINFOSEG say), the environment at offset 0 of its segment; DosGetPID,
/// DosGetVersion, DosGetHugeShift and DosGetMachineMode answer.
#[test]
fn a_16_bit_program_gets_its_environment_at_the_start() {
    const SAMPLE: &str = "samples/ne_startup_test/ne_startup_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 15);
    let checks: Vec<&str> = out.lines().filter(|l| l.starts_with("ne_startup_test: ") && !l.ends_with(": done")).collect();
    assert_eq!(checks.len(), 11, "every check reported:\n{out}");
    assert!(checks.iter().all(|l| l.ends_with(": ok")), "{out}");
    assert!(out.contains("ne_startup_test: done"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ne_seg_test (ADR-0134): DosAllocSeg gives an LDT tile sized to the
/// segment, DosSizeSeg / DosReallocSeg / DosLockSeg / DosUnlockSeg /
/// DosFreeSeg work on it, a huge block's selectors are 1 << shift apart and
/// DosReallocHuge grows it; a read past a segment's size faults.
#[test]
fn a_16_bit_program_allocates_segments() {
    const SAMPLE: &str = "samples/ne_seg_test/ne_seg_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 15);
    let checks: Vec<&str> = out.lines().filter(|l| l.starts_with("ne_seg_test: ")).collect();
    assert_eq!(checks.len(), 9, "every check reported:\n{out}");
    assert!(checks.iter().all(|l| l.ends_with(": ok")), "{out}");
    assert!(out.contains("ne_seg_test info: reading past the end"), "{out}");
    assert!(!out.contains("went on: FAIL"), "a read past the end must fault:\n{out}");
    assert_ne!(code, 0, "{out}");
}

/// ne_crt_test: a 16-bit C program on Open Watcom's 16-bit C runtime, in
/// the small and the large memory model (ADR-0134): start-up, argv, the
/// near and far heaps, getenv, printf, and file I/O through the 16-bit
/// file calls (fopen / fread / fseek, stat, mkdir, opendir, rename,
/// remove, rmdir); its exit code is its failures.
#[test]
fn a_16_bit_c_program_runs_on_open_watcoms_runtime() {
    for sample in ["samples/ne_crt_test/ne_crt_test.exe", "samples/ne_crt_test/ne_crt_test_l.exe"] {
        if !kvm_available() || !sample_exists(sample) { return; }
        let (out, code) = run_sample_args(sample, &["one", "two"], 15, &[]);
        assert!(out.contains("ne_crt_test: done 26/26"), "{sample}:\n{out}");
        assert!(!out.contains("FAIL"), "{sample}:\n{out}");
        assert_eq!(code, 0, "{sample}:\n{out}");
    }
}

/// ne_vio_test: a 16-bit C program's VIO and KBD calls run Warpine's VIO /
/// KBD code with their arguments widened (ne_sub16.rs): the mode, the
/// cursor, cells written and read back, a scroll, the keyboard status,
/// a key read from piped input and the 8 × 16 font by a far pointer.
#[test]
fn a_16_bit_program_uses_vio_and_kbd() {
    const SAMPLE: &str = "samples/ne_vio_test/ne_vio_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample_with_input(SAMPLE, &[], 15, &[], b"k");
    assert!(out.contains("ne_vio_test: done 30/30"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ne_dos_test: a 16-bit C program's process, time and error calls
/// (ne_proc16.rs) — the date and time, DosSleep, priorities, DosGetPPID,
/// DosErrClass, DosMemAvail, DosQSysInfo, critical sections — and
/// DosExecPgm of itself (synchronous; asynchronous with DosCwait; killed
/// with DosKillProcess), and 16-bit threads (ne_thread16.rs): one ending
/// with DosExit(EXIT_THREAD), one returning from its function; OS/2 1.x
/// semaphores (sem16.rs) cleared by a thread, a timer and a child process;
/// DOSCALLS through DosGetProcAddr and an RCDATA resource (ne_mod16.rs);
/// 1.x signal handlers and an exit list (ne_signal16.rs); file calls on a
/// file of drive C: and a pipe (ne_fileinfo16.rs); extended attributes
/// (ne_ea16.rs); async I/O, suballocation and DosFileIO (ne_misc16.rs); a
/// queue, NLS and the code page (ne_que16.rs); profiles and the switch list
/// (ne_shell16.rs).
#[test]
fn a_16_bit_program_runs_children_and_reads_the_time() {
    const SAMPLE: &str = "samples/ne_dos_test/ne_dos_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 30);
    assert!(out.contains("ne_dos_test: done 166/166"), "{out}");
    // The exit list runs after main returns (ne_signal16.rs).
    assert!(out.contains("exit routine 1 (TC_EXIT): ok") && out.contains("exit routine 2 (returns): ok"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ne_dll_test (ADR-0136): a 16-bit program's own NE DLLs — NEDLL16
/// imported (by name) and initialized by Open Watcom's 16-bit DLL startup
/// before the program starts, its data, a call from it into DOSCALLS, and
/// DosGetProcAddr by name and ordinal; NEDYN16 loaded with DosLoadModule,
/// its own initialization routine run in the call (DI the handle, DS its
/// data), then freed; a missing DLL fails with its name. Registered
/// subsystems (ADR-0137): NEREG16's routines replace VioWrtTTY (one call
/// swallowed, one passed on after the routine's own VioWrtTTY reaches the
/// base subsystem), VioGetCurPos, KbdGetStatus and MouGetNumButtons.
#[test]
fn a_16_bit_program_loads_its_own_dlls() {
    const SAMPLE: &str = "samples/ne_dll_test/ne_dll_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 20);
    assert!(out.contains("ne_dll_test: done 43/43"), "{out}");
    assert!(out.contains("[repl] shown") && !out.contains("!hidden"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 0, "{out}");
    // The same program as a package's (ADR-0165): the 16-bit program and
    // its NE DLLs, in a folder of their own, read through the package.
    let dir = tempfile::tempdir().expect("tempdir");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(pkg.join("DLL")).unwrap();
    let from = Path::new(&sample_path(SAMPLE)).parent().unwrap().to_path_buf();
    std::fs::copy(from.join("ne_dll_test.exe"), pkg.join("NE_DLL_TEST.EXE")).unwrap();
    for dll in ["NEDLL16", "NEDYN16", "NEREG16"] {
        std::fs::copy(from.join(format!("{}.dll", dll.to_lowercase())), pkg.join(format!("DLL/{dll}.DLL"))).unwrap();
    }
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.ne\"\nname = \"NE\"\nversion = \"1\"\nprogram = \"NE_DLL_TEST.EXE\"\n").unwrap();
    let wap = dir.path().join("ne.wap");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(&wap)
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("ne_dll_test: done 43/43") && !text.contains("FAIL"), "from the package:\n{text}");
    assert_eq!(out.status.code(), Some(0), "{text}");
}

/// reg32_test (ADR-0137 addendum): a 32-bit program registers NEREG16's
/// 16-bit routines; its VioWrtTTY (one swallowed, one passed on),
/// VioGetCurPos (16:16 pointers to its stack), KbdGetStatus and
/// MouGetNumButtons reach them.
#[test]
fn a_32_bit_program_registers_16_bit_subsystems() {
    const SAMPLE: &str = "samples/ne_dll_test/reg32_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 20);
    assert!(out.contains("reg32_test: done 17/17"), "{out}");
    assert!(out.contains("[repl] shown32") && !out.contains("!hidden32"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ne_lx_test (ADR-0138): a 16-bit program calls a 32-bit DLL with 16-bit
/// entry points (hand-written ne32dll.asm): imported NE32DLL, initialized
/// before the program; arguments, a 16:16 buffer, a 32-bit API call from
/// the DLL; NE32DYN loaded with DosLoadModule, its initialization in the
/// call, then freed.
#[test]
fn a_16_bit_program_calls_a_32_bit_dll() {
    const SAMPLE: &str = "samples/ne_lx_test/ne_lx_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 20);
    assert!(out.contains("ne_lx_test: done 16/16"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// far16_test (ADR-0134 addendum): a 32-bit program calls 16-bit APIs
/// through Open Watcom's Far16 thunks — DOS16GETINFOSEG, DOS16GETVERSION,
/// DOS16GETPID, VIO16GETCURPOS — and gets real answers, not a bypass.
#[test]
fn a_32_bit_program_calls_16_bit_apis_through_far16_thunks() {
    const SAMPLE: &str = "samples/far16_test/far16_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 15);
    assert!(out.contains("far16_test: done 12/12"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ne_shr_test: 16-bit shared segments between a 32-bit parent and a
/// 16-bit child (ADR-0134, ADR-0049): the child gets the parent's OBJ_TILE
/// block by name (DosGetShrSeg), has a named segment of its own
/// (DosAllocShrSeg, counted uses), gives the parent a segment (DosGiveSeg)
/// the parent reads through its selector, and gets a gettable one
/// (DosGetSeg). The child runs from drive C.
#[test]
fn sixteen_bit_shared_segments_cross_processes() {
    let sample = "samples/ne_shr_test/ne_shr_test.exe";
    let child = "samples/ne_shr_test/ne_shr_c.exe";
    if !kvm_available() || !sample_exists(sample) || !sample_exists(child) { return; }
    let data = tempfile::tempdir().expect("tempdir");
    let c = data.path().join("warpine/drive_c");
    std::fs::create_dir_all(&c).unwrap();
    std::fs::copy(sample_path(child), c.join("NE_SHR_C.EXE")).unwrap();
    let home = data.path().to_str().unwrap();
    let (out, code) = run_sample_env(sample, 30, &[("XDG_DATA_HOME", home)]);
    assert!(out.contains("ne_shr_child: done 19/19"), "{out}");
    assert!(out.contains("ne_shr_test: done 7/7"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// ne_hello: 16-bit NE format DosWrite + DosExit — pure assembly, no CRT.
#[test]
fn test_ne_hello() {
    if !kvm_available() || !sample_exists("samples/ne_hello/ne_hello.exe") { return; }
    let (out, code) = run_sample("samples/ne_hello/ne_hello.exe", 15);
    assert_eq!(code, 0, "ne_hello exited with {code}\nstdout:\n{out}");
    assert!(
        out.contains("Hello from NE (16-bit OS/2)!"),
        "unexpected output:\n{out}"
    );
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

/// rust_hello: Rust guest binary built with the warpine-os2 crate family,
/// linked by this build's `lx-link` (with `--gc-sections`, as rustc asks).
///
/// Skipped when KVM or the pinned nightly toolchain is missing; a build or
/// link failure with the toolchain present is a failure (it once skipped
/// silently while the link was broken).
#[test]
fn test_rust_hello() {
    if !kvm_available() { return; }
    const TOOLCHAIN: &str = "nightly-2026-11-15";
    let installed = Command::new("rustup").args(["toolchain", "list"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(TOOLCHAIN)).unwrap_or(false);
    if !installed {
        eprintln!("skipping rust_hello: toolchain {TOOLCHAIN} not installed");
        return;
    }
    let workspace_root = env!("CARGO_MANIFEST_DIR");
    // The target spec names the linker `lx-link`: this build's, first on PATH.
    let bin = tempfile::tempdir().expect("tempdir");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_lx_link"), bin.path().join("lx-link")).unwrap();
    let path = format!("{}:{}", bin.path().display(), std::env::var("PATH").unwrap_or_default());
    let target_json = format!("{workspace_root}/targets/i686-warpine-os2.json");
    let out = Command::new("cargo")
        .args([
            &format!("+{TOOLCHAIN}"), "build",
            "-Z", "build-std=core,alloc",
            "-Z", "build-std-features=compiler-builtins-mem",
            "-Z", "json-target-spec",
            "--target", &target_json,
        ])
        .current_dir(format!("{workspace_root}/samples/rust_hello"))
        .env("PATH", &path)
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .expect("run cargo");
    assert!(out.status.success(), "rust_hello did not build:\n{}", String::from_utf8_lossy(&out.stderr));

    let exe = "samples/rust_hello/target/i686-warpine-os2/debug/rust_hello.exe";
    let (out, code) = run_sample(exe, 15);
    assert_eq!(code, 0, "rust_hello exited with {code}\nstdout:\n{out}");
    assert!(
        out.contains("Hello from Rust on Warpine!"),
        "unexpected output:\n{out}"
    );
}

/// A Rust WE sample (`samples/<name>`) built with the pinned nightly for
/// targets/x86_64-warpine-we.json (lx-link --we as its linker): its
/// program's path, or `None` (a message) without that toolchain.
fn build_rust_we_sample(name: &str) -> Option<String> {
    build_rust_sample(name, "x86_64-warpine-we")
}

/// Build Rust sample `name` for `target` (`i686-warpine-os2` or
/// `x86_64-warpine-we`) with the pinned nightly and this build's `lx-link`:
/// its program's path, or `None` (skipped) without the toolchain.
fn build_rust_sample(name: &str, target: &str) -> Option<String> {
    const TOOLCHAIN: &str = "nightly-2026-11-15";
    let installed = Command::new("rustup").args(["toolchain", "list"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(TOOLCHAIN)).unwrap_or(false);
    if !installed {
        eprintln!("skipping {name}: toolchain {TOOLCHAIN} not installed");
        return None;
    }
    let workspace_root = env!("CARGO_MANIFEST_DIR");
    // The target spec names the linker `lx-link`: this build's, first on PATH.
    let bin = tempfile::tempdir().expect("tempdir");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_lx_link"), bin.path().join("lx-link")).unwrap();
    // `os2rc` too, for a sample's resources (its build.rs).
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_os2rc"), bin.path().join("os2rc")).unwrap();
    let path = format!("{}:{}", bin.path().display(), std::env::var("PATH").unwrap_or_default());
    let target_json = format!("{workspace_root}/targets/{target}.json");
    let out = Command::new("cargo")
        .args([
            &format!("+{TOOLCHAIN}"), "build",
            "-Z", "build-std=core,alloc",
            "-Z", "build-std-features=compiler-builtins-mem",
            "-Z", "json-target-spec",
            "--target", &target_json,
        ])
        .current_dir(format!("{workspace_root}/samples/{name}"))
        .env("PATH", &path)
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .expect("run cargo");
    assert!(out.status.success(), "{name} did not build:\n{}", String::from_utf8_lossy(&out.stderr));
    Some(format!("samples/{name}/target/{target}/debug/{name}.exe"))
}

/// PM controls, menus, dialogs and GPI from Rust: samples/rust_pm_controls,
/// one source for 32-bit and WE, makes a push button, an entry field and a
/// static text with `WinCreateWindow` (13 arguments, which WE programs
/// could not pass before 2026-12-11), sets and reads the field's text,
/// clicks the button by message and draws with GPI; its menu bar and a
/// dialog come from its resources (`controls.rc`, compiled by `os2rc` in
/// its build.rs, round seven D2). The script picks the File menu's Dialog
/// item from the keyboard, types a name in the dialog and ends it with
/// Enter (its default button, OK), which ends the program. Round eight
/// T2: a list box, an MLE and the entry field through `pm`'s wrappers of
/// their own messages, a font, and the user profile. Round nine T1: a
/// combination box, a spin button, a slider, a notebook and a container
/// through their wrappers, and the standard file (Save as) and font
/// dialogs after the dialog, each ended by Enter.
#[test]
fn rust_pm_controls_run_as_lx_and_we() {
    if !kvm_available() { return; }
    for target in ["i686-warpine-os2", "x86_64-warpine-we"] {
        let Some(exe) = build_rust_sample("rust_pm_controls", target) else { return };
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("session.script");
        std::fs::write(&script, "1500 key f10\n1700 key enter\n1900 key enter\n2700 text Rust\n3300 key enter\n\
                                 4800 key enter\n6300 key enter\n15000 quit\n").unwrap();
        let out = run_gui_script_env(&exe, &script, true, &[]);
        assert!(!out.contains("FAIL"), "{target}:\n{out}");
        assert_eq!(out.matches("rust_pm_controls: ok").count(), 55, "{target}:\n{out}");
        assert!(out.contains("rust_pm_controls: done"), "{target}:\n{out}");
    }
}

/// More of PM from Rust (round thirty-two): samples/rust_pm_more, one
/// source for 32-bit and WE, over `warpine-os2`'s `pm`: menu items added,
/// renamed and removed, accelerator tables, a value set, a container's
/// records by index and its selection, a notebook's page removed, the
/// clipboard's text, a help instance and a DRAGINFO read back. Then the
/// script picks the pop-up menu's highlighted item with Enter, presses the
/// accelerator table's keys (Ctrl+O, F5) and drags with button 2 inside
/// the client, which offers the item (`WM_BEGINDRAG`), accepts it
/// (`DM_DRAGOVER`) and takes its drop (`DM_DROP`).
#[test]
fn rust_pm_more_runs_as_lx_and_we() {
    if !kvm_available() { return; }
    for target in ["i686-warpine-os2", "x86_64-warpine-we"] {
        let Some(exe) = build_rust_sample("rust_pm_more", target) else { return };
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("session.script");
        std::fs::write(&script, "1500 key enter\n2200 key ctrl+o\n2800 key f5\n3500 rdrag 300 250 380 250\n15000 quit\n").unwrap();
        let out = run_gui_script_env(&exe, &script, true, &[]);
        assert!(!out.contains("FAIL"), "{target}:\n{out}");
        assert_eq!(out.matches("rust_pm_more: ok").count(), 75, "{target}:\n{out}");
        assert!(out.contains("rust_pm_more: done"), "{target}:\n{out}");
    }
}

/// Presentation Manager from Rust (ADR-0015 addendum 2026-12-11): one
/// source, samples/rust_pm_hello, built for 32-bit and for WE over the
/// bindings generated from the C SDK's headers, opens a window, paints,
/// reads its title back and ends itself with a timer.
#[test]
fn rust_pm_hello_runs_as_lx_and_we() {
    if !kvm_available() { return; }
    for target in ["i686-warpine-os2", "x86_64-warpine-we"] {
        let Some(exe) = build_rust_sample("rust_pm_hello", target) else { return };
        let (out, code) = run_sample(&exe, 30);
        assert_eq!(code, 0, "{target}: rust_pm_hello exited with {code}\n{out}");
        assert!(!out.contains("FAIL"), "{target}:\n{out}");
        assert_eq!(out.matches("rust_pm_hello: ok").count(), 11, "{target}:\n{out}");
        assert!(out.contains("rust_pm_hello: done"), "{target}:\n{out}");
    }
}

/// WE in Rust (ADR-0179 / ADR-0180): samples/rust_we_hello built with the
/// pinned nightly, run in long mode: every check ok (VIO and KBD through
/// the crates' System V declarations too), exit code 7.
#[test]
fn test_rust_we_hello() {
    if !kvm_available() { return; }
    let Some(exe) = build_rust_we_sample("rust_we_hello") else { return };
    let (out, code) = run_sample(&exe, 15);
    assert!(!out.contains("FAIL"), "{out}");
    assert_eq!(out.matches("ok   ").count(), 16, "{out}");
    assert!(out.contains("VIO from Rust on WE"), "{out}");
    assert!(out.contains("Hello from Rust on WE!") && out.contains("rust_we_hello: done"), "{out}");
    assert_eq!(code, 7, "{out}");
}

/// Sockets in Rust WE programs (ADR-0181 addendum): samples/rust_we_socket,
/// `warpine_os2::net` over TCPIP64: TCP over 127.0.0.1 and ::1 (where the
/// host has it), UDP, a read timeout, `lookup_host`, a refused connection.
#[test]
fn rust_we_sockets_over_tcpip64() {
    if !kvm_available() { return; }
    let Some(exe) = build_rust_we_sample("rust_we_socket") else { return };
    let (out, code) = run_sample(&exe, 30);
    assert!(!out.contains("FAIL"), "{out}");
    for line in ["ok   TCP over 127.0.0.1", "ok   UDP send_to and recv_from", "ok   a read timeout",
                 "ok   lookup_host(localhost)", "ok   lookup_host of a numeric address",
                 "ok   lookup_host of an unknown name fails", "ok   a refused connection", "ok   hostname"] {
        assert!(out.contains(line), "missing {line:?}:\n{out}");
    }
    if have_ipv6_loopback() {
        assert!(out.contains("ok   TCP over ::1"), "the host has ::1\n{out}");
    }
    assert!(out.contains("rust_we_socket: all passed"), "{out}");
    assert_eq!(code, 0, "{out}");
}

/// The flags samples/c_hello builds with (`compiler` "gcc" or "clang").
fn c_hello_flags(compiler: &str) -> Vec<&'static str> {
    let mut flags = vec!["-m32", "-O2", "-ffreestanding", "-fno-pic", "-fno-stack-protector",
                         "-fno-asynchronous-unwind-tables", "-ffunction-sections", "-fdata-sections", "-fcommon"];
    if compiler == "clang" { flags.push("--target=i386-unknown-none"); }
    flags
}

/// Whether `compiler` runs here.
fn compiler_available(compiler: &str) -> bool {
    Command::new(compiler).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// Compile samples/c_hello's sources with `compiler` and `flags` into `dir`;
/// the objects.
fn compile_c_hello(compiler: &str, flags: &[&str], dir: &Path) -> Vec<std::path::PathBuf> {
    ["crt0", "hello", "util"].iter().map(|name| {
        let obj = dir.join(format!("{name}.o"));
        let out = Command::new(compiler).args(flags)
            .args(["-c", &format!("samples/c_hello/{name}.c"), "-o"]).arg(&obj)
            .output().expect("run the compiler");
        assert!(out.status.success(), "{compiler} {name}.c:\n{}", String::from_utf8_lossy(&out.stderr));
        obj
    }).collect()
}

/// M1: c_hello built by GCC and by clang (each when installed) as i386 ELF
/// objects and linked by this build's lx-link, with and without
/// --gc-sections: string sections, data tables, .bss, a common symbol, a
/// constructor and a destructor, two objects with same-named sections.
#[test]
fn test_c_hello_from_gcc_and_clang() {
    if !kvm_available() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_hello with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let objects = compile_c_hello(compiler, &c_hello_flags(compiler), dir.path());
        for gc in [true, false] {
            let exe = dir.path().join(format!("c_hello_{gc}.exe"));
            let mut link = Command::new(env!("CARGO_BIN_EXE_lx_link"));
            if gc { link.arg("--gc-sections"); }
            let out = link.args(&objects).arg("-o").arg(&exe).output().expect("run lx-link");
            assert!(out.status.success(), "lx-link ({compiler}, gc {gc}):\n{}", String::from_utf8_lossy(&out.stderr));
            let (out, code) = run_sample(exe.to_str().unwrap(), 15);
            assert!(!out.contains("FAIL"), "{compiler}, gc {gc}:\n{out}");
            assert!(out.contains("Hello from C on Warpine!") && out.contains("c_hello: done 7/7"), "{compiler}, gc {gc}:\n{out}");
            assert!(out.contains("c_hello: the destructor ran"), "{compiler}, gc {gc}:\n{out}");
            assert_eq!(code, 0, "{compiler}, gc {gc}:\n{out}");
        }
    }
}

/// WE (ADR-0179 / ADR-0180): samples/we_hello built by GCC and by clang
/// (each when installed) through its Makefile and the SDK: x86-64 objects,
/// the SDK's C runtime built as x86-64 code (`make -C sdk we`), linked by
/// `lx-link --we`; run in long mode with two arguments: every check ok,
/// printf's output flushed at exit, its exit code 7. Then LX and WE side
/// by side: we_exec_lx.exe (32-bit) sees WRP_FAPPTYP_WE, starts we_hello,
/// which starts it back.
#[test]
fn test_we_hello_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping we_hello with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("OS2_MSG={}", env!("CARGO_BIN_EXE_os2msg"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_hello"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make -C samples/we_hello ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_hello.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["one", "two"], 15, &[]);
        assert!(!out.contains("FAIL"), "{compiler}:\n{out}");
        assert_eq!(out.matches("ok   ").count(), 27, "{compiler}:\n{out}");
        assert!(out.contains("Hello from WE") && out.contains("printf works too (3 arguments)")
                && out.contains("we_hello: done"), "{compiler}:\n{out}");
        // Its exit routine ran at the end, with TC_EXIT (0), after main.
        let done = out.find("we_hello: done").unwrap_or(usize::MAX);
        assert!(out.find("we_hello: exit routine, termination code 0").is_some_and(|i| i > done), "{compiler}:\n{out}");
        assert_eq!(code, 7, "{compiler}:\n{out}");
        // Linked with --stack 1M --stack-commit 64K (ADR-0180 addendum
        // part 14): the stack's size, its committed top, deep recursion.
        let deep = dir.path().join("we_deep.exe");
        let (out, _) = run_sample_args(deep.to_str().unwrap(), &["deep"], 15, &[]);
        assert!(!out.contains("FAIL") && out.matches("ok   ").count() == 4, "{compiler} deep:\n{out}");
        // Memory above 4 GB (ADR-0187): DosAllocMem(OBJ_ANY), used and
        // passed to calls, a guard page there; 2.25 GB of it reserved, past
        // the 2 GB pool ADR-0187 gave; OBJ_ANY with the pool full failing;
        // 1 GB more past 4 GB of guest memory, asked for with WRP_OBJ_AREA
        // (ADR-0213 addendum), used, queried, changed, written to a file and read back
        // from it, refused by a call not converted and freed (ADR-0203
        // addenda); 32 GB reserved in the reservation area, a page of each
        // block touched, a commit past the frames refused; a name and a
        // buffer past 4 GB copied below it for DosOpen, DosQueryPathInfo
        // and DosDelete by the generated marks, and a DATETIME, DosOpen's
        // handle and action and DosQueryCurrentDisk's values written there
        // by the sizes their types give (ADR-0210); DOSCALLS' arrays there,
        // copied by their lengths, and DosExecPgm's lists of strings
        // (ADR-0210 addendum 2026-12-19); native calls with their memory
        // there: counts, find buffers, names, a pipe's transaction
        // (ADR-0213 stages 1 and 2); a pool there with its blocks, a
        // queue's element, DosMapCase's string and DosLoadModule's name
        // (stage 3b, round twenty).
        // A host that refuses the memory gives skip lines (ADR-0203
        // addendum, hardening); with `WARPINE_REQUIRE_HIGH_MEMORY` set (CI)
        // they fail the test, so a green run shows the checks ran.
        let required = std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_some();
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["high"], 15, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL"), "{compiler} high:\n{out}");
        assert_eq!(code, 0, "{compiler} high:\n{out}");
        if out.contains("skip ") {
            assert!(!required, "no high memory here, and it is required:\n{out}");
            eprintln!("{compiler} high: the host gives no high memory, its checks skipped");
        } else {
            assert_eq!(out.matches("ok   ").count(), 64, "{compiler} high:\n{out}");
        }
        // The pool alone and no high memory, as such a host gives them
        // (`WARPINE_HIGH_MEMORY`): skip lines, no failure.
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["high"], 15,
                                          &[("WARPINE_CRASH_DIALOG", "off"), ("WARPINE_HIGH_MEMORY", "pool")]);
        assert!(!out.contains("FAIL") && code == 0, "{compiler} pool alone:\n{out}");
        assert!(out.contains("skip memory past 4 GB") && out.matches("ok   ").count() == 19
                || !required && out.contains("skip high memory"), "{compiler} pool alone:\n{out}");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["high"], 15,
                                          &[("WARPINE_CRASH_DIALOG", "off"), ("WARPINE_HIGH_MEMORY", "off")]);
        assert!(!out.contains("FAIL") && code == 0 && out.contains("skip high memory") && !out.contains("ok   "),
                "{compiler} no high memory:\n{out}");
        // The reservation area's size is the host's setting (ADR-0210
        // addendum): 64 GB by default, sixteen blocks of nearly 4 GB; the
        // variable's and the settings file's sizes, the variable first.
        let settings = dir.path().join("area-settings.toml");
        std::fs::write(&settings, "[settings]\nformat = \"1\"\n[high-memory]\narea = \"16G\"\n").unwrap();
        let blocks = |env: &[(&str, &str)]| {
            let (out, code) = run_sample_args(exe.to_str().unwrap(), &["area"], 15, env);
            assert_eq!(code, 0, "{compiler} area:\n{out}");
            out.lines().find_map(|l| l.strip_prefix("the area holds ")?.strip_suffix(" blocks of 4 GB")?.parse::<u32>().ok())
                .unwrap_or_else(|| panic!("{compiler} area:\n{out}"))
        };
        let file = [("WARPINE_SETTINGS_FILE", settings.to_str().unwrap())];
        let both = [file[0], ("WARPINE_HIGH_MEMORY_AREA", "128G")];
        let got = (blocks(&[]), blocks(&file), blocks(&both), blocks(&[("WARPINE_HIGH_MEMORY_AREA", "512G")]));
        if got.0 == 0 {
            assert!(!required, "no memory past 4 GB here, and it is required");
        } else {
            assert_eq!(got, (16, 4, 32, 128), "{compiler}: the default, the file's 16 GB, the variable's 128 GB, 512 GB");
            // As a package in its namespaces, where the settings file is
            // not seen: its anchor passes the size in (`settings::pass_to`).
            let (home, state, run) = (dir.path().join("pkg-home"), dir.path().join("pkg-state"), dir.path().join("pkg-run"));
            let pkg = dir.path().join("area-pkg");
            for d in [home.join("warpine/drive_c"), state.clone(), run.clone(), pkg.clone()] { std::fs::create_dir_all(d).unwrap(); }
            std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            std::fs::copy(&exe, pkg.join("AREA.EXE")).unwrap();
            std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.area\"\nname = \"Area\"\nversion = \"1\"\n\
                program = \"AREA.EXE\"\n").unwrap();
            let wap = home.join("warpine/drive_c/AREA.WAP");
            let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
            assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
            let out = Command::new("timeout").arg("30").arg(warpine()).arg(&wap).arg("area")
                .env("WARPINE_NAMESPACES", "on").env("WARPINE_HEADLESS", "1")
                .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
                .envs(PINNED_ENV.iter().copied()).env("WARPINE_SETTINGS_FILE", &settings).env("RUST_LOG", "warn")
                .stdin(Stdio::null()).output().expect("run warpine");
            let (text, err) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
            if err.contains("no namespaces here") {
                assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required:\n{err}");
            } else {
                assert!(text.contains("the area holds 4 blocks of 4 GB"), "{compiler}: the file's 16 GB inside the package\n{text}{err}");
            }
        }
        // Side by side (ADR-0180 addendum): an LX program starts the WE one,
        // which starts the LX one back; both on drive C.
        let drive_c = dir.path().join("home/warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        std::fs::copy(&exe, drive_c.join("WE_HELLO.EXE")).expect("we_hello.exe built");
        std::fs::copy(dir.path().join("we_exec_lx.exe"), drive_c.join("WE_EXEC_LX.EXE")).expect("we_exec_lx.exe built");
        let home = dir.path().join("home");
        let (out, code) = run_sample_env(drive_c.join("WE_EXEC_LX.EXE").to_str().unwrap(), 30,
                                         &[("XDG_DATA_HOME", home.to_str().unwrap())]);
        assert!(!out.contains("FAIL") && out.contains("we_exec_lx: done 6/6"), "{compiler}:\n{out}");
        assert!(out.contains("we_hello: child, its LX grandchild ended with 11"), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// WE DLLs (ADR-0198): samples/we_dll_test built by GCC and by clang (each
/// when installed) through its Makefile: `lx-link --we --dll` links three
/// WE DLLs and a class library, `lx-link --we` a program importing one of
/// them. The program's load-time imports resolve (an 8-byte fixup in the
/// DLL's data, a DLL importing another, initialized first, both before
/// the program), DosLoadModule / DosQueryProcAddr (by name and ordinal) /
/// DosFreeModule of a WE DLL whose own _DLL_InitTerm gets its handle in
/// RDI and prints at termination, SOMLoadModule calling a WE class
/// library's SOMInitModule, WinLoadLibrary / WinLoadProcedure /
/// WinDeleteLibrary of the same DLL (round seven W4), and a 32-bit DLL
/// refused with ERROR_BAD_EXE_FORMAT; then a 32-bit program refused the
/// WE DLL.
#[test]
fn test_we_dlls_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping we_dll_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_dll_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make -C samples/we_dll_test ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_dll_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 15, &[]);
        assert!(!out.contains("FAIL"), "{compiler}:\n{out}");
        assert_eq!(out.matches("ok   ").count(), 21, "{compiler}:\n{out}");
        assert!(out.contains("we_dll_test: done"), "{compiler}:\n{out}");
        // WE_DYN's termination ran in DosFreeModule, with its handle.
        let term = out.find("we_dyn: terminated, its handle as at initialization").unwrap_or(usize::MAX);
        assert!(out.find("ok   DosFreeModule").is_some_and(|i| i > term), "{compiler}:\n{out}");
        // And again in WinDeleteLibrary (round seven W4).
        let again = out.rfind("we_dyn: terminated, its handle as at initialization").unwrap_or(0);
        assert!(again > term && out.find("ok   WinDeleteLibrary").is_some_and(|i| i > again), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
        let lx = dir.path().join("we_dll_lx.exe");
        let (out, code) = run_sample_args(lx.to_str().unwrap(), &[], 15, &[]);
        assert!(!out.contains("FAIL") && out.matches("ok   ").count() == 2 && out.contains("we_dll_lx: done"), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// A WE program's pointer argument at or above 4 GB is refused with
/// ERROR_INVALID_PARAMETER, a PM call WE programs cannot make (the
/// variadic WinSetErrorInfo) fails with PMERR_INVALID_PARAMETERS, and a
/// fault ends the
/// program as a trap, its report naming the page fault
/// (ADR-0180 addendum): built from a small source here.
#[test]
fn test_we_refuses_high_pointers_and_ends_on_a_fault() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("edge.c");
    std::fs::write(&src, r#"
typedef unsigned int ULONG;
ULONG DosWrite(ULONG hf, const void *buf, ULONG cb, ULONG *written);
void DosExit(ULONG action, ULONG result);
ULONG WinSetErrorInfo(ULONG err, ULONG flags);
ULONG WinGetLastError(ULONG hab);
static void say(const char *s) { ULONG n = 0, w; while (s[n]) n++; DosWrite(1, s, n, &w); }
void _start(void) {
    ULONG w;
    say(DosWrite(1, (const void *)0x200000000UL, 4, &w) == 87 ? "ok high pointer\n" : "FAIL high pointer\n");
    // A PM call WE programs may not make (a variadic one; WinSetHook was
    // until round eight W2) fails as PM calls do: 0, with
    // PMERR_INVALID_PARAMETERS (ADR-0188 addendum 7).
    say(WinSetErrorInfo(0x1001, 0) == 0 && (WinGetLastError(0) & 0xFFFF) == 0x1208
        ? "ok unavailable call\n" : "FAIL unavailable call\n");
    say("faulting\n");
    *(volatile int *)16 = 1;
    say("FAIL after the fault\n");
    DosExit(1, 0);
}
"#).expect("write the source");
    let obj = dir.path().join("edge.o");
    let out = Command::new("gcc").args(["-m64", "-O1", "-ffreestanding", "-fno-pic", "-mcmodel=small", "-fno-stack-protector", "-c"])
        .arg(&src).arg("-o").arg(&obj).output().expect("run gcc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("edge.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).arg("--we").arg(&obj).arg("-o").arg(&exe)
        .output().expect("run lx-link");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 15, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(out.contains("ok high pointer") && out.contains("ok unavailable call") && out.contains("faulting"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_ne!(code, 0, "the fault ends the program:\n{out}");
    // Through WE's 64-bit IDT, not a triple fault (ADR-0180 addendum).
    assert!(out.contains("CPU Exception #14") && !out.contains("Triple Fault"), "{out}");
}

/// A freestanding WE program from `body` (C after the OS/2 declarations,
/// with `_start`), compiled by GCC and linked by `lx-link --we` in `dir`.
fn build_we_program(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    build_we_program_with(dir, name, body, &[])
}

/// [`build_we_program`] with more `lx-link` arguments.
fn build_we_program_with(dir: &Path, name: &str, body: &str, link_args: &[&str]) -> std::path::PathBuf {
    let src = dir.join(format!("{name}.c"));
    std::fs::write(&src, format!(r#"
typedef unsigned int ULONG;
ULONG DosWrite(ULONG hf, const void *buf, ULONG cb, ULONG *written);
void DosExit(ULONG action, ULONG result);
static void say(const char *s) {{ ULONG n = 0, w; while (s[n]) n++; DosWrite(1, s, n, &w); }}
{body}
"#)).expect("write the source");
    let obj = dir.join(format!("{name}.o"));
    let out = Command::new("gcc").args(["-m64", "-O1", "-ffreestanding", "-fno-pic", "-mcmodel=small", "-fno-stack-protector", "-c"])
        .arg(&src).arg("-o").arg(&obj).output().expect("run gcc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let exe = dir.join(format!("{name}.exe"));
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).arg("--we").args(link_args).arg(&obj).arg("-o").arg(&exe)
        .output().expect("run lx-link");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    exe
}

/// A WE program's faults end it as OS/2 ends a 32-bit program's: its exit
/// list runs with `TC_TRAP` after a fault on thread 1, on another thread
/// (thread 1 runs it), and after its stack ran out; a routine that faults
/// itself ends, and the next one runs.
#[test]
fn we_faults_run_the_exit_list() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let common = "ULONG DosExitList(ULONG op, void (*fn)(ULONG)); \
        ULONG DosCreateThread(ULONG *tid, void (*fn)(unsigned long), unsigned long param, ULONG flags, ULONG cb); \
        ULONG DosSleep(ULONG ms); \
        static void r1(ULONG tc) { say(tc == 2 ? \"r1 trap\\n\" : \"r1 other\\n\"); *(volatile int *)16 = 1; say(\"FAIL r1\\n\"); DosExitList(3, 0); } \
        static void r2(ULONG tc) { say(tc == 2 ? \"r2 trap\\n\" : \"r2 other\\n\"); DosExitList(3, 0); } \
        static void worker(unsigned long p) { (void)p; *(volatile int *)16 = 1; } \
        static int deep(int n) { volatile char big[4096]; big[0] = (char)n; return deep(n + 1) + big[0]; }";
    let cases = [
        ("main", "DosExitList(1 | (1 << 8), r1); DosExitList(1 | (2 << 8), r2); *(volatile int *)16 = 1;", "r1 trap"),
        ("thread", "ULONG tid; DosExitList(1 | (2 << 8), r2); DosCreateThread(&tid, worker, 0, 0, 65536); DosSleep(10000);", ""),
        ("overflow", "DosExitList(1 | (2 << 8), r2); deep(0);", ""),
    ];
    for (name, body, also) in cases {
        let exe = build_we_program(dir.path(), name, &format!("{common} void _start(void) {{ {body} say(\"FAIL after\\n\"); DosExit(1, 0); }}"));
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(out.contains("r2 trap") && !out.contains("FAIL"), "{name}: the exit list after the fault:\n{out}");
        assert!(also.is_empty() || out.contains(also), "{name}:\n{out}");
        assert_ne!(code, 0, "{name}:\n{out}");
    }
}

/// A host's `SIGTERM` (`XCPT_SIGNAL_KILLPROC`) ends a WE program at once,
/// its exit list given `TC_KILLPROCESS` (ADR-0180 addendum, robustness
/// part 9). Before, the signal waited for 32-bit code that never came,
/// and the process ended only by the grace kill, about 5 s later, without
/// its exit list.
#[test]
fn a_we_program_ends_on_sigterm_through_its_exit_list() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = build_we_program(dir.path(), "term", "ULONG DosExitList(ULONG op, void (*fn)(ULONG)); ULONG DosSleep(ULONG ms); \
        static void r(ULONG tc) { say(tc == 3 ? \"exit list killproc\\n\" : \"FAIL exit list code\\n\"); DosExitList(3, 0); } \
        void _start(void) { DosExitList(1, r); say(\"ready\\n\"); for (;;) DosSleep(100); }");
    let mut child = Command::new(warpine()).arg(&exe)
        .env("WARPINE_HEADLESS", "1").env("WARPINE_CRASH_DIALOG", "off")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let mut stdout = child.stdout.take().unwrap();
    let mut out = Vec::new();
    use std::io::Read;
    let mut byte = [0u8; 1];
    while !out.ends_with(b"ready\n") && stdout.read(&mut byte).unwrap_or(0) == 1 { out.push(byte[0]); }
    let asked = std::time::Instant::now();
    let _ = Command::new("kill").args(["-TERM", &child.id().to_string()]).status();
    let ended = (0..200).any(|_| { std::thread::sleep(Duration::from_millis(25)); child.try_wait().ok().flatten().is_some() });
    let took = asked.elapsed();
    if !ended { let _ = child.kill(); let _ = child.wait(); }
    stdout.read_to_end(&mut out).ok();
    let out = String::from_utf8_lossy(&out);
    assert!(ended && took < Duration::from_secs(3), "ended {ended} after {took:?}:\n{out}");
    assert!(out.contains("exit list killproc") && !out.contains("FAIL"), "{out}");
}

/// A WE program's 64-bit values are passed whole or refused, never cut:
/// a thread's parameter above 4 GB reaches the thread in RDI whole, and a
/// UCONV conversion whose input count holds more than 32 bits is refused
/// by its handler (`ULS_INVALID`, as any count past what one call
/// converts; round twenty), its places left as they were, while the same
/// call with a proper count converts.
#[test]
fn we_values_are_passed_whole_or_refused() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let body = "ULONG DosCreateThread(ULONG *tid, void (*fn)(unsigned long), unsigned long param, ULONG flags, ULONG cb); \
        ULONG DosWaitThread(ULONG *tid, ULONG option); \
        typedef unsigned short UniChar; typedef void *UconvObject; typedef unsigned long size_t; \
        int UniCreateUconvObject(UniChar *name, UconvObject *obj); \
        int UniUconvToUcs(UconvObject obj, void **in, size_t *inleft, UniChar **out, size_t *outleft, size_t *subst); \
        static void worker(unsigned long p) { say(p == 0x123456789aUL ? \"ok param\\n\" : \"FAIL param\\n\"); } \
        void _start(void) { \
            ULONG tid; UniChar name[1] = {0}; UconvObject obj; char text[4] = \"abc\"; UniChar buf[8]; \
            DosCreateThread(&tid, worker, 0x123456789aUL, 0, 65536); DosWaitThread(&tid, 0); \
            if (UniCreateUconvObject(name, &obj) != 0) { say(\"FAIL object\\n\"); DosExit(1, 1); } \
            void *in = text; UniChar *out = buf; size_t inleft = 0x100000003UL, outleft = 8, subst = 0; \
            say(UniUconvToUcs(obj, &in, &inleft, &out, &outleft, &subst) != 0 && inleft == 0x100000003UL && in == (void *)text \
                ? \"ok refused\\n\" : \"FAIL refused\\n\"); \
            inleft = 3; \
            say(UniUconvToUcs(obj, &in, &inleft, &out, &outleft, &subst) == 0 && inleft == 0 && outleft == 5 && buf[0] == 'a' \
                ? \"ok converted\\n\" : \"FAIL converted\\n\"); \
            DosExit(1, 0); }";
    let exe = build_we_program(dir.path(), "values", body);
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[]);
    for line in ["ok param", "ok refused", "ok converted"] { assert!(out.contains(line), "missing {line}:\n{out}"); }
    assert!(!out.contains("FAIL") && code == 0, "{out}");
}

/// A WE program runs from a package (ADR-0180 addendum, robustness part
/// 6): `wap build` takes it (its tables are LX's), and `warpine NAME.WAP`
/// runs it in place, in the package's confinement, its exit code passing
/// out.
#[test]
fn a_we_program_runs_from_its_package() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = build_we_program(dir.path(), "pkgwe",
        "void _start(void) { say(\"hello from a WE package\\n\"); DosExit(1, 5); }");
    let (home, state, run) = (dir.path().join("home"), dir.path().join("state"), dir.path().join("run"));
    let drive_c = home.join("warpine/drive_c");
    for d in [drive_c.clone(), state.clone(), run.clone()] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(&exe, pkg.join("WEPROG.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.we\"\nname = \"WE\"\nversion = \"1\"\n\
        program = \"WEPROG.EXE\"\n[permissions]\nnetwork = \"none\"\n").unwrap();
    let wap = drive_c.join("WE.WAP");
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
    assert!(text.contains("hello from a WE package"), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(5), "its exit code:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
}

/// we_xcpt_test (ADR-0180 addendum, robustness part 7): a WE program's
/// exception handlers through the SDK's 64-bit layouts — a handler fixing
/// a write to a NULL page and continuing (the SSE state kept across it), a
/// breakpoint passed on by an inner handler, DosRaiseException with
/// parameters, DosUnwindException, `longjmp` out of a handler unwinding
/// it, signals to a handler (part 9) — then a fault with no handler left
/// ending it as a trap; and a raise nobody handles running the exit list.
/// GCC and clang.
#[test]
fn we_exception_handlers_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_xcpt_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_xcpt_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("we_xcpt_test: done 22/22"), "{compiler}:\n{out}");
        assert_ne!(code, 0, "{compiler}: the last fault ends it as a trap:\n{out}");
        // A raise nobody handles: the exit list runs, given TC_EXCEPTION.
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["raise"], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("the exit list ran with TC_EXCEPTION: ok"), "{compiler} raise:\n{out}");
        assert_ne!(code, 0, "{compiler}: an unhandled raise ends the program:\n{out}");
    }
}

/// we_struct_test (ADR-0180 addendum, robustness part 11): structures a WE
/// program passes laid out for 64-bit code — EAOP2 to DosOpen,
/// DosCreateDir, DosQueryPathInfo and DosSetPathInfo, FILELOCKL, LISTIO
/// and LISTIOL arrays, PRFPROFILE — converted for the handlers and back;
/// an EAOP2 pointer above 4 GB refused. GCC and clang.
#[test]
fn we_structures_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_struct_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_struct_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("we_struct_test: done 18/18"), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// we_vio_test (ADR-0180 addendum, part 17): a WE program's VIO, KBD and
/// MOU calls through os2/sub.h, arguments in WE's order reaching the
/// subsystems as Pascal stack slots: VioGetMode with the 64-bit
/// VIOMODEINFO, cells written and read back, the cursor, VioWrtTTY from
/// memory above 4 GB and with every pointer in the reservation area
/// (ADR-0213 addendum 2026-12-20), KbdGetStatus, KbdCharIn, the mouse. GCC
/// and clang.
#[test]
fn we_vio_kbd_mou_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_vio_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_vio_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("we_vio_test: done 20/20"), "{compiler}:\n{out}");
        // Every pointer of a call in the reservation area (round twenty-two).
        for line in ["VioGetMode's VIOMODEINFO in the area", "VioWrtCharStrAtt and VioReadCellStr with everything in the area",
                     "VioReadCharStr with its count below 4 GB and its buffer in the area", "VioWrtTTY from the area",
                     "an answer into the area where no memory is fails the call", "a call reads from a read-only page of the area"] {
            assert!(out.contains(&format!("we_vio_test: {line}: ok")), "{compiler}: {line}\n{out}");
        }
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// we_pm_test (ADR-0188): a WE PM program whose window procedure is 64-bit
/// code called back with System V arguments: WM_CREATE, WinSendMsg's
/// MPARAMs and MRESULT, a posted message, WM_PAINT with GPI, the message
/// loop with the 64-bit QMSG, WM_DESTROY; then (round six W2) WinFileDlg,
/// WinFontDlg and WinCreateHelpInstance with their 64-bit structures, the
/// dialogs ended by their 64-bit dialog procedures; (round eight W1)
/// DevOpenDC and SplQmOpen with a 64-bit DEVOPENSTRUC, GpiPolygons with
/// a 64-bit POLYGON; (W2) hooks called System V; (round nine W3) the
/// input, message-filter, send-message and journal-record hooks with their
/// QMSG / SMHSTRUCT at 64 bits, MPARAMs whole; (W4) DRAGTRANSFER and
/// OBJCLASS at 64 bits; last (ADR-0188
/// addendum 7) refused calls: PM's fail with 0 and PMERR_INVALID_PARAMETERS,
/// a DOS call with ERROR_INVALID_PARAMETER. GCC and clang.
#[test]
fn we_pm_program_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_pm_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_pm_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        // The strings past 4 GB (ADR-0210 stage 6) need the host's high
        // memory; required with `WARPINE_REQUIRE_HIGH_MEMORY` (CI).
        let done = if out.contains("skipped: no memory past 4 GB") {
            assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{compiler}: no memory past 4 GB, and it is required:\n{out}");
            "we_pm_test: done 56/56"
        } else {
            for line in ["WinRegisterClass with its name past 4 GB", "WinCreateWindow with its class and text past 4 GB, the text in its CREATESTRUCT",
                         "WinCreateStdWindow with them there",
                         "... and its procedure's own call with a string there, inside it", "WinSetWindowText from the area",
                         "a string in memory not committed answers as one below 4 GB does",
                         "WinCalcFrameRect through a subclass, its rectangle past 4 GB",
                         "WinQueryWindowText on a subclassed control, its buffer past 4 GB",
                         "GpiMove and GpiQueryCurrentPosition with their points past 4 GB",
                         "GpiQueryTextBox with its string and its points past 4 GB",
                         "PrfQueryProfileString with its names, default and buffer past 4 GB",
                         "DrgAddStrHandle and DrgQueryStrName with their strings past 4 GB",
                         "WinPeekMsg with its QMSG past 4 GB, its message parameters whole",
                         "a notebook page's BOOKPAGEINFO and its strings past 4 GB",
                         "a spin button's array and its strings past 4 GB",
                         "an MLE's transfer buffer, IPT, count and MLE_SEARCHDATA past 4 GB",
                         "a slider's scale text, a circular slider's SHORTs and CSBITMAPDATA past 4 GB",
                         "WinBroadcastMsg(BMSG_SEND) gives a built-in window its pointer past 4 GB",
                         "WinQueryClassInfo with its CLASSINFO past 4 GB",
                         "WinDispatchMsg with its QMSG past 4 GB, its message parameters whole",
                         "DevOpenDC with its open data and its strings past 4 GB: another queue is not found",
                         "SplQmOpen with them there: no queue",
                         "... and the PDF printer's queue opens, named there",
                         "PrfQueryProfile with its PRFPROFILE and its buffers past 4 GB",
                         "GpiPolygons with its POLYGON and its points past 4 GB fills the triangle",
                         "WinCreateHelpInstance with its HELPINIT and its strings past 4 GB",
                         "WinSetFileIcon with its ICONINFO past 4 GB", "... and its icon file's name read there: no such file",
                         "WinCreateWindow with its control data and presentation parameters past 4 GB, whole in WM_CREATE",
                         "... the presentation parameters read there", "... and a scroll bar's SBCDATA and colour read there",
                         "WinFileDlg with its FILEDLG and its title past 4 GB",
                         "WinFontDlg with its FONTDLG past 4 GB, the family written there",
                         "... its client's handle written past 4 GB after WM_CREATE ran",
                         "... and the record its procedure asked for from inside the call",
                         "WinQueryWindowRect and WinQueryWindowPos write records past 4 GB",
                         "WinSetRect and WinInflateRect change one there", "WinQueryWindowText writes a buffer there, as long as the call says"] {
                assert!(out.contains(&format!("we_pm_test: {line}: ok")), "{compiler}: {line}\n{out}");
            }
            "we_pm_test: done 94/94"
        };
        assert!(!out.contains("FAIL") && out.contains(done), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// we_xproc_test (round eight W4, ADR-0188 addendum 10): two WE programs
/// on the session's desktop server; the parent's WinSendMsg, WinPostMsg
/// and WinBroadcastMsg(HWND_DESKTOP) give the child's window procedure
/// parameters past 32 bits whole (desktop protocol 30), and the child's
/// MRESULT past 32 bits comes back whole (round nine W2, protocol 31).
/// GCC and clang.
#[test]
fn we_programs_pass_whole_mparams_to_each_other() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_xproc_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_xproc_test.exe");
        let script = dir.path().join("session.script");
        std::fs::write(&script, "20000 quit\n").unwrap();
        let out = run_gui_script_env(exe.to_str().unwrap(), &script, true, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("we_xproc_test: done 7/7"), "{compiler}:\n{out}");
    }
}

/// we_callin_test (round thirty): the calls Warpine makes into a WE program
/// that no other WE sample checks, each a System V call with its
/// structures at the program's width: WM_MINMAXFRAME's SWP (from
/// WinSetWindowPos and WinSetMultWindowPos), a subclassed frame's
/// WM_QUERYFRAMECTLCOUNT / WM_FORMATFRAME, WM_PRESPARAMCHANGED,
/// WinSendDlgItemMsg, the help hook, the message-control hook's seven
/// arguments, a message dispatched by interest, the journal-playback
/// hook's QMSG, the ten hook kinds Warpine calls for no program refused,
/// WM_DDE_INITIATE / WM_DDE_INITIATEACK with a DDEINIT at 64
/// bits (it was the 32-bit one), a notebook's BKN_PAGESELECTED and a user
/// button's BN_PAINT. GCC and clang.
#[test]
fn we_program_is_called_with_its_structures_at_64_bits() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_callin_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_callin_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("we_callin_test: done 24/24"), "{compiler} (exit {code:?}):\n{out}");
    }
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

/// we_input_test (round thirty-seven): the calls Warpine makes into a WE
/// program that need the pointer's or the keyboard's input, each a System
/// V call with its structures at the program's width: WM_CONTROLPOINTER,
/// the menu's messages and an owner-drawn item (its handle of 64 bits),
/// the drag notifications of a (subclassed) container and a value set,
/// CN_ENTER, CN_CONTEXTMENU, WM_QUERYTRACKINFO; and those a painted
/// control makes. The drags' images, a slider's, a value set's and a
/// picture button's control data and a menu's template lie in the
/// reservation area. GCC and clang.
#[test]
fn gui_we_program_is_called_by_the_users_input() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")), format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_input_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_input_test.exe");
        assert_scripted_checks_pass(exe.to_str().unwrap(), "we_input_test", 32, WE_INPUT_STEPS);
    }
}

/// we_big_test (round thirty-three, ADR-0210 addendum 2026-12-20): a
/// memory object of more than 4 GB in a WE program, through Warpine's
/// memory calls with 64-bit sizes (WrpAllocMem / WrpSetMem / WrpQueryMem).
/// 6 GB reserved as one block in the reservation area, its run told whole,
/// pages committed at both ends and across its 4 GB mark, written, read
/// and taken by other calls; what cannot be given refused; a second block
/// of 8 GB; the calls at the places DosAllocMem has. GCC and clang.
/// Skipped by the sample without the host's memory past 4 GB, required
/// with `WARPINE_REQUIRE_HIGH_MEMORY` (CI).
#[test]
fn we_program_holds_a_memory_object_of_more_than_4_gb() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_big_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_big_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        if out.contains("skipped: no memory past 4 GB") {
            assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{compiler}: no memory past 4 GB, and it is required:\n{out}");
            continue;
        }
        assert!(!out.contains("FAIL") && out.contains("we_big_test: done 31/31"), "{compiler} (exit {code:?}):\n{out}");
    }
}

/// dde_width_test (round thirty): WinDdeInitiate from a 32-bit program to a
/// WE one and the other way. The DDEINIT, whose two pointers make its
/// layout differ, is written at the sender's width and rewritten at the
/// receiver's when the message arrives; WinDdeRespond's too.
#[test]
fn dde_initiate_between_a_32_bit_program_and_a_we_one() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let build = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", build.path().join("sdk").display()),
                format!("BUILD={}", build.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/dde_width_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    for (parent, child) in [("dde_width_test.exe", "dde_width_test_we.exe"), ("dde_width_test_we.exe", "dde_width_test.exe")] {
        // Both on drive C, where the parent finds its child beside itself.
        let home = tempfile::tempdir().expect("tempdir");
        let dir = home.path().join("warpine/drive_c/DW");
        std::fs::create_dir_all(&dir).unwrap();
        for name in [parent, child] { std::fs::copy(build.path().join(name), dir.join(name)).unwrap(); }
        let script = home.path().join("session.script");
        std::fs::write(&script, "20000 quit\n").unwrap();
        let exe = dir.join(parent);
        let data_home = home.path().to_str().unwrap();
        let out = run_gui_script_args(exe.to_str().unwrap(), &[child], &script, true,
                                      &[("XDG_DATA_HOME", data_home), ("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("dde_width_test: done 4/4"), "{parent} with {child}:\n{out}");
    }
}

/// we_pm_controls (ADR-0188 addendum): dialogs, menus and controls in a WE
/// PM program: the frame's menu from its resources (MM_QUERYITEM),
/// WinQueryClassInfo's 64-bit window procedure, a pointer above 4 GB kept
/// by WinSetWindowPtr, a menu command, WinDlgBox run from a window
/// procedure with a 64-bit dialog procedure (WM_INITDLG's parameters,
/// LN_SELECT, an owner-drawn list box's WM_MEASUREITEM / WM_DRAWITEM, a
/// timer, BM_CLICK, WinDismissDlg's result). Message parameters past 32
/// bits whole through a broadcast within the program and a send to another
/// thread's window (ADR-0188 addendum 5), whose MRESULT past 32 bits
/// comes back whole (round seven W2). GCC and clang.
#[test]
fn we_pm_controls_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_pm_controls"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_pm_controls.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains("we_pm_controls: done 26/26"), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// we_cnr_test (round seven W3, ADR-0188 addendum): a container in a WE
/// PM program, its structures with 8-byte pointers: records and field
/// infos allocated, chained and inserted (RECORDINSERT, FIELDINFOINSERT),
/// CNRINFO set and queried (a title above 4 GB back whole), a search for
/// text above 4 GB, CM_QUERYRECORDRECT, and the owner's CN_EMPHASIS,
/// CN_BEGINEDIT / CN_ENDEDIT and WM_DRAWITEM structures; CM_SORTRECORD
/// calling the program's comparison and CM_FILTER the filter, a pStorage
/// above 4 GB given back whole (round eight W3).
/// GCC and clang.
#[test]
fn we_cnr_test_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_cnr_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_cnr_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        // The structures past 4 GB (round thirty-four) need the
        // reservation area.
        let done = if out.contains("skipped: no reservation area") {
            assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{compiler}: no reservation area, and it is required:\n{out}");
            "we_cnr_test: done 23/23"
        } else {
            for line in ["CM_SETCNRINFO and CM_INSERTRECORD with their structures past 4 GB",
                         "CM_SEARCHSTRING with its SEARCHSTRING past 4 GB",
                         "CM_QUERYRECORDRECT and CM_QUERYRECORDFROMRECT with their structures past 4 GB",
                         "CM_INVALIDATERECORD and CM_REMOVERECORD with their array past 4 GB",
                         // Stand-ins released with their containers (round thirty-six).
                         "70000 titles past 4 GB on containers made and destroyed: none refused"] {
                assert!(out.contains(&format!("we_cnr_test: {line}: ok")), "{compiler}: {line}\n{out}");
            }
            "we_cnr_test: done 28/28"
        };
        assert!(!out.contains("FAIL") && out.contains(done), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// The file of the checks known to fail when a WE program's `OBJ_ANY`
/// memory comes from the reservation area first (ADR-0213 addendum).
const WE_AREA_GAPS: &str = "tests/we_area_gaps.txt";

/// WE samples with their `OBJ_ANY` memory from the reservation area first
/// (`WARPINE_HIGH_MEMORY=area`, ADR-0213 addendum 2026-12-19): every
/// `OBJ_ANY` block as if asked for with `WRP_OBJ_AREA`. A call that takes
/// memory only in the pool's window fails here, whether or not a sample
/// asks for area memory by name. The checks that
/// fail are exactly those `tests/we_area_gaps.txt` lists: a new one is a
/// call that lost the area (or a new check of a call that never had it),
/// and one that passes now is a gap closed, to strike off the list. One
/// compiler: the gaps are Warpine's, not the compiler's.
#[test]
fn we_samples_with_memory_from_the_area_first() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("OS2_MSG={}", env!("CARGO_BIN_EXE_os2msg")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc")),
                format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))];
    // (sample, make target, program, arguments)
    let samples: [(&str, &[&str], &str, &[&str]); 7] = [
        ("we_hello", &[], "we_hello.exe", &["high"]), ("we_vio_test", &[], "we_vio_test.exe", &[]),
        ("we_pm_test", &[], "we_pm_test.exe", &[]), ("we_pm_controls", &[], "we_pm_controls.exe", &[]),
        ("we_cnr_test", &[], "we_cnr_test.exe", &[]), ("we_socket_test", &[], "we_socket_test.exe", &[]),
        ("c_som_test", &["we"], "c_som_test_we.exe", &[]),
    ];
    let mut failing = std::collections::BTreeSet::new();
    for (sample, target, exe, args) in samples {
        let out = Command::new("make").args(["-s", "-C", &format!("samples/{sample}")]).args(target).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make {sample} ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let (out, code) = run_sample_args(dir.path().join(exe).to_str().unwrap(), args, 30,
                                       &[("WARPINE_CRASH_DIALOG", "off"), ("WARPINE_HIGH_MEMORY", "area"), ("WARPINE_HIGH_MEMORY_AREA", "64G")]);
        if out.contains("skipped: no memory past 4 GB") || out.contains("skip ") {
            assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{sample}: no memory past 4 GB, and it is required:\n{out}");
            return;
        }
        // Each ran to its end: a gap fails a check, it ends no program
        // (one that ended early would hide its later checks, and read as
        // gaps closed).
        // we_hello's `high` mode prints no such line: it ends with its
        // count of failed checks, 0 with no gap of its own listed.
        let ended = if args.is_empty() { out.contains(&format!("{sample}: done")) } else { code == 0 };
        assert!(ended, "{sample} did not run to its end (exit {code}):\n{out}");
        failing.extend(out.lines().filter(|l| l.contains("FAIL")).map(|l| l.trim().to_string()));
    }
    let listed: std::collections::BTreeSet<String> = std::fs::read_to_string(WE_AREA_GAPS).expect("the gaps' file")
        .lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
    let new: Vec<_> = failing.difference(&listed).collect();
    let closed: Vec<_> = listed.difference(&failing).collect();
    assert!(new.is_empty() && closed.is_empty(),
            "with OBJ_ANY memory from the area first ({compiler}):\n  failing but not in {WE_AREA_GAPS} (a regression, or a new gap to list): {new:#?}\n  listed but passing (a gap closed: strike it off): {closed:#?}");
}

/// The three-place test (ADR-0213 addendum 2026-12-19, round eighteen):
/// samples/we_places makes every call a WE program can make with its
/// memory anywhere (its generated calls.inc, held to Warpine's table by
/// `loader::we_places`) three times, its pointers below 4 GB, in the pool's
/// window and in the reservation area, and the three answers are the
/// same: the result and every byte the pointers name, nothing written
/// past them. DOSCALLS' calls, then PMWIN's and PMGPI's with a message
/// queue and a window. Enough of them succeed that the comparison is of
/// calls doing their work, not only of calls failing alike. GCC and clang.
#[test]
fn we_calls_answer_alike_at_three_places() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_places"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("we_places.exe");
        // (arguments, the calls made, the fewest that succeed)
        for (args, calls, succeed) in [(&[][..], WE_PLACES_DOS_CALLS, 139), (&["pm"][..], WE_PLACES_PM_CALLS, 140)] {
            let (out, code) = run_sample_args(exe.to_str().unwrap(), args, 60, &[("WARPINE_CRASH_DIALOG", "off")]);
            if out.contains("skip the three places") {
                assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{compiler}: no memory past 4 GB, and it is required:\n{out}");
                continue;
            }
            assert!(!out.contains("FAIL") && code == 0, "{compiler} {args:?} (exit {code}):\n{out}");
            // (A VIO call that writes to the screen puts its escape
            // sequences before its own line.)
            assert_eq!(out.lines().filter(|l| l.contains("ok   ") && l.ends_with("at the three places")).count(), calls, "{compiler} {args:?}:\n{out}");
            let done = out.lines().find_map(|l| l.strip_prefix("we_places: done, ")).unwrap_or_else(|| panic!("{compiler} {args:?}: not done\n{out}"));
            let numbers: Vec<usize> = done.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
            assert_eq!((numbers[0], numbers[2]), (calls, 0), "{compiler} {args:?}: {done}");
            assert!(numbers[1] >= succeed, "{compiler} {args:?}: {} calls succeeded, fewer than {succeed}\n{out}", numbers[1]);
        }
    }
}

/// The calls samples/we_places makes: DOSCALLS', and PMWIN's with PMGPI's
/// (its calls.inc, which `loader::we_places` writes; a call that becomes
/// native joins it, and these counts with it).
const WE_PLACES_DOS_CALLS: usize = 196;
const WE_PLACES_PM_CALLS: usize = 229;

/// GDB debugs a WE program (ADR-0180 addendum, robustness part 8): lx-link
/// writes an ELF64 (x86-64) debug companion with its DWARF relocated, and
/// the stub speaks x86-64 — a breakpoint by function name, arguments
/// above 32 bits, a backtrace, `finish` with a 64-bit value, the program
/// going on to its end.
#[test]
fn gdb_debugs_a_we_program() {
    let has = |tool: &str| Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has("gdb") || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("g.c");
    std::fs::write(&src, "typedef unsigned int ULONG;\n\
        ULONG DosWrite(ULONG hf, const void *buf, ULONG cb, ULONG *written);\n\
        void DosExit(ULONG action, ULONG result);\n\
        static void say(const char *s) { ULONG n = 0, w; while (s[n]) n++; DosWrite(1, s, n, &w); }\n\
        volatile long counter = 5;\n\
        long add3(long a, long b, long c) {\n    long s = a + b + c;\n    return s * 2;\n}\n\
        void _start(void) {\n    long r = add3(1, 2, 0x100000000L);\n    counter = r;\n    say(\"done\\n\");\n    DosExit(1, 0);\n}\n").unwrap();
    let obj = dir.path().join("g.o");
    let out = Command::new("gcc").args(["-m64", "-g", "-O0", "-ffreestanding", "-fno-pic", "-mcmodel=small", "-fno-stack-protector", "-c"])
        .arg(&src).arg("-o").arg(&obj).output().expect("run gcc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("g.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).arg("--we").arg(&obj).arg("-o").arg(&exe).output().expect("run lx-link");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let dbg = dir.path().join("g.dbg");
    let elf = std::fs::read(&dbg).expect("an ELF64 companion");
    assert_eq!((&elf[..4], elf[4], u16::from_le_bytes([elf[18], elf[19]])), (&b"\x7fELF"[..], 2, 62), "ELF64, EM_X86_64");
    // A socket of the test's own: a TCP port picked, let go and given
    // on could be taken by another test meanwhile.
    let sock = dir.path().join("gdb.sock");
    let mut child = Command::new(warpine())
        .arg("--gdb").arg(format!("unix:{}", sock.display())).arg(&exe)
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let gdb = Command::new("timeout")
        .args(["60", "gdb", "-nx", "-batch", "-ex", "set confirm off", "-ex", "set tcp connect-timeout 20"])
        .args(["-ex", &format!("symbol-file {}", dbg.display())])
        .args(["-ex", &format!("target remote {}", sock.display())])
        .args(["-ex", "break add3", "-ex", "continue", "-ex", "print c", "-ex", "bt", "-ex", "finish", "-ex", "continue"])
        .output().expect("run gdb");
    let text = String::from_utf8_lossy(&gdb.stdout).into_owned() + &String::from_utf8_lossy(&gdb.stderr);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if child.try_wait().expect("try_wait").is_some() { break; }
        if std::time::Instant::now() >= deadline { let _ = child.kill(); panic!("warpine did not end after the gdb session:\n{text}"); }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut program_out = String::new();
    use std::io::Read;
    child.stdout.take().unwrap().read_to_string(&mut program_out).ok();
    for want in ["Breakpoint 1, add3 (a=1, b=2, c=4294967296)", "g.c:7", "$1 = 4294967296", "in _start () at",
                 "Value returned is $2 = 8589934598"] {
        assert!(text.contains(want), "gdb did not show {want:?}:\n{text}");
    }
    assert!(program_out.contains("done"), "the program went on to its end:\n{program_out}\n{text}");
}

/// GDB debugs a WE DLL (round seven W4): lx-link writes a WE DLL's ELF64
/// companion from -g objects, the stub's library list names it with the
/// DLL's object addresses, and a breakpoint in the DLL (pending until the
/// list is read) stops there with its argument and source line; the
/// program goes on to its end with the DLL's result.
#[test]
fn gdb_debugs_a_we_dll() {
    let has = |tool: &str| Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has("gdb") || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let gcc = |src: &str, text: &str| {
        let (c, o) = (dir.path().join(format!("{src}.c")), dir.path().join(format!("{src}.o")));
        std::fs::write(&c, text).unwrap();
        let out = Command::new("gcc").args(["-m64", "-g", "-O0", "-ffreestanding", "-fno-pic", "-mcmodel=small", "-fno-stack-protector", "-c"])
            .arg(&c).arg("-o").arg(&o).output().expect("run gcc");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        o
    };
    let dll_obj = gcc("wegdll", "unsigned long _DLL_InitTerm(unsigned long hmod, unsigned long flag) {\n    return hmod != 0 && flag <= 1;\n}\n\
        long dll_mul(long a, long b) {\n    long p = a * b;\n    return p + 1;\n}\n");
    let exe_obj = gcc("weg", "typedef unsigned int ULONG;\n\
        ULONG DosWrite(ULONG hf, const void *buf, ULONG cb, ULONG *written);\n\
        void DosExit(ULONG action, ULONG result);\n\
        long dll_mul(long a, long b);\n\
        void _start(void) {\n    ULONG w;\n    DosWrite(1, dll_mul(6, 0x100000000L) == 0x600000001L ? \"ok\\n\" : \"no\\n\", 3, &w);\n    DosExit(1, 0);\n}\n");
    let (dll, exe) = (dir.path().join("wegdll.dll"), dir.path().join("weg.exe"));
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).args(["--we", "--dll", "--export", "dll_mul"]).arg(&dll_obj).arg("-o").arg(&dll)
        .output().expect("run lx-link");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).arg("--we").arg(&exe_obj).arg(&dll).arg("-o").arg(&exe).output().expect("run lx-link");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let elf = std::fs::read(dir.path().join("wegdll.dbg")).expect("the DLL's ELF64 companion");
    assert_eq!((&elf[..4], elf[4], u16::from_le_bytes([elf[18], elf[19]])), (&b"\x7fELF"[..], 2, 62), "ELF64, EM_X86_64");
    // A socket of the test's own: a TCP port picked, let go and given
    // on could be taken by another test meanwhile.
    let sock = dir.path().join("gdb.sock");
    let mut child = Command::new(warpine())
        .arg("--gdb").arg(format!("unix:{}", sock.display())).arg(&exe)
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let gdb = Command::new("timeout")
        .args(["60", "gdb", "-nx", "-batch", "-ex", "set confirm off", "-ex", "set tcp connect-timeout 20"])
        .args(["-ex", &format!("symbol-file {}", dir.path().join("weg.dbg").display())])
        .args(["-ex", &format!("target remote {}", sock.display())])
        .args(["-ex", "sharedlibrary", "-ex", "info sharedlibrary", "-ex", "set breakpoint pending on",
               "-ex", "break dll_mul", "-ex", "continue", "-ex", "print b", "-ex", "finish", "-ex", "continue"])
        .output().expect("run gdb");
    let text = String::from_utf8_lossy(&gdb.stdout).into_owned() + &String::from_utf8_lossy(&gdb.stderr);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if child.try_wait().expect("try_wait").is_some() { break; }
        if std::time::Instant::now() >= deadline { let _ = child.kill(); panic!("warpine did not end after the gdb session:\n{text}"); }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut program_out = String::new();
    use std::io::Read;
    child.stdout.take().unwrap().read_to_string(&mut program_out).ok();
    for want in ["wegdll.dbg", "Breakpoint 1, dll_mul (a=6, b=4294967296)", "wegdll.c:5", "$1 = 4294967296",
                 "Value returned is $2 = 25769803777"] {
        assert!(text.contains(want), "gdb did not show {want:?}:\n{text}");
    }
    assert!(program_out.contains("ok"), "the program went on to its end with the DLL's result:\n{program_out}\n{text}");
}

/// GDB reads and writes a WE program's memory above 4 GB (ADR-0187): the
/// stub takes the high-memory window's addresses as calls do. The program
/// fills an allocation made with `DosAllocMem(OBJ_ANY)`; at a breakpoint
/// GDB prints the string there and the pointer's value, and changes a byte,
/// which the program then sees. Then the same past the pool, in the
/// reservation area at 512 GB, through its entries (ADR-0210 addendum),
/// asked for with `WRP_OBJ_AREA`.
#[test]
fn gdb_reaches_a_we_programs_memory_above_4_gb() {
    let has = |tool: &str| Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has("gdb") || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("h.c");
    std::fs::write(&src, "typedef unsigned int ULONG;\n\
        ULONG DosWrite(ULONG hf, const void *buf, ULONG cb, ULONG *written);\n\
        ULONG DosAllocMem(void **pp, ULONG cb, ULONG flags);\n\
        void DosExit(ULONG action, ULONG result);\n\
        static void say(const char *s) { ULONG n = 0, w; while (s[n]) n++; DosWrite(1, s, n, &w); }\n\
        void look(char *p) {\n    p[15] = 0;\n}\n\
        void _start(void) {\n    char *p = 0;\n    const char *t = \"high above 4 GB\";\n\
            if (DosAllocMem((void **)&p, 4096, 0x1 | 0x2 | 0x10 | 0x400) || (unsigned long)p < 0x100000000UL) { say(\"no high memory\\n\"); DosExit(1, 1); }\n\
            for (int i = 0; i < 15; i++) p[i] = t[i];\n    look(p);\n\
            say(p[0] == 'H' ? \"changed by gdb\\n\" : \"unchanged\\n\");\n\
            char *q = 0;\n    const char *u = \"past the pool..\";\n\
            if (DosAllocMem((void **)&q, 0x1000000, 0x1 | 0x2 | 0x10 | 0x40000000)\n\
                || (unsigned long)q < 0x8000000000UL) { say(\"no area\\n\"); DosExit(1, 1); }\n\
            for (int i = 0; i < 15; i++) q[i] = u[i];\n    look(q);\n\
            say(q[0] == 'P' ? \"area changed by gdb\\n\" : \"area unchanged\\n\");\n    DosExit(1, 0);\n}\n").unwrap();
    let obj = dir.path().join("h.o");
    let out = Command::new("gcc").args(["-m64", "-g", "-O0", "-ffreestanding", "-fno-pic", "-mcmodel=small", "-fno-stack-protector", "-c"])
        .arg(&src).arg("-o").arg(&obj).output().expect("run gcc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("h.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).arg("--we").arg(&obj).arg("-o").arg(&exe).output().expect("run lx-link");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let dbg = dir.path().join("h.dbg");
    // A socket of the test's own: a TCP port picked, let go and given
    // on could be taken by another test meanwhile.
    let sock = dir.path().join("gdb.sock");
    let mut child = Command::new(warpine())
        .arg("--gdb").arg(format!("unix:{}", sock.display())).arg(&exe)
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    let gdb = Command::new("timeout")
        .args(["60", "gdb", "-nx", "-batch", "-ex", "set confirm off", "-ex", "set tcp connect-timeout 20"])
        .args(["-ex", &format!("symbol-file {}", dbg.display())])
        .args(["-ex", &format!("target remote {}", sock.display())])
        .args(["-ex", "break look", "-ex", "continue", "-ex", "printf \"at %#lx\\n\", (unsigned long)p",
               "-ex", "x/s p", "-ex", "set var p[0] = 'H'", "-ex", "x/s p", "-ex", "continue",
               "-ex", "printf \"at %#lx\\n\", (unsigned long)p", "-ex", "x/s p", "-ex", "set var p[0] = 'P'", "-ex", "x/s p", "-ex", "continue"])
        .output().expect("run gdb");
    let text = String::from_utf8_lossy(&gdb.stdout).into_owned() + &String::from_utf8_lossy(&gdb.stderr);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if child.try_wait().expect("try_wait").is_some() { break; }
        if std::time::Instant::now() >= deadline { let _ = child.kill(); panic!("warpine did not end after the gdb session:\n{text}"); }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut program_out = String::new();
    use std::io::Read;
    child.stdout.take().unwrap().read_to_string(&mut program_out).ok();
    assert!(text.contains("at 0x1"), "the allocation lies above 4 GB:\n{text}");
    assert!(text.contains("\"high above 4 GB\""), "gdb read the string above 4 GB:\n{text}");
    assert!(text.contains("\"High above 4 GB\""), "gdb wrote a byte above 4 GB:\n{text}");
    assert!(program_out.contains("changed by gdb"), "the program saw gdb's write:\n{program_out}\n{text}");
    assert!(text.contains("at 0x80"), "the second allocation lies in the area at 512 GB:\n{text}");
    assert!(text.contains("\"past the pool..\""), "gdb read the string in the area:\n{text}");
    assert!(text.contains("\"Past the pool..\""), "gdb wrote a byte in the area:\n{text}");
    assert!(program_out.contains("area changed by gdb"), "the program saw gdb's write in the area:\n{program_out}\n{text}");
}

/// A WE program declares the x86-64 psABI level it needs (`lx-link
/// --cpu-level`): one needing x86-64-v3 runs AVX2 code where the host
/// gives it (WE vCPUs get XSAVE and AVX state), and is refused before it
/// runs where not; one needing v4 is refused on a host without AVX-512.
#[test]
fn we_programs_get_the_cpu_level_they_declare() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let body = "void _start(void) { int x; say(\"go\\n\"); \
        __asm__ volatile(\"vpxor %%ymm0, %%ymm0, %%ymm0\\n vpcmpeqd %%ymm1, %%ymm1, %%ymm1\\n \
                          vpsubd %%ymm1, %%ymm0, %%ymm0\\n vmovd %%xmm0, %0\\n vzeroupper\" : \"=r\"(x) :: \"xmm0\", \"xmm1\"); \
        say(x == 1 ? \"ok avx2\\n\" : \"FAIL avx2\\n\"); DosExit(1, 0); }";
    let v3 = build_we_program_with(dir.path(), "avx2", body, &["--cpu-level", "3"]);
    // The refusal is Warpine's message on standard error: both streams.
    let run_both = |exe: &std::path::Path| {
        let out = Command::new("timeout").arg("15").arg(warpine()).arg(exe)
            .env("WARPINE_HEADLESS", "1").env("WARPINE_CRASH_DIALOG", "off")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
            .stdin(Stdio::null()).output().expect("run warpine");
        (String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr), out.status.code().unwrap_or(-1))
    };
    let (out, code) = run_both(&v3);
    let host_v3 = ["avx2", "bmi1", "bmi2", "fma", "f16c", "lzcnt", "movbe"].iter()
        .all(|f| std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default().split_whitespace().any(|w| w == *f));
    if out.contains("ok avx2") {
        assert_eq!(code, 0, "{out}");
    } else {
        assert!(!host_v3, "the host has x86-64-v3, but the program did not run:\n{out}");
        assert!(out.contains("needs x86-64-v3") && code != 0, "refused before it runs:\n{out}");
    }
    let avx512 = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default().contains(" avx512f");
    if !avx512 {
        let v4 = build_we_program_with(dir.path(), "v4", "void _start(void) { say(\"FAIL ran\\n\"); DosExit(1, 0); }", &["--cpu-level", "4"]);
        let (out, code) = run_both(&v4);
        assert!(!out.contains("FAIL ran") && out.contains("needs x86-64-v4") && code != 0, "{out}");
    }
}

/// A WE program runs with execute protection (free memory faults when
/// executed), cannot reach the 16-bit API handlers through the Far16
/// thunk tile (WE programs get no tile); its own INT 3 and a return to a
/// non-canonical address end it as traps, with a failing exit code — never
/// as a quiet exit 0.
#[test]
fn we_traps_end_as_traps() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let cases = [
        // Free memory in the program area is not executable (it ran: WE had
        // no execute protection before 2026-12-10).
        ("exec", "void _start(void) { say(\"go\\n\"); ((void (*)(void))0xE00010UL)(); say(\"FAIL after\\n\"); DosExit(1, 0); }"),
        ("tile", "void _start(void) { say(\"go\\n\"); ((void (*)(void))0xF00010UL)(); say(\"FAIL after\\n\"); DosExit(1, 0); }"),
        ("int3", "void _start(void) { say(\"go\\n\"); __asm__ volatile(\"int3\"); say(\"FAIL after\\n\"); DosExit(1, 0); }"),
        ("noncanon", "void _start(void) { say(\"go\\n\"); void *f = (void *)DosWrite; \
            __asm__ volatile(\"movabs $0x8000000000000000, %%rax\\n push %%rax\\n jmp *%0\" :: \"r\"(f) : \"rax\"); \
            say(\"FAIL after\\n\"); DosExit(1, 0); }"),
    ];
    for (name, body) in cases {
        let exe = build_we_program(dir.path(), name, body);
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 15, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(out.contains("go") && !out.contains("FAIL"), "{name}:\n{out}");
        assert_ne!(code, 0, "{name}: a trap, not a clean exit:\n{out}");
        assert!(!out.contains("Triple Fault"), "{name}:\n{out}");
    }
}

/// lx-link refuses position-independent code with a message that says
/// how to build instead, and writes no executable.
#[test]
fn test_lx_link_refuses_position_independent_code() {
    if !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut flags = c_hello_flags("gcc");
    flags.retain(|f| *f != "-fno-pic");
    flags.push("-fpic");
    let objects = compile_c_hello("gcc", &flags, dir.path());
    let exe = dir.path().join("pic.exe");
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).args(&objects).arg("-o").arg(&exe)
        .output().expect("run lx-link");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("-fno-pic") && err.contains("R_386_GOT"), "{err}");
    assert!(!exe.exists());
}

/// M2 (ADR-0096): samples/c_sdk_test built with the SDK — os2.h, the
/// Pascal-order VIO calls and the small C runtime — by GCC and by clang
/// (each when installed), through the SDK's own Makefiles into a temporary
/// directory, then run with two arguments.
#[test]
fn test_c_sdk_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_sdk_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let sdk_build = dir.path().join("sdk");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", sdk_build.display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        for target in ["sdk", "samples/c_sdk_test"] {
            let out = Command::new("make").args(["-s", "-C", target]).args(&vars).output().expect("run make");
            assert!(out.status.success(), "make -C {target} ({compiler}):\n{}{}",
                    String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        let exe = dir.path().join("c_sdk_test.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["alpha", "\"beta gamma\""], 30, &[]);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
        assert!(failures.is_empty(), "{compiler}: {failures:?}\n{out}");
        assert!(out.contains(&format!("c_sdk_test: built by {compiler}")), "{compiler}:\n{out}");
        let done = out.lines().find_map(|l| l.strip_prefix("c_sdk_test: done ")).unwrap_or("");
        let (passed, total) = done.split_once('/').unwrap_or(("", "?"));
        assert!(total.parse::<u32>().is_ok_and(|t| t >= 50) && passed == total,
                "{compiler}: done {done}\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// A package's temporary folder (round nine follow-ups, ADR-0165 addendum
/// 2026-12-18): c_sdk_test's `tmp` mode, run from a `.WAP`, finds `TMP`
/// naming `C:\WARPINE\DATA\<ID>\TMP`, where `tmpnam` and `tmpfile` work
/// (the base environment's C:\TMP is outside the package's grants).
#[test]
fn a_package_has_a_temporary_folder_of_its_own() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    if !kvm_available() || !has_make { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let build = dir.path().join("build");
    let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", build.join("sdk").display()),
                format!("BUILD={}", build.display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    for target in ["sdk", "samples/c_sdk_test"] {
        let out = Command::new("make").args(["-s", "-C", target]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make -C {target}:\n{}", String::from_utf8_lossy(&out.stderr));
    }
    let (home, state, run) = (dir.path().join("home"), dir.path().join("state"), dir.path().join("run"));
    let drive_c = home.join("warpine/drive_c");
    for d in [drive_c.clone(), state.clone(), run.clone()] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(build.join("c_sdk_test.exe"), pkg.join("SDKTEST.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nformat = \"1\"\nid = \"org.warpine.tests.tmp\"\nname = \"TMP\"\n\
        version = \"1\"\nprogram = \"SDKTEST.EXE\"\n[permissions]\nnetwork = \"none\"\n").unwrap();
    let wap = drive_c.join("TMP.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(&wap).arg("tmp")
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("c_sdk_test: TMP=C:\\WARPINE\\DATA\\org.warpine.tests.tmp\\TMP")
            && text.contains("c_sdk_test: done 2/2") && !text.contains("FAIL"),
            "the package's program:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(drive_c.join("WARPINE/DATA/org.warpine.tests.tmp/TMP").is_dir());
}

/// ADR-0123: samples/c_socket_test, built with the SDK's socket headers by
/// GCC and by clang (each when installed) and linked by name, runs the
/// TCP/IP calls over loopback.
#[test]
fn test_c_socket_headers_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_socket_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        for target in ["sdk", "samples/c_socket_test"] {
            let out = Command::new("make").args(["-s", "-C", target]).args(&vars).output().expect("run make");
            assert!(out.status.success(), "make -C {target} ({compiler}):\n{}{}",
                    String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        let exe = dir.path().join("c_socket_test.exe");
        let (out, code) = run_sample(exe.to_str().unwrap(), 30);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
        assert!(failures.is_empty(), "{compiler}: {failures:?}\n{out}");
        assert!(out.contains("c_socket_test: done 24/24"), "{compiler}:\n{out}");
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// ADR-0181: samples/we_socket_test, a WE program built by GCC and clang,
/// networks through TCPIP64: getaddrinfo's 64-bit records, a TCP exchange
/// over 127.0.0.1 (and ::1 where the host has it) with poll, a 64-bit
/// timeval for SO_RCVTIMEO and select, sock_errno's E* numbers.
#[test]
fn we_sockets_through_tcpip64_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping we_socket_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/we_socket_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make -C samples/we_socket_test ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let (out, code) = run_sample(dir.path().join("we_socket_test.exe").to_str().unwrap(), 30);
        assert!(!out.contains("FAIL"), "{compiler}:\n{out}");
        let done = out.lines().find_map(|l| l.strip_prefix("we_socket_test: done ")).unwrap_or("");
        let (passed, total) = done.split_once('/').unwrap_or(("", "?"));
        assert!(total.parse::<u32>().is_ok_and(|t| t >= 17) && passed == total, "{compiler}: done {done}\n{out}");
        // Buffers past 4 GB (ADR-0210 stage 6), where the host gives the
        // memory; required with `WARPINE_REQUIRE_HIGH_MEMORY` (CI).
        if out.contains("skipped: no memory past 4 GB") {
            assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{compiler}: no memory past 4 GB, and it is required:\n{out}");
        } else {
            for line in ["send and recv with buffers past 4 GB", "sendto and recvfrom with buffers past 4 GB",
                         "a receive of 2 MB past 4 GB takes what there is",
                         "bind, getsockname and connect with addresses past 4 GB",
                         "setsockopt and getsockopt with values past 4 GB", "poll with its records past 4 GB",
                         "recvfrom gives the sender's address past 4 GB",
                         "inet_pton and inet_ntop past 4 GB, the result the program's pointer",
                         "getnameinfo and gethostname past 4 GB", "interface names past 4 GB",
                         // Round twenty-one (ADR-0213 stage 4): the calls
                         // that refused memory there.
                         "select with its set and timeout past 4 GB", "ioctl(FIONREAD) writes its int past 4 GB",
                         "SIOCGIFCONF with its record and list past 4 GB", "SIOCGIFFLAGS with its record past 4 GB",
                         "getaddrinfo with its names, hints and result's place past 4 GB",
                         "a result's place that is no memory fails the call"] {
                assert!(out.contains(&format!("PASS  {line}")), "{compiler}: {line}\n{out}");
            }
        }
        if have_ipv6_loopback() {
            assert!(out.contains("PASS  IPv6: accept, send, recv (ssize_t)"), "{compiler}: the host has ::1\n{out}");
        }
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// ADR-0181: samples/c_socket6_test, built with the SDK's headers by GCC
/// and clang: inet_pton / inet_ntop, getaddrinfo / getnameinfo, and (where
/// the host has an IPv6 loopback) AF_INET6 over ::1 and a v4-mapped sender.
#[test]
fn ipv6_and_getaddrinfo_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_socket6_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        for target in ["sdk", "samples/c_socket6_test"] {
            let out = Command::new("make").args(["-s", "-C", target]).args(&vars).output().expect("run make");
            assert!(out.status.success(), "make -C {target} ({compiler}):\n{}{}",
                    String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        let exe = dir.path().join("c_socket6_test.exe");
        let (out, code) = run_sample(exe.to_str().unwrap(), 30);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
        assert!(failures.is_empty(), "{compiler}: {failures:?}\n{out}");
        let done = out.lines().find_map(|l| l.strip_prefix("c_socket6_test: done ")).unwrap_or("");
        let (passed, total) = done.split_once('/').unwrap_or(("", "?"));
        assert!(total.parse::<u32>().is_ok_and(|t| t >= 14) && passed == total, "{compiler}: done {done}\n{out}");
        if have_ipv6_loopback() {
            assert!(out.contains("PASS  data over IPv6"), "{compiler}: the host has ::1\n{out}");
        }
        assert_eq!(code, 0, "{compiler}:\n{out}");
    }
}

/// ADR-0101: every structure the C SDK declares that Open Watcom's headers
/// declare too has the same size and field offsets: tests/sdk_layout/
/// layout.c prints them, built by Open Watcom with its headers and by GCC
/// and clang with the SDK's, and the three outputs must match.
#[test]
fn sdk_structure_layouts_match_open_watcom() {
    let watcom = std::env::current_dir().unwrap().join("vendor/watcom");
    let wcl = watcom.join("binl64/wcl386");
    if !kvm_available() || !wcl.exists() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let ow_exe = dir.path().join("layout_ow.exe");
    let out = Command::new(&wcl)
        .args(["-q", "-bt=os2", "-l=os2v2", "layout.c"])
        .arg(format!("-fe={}", ow_exe.display())).arg(format!("-fo={}", dir.path().join("layout_ow.obj").display()))
        .current_dir("tests/sdk_layout")
        .env("WATCOM", &watcom)
        .env("INCLUDE", format!("{}:{}", watcom.join("h/os2").display(), watcom.join("h").display()))
        .env("PATH", format!("{}:{}", watcom.join("binl64").display(), std::env::var("PATH").unwrap_or_default()))
        .output().expect("run wcl386");
    assert!(out.status.success(), "wcl386:\n{}", String::from_utf8_lossy(&out.stdout));
    let (reference, code) = run_sample(ow_exe.to_str().unwrap(), 30);
    assert_eq!(code, 0);
    let reference = reference.replace('\r', "");
    assert!(reference.lines().count() > 1000, "every structure printed:\n{reference}");
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let sdk_build = dir.path().join(format!("sdk-{compiler}"));
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", sdk_build.display())];
        let out = Command::new("make").args(["-s", "-C", "sdk"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "{compiler}: {}", String::from_utf8_lossy(&out.stderr));
        let include = String::from_utf8(Command::new(compiler).args(["-m32", "-print-file-name=include"]).output()
                                        .expect("compiler").stdout).unwrap();
        let obj = dir.path().join(format!("layout_{compiler}.o"));
        let mut cc = Command::new(compiler);
        cc.args(["-m32", "-O1", "-ffreestanding", "-fno-pic", "-fno-stack-protector", "-nostdinc", "-w",
                 "-isystem", "sdk/include", "-isystem", include.trim(), "-c", "tests/sdk_layout/layout.c", "-o"]).arg(&obj);
        if compiler == "clang" { cc.arg("--target=i386-unknown-none"); }
        let out = cc.output().expect("compile");
        assert!(out.status.success(), "{compiler}: {}", String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join(format!("layout_{compiler}.exe"));
        let out = Command::new(env!("CARGO_BIN_EXE_lx_link"))
            .arg("--gc-sections").arg(sdk_build.join("crt0.o")).arg(&obj).arg(sdk_build.join("libos2c.a"))
            .arg("-o").arg(&exe).output().expect("lx-link");
        assert!(out.status.success(), "{compiler}: {}", String::from_utf8_lossy(&out.stderr));
        let (got, code) = run_sample(exe.to_str().unwrap(), 30);
        assert_eq!(code, 0);
        let differ: Vec<String> = reference.lines().zip(got.lines()).filter(|(a, b)| a != b)
            .map(|(a, b)| format!("Open Watcom {a} / {compiler} {b}")).collect();
        assert!(differ.is_empty() && reference.lines().count() == got.lines().count(),
                "{compiler}: layouts differ from Open Watcom's:\n{}", differ.join("\n"));
    }
}

/// ADR-0103 addendum (round eight T5): samples/libcxx_test, LLVM's libc++
/// (the pinned release, ./vendor/setup_libcxx.sh) as the standard library,
/// configured by sdk/libcxx/config, built by clang++ with libc++'s compiled
/// parts (`make -C sdk stdcxx`): containers, strings, algorithms, smart
/// pointers, optional, variant, function and libc++'s exceptions caught;
/// round nine T3: std::exception_ptr and nested exceptions over the
/// runtime's reference counts, <cstdio>'s tmpfile and fscanf; as a WE
/// program too (`make we`, round nine follow-ups). Skips without the
/// fetched release or clang (CI's watcom entry fetches it).
#[test]
fn libcxx_from_clang() {
    libcxx_with("clang");
}

/// samples/libcxx_test built by g++ (round nine T3), where its g++ takes
/// libc++ 19's headers (14, CI's; g++ 16 refuses them, and the Makefiles
/// say so): the same checks as clang's build.
#[test]
fn libcxx_from_gcc() {
    libcxx_with("gcc");
}

/// libcxx_test built by `cc` (and its C++ compiler) and run.
fn libcxx_with(cc: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if !root.join("vendor/libcxx/libcxx-19.1.7.src/include/__config").exists() {
        eprintln!("skipping libcxx_test: libc++ not fetched (./vendor/setup_libcxx.sh)");
        return;
    }
    let cxx = if cc == "clang" { "clang++" } else { "g++" };
    if !compiler_available(cc) || !compiler_available(cxx) {
        eprintln!("skipping libcxx_test: {cc} not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={cc}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    // The 32-bit program, then the WE one (round nine follow-ups).
    for (target, goal) in [("sdk", "stdcxx"), ("samples/libcxx_test", "all"), ("sdk", "we-stdcxx"), ("samples/libcxx_test", "we")] {
        let out = Command::new("make").args(["-s", "-C", target, goal]).args(&vars).output().expect("run make");
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if text.contains("refuses libc++") {
            eprintln!("skipping libcxx_test with {cc}: {}", text.trim());
            return;
        }
        assert!(out.status.success() && !text.contains("skipped"), "make -C {target} {goal} ({cc}):\n{text}");
    }
    for name in ["libcxx_test.exe", "libcxx_test_we.exe"] {
        let exe = dir.path().join(name);
        let (out, code) = run_sample(exe.to_str().unwrap(), 30);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
        assert!(failures.is_empty(), "{cc} {name}: {failures:?}\n{out}");
        assert!(out.contains("libcxx_test: done 27/27"), "{cc} {name}: {out}");
        assert_eq!(code, 0, "{cc} {name}: {out}");
    }
}

/// tests/sdk_macros.c uses every macro the SDK's C headers make from the
/// compiler's predefined ones, as C and C++ at both widths: which of those
/// a compiler predefines differs by compiler and version.
#[test]
fn sdk_macros_expand_with_gcc_and_clang() {
    for (cc, cxx) in [("gcc", "g++"), ("clang", "clang++")] {
        if !compiler_available(cc) || !compiler_available(cxx) {
            eprintln!("skipping sdk_macros with {cc}: not installed");
            continue;
        }
        for (width, target) in [("-m32", "--target=i386-unknown-none"), ("-m64", "--target=x86_64-unknown-none")] {
            let include = Command::new(cc).args([width, "-print-file-name=include"]).output().expect("run the compiler");
            let include = String::from_utf8_lossy(&include.stdout).trim().to_owned();
            for (compiler, lang, std) in [(cc, "c", "gnu11"), (cc, "c", "gnu17"), (cxx, "c++", "gnu++17"), (cxx, "c++", "gnu++20")] {
                let mut cmd = Command::new(compiler);
                cmd.args([width, "-x", lang, &format!("-std={std}"), "-nostdinc", "-fsyntax-only", "-Wall", "-Wextra", "-Werror"]);
                if cc == "clang" { cmd.arg(target); }
                if lang == "c++" { cmd.args(["-nostdinc++", "-isystem", "sdk/include/c++"]); } else { cmd.arg("-ffreestanding"); }
                let out = cmd.args(["-isystem", "sdk/include", "-isystem", &include, "tests/sdk_macros.c"])
                    .current_dir(env!("CARGO_MANIFEST_DIR")).output().expect("run the compiler");
                assert!(out.status.success(), "{compiler} {width} -std={std}:\n{}", String::from_utf8_lossy(&out.stderr));
            }
        }
    }
}

/// ADR-0207: samples/cxx_callback_test, built by g++ and by clang++: a C++
/// exception thrown in a window procedure (WinSendMsg, WinDispatchMsg, a
/// send inside another procedure) or a hook (WinCallMsgFilter) is caught by
/// the code that called the API, the frames between run their destructors
/// and Warpine's calls go on. The calls whose API has work left are left
/// too, Warpine finishing it (round thirty-one): a message box's and a
/// dialog's loop, a dialog's creation, owner drawing, and the hooks of
/// WinSetMsgInterest, WinSendMsg, WinGetMsg and WinDrawText. One thrown in
/// a drag's DM_DRAGOVER (the session's script moves the pointer over the
/// window), whose end sends messages, ends the program through
/// std::terminate. A throw out of a DLL's initialization or
/// termination is caught around DosLoadModule or DosFreeModule, and one out
/// of WM_DESTROY around WinDestroyWindow, the windows gone (ADR-0207
/// addenda 2026-12-18). As a WE program too
/// (`make we`, round nine follow-ups).
#[test]
fn cxx_exceptions_leave_calls_into_the_program() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for (compiler, cxx) in [("gcc", "g++"), ("clang", "clang++")] {
        if !compiler_available(compiler) || !compiler_available(cxx) {
            eprintln!("skipping cxx_callback_test with {cxx}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        // The 32-bit program, then the WE one (round nine follow-ups).
        for (target, goal) in [("sdk", "all"), ("samples/cxx_callback_test", "all"), ("sdk", "we"), ("samples/cxx_callback_test", "we")] {
            let out = Command::new("make").args(["-s", "-C", target, goal]).args(&vars).output().expect("run make");
            assert!(out.status.success(), "make -C {target} {goal} ({cxx}):\n{}{}",
                    String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        for name in ["cxx_callback_test.exe", "cxx_callback_test_we.exe"] {
            let exe = dir.path().join(name);
            let (out, code) = run_sample(exe.to_str().unwrap(), 30);
            let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
            assert!(failures.is_empty(), "{cxx} {name}: {failures:?}\n{out}");
            assert!(out.contains("cxx_callback_test: done 40/40"), "{cxx} {name}:\n{out}");
            assert_eq!(code, 0, "{cxx} {name}:\n{out}");

            // The refused kind: the pointer moves over the window (PM's
            // (0, 0) to (600, 400), the screen's bottom left) while it drags.
            let script = dir.path().join("drag.script");
            // The moves go on for a while: a slow start still gets some.
            let moves: String = (0..40).map(|i| format!("{} move {} {}\n", 1000 + 200 * i, 100 + 5 * (i % 8), 700 - 5 * (i % 8))).collect();
            std::fs::write(&script, format!("{moves}12000 quit\n")).unwrap();
            let out = run_gui_script_args(exe.to_str().unwrap(), &["refused"], &script, true, &[]);
            assert!(out.contains("cxx_callback_test: throwing from DM_DRAGOVER"), "{cxx} {name}:\n{out}");
            assert!(out.contains("cxx_callback_test: std::terminate"), "{cxx} {name}: its terminate handler ran\n{out}");
            // Not caught around DrgDrag, which never returns either
            // (each would print a FAIL line).
            assert!(!out.contains("FAIL"), "{cxx} {name}:\n{out}");
        }
    }
}

/// ADR-0103: samples/cxx_test, C++ built by g++ and by clang++ with the
/// SDK's C++ runtime and lx-link's unwind tables: static construction and
/// destruction, new and delete, virtual calls, typeid and dynamic_cast,
/// exceptions through frames with destructors, rethrow, catch by base and
/// by pointer, std::bad_alloc and std::bad_cast, static locals, a second
/// thread, and an OS/2 exception handler leaving the chain when an
/// exception passes its frame. An uncaught exception ends the program
/// through std::terminate with exit code 3.
#[test]
fn test_cxx_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for (compiler, cxx) in [("gcc", "g++"), ("clang", "clang++")] {
        if !compiler_available(compiler) || !compiler_available(cxx) {
            eprintln!("skipping cxx_test with {cxx}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        for target in ["sdk", "samples/cxx_test"] {
            let out = Command::new("make").args(["-s", "-C", target]).args(&vars).output().expect("run make");
            assert!(out.status.success(), "make -C {target} ({cxx}):\n{}{}",
                    String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        let exe = dir.path().join("cxx_test.exe");
        let (out, code) = run_sample(exe.to_str().unwrap(), 30);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
        assert!(failures.is_empty(), "{cxx}: {failures:?}\n{out}");
        assert!(out.contains(&format!("cxx_test: built by {cxx}")), "{cxx}:\n{out}");
        let done = out.lines().find_map(|l| l.strip_prefix("cxx_test: done ")).unwrap_or("");
        let (passed, total) = done.split_once('/').unwrap_or(("", "?"));
        assert!(total.parse::<u32>().is_ok_and(|t| t >= 40) && passed == total, "{cxx}: done {done}\n{out}");
        assert!(out.ends_with("cxx_test: the global's destructor ran at exit\n"), "{cxx}: destructors at exit\n{out}");
        assert_eq!(code, 0, "{cxx}:\n{out}");

        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["uncaught"], 30, &[]);
        assert!(out.contains("cxx_test: throwing with no handler"), "{cxx}:\n{out}");
        assert_eq!(code, 3, "{cxx}: std::terminate ends the program with abort's code\n{out}");
    }
}

/// C++ for WE programs (ADR-0109 addendum 2026-12-11): samples/cxx_test
/// built again as a WE program (`make we`: the SDK's C++ runtime as x86-64
/// code, lx-link --we) by g++ and clang++: the same checks, the DLL's
/// through CXXWE.DLL, a WE DLL with its own runtimes whose unwind tables
/// they register (round seven W4), exceptions unwinding through the
/// program's unwind object, OS/2
/// handlers' 64-bit records left when an exception passes them, an access
/// violation thrown as a C++ exception from a handler; an uncaught one
/// ends it through std::terminate with exit code 3.
#[test]
fn test_cxx_we_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for (compiler, cxx) in [("gcc", "g++"), ("clang", "clang++")] {
        if !compiler_available(compiler) || !compiler_available(cxx) {
            eprintln!("skipping cxx_test (WE) with {cxx}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/cxx_test", "we"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make we ({cxx}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("cxx_test_we.exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
        assert!(failures.is_empty(), "{cxx}: {failures:?}\n{out}");
        assert!(out.contains(&format!("cxx_test: built by {cxx}")) && out.contains("cxx_test: done 47/47"), "{cxx}:\n{out}");
        assert!(out.ends_with("cxx_test: the global's destructor ran at exit\n"), "{cxx}: destructors at exit\n{out}");
        assert_eq!(code, 0, "{cxx}:\n{out}");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), &["uncaught"], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(out.contains("cxx_test: throwing with no handler"), "{cxx}:\n{out}");
        assert_eq!(code, 3, "{cxx}: std::terminate ends the program with abort's code\n{out}");
    }
}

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

/// ADR-0097: samples/c_pm_test — a PM program built with the SDK's pm.h by
/// GCC and by clang (each when installed): a frame and client, the message
/// loop, window procedures called back by Warpine, sent and posted
/// messages, a timer, window words and text, rectangles, atoms, and GPI
/// drawing read back. It ends itself; the script only bounds it.
#[test]
fn gui_c_pm_from_gcc_and_clang() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_pm_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        let out = Command::new("make").args(["-s", "-C", "samples/c_pm_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let exe = dir.path().join("c_pm_test.exe");
        assert!(assert_scripted_checks_pass_env(exe.to_str().unwrap(), "c_pm_test", 54, "15000 quit\n", &[]),
                "{compiler}: c_pm_test did not run");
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

/// A GDB stop request (the interrupt byte, Ctrl-C) stops a program that
/// spins in guest code without calling Warpine: the stub kicks every vCPU
/// out of KVM_RUN (ADR-0104 addendum). Spoken in raw RSP, since a batch GDB
/// cannot send Ctrl-C: continue, interrupt, expect a stop reply, kill.
#[test]
fn gdb_interrupts_a_program_spinning_in_guest_code() {
    use std::io::{Read, Write};
    let has = |tool: &str| Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has("make") || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = ["CC=gcc".to_string(), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/c_gdb_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // A socket of the test's own: a TCP port picked, let go and given
    // on could be taken by another test meanwhile.
    let sock = dir.path().join("gdb.sock");
    let mut child = Command::new(warpine())
        .arg("--gdb").arg(format!("unix:{}", sock.display())).arg(dir.path().join("c_gdb_test.exe")).arg("spin")
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("spawn warpine");
    // The stub listens once the program is loaded.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut conn = loop {
        match std::os::unix::net::UnixStream::connect(&sock) {
            Ok(c) => break c,
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => { let _ = child.kill(); panic!("no stub at {}: {e}", sock.display()); }
        }
    };
    conn.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    let send = |conn: &mut std::os::unix::net::UnixStream, body: &str| {
        let sum = body.bytes().fold(0u8, |a, b| a.wrapping_add(b));
        conn.write_all(format!("${body}#{sum:02x}").as_bytes()).unwrap();
    };
    // Every packet the stub sends until `deadline`, acknowledged; the
    // first whose body starts with one of `want`.
    let wait_for = |conn: &mut std::os::unix::net::UnixStream, want: &[&str], secs: u64| -> Option<String> {
        let until = std::time::Instant::now() + Duration::from_secs(secs);
        let mut buf = Vec::new();
        while std::time::Instant::now() < until {
            let mut chunk = [0u8; 512];
            if let Ok(n) = conn.read(&mut chunk) { buf.extend_from_slice(&chunk[..n]); }
            while let Some(start) = buf.iter().position(|&b| b == b'$') {
                let Some(hash) = buf[start..].iter().position(|&b| b == b'#') else { break };
                if buf.len() < start + hash + 3 { break; }
                let body = String::from_utf8_lossy(&buf[start + 1..start + hash]).into_owned();
                buf.drain(..start + hash + 3);
                conn.write_all(b"+").unwrap();
                if want.iter().any(|w| body.starts_with(w)) { return Some(body); }
            }
        }
        None
    };
    send(&mut conn, "?");
    assert!(wait_for(&mut conn, &["S", "T"], 10).is_some(), "no first stop reply");
    send(&mut conn, "c");
    // Let it spin, then interrupt.
    std::thread::sleep(Duration::from_millis(500));
    let asked = std::time::Instant::now();
    conn.write_all(&[0x03]).unwrap();
    // Without the kick a vCPU spinning at ring 3 never leaves KVM_RUN, so a
    // lost kick means no stop reply at all; how soon one comes is only the
    // host's scheduling (a 1.5 s limit failed once under the whole suite's
    // load, 2026-12-14), so the wait is long and the time only reported.
    let stop = wait_for(&mut conn, &["S", "T"], 10);
    let took = asked.elapsed();
    eprintln!("gdb interrupt: stop reply after {took:?}");
    send(&mut conn, "k");
    let ended = (0..100).any(|_| { std::thread::sleep(Duration::from_millis(50)); child.try_wait().ok().flatten().is_some() });
    if !ended { let _ = child.kill(); }
    assert!(stop.is_some(), "no stop reply {took:?} after the interrupt: the vCPU was not kicked");
}

/// ADR-0102: source-level debugging through Warpine's GDB stub.
/// samples/c_gdb_test is built with -g by GCC and by clang; lx-link writes
/// its debug companion (c_gdb_test.dbg), and GDB, given that file with
/// `symbol-file`, stops on a function by name, shows its source line and
/// arguments, prints a structure through a pointer, finishes the call for
/// its return value, and reads a global, all from the running program.
#[test]
fn gdb_debugs_a_c_program_at_the_source_level() {
    let has = |tool: &str| Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has("make") || !has("gdb") { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_gdb_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/c_gdb_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let (exe, dbg) = (dir.path().join("c_gdb_test.exe"), dir.path().join("c_gdb_test.dbg"));
        assert!(dbg.exists(), "{compiler}: lx-link wrote no debug companion");

        // A free port: bind to 0, note it, release it for warpine. GDB
        // retries the connection until the stub listens (tcp auto-retry).
        // A socket of the test's own: a TCP port picked, let go and given
        // on could be taken by another test meanwhile.
        let sock = dir.path().join("gdb.sock");
        let mut child = Command::new(warpine())
            .arg("--gdb").arg(format!("unix:{}", sock.display())).arg(&exe)
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().expect("spawn warpine");
        let gdb = Command::new("timeout")
            .args(["60", "gdb", "-nx", "-batch", "-ex", "set confirm off", "-ex", "set tcp connect-timeout 20"])
            .args(["-ex", &format!("symbol-file {}", dbg.display())])
            .args(["-ex", &format!("target remote {}", sock.display())])
            // The DLLs' companions come from the stub's library list
            // (ADR-0104): gdbdll.dll's at the first stop, gdbdyn.dll's when
            // DosLoadModule loads it, which the pending breakpoint waits for.
            // `sharedlibrary`: GDB 16 lists the first list's libraries
            // without reading their symbols until asked.
            .args(["-ex", "sharedlibrary", "-ex", "info sharedlibrary", "-ex", "set breakpoint pending on",
                   "-ex", "break add_points", "-ex", "break scale_point", "-ex", "break dyn_twice",
                   "-ex", "continue", "-ex", "print *b",
                   "-ex", "finish", "-ex", "print counter", "-ex", "print greeting",
                   "-ex", "continue", "-ex", "print *p", "-ex", "continue", "-ex", "print v", "-ex", "continue"])
            .output().expect("run gdb");
        let text = String::from_utf8_lossy(&gdb.stdout).into_owned() + &String::from_utf8_lossy(&gdb.stderr);
        // Bounded: a stub that never got its client would wait forever.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(st) = child.try_wait().expect("try_wait") { break st; }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                panic!("{compiler}: warpine did not end after the gdb session:\n{text}");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut program_out = String::new();
        use std::io::Read;
        child.stdout.take().unwrap().read_to_string(&mut program_out).ok();
        for want in ["gdbdll.dbg",
                     "Breakpoint 1, add_points (a=", "c_gdb_test.c:31",
                     "a->x += b->x;",
                     "$1 = {x = 30, y = 40}",
                     "Value returned is $2 = 73",
                     "$3 = 1",
                     "$4 = \"debugging\"",
                     "Breakpoint 2, scale_point (p=", "gdbdll.c:13", "int before = p->x;",
                     "$5 = {x = 31, y = 42}",
                     "Breakpoint 3, dyn_twice (v=21) at ", "gdbdyn.c:11",
                     "$6 = 21",
                     "unloaded shared library"] {
            assert!(text.contains(want), "{compiler}: gdb did not show {want:?}:\n{text}");
        }
        assert!(program_out.contains("c_gdb_test: debugging, sum 73, counter 1"), "{compiler}: {program_out}");
        assert!(program_out.contains("c_gdb_test: scaled by 62, twice 42"), "{compiler}: {program_out}");
        assert_eq!(status.code(), Some(0), "{compiler}: the program ends normally after the session");
    }
}

/// DosGetMessage with Warpine's message files (ADR-0105): `os2msg`
/// compiles `app.txt` and `dsk.txt`; `lx-link` binds `app.msg` into
/// `c_msg_test.exe`; `DSK.MSG` lies in `C:\MSGS`, on CONFIG.SYS's DPATH.
#[test]
fn dos_get_message_reads_bound_and_drive_message_files() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_msg_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("OS2_MSG={}", env!("CARGO_BIN_EXE_os2msg"))];
        let out = Command::new("make").args(["-s", "-C", "samples/c_msg_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let drive_c = dir.path().join("warpine").join("drive_c");
        std::fs::create_dir_all(drive_c.join("MSGS")).expect("mkdir");
        std::fs::copy(dir.path().join("dsk.msg"), drive_c.join("MSGS").join("DSK.MSG")).expect("copy");
        std::fs::write(drive_c.join("CONFIG.SYS"), "SET DPATH=C:\\MSGS;C:\\OS2\r\n").expect("config.sys");
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("c_msg_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
        assert!(text.contains("c_msg_test: done 12/12"), "{compiler}:\n{text}");
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    }
}

/// Warpine Application Packages, step 1 (ADR-0165): samples/wap_hello's
/// program and WAPGREET.DLL, built by GCC and clang, run (the DLL beside
/// the program) and are packed by `make package` with `wap build`, the DLL
/// in LIB/; `wap verify` and `wap list` read the package; a second build
/// gives the same bytes; a package missing the DLL its program imports is
/// refused, as is a manifest with an unknown key.
#[test]
fn wap_packages_built_by_gcc_and_clang_verify() {
    use std::os::unix::fs::PermissionsExt;
    if Command::new("make").arg("--version").output().is_err() { return; }
    let wap = env!("CARGO_BIN_EXE_wap");
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping wap_hello with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")), format!("OS2_WAP={wap}")];
        let out = Command::new("make").args(["-s", "-C", "samples/wap_hello", "all", "package"]).args(&vars)
            .output().expect("run make");
        let made = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "make ({compiler}):\n{made}{}", String::from_utf8_lossy(&out.stderr));
        assert!(made.contains("a valid package") && made.contains("org.warpine.samples.hello")
                && made.contains("utilities-terminal (icon library)") && made.contains("signature:   unsigned"), "{made}");
        if kvm_available() {
            let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("wap_hello.exe"))
                .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
                .envs(PINNED_ENV.iter().copied())
                .env("RUST_LOG", "error")
                .stdin(Stdio::null())
                .output().expect("run warpine");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.contains("FAIL") && text.contains("wap_hello: done 2/2"), "{compiler}:\n{text}");
        }
        let package = dir.path().join("wap_hello.wap");
        // Step 2b: run from the package, in place, with nothing unpacked.
        // Step 6: where Landlock confines (`--sandbox-check`), its
        // manifest's permissions are checked too.
        if kvm_available() {
            let landlock = Command::new(warpine()).arg("--sandbox-check").arg(dir.path()).env("RUST_LOG", "error")
                .env_remove("WARPINE_SANDBOX").output().map(|o| String::from_utf8_lossy(&o.stdout).starts_with("Ok(Confined"))
                .unwrap_or(false);
            let mode: &[&str] = if landlock { &["package", "enforced"] } else { &["package"] };
            let done = if landlock { "wap_hello: done 34/34" } else { "wap_hello: done 31/31" };
            // The runtime and state directories (read-write for every
            // process) apart from drive C, so the grants alone decide.
            let (state, runtime) = (dir.path().join("state"), dir.path().join("runtime"));
            for d in [&state, &runtime] {
                std::fs::create_dir_all(d).unwrap();
                std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            }
            let run = |file: &std::path::Path| Command::new("timeout").arg("30").arg(warpine()).arg(file).args(mode)
                .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                .envs(PINNED_ENV.iter().copied())
                .env("RUST_LOG", "error")
                .stdin(Stdio::null())
                .output().expect("run warpine");
            // A program outside the package, which the package's program
            // starts to write in C:\OS2 (kept from it and from what it
            // starts, ADR-0165 addendum).
            let tools = dir.path().join("warpine/drive_c/TOOLS");
            std::fs::create_dir_all(&tools).unwrap();
            for f in ["wap_hello.exe", "wapgreet.dll"] {
                std::fs::copy(dir.path().join(f), tools.join(f.to_ascii_uppercase())).unwrap();
            }
            let os2 = dir.path().join("warpine/drive_c/OS2");
            // Another package's data, which this one may not even read.
            let other = dir.path().join("warpine/drive_c/WARPINE/DATA/org.warpine.tests.other");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join("SECRET.TXT"), b"other's").unwrap();
            // ADR-0009 addendum 2026-12-13: named from outside its package,
            // the starter passes the file's identity; another file at the
            // path (a link swapped in after its check) is refused unread.
            let refused = Command::new("timeout").arg("30").arg(warpine()).arg(&package)
                .env("WARPINE_PACKAGE_IDENTITY", "0:0")
                .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null())
                .output().expect("run warpine");
            assert!(!refused.status.success() && String::from_utf8_lossy(&refused.stderr).contains("not the package file its starter checked"),
                    "{compiler}: {}", String::from_utf8_lossy(&refused.stderr));
            let out = run(&package);
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && !text.contains("FAIL") && text.contains(done),
                    "{compiler}:\n{text}{}", String::from_utf8_lossy(&out.stderr));
            let folder = dir.path().join("warpine/drive_c/WARPINE/PACKAGES/org.warpine.samples.hello");
            assert_eq!(std::fs::read_dir(&folder).map(|d| d.count()).ok(), Some(0), "the mount point stays empty on the host");
            for planted in ["PLANTED.DLL", "NEW", "CHILD.TXT", "CHILD2.TXT"] {
                assert!(!os2.join(planted).exists(), "C:\\OS2\\{planted} was made");
            }
            // Kept from C:\WARPINE, Warpine's profiles and the session's
            // choice of user profile; its own user profile in its data
            // folder (ADR-0165 addenda).
            let c = dir.path().join("warpine/drive_c");
            assert!(!c.join("WARPINE/PLANTED.EXE").exists() && !c.join("HOME.INI").exists());
            assert!(!std::fs::read(os2.join("OS2SYS.INI")).unwrap_or_default().windows(8).any(|w| w == b"WapHello"));
            assert!(std::fs::read(c.join("WARPINE/DATA/org.warpine.samples.hello/OS2.INI")).unwrap_or_default()
                    .windows(8).any(|w| w == b"WapHello"), "its own user profile");
            // The default sandbox as one set (ADR-0211 decision 1): the
            // same program packed with a manifest that grants nothing.
            if landlock {
                let bare = dir.path().join("bare");
                for sub in ["LIB", "BIN"] { std::fs::create_dir_all(bare.join(sub)).unwrap(); }
                for f in ["WAP_HELLO.EXE", "BIN/OTHER.EXE", "LIB/WAPGREET.DLL"] {
                    std::fs::copy(dir.path().join("pkg").join(f), bare.join(f)).unwrap();
                }
                std::fs::write(bare.join("WAP.TOML"), "[package]\nformat = \"1\"\nid = \"org.warpine.tests.bare\"\nname = \"Bare\"\n\
                                                       version = \"1.0.0\"\nprogram = \"WAP_HELLO.EXE\"\n").unwrap();
                let bare_wap = dir.path().join("bare.wap");
                let built = Command::new(wap).arg("build").arg(&bare).arg("-o").arg(&bare_wap).output().expect("run wap");
                assert!(built.status.success(), "{compiler}: wap build: {}", String::from_utf8_lossy(&built.stderr));
                std::fs::write(c.join("OUTSIDE.TXT"), b"outside").unwrap();
                let out = Command::new("timeout").arg("30").arg(warpine()).arg(&bare_wap).arg("default")
                    .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                    .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                    .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null())
                    .output().expect("run warpine");
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && !text.contains("FAIL") && text.contains("wap_hello: default sandbox 10/10"),
                        "{compiler}: the default sandbox:\n{text}{}", String::from_utf8_lossy(&out.stderr));
                assert!(!c.join("MADE.TXT").exists() && !os2.join("MADE.TXT").exists(), "{compiler}: nothing made outside");
                let data = c.join("WARPINE/DATA/org.warpine.tests.bare");
                assert!(data.join("DEFAULT.TXT").exists() && data.join("TMP/T.TMP").exists(), "{compiler}: its data folder and TMP");
                assert!(std::fs::read(data.join("OS2.INI")).unwrap_or_default().windows(7).any(|w| w == b"WapBare"), "{compiler}: its own user profile");
                assert!(!std::fs::read(os2.join("OS2.INI")).unwrap_or_default().windows(7).any(|w| w == b"WapBare"), "{compiler}: not the user's");
            }
            // Format 4's grants (ADR-0211 decision 2): a named folder made
            // by `:create`, a read-only one, and the loopback network.
            if landlock {
                let four = dir.path().join("four");
                for sub in ["LIB", "BIN"] { std::fs::create_dir_all(four.join(sub)).unwrap(); }
                for f in ["WAP_HELLO.EXE", "BIN/OTHER.EXE", "LIB/WAPGREET.DLL"] {
                    std::fs::copy(dir.path().join("pkg").join(f), four.join(f)).unwrap();
                }
                std::fs::copy("samples/wap_hello/pkg4/WAP.TOML", four.join("WAP.TOML")).unwrap();
                let four_wap = dir.path().join("four.wap");
                let built = Command::new(wap).arg("build").arg(&four).arg("-o").arg(&four_wap).output().expect("run wap");
                assert!(built.status.success(), "{compiler}: wap build: {}", String::from_utf8_lossy(&built.stderr));
                std::fs::create_dir_all(c.join("Pictures")).unwrap();
                std::fs::write(c.join("Pictures/P.TXT"), b"picture").unwrap();
                let out = Command::new("timeout").arg("30").arg(warpine()).arg(&four_wap).arg("format4")
                    .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                    .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                    .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null())
                    .output().expect("run warpine");
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && !text.contains("FAIL") && text.contains("wap_hello: format 4 9/9"),
                        "{compiler}: format 4:\n{text}{}", String::from_utf8_lossy(&out.stderr));
                assert!(c.join("Documents/WapHello/MADE.TXT").exists() && !c.join("Documents/ABOVE.TXT").exists()
                        && !c.join("Pictures/NEW.TXT").exists(), "{compiler}: the grants' reach on the host");
                // The user's overrides (decision 4), from the host's
                // settings: a denial wins over the manifest, and what is
                // allowed is added.
                let settings = dir.path().join("overrides.toml");
                std::fs::write(&settings, "[package-1]\nid = \"org.warpine.tests.four\"\ndeny = [\"pictures\", \"network\"]\n\
                                           allow = [\"C:\\\\EXTRA:rw\"]\n").unwrap();
                std::fs::create_dir_all(c.join("EXTRA")).unwrap();
                let out = Command::new("timeout").arg("30").arg(warpine()).arg(&four_wap).arg("overrides")
                    .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                    .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                    .envs(PINNED_ENV.iter().copied()).env("WARPINE_SETTINGS_FILE", &settings).env("RUST_LOG", "error").stdin(Stdio::null())
                    .output().expect("run warpine");
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && !text.contains("FAIL") && text.contains("wap_hello: overrides 5/5"),
                        "{compiler}: overrides:\n{text}{}", String::from_utf8_lossy(&out.stderr));
                assert!(c.join("EXTRA/E.TXT").exists(), "{compiler}: the allowed folder on the host");
                // A program outside packages with a permissions file
                // beside it (decision 6): its grants in place of the
                // drives. Without the file it reaches the drive.
                let plain = dir.path().join("plain");
                std::fs::create_dir_all(&plain).unwrap();
                for f in ["WAP_HELLO.EXE", "LIB/WAPGREET.DLL"] {
                    std::fs::copy(dir.path().join("pkg").join(f), plain.join(std::path::Path::new(f).file_name().unwrap())).unwrap();
                }
                let run_plain = |mode: &str| Command::new("timeout").arg("30").arg(warpine()).arg(plain.join("WAP_HELLO.EXE")).arg(mode)
                    .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                    .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                    .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null())
                    .output().expect("run warpine");
                let permissions = plain.join("WAP_HELLO.PERMISSIONS");
                std::fs::write(&permissions, "[permissions]\nfiles = [\"C:\\\\PermGrant:create\"]\nnetwork = \"none\"\n").unwrap();
                let checked = Command::new(wap).arg("verify").arg(&permissions).output().expect("run wap");
                let text = String::from_utf8_lossy(&checked.stdout);
                assert!(checked.status.success() && text.contains("a valid permissions file") && text.contains("C:\\PermGrant"),
                        "{compiler}: wap verify of a permissions file:\n{text}{}", String::from_utf8_lossy(&checked.stderr));
                // A package in its granted folder, which it tries to start.
                std::fs::create_dir_all(c.join("PermGrant")).unwrap();
                std::fs::copy(&four_wap, c.join("PermGrant/FOUR.WAP")).unwrap();
                let _ = std::fs::remove_file(c.join("Documents/WapHello/MADE.TXT"));
                let out = run_plain("program");
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && !text.contains("FAIL") && text.contains("wap_hello: program 6/6"),
                        "{compiler}: a program's permissions file:\n{text}{}", String::from_utf8_lossy(&out.stderr));
                assert!(!text.contains("format 4") && !c.join("Documents/WapHello/MADE.TXT").exists()
                        && String::from_utf8_lossy(&out.stderr).contains("a program confined by a permissions file starts no package"),
                        "{compiler}: a program with a permissions file starts no package:\n{text}{}", String::from_utf8_lossy(&out.stderr));
                std::fs::remove_file(c.join("PermGrant/FOUR.WAP")).unwrap();
                assert!(c.join("PermGrant/NEW.TXT").exists() && !c.join("NEWOUT.TXT").exists() && !c.join("OS2/PROGDIR").exists(),
                        "{compiler}: the file's reach on the host");
                // A file that does not parse: the program is not started.
                std::fs::write(&permissions, "[permissions]\nfiles = [\"C:\\\\OS2:rw\"]\n").unwrap();
                let out = run_plain("program");
                assert!(out.status.code() == Some(1) && out.stdout.is_empty()
                        && String::from_utf8_lossy(&out.stderr).contains("the program is not started"),
                        "{compiler}: a bad permissions file: {out:?}");
                // No file: a program as any other, which reaches its drive.
                std::fs::remove_file(&permissions).unwrap();
                let out = run_plain("program");
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(text.contains("a file outside the grants is not readable: FAIL") && text.contains("nor is one made there: FAIL"),
                        "{compiler}: without the file the drive is reached:\n{text}");
                let _ = std::fs::remove_file(c.join("NEWOUT.TXT"));
            }
            // Under a debugger its network stays narrowed (ADR-0165
            // addendum): the stub's socket is bound first, and the run
            // passes every check, "has no network" among them.
            {
                use std::io::{Read, Write};
                let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
                let mut child = Command::new("timeout").arg("60").arg(warpine()).env("WARPINE_GDB_TCP", "1").args(["--gdb", &port.to_string()])
                    .arg(&package).args(mode)
                    .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                    .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                    .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
                    .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
                    .spawn().expect("spawn warpine");
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                let mut conn = loop {
                    match std::net::TcpStream::connect(("127.0.0.1", port)) {
                        Ok(c) => break c,
                        Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                        Err(e) => { let _ = child.kill(); panic!("{compiler}: no stub on port {port}: {e}"); }
                    }
                };
                conn.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
                let send = |conn: &mut std::net::TcpStream, body: &str| {
                    let sum = body.bytes().fold(0u8, |a, b| a.wrapping_add(b));
                    conn.write_all(format!("${body}#{sum:02x}").as_bytes()).unwrap();
                };
                send(&mut conn, "?");
                // Acknowledge whatever the stub sends while the program runs.
                send(&mut conn, "c");
                let until = std::time::Instant::now() + Duration::from_secs(45);
                while std::time::Instant::now() < until && child.try_wait().ok().flatten().is_none() {
                    let mut chunk = [0u8; 512];
                    if matches!(conn.read(&mut chunk), Ok(n) if n > 0 && chunk[..n].contains(&b'#')) { let _ = conn.write_all(b"+"); }
                }
                let out = child.wait_with_output().expect("warpine output");
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(!text.contains("FAIL") && text.contains(done), "{compiler}, under --gdb:\n{text}");
            }
            // Step 4: the data folder holds what the program wrote, and is
            // used again at the next start.
            let note = dir.path().join("warpine/drive_c/WARPINE/DATA/org.warpine.samples.hello/NOTE.TXT");
            assert_eq!(std::fs::read(&note).ok().as_deref(), Some(&b"kept"[..]));
            let out = run(&package);
            assert!(String::from_utf8_lossy(&out.stdout).contains(done), "a second start");
            // CMD.EXE starts a package by its bare name, found along PATH
            // after .EXE and .CMD (ADR-0165 addendum): C:\WARPINE\BIN.
            let bin = dir.path().join("warpine/drive_c/WARPINE/BIN");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::copy(&package, bin.join("WAP_HELLO.WAP")).unwrap();
            let line = format!("wap_hello {}", mode.join(" "));
            let out = Command::new("timeout").arg("60").arg(warpine()).args(["CMD.EXE", "/C", &line])
                .env("WARPINE_HEADLESS", "1")
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &runtime)
                .envs(PINNED_ENV.iter().copied())
                .env("RUST_LOG", "error")
                .env_remove("WARPINE_VIO")
                .stdin(Stdio::null())
                .output().expect("run CMD.EXE");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains(done), "CMD.EXE starting the package by name:\n{text}{}",
                    String::from_utf8_lossy(&out.stderr));
            // Not a package: refused before anything runs.
            let junk = dir.path().join("junk.wap");
            std::fs::write(&junk, b"not a zip").unwrap();
            let out = run(&junk);
            assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("not a package"),
                    "{}", String::from_utf8_lossy(&out.stderr));
            // Step 7: a copy signed by `wap sign` verifies with its signer
            // and runs; its ID then keeps that key, so the same package
            // signed by another key, or unsigned, is refused.
            let wap_cmd = |args: &[&std::ffi::OsStr]| Command::new(wap).args(args).output().expect("run wap");
            let (key, other) = (dir.path().join("my.key"), dir.path().join("other.key"));
            let made = wap_cmd(&[ "keygen".as_ref(), key.as_os_str()]);
            assert!(made.status.success() && String::from_utf8_lossy(&made.stdout).contains("fingerprint"), "keygen");
            assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600, "a private key file");
            assert!(!wap_cmd(&["keygen".as_ref(), key.as_os_str()]).status.success(), "never over a key");
            assert!(wap_cmd(&["keygen".as_ref(), other.as_os_str()]).status.success());
            let signed = dir.path().join("signed.wap");
            std::fs::copy(&package, &signed).unwrap();
            assert!(wap_cmd(&["sign".as_ref(), signed.as_os_str(), "--key".as_ref(), key.as_os_str()]).status.success(), "sign");
            let verified = wap_cmd(&["verify".as_ref(), signed.as_os_str()]);
            let verified = String::from_utf8_lossy(&verified.stdout).into_owned();
            assert!(verified.contains("signature:   valid, signed by "), "{verified}");
            let out = run(&signed);
            assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains(done), "a signed package runs");
            let resigned = dir.path().join("resigned.wap");
            std::fs::copy(&package, &resigned).unwrap();
            assert!(wap_cmd(&["sign".as_ref(), resigned.as_os_str(), "--key".as_ref(), other.as_os_str()]).status.success());
            for refused in [&resigned, &package] {
                let out = run(refused);
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(!out.status.success() && err.contains("was signed by"), "{}: {err}", refused.display());
            }
        }
        let listed = Command::new(wap).arg("list").arg(&package).output().expect("wap list");
        let listed = String::from_utf8_lossy(&listed.stdout);
        assert!(["WAP.TOML", "WAP_HELLO.EXE", "LIB/WAPGREET.DLL", "BIN/OTHER.EXE", "4 entries"].iter().all(|w| listed.contains(w)), "{listed}");
        // Reproducible: the same directory gives the same bytes.
        let again = dir.path().join("again.wap");
        assert!(Command::new(wap).arg("build").arg(dir.path().join("pkg")).arg("-o").arg(&again).status().expect("wap build").success());
        assert_eq!(std::fs::read(&package).unwrap(), std::fs::read(&again).unwrap(), "{compiler}: reproducible");
        // The DLL the program imports left out: refused, naming it.
        std::fs::remove_file(dir.path().join("pkg/LIB/WAPGREET.DLL")).unwrap();
        let out = Command::new(wap).arg("build").arg(dir.path().join("pkg")).arg("-o").arg(&again).output().expect("wap build");
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("imports WAPGREET"),
                "{}", String::from_utf8_lossy(&out.stderr));
        // An unknown key in the manifest: refused with its line.
        std::fs::write(dir.path().join("pkg/WAP.TOML"), "[package]\nid = \"a.b\"\nname = \"N\"\nversion = \"1\"\nprogram = \"WAP_HELLO.EXE\"\nsize = \"big\"\n").unwrap();
        let out = Command::new(wap).arg("build").arg(dir.path().join("pkg")).arg("-o").arg(&again).output().expect("wap build");
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("WAP.TOML line 6: unknown key"),
                "{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// SOM in WE programs (ADR-0189): c_som_test and som_idl_test built as
/// x86-64 code, SOM's structures at the pointer's width — the data
/// exports, the initializer protocol, TypeCodes sized as LP64 lays them
/// out, somidl's bindings, apply stubs reading a System V va_list,
/// somDispatch / somApply / somVaBuf, somDispatchD, exceptions. GCC and
/// clang.
#[test]
fn som_in_we_programs_from_gcc_and_clang() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))];
        for (sample, exe, done) in [("c_som_test", "c_som_test_we.exe", "c_som_test: done 66/66"),
                                    ("som_idl_test", "som_idl_test_we.exe", "som_idl_test: done 73/73")] {
            let out = Command::new("make").args(["-s", "-C", &format!("samples/{sample}"), "we"]).args(&vars).output().expect("run make");
            assert!(out.status.success(), "make {sample} ({compiler}):\n{}{}",
                    String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            let (out, code) = run_sample_args(dir.path().join(exe).to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
            assert!(!out.contains("FAIL") && out.contains(done), "{sample} ({compiler}):\n{out}");
            assert_eq!(code, 0, "{sample} ({compiler}):\n{out}");
        }
        // The SDK's class libraries as x86-64 code: the Interface
        // Repository reading SOMIR files, and the Workplace Shell's objects
        // stored by one process and found by the next.
        for sample in ["som_ir_test", "wps_object_test", "bus_test", "wps_dll_test"] {
            let out = Command::new("make").args(["-s", "-C", &format!("samples/{sample}"), "we"]).args(&vars)
                .arg(format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))).output().expect("run make");
            assert!(out.status.success(), "make {sample} we ({compiler}):\n{}{}",
                    String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        let drive_c = dir.path().join("warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        std::fs::copy(dir.path().join("som.ir"), drive_c.join("SOM.IR")).unwrap();
        std::fs::copy(dir.path().join("zoo.ir"), drive_c.join("ZOO.IR")).unwrap();
        // The WE SOMIR.DLL, on the LIBPATH for som_ir_dyn_we alone (round
        // seven W5): som_ir_test_we checks that no class is found without it.
        std::fs::create_dir_all(drive_c.join("WEDLL")).unwrap();
        std::fs::copy(dir.path().join("we/dll/somir.dll"), drive_c.join("WEDLL/SOMIR.DLL")).unwrap();
        std::fs::write(drive_c.join("CONFIG.SYS"), "SET SOMIR=C:\\SOM.IR;C:\\ZOO.IR\r\n").unwrap();
        // And the message bus's any values at the pointer's width: a long, a
        // struct with a string and a sequence, errors, a signal.
        // The checked WE classes too (round four): their invariants hold.
        // WPSCLS.DLL and SOMIR.DLL as WE DLLs (round seven W5): a class
        // registered from a WE DLL's SOMInitModule over the WE WPSCLS.DLL,
        // and the Interface Repository's classes from the WE SOMIR.DLL.
        let runs: [(&str, &[&str], &str); 8] = [("som_ir_test_we.exe", &[], "som_ir_test: done 38/38"),
                                                 ("som_ir_dyn_we.exe", &[], "som_ir_dyn: done 5/5"),
                                                 ("we/wps_dll_test.exe", &[], "wps_dll_test: done 8/8"),
                                                 ("wps_object_test_we.exe", &["save"], "wps_object_test: done 2/2"),
                                                 ("wps_object_test_we.exe", &["load"], "wps_object_test: done 4/4"),
                                                 ("wps_object_test_we_checked.exe", &["save"], "wps_object_test: done 2/2"),
                                                 ("wps_object_test_we_checked.exe", &["load"], "wps_object_test: done 4/4"),
                                                 ("bus_test_we.exe", &[], "bus_test: done 17/17")];
        for (exe, args, done) in runs {
            let libpath = if exe == "som_ir_dyn_we.exe" { "LIBPATH=C:\\WEDLL\r\n" } else { "" };
            std::fs::write(drive_c.join("CONFIG.SYS"), format!("SET SOMIR=C:\\SOM.IR;C:\\ZOO.IR\r\n{libpath}")).unwrap();
            let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join(exe)).args(args)
                .env("WARPINE_HEADLESS", "1")
                .env("XDG_DATA_HOME", dir.path())
                .env("XDG_STATE_HOME", dir.path())
                .env("XDG_RUNTIME_DIR", dir.path())
                .envs(PINNED_ENV.iter().copied())
                .env("RUST_LOG", "error")
                .env("WARPINE_DESKTOP", "local")
                .env("SDL_VIDEODRIVER", "dummy")
                .env("SDL_AUDIODRIVER", "dummy")
                .stdin(Stdio::null())
                .output().expect("run warpine");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.contains("FAIL") && text.contains(done), "{exe} {args:?} ({compiler}):\n{text}\n{}",
                    String::from_utf8_lossy(&out.stderr));
            assert_eq!(out.status.code(), Some(0), "{exe} {args:?} ({compiler}):\n{text}");
        }
    }
}

/// c_som_test (ADR-0122): SOM from GCC and clang with the SDK's som.h —
/// the data exports through WrpSomDataExport, and Warpine's initializer
/// protocol over a diamond, a class that inherits its initializer and a
/// multiple-inheritance merge; then TypeCodes (ADR-0128), sized against
/// each compiler's own `sizeof` and `__alignof__`.
#[test]
fn som_from_gcc_and_clang_runs_the_initializer_protocol() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping c_som_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/c_som_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("c_som_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
        assert!(text.contains("c_som_test: done 66/66"), "{compiler}:\n{text}");
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    }
}

/// A notification `Notify` carried: its application name, summary and
/// body, and its `image-data` hint's width, height and byte count when it
/// had one (ADR-0171 addendum).
type HostNotification = (String, String, String, Option<(i32, i32, usize)>);

/// A fake host session bus at `socket` (ADR-0171): every connection logs
/// in with `EXTERNAL`, says `Hello`, asks `GetCapabilities` (answered with
/// `caps`) and sends `Notify` calls, which are kept. A notification with
/// actions gets its first action chosen and then is dismissed: the
/// signals `ActionInvoked` and `NotificationClosed` (reason 2) go to the
/// connections that asked `GetNameOwner` after their `AddMatch` (ADR-0171
/// addendum), from `:1.9`, the name given them. The D-Bus wire format
/// written and read by hand, little-endian, as Warpine writes it.
fn fake_host_bus(socket: &Path, caps: &'static [&'static str]) -> std::sync::Arc<std::sync::Mutex<Vec<HostNotification>>> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};
    fn pad(b: &mut Vec<u8>, n: usize) { while !b.len().is_multiple_of(n) { b.push(0); } }
    fn put_str(b: &mut Vec<u8>, s: &str) {
        pad(b, 4);
        b.extend_from_slice(&(s.len() as u32).to_le_bytes());
        b.extend_from_slice(s.as_bytes());
        b.push(0);
    }
    fn get_str(m: &[u8], at: &mut usize) -> String {
        *at = at.next_multiple_of(4);
        let n = u32::from_le_bytes(m[*at..*at + 4].try_into().unwrap()) as usize;
        let s = String::from_utf8(m[*at + 4..*at + 4 + n].to_vec()).unwrap();
        *at += 4 + n + 1;
        s
    }
    // A method return to `reply_to` with body `body` of signature `sig`.
    fn reply(serial: u32, reply_to: u32, sig: &str, body: &[u8]) -> Vec<u8> {
        let mut m = vec![b'l', 2, 0, 1];
        m.extend_from_slice(&(body.len() as u32).to_le_bytes());
        m.extend_from_slice(&serial.to_le_bytes());
        m.extend_from_slice(&[0; 4]); // the fields' length, below
        m.extend_from_slice(&[5, 1, b'u', 0]); // REPLY_SERIAL, a "u"
        m.extend_from_slice(&reply_to.to_le_bytes());
        pad(&mut m, 8);
        m.extend_from_slice(&[8, 1, b'g', 0, sig.len() as u8]); // SIGNATURE, a "g"
        m.extend_from_slice(sig.as_bytes());
        m.push(0);
        let fields = (m.len() - 16) as u32;
        m[12..16].copy_from_slice(&fields.to_le_bytes());
        pad(&mut m, 8);
        m.extend_from_slice(body);
        m
    }
    // A signal of the notification server's, from `:1.9`.
    fn signal(serial: u32, member: &str, sig: &str, body: &[u8]) -> Vec<u8> {
        let mut m = vec![b'l', 4, 0, 1];
        m.extend_from_slice(&(body.len() as u32).to_le_bytes());
        m.extend_from_slice(&serial.to_le_bytes());
        m.extend_from_slice(&[0; 4]); // the fields' length, below
        let field = |m: &mut Vec<u8>, code: u8, t: u8, v: &str| {
            pad(m, 8);
            m.extend_from_slice(&[code, 1, t, 0]);
            if t == b'g' { m.push(v.len() as u8); m.extend_from_slice(v.as_bytes()); m.push(0); } else { put_str(m, v); }
        };
        field(&mut m, 1, b'o', "/org/freedesktop/Notifications");
        field(&mut m, 2, b's', "org.freedesktop.Notifications");
        field(&mut m, 3, b's', member);
        field(&mut m, 7, b's', ":1.9");
        field(&mut m, 8, b'g', sig);
        let fields = (m.len() - 16) as u32;
        m[12..16].copy_from_slice(&fields.to_le_bytes());
        pad(&mut m, 8);
        m.extend_from_slice(body);
        m
    }
    // The two events of notification `id` whose first action is `key`.
    fn events(id: u32, key: &str) -> Vec<u8> {
        let mut chosen = id.to_le_bytes().to_vec();
        put_str(&mut chosen, key);
        let mut closed = id.to_le_bytes().to_vec();
        closed.extend_from_slice(&2u32.to_le_bytes());
        let mut out = signal(9000 + id * 2, "ActionInvoked", "us", &chosen);
        out.extend(signal(9001 + id * 2, "NotificationClosed", "uu", &closed));
        out
    }
    // Who hears the signals, and the events waiting for a first listener.
    type Listeners = Mutex<(Vec<std::os::unix::net::UnixStream>, Vec<u8>)>;
    fn serve(mut s: std::os::unix::net::UnixStream, caps: &[&str], kept: &Mutex<Vec<HostNotification>>, heard: &Listeners)
             -> Option<()> {
        // The login: SDL, which talks to the session bus too, may ask for
        // descriptor passing, which is refused.
        let mut b = [0u8];
        s.read_exact(&mut b).ok()?;
        assert_eq!(b[0], 0, "the login starts with a NUL");
        loop {
            let mut line = Vec::new();
            while !line.ends_with(b"\r\n") { s.read_exact(&mut b).ok()?; line.push(b[0]); }
            if line.starts_with(b"AUTH EXTERNAL ") {
                s.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n").ok()?;
            } else if line == b"BEGIN\r\n" {
                break;
            } else {
                s.write_all(b"ERROR\r\n").ok()?;
            }
        }
        for serial in 1.. {
            let mut head = [0u8; 16];
            s.read_exact(&mut head).ok()?;
            assert_eq!(head[0], b'l', "Warpine writes little-endian");
            let body_len = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
            let call = u32::from_le_bytes(head[8..12].try_into().unwrap());
            let fields = u32::from_le_bytes(head[12..16].try_into().unwrap()) as usize;
            let body_at = (16 + fields).next_multiple_of(8);
            let mut m = head.to_vec();
            m.resize(body_at + body_len, 0);
            s.read_exact(&mut m[16..]).ok()?;
            let has = |name: &str| m[16..16 + fields].windows(name.len()).any(|w| w == name.as_bytes());
            let answer = if has("Hello") {
                let mut body = Vec::new();
                put_str(&mut body, ":1.9");
                reply(serial, call, "s", &body)
            } else if has("GetNameOwner") {
                // The listener: answered, then told what happened so far.
                let mut body = Vec::new();
                put_str(&mut body, ":1.9");
                s.write_all(&reply(serial, call, "s", &body)).ok()?;
                let mut heard = heard.lock().unwrap();
                let waiting = std::mem::take(&mut heard.1);
                s.write_all(&waiting).ok()?;
                heard.0.push(s.try_clone().ok()?);
                continue;
            } else if has("GetCapabilities") {
                let mut items = Vec::new();
                for c in caps { put_str(&mut items, c); }
                let mut body = (items.len() as u32).to_le_bytes().to_vec();
                body.extend(items);
                reply(serial, call, "as", &body)
            } else if has("Notify") && has("org.freedesktop.Notifications") {
                let mut at = body_at;
                let app = get_str(&m, &mut at);
                at = at.next_multiple_of(4) + 4; // replaces_id
                let _icon = get_str(&m, &mut at);
                let summary = get_str(&m, &mut at);
                let text = get_str(&m, &mut at);
                // The image-data hint: its key, its variant's signature
                // (length, `(iiibiiay)`, NUL), then the struct, 8-aligned.
                let image = m[at..].windows(10).position(|w| w == b"image-data").map(|p| {
                    let i = (at + p + 10 + 1 + 1 + 10 + 1).next_multiple_of(8);
                    let int = |i: usize| i32::from_le_bytes(m[i..i + 4].try_into().unwrap());
                    assert_eq!((int(i + 8), int(i + 12), int(i + 16), int(i + 20)), (int(i) * 4, 1, 8, 4),
                               "rowstride, alpha, bits, channels");
                    (int(i), int(i + 4), int(i + 24) as usize)
                });
                // Its actions (`as`, key then label): the first key chosen.
                at = at.next_multiple_of(4) + 4;
                let first = (m[at - 4..at] != [0; 4]).then(|| get_str(&m, &mut at));
                let mut kept = kept.lock().unwrap();
                kept.push((app, summary, text, image));
                let id = kept.len() as u32;
                let answer = reply(serial, call, "u", &id.to_le_bytes());
                if let Some(key) = first {
                    // Answered first, then the events.
                    s.write_all(&answer).ok()?;
                    let mut heard = heard.lock().unwrap();
                    let ev = events(id, &key);
                    if heard.0.is_empty() { heard.1.extend(ev); } else {
                        for l in &mut heard.0 { let _ = l.write_all(&ev); }
                    }
                    continue;
                }
                answer
            } else {
                // Another client's call (SDL's): an empty return.
                reply(serial, call, "", &[])
            };
            s.write_all(&answer).ok()?;
        }
        Some(())
    }
    let kept = Arc::new(Mutex::new(Vec::new()));
    let heard: Arc<Listeners> = Arc::new(Mutex::new((Vec::new(), Vec::new())));
    let listener = UnixListener::bind(socket).expect("bind the fake bus");
    let k = kept.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let (k, h) = (k.clone(), heard.clone());
            std::thread::spawn(move || serve(s, caps, &k, &h));
        }
    });
    kept
}

/// host_notify_test (ADR-0171 step 2): `WrpShowHostNotification` from a
/// PM program, through the desktop server and with `WARPINE_DESKTOP=local`
/// from the program itself, to a fake host notification service: the
/// texts arrive as UTF-8 from "Warpine", the body escaped for a server
/// reading markup, and past 20 in 10 s the session refuses; without a
/// session bus nothing is shown. Step 3: `WARPINE_NOTIFICATIONS=desktop`
/// never asks the host, and `host` answers a failure there with
/// `ERROR_GEN_FAILURE`.
#[test]
fn notifications_reach_the_hosts_desktop() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    let compiler = ["gcc", "clang"].into_iter().find(|c| compiler_available(c));
    let Some(compiler) = compiler else { eprintln!("skipping host_notify_test: no compiler"); return };
    let build = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", build.path().join("sdk").display()),
                format!("BUILD={}", build.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/host_notify_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = build.path().join("host_notify_test.exe");
    // Each run in a session of its own, so each has a desktop server of its
    // own with the bus address it was started with.
    let run = |desktop: Option<&str>, address: &str, mode: Option<&str>, target: &str| {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cmd = Command::new("timeout");
        cmd.arg("90").arg(warpine()).arg(&exe).args(mode)
            .env_remove("WARPINE_HEADLESS").env_remove("WARPINE_DESKTOP")
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
            .env("DBUS_SESSION_BUS_ADDRESS", address)
            .envs(PINNED_ENV.iter().copied())
            .env("WARPINE_NOTIFICATIONS", target)
            .env("RUST_LOG", "error")
            .stdin(Stdio::null());
        if let Some(d) = desktop { cmd.env("WARPINE_DESKTOP", d); }
        let out = cmd.output().expect("run warpine");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for desktop in [None, Some("local")] {
        let socket = build.path().join(format!("bus-{}", desktop.unwrap_or("server")));
        let kept = fake_host_bus(&socket, &["body", "body-markup"]);
        let text = run(desktop, &format!("unix:path={}", socket.display()), None, "auto");
        assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 15/15"), "{desktop:?}:\n{text}");
        let kept = kept.lock().unwrap();
        assert_eq!(kept.len(), 20, "{desktop:?}: the session's limit");
        assert_eq!(kept[0], ("Warpine".into(), "Warpine test".into(), "Größe &lt;b&gt;&amp;&lt;/b&gt;".into(), None), "{desktop:?}");
        assert_eq!(kept[1], ("Warpine".into(), "No body".into(), String::new(), None), "{desktop:?}");
        // With its icon, 32 pels a side, as the image-data hint.
        assert_eq!(kept[2], ("Warpine".into(), "With icon".into(), String::new(), Some((32, 32, 32 * 32 * 4))), "{desktop:?}");
        assert_eq!(kept[3], ("Warpine".into(), "Act".into(), "choose".into(), None), "{desktop:?}");
    }
    let nobody = format!("unix:path={}", build.path().join("nobody").display());
    let text = run(None, &nobody, Some("none"), "auto");
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 4/4"), "no bus:\n{text}");
    // ADR-0171 step 3: WARPINE_NOTIFICATIONS=desktop never asks the host;
    // `host` shows a notification nowhere when the host fails.
    let socket = build.path().join("bus-desktop");
    let kept = fake_host_bus(&socket, &["body"]);
    let text = run(None, &format!("unix:path={}", socket.display()), Some("none"), "desktop");
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 4/4"), "desktop:\n{text}");
    assert!(kept.lock().unwrap().is_empty(), "the host was asked");
    let text = run(None, &nobody, Some("nowhere"), "host");
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 4/4"), "host:\n{text}");
    // ci/check_desktop.sh's mode: a plain one, one with an icon, one with
    // actions, and what came back (the fake host chooses the first, then
    // closes it, dismissed).
    let socket = build.path().join("bus-one");
    let kept = fake_host_bus(&socket, &["body"]);
    let text = run(None, &format!("unix:path={}", socket.display()), Some("one"), "host");
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 6/6"), "one:\n{text}");
    assert!(text.contains("event: action 1 chosen (Open)") && text.contains("event: closed, reason 2 (dismissed)"), "one:\n{text}");
    let kept = kept.lock().unwrap();
    assert_eq!(kept.len(), 3, "one:\n{text}");
    assert_eq!(kept[1].3, Some((32, 32, 32 * 32 * 4)), "the icon");
}

/// bus_test (ADR-0166, step 1): the system message bus from GCC and
/// clang. The program starts a copy of itself as a service owning
/// org.example.calc, then calls it (a long, a struct with a string and a
/// sequence), gets its error by name, times out on a call it does not
/// answer, hears its signal and sees it end; the broker the first call
/// started stops by itself once both have left.
#[test]
fn programs_talk_over_the_session_bus() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping bus_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/bus_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let out = Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join("bus_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            // bus_test imports PMWIN (its `settings` mode), so it is a PM
            // program with a desktop server: never the user's display.
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
        assert!(text.contains("bus_test: done 17/17"), "{compiler}:\n{text}");
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
        // The broker ends on its own within its idle grace; its address
        // file is in the session's services directory
        // (ADR-0167 amendment), `warpine-pipes-<uid>-services`, and goes
        // when the broker stops.
        let uid = { use std::os::unix::fs::MetadataExt; std::fs::metadata(dir.path()).unwrap().uid() };
        let services = dir.path().join(format!("warpine-pipes-{uid}-services"));
        let gone = (0..150).any(|_| {
            if !services.join("bus.address").exists() { return true; }
            std::thread::sleep(std::time::Duration::from_millis(100));
            false
        });
        assert!(gone, "the broker did not stop ({compiler})");

        // Step 2: the program in a package whose [bus] (format 2) talks to
        // org.example.calc only, against the service run outside it.
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(dir.path().join("bus_test.exe"), pkg.join("BUS_TEST.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), "[package]\nformat = \"2\"\nid = \"org.example.client\"\nname = \"Bus client\"\n\
            version = \"1\"\nprogram = \"BUS_TEST.EXE\"\n[permissions]\nread = [\"C:\\\\TOOLS\"]\n[bus]\ntalk = [\"org.example.calc\"]\n").unwrap();
        let client = dir.path().join("client.wap");
        let built = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&client).output().expect("wap build");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        // The probe the package starts, outside it.
        let tools = dir.path().join("warpine/drive_c/TOOLS");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::copy(dir.path().join("bus_test.exe"), tools.join("BUS_TEST.EXE")).unwrap();
        let run_env = |what: &std::path::Path, arg: &str, (var, value): (&str, &str)| Command::new("timeout").arg("60").arg(warpine()).arg(what).arg(arg)
            .env(var, value)
            .env("WARPINE_HEADLESS", "1")
            // bus_test imports PMWIN (its `settings` mode), so it is a PM
            // program with a desktop server: never the user's display.
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn().expect("run warpine");
        let run = |what: &std::path::Path, arg: &str| run_env(what, arg, ("WARPINE_BUS_LAUNCHER", "on"));
        // Wait until the session's broker stopped (its address file gone),
        // so the next client starts a new one.
        let wait_for_broker_to_stop = |services: &std::path::Path| {
            let gone = (0..150).any(|_| {
                if !services.join("bus.address").exists() { return true; }
                std::thread::sleep(std::time::Duration::from_millis(100));
                false
            });
            assert!(gone, "the broker did not stop");
        };
        let mut service = run(&dir.path().join("bus_test.exe"), "serve");
        let out = run(&client, "package").wait_with_output().expect("the package");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
        assert!(text.contains("bus_test: done 8/8"), "{compiler}:\n{text}");
        assert!(service.wait().expect("the service").success(), "the service ended badly ({compiler})");
        let gone = (0..150).any(|_| {
            if !services.join("bus.address").exists() { return true; }
            std::thread::sleep(std::time::Duration::from_millis(100));
            false
        });
        assert!(gone, "the second broker did not stop ({compiler})");

        // Step 4: the desktop server's org.warpine.Settings, for a PM
        // program on SDL's dummy driver.
        let out = Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join("bus_test.exe")).arg("settings")
            .env_remove("WARPINE_HEADLESS")
            .env_remove("WARPINE_DESKTOP")
            .env("SDL_VIDEODRIVER", "dummy")
            .env("SDL_AUDIODRIVER", "dummy")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("bus_test: done 4/4"), "settings ({compiler}):\n{text}");

        // Step 5: a package installed in C:\WARPINE\APPS that provides
        // org.example.calc, started by a call to it.
        let svc = dir.path().join("svc");
        std::fs::create_dir_all(&svc).unwrap();
        std::fs::copy(dir.path().join("bus_test.exe"), svc.join("CALCSVC.EXE")).unwrap();
        std::fs::write(svc.join("WAP.TOML"), "[package]\nformat = \"2\"\nid = \"org.example.calc\"\nname = \"Calculator service\"\n\
            version = \"1\"\nprogram = \"CALCSVC.EXE\"\n[bus]\nprovides = [\"org.example.calc\"]\n\
            allow = [\"org.example.client\"]\n").unwrap();
        let apps = dir.path().join("warpine/drive_c/WARPINE/APPS");
        std::fs::create_dir_all(&apps).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&svc).arg("-o").arg(apps.join("CALC.WAP")).output().expect("wap build");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let out = run(&dir.path().join("bus_test.exe"), "activate").wait_with_output().expect("activate");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("bus_test: done 4/4"), "activate ({compiler}):\n{text}");
        // The fallback, without a launcher (the next broker started so): the
        // caller starts it.
        wait_for_broker_to_stop(&services);
        let out = run_env(&dir.path().join("bus_test.exe"), "activate", ("WARPINE_BUS_LAUNCHER", "off")).wait_with_output().expect("activate");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("bus_test: done 4/4"), "activate without a launcher ({compiler}):\n{text}");
        // ADR-0167 step 2: a package's call starts the provider through the
        // broker's launcher (the package may start none itself).
        wait_for_broker_to_stop(&services);
        let out = run(&client, "pkgcall").wait_with_output().expect("pkgcall");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("bus_test: done 4/4"), "a package's call ({compiler}):\n{text}");
        // ADR-0169 step 2: a process in a mount namespace nobody
        // registered (made by unshare(1), user and mount namespaces) is
        // refused by the broker the service outside keeps running.
        let unshare_works = Command::new("unshare").args(["--user", "--map-current-user", "--mount", "true"])
            .status().is_ok_and(|s| s.success());
        if unshare_works {
            wait_for_broker_to_stop(&services);
            let mut service = run(&dir.path().join("bus_test.exe"), "serve");
            let up = (0..150).any(|_| {
                if services.join("bus.address").exists() { return true; }
                std::thread::sleep(std::time::Duration::from_millis(100));
                false
            });
            assert!(up, "the service's broker did not start ({compiler})");
            let out = Command::new("unshare").args(["--user", "--map-current-user", "--mount", "--"])
                .arg("timeout").arg("60").arg(warpine()).arg(dir.path().join("bus_test.exe")).arg("nsprobe")
                .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
                .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null())
                .output().expect("unshare");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.contains("FAIL") && text.contains("bus_test: done 1/1"), "nsprobe ({compiler}):\n{text}{}",
                    String::from_utf8_lossy(&out.stderr));
            // The service still serves: a call from outside ends it.
            let out = run(&dir.path().join("bus_test.exe"), "activate").wait_with_output().expect("activate");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.contains("FAIL") && text.contains("bus_test: done 4/4"), "after nsprobe ({compiler}):\n{text}");
            assert!(service.wait().expect("the service").success());
        } else {
            assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "unshare(1) cannot make namespaces here");
            eprintln!("skipping the namespace probe: unshare(1) cannot make namespaces here");
        }
        // A provider that ends at its first start while the call waits
        // (LAUNCH_ENDED): the broker has its launcher start it again.
        let late = dir.path().join("late");
        std::fs::create_dir_all(&late).unwrap();
        std::fs::copy(dir.path().join("bus_test.exe"), late.join("LATESVC.EXE")).unwrap();
        std::fs::write(late.join("WAP.TOML"), "[package]\nformat = \"2\"\nid = \"org.example.late\"\nname = \"Late service\"\n\
            version = \"1\"\nprogram = \"LATESVC.EXE\"\n[bus]\nprovides = [\"org.example.late\"]\n").unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&late).arg("-o").arg(apps.join("LATE.WAP")).output().expect("wap build");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        wait_for_broker_to_stop(&services);
        let out = run(&dir.path().join("bus_test.exe"), "relaunch").wait_with_output().expect("relaunch");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("bus_test: done 3/3"), "a provider started again ({compiler}):\n{text}");
        assert!(dir.path().join("warpine/drive_c/WARPINE/DATA/org.example.late/STARTED").exists(), "its first start ran ({compiler})");
    }
}

/// bus_test with its session directory outside the runtime directory
/// (`WARPINE_PIPE_DIR`): Landlock grants the session and services
/// directories by name to a confined program and to the broker and the
/// desktop server it starts, so the bus works there as under
/// `$XDG_RUNTIME_DIR` (before, 1 check of 17 passed confined).
#[test]
fn the_bus_works_with_a_session_directory_elsewhere() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/bus_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let run = dir.path().join("run");
    let elsewhere = dir.path().join("elsewhere");
    for d in [&run, &elsewhere] { std::fs::create_dir(d).unwrap(); }
    let session = elsewhere.join("session");
    let out = Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join("bus_test.exe"))
        .env("WARPINE_HEADLESS", "1")
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", &run)
        .env("WARPINE_PIPE_DIR", &session)
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("bus_test: done 17/17"), "{compiler}:\n{text}");
    assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    // The broker's address was in the services directory beside the
    // session's, and goes when the broker stops.
    let services = elsewhere.join("session-services");
    assert!(services.is_dir(), "no services directory beside the session's");
    let gone = (0..150).any(|_| {
        if !services.join("bus.address").exists() { return true; }
        std::thread::sleep(std::time::Duration::from_millis(100));
        false
    });
    assert!(gone, "the broker did not stop ({compiler})");
}

/// Text Editor (apps/textedit, ADR-0148), built by GCC and clang: opened
/// on C:\NOTE.TXT, Ctrl+End and typing append a line, Ctrl+S saves it,
/// Ctrl+F finds a word ignoring case, and Alt+F4 closes the unchanged text
/// at once; a second run types at the start, and Alt+F4's "save the
/// changes?" box saves on Enter (Yes). Then `make install` puts it on
/// drive C with its help library, and F1 shows a help panel (golden
/// picture `textedit_help`).
#[test]
fn text_editor_built_by_gcc_and_clang_edits_and_saves() {
    text_editor_session(false);
}

/// The Text Editor built as a WE program (`make we`, ADR-0148 addendum),
/// by GCC and clang: the same sessions as the 32-bit build's, the same
/// files saved and the same golden pictures (the help panel through the
/// 64-bit HELPINIT, the owner-drawn Edit menu); installed by
/// `make install-we`. The package step stays 32-bit's.
#[test]
fn text_editor_built_as_we_by_gcc_and_clang_edits_and_saves() {
    text_editor_session(true);
}

/// System Setup (`apps/config`, ADR-0204), built by GCC and clang at both
/// widths, against host settings mapping a read-only drive D: and an
/// 800 x 600 desktop:
/// - `CONFIG /LIST` shows drive D: with its label and the desktop size;
/// - on the Country page, keys type a country and a code page and Enter
///   saves them in CONFIG.SYS, which the next program's
///   `DosQueryCtryInfo` reports;
/// - on the Colours page, a desktop colour typed and saved reaches the
///   next process with `/APPLY` (as the Workplace Shell's desktop applies
///   it at a session's start), and a desktop server the next program
///   starts draws the desktop in it without either;
/// - the installed Text Editor package's permissions are listed.
#[test]
fn system_setup_built_by_gcc_and_clang_shows_and_saves_settings() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for (compiler, we) in [("gcc", false), ("clang", false), ("gcc", true), ("clang", true)] {
        if !compiler_available(compiler) { eprintln!("skipping config with {compiler}: not installed"); continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        let (target, program) = if we { ("we", "config_we.exe") } else { ("all", "config.exe") };
        let out = Command::new("make").args(["-s", "-C", "apps/config", target]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}, we {we}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let home = dir.path().join("home");
        let drive_d = dir.path().join("drive_d");
        let apps = home.join("warpine/drive_c/WARPINE/APPS");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&drive_d).unwrap();
        let package = std::path::Path::new("apps/textedit/textedit.wap");
        if package.exists() { std::fs::copy(package, apps.join("TEXTEDIT.WAP")).unwrap(); }
        // A package with a dangerous grant (ADR-0211 decision 5), marked on
        // the Packages page: this program itself, packed.
        let risky = dir.path().join("risky");
        std::fs::create_dir_all(&risky).unwrap();
        std::fs::copy(dir.path().join(program), risky.join("RISKY.EXE")).unwrap();
        std::fs::write(risky.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.risky\"\nname = \"Risky\"\nversion = \"1\"\n\
                                                program = \"RISKY.EXE\"\n[permissions]\nwrite = [\"D:\"]\nnetwork = \"server\"\n").unwrap();
        let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&risky).arg("-o").arg(apps.join("RISKY.WAP")).output().expect("wap build");
        assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
        let settings = dir.path().join("settings.toml");
        std::fs::write(&settings, format!("[drive-D]\npath = \"{}\"\nlabel = \"DATA\"\nread-only = true\n\
                                           [desktop]\nsize = \"800x600\"\n", drive_d.display())).unwrap();
        let run = |args: &[&str], steps: Option<&str>| {
            let mut cmd = Command::new("timeout");
            cmd.arg("30").arg(warpine()).arg(dir.path().join(program)).args(args)
                .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
                // The country and code page come from CONFIG.SYS here.
                .envs(PINNED_ENV.iter().copied().filter(|(k, _)| !matches!(*k, "WARPINE_COUNTRY" | "WARPINE_CODEPAGE")))
                .env_remove("WARPINE_COUNTRY").env_remove("WARPINE_CODEPAGE")
                .env("WARPINE_SETTINGS_FILE", &settings)
                .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
                .env("WARPINE_DESKTOP", "local").env("RUST_LOG", "error")
                .env_remove("WARPINE_HEADLESS").stdin(Stdio::null()).stderr(Stdio::null());
            if let Some(steps) = steps {
                let script = dir.path().join("session.script");
                std::fs::write(&script, steps).unwrap();
                cmd.env("WARPINE_GUI_SCRIPT", &script);
            }
            let out = cmd.output().expect("run warpine");
            assert_eq!(out.status.code(), Some(0), "{compiler} (we {we}): CONFIG {args:?} ended by itself");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let what = format!("{compiler} (we {we})");
        // The user's overrides of a package's grants (ADR-0211 decision
        // 4), written by the host's command alone and shown on the
        // Packages page.
        for (change, said) in [(["deny-grant", "org.warpine.textedit", "sound"], "sound is denied"),
                               (["allow-grant", "org.warpine.textedit", "pictures:rw"], "pictures:rw is allowed"),
                               (["deny-grant", "org.warpine.textedit", "D:"], "D: is denied"),
                               (["forget-grant", "org.warpine.textedit", "D:"], "the override D: is forgotten")] {
            let out = Command::new(warpine()).arg("--settings").args(change)
                .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("WARPINE_SETTINGS_FILE", &settings)
                .output().expect("warpine --settings");
            assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains(said),
                    "{what}: {change:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        let refused = Command::new(warpine()).args(["--settings", "allow-grant", "org.warpine.textedit", "C:\\WARPINE"])
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("WARPINE_SETTINGS_FILE", &settings).output().expect("warpine --settings");
        assert_eq!(refused.status.code(), Some(2), "{what}: Warpine's own folder is never allowed");
        let list = run(&["/LIST"], None);
        // Each drive's file system, from DosQueryFSAttach's FSQBUFFER2.
        assert!(list.contains("config: drive C: OS2 (HPFS)") && list.contains("config: drive D: DATA (HPFS)"), "{what}:\n{list}");
        assert!(list.contains("config: package org.warpine.tests.risky") && list.contains("config:   ! Dangerous: write D:")
                && list.contains("config:   ! Dangerous: network server"), "{what}: its dangerous grants marked:\n{list}");
        if package.exists() {
            assert!(list.contains("config:   Changed by the user:") && list.contains("config:     deny sound")
                    && list.contains("config:     allow pictures:rw") && !list.contains("deny D:"), "{what}:\n{list}");
        }
        assert!(list.contains("config: desktop 800x600") && list.contains("config: colours not saved"), "{what}:\n{list}");
        if package.exists() {
            assert!(list.contains("config: package org.warpine.textedit") && list.contains("network = \"none\""), "{what}:\n{list}");
        }
        let out = run(&["/PAGE", "COUNTRY"], Some("1500 text 49\n1700 key tab\n1800 text 850\n1900 key enter\n2600 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: saved country 49 codepage 850"), "{what}:\n{out}");
        let config_sys = std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap();
        assert!(config_sys.contains("COUNTRY=049,C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\nCODEPAGE=850\r\n"), "{what}:\n{config_sys}");
        let list = run(&["/LIST"], None);
        assert!(list.contains("config: country 49 codepage 850"), "{what}: CONFIG.SYS's country for the next program:\n{list}");
        // A CONFIG.SYS past what it reads whole (256 KB) is left as it is,
        // not written back as the two lines alone (code review 2026-12-16).
        let big = format!("REM {}\r\n", "x".repeat(300 * 1024));
        std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), &big).unwrap();
        let out = run(&["/PAGE", "COUNTRY"], Some("1500 text 33\n1700 key tab\n1800 text 437\n1900 key enter\n2600 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: country not saved"), "{what}:\n{out}");
        assert_eq!(std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap(), big, "{what}: CONFIG.SYS kept");
        // A second code page is kept behind the new first one (round nine
        // S1: CODEPAGE=ppp,sss lost its sss).
        std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), "REM kept\r\nCODEPAGE=437,850\r\n").unwrap();
        let out = run(&["/PAGE", "COUNTRY"], Some("1500 text 49\n1700 key tab\n1800 text 850\n1900 key enter\n2600 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: saved country 49 codepage 850"), "{what}:\n{out}");
        let two = std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap();
        assert!(two.starts_with("REM kept\r\n") && two.contains("\r\nCODEPAGE=850,437\r\n"), "{what}:\n{two}");
        // The Keyboard page: a layout typed and saved replaces CONFIG.SYS's
        // keyboard DEVINFO statement, another device's kept; a code alone
        // is taken, one Warpine has no table for is not.
        std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"),
                       format!("{config_sys}DEVINFO=SCR,VGA,C:\\OS2\\VIOTBL.DCP\r\ndevinfo = kbd, us, C:\\OS2\\KEYBOARD.DCP\r\n")).unwrap();
        assert!(run(&["/LIST"], None).contains("config: keyboard US"), "{what}");
        let out = run(&["/PAGE", "KEYBOARD"], Some("1500 text fr189\n1700 key enter\n2600 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: saved keyboard FR189"), "{what}:\n{out}");
        let kbd = std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap();
        assert!(kbd.contains("DEVINFO=SCR,VGA,C:\\OS2\\VIOTBL.DCP\r\n") && kbd.ends_with("DEVINFO=KBD,FR189,C:\\OS2\\KEYBOARD.DCP\r\n")
                && !kbd.to_ascii_lowercase().contains("kbd, us") && kbd.contains("COUNTRY=049"), "{what}:\n{kbd}");
        assert!(run(&["/LIST"], None).contains("config: keyboard FR189"), "{what}");
        let out = run(&["/PAGE", "KEYBOARD"], Some("1500 text gr\n1700 key enter\n2400 text zz\n2600 key enter\n3300 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: saved keyboard GR") && out.contains("config: keyboard not saved (no such layout)"), "{what}:\n{out}");
        assert!(run(&["/LIST"], None).contains("config: keyboard GR"), "{what}");
        // The list of layouts (a container, the name and the country in
        // columns): a row chosen with the keys, Enter on it saves it.
        let out = run(&["/PAGE", "KEYBOARD"], Some("1500 key tab\n1700 key tab\n1900 key down\n2100 key down\n2500 key enter\n3300 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: saved keyboard UK166"), "{what}:\n{out}");
        // The Pointer page: a double-click time typed, the buttons swapped
        // (Tab to the check box, Space) and saved in the user profile; the
        // next program has them as its system values. A time out of range
        // is not saved.
        assert!(run(&["/LIST"], None).contains("config: pointer swap 0 double-click 500"), "{what}");
        let out = run(&["/PAGE", "POINTER"], Some("1500 text 750\n1700 key tab\n1900 key space\n2100 key enter\n2800 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: saved pointer swap 1 double-click 750"), "{what}:\n{out}");
        assert!(run(&["/LIST"], None).contains("config: pointer swap 1 double-click 750"), "{what}: the next program's system values");
        let out = run(&["/PAGE", "POINTER"], Some("1500 text 50\n1700 key enter\n2400 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: pointer not saved (the double-click time)"), "{what}:\n{out}");
        assert!(run(&["/LIST"], None).contains("config: pointer swap 1 double-click 750"), "{what}: kept");
        std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), &config_sys).unwrap();
        let out = run(&["/PAGE", "COLORS"], Some("1500 text 102030\n1700 key enter\n2400 key alt+f4\n20000 quit\n"));
        assert!(out.contains("config: colours saved"), "{what}:\n{out}");
        let list = run(&["/APPLY", "/LIST"], None);
        assert!(list.contains("config: colours saved") && list.contains("config: colour -24 102030"), "{what}:\n{list}");
        // Without the Workplace Shell's desktop: a desktop server the next
        // program starts takes the saved colours, and draws its desktop in
        // the saved SYSCLR_BACKGROUND (round nine follow-ups).
        if !we {
            let shot = dir.path().join("desktop.ppm");
            let script = dir.path().join("server.script");
            std::fs::write(&script, format!("2500 dump {}\n2700 key alt+f4\n20000 quit\n", shot.display())).unwrap();
            let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join(program)).args(["/PAGE", "DRIVES"])
                .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
                .envs(PINNED_ENV.iter().copied()).env("WARPINE_SETTINGS_FILE", &settings)
                .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
                .env_remove("WARPINE_DESKTOP").env_remove("WARPINE_HEADLESS").env("RUST_LOG", "error")
                .env("WARPINE_GUI_SCRIPT", &script)
                .stdin(Stdio::null()).stderr(Stdio::null()).output().expect("run warpine");
            assert_eq!(out.status.code(), Some(0), "{what}: CONFIG on the desktop server");
            let (w, _h, rgb) = parse_ppm(&std::fs::read(&shot).expect("the desktop dump"));
            let i = (5 * w + (w - 5)) * 3;
            assert_eq!((rgb[i], rgb[i + 1], rgb[i + 2]), (0x10, 0x20, 0x30), "{what}: the saved desktop colour");
        }
        assert!(!drive_d.read_dir().unwrap().any(|_| true), "{what}: nothing written to the read-only drive");
    }
}

/// The Text Editor's sessions, for its 32-bit build or (`we`) its WE one.
fn text_editor_session(we: bool) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    let (target, program, install) = if we { ("we", "textedit_we.exe", "install-we") }
                                     else { ("all", "textedit.exe", "install") };
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping textedit with {compiler}: not installed");
            continue;
        }
        let compiler_name = compiler;
        let compiler = &*if we { format!("{compiler_name} (WE)") } else { compiler_name.to_owned() };
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler_name}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        let out = Command::new("make").args(["-s", "-C", "apps/textedit", target]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let home = dir.path().join("home");
        let drive_c = home.join("warpine").join("drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        std::fs::write(drive_c.join("NOTE.TXT"), b"First line\r\nSecond line\r\n").unwrap();
        let run_with = |args: &[&str], steps: &str| {
            let script = dir.path().join("session.script");
            std::fs::write(&script, steps).unwrap();
            let status = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join(program))
                .args(args)
                .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
                .envs(PINNED_ENV.iter().copied())
                .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
                .env("WARPINE_DESKTOP", "local").env("WARPINE_GUI_SCRIPT", &script).env("RUST_LOG", "error")
                .env_remove("WARPINE_HEADLESS")
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                .status().expect("run warpine");
            assert_eq!(status.code(), Some(0), "{compiler}: the editor ended by itself");
        };
        let run = |steps: &str| run_with(&["C:\\NOTE.TXT"], steps);
        run("1200 key ctrl+end\n1400 text Third line\n1800 key ctrl+s\n2200 key ctrl+home\n2400 key ctrl+f\n\
             3000 text second\n3300 key enter\n3900 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("NOTE.TXT")).unwrap(), b"First line\r\nSecond line\r\nThird line",
                   "{compiler}: appended and saved");
        run("1200 text Zero\n1600 key alt+f4\n2400 key enter\n20000 quit\n");
        // The toolbar (ADR-0148 addendum; screen y 362, Save x 133, Undo
        // 168, Redo 198): typed text taken back by Undo, put back by Redo,
        // saved by Save; then Undo once more and Save keep it taken back.
        std::fs::write(drive_c.join("TOOL.TXT"), b"x").unwrap();
        run_with(&["C:\\TOOL.TXT"], "1200 key ctrl+end\n1400 text ABC\n1800 click 168 362\n2100 click 198 362\n\
                                      2400 click 133 362\n2800 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("TOOL.TXT")).unwrap(), b"xABC", "{compiler}: undone, redone, saved");
        run_with(&["C:\\TOOL.TXT"], "1200 key ctrl+end\n1400 text D\n1800 click 168 362\n2100 click 133 362\n\
                                      2500 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("TOOL.TXT")).unwrap(), b"xABC", "{compiler}: the D undone before the save");
        // The File and Edit menus are owner-drawn (ADR-0148 addendum); their
        // mnemonics still choose: Edit > Select all, then Edit > Cut.
        std::fs::write(drive_c.join("TOOL.TXT"), b"gone").unwrap();
        run_with(&["C:\\TOOL.TXT"], "1200 key f10\n1300 text e\n1500 text a\n1800 key f10\n1900 text e\n2100 text t\n\
                                      2500 key ctrl+s\n2900 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("TOOL.TXT")).unwrap(), b"", "{compiler}: selected all and cut");
        // The undo history (ADR-0174): typing (one change) and a Backspace
        // (another), both undone by two Ctrl+Z, the first redone by Ctrl+Y.
        std::fs::write(drive_c.join("TOOL.TXT"), b"x").unwrap();
        run_with(&["C:\\TOOL.TXT"], "1200 key ctrl+end\n1400 text ABC\n1700 key backspace\n1900 key ctrl+z\n\
                                      2100 key ctrl+z\n2300 key ctrl+y\n2600 key ctrl+s\n3000 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("TOOL.TXT")).unwrap(), b"xABC", "{compiler}: two undone, one redone");
        // Edit > Replace (Ctrl+H, ADR-0148 addendum): Replace all (Alt+A)
        // changes every match, any case ("Cat" too), then reports how many
        // (Enter closes the message); one Undo takes all of it back.
        std::fs::write(drive_c.join("REPL.TXT"), b"cat cat dog Cat").unwrap();
        let replace_all = "1200 key ctrl+h\n1600 text cat\n1800 key tab\n2000 text bird\n2300 key alt+a\n\
                           2900 key enter\n3200 key esc\n";
        run_with(&["C:\\REPL.TXT"], &format!("{replace_all}3600 key ctrl+s\n4000 key alt+f4\n20000 quit\n"));
        assert_eq!(std::fs::read(drive_c.join("REPL.TXT")).unwrap(), b"bird bird dog bird", "{compiler}: replaced all");
        std::fs::write(drive_c.join("REPL.TXT"), b"cat cat dog Cat").unwrap();
        run_with(&["C:\\REPL.TXT"], &format!("{replace_all}3600 key ctrl+z\n3900 key ctrl+s\n4300 key alt+f4\n20000 quit\n"));
        assert_eq!(std::fs::read(drive_c.join("REPL.TXT")).unwrap(), b"cat cat dog Cat", "{compiler}: one Undo");
        // Find next (Enter) selects the first match, Replace (Alt+R)
        // changes it and selects the next; Match case (Alt+M) keeps "A".
        std::fs::write(drive_c.join("REPL.TXT"), b"a A b a").unwrap();
        run_with(&["C:\\REPL.TXT"], "1200 key ctrl+h\n1600 text a\n1800 key tab\n2000 text x\n2200 key alt+m\n\
                                      2500 key enter\n2900 key alt+r\n3300 key esc\n3700 key ctrl+s\n4100 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("REPL.TXT")).unwrap(), b"x A b a", "{compiler}: replaced one, case kept");
        // File > Print (ADR-0202): the text as a PDF job in C:\SPOOL, named
        // after the file; Enter closes the message naming the job.
        run_with(&["C:\\REPL.TXT"], "1200 key f10\n1400 text f\n1600 text p\n2600 key enter\n3000 key alt+f4\n20000 quit\n");
        let spooled: Vec<_> = std::fs::read_dir(drive_c.join("SPOOL")).map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        assert!(spooled.iter().any(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("REPL_TXT-"))
                                     && std::fs::read(p).is_ok_and(|b| b.starts_with(b"%PDF-1.4\n"))),
                "{compiler}: printed into C:\\SPOOL: {spooled:?}");
        let _ = std::fs::remove_dir_all(drive_c.join("SPOOL"));
        assert!(std::fs::read(drive_c.join("NOTE.TXT")).unwrap().starts_with(b"ZeroFirst line"),
                "{compiler}: saved through the prompt");
        // Options > Encoding > UTF-8 (kept in the user profile): a UTF-8
        // file opens through UCONV into the process codepage (437) and is
        // saved back as UTF-8. Then the File menu's first recent file (~1)
        // opens it again, and saved in the process codepage its ü and ß
        // are 437's bytes: the text was decoded from UTF-8.
        std::fs::write(drive_c.join("UTF8.TXT"), "Grüße\r\n").unwrap();
        run_with(&[], "1200 key f10\n1400 text o\n1600 text e\n1800 text u\n2400 key alt+f4\n20000 quit\n");
        run_with(&["C:\\UTF8.TXT"], "1200 key ctrl+end\n1400 text !\n1800 key ctrl+s\n2400 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read_to_string(drive_c.join("UTF8.TXT")).unwrap(), "Grüße\r\n!",
                   "{compiler}: read and written as UTF-8");
        run_with(&[], "1200 key f10\n1400 text f\n1600 text 1\n2200 key ctrl+end\n2400 text ?\n\
                       2600 key f10\n2800 text o\n3000 text e\n3200 text p\n3600 key ctrl+s\n\
                       4000 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("UTF8.TXT")).unwrap(), b"Gr\x81\xE1e\r\n!?",
                   "{compiler}: opened from the recent files, saved in codepage 437");
        // Windows-1252: its é (0xE9) is 437's 0x82 once saved in the
        // process codepage.
        std::fs::write(drive_c.join("W1252.TXT"), b"caf\xE9\r\n").unwrap();
        run_with(&[], "1200 key f10\n1400 text o\n1600 text e\n1800 text w\n2400 key alt+f4\n20000 quit\n");
        run_with(&["C:\\W1252.TXT"], "1200 key f10\n1400 text o\n1600 text e\n1800 text p\n2200 key ctrl+s\n\
                                       2800 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("W1252.TXT")).unwrap(), b"caf\x82\r\n",
                   "{compiler}: read as Windows-1252, saved in codepage 437");
        // A file that is not UTF-8, opened as UTF-8, is refused with a
        // message (Enter closes it) rather than opened with '?'s; the
        // untouched editor then closes at once.
        run_with(&[], "1200 key f10\n1400 text o\n1600 text e\n1800 text u\n2400 key alt+f4\n20000 quit\n");
        run_with(&["C:\\W1252.TXT"], "1500 key enter\n2200 key alt+f4\n20000 quit\n");
        assert_eq!(std::fs::read(drive_c.join("W1252.TXT")).unwrap(), b"caf\x82\r\n", "{compiler}: left as it was");
        // ADR-0150: installed on drive C with its help library, F1 on the
        // text shows the help table's panel for it (Editing text).
        let out = Command::new("make").args(["-s", "-C", "apps/textedit", install]).args(&vars)
            .arg(format!("DRIVE_C={}", drive_c.display())).output().expect("run make install");
        assert!(out.status.success(), "make install ({compiler}):\n{}", String::from_utf8_lossy(&out.stderr));
        let installed = drive_c.join("WARPINE/APPS/TEXTEDIT");
        assert!(installed.join("TEXTEDIT.HLP").is_file(), "{compiler}: the help library beside the program");
        let exe = installed.join("TEXTEDIT.EXE");
        let home = home.to_str().unwrap();
        let writes = compiler == "gcc";
        check_gui_golden_with("textedit_help", exe.to_str().unwrap(), "1500 key f1\n3000 dump {dump}\n3100 quit\n",
                              &[("XDG_DATA_HOME", home), ("XDG_STATE_HOME", home)], writes);
        // The Edit menu drawn by the editor: each command's picture, the
        // mnemonics underlined, Undo and Redo greyed, Paste highlighted.
        check_gui_golden_with("textedit_edit_menu", exe.to_str().unwrap(),
                              "1200 key f10\n1400 key right\n1600 key down\n1800 key down\n1900 key down\n\
                               2400 dump {dump}\n2500 quit\n",
                              &[("XDG_DATA_HOME", home), ("XDG_STATE_HOME", home)], writes);
        if we { continue; }
        // ADR-0165, step 8: built as a package, run in place, the same help
        // panel from the help library inside it.
        let out = Command::new("make").args(["-s", "-C", "apps/textedit", "package"]).args(&vars)
            .arg(format!("OS2_WAP={}", env!("CARGO_BIN_EXE_wap"))).output().expect("run make package");
        assert!(out.status.success(), "make package ({compiler}):\n{}", String::from_utf8_lossy(&out.stderr));
        let listed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("list").arg(dir.path().join("textedit.wap")).output().expect("wap list");
        let listed = String::from_utf8_lossy(&listed.stdout);
        assert!(["WAP.TOML", "TEXTEDIT.EXE", "TEXTEDIT.HLP"].iter().all(|w| listed.contains(w)), "{listed}");
        // It asks for drive C whole, to write: a dangerous grant (ADR-0211
        // decision 5), which `wap verify` names and the user allows once.
        let verified = Command::new(env!("CARGO_BIN_EXE_wap")).arg("verify").arg(dir.path().join("textedit.wap")).output().expect("wap verify");
        assert!(String::from_utf8_lossy(&verified.stdout).contains("dangerous:   write C:"), "{verified:?}");
        let allowed = Command::new(warpine()).arg("--allow-grants").arg(dir.path().join("textedit.wap"))
            .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).envs(PINNED_ENV.iter().copied()).output().expect("allow grants");
        assert!(allowed.status.success(), "--allow-grants ({compiler}): {allowed:?}");
        check_gui_golden_with("textedit_help", dir.path().join("textedit.wap").to_str().unwrap(),
                              "1500 key f1\n3000 dump {dump}\n3100 quit\n",
                              &[("XDG_DATA_HOME", home), ("XDG_STATE_HOME", home)], false);
    }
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
    for want in ["icon: 1 0", "ea: F9FF 1", "pipe: 2", "message: Hello from REXX.", "default: SYS0318", "save: 1 0"] {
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

/// Whether the guest crates' pinned nightly is installed (the Rust tools
/// of `apps/` are skipped without it).
fn guest_rust_toolchain(what: &str) -> bool {
    const TOOLCHAIN: &str = "nightly-2026-11-15";
    let installed = Command::new("rustup").args(["toolchain", "list"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(TOOLCHAIN)).unwrap_or(false);
    if !installed { eprintln!("skipping {what}: toolchain {TOOLCHAIN} not installed"); }
    installed
}

/// `make -C apps/<tool> <install>` of a Rust tool (`apps/common/rust_tool.mk`)
/// into `build`, installed on `drive_c`.
fn install_rust_tool(tool: &str, install: &str, build: &Path, drive_c: &Path) {
    let vars = [format!("BUILD={}", build.display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("DRIVE_C={}", drive_c.display())];
    let out = Command::new("make").args(["-s", "-C", &format!("apps/{tool}"), install]).args(&vars)
        .output().expect("make");
    assert!(out.status.success(), "make {tool} {install}:\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("skipped"), "make {tool}: {}",
            String::from_utf8_lossy(&out.stdout));
}

/// HOSTNAME.EXE and HOST.EXE (apps/hostname, apps/host; ADR-0152
/// addendum), in Rust since round nine T2 (the ADR-0148 addendum; skipped
/// without the guest crates' nightly) and installed in C:\WARPINE\BIN:
/// CMD.EXE runs them by name; HOSTNAME prints the host's name, HOST
/// resolves localhost forwards and 127.0.0.1 backwards (getnameinfo),
/// and an unknown name ends with 1. The lines are the C programs' they
/// replaced, compared case by case at both widths when they were ported.
#[test]
fn hostname_and_host_built_from_rust() {
    hostname_and_host(false);
}

/// HOSTNAME.EXE and HOST.EXE built as WE programs (`make install-we`, ADR-0148
/// addendum): the same lines as the 32-bit builds'.
#[test]
fn hostname_and_host_built_from_rust_as_we() {
    hostname_and_host(true);
}

/// The test's sessions, for the 32-bit builds or (`we`) the WE ones.
fn hostname_and_host(we: bool) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is a live buffer whose length is passed.
    assert_eq!(unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) }, 0);
    let me = String::from_utf8_lossy(&buf[..buf.iter().position(|&b| b == 0).unwrap_or(0)]).into_owned();
    let install = if we { "install-we" } else { "install" };
    if !guest_rust_toolchain("HOSTNAME and HOST") { return; }
    {
        let compiler = if we { "Rust (WE)" } else { "Rust" };
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let drive_c = home.join("warpine").join("drive_c");
        for tool in ["hostname", "host"] {
            install_rust_tool(tool, install, dir.path(), &drive_c);
        }
        let line = "hostname & host localhost & host 127.0.0.1 & host ::1 & \
                    host no-such-host.invalid & IF ERRORLEVEL 1 ECHO lookup failed";
        let out = Command::new("timeout").arg("30").arg(warpine()).arg("CMD.EXE").arg("/C").arg(line)
            .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.lines().next().is_some_and(|l| l.trim() == me), "{compiler}: the host's name {me:?}:\n{text}");
        assert!(text.contains("localhost has address 127.0.0.1"), "{compiler}:\n{text}");
        if have_ipv6_loopback() {
            assert!(text.contains("localhost has IPv6 address ::1"), "{compiler}:\n{text}");
        }
        assert!(text.contains("127.0.0.1 is ") && !text.contains("127.0.0.1 is 127.0.0.1"), "{compiler}:\n{text}");
        // IPv6 (ADR-0181): an IPv6 address named through getnameinfo, where
        // the host's hosts file names ::1.
        if std::fs::read_to_string("/etc/hosts").is_ok_and(|h| h.lines().any(|l| l.split_whitespace().next() == Some("::1"))) {
            assert!(text.contains("::1 is "), "{compiler}:\n{text}");
        }
        assert!(text.contains("host: no-such-host.invalid: not found") && text.contains("lookup failed"),
                "{compiler}:\n{text}");
    }
}

/// FIND.EXE, SORT.EXE and MORE.EXE (apps/find, apps/sort, apps/more;
/// ADR-0152 addendum), written in Rust since the ADR-0148 addendum of
/// 2026-12-16 (RIIR step 1; skipped without the guest crates' nightly)
/// and installed in C:\WARPINE\BIN: CMD.EXE runs them in pipes and with `<` redirection;
/// SORT orders without case, in reverse and from a column; FIND's /I /C
/// /V /N, its file header and exit code 1 when nothing is found; MORE
/// passes text through to a pipe, and on the screen stops after a
/// screenful at "--More--" (here the piped keyboard then ends).
#[test]
fn find_sort_and_more_built_from_rust() {
    find_sort_and_more(false);
}

/// FIND.EXE, SORT.EXE and MORE.EXE built as WE programs (`make install-we`,
/// ADR-0148 addendum): the same inputs and lines as the 32-bit builds'.
#[test]
fn find_sort_and_more_built_from_rust_as_we() {
    find_sort_and_more(true);
}

/// The test's sessions, for the 32-bit builds or (`we`) the WE ones.
fn find_sort_and_more(we: bool) {
    use std::io::Write;
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    let install = if we { "install-we" } else { "install" };
    const TOOLCHAIN: &str = "nightly-2026-11-15";
    let installed = Command::new("rustup").args(["toolchain", "list"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(TOOLCHAIN)).unwrap_or(false);
    if !installed {
        eprintln!("skipping FIND, SORT and MORE: toolchain {TOOLCHAIN} not installed");
        return;
    }
    {
        let compiler = if we { "Rust (WE)" } else { "Rust" };
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let drive_c = home.join("warpine").join("drive_c");
        for tool in ["find", "sort", "more"] {
            let vars = [format!("BUILD={}", dir.path().display()),
                        format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                        format!("DRIVE_C={}", drive_c.display())];
            let out = Command::new("make").args(["-s", "-C", &format!("apps/{tool}"), install]).args(&vars)
                .output().expect("make");
            assert!(out.status.success(), "make {tool} ({compiler}):\n{}", String::from_utf8_lossy(&out.stderr));
            assert!(!String::from_utf8_lossy(&out.stdout).contains("skipped"), "make {tool}: {}",
                    String::from_utf8_lossy(&out.stdout));
        }
        std::fs::write(drive_c.join("FRUIT.TXT"), "pear\r\nApple\r\nbanana\r\napple pie\r\nCherry\r\n")
            .expect("write FRUIT.TXT");
        let run = |line: &str| {
            let out = Command::new("timeout").arg("30").arg(warpine()).arg("CMD.EXE").arg("/C").arg(line)
                .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
                .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
                .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
            String::from_utf8_lossy(&out.stdout).replace('\r', "")
        };
        let lines = |t: &str| t.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(lines(&run(r"SORT < C:\FRUIT.TXT")), ["Apple", "apple pie", "banana", "Cherry", "pear"],
                   "{compiler}: SORT");
        assert_eq!(lines(&run(r"SORT /R /+2 < C:\FRUIT.TXT")), ["apple pie", "Apple", "Cherry", "pear", "banana"],
                   "{compiler}: SORT /R /+2");
        assert_eq!(lines(&run(r#"FIND /I "apple" C:\FRUIT.TXT"#)),
                   [r"---------- C:\FRUIT.TXT", "Apple", "apple pie"], "{compiler}: FIND /I");
        assert_eq!(lines(&run(r#"FIND /C /V "an" < C:\FRUIT.TXT"#)), ["4"], "{compiler}: FIND /C /V");
        assert_eq!(lines(&run(r#"TYPE C:\FRUIT.TXT | FIND /N "e""#)),
                   ["[1]pear", "[2]Apple", "[4]apple pie", "[5]Cherry"], "{compiler}: FIND /N in a pipe");
        assert_eq!(lines(&run(r"TYPE C:\FRUIT.TXT | SORT | MORE")), ["Apple", "apple pie", "banana", "Cherry", "pear"],
                   "{compiler}: MORE into a pipe");
        assert_eq!(lines(&run(r#"FIND "zzz" C:\FRUIT.TXT & IF ERRORLEVEL 1 ECHO none"#)),
                   [r"---------- C:\FRUIT.TXT", "none"], "{compiler}: FIND finding nothing");
        // Code review 2026-12-03: a quoted "/V" is the string, not the
        // option, and a Ctrl+Z ends the input for good.
        std::fs::write(drive_c.join("SLASH.TXT"), "a /V b\r\nplain\r\n\x1Ahidden /V\r\n").expect("write SLASH.TXT");
        assert_eq!(lines(&run(r#"FIND "/V" C:\SLASH.TXT"#)), [r"---------- C:\SLASH.TXT", "a /V b"],
                   "{compiler}: FIND \"/V\"");
        assert_eq!(lines(&run(r"SORT < C:\SLASH.TXT")), ["a /V b", "plain"], "{compiler}: Ctrl+Z ends SORT's input");
        // On the screen (headless: the console), MORE stops after 24 rows of
        // the 25; the piped keyboard is the same input, read to its end, so
        // the wait for a key ends the program.
        let numbers: String = (1..=30).map(|n| format!("{n}\n")).collect();
        let mut child = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join(if we { "more_we.exe" } else { "more.exe" }))
            .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .envs(PINNED_ENV.iter().copied()).stdin(Stdio::piped()).stdout(Stdio::piped())
            .spawn().expect("run warpine");
        child.stdin.take().expect("stdin").write_all(numbers.as_bytes()).expect("feed MORE");
        let out = child.wait_with_output().expect("MORE");
        let text = String::from_utf8_lossy(&out.stdout);
        let expected: String = (1..=24).map(|n| format!("{n}\n")).collect::<String>() + "--More--";
        assert!(text.starts_with(&expected) && !text.contains("25\n"), "{compiler}: MORE's pause:\n{text}");
        more_waits_for_a_key_in_a_window(&home, &drive_c, compiler);
    }
}

/// In CMD.EXE's window, `TYPE file | MORE` (round eight C3): MORE reads the
/// text on its standard input and the window's keys beside it, so it waits
/// at "--More--" until a key is typed, and then goes on to its end, where
/// the next command runs. Headless, both were one stream: MORE read its
/// "key" from the used-up input and ended at once.
fn more_waits_for_a_key_in_a_window(home: &Path, drive_c: &Path, compiler: &str) {
    if !Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success()) { return; }
    let numbers: String = (1..=30).map(|n| format!("{n}\r\n")).collect();
    std::fs::write(drive_c.join("NUMBERS.TXT"), numbers).expect("write NUMBERS.TXT");
    let done = drive_c.join("DONE.TXT");
    let _ = std::fs::remove_file(&done);
    let waiting = home.join("waiting.ppm");
    let _ = std::fs::remove_file(&waiting);
    let session = home.join("more.script");
    std::fs::write(&session, format!("1500 text TYPE C:\\NUMBERS.TXT | MORE & ECHO done > C:\\DONE.TXT\n\
                                      1700 key enter\n4000 dump {}\n4500 key space\n7000 quit\n", waiting.display()))
        .expect("write the script");
    let mut child = Command::new("script")
        .args(["-qec", &format!("timeout 40 {} CMD.EXE", warpine())]).arg("/dev/null")
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("WARPINE_GUI_SCRIPT", &session)
        .env("WARPINE_DESKTOP", "local")
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .env_remove("WARPINE_VIO").env_remove("WARPINE_HEADLESS")
        .stdin(Stdio::null()).stdout(Stdio::null()).spawn().expect("run script");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !waiting.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let done_before_the_key = done.exists();
    let status = child.wait().expect("wait for script");
    assert_session_closed(status, "CMD.EXE");
    assert!(waiting.exists(), "{compiler}: the window was dumped while MORE waited");
    assert!(!done_before_the_key, "{compiler}: MORE waits at --More-- for a key");
    assert!(done.exists(), "{compiler}: after the key MORE went on to its end");

    // `warpine MORE.EXE < file` on a terminal: in its window, handle 0 is
    // the file (round eight C3; it read the window's keys), so the text
    // is on the screen while MORE waits.
    let shown = home.join("shown.ppm");
    let _ = std::fs::remove_file(&shown);
    std::fs::write(&session, format!("4000 dump {}\n4500 key space\n9000 quit\n", shown.display())).expect("write the script");
    let more = drive_c.join("WARPINE/BIN/MORE.EXE");
    let status = Command::new("script")
        .args(["-qec", &format!("timeout 40 {} {} < {}", warpine(), more.display(), drive_c.join("NUMBERS.TXT").display())])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("WARPINE_GUI_SCRIPT", &session)
        .env("WARPINE_DESKTOP", "local")
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .env_remove("WARPINE_VIO").env_remove("WARPINE_HEADLESS")
        .stdin(Stdio::null()).stdout(Stdio::null()).status().expect("run script");
    assert_session_closed(status, "MORE.EXE");
    let (_, _, rgb) = parse_ppm(&std::fs::read(&shown).expect("the dump of MORE's window"));
    let lit = light_grey_pels(&rgb);
    assert!(lit > MIN_TEXT_PELS, "{compiler}: only {lit} light-grey pels: the file's text is not on the screen");
}

/// Whether this host lets an unprivileged process send ICMP echo requests
/// (a raw socket, or a ping socket within `net.ipv4.ping_group_range`).
fn icmp_allowed() -> bool {
    for (ty, proto) in [(libc::SOCK_RAW, libc::IPPROTO_ICMP), (libc::SOCK_DGRAM, libc::IPPROTO_ICMP)] {
        // SAFETY: plain socket(2); the descriptor is closed at once.
        let fd = unsafe { libc::socket(libc::AF_INET, ty, proto) };
        if fd >= 0 {
            unsafe { libc::close(fd) };
            return true;
        }
    }
    false
}

/// PING.EXE (apps/ping, ADR-0152), in Rust since round nine T2 (the
/// ADR-0148 addendum; skipped without the guest crates' nightly) and
/// installed in C:\WARPINE\BIN: CMD.EXE finds it on the default PATH, and it pings the
/// loopback address through a raw ICMP socket (a Linux ping socket stands
/// for it) — three replies with their TTL and the statistics; an unknown
/// host ends it with 2. Skipped where the host allows no ICMP sockets.
#[test]
fn ping_built_from_rust_pings_the_loopback_address() {
    ping_session(false);
}

/// PING.EXE built as a WE program (`make install-we`, ADR-0148 addendum):
/// the same pings as the 32-bit build's.
#[test]
fn ping_built_from_rust_as_we_pings_the_loopback_address() {
    ping_session(true);
}

/// The test's sessions, for the 32-bit builds or (`we`) the WE ones.
fn ping_session(we: bool) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !icmp_allowed() {
        eprintln!("skipping ping: this host allows no ICMP sockets (net.ipv4.ping_group_range)");
        return;
    }
    let install = if we { "install-we" } else { "install" };
    if !guest_rust_toolchain("PING") { return; }
    {
        let compiler = if we { "Rust (WE)" } else { "Rust" };
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let drive_c = home.join("warpine").join("drive_c");
        install_rust_tool("ping", install, dir.path(), &drive_c);
        assert!(drive_c.join("WARPINE/BIN/PING.EXE").is_file());
        let cmd = |line: &str| Command::new("timeout").arg("30").arg(warpine()).arg("CMD.EXE").arg("/C").arg(line)
            .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .envs(PINNED_ENV.iter().copied()).stdin(Stdio::null()).output().expect("run warpine");
        let out = cmd("ping -c 3 127.0.0.1");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("PING 127.0.0.1 (127.0.0.1): 56 data bytes"), "{compiler}:\n{text}");
        for seq in 0..3 {
            assert!(text.contains(&format!("64 bytes from 127.0.0.1: icmp_seq={seq} ttl=")), "{compiler}:\n{text}");
        }
        assert!(text.contains("3 packets transmitted, 3 packets received, 0% packet loss"), "{compiler}:\n{text}");
        assert!(text.contains("round-trip min/avg/max = "), "{compiler}:\n{text}");
        // PING -6 (ADR-0181): ICMPv6 through a raw ICMPv6 socket (an ICMPv6
        // ping socket stands for it), where the host has ::1.
        if have_ipv6_loopback() {
            let out = cmd("ping -6 -c 2 ::1");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains("PING ::1 (::1): 56 data bytes"), "{compiler}:\n{text}");
            for seq in 0..2 {
                assert!(text.contains(&format!("64 bytes from ::1: icmp_seq={seq} time=")), "{compiler}:\n{text}");
            }
            assert!(text.contains("2 packets transmitted, 2 packets received, 0% packet loss"), "{compiler}:\n{text}");
        }
        let out = cmd("ping -c 1 no-such-host.invalid");
        assert!(String::from_utf8_lossy(&out.stdout).contains("ping: unknown host no-such-host.invalid"),
                "{compiler}: {}", String::from_utf8_lossy(&out.stdout));
        // A size past the largest is refused; with no data the replies are
        // the header alone.
        let out = cmd("ping -c 1 -s 9000 127.0.0.1");
        assert!(String::from_utf8_lossy(&out.stdout).contains("usage: ping [-6] [-c count] [-s size] [-w seconds] host"),
                "{compiler}: {}", String::from_utf8_lossy(&out.stdout));
        let out = cmd("ping -c 1 -s 0 127.0.0.1");
        assert!(String::from_utf8_lossy(&out.stdout).contains("8 bytes from 127.0.0.1: icmp_seq=0 ttl="),
                "{compiler}: {}", String::from_utf8_lossy(&out.stdout));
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

#[test]
fn wps_object_classes_built_by_gcc_and_clang_run() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping wps_object_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl")),
                    format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        let out = Command::new("make").args(["-s", "-C", "samples/wps_object_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        // A package on drive C for the icon checks (ADR-0165, step 5).
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(dir.path().join("wps_object_test.exe"), pkg.join("APP.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.icons\"\nname = \"Icons\"\nversion = \"1\"\nprogram = \"APP.EXE\"\nicon = \"utilities-terminal\"\n").unwrap();
        std::fs::create_dir_all(dir.path().join("warpine/drive_c")).unwrap();
        let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg)
            .arg("-o").arg(dir.path().join("warpine/drive_c/PKG.WAP")).output().expect("wap build");
        assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
        // Signed, for its Settings notebook's Package page (ADR-0165
        // addendum).
        let wap = |args: &[&std::ffi::OsStr]| {
            let out = Command::new(env!("CARGO_BIN_EXE_wap")).args(args).output().expect("wap");
            assert!(out.status.success(), "wap {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let key = dir.path().join("test.key");
        wap(&["keygen".as_ref(), key.as_os_str()]);
        wap(&["sign".as_ref(), dir.path().join("warpine/drive_c/PKG.WAP").as_os_str(), "--key".as_ref(), key.as_os_str()]);
        // A package with an icon file of its own (icon-file).
        let own = dir.path().join("own");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::copy(dir.path().join("wps_object_test.exe"), own.join("APP.EXE")).unwrap();
        std::fs::copy("samples/pm_pointer_test/cross.ptr", own.join("APP.ICO")).unwrap();
        // A program file with an icon of its own on drive C: its program
        // object and the file show it (the program itself runs from
        // outside the drives).
        std::fs::copy(dir.path().join("wps_object_test.exe"), dir.path().join("warpine/drive_c/APPICON.EXE")).unwrap();
        std::fs::write(own.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.ownicon\"\nname = \"Own icon\"\nversion = \"1\"\nprogram = \"APP.EXE\"\nicon-file = \"APP.ICO\"\n").unwrap();
        wap(&["build".as_ref(), own.as_os_str(), "-o".as_ref(), dir.path().join("warpine/drive_c/OWN.WAP").as_os_str()]);
        // A package of a later format (ADR-0165 addendum), which `wap build`
        // refuses: written by hand, to be refused when opened.
        let newer = "[package]\nformat = \"5\"\nid = \"org.warpine.tests.newer\"\nname = \"Newer\"\nversion = \"1\"\nprogram = \"APP.EXE\"\n";
        let app = std::fs::read(pkg.join("APP.EXE")).unwrap();
        std::fs::write(dir.path().join("warpine/drive_c/NEWER.WAP"),
                       stored_zip(&[("WAP.TOML", newer.as_bytes()), ("APP.EXE", &app)])).unwrap();
        // The checked program (libwps with its invariants checked after
        // every change of a list, ADR-0191 addendum) runs the same checks in
        // a session of its own: a copy of drive C as prepared.
        let checked_home = dir.path().join("checked");
        copy_tree(&dir.path().join("warpine"), &checked_home.join("warpine"));
        // The checked program checks every list after every change (its
        // threads check makes hundreds), so it gets longer than the other:
        // about 2 minutes on CI's runners, past 3 on a loaded one (the gcc
        // entry of 2026-12-17 stopped at 619 of 621 checks at 180 s).
        let out = Command::new("timeout").arg("400").arg(warpine()).arg(dir.path().join("wps_object_test_checked.exe"))
            .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", &checked_home).env("XDG_STATE_HOME", &checked_home)
            .env("XDG_RUNTIME_DIR", &checked_home).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
            .env("WARPINE_DESKTOP", "local").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("broke an invariant") && !text.contains("FAIL"), "{compiler}, checked libwps:\n{text}");
        assert!(text.contains("wps_object_test: done 649/649"), "{compiler}, checked libwps:\n{text}");
        // And it stops at a break: an object listed as holding a lock it
        // was never given.
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("wps_object_test_checked.exe"))
            .arg("brokencheck")
            .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", &checked_home).env("XDG_STATE_HOME", &checked_home)
            .env("XDG_RUNTIME_DIR", &checked_home).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
            .env("WARPINE_DESKTOP", "local").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("libwps: wpAddToContent (locked) broke an invariant: listings hold more locks than the object has"),
                "{compiler}, checked libwps on a break:\n{text}");
        assert_eq!(out.status.code(), Some(3), "{compiler}: the checked libwps ends the program");
        let out = Command::new("timeout").arg("90").arg(warpine()).arg(dir.path().join("wps_object_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            // The view checks open PM windows: SDL's dummy drivers, and
            // the desktop in-process, so no server outlives the test.
            .env("WARPINE_DESKTOP", "local")
            .env("SDL_VIDEODRIVER", "dummy")
            .env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
        assert!(text.contains("wps_object_test: done 649/649"), "{compiler}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
        let data = dir.path().join("warpine/drive_c/WARPINE/DATA");
        assert!(data.join("org.warpine.tests.icons/OPENED.TXT").exists(), "{compiler}: the package opened from a folder ran");
        assert!(!data.join("org.warpine.tests.newer").exists(), "{compiler}: the later format ran");
        // One process stores an object, the next finds it by its ID.
        for (mode, want) in [("save", "done 2/2"), ("load", "done 4/4")] {
            let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("wps_object_test.exe")).arg(mode)
                .env("WARPINE_HEADLESS", "1")
                .env("XDG_DATA_HOME", dir.path())
                .env("XDG_STATE_HOME", dir.path())
                .env("XDG_RUNTIME_DIR", dir.path())
                .envs(PINNED_ENV.iter().copied())
                .env("RUST_LOG", "error")
                .env("WARPINE_DESKTOP", "local")
                .env("SDL_VIDEODRIVER", "dummy")
                .env("SDL_AUDIODRIVER", "dummy")
                .stdin(Stdio::null())
                .output().expect("run warpine");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.contains("FAIL") && text.contains(want), "{compiler} {mode}:\n{text}");
            assert_eq!(out.status.code(), Some(0), "{compiler} {mode}:\n{text}");
        }
        // Two independent programs making objects at once (ADR-0130
        // addendum): every object under a handle of its own, every record
        // kept, as the user profile's lock serializes their writes.
        let racer = |args: &[&str]| Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join("wps_object_test.exe")).args(args)
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .env("WARPINE_DESKTOP", "local")
            .env("SDL_VIDEODRIVER", "dummy")
            .env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn().expect("run warpine");
        let (a, b) = (racer(&["race", "A"]), racer(&["race", "B"]));
        for (tag, child) in [("A", a), ("B", b)] {
            let out = child.wait_with_output().expect("a racer");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.contains("FAIL") && text.contains("done 1/1"), "{compiler} race {tag}:\n{text}");
        }
        let out = racer(&["racecheck"]).wait_with_output().expect("the check");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("done 1/1"), "{compiler} racecheck:\n{text}");
    }
}

/// wps_dll_test (ADR-0162): a Workplace class in a DLL of its own. The
/// program and WPSMEMO.DLL (Memo, derived from WPAbstract) both link
/// WPSCLS.DLL, the SDK's classes as a DLL; the program registers Memo,
/// creates one and asks for it, so libwps loads the class from its DLL and
/// its parent is the program's own WPAbstract. Built by GCC and clang.
#[test]
fn wps_class_dll_built_by_gcc_and_clang_loads() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping wps_dll_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl")),
                    format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
        let out = Command::new("make").args(["-s", "-C", "samples/wps_dll_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("wps_dll_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .env("WARPINE_DESKTOP", "local")
            .env("SDL_VIDEODRIVER", "dummy")
            .env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("wps_dll_test: done 8/8"), "{compiler}:\n{text}\n{}",
                String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    }
}

/// wps_shell_test (ADR-0162): the Workplace Shell process. WPSHELL.EXE
/// (apps/wpshell, linked with WPSCLS.DLL) serves \\PIPE\\WARPINE\\WPS; a
/// program that links no Workplace classes creates, changes, opens and
/// destroys a Memo (WPSMEMO.DLL, registered) through it, and moves, copies
/// and shadows a file into folders there. An installed application gets a
/// program object in Productivity at the shell's start, removed at the
/// next start once it is uninstalled. An object recorded
/// before the shell started is made at its start; a second shell is
/// refused; `WPSHELL /Q` stops it. The shell's log says what it did.
/// Installed in `C:\\WARPINE\\SHELL`, the shell is started on demand by
/// `WinOpenObject` (ADR-0162 addendum) and outlives the program; a REXX
/// script in the built-in CMD.EXE (`rexxwps.cmd`) starts it as well.
/// Without `WARPINE_PIPE_DIR`, separate programs share the login session's
/// shell (ADR-0163); a private session does not.
#[test]
fn workplace_shell_process_carries_out_object_calls() {
    workplace_shell_process(false);
}

/// The same with WPSHELL.EXE, WPSCLS.DLL and WPSMEMO.DLL built as WE
/// modules (round eight W5): the Shell's containers, drag structures,
/// help and bus calls at 64 bits, serving 32-bit programs.
#[test]
fn workplace_shell_process_as_a_we_program() {
    workplace_shell_process(true);
}

fn workplace_shell_process(we: bool) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = ["CC=gcc".to_string(), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    for d in ["samples/wps_dll_test", "apps/wpshell", "samples/wps_shell_test"] {
        let targets: &[&str] = if we && d != "samples/wps_shell_test" { &["all", "we"] } else { &["all"] };
        let out = Command::new("make").args(["-s", "-C", d]).args(targets).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make {d}:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    // The shell's modules, at the width asked for.
    let w = if we { "we/" } else { "" };
    let shell_files = [(format!("{w}wpshell.exe"), "WPSHELL.EXE"), (format!("{w}wpscls.dll"), "WPSCLS.DLL"),
                       (format!("{w}wpsmemo.dll"), "WPSMEMO.DLL")];
    let shell_files = &shell_files;
    // One session: both processes share the pipe directory.
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let host_bus = dir.path().join("host-bus");
    let host_notes = fake_host_bus(&host_bus, &["body"]);
    let run_at = |program: &std::path::Path, arg: Option<&str>| {
        let mut c = Command::new("timeout");
        c.arg("30").arg(warpine()).arg(program).args(arg)
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env("WARPINE_PIPE_DIR", home.join("pipes"))
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .env("WARPINE_DESKTOP", "local")
            .env("SDL_VIDEODRIVER", "dummy")
            .env("SDL_AUDIODRIVER", "dummy")
            // The Shell's notifications to a fake host (ADR-0171 step 3).
            .env("WARPINE_NOTIFICATIONS", "auto")
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", host_bus.display()))
            .stdin(Stdio::null());
        c
    };
    let run = |exe: &str, arg: Option<&str>| run_at(&dir.path().join(exe), arg);
    let out = run("wps_shell_test.exe", Some("early")).output().expect("run early");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("wps_shell_test: done 3/3"), "early:\n{text}");
    // An installed application (`make -C apps install`'s layout), which
    // the shell gives a program object at its start.
    let app = home.join("warpine/drive_c/WARPINE/APPS/TEXTEDIT");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::copy(dir.path().join("wps_shell_test.exe"), app.join("TEXTEDIT.EXE")).unwrap();
    // A package dropped into C:\WARPINE\APPS (ADR-0165, step 5), packed by
    // `wap`, and a file named like one that is not: the shell gives the
    // package a program object by its manifest's ID and skips the other.
    let pkg = dir.path().join("pkg");
    std::fs::create_dir(&pkg).unwrap();
    std::fs::copy(dir.path().join("wps_shell_test.exe"), pkg.join("TEST.EXE")).unwrap();
    // Another of its programs (ADR-0170 addendum), and a file named like
    // one that is none.
    std::fs::create_dir(pkg.join("BIN")).unwrap();
    std::fs::copy(dir.path().join("wps_shell_test.exe"), pkg.join("BIN/TOOL.EXE")).unwrap();
    std::fs::write(pkg.join("BIN/DATA.EXE"), "not a program").unwrap();
    // An icon file of its own (round five: ICONFILE read through the
    // package's file): a black 32 x 32 icon, one bit a pel.
    std::fs::create_dir(pkg.join("ART")).unwrap();
    let mut icon = Vec::new();
    for v in [0x4349u16.to_le_bytes().to_vec(), 26u32.to_le_bytes().to_vec(), vec![0; 4], 32u32.to_le_bytes().to_vec(),
              12u32.to_le_bytes().to_vec(), 32u16.to_le_bytes().to_vec(), 64u16.to_le_bytes().to_vec(),
              1u16.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec(), vec![0, 0, 0, 0xFF, 0xFF, 0xFF], vec![0; 4 * 64]] {
        icon.extend(v);
    }
    std::fs::write(pkg.join("ART/APP.ICO"), icon).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.shell\"\nname = \"Shell Test\"\nversion = \"1\"\nprogram = \"TEST.EXE\"\nicon = \"utilities-terminal\"\n\
                                    [permissions]\nread = [\"C:\\\\DOCS\"]\n\
                                    [file-types]\nextensions = [\"SHTEST\"]\ntypes = [\"Shell Test Data\"]\n").unwrap();
    let apps = home.join("warpine/drive_c/WARPINE/APPS");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(apps.join("Shell.wap")).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    // A second package opening the same type (ADR-0167 addendum: a
    // choice among the programs that open it).
    let pkg2 = dir.path().join("pkg2");
    std::fs::create_dir(&pkg2).unwrap();
    std::fs::copy(dir.path().join("wps_shell_test.exe"), pkg2.join("TEST.EXE")).unwrap();
    std::fs::write(pkg2.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.shell2\"\nname = \"Shell Test 2\"\nversion = \"1\"\n\
                                     program = \"TEST.EXE\"\n[file-types]\nextensions = [\"SHTEST\"]\n").unwrap();
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg2).arg("-o").arg(apps.join("Shell2.wap")).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    std::fs::write(apps.join("JUNK.WAP"), b"not a package").unwrap();
    // A package whose file name holds a setup string's separator: left
    // out, as it would add keys of its own (code review 2026-12-06), so the
    // shell still counts one package.
    std::fs::copy(apps.join("Shell.wap"), apps.join("Evil;STARTUPDIR=C:\\.WAP")).unwrap();
    // A directory whose program's path cannot fit CCHMAXPATH: skipped, not
    // written past the shell's buffer (code review 2026-12-05).
    std::fs::create_dir(home.join("warpine/drive_c/WARPINE/APPS").join("L".repeat(255))).unwrap();
    // The shell, installed in C:\WARPINE\SHELL with its class DLLs: only
    // the program there may serve its pipe (ADR-0162 addendum).
    let install_shell = |drive_c: &std::path::Path| -> std::path::PathBuf {
        let shell_dir = drive_c.join("WARPINE/SHELL");
        std::fs::create_dir_all(&shell_dir).unwrap();
        for (from, to) in shell_files {
            std::fs::copy(dir.path().join(from), shell_dir.join(to)).unwrap();
        }
        shell_dir.join("WPSHELL.EXE")
    };
    let shell_exe = install_shell(&home.join("warpine/drive_c"));
    // Another program may not pose as the shell, nor change its folder.
    let out = run("wps_shell_test.exe", Some("pose")).output().expect("run pose");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 4/4"), "pose:\n{text}");
    // The shell, stopped whatever happens.
    struct Stop(std::process::Child);
    impl Drop for Stop { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
    let mut shell = Stop(run_at(&shell_exe, None).stdout(Stdio::piped()).spawn().expect("start the shell"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving") && first.contains("1 objects awake") && first.contains("1 applications, 2 packages")
            && first.contains("on the bus"), "{first}");
    let out = run_at(&shell_exe, None).output().expect("a second shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("another Workplace Shell"), "a second shell is refused");
    // Another program may not stop it (ADR-0162 addendum 2026-12-11).
    let out = run("wps_shell_test.exe", Some("quit")).output().expect("run quit");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 2/2"), "quit:\n{text}");
    // Junk on its pipe is answered 0 and the shell serves on (ADR-0191 rule 7).
    let out = run("wps_shell_test.exe", Some("junk")).output().expect("run junk");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 6/6"), "junk:\n{text}");
    let out = run("wps_shell_test.exe", None).output().expect("run the program");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 18/18"), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
    // The shell's bus services (ADR-0166, step 4): for a program, then for
    // the package in APPS, which the Shell holds to its data folder and its
    // read grant C:\DOCS (ADR-0167 step 3): a file there, but not one
    // beside it, nor one through a host link out of it, nor one no
    // program in C:\WARPINE\APPS opens.
    let drive_c = home.join("warpine/drive_c");
    for d in ["DOCS", "OTHER"] { std::fs::create_dir_all(drive_c.join(d)).unwrap(); }
    for f in ["DOCS/A.SHTEST", "DOCS/C.ZZZ", "DOCS/D.SHTEST", "OTHER/B.SHTEST"] { std::fs::write(drive_c.join(f), "x").unwrap(); }
    std::os::unix::fs::symlink(drive_c.join("OTHER"), drive_c.join("DOCS/LINK")).unwrap();
    let out = run("wps_shell_test.exe", Some("bus")).output().expect("the bus services");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 7/7"), "bus:\n{text}");
    let out = run_at(&apps.join("Shell.wap"), Some("buspkg")).output().expect("the bus services from a package");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 77/77"), "buspkg:\n{text}");
    // Session records (ADR-0199 addendum), the profile marked as at Shut
    // down: one package's programs share its 4 places.
    assert!(run("wps_shell_test.exe", Some("mark")).status().expect("mark the profile").success());
    let out = run_at(&apps.join("Shell.wap"), Some("busrecord")).output().expect("session records from a package");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 7/7"), "busrecord:\n{text}");
    assert!(run("wps_shell_test.exe", Some("mark off")).status().expect("take the mark away").success());
    // Its program, started by the Shell with each file it opened, noted
    // them in its data folder.
    // OpenFile takes the first program that opens the type, either
    // package's (both open .SHTEST, listed in the folder's order); its
    // program object of BIN\TOOL.EXE is its own.
    let data = drive_c.join("WARPINE/DATA/org.warpine.tests.shell");
    let data2 = drive_c.join("WARPINE/DATA/org.warpine.tests.shell2");
    let noted = (0..100).any(|_| {
        if ["OPENED.A.SHTEST", "OPENED.NOTE.SHTEST"].iter().all(|f| data.join(f).exists() || data2.join(f).exists())
            && data.join("OPENED.TOOL.SHTEST").exists() { return true; }
        std::thread::sleep(std::time::Duration::from_millis(100));
        false
    });
    assert!(noted, "the package's programs were not started with their files");
    // The second package, chosen to open D.SHTEST, noted it in its own.
    let noted = (0..100).any(|_| {
        if data2.join("OPENED.D.SHTEST").exists() { return true; }
        std::thread::sleep(std::time::Duration::from_millis(100));
        false
    });
    assert!(noted, "the chosen package's program was not started with its file");
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"));
    let mut log = String::new();
    std::io::Read::read_to_string(&mut lines, &mut log).expect("the shell's log");
    for want in ["create Memo -> ", "'Memo: tea'", "set -> 1 'Memo: coffee'", "open -> 1 'Memo: coffee'", "destroy -> 1", "move -> ", "copy -> ", "shadow -> ",
                 "bus notify 'Shell test': from a program", "bus open object <WP_DESKTOP> -> ", "bus open object <WRP_NO_SUCH_OBJECT> -> 0",
                 // ADR-0171 step 3: on the host, 5 in 10 s from programs.
                 "notification 'Shell test' on the host (0)", "bus notify from a program dropped: over 5 in 10 s",
                 "notification 'org.warpine.tests.shell: Shell test' with its icon on the host (0)",
                 "bus notify 'Shell test (org.warpine.tests.shell)': from a package",
                 // ADR-0171 addendum: NotifyEx's events to the caller alone.
                 "bus notifyex 1 with 2 actions for :", "notification 1 action open to :", "notification 1 closed (2) to :",
                 "bus notifyex refused: not key and label pairs", "bus notifyex refused: action 0",
                 "bus open object <WP_DESKTOP> refused to org.warpine.tests.shell", "CONFIG.SYS refused to org.warpine.tests.shell",
                 "RUN.CMD refused to org.warpine.tests.shell", "NOTE.SHTEST -> 1", "A.SHTEST -> 1",
                 "OTHER\\B.SHTEST refused to org.warpine.tests.shell", "LINK\\B.SHTEST refused to org.warpine.tests.shell",
                 "C.ZZZ refused to org.warpine.tests.shell",
                 // ADR-0167 addendum: its choice among the openers.
                 "bus openers of C:\\DOCS\\D.SHTEST for org.warpine.tests.shell -> 2",
                 "bus open file C:\\DOCS\\D.SHTEST with <WARPINE_WAP_org.warpine.tests.shell2> -> 1",
                 "D.SHTEST refused to org.warpine.tests.shell: not a program that may open this file",
                 // ADR-0170 step 1: its own objects, and no other.
                 "bus create WPShadow <PKG_org.warpine.tests.shell_MEMO> for org.warpine.tests.shell -> ",
                 "bus create WPFolder refused to org.warpine.tests.shell", "bus set <PKG_org.warpine.tests.shell_MEMO> -> 1",
                 "bus set <PKG_org.warpine.tests.shell_MEMO> refused to org.warpine.tests.shell: a shadow's title is its object's name",
                 "bus destroy <WP_DESKTOP> refused to org.warpine.tests.shell", "bus destroy <PKG_org.warpine.tests.shell_MEMO> -> 1",
                 // ADR-0170 step 2: a program object of its own program, its .WAP in APPS.
                 "bus create WPProgram <PKG_org.warpine.tests.shell_RUN> for org.warpine.tests.shell -> ",
                 "[EXENAME=C:\\WARPINE\\APPS\\Shell.wap;PARAMETERS=hello;MINIMIZED=YES;HELPPANEL=12;OBJECTID=<PKG_org.warpine.tests.shell_RUN>]",
                 "bus create WPProgram refused to org.warpine.tests.shell: a program object of a program not the package's own",
                 "bus set <PKG_org.warpine.tests.shell_RUN> refused to org.warpine.tests.shell: a program object's program stays",
                 "bus destroy <PKG_org.warpine.tests.shell_RUN> -> 1",
                 // Its other program, through its .WAP (ADR-0170 addendum).
                 "[EXENAME=C:\\WARPINE\\APPS\\Shell.wap\\BIN\\TOOL.EXE;PARAMETERS=TOOL.SHTEST;OBJECTID=<PKG_org.warpine.tests.shell_TOOL>]",
                 "bus open object <PKG_org.warpine.tests.shell_TOOL> -> 1",
                 // ADR-0170 step 3: its WinCreateObject and the others, carried out by the Shell.
                 "bus create WPShadow <PKG_org.warpine.tests.shell_WIN> for org.warpine.tests.shell -> ",
                 // Opening its shadow of a file: as OpenFile.
                 "bus open file C:\\DOCS\\C.ZZZ refused to org.warpine.tests.shell: no program a package may use opens this file",
                 "bus open object <PKG_org.warpine.tests.shell_TWO> -> 1",
                 "bus set <PKG_org.warpine.tests.shell_WIN> -> 1", "bus destroy <PKG_org.warpine.tests.shell_WIN> -> 1",
                 // ADR-0170 addendum 2026-12-18: the 1.x program list's objects read through the Shell.
                 "bus query program <PKG_org.warpine.tests.shell_OBJECT", "for org.warpine.tests.shell -> 6 in <WP_DESKTOP>",
                 "wpshell: stopped"] {
        assert!(log.contains(want), "{want:?} missing from the shell's log:\n{log}");
    }
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));
    // On the host: the program's first and four of its burst, then the
    // package's, which names it.
    let notes = host_notes.lock().unwrap().clone();
    assert_eq!(notes.len(), 7, "{notes:?}");
    assert_eq!(notes[0], ("Warpine".into(), "Shell test".into(), "from a program".into(), None));
    assert!(notes[1..5].iter().all(|n| n.1 == "Burst"), "{notes:?}");
    // The package's with its icon (ADR-0171 addendum): its manifest's
    // utilities-terminal at 32 pels.
    assert_eq!(notes[5], ("Warpine".into(), "org.warpine.tests.shell: Shell test".into(), "from a package".into(),
                          Some((32, 32, 32 * 32 * 4))));
    // Its NotifyEx with actions (ADR-0171 addendum), shown as Notify's.
    assert_eq!(notes[6], ("Warpine".into(), "org.warpine.tests.shell: Actions".into(), "choose one".into(),
                          Some((32, 32, 32 * 32 * 4))));
    // The package's program object holds the file types its manifest
    // claims (ADR-0165 addendum), saved in the user profile.
    let profile = std::fs::read(home.join("warpine/drive_c/OS2/OS2.INI")).unwrap_or_default();
    for want in [&b"*.SHTEST"[..], b"Shell Test Data"] {
        assert!(profile.windows(want.len()).any(|w| w == want), "{} missing from the profile", String::from_utf8_lossy(want));
    }

    // The user's choice of the program that opens a package's file
    // (ADR-0167 addendum 2026-12-16): a shell under a script, the package
    // asking it; the Shell's window lists both packages' programs, and the
    // script's keys pick the second. Which one that is follows the folder's
    // order, so the program the Shell's log names must be the one that
    // noted the file in its own data folder.
    for d in [&data, &data2] { let _ = std::fs::remove_file(d.join("OPENED.D.SHTEST")); }
    let script = dir.path().join("choose.script");
    std::fs::write(&script, "9000 key Down\n9500 key Enter\n").unwrap();
    let mut shell = Stop(run_at(&shell_exe, None).env("WARPINE_GUI_SCRIPT", &script).stdout(Stdio::piped()).spawn().expect("the shell, scripted"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving"), "{first}");
    let out = run_at(&apps.join("Shell.wap"), Some("buschoose")).output().expect("ChooseOpener from the package");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 3/3"), "buschoose:\n{text}");
    let chosen = (0..200).find_map(|_| {
        let found = [&data, &data2].iter().position(|d| d.join("OPENED.D.SHTEST").exists());
        if found.is_none() { std::thread::sleep(std::time::Duration::from_millis(100)); }
        found
    });
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"));
    let mut log = String::new();
    std::io::Read::read_to_string(&mut lines, &mut log).expect("the shell's log");
    assert!(log.contains("bus chooser for C:\\DOCS\\D.SHTEST for org.warpine.tests.shell: 2 programs: ")
            && log.contains("OTHER\\B.SHTEST refused to org.warpine.tests.shell"), "{log}");
    // The second listed, picked by the script's Down and Enter.
    let id = ["<WARPINE_WAP_org.warpine.tests.shell>", "<WARPINE_WAP_org.warpine.tests.shell2>"];
    let listed = log.lines().find_map(|l| l.split_once("for org.warpine.tests.shell: 2 programs: ").map(|(_, ids)| ids.to_string()))
        .unwrap_or_default();
    let second = listed.split(' ').nth(1).and_then(|s| id.iter().position(|i| *i == s));
    assert!(second.is_some() && log.contains(&format!("chooser opened C:\\DOCS\\D.SHTEST with {} for org.warpine.tests.shell -> 1",
                                                       id[second.unwrap()])), "the second program was chosen: {listed}\n{log}");
    assert_eq!(chosen, second, "and it noted the file in its own data folder\n{log}");
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));

    // The file portal (ADR-0211 decision 3): the package's file dialog is
    // the Shell's, outside the package; the script checks "Keep" and
    // accepts the file the dialog starts at, one outside the package's
    // grants, which the package then opens, reads and writes through its
    // first process, and a later run opens as a grant of its own. It needs
    // that first process outside the package's namespaces. The state
    // directory is one of its own here: the test's other one holds drive
    // C, which a package's process would then reach whole.
    std::fs::write(drive_c.join("OTHER/B.TXT"), "b").unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    let run_at = |program: &std::path::Path, arg: Option<&str>| {
        let mut c = run_at(program, arg);
        c.env("XDG_STATE_HOME", &state).env("WARPINE_NAMESPACES", "on");
        c
    };
    let script = dir.path().join("file.script");
    std::fs::write(&script, "8500 key alt+k\n9000 key Enter\n").unwrap();
    let mut shell = Stop(run_at(&shell_exe, None).env("WARPINE_GUI_SCRIPT", &script).stdout(Stdio::piped()).spawn().expect("the shell, scripted"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving"), "{first}");
    let out = run_at(&apps.join("Shell.wap"), Some("busfile")).output().expect("the file dialog from the package");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"));
    let mut log = String::new();
    std::io::Read::read_to_string(&mut lines, &mut log).expect("the shell's log");
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));
    if errors.contains("namespaces") && !text.contains("done") {
        assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required:\n{errors}");
        eprintln!("skipping the file portal: no namespaces here");
    } else {
        assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 9/9"), "busfile:\n{text}\n{errors}\n{log}");
        assert!(log.contains("bus choose file for org.warpine.tests.shell: org.warpine.tests.shell: Pick a file")
                && log.contains("bus choose file for org.warpine.tests.shell: C:\\OTHER\\B.SHTEST (kept) -> 0"), "{log}");
        assert_eq!(std::fs::read_to_string(drive_c.join("OTHER/B.SHTEST")).unwrap(), "x+", "written through the portal");
        // The store: outside drive C, the user's alone.
        let store = state.join("warpine-package-grants/org.warpine.tests.shell");
        assert_eq!(std::fs::read_to_string(&store).expect("the package's grants"),
                   "warpine-grants 1\nsigner unsigned\nkeep rw C:\\OTHER\\B.SHTEST\n");
        // A later run, no Shell running: the kept file is its grant.
        std::fs::write(drive_c.join("OTHER/B.SHTEST"), "x").unwrap();
        let out = run_at(&apps.join("Shell.wap"), Some("busfilekept")).output().expect("the kept file");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 5/5"), "busfilekept:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
    }

    // Dangerous grants (ADR-0211 decision 5): a package that serves the
    // network is not started until the user allowed it. Headless, it is
    // refused with the command's name; with the Shell, the user is asked
    // once (the script clicks Yes) and the answer kept; the command
    // allows it too.
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.danger\"\nname = \"Danger Test\"\nversion = \"1\"\nprogram = \"TEST.EXE\"\n\
                                    [permissions]\nnetwork = \"server\"\n").unwrap();
    let danger = dir.path().join("danger.wap");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&danger).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let verified = Command::new(env!("CARGO_BIN_EXE_wap")).arg("verify").arg(&danger).output().expect("wap verify");
    assert!(String::from_utf8_lossy(&verified.stdout).contains("dangerous:   network server: it may accept connections from the network"),
            "{}", String::from_utf8_lossy(&verified.stdout));
    let noted = home.join("warpine/drive_c/WARPINE/DATA/org.warpine.tests.danger/OPENED.X.SHTEST");
    let store = state.join("warpine-package-grants/org.warpine.tests.danger");
    let out = run_at(&danger, Some("X.SHTEST")).output().expect("the dangerous package, headless");
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && !noted.exists()
            && errors.contains("its dangerous grants (network server) are not allowed yet")
            && errors.contains("`warpine --allow-grants org.warpine.tests.danger` allows them"), "refused headless:\n{errors}");
    let script = dir.path().join("danger.script");
    // Yes, the box's first button (No is its default), on the 1024 x 768 desktop.
    std::fs::write(&script, "9000 click 467 447\n").unwrap();
    let mut shell = Stop(run_at(&shell_exe, None).env("WARPINE_GUI_SCRIPT", &script).stdout(Stdio::piped()).spawn().expect("the shell, scripted"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving"), "{first}");
    let out = run_at(&danger, Some("X.SHTEST")).env_remove("WARPINE_HEADLESS").output().expect("the dangerous package, asked");
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"), "the Shell still asks:\n{errors}");
    let mut log = String::new();
    std::io::Read::read_to_string(&mut lines, &mut log).expect("the shell's log");
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));
    assert!(log.contains("bus confirm grants of org.warpine.tests.danger -> yes") && noted.exists(), "asked and started:\n{log}\n{errors}");
    assert!(std::fs::read_to_string(&store).unwrap_or_default().contains("allowed network server\n"), "the answer is kept");
    // Asked once: the next start, headless, runs.
    std::fs::remove_file(&noted).unwrap();
    let out = run_at(&danger, Some("X.SHTEST")).output().expect("the dangerous package, allowed");
    assert!(noted.exists(), "allowed already:\n{}", String::from_utf8_lossy(&out.stderr));
    // And by the command, by the package's file.
    std::fs::remove_file(&noted).unwrap();
    std::fs::remove_file(&store).unwrap();
    let out = Command::new(warpine()).arg("--allow-grants").arg(&danger)
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).output().expect("warpine --allow-grants");
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("org.warpine.tests.danger: it may accept connections from the network"),
            "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let out = run_at(&danger, Some("X.SHTEST")).output().expect("the dangerous package, allowed by the command");
    assert!(noted.exists(), "allowed by the command:\n{}", String::from_utf8_lossy(&out.stderr));
    // Taken back by the command, by the package's ID (round ten K1): the
    // next start is refused again, and the Shell asks; the user's No (the
    // box's default, Enter) starts nothing and keeps nothing.
    std::fs::remove_file(&noted).unwrap();
    let out = Command::new(warpine()).arg("--forget-grants").arg("org.warpine.tests.danger")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).output().expect("warpine --forget-grants");
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("org.warpine.tests.danger: asked again before it may accept connections"),
            "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!std::fs::read_to_string(&store).unwrap_or_default().contains("allowed"), "the answer is gone");
    // A mistyped package file is no ID: refused, not taken back.
    let out = Command::new(warpine()).arg("--forget-grants").arg(dir.path().join("missing.wap"))
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).output().expect("warpine --forget-grants, mistyped");
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("not a package file"), "{out:?}");
    let out = run_at(&danger, Some("X.SHTEST")).output().expect("the dangerous package, taken back");
    assert!(!out.status.success() && !noted.exists()
            && String::from_utf8_lossy(&out.stderr).contains("are not allowed yet"), "refused again:\n{}", String::from_utf8_lossy(&out.stderr));
    std::fs::write(&script, "9000 key enter\n").unwrap();
    let mut shell = Stop(run_at(&shell_exe, None).env("WARPINE_GUI_SCRIPT", &script).stdout(Stdio::piped()).spawn().expect("the shell, scripted"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving"), "{first}");
    let out = run_at(&danger, Some("X.SHTEST")).env_remove("WARPINE_HEADLESS").output().expect("the dangerous package, answered No");
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    let refused = !out.status.success();
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"), "the Shell still asks:\n{errors}");
    let mut log = String::new();
    std::io::Read::read_to_string(&mut lines, &mut log).expect("the shell's log");
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));
    assert!(log.contains("bus confirm grants of org.warpine.tests.danger -> no") && refused && !noted.exists()
            && errors.contains("its dangerous grants (network server) were not allowed"), "asked, refused:\n{log}\n{errors}");
    assert!(!std::fs::read_to_string(&store).unwrap_or_default().contains("allowed"), "No is not kept");

    // NotifyEx in the Shell's own window (round eight S6): no host asked,
    // the package's notification shows its actions as buttons; the script
    // presses the first (the window sits at the 1024 x 768 desktop's bottom
    // right, its buttons along its bottom from its left), which the caller
    // alone hears as that action, then as dismissed (2).
    let script = dir.path().join("action.script");
    let clicks: String = (0..60).map(|i| format!("{} click 750 742\n", 2000 + i * 500)).collect();
    std::fs::write(&script, clicks).unwrap();
    let mut shell = Stop(run_at(&shell_exe, None).env("WARPINE_GUI_SCRIPT", &script).env("WARPINE_NOTIFICATIONS", "desktop")
        .stdout(Stdio::piped()).spawn().expect("the shell, scripted"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving"), "{first}");
    let out = run_at(&apps.join("Shell.wap"), Some("busaction")).env("WARPINE_NOTIFICATIONS", "desktop").output()
        .expect("NotifyEx from the package");
    let text = String::from_utf8_lossy(&out.stdout);
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"));
    let mut log = String::new();
    std::io::Read::read_to_string(&mut lines, &mut log).expect("the shell's log");
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 8/8"), "busaction:\n{text}\n{log}");
    for want in ["on Warpine's desktop", "notification 1 action open to :", "notification 1 closed (2) to :"] {
        assert!(log.contains(want), "{want:?} missing from the shell's log:\n{log}");
    }
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));
    // Its title bar's close box: dismissed, and the Shell goes on (the
    // default WM_CLOSE would have posted it WM_QUIT).
    let clicks: String = (0..60).map(|i| format!("{} click 1005 642\n", 2000 + i * 500)).collect();
    std::fs::write(&script, clicks).unwrap();
    let mut shell = Stop(run_at(&shell_exe, None).env("WARPINE_GUI_SCRIPT", &script).env("WARPINE_NOTIFICATIONS", "desktop")
        .stdout(Stdio::piped()).spawn().expect("the shell, scripted"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving"), "{first}");
    let out = run_at(&apps.join("Shell.wap"), Some("busclose")).env("WARPINE_NOTIFICATIONS", "desktop").output()
        .expect("NotifyEx from the package");
    let text = String::from_utf8_lossy(&out.stdout);
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"), "the Shell ended early");
    let mut log = String::new();
    std::io::Read::read_to_string(&mut lines, &mut log).expect("the shell's log");
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 3/3"), "busclose:\n{text}\n{log}");
    assert!(log.contains("notification 1 closed (2) to :") && !log.contains("notification 1 action"), "{log}");
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));

    // The application and the package uninstalled: the next shell's start
    // removes their program objects, and makes no other; the package's two
    // shadows it left (<TWO>, <OBJECT1>) go too (ADR-0170 step 4).
    let owned = b"<PKG_org.warpine.tests.shell_";
    let profile = std::fs::read(home.join("warpine/drive_c/OS2/OS2.INI")).unwrap_or_default();
    assert!(profile.windows(owned.len()).any(|w| w == owned), "the package's objects are in the profile");
    std::fs::remove_dir_all(&app).unwrap();
    std::fs::remove_file(apps.join("Shell.wap")).unwrap();
    std::fs::remove_file(apps.join("Shell2.wap")).unwrap();
    let mut shell = Stop(run_at(&shell_exe, None).stdout(Stdio::piped()).spawn().expect("start the shell again"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("0 applications, 0 packages, 5 removed"), "{first}");
    let out = run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"));
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));
    let profile = std::fs::read(home.join("warpine/drive_c/OS2/OS2.INI")).unwrap_or_default();
    assert!(!profile.windows(22).any(|w| w == b"<WARPINE_APP_TEXTEDIT>"), "the object's ID is gone from the profile");
    assert!(!profile.windows(13).any(|w| w == b"<WARPINE_WAP_"), "the package's too");
    assert!(!profile.windows(owned.len()).any(|w| w == owned), "and the objects it made, with their owners' records");

    // Started on demand (ADR-0162 addendum): installed in C:\WARPINE\SHELL
    // with its class DLLs, no shell running, WinOpenObject starts one,
    // which outlives the program and WPSHELL /Q stops.
    let shell_dir = home.join("warpine/drive_c/WARPINE/SHELL");
    std::fs::create_dir_all(&shell_dir).unwrap();
    for (from, to) in shell_files {
        std::fs::copy(dir.path().join(from), shell_dir.join(to)).unwrap();
    }
    // The shell it starts, stopped whatever happens.
    struct StopShell<'a>(&'a dyn Fn() -> std::process::Output);
    impl Drop for StopShell<'_> { fn drop(&mut self) { let _ = (self.0)(); } }
    let stop = || run_at(&shell_exe, Some("/Q")).output().expect("stop the shell");
    let _stop = StopShell(&stop);
    let out = run("wps_shell_test.exe", Some("ondemand")).output().expect("run ondemand");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 4/4"), "ondemand:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&stop().stdout).contains("wpshell: stopped"), "the started shell outlived the program");
    // Started by a call to its bus services (ADR-0166, step 5).
    let out = run("wps_shell_test.exe", Some("bus")).output().expect("the bus services, no shell running");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 7/7"), "bus, activated:\n{text}");
    assert!(String::from_utf8_lossy(&stop().stdout).contains("wpshell: stopped"), "a bus call started the shell");

    // REXXUTIL's object functions in the built-in CMD.EXE (ADR-0084
    // addendum): the records without a shell, then SysOpenObject starts
    // one, as a program's WinOpenObject does, and it moves, copies and
    // shadows the object.
    std::fs::copy("samples/rexx_scripts/rexxwps.cmd", home.join("warpine/drive_c/REXXWPS.CMD")).unwrap();
    let out = Command::new("timeout").arg("60").arg(warpine()).args(["CMD.EXE", "/C", "REXXWPS.CMD"])
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
        .env("WARPINE_PIPE_DIR", home.join("pipes"))
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .env("WARPINE_DESKTOP", "local")
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .env_remove("WARPINE_VIO")
        .stdin(Stdio::null())
        .output().expect("run REXXWPS.CMD");
    let text = strip_ansi(&String::from_utf8_lossy(&out.stdout));
    assert!(!text.contains("FAIL") && text.contains("rexxwps: done 14/14"), "rexxwps:\n{text}");
    assert!(String::from_utf8_lossy(&stop().stdout).contains("wpshell: stopped"), "the script started a shell");

    // A broken shell installed (never serving its pipe): waited for once,
    // never started again while it runs (code review 2026-12-05). Its own
    // drive C and pipes.
    let home2 = dir.path().join("home2");
    std::fs::create_dir(&home2).unwrap();
    std::fs::set_permissions(&home2, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let drive_c = home2.join("warpine/drive_c");
    std::fs::create_dir_all(drive_c.join("WARPINE/SHELL")).unwrap();
    std::fs::copy(dir.path().join("wps_shell_test.exe"), drive_c.join("WARPINE/SHELL/WPSHELL.EXE")).unwrap();
    // The broken shell ends once the stop file exists, whatever happens;
    // it is waited for, so it never outlives the test (CI 2026-12-05: the
    // file written as the test ended was removed with its directory before
    // the shell saw it, and the shell ran on for a minute).
    struct StopFile(std::path::PathBuf, String);
    impl Drop for StopFile {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, b"stop");
            let running = || std::fs::read_dir("/proc").into_iter().flatten().filter_map(Result::ok).any(|e| {
                std::fs::read(e.path().join("cmdline")).is_ok_and(|c| String::from_utf8_lossy(&c).contains(&self.1))
            });
            let start = std::time::Instant::now();
            while running() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let stop_broken = StopFile(drive_c.join("FAKESHELL.STP"), drive_c.join("WARPINE/SHELL/WPSHELL.EXE").display().to_string());
    let out = Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join("wps_shell_test.exe")).arg("noserve")
        .env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home2).env("XDG_STATE_HOME", &home2).env("XDG_RUNTIME_DIR", &home2)
        .env("WARPINE_PIPE_DIR", home2.join("pipes"))
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error")
        .env("WARPINE_DESKTOP", "local")
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null())
        .output().expect("run noserve");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 4/4"), "noserve:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
    let log = std::fs::read_to_string(drive_c.join("FAKESHELL.LOG")).unwrap_or_default();
    assert_eq!(log.matches("started").count(), 1, "one broken shell started, not one per call:\n{log}");
    drop(stop_broken);

    // One session per login (ADR-0163): without WARPINE_PIPE_DIR, separate
    // Warpine processes of the user join one session, so a shell started
    // on its own is reached by another program; a private session does
    // not reach it.
    let home3 = dir.path().join("home3");
    std::fs::create_dir(&home3).unwrap();
    std::fs::set_permissions(&home3, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let login_shell = install_shell(&home3.join("warpine/drive_c"));
    let login = |exe: &str, arg: Option<&str>, private: bool| {
        let program = if exe == "wpshell.exe" { login_shell.clone() } else { dir.path().join(exe) };
        let mut c = Command::new("timeout");
        c.arg("30").arg(warpine()).arg(program).args(arg)
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", &home3).env("XDG_STATE_HOME", &home3).env("XDG_RUNTIME_DIR", &home3)
            .env_remove("WARPINE_PIPE_DIR")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .env("WARPINE_DESKTOP", "local")
            .env("SDL_VIDEODRIVER", "dummy")
            .env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null());
        if private { c.env("WARPINE_SESSION", "private"); } else { c.env_remove("WARPINE_SESSION"); }
        c
    };
    let mut shell = Stop(login("wpshell.exe", None, false).stdout(Stdio::piped()).spawn().expect("start a login session's shell"));
    let mut lines = std::io::BufReader::new(shell.0.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut lines, &mut first).expect("the shell's first line");
    assert!(first.contains("serving"), "{first}");
    let out = login("wpshell.exe", Some("/Q"), true).output().expect("a private session's WPSHELL /Q");
    assert!(String::from_utf8_lossy(&out.stdout).contains("no shell answered"), "a private session does not reach it");
    let out = login("wpshell.exe", Some("/Q"), false).output().expect("another program's WPSHELL /Q");
    assert!(String::from_utf8_lossy(&out.stdout).contains("wpshell: stopped"), "another program of the login session reaches it");
    assert_eq!(shell.0.wait().expect("the shell ends").code(), Some(0));
}

/// som_ir_test (ADR-0145): the SOM Interface Repository, built by GCC and
/// clang: zoo.idl written into zoo.ir by `somidl -s ir`, read with the
/// SDK's som.ir through `SET SOMIR=` in CONFIG.SYS by the SDK's Repository
/// classes (libsomir): lookups by id and name, contents with inherited
/// ones, descriptions, modifiers, constants, `somInterfaceRepository`,
/// `somLocateClassFile` reading the `dllname` modifier, and (som_ir_dyn,
/// without libsomir) the classes from SOMIR.DLL on the LIBPATH,
/// and a definition both files hold seen once.
#[test]
fn som_interface_repository_built_by_gcc_and_clang_runs() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping som_ir_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))];
        let out = Command::new("make").args(["-s", "-C", "samples/som_ir_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        // The repository files on drive C, listed by CONFIG.SYS.
        let drive_c = dir.path().join("warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        std::fs::copy(dir.path().join("som.ir"), drive_c.join("SOM.IR")).unwrap();
        std::fs::copy(dir.path().join("zoo.ir"), drive_c.join("ZOO.IR")).unwrap();
        std::fs::write(drive_c.join("CONFIG.SYS"), "SET SOMIR=C:\\SOM.IR;C:\\ZOO.IR\r\n").unwrap();
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("som_ir_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
        assert!(text.contains("som_ir_test: done 38/38"), "{compiler}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
        // Without libsomir: SOMIR.DLL on the LIBPATH.
        std::fs::copy(dir.path().join("dll/somir.dll"), drive_c.join("SOMIR.DLL")).unwrap();
        std::fs::write(drive_c.join("CONFIG.SYS"), "SET SOMIR=C:\\SOM.IR;C:\\ZOO.IR\r\nLIBPATH=C:\\\r\n").unwrap();
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("som_ir_dyn.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("som_ir_dyn: done 5/5"), "{compiler}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
        // Malformed files (the program writes them): modules holding each
        // other, or themselves (code review 2026-12-04); a file cut short
        // and one whose record count runs past its end (ADR-0191).
        std::fs::write(drive_c.join("CONFIG.SYS"), "SET SOMIR=C:\\LOOP.IR;C:\\SELF.IR;C:\\CUT.IR;C:\\JUNK.IR\r\n").unwrap();
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("som_ir_test.exe")).arg("loops")
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("som_ir_test: loops done 6/6"), "{compiler}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    }
}

/// file_thread_test (ADR-0168): one thread waits in DosRead on a host FIFO
/// in drive C, fed a byte only 3 s later, while the other creates, writes,
/// reads, queries and deletes a file, all before the byte comes: file I/O
/// runs without the drive manager's lock. GCC and clang.
#[test]
fn a_threads_slow_read_holds_up_no_other_file_call() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping file_thread_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/file_thread_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let drive_c = dir.path().join("warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        let fifo = drive_c.join("SLOW.FIF");
        assert!(Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
        // FIFOs whose other end never comes: a killed thread's wait on
        // them ends (ADR-0035 addendum).
        for name in ["IDLE.FIF", "DEAF.FIF"] {
            assert!(Command::new("mkfifo").arg(drive_c.join(name)).status().expect("mkfifo").success());
        }
        // The writer: opens when the program does, gives the byte 3 s on.
        let writer = std::thread::spawn(move || {
            let mut f = std::fs::OpenOptions::new().write(true).open(&fifo).expect("open the FIFO");
            std::thread::sleep(std::time::Duration::from_secs(3));
            std::io::Write::write_all(&mut f, b"x").expect("feed the FIFO");
        });
        let out = Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join("file_thread_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        writer.join().expect("the writer");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("file_thread_test: done 12/12"), "{compiler}:\n{text}");
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    }
}

/// wrp_aio_test (ADR-0185): asynchronous I/O through a completion queue —
/// two file reads at offsets, an anonymous pipe read completed by a later
/// write, a loopback receive and send — the queue's event semaphore waking
/// DosWaitMuxWaitSem, and a waiting read cancelled by closing its queue.
/// GCC and clang.
#[test]
fn asynchronous_io_completes_through_a_queue() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping wrp_aio_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/wrp_aio_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        std::fs::create_dir_all(dir.path().join("warpine/drive_c")).unwrap();
        let out = Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join("wrp_aio_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL") && text.contains("wrp_aio_test: done 29/29"), "{compiler}:\n{text}");
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    }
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
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("WARPINE_HEADLESS", "1")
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

/// som_bus_test (ADR-0166, step 3): an IDL interface over the bus through
/// the proxies and skeleton `somidl -s bus` writes, from GCC and clang: a
/// service object in a second process, a long, a struct with a string
/// and a sequence, a struct result, an enum, an exception, a `nobus`
/// method, arguments of the wrong type, and a signal into an object of
/// the caller's; then all of it again in C++ (`somidl -s xbus`).
#[test]
fn som_interfaces_cross_the_bus_through_somidl_bindings() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping som_bus_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))];
        let out = Command::new("make").args(["-s", "-C", "samples/som_bus_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        // The C program, then the same in C++ (`somidl -s xbus`: the
        // skeleton calling member functions, the proxy class).
        for exe in ["som_bus_test", "som_bus_cxx"] {
            let out = Command::new("timeout").arg("60").arg(warpine()).arg(dir.path().join(format!("{exe}.exe")))
                .env("WARPINE_HEADLESS", "1")
                .env("XDG_DATA_HOME", dir.path())
                .env("XDG_STATE_HOME", dir.path())
                .env("XDG_RUNTIME_DIR", dir.path())
                .envs(PINNED_ENV.iter().copied())
                .env("RUST_LOG", "error")
                .stdin(Stdio::null())
                .output().expect("run warpine");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!text.contains("FAIL"), "{compiler} {exe}:\n{text}");
            assert!(text.contains(&format!("{exe}: done 13/13")), "{compiler} {exe}:\n{text}");
            assert_eq!(out.status.code(), Some(0), "{compiler} {exe}:\n{text}");
        }
    }
}

/// som_idl_test (ADR-0122): classes declared in SOM IDL, bound by somidl's
/// C emitters, built by GCC and clang: instance data, a derived class, an
/// override calling its parent's, out arguments, versions, and
/// initializers and destructors in Warpine's protocol; stage S3's two
/// parents, directinitclasses, an init method and copy / assign; stage
/// S4's exceptions in the Environment, a union and an any; and Open Watcom's
/// hello and animals (metaclasses, attributes, sequences, module-scoped
/// names), their C sources unchanged.
#[test]
fn som_idl_classes_built_by_gcc_and_clang_run() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) {
            eprintln!("skipping som_idl_test with {compiler}: not installed");
            continue;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))];
        let out = Command::new("make").args(["-s", "-C", "samples/som_idl_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("som_idl_test.exe"))
            .env("WARPINE_HEADLESS", "1")
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
        assert!(text.contains("som_idl_test: done 73/73"), "{compiler}:\n{text}");
        assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
        // Open Watcom's hello and animals, their sources unchanged, from
        // generated bindings (built when Open Watcom's tree is there).
        for (exe, want) in [("ow_hello.exe", "Hello, World from SOM (C version)"),
                            ("ow_hellocpp.exe", "Hello, World from SOM (C++ version)"),
                            ("ow_animals.exe", "Its breed is French Poodle and its color is black.\n\nThe animal named Lassie"),
                            ("ow_animals.exe", "Total animal population is currently 9.")] {
            let path = dir.path().join(exe);
            if !path.exists() { continue; }
            let out = Command::new("timeout").arg("30").arg(warpine()).arg(&path)
                .env("WARPINE_HEADLESS", "1")
                .env("XDG_DATA_HOME", dir.path())
                .env("XDG_STATE_HOME", dir.path())
                .env("XDG_RUNTIME_DIR", dir.path())
                .envs(PINNED_ENV.iter().copied())
                .env("RUST_LOG", "error")
                .stdin(Stdio::null())
                .output().expect("run warpine");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains(want), "{compiler} {exe}:\n{text}");
            assert_eq!(out.status.code(), Some(0), "{compiler} {exe}:\n{text}");
        }
    }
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
    let mut child = Command::new(warpine())
        .arg(sample_path(sample))
        .args(args)
        .env_remove("WARPINE_COMPOSITOR")
        .env_remove("WARPINE_DESKTOP")
        .env("XDG_DATA_HOME", data_home.path())
        .env("XDG_STATE_HOME", data_home.path())
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", data_home.path())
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

/// Run the built-in CMD.EXE on a pseudo-terminal (VIO programs get a display
/// only when stdout is a terminal; `script` from util-linux provides one)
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
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", dir.path())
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

/// Fewest light-grey pels that mean text is on the screen: the shell's
/// prompt and one `ver` line give about 900; a blank screen none.
const MIN_TEXT_PELS: usize = 500;

/// Pels of CGA light grey, the colour of the shell's text.
fn light_grey_pels(rgb: &[u8]) -> usize {
    const LIGHT_GREY: [u8; 3] = [0xAA, 0xAA, 0xAA];
    rgb.chunks(3).filter(|p| *p == LIGHT_GREY).count()
}

/// Run samples/mou_test under a pseudo-terminal (a VIO program gets a
/// display only when stdout is a terminal), windowed or with `WARPINE_VIO`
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
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", dir.path())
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

/// MOUCALLS full screen: the 640 × 400 text window maps the pointer to cells.
#[test]
fn mouse_events_reach_a_full_screen_vio_program() {
    let Some(out) = run_mou_session(Some("fullscreen"), (0, 0)) else { return };
    assert_mou_results(&out);
}

/// WARPINE_VIO=fullscreen: the separate text window replays the GUI script —
/// `ver` typed and Enter — and `dump` writes its 640×400 frame.
#[test]
fn text_mode_window_replays_a_gui_script_and_dumps_the_screen() {
    let Some((w, h, rgb)) = run_cmd_session(Some("fullscreen")) else { return };
    assert_eq!((w, h), (640, 400), "80×25 cells of 8×16 pels");
    let lit = light_grey_pels(&rgb);
    assert!(lit > MIN_TEXT_PELS, "only {lit} light-grey pels: no text on the screen");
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

/// Alt+Home switches a running VIO program from its PM window to full
/// screen (the dump is the 640×400 text screen) and back to the desktop;
/// the program and its screen carry on across both switches, and keys typed
/// full screen reach it.
#[test]
fn alt_home_switches_a_vio_program_between_window_and_full_screen() {
    // On a desktop of its own: on the session's, the desktop server plays
    // the window's part of a GUI script and the full-screen display its
    // own (round eight C1).
    let Some(frames) = run_vio_script_env("CMD.EXE", None, &[("WARPINE_DESKTOP", "local")], &["window", "full", "back"], |d| format!(
        "1500 text ver\n1700 key enter\n2800 dump {}\n3000 key alt+home\n\
         4000 text ver\n4200 key enter\n5000 dump {}\n5500 key alt+home\n6500 dump {}\n6600 quit\n",
        d[0].display(), d[1].display(), d[2].display())) else { return };
    let [(ww, wh, window), (fw, fh, full), (bw, bh, back)] = &frames[..] else { unreachable!() };
    assert!((*ww, *wh) != (640, 400), "starts in a window on the desktop");
    assert_eq!((*fw, *fh), (640, 400), "full screen: the 80×25 text screen");
    assert_eq!((*bw, *bh), (*ww, *wh), "back on the desktop");
    let (before, full_lit, after) = (light_grey_pels(window), light_grey_pels(full), light_grey_pels(back));
    assert!(before > MIN_TEXT_PELS, "only {before} light-grey pels in the window");
    // `ver` typed full screen adds its output to what was there.
    assert!(full_lit > before, "full screen shows the screen and the new output: {full_lit} <= {before}");
    assert!(after >= full_lit, "the window shows the same screen again: {after} < {full_lit}");
    const PURPLE: [u8; 3] = [0x40, 0x00, 0x80];
    let title = back.chunks(3).filter(|p| *p == PURPLE).count();
    assert!(title > 1000, "only {title} purple pels: the VIO window is not active again");
}

/// WARPINE_VIO=fullscreen starts full screen; Alt+Home then opens the PM
/// desktop with the program's screen in a window, and switches back. On a
/// desktop of its own, as the server would play the script's window part
/// (round eight C1, recorded in the TODOs).
#[test]
fn alt_home_from_full_screen_opens_the_pm_window() {
    let Some(frames) = run_vio_script_env("CMD.EXE", Some("fullscreen"), &[("WARPINE_DESKTOP", "local")], &["full", "window", "again"], |d| format!(
        "1500 text ver\n1700 key enter\n2800 dump {}\n3000 key alt+home\n4000 dump {}\n\
         4200 key alt+home\n5200 dump {}\n5300 quit\n",
        d[0].display(), d[1].display(), d[2].display())) else { return };
    let sizes: Vec<_> = frames.iter().map(|(w, h, _)| (*w, *h)).collect();
    assert_eq!(sizes[0], (640, 400), "starts full screen");
    assert!(sizes[1] != (640, 400), "then the desktop");
    assert_eq!(sizes[2], (640, 400), "full screen again");
    let lit: Vec<_> = frames.iter().map(|(_, _, rgb)| light_grey_pels(rgb)).collect();
    assert!(lit.iter().all(|&n| n > MIN_TEXT_PELS), "the screen is shown every time: {lit:?}");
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
        // Named-pipe and thread-session directories go there too, never
        // into the user's own runtime directory.
        .env("XDG_RUNTIME_DIR", dir.path())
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
/// second cell on (the first pels of the first cell are the frame's edge).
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

/// A WE program opens in a VIO window as a 32-bit text program does
/// (ADR-0180 addendum, part 12): its console's DosWrite shows there and its
/// DosRead takes the window's keys — a prompt, a line typed, the answer.
#[test]
fn a_we_program_reads_and_writes_in_a_vio_window() {
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_script || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("warpine/drive_c")).unwrap();
    let exe = build_we_program(dir.path(), "window", "ULONG DosRead(ULONG hf, void *buf, ULONG cb, ULONG *got); \
        ULONG DosSleep(ULONG ms); \
        void _start(void) { char line[64]; ULONG len = 0, got; say(\"Name? \"); \
            while (len < sizeof line && DosRead(0, line + len, 1, &got) == 0 && got == 1 && line[len] != '\\r' && line[len] != '\\n') len++; \
            say(\"\\r\\nHello from WE, \"); DosWrite(1, line, len, &got); say(\"!\\r\\n\"); DosSleep(1500); DosExit(1, 0); }");
    let shots: Vec<_> = (0..2).map(|i| dir.path().join(format!("screen{i}.ppm"))).collect();
    let session = dir.path().join("session.script");
    std::fs::write(&session, format!("1400 dump {}\n1500 text WEwin\n1600 key enter\n2200 dump {}\n2300 quit\n",
                                     shots[0].display(), shots[1].display())).unwrap();
    let status = Command::new("script")
        .args(["-qec", &format!("timeout 40 {} {}", warpine(), exe.display())])
        .arg("/dev/null")
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
        .env("WARPINE_GUI_SCRIPT", &session)
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .env_remove("WARPINE_VIO").env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_DESKTOP")
        .env_remove("WARPINE_DESKTOP_W").env_remove("WARPINE_DESKTOP_H").env_remove("WARPINE_HEADLESS")
        .stdout(Stdio::null())
        .status().expect("run script");
    assert_session_closed(status, "the WE program");
    let shots: Vec<_> = shots.iter().map(|p| parse_ppm(&std::fs::read(p).unwrap_or_else(|e| panic!("no screen dump {}: {e}", p.display())))).collect();
    // The prompt alone on row 0; then the line typed beside it and the
    // answer on row 2.
    let (prompt, typed) = (lit_in_cell_row(&shots[0], 0), lit_in_cell_row(&shots[1], 0));
    assert!(prompt > 20, "the prompt in the window: {prompt}");
    assert!(typed > prompt + 20, "the line typed echoed beside it: {typed} vs {prompt}");
    assert!(lit_in_cell_row(&shots[1], 2) > 2 * prompt, "the answer on row 2");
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
    3100 key left\n\
    3200 key down\n\
    3400 key esc\n\
    3500 key esc\n\
    3600 key f10\n\
    3700 key left\n\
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
/// left in C:\SPOOL, read back by the program.
#[test]
fn pm_printing_makes_a_pdf_in_the_spool_folder() {
    let sample = "samples/pm_print_test/pm_print_test.exe";
    if !can_run(sample) { return; }
    let (out, code) = run_sample_env(sample, 30, &[("WARPINE_DESKTOP", "local"), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")]);
    assert!(!out.contains("FAIL") && out.contains("pm_print_test: done 20/20"), "{out}");
    assert_eq!(code, 0, "{out}");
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
/// itself and the current directory's ancestors; a case change renames.
#[test]
fn fs_ops_test_dos_move_refusals() {
    assert_sample_checks_pass("samples/fs_ops_test/fs_ops_test.exe", "fs_ops_test", 6);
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
    1200 key pageup\n\
    1400 key end\n\
    1600 click 248 329\n\
    1900 click 80 329\n\
    2300 drag 484 233 434 283\n";

#[test]
fn gui_pm_circslider_test_turns_its_dials() {
    let steps = format!("{CIRCSLIDER_STEPS}2900 key alt+f4\n5000 quit\n");
    assert_scripted_checks_pass("samples/pm_circslider_test/pm_circslider_test.exe", "pm_circslider_test", 31, &steps);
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
    "1000 key f10\n1200 key left\n1400 key down\n1600 key down\n1800 key right\n2000 key down\n2600 dump {dump}\n2700 quit\n";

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

/// Round nine follow-ups: pm_profile_test built as a WE program (`make we`)
/// passes the same checks, the 1.x program list's queries writing their
/// PROGDETAILS / PROGTITLE with the strings after them at its width.
#[test]
fn gui_pm_profile_test_runs_as_a_we_program() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", dir.path().join("sdk").display()),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/pm_profile_test", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make we ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let script = dir.path().join("session.script");
    std::fs::write(&script, "5000 quit\n").unwrap();
    let exe = dir.path().join("pm_profile_test_we.exe");
    let out = run_gui_script_args(exe.to_str().unwrap(), &[], &script, true, &[]);
    let failed: Vec<&str> = out.lines().filter(|l| l.starts_with("pm_profile_test: ") && l.contains("FAIL")).collect();
    assert!(failed.is_empty(), "{failed:#?}\n{out}");
    for line in ["PrfQueryDefinition -> its size: ok", "-> the desktop lists the program by its title: ok"] {
        assert!(out.contains(line), "{line}:\n{out}");
    }
    assert!(out.contains("pm_profile_test: done 110/110"), "{out}");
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
    assert!(out.contains("pm_dlgres_test: DosLoadModule DLGRES: FAIL got 193 want 0"), "{out}");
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
    assert_scripted_checks_pass("samples/pm_hidpi_test/pm_hidpi_test.exe", "pm_hidpi_test", 12,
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
    assert_scripted_checks_pass_env("samples/pm_help_test/pm_help_test.exe", "pm_help_test", 22, "8000 quit\n", &[]);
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
    assert_scripted_checks_pass("samples/pm_mle_test/pm_mle_test.exe", "pm_mle_test", 57,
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
        std::thread::sleep(Duration::from_millis(100));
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
    // SAFETY: kill(2) on processes this test started.
    unsafe {
        assert_eq!(libc::kill(program, libc::SIGSTOP), 0);
        assert_eq!(libc::kill(server, libc::SIGTERM), 0);
    }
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

/// A desktop server that dies (ADR-0151 addendum) ends the session's PM
/// programs: pm_bitmap_test runs until closed; its server is killed; the
/// program ends within seconds with exit code 1 and says why on stderr.
#[test]
fn gui_a_killed_desktop_server_ends_its_programs() {
    let sample = "samples/pm_bitmap_test/pm_bitmap_test.exe";
    if !kvm_available() || !sample_exists(sample) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(warpine()).arg(sample_path(sample))
        .env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_DESKTOP").env_remove("WARPINE_HEADLESS")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("run warpine");
    let server = session_server_pid(dir.path());
    std::thread::sleep(Duration::from_secs(2));
    // SAFETY: kill(2) on the server this test's program started.
    assert_eq!(unsafe { libc::kill(server, libc::SIGKILL) }, 0);
    let killed = std::time::Instant::now();
    while child.try_wait().expect("try_wait").is_none() {
        if killed.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            panic!("the program outlived its desktop server");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().expect("output");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr:\n{err}");
    assert!(err.contains("the desktop server has ended"), "stderr:\n{err}");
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
    assert_scripted_checks_pass("samples/pm_mle_scroll_test/pm_mle_scroll_test.exe", "pm_mle_scroll_test", 24,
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

/// ea_test: extended attributes set by handle (DosSetFileInfo level 2),
/// sizes at level 2, level 3 queries by handle and by path that never write
/// past the FEA2LIST's cbList, DosEnumAttribute by handle and by path,
/// DosOpen's EAOP2 on a new file, DosFindFirst's cbList, and a file moved
/// while open still reached by handle.
#[test]
fn test_extended_attributes_by_handle_and_path() {
    const SAMPLE: &str = "samples/ea_test/ea_test.exe";
    if !kvm_available() || !sample_exists(SAMPLE) { return; }
    let (out, code) = run_sample(SAMPLE, 60);
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("ea_test: done 45/45"), "{out}");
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
    assert_eq!(std::fs::read_dir(run.path()).unwrap().count(), 0);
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
                                98, "20000 quit\n");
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
    assert_scripted_checks_pass("samples/pm_xproc_test/pm_xproc_test.exe", "pm_xproc_test", 69, "20000 quit\n");
}

/// pm_xcountry_test (round nine S6): WrpSetSessionCountry changes the
/// session's country. The caller's DosQueryCtryInfo gives it at once, with
/// its formats; a running program's within a few of its messages, through
/// the desktop server; and a program started afterwards gets it from the
/// server when it connects. A country of 0 or past 999 is refused. No
/// input: the script only ends a stuck run.
#[test]
fn gui_pm_xcountry_test_running_programs_follow_the_sessions_country() {
    assert_scripted_checks_pass("samples/pm_xcountry_test/pm_xcountry_test.exe", "pm_xcountry_test", 12, "20000 quit\n");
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
/// posted DM_DROPHELP with a DRAGINFO it can still read.
#[test]
fn gui_pm_xdrag_test_drags_between_programs() {
    assert_scripted_checks_pass("samples/pm_xdrag_test/pm_xdrag_test.exe", "pm_xdrag_test", 32,
                                "7000 rdrag 190 290 650 290 2000\n11000 rdrag 190 290 650 290 2000\n\
                                 12800 dragkey f1\n25000 quit\n");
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
    let vars = [format!("CC={compiler}"), format!("OS2_BUILD={}", build.path().join("sdk").display()),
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
                                 12800 dragkey f1\n25000 quit\n").unwrap();
        let exe = dir.join(parent);
        let data_home = home.path().to_str().unwrap();
        let out = run_gui_script_args(exe.to_str().unwrap(), &[child], &script, true, &[("XDG_DATA_HOME", data_home)]);
        let failed: Vec<&str> = out.lines().filter(|l| l.starts_with("pm_xdrag_test: ") && l.contains("FAIL")).collect();
        assert!(failed.is_empty(), "{parent} with {child}: {failed:#?}\n{out}");
        assert!(out.contains("pm_xdrag_test: done 32/32"), "{parent} with {child}:\n{out}");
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
        4200 click 40 631\n\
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
    let steps = format!("{NOTEBOOK_DLG_STEPS}3100 click 160 439\n3400 key home\n3600 key tab\n\
                         3800 text abc\n4000 key tab\n4300 key enter\n6000 quit\n");
    assert_scripted_checks_pass("samples/pm_notebook_dlg_test/pm_notebook_dlg_test.exe", "pm_notebook_dlg_test", 35, &steps);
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
    assert_scripted_checks_pass("samples/pm_cnrdetail_test/pm_cnrdetail_test.exe", "pm_cnrdetail_test", 28, &steps);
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
    assert_scripted_checks_pass("samples/pm_cnrgrid_test/pm_cnrgrid_test.exe", "pm_cnrgrid_test", 37, &steps);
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
    assert_scripted_checks_pass("samples/pm_subclass_test/pm_subclass_test.exe", "pm_subclass_test", 81, &steps);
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
    assert_scripted_checks_pass("samples/pm_drag_test/pm_drag_test.exe", "pm_drag_test", 50, &steps);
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
/// with fPointer FALSE). `{c}` is drive C's host directory.
const DROPFILES_STEPS: &str = "\
    1000 drop 352 467 {c}/DROPME.TXT\n\
    1300 drop 352 467 /etc\n\
    1600 drop 152 467 {c}/DROPME.TXT\n\
    2000 ctrl+rdrag 152 467 352 467\n\
    2600 rclick 170 340\n\
    2900 rdrag 150 340 200 335\n\
    3300 key alt+f8\n";

/// Run pm_dropfiles_test's session with drive C holding DROPME.TXT, with
/// extra environment `env`.
fn run_dropfiles_session(env: &[(&str, &str)]) {
    let home = tempfile::tempdir().expect("tempdir");
    let drive_c = home.path().join("warpine").join("drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::write(drive_c.join("DROPME.TXT"), "dropped!").unwrap();
    let steps = DROPFILES_STEPS.replace("{c}", drive_c.to_str().unwrap());
    let steps = format!("{steps}3700 key alt+f4\n5700 quit\n");
    let mut env = env.to_vec();
    env.push(("XDG_DATA_HOME", home.path().to_str().unwrap()));
    assert_scripted_checks_pass_env("samples/pm_dropfiles_test/pm_dropfiles_test.exe", "pm_dropfiles_test", 62,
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
    assert_sample_checks_pass("samples/pm_msg_hook_test/pm_msg_hook_test.exe", "pm_msg_hook_test", 94);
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
/// sample (WM_DRAWITEM) and writes flStyleMask back; the spooler reports no queues or printers, SplQm* / DevOpenDC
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

/// The Shell's Color Palette (ADR-0208) beside pm_background_test, two
/// programs on the session's desktop: the script drags a swatch onto the
/// sample's window and applies another by the keyboard (Apply to...);
/// the next run of the sample, alone, shows the last choice again, kept for
/// the program in the user profile: given back at the frame's first show,
/// over the colour the sample sets itself after making it.
#[test]
fn gui_the_color_palette_colours_another_programs_window_and_keeps_it() {
    const SAMPLE: &str = "samples/pm_background_test/pm_background_test.exe";
    if !can_run(SAMPLE) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let first = home.join("first.ppm");
    let again = home.join("again.ppm");
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("{PALETTE_STEPS}12000 dump {}\n", first.display())).unwrap();
    let start = |program: &std::path::Path, args: &[&str], script: Option<&Path>| {
        let mut c = Command::new(warpine());
        c.arg(program).args(args)
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        match script { Some(s) => { c.env("WARPINE_GUI_SCRIPT", s); } None => { c.env_remove("WARPINE_GUI_SCRIPT"); } }
        // A group of its own, ended whole below.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    };
    let mut shell = start(&shell_dir.join("WPSHELL.EXE"), &["/COLORPALETTE"], Some(&script)).spawn().expect("start the shell");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let serving = lines.next().and_then(Result::ok).unwrap_or_default();
    let mut program = start(Path::new(&sample_path(SAMPLE)), &["/STAY"], None).spawn().expect("start the sample");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !first.exists() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(200)); }
    std::thread::sleep(Duration::from_millis(500));
    for p in [&shell, &program] {
        // SAFETY: killpg(2) on a process group this test made (its other
        // members: the desktop server, the bus).
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    }
    let _ = (shell.wait(), program.wait());
    assert!(serving.contains("wpshell: serving"), "the shell's first line: {serving}");
    let shot = parse_ppm(&std::fs::read(&first).expect("the first dump"));
    let count_in = |d: &(usize, usize, Vec<u8>), x0: usize, x1: usize, y0: usize, rgb: u32|
        (y0..d.1).flat_map(|y| (x0..x1.min(d.0)).map(move |x| (x, y))).filter(|&(x, y)| gui_pixel(d, x, y) == rgb).count();
    // The frames lie at x 20..360 and 380..720, below y 388: the left
    // client dropped on red, then beige by the keyboard.
    assert_eq!(count_in(&shot, 20, 360, 388, PALETTE_DROPPED), 0, "the dropped colour, replaced");
    assert!(count_in(&shot, 20, 360, 388, PALETTE_APPLIED) > 20_000, "the colour applied by the keyboard: {} pels",
            count_in(&shot, 20, 360, 388, PALETTE_APPLIED));
    // The sample again, alone: the drop was kept for it.
    let script = dir.path().join("again.script");
    std::fs::write(&script, format!("2500 dump {}\n2700 quit\n", again.display())).unwrap();
    let out = start(Path::new(&sample_path(SAMPLE)), &[], Some(&script)).stdout(Stdio::piped()).output().expect("run the sample again");
    let text = String::from_utf8_lossy(&out.stdout);
    let shot = parse_ppm(&std::fs::read(&again).expect("the second dump"));
    assert!(count_in(&shot, 20, 360, 388, PALETTE_APPLIED) > 20_000, "kept for the program: {} pels\n{text}",
            count_in(&shot, 20, 360, 388, PALETTE_APPLIED));
}

/// The palette's script: a drag of the Red swatch (button 2) onto the
/// sample's left frame (its client: a label lets the pointer through),
/// then Beige by End, Enter (Apply to...), Down (the second window listed,
/// the left frame, below the active right one) and Enter.
const PALETTE_STEPS: &str = "6000 rdrag 174 259 60 449 1500\n8500 click 600 330\n8800 key end\n9100 key enter\n10000 key down\n10300 key enter\n";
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
    assert_sample_checks_pass("samples/pm_create_test/pm_create_test.exe", "pm_create_test", 44);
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
                                "pm_slider_valueset_test", 76, &steps);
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

/// Build `WPSHELL.EXE` with gcc into `dir` and install it as the shell, in
/// `C:\WARPINE\SHELL` of a home directory of its own there (with a
/// `C:\Desktop`): the home and the shell's folder.
fn install_the_shell(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    install_the_shell_at(dir, false)
}

/// [`install_the_shell`] with WPSHELL.EXE and WPSCLS.DLL built as WE
/// modules when `we` (round eight W5).
fn install_the_shell_at(dir: &Path, we: bool) -> (std::path::PathBuf, std::path::PathBuf) {
    let vars = ["CC=gcc".to_string(), format!("OS2_BUILD={}", dir.join("sdk").display()),
                format!("BUILD={}", dir.display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    let target = if we { "we" } else { "all" };
    let out = Command::new("make").args(["-s", "-C", "apps/wpshell", target]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let home = dir.join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let drive_c = home.join("warpine/drive_c");
    let shell_dir = drive_c.join("WARPINE/SHELL");
    std::fs::create_dir_all(&shell_dir).unwrap();
    let (exe, dll) = if we { ("we/wpshell.exe", "sdk/we/wpscls.dll") } else { ("wpshell.exe", "sdk/wpscls.dll") };
    std::fs::copy(dir.join(exe), shell_dir.join("WPSHELL.EXE")).unwrap();
    std::fs::copy(dir.join(dll), shell_dir.join("WPSCLS.DLL")).unwrap();
    std::fs::create_dir_all(drive_c.join("Desktop")).unwrap();
    // The desktop's default picture, as `make install` puts it (ADR-0208).
    std::fs::create_dir_all(drive_c.join("WARPINE/WALLPAPERS")).unwrap();
    std::fs::copy("assets/wallpapers/wallpaper-07.png", drive_c.join("WARPINE/WALLPAPERS/wallpaper-07.png")).unwrap();
    (home, shell_dir)
}

/// The desktop's archives (round eight S7): with the Archive page's
/// choices set in the user profile, each `WPSHELL /DESKTOP` start keeps
/// the profile in `C:\\OS2\\ARCHIVES\\1` (the older ones one further, three
/// at most); the recovery choices list them, and the script's Down and
/// Enter put archive 1 back before the Shell reads the profile; left
/// alone, they start with the current files when their wait ends.
#[test]
fn gui_the_desktop_archives_and_restores_its_profile() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let drive_c = home.join("warpine/drive_c");
    let profile = drive_c.join("OS2/OS2.INI");
    std::fs::create_dir_all(drive_c.join("OS2")).unwrap();
    let settings = |timeout: u32, mark: &str| {
        format!("; warpine-profile 1\n[\"WrpWPS:Archive\"]\n\"Create\" = \"1\\0\"\n\"Recovery\" = \"1\\0\"\n\
                 \"Timeout\" = \"{timeout}\\0\"\n[\"WrpTest\"]\n\"Mark\" = \"{mark}\\0\"\n")
    };
    std::fs::write(&profile, settings(30, "archived")).unwrap();
    let script = dir.path().join("recover.script");
    // The recovery choices' second entry, archive 1, picked.
    std::fs::write(&script, "5000 key down\n5600 key enter\n").unwrap();
    let run = |scripted: bool| -> String {
        let mut c = Command::new(warpine());
        c.arg(shell_dir.join("WPSHELL.EXE")).args(["/DESKTOP", "/NOLAUNCHPAD", "/NOTASKBAR"])
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if scripted { c.env("WARPINE_GUI_SCRIPT", &script); } else { c.env_remove("WARPINE_GUI_SCRIPT"); }
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut shell = c.spawn().expect("start the shell");
        let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
        let first = lines.next().and_then(Result::ok).unwrap_or_default();
        // SAFETY: killpg(2) on the process group this test made (the shell,
        // its desktop server and bus).
        unsafe { libc::killpg(shell.id() as i32, libc::SIGKILL); }
        let _ = shell.wait();
        first
    };
    let archive = |n: u32| drive_c.join(format!("OS2/ARCHIVES/{n}"));
    // The first start: no archive to choose from; one made.
    let first = run(false);
    assert!(first.contains("no recovery choices, archived (0)"), "the shell's first line: {first}");
    assert!(std::fs::read_to_string(archive(1).join("OS2.INI")).unwrap_or_default().contains(r#""Mark" = "archived\0""#));
    assert!(std::fs::read_to_string(archive(1).join("WHEN")).unwrap_or_default().starts_with("20"), "its time");
    // Changed since; the script puts archive 1 back.
    std::fs::write(&profile, settings(30, "changed")).unwrap();
    let first = run(true);
    assert!(first.contains("archive 1 restored (0), archived (0)"), "the shell's first line: {first}");
    let text = std::fs::read_to_string(&profile).expect("the user profile");
    assert!(text.contains(r#""Mark" = "archived\0""#), "the archived profile is back: {text}");
    assert!(archive(2).join("OS2.INI").exists(), "the older archive moved on");
    // Left alone, a 1-second wait: the current files; never more than
    // three archives.
    for _ in 0..2 {
        std::fs::write(&profile, settings(1, "kept")).unwrap();
        let first = run(false);
        assert!(first.contains("the current files kept, archived (0)"), "the shell's first line: {first}");
        assert!(std::fs::read_to_string(&profile).unwrap_or_default().contains(r#""Mark" = "kept\0""#));
    }
    assert!(archive(3).join("OS2.INI").exists() && !archive(4).exists(), "three archives kept");
    // While the recovery choices wait, the Shell's pipe answers, refusing
    // (round nine S1): WPSHELL /Q hears it at once, not after the wait.
    std::fs::write(&profile, settings(30, "waiting")).unwrap();
    let mut c = Command::new(warpine());
    c.arg(shell_dir.join("WPSHELL.EXE")).args(["/DESKTOP", "/NOLAUNCHPAD", "/NOTASKBAR"])
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
        .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
        .envs(PINNED_ENV.iter().copied()).env_remove("WARPINE_GUI_SCRIPT")
        .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut shell = c.spawn().expect("start the shell");
    std::thread::sleep(std::time::Duration::from_secs(4));
    let started = std::time::Instant::now();
    let stop = Command::new("timeout").arg("20").arg(warpine()).arg(shell_dir.join("WPSHELL.EXE")).arg("/Q")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
        .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy")
        .stdin(Stdio::null()).output().expect("WPSHELL /Q");
    let waited = started.elapsed();
    let mut log = String::new();
    // SAFETY: killpg(2) on the process group this test made (the shell,
    // its desktop server and bus).
    unsafe { libc::killpg(shell.id() as i32, libc::SIGKILL); }
    let _ = std::io::Read::read_to_string(&mut shell.stdout.take().unwrap(), &mut log);
    let _ = shell.wait();
    let said = String::from_utf8_lossy(&stop.stdout);
    assert!(said.contains("wpshell: the shell refused"), "WPSHELL /Q during the recovery choices: {said}\n{log}");
    assert!(waited < std::time::Duration::from_secs(15), "answered at once, not after the wait: {waited:?}");
    assert!(log.contains("a request refused while the recovery choices wait"), "{log}");
}

/// ADR-0190: when the session's desktop closes (its window, here the GUI
/// script's quit), the shell showing its desktop and another program on
/// it both end by themselves, as asked (XCPT_SIGNAL_KILLPROC). Recorded
/// open when the desktop was added; it ends now (2026-12-11).
#[test]
fn the_shell_and_its_programs_end_with_the_session_s_desktop() {
    const PM: &str = "samples/pm_font_test/pm_font_test.exe";
    if !can_run(PM) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let script = dir.path().join("quit.script");
    std::fs::write(&script, "6000 quit\n").unwrap();
    let start = |program: &std::path::Path, arg: Option<&str>, scripted: bool| {
        let mut c = Command::new(warpine());
        c.arg(program).args(arg)
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if scripted { c.env("WARPINE_GUI_SCRIPT", &script); } else { c.env_remove("WARPINE_GUI_SCRIPT"); }
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    };
    let mut shell = start(&shell_dir.join("WPSHELL.EXE"), Some("/DESKTOP"), true).spawn().expect("start the shell");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let first = lines.next().and_then(Result::ok).unwrap_or_default();
    assert!(first.contains("the desktop open"), "{first}");
    let mut program = start(std::path::Path::new(&sample_path(PM)), None, false).stdout(Stdio::null())
        .spawn().expect("start the program");
    let rest = std::thread::spawn(move || lines.map_while(Result::ok).collect::<Vec<_>>());
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let (mut shell_end, mut program_end) = (None, None);
    while (shell_end.is_none() || program_end.is_none()) && std::time::Instant::now() < deadline {
        if shell_end.is_none() { shell_end = shell.try_wait().unwrap(); }
        if program_end.is_none() { program_end = program.try_wait().unwrap(); }
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in [&shell, &program] {
        // SAFETY: killpg(2) on a process group this test made.
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    }
    let _ = (shell.wait(), program.wait());
    let rest = rest.join().unwrap_or_default();
    assert!(program_end.is_some(), "the program did not end with the session's desktop");
    assert!(shell_end.is_some(), "the shell did not end with the session's desktop: {rest:?}");
}

/// The desktop opened again looks as it was made: in the second session
/// the shell brings its objects back from their records, and the
/// LaunchPad's buttons (the Text Editor's program object, the Drives
/// folder, the Trash Bin) show the same icons as in the first, where they
/// were made. The Drives folder came back a plain folder (its class,
/// `WPDrives`, registered only when the folder was first made), and the
/// Text Editor's button, a program object showing its class's icon, was
/// blank (`WinDrawPointer` of `SPTR_PROGRAM`) (2026-12-14).
#[test]
fn gui_the_shells_desktop_opened_again_shows_the_same_launchpad() {
    if !can_run("samples/hello/hello.exe") || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let editor = dir.path().join("textedit");
    std::fs::create_dir(&editor).unwrap();
    let out = Command::new("make").args(["-s", "-C", "apps/textedit"])
        .args(["CC=gcc".to_string(), format!("BUILD={}", editor.display()),
               format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")), format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))])
        .output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let apps = home.join("warpine/drive_c/WARPINE/APPS/TEXTEDIT");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::copy(editor.join("textedit.exe"), apps.join("TEXTEDIT.EXE")).unwrap();
    // One session: the shell's desktop dumped, then closed (the script's
    // quit), which ends the shell.
    let session = |n: u32| -> (usize, usize, Vec<u8>) {
        let dump = home.join(format!("desktop{n}.ppm"));
        let script = dir.path().join(format!("session{n}.script"));
        std::fs::write(&script, format!("5000 dump {}\n5500 quit\n", dump.display())).unwrap();
        let mut c = Command::new(warpine());
        c.arg(shell_dir.join("WPSHELL.EXE")).arg("/DESKTOP")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .env("WARPINE_GUI_SCRIPT", &script)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // A group of its own, ended whole below.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut shell = c.spawn().expect("start the shell");
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut end = None;
        while end.is_none() && std::time::Instant::now() < deadline {
            end = shell.try_wait().unwrap();
            std::thread::sleep(Duration::from_millis(100));
        }
        // SAFETY: killpg(2) on a process group this test made (its other
        // members: the desktop server, the bus).
        unsafe { libc::killpg(shell.id() as i32, libc::SIGKILL); }
        let _ = shell.wait();
        assert!(end.is_some(), "session {n}: the shell did not end with its desktop");
        parse_ppm(&std::fs::read(&dump).unwrap_or_else(|e| panic!("session {n}: no dump: {e}")))
    };
    let (w, h, made) = session(1);
    let (w2, h2, again) = session(2);
    assert_eq!((w, h), (w2, h2), "the screen's size");
    // The LaunchPad opens centred near the bottom of the screen.
    let rows = 96.min(h);
    let bottom = |rgb: &[u8]| rgb[(h - rows) * w * 3..].to_vec();
    let differ = bottom(&made).chunks(3).zip(bottom(&again).chunks(3)).filter(|(a, b)| a != b).count();
    assert_eq!(differ, 0, "the LaunchPad of the desktop opened again differs from the one first made");
}

/// The Workplace Shell as the session's desktop (ADR-0190): `WPSHELL
/// /DESKTOP` shows `C:\\Desktop` as the screen's background, its icon
/// view without chrome over the whole screen; a program started on its own
/// shows its frame above it, and a click on the desktop (activating it)
/// leaves the frame there. Another program may not name a desktop window
/// (`wps_shell_test`'s `pose`, ERROR_ACCESS_DENIED).
#[test]
fn gui_the_shells_desktop_stays_below_other_programs() {
    const PM: &str = "samples/pm_font_test/pm_font_test.exe";
    if !can_run(PM) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let drive_c = home.join("warpine/drive_c");
    // Enough files for the icons' first row to run past the program's
    // frame, so the picture shows the desktop's view.
    for i in 0..12 {
        std::fs::write(drive_c.join(format!("Desktop/NOTE{i:02}.TXT")), "on the desktop\n").unwrap();
    }
    // The desktop server runs the script, so the shell, which starts it,
    // is given it. The dump goes into the runtime directory, which the
    // server may write (its Landlock rules).
    let dump = home.join("desktop.ppm");
    let script = dir.path().join("session.script");
    // A click on an empty place of the desktop, far from the program's
    // frame, activates the desktop's frame.
    // Then its pop-up menu's Shut down, by its mnemonic, confirmed: the
    // program and the shell end.
    std::fs::write(&script, format!("5000 click 1000 740\n6500 dump {}\n7000 rclick 1000 740\n7600 text h\n8600 key enter\n",
                                    dump.display())).unwrap();
    let start = |program: &std::path::Path, args: &[&str], scripted: bool| {
        let mut c = Command::new(warpine());
        c.arg(program).args(args)
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if scripted { c.env("WARPINE_GUI_SCRIPT", &script); } else { c.env_remove("WARPINE_GUI_SCRIPT"); }
        // A group of its own, ended whole below.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    };
    let shell_exe = shell_dir.join("WPSHELL.EXE");
    let mut shell = start(&shell_exe, &["/DESKTOP", "/NOLAUNCHPAD", "/NOTASKBAR"], true).spawn().expect("start the shell");
    // Its first line once its desktop is open, the desktop server (with
    // the script) started.
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let first = lines.next().and_then(Result::ok).unwrap_or_default();
    let mut program = start(std::path::Path::new(&sample_path(PM)), &[], false).stdout(Stdio::null())
        .spawn().expect("start the program");
    // The rest of its output read, so a full pipe never blocks it.
    let rest = std::thread::spawn(move || lines.map_while(Result::ok).collect::<Vec<_>>());
    // Both end by the desktop's Shut down, else they are ended here.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let (mut shell_end, mut program_end) = (None, None);
    while (shell_end.is_none() || program_end.is_none()) && std::time::Instant::now() < deadline {
        if shell_end.is_none() { shell_end = shell.try_wait().unwrap(); }
        if program_end.is_none() { program_end = program.try_wait().unwrap(); }
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in [&shell, &program] {
        // SAFETY: killpg(2) on a process group this test made (its other
        // members: the desktop server, the bus).
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    }
    let _ = (shell.wait(), program.wait());
    let rest = rest.join().unwrap_or_default();
    assert!(first.contains("the desktop open"), "the shell's first line: {first}");
    assert!(program_end.is_some(), "the program did not end by the desktop's Shut down");
    assert_eq!(shell_end.and_then(|s| s.code()), Some(0), "the shell did not end by Shut down: {rest:?}");
    assert!(rest.iter().any(|l| l.contains("wpshell: stopped")), "{rest:?}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the desktop's dump"));
    assert_matches_golden("wps_desktop_below_programs", w, h, &rgb, true);
}

/// Session restore (ADR-0199), over two sessions. In the first, a program on
/// drive C with an `FCF_TASKLIST` frame runs beside `WPSHELL /DESKTOP`; the
/// desktop's Shut down marks the user profile, and the program, taking
/// `WM_SAVEAPPLICATION`, records itself under `WrpWPS:Session` before it
/// closes. `WPSHELL /RESTORE ALWAYS` sets the setting; the second session's
/// desktop takes the record, deletes it with the mark, and starts the
/// program again.
#[test]
fn gui_the_shell_restores_the_programs_of_the_last_session() {
    const PM: &str = "samples/pm_font_test/pm_font_test.exe";
    if !can_run(PM) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let drive_c = home.join("warpine/drive_c");
    std::fs::create_dir_all(drive_c.join("APPS")).unwrap();
    let program_exe = drive_c.join("APPS/FONTTEST.EXE");
    std::fs::copy(sample_path(PM), &program_exe).unwrap();
    // A package of the same program, installed in C:\WARPINE\APPS: it
    // records itself through the Shell's bus service (ADR-0199 addendum).
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(sample_path(PM), pkg.join("FONTTEST.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nformat = \"1\"\nid = \"org.warpine.tests.restore\"\nname = \"Restore\"\n\
        version = \"1\"\nprogram = \"FONTTEST.EXE\"\n").unwrap();
    std::fs::create_dir_all(drive_c.join("WARPINE/APPS")).unwrap();
    let package_wap = drive_c.join("WARPINE/APPS/FONTPKG.WAP");
    let built = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&package_wap).output().expect("wap build");
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let script = dir.path().join("shutdown.script");
    // The desktop's pop-up menu's Shut down, by its mnemonic, confirmed.
    std::fs::write(&script, "5000 rclick 1000 740\n5600 text h\n6600 key enter\n").unwrap();
    let start = |program: &std::path::Path, args: &[&str], scripted: bool| {
        let mut c = Command::new(warpine());
        c.arg(program).args(args)
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            // The package runs where namespaces cannot be made too; what
            // the Shell restores inherits it.
            .env("WARPINE_NAMESPACES", "off")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if scripted { c.env("WARPINE_GUI_SCRIPT", &script); } else { c.env_remove("WARPINE_GUI_SCRIPT"); }
        // A group of its own, ended whole below.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    };
    let end_group = |p: &std::process::Child| {
        // SAFETY: killpg(2) on a process group this test made (its other
        // members: the desktop server, the bus, programs it started).
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    };
    let shell_exe = shell_dir.join("WPSHELL.EXE");
    let profile = drive_c.join("OS2/OS2.INI");

    // The first session.
    let mut shell = start(&shell_exe, &["/DESKTOP", "/NOLAUNCHPAD", "/NOTASKBAR"], true).spawn().expect("start the shell");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let first = lines.next().and_then(Result::ok).unwrap_or_default();
    let mut program = start(&program_exe, &["first"], false).stdout(Stdio::null()).spawn().expect("start the program");
    let mut package = start(&package_wap, &["pkg"], false).stdout(Stdio::null()).spawn().expect("start the package");
    let rest = std::thread::spawn(move || lines.map_while(Result::ok).collect::<Vec<_>>());
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let (mut shell_end, mut program_end, mut package_end) = (None, None, None);
    while (shell_end.is_none() || program_end.is_none() || package_end.is_none()) && std::time::Instant::now() < deadline {
        if shell_end.is_none() { shell_end = shell.try_wait().unwrap(); }
        if program_end.is_none() { program_end = program.try_wait().unwrap(); }
        if package_end.is_none() { package_end = package.try_wait().unwrap(); }
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in [&shell, &program, &package] { end_group(p); }
    let _ = (shell.wait(), program.wait(), package.wait());
    let rest = rest.join().unwrap_or_default();
    assert!(first.contains("no session to restore"), "the shell's first line: {first}");
    assert!(program_end.is_some(), "the program did not end by the desktop's Shut down");
    assert!(package_end.is_some(), "the package did not end by the desktop's Shut down");
    assert_eq!(shell_end.and_then(|s| s.code()), Some(0), "the shell did not end by Shut down: {rest:?}");
    // The record, in the profile's text (`\\` and `\n` escaped).
    let text = std::fs::read_to_string(&profile).expect("the user profile");
    assert!(text.contains(r#""Recording" = "1\0""#), "the mark: {text}");
    assert!(text.contains(r#"PROGRAM=C:\\APPS\\FONTTEST.EXE\nPARAMETERS=first\n"#), "the record: {text}");
    // The package's, by the Shell: its .WAP, no start-up directory.
    assert!(text.contains(r#"PROGRAM=C:\\WARPINE\\APPS\\FONTPKG.WAP\nPARAMETERS=pkg\nSTARTUPDIR=\n"#), "the package's record: {text}\n{rest:?}");

    // The setting, then the second session.
    let set = start(&shell_exe, &["/RESTORE", "ALWAYS"], false).output().expect("set the setting");
    assert!(set.status.success() && String::from_utf8_lossy(&set.stdout).contains("Restore=always"), "{set:?}");
    let mut shell = start(&shell_exe, &["/DESKTOP", "/NOLAUNCHPAD", "/NOTASKBAR"], false).spawn().expect("start the shell");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let first = lines.next().and_then(Result::ok).unwrap_or_default();
    // The program started again: a process running it with this test's
    // drives (it has a host session of its own, ADR-0020).
    let ours = format!("XDG_DATA_HOME={}", home.display()).into_bytes();
    let restarted = |name: &[u8]| std::fs::read_dir("/proc").into_iter().flatten().flatten().find_map(|e| {
        let pid = e.file_name().to_str()?.parse::<i32>().ok()?;
        let runs_it = std::fs::read(e.path().join("cmdline")).ok()?.split(|&b| b == 0).any(|a| a.ends_with(name));
        let env = std::fs::read(e.path().join("environ")).ok()?;
        (runs_it && env.split(|&b| b == 0).any(|v| v == ours.as_slice())).then_some(pid)
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let (mut running, mut package_running) = (None, None);
    while (running.is_none() || package_running.is_none()) && std::time::Instant::now() < deadline {
        running = running.or_else(|| restarted(b"FONTTEST.EXE"));
        package_running = package_running.or_else(|| restarted(b"FONTPKG.WAP"));
        std::thread::sleep(Duration::from_millis(200));
    }
    for pid in [running, package_running].into_iter().flatten() {
        // SAFETY: kill(2) on a program this test's shell started.
        unsafe { libc::kill(pid, libc::SIGKILL); }
    }
    end_group(&shell);
    let _ = shell.wait();
    assert!(first.contains("2 of 2 programs of the last session restored"), "the shell's first line: {first}");
    assert!(running.is_some(), "the program was not started again");
    assert!(package_running.is_some(), "the package was not started again");
    let text = std::fs::read_to_string(&profile).expect("the user profile");
    assert!(!text.contains("PROGRAM=") && !text.contains(r#""Recording""#), "the records and the mark stay: {text}");
    assert!(text.contains(r#""Restore" = "always\0""#), "{text}");
}

/// The Workplace Shell's Task Bar (ADR-0192): with `WPSHELL /DESKTOP` a
/// bar across the top of the screen, above the desktop and a program's
/// frame, shows the Warpine menu, the Window List button, a button for the
/// running program, and the clock.
#[test]
fn gui_the_shells_task_bar_lists_the_programs() {
    shells_task_bar(false);
}

/// The same with the Shell built as a WE program (round eight W5): its
/// desktop's icon view, Task Bar, Window List window and LaunchPad at
/// 64 bits.
#[test]
fn gui_the_we_shells_task_bar_lists_the_programs() {
    shells_task_bar(true);
}

fn shells_task_bar(we: bool) {
    const PM: &str = "samples/pm_font_test/pm_font_test.exe";
    if !can_run(PM) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell_at(dir.path(), we);
    let drive_c = home.join("warpine/drive_c");
    // The desktop's own colour, its default wallpaper missing (ADR-0208:
    // the desktop then shows SYSCLR_BACKGROUND alone), so the rows under
    // the bar can be compared with it.
    std::fs::remove_file(drive_c.join("WARPINE/WALLPAPERS/wallpaper-07.png")).unwrap();
    // Enough files for the icons' first row to run past the program's
    // frame, so the picture shows the desktop's view.
    for i in 0..12 {
        std::fs::write(drive_c.join(format!("Desktop/NOTE{i:02}.TXT")), "on the desktop\n").unwrap();
    }
    // The desktop server runs the script, so the shell, which starts it,
    // is given it. The dump goes into the runtime directory, which the
    // server may write (its Landlock rules).
    let dump = home.join("desktop.ppm");
    let script = dir.path().join("session.script");
    // A click on an empty place of the desktop, far from the program's
    // frame, activates the desktop's frame.
    // Then its pop-up menu's Shut down, by its mnemonic, confirmed: the
    // program and the shell end.
    // First Ctrl+Esc in the program: the Task Bar, another program, shows
    // its Window List window (ADR-0192, round eight P6), centred; Esc
    // closes it.
    let list = home.join("list.ppm");
    // Then the LaunchPad, which has no title bar, dragged by its grip
    // (its left end, centred near the bottom of the screen) up and right.
    // After the desktop's dump, the Window List's Tile gives the program's
    // frame the whole work area; its Hide then hides the frame, and the
    // desktop is reached again.
    let tiled = home.join("tiled.ppm");
    std::fs::write(&script, format!("4000 key ctrl+esc\n4800 dump {}\n5000 key esc\n5200 drag 468 738 768 638 300\n\
                                     5900 click 1000 740\n6500 dump {}\n\
                                     6700 key ctrl+esc\n7300 click 580 478\n8000 dump {}\n\
                                     8200 key ctrl+esc\n8800 click 442 478\n\
                                     9600 rclick 1000 740\n10200 text h\n11200 key enter\n",
                                    list.display(), dump.display(), tiled.display())).unwrap();
    let start = |program: &std::path::Path, args: &[&str], scripted: bool| {
        let mut c = Command::new(warpine());
        c.arg(program).args(args)
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if scripted { c.env("WARPINE_GUI_SCRIPT", &script); } else { c.env_remove("WARPINE_GUI_SCRIPT"); }
        // A group of its own, ended whole below.
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    };
    let shell_exe = shell_dir.join("WPSHELL.EXE");
    let mut shell = start(&shell_exe, &["/DESKTOP"], true).spawn().expect("start the shell");
    // Its first line once its desktop is open, the desktop server (with
    // the script) started.
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let first = lines.next().and_then(Result::ok).unwrap_or_default();
    let mut program = start(std::path::Path::new(&sample_path(PM)), &[], false).stdout(Stdio::null())
        .spawn().expect("start the program");
    // The rest of its output read, so a full pipe never blocks it.
    let rest = std::thread::spawn(move || lines.map_while(Result::ok).collect::<Vec<_>>());
    // Both end by the desktop's Shut down, else they are ended here.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let (mut shell_end, mut program_end) = (None, None);
    while (shell_end.is_none() || program_end.is_none()) && std::time::Instant::now() < deadline {
        if shell_end.is_none() { shell_end = shell.try_wait().unwrap(); }
        if program_end.is_none() { program_end = program.try_wait().unwrap(); }
        std::thread::sleep(Duration::from_millis(100));
    }
    for p in [&shell, &program] {
        // SAFETY: killpg(2) on a process group this test made (its other
        // members: the desktop server, the bus).
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    }
    let _ = (shell.wait(), program.wait());
    let rest = rest.join().unwrap_or_default();
    assert!(first.contains("the desktop open") && !first.contains("no Task Bar"), "the shell's first line: {first}");
    assert!(program_end.is_some(), "the program did not end by the desktop's Shut down");
    assert_eq!(shell_end.and_then(|s| s.code()), Some(0), "the shell did not end by Shut down: {rest:?}");
    assert!(rest.iter().any(|l| l.contains("wpshell: stopped")), "{rest:?}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the desktop's dump"));
    // The bar across the top (its face, not the desktop's colour), the
    // desktop below it on the right (no golden: the clock changes).
    const BAR_CY: usize = 28;
    let pel = |x: usize, y: usize| { let i = (y * w + x) * 3; (rgb[i], rgb[i + 1], rgb[i + 2]) };
    let face = pel(w / 2 + 200, 14);
    assert!(face.0 == face.1 && face.1 == face.2, "the bar's grey face across the top: {face:?}");
    let below = pel(w - 8, 60);
    assert_ne!(below, face, "the desktop below the bar");
    // The Warpine button shows the logo picture (ADR-0192 addendum
    // 2026-12-13): the seed's warm browns at its left, the wordmark's dark
    // grey at its right, on the grey face.
    let button = |x0: usize, x1: usize| (x0..x1).flat_map(|x| (4..24).map(move |y| (x, y))).map(|(x, y)| pel(x, y)).collect::<Vec<_>>();
    assert!(button(14, 40).iter().filter(|p| u16::from(p.0) > u16::from(p.2) + 30).count() > 20, "the seed on the Warpine button");
    assert!(button(40, 90).iter().filter(|p| p.0 < 0x70 && p.0 == p.1).count() > 40, "the wordmark on the Warpine button");
    assert!(h > 60);
    // The desktop's view is laid out below the bar: each row just under
    // it is one colour across, no icon reaching up into the strip. The bar
    // casts a shadow there (ADR-0195 addendum 2026-12-17): the first row
    // is darker than the desktop. Right of the program's frame only: a
    // program that makes its frame before the server's word on the work
    // area reaches it places the frame from the screen's top (a race, in
    // doc/TODOs.md).
    for y in BAR_CY..BAR_CY + 8 {
        let first = pel(700, y);
        assert!((700..w - 16).all(|x| pel(x, y) == first), "row {y} under the bar is one colour across: no icon");
    }
    let shade = pel(700, BAR_CY);
    let lum = |p: (u8, u8, u8)| u32::from(p.0) + u32::from(p.1) + u32::from(p.2);
    assert!(lum(shade) < lum(below), "the Task Bar's shadow under it: {shade:?} against the desktop's {below:?}");
    // Ctrl+Esc in the program showed the Shell's Window List window,
    // centred on the screen (round eight P6): its buttons' row below the
    // middle, where the desktop's dump shows the program's frame or the
    // desktop.
    if let Some(keep) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") {
        let _ = std::fs::copy(&list, Path::new(&keep).join("wps_taskbar_window_list.ppm"));
        let _ = std::fs::copy(&dump, Path::new(&keep).join("wps_taskbar.ppm"));
        let _ = std::fs::copy(&tiled, Path::new(&keep).join("wps_taskbar_tiled.ppm"));
    }
    let (lw, _, lrgb) = parse_ppm(&std::fs::read(&list).expect("the Window List's dump"));
    let lpel = |x: usize, y: usize| { let i = (y * lw + x) * 3; (lrgb[i], lrgb[i + 1], lrgb[i + 2]) };
    let changed = (h / 2 + 80..h / 2 + 105).flat_map(|y| (w / 2 - 160..w / 2 + 160).map(move |x| (x, y))).filter(|&(x, y)| lpel(x, y) != pel(x, y)).count();
    assert!(changed > 4000, "the Window List window's buttons below the screen's middle after Ctrl+Esc ({changed} pels changed)");
    // Its Tile: the program's frame alone fills the work area below the
    // bar, the desktop's colour gone from its corners.
    let (tw, th, trgb) = parse_ppm(&std::fs::read(&tiled).expect("the tiled dump"));
    let tpel = |x: usize, y: usize| { let i = (y * tw + x) * 3; (trgb[i], trgb[i + 1], trgb[i + 2]) };
    for (x, y) in [(tw - 20, th - 20), (tw - 20, BAR_CY + 60), (20, th - 20)] {
        assert_ne!(tpel(x, y), below, "the tiled frame covers ({x}, {y})");
    }
    // The LaunchPad: before the drag, its face at the bottom centre; after
    // it, the desktop there and its face 300 pels right, 100 up.
    let face_at = |p: (u8, u8, u8)| p == face;
    assert!(face_at(lpel(510, 740)), "the LaunchPad at the bottom centre: {:?}", lpel(510, 740));
    assert_eq!(pel(510, 740), below, "it left its place");
    assert!(face_at(pel(810, 640)), "the LaunchPad dragged by its grip: {:?}", pel(810, 640));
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
