// SPDX-License-Identifier: GPL-3.0-or-later
//
// The integration tests that build the programs they run, with GCC, clang or
// the pinned Rust nightly, and the helpers only they use.
//
// What they test does not depend on `WARPINE_SAMPLES`, so CI runs them once,
// in an entry of their own (`ci/matrix.sh own-builds`), and the entries that
// run the prebuilt samples leave them out (`--skip own_builds::`; ADR-0106
// addendum, 2026-12-22). A new test that builds its program belongs here:
// `tests_that_build_their_programs_are_in_own_builds` checks it.

use super::*;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

/// Tests of their own for what differs in the compiler or the program's
/// width alone: run side by side, and named when one fails.
macro_rules! tests {
    ($($(#[$doc:meta])* $name:ident: $check:expr;)*) => { $($(#[$doc])* #[test] fn $name() { $check })* };
}

#[path = "abuse.rs"]
mod abuse;
#[path = "kernel_errors.rs"]
mod kernel_errors;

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

/// What a Rust program shows and hands on (round eighty):
/// samples/rust_pm_data, one source for 32-bit and WE: a container with
/// columns, a tree and icons, fonts, bitmaps, the clipboard's pictures and
/// own formats (one golden picture for both widths), and a drag whose
/// source renders an item and leaves another to the target: within the
/// program, then to itself started a second time.
#[test]
fn gui_rust_pm_data_runs_as_lx_and_we() {
    if !kvm_available() { return; }
    for target in ["i686-warpine-os2", "x86_64-warpine-we"] {
        let Some(exe) = build_rust_sample("rust_pm_data", target) else { return };
        let dir = tempfile::tempdir().expect("tempdir");
        let (script, dump) = (dir.path().join("session.script"), dir.path().join("window.ppm"));
        std::fs::write(&script, format!("2500 dump {}\n3000 rdrag 300 120 380 140\n9000 rdrag 300 120 840 280 1500\n30000 quit\n", dump.display())).unwrap();
        let out = run_gui_script_env(&exe, &script, true, &[]);
        assert!(!out.contains("FAIL"), "{target}:\n{out}");
        assert_eq!(out.matches("rust_pm_data: ok").count(), 59, "{target}:\n{out}");
        assert!(out.contains("rust_pm_data: done"), "{target}:\n{out}");
        let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).unwrap());
        assert_matches_golden("rust_pm_data", w, h, &rgb, true);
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
    assert_eq!(out.matches("ok   ").count(), 17, "{out}");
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
fn test_c_hello(compiler: &str) {
    if !kvm_available() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_hello with {compiler}: not installed");
        return;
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

tests! {
    test_c_hello_from_gcc: test_c_hello("gcc");
    test_c_hello_from_clang: test_c_hello("clang");
}

/// WE (ADR-0179 / ADR-0180): samples/we_hello built by GCC and by clang
/// (each when installed) through its Makefile and the SDK: x86-64 objects,
/// the SDK's C runtime built as x86-64 code (`make -C sdk we`), linked by
/// `lx-link --we`; run in long mode with two arguments: every check ok,
/// printf's output flushed at exit, its exit code 7. Then LX and WE side
/// by side: we_exec_lx.exe (32-bit) sees WRP_FAPPTYP_WE, starts we_hello,
/// which starts it back.
fn test_we_hello(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping we_hello with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
    // the 2 GB pool ADR-0187 gave; OBJ_ANY with the pool full in the area;
    // 1 GB more past 4 GB of guest memory, asked for with WRP_OBJ_AREA
    // (ADR-0213 addendum), used, queried, changed, written to a file and read back
    // from it, and freed (ADR-0203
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
        assert_eq!(out.matches("ok   ").count(), 73, "{compiler} high:\n{out}");
    }
    // The pool alone and no high memory, as such a host gives them
    // (`WARPINE_HIGH_MEMORY`): skip lines, no failure.
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &["high"], 15,
                                      &[("WARPINE_CRASH_DIALOG", "off"), ("WARPINE_HIGH_MEMORY", "pool")]);
    assert!(!out.contains("FAIL") && code == 0, "{compiler} pool alone:\n{out}");
    assert!(out.contains("skip memory past 4 GB") && out.matches("ok   ").count() == 20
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

tests! {
    test_we_hello_from_gcc: test_we_hello("gcc");
    test_we_hello_from_clang: test_we_hello("clang");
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
fn test_we_dlls(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping we_dll_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_dll_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/we_dll_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_dll_test.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 15, &[]);
    assert!(!out.contains("FAIL"), "{compiler}:\n{out}");
    assert_eq!(out.matches("ok   ").count(), 23, "{compiler}:\n{out}");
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

tests! {
    test_we_dlls_from_gcc: test_we_dlls("gcc");
    test_we_dlls_from_clang: test_we_dlls("clang");
}

/// Thread-local variables of WE programs and DLLs (ADR-0248):
/// samples/we_tls_test by GCC and by clang, each asking for them in its own
/// way; then its DLL made one of the version before them (its extension's
/// version), which the program is refused.
fn test_we_thread_locals(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping we_tls_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_tls_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/we_tls_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_tls_test.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[]);
    assert!(!out.contains("FAIL") && out.contains("we_tls_test: 18 passed, 0 failed: done"), "{compiler}:\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");

    // The WE header's place, its extension's, and there the version.
    const E_LFANEW: usize = 0x3C;
    const HEADER_AND_TABLE_FIELD: usize = 0xC4;
    const VERSION_FIELD: usize = 4;
    let dll = dir.path().join("we_tlsd.dll");
    let mut bytes = std::fs::read(&dll).expect("the DLL");
    let header = u32::from_le_bytes(bytes[E_LFANEW..E_LFANEW + 4].try_into().unwrap()) as usize;
    let version = header + HEADER_AND_TABLE_FIELD + VERSION_FIELD;
    assert_eq!(bytes[version], 2, "{compiler}");
    bytes[version] = 1;
    std::fs::write(&dll, bytes).expect("written");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &["old"], 15, &[]);
    assert!(!out.contains("FAIL") && out.contains("ok   a DLL made before thread-local storage is refused"), "{compiler}:\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");
}

tests! {
    test_we_thread_locals_from_gcc: test_we_thread_locals("gcc");
    test_we_thread_locals_from_clang: test_we_thread_locals("clang");
}

/// thread_end_test as a WE program (ADR-0248), by GCC and by clang: its
/// routines' arguments come whole.
#[test]
fn we_thread_end_routines() {
    if !kvm_available() { return; }
    for compiler in ["gcc", "clang"] {
        if !compiler_available(compiler) { continue; }
        let dir = tempfile::tempdir().expect("tempdir");
        let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                    format!("BUILD={}", dir.path().display()),
                    format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
        let out = Command::new("make").args(["-s", "-C", "samples/thread_end_test", "-f", "we.mk"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "{compiler}:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        check_thread_end_test(&dir.path().join("thread_end_test_we.exe"));
    }
}

/// C++ `thread_local` objects of a WE program and a WE DLL (ADR-0248):
/// samples/cxx_tls_test by g++ and by clang++, whose way to another file's
/// object is another; what each way for a thread to end destroys.
fn test_cxx_thread_locals(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    let cxx = if compiler == "clang" { "clang++" } else { "g++" };
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) || !compiler_available(cxx) {
        eprintln!("skipping cxx_tls_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), format!("CXX={cxx}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/cxx_tls_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/cxx_tls_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let (out, code) = run_sample_args(dir.path().join("cxx_tls_test.exe").to_str().unwrap(), &[], 30, &[]);
    assert!(!out.contains("FAIL") && out.matches("ok   ").count() == 8 && out.contains("cxx_tls_test: done"), "{compiler}:\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");
}

tests! {
    test_cxx_thread_locals_from_gcc: test_cxx_thread_locals("gcc");
    test_cxx_thread_locals_from_clang: test_cxx_thread_locals("clang");
}

/// A WE program's pointer argument at or above 4 GB is refused with
/// ERROR_INVALID_PARAMETER, and a fault ends the program as a trap, its
/// report naming the page fault (ADR-0180 addendum): built from a small
/// source here. One that imports a call WE programs cannot make (the
/// variadic somPrintf) does not start, and is told why (ADR-0245).
#[test]
fn test_we_refuses_high_pointers_and_ends_on_a_fault() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("edge.c");
    std::fs::write(&src, r#"
typedef unsigned int ULONG;
ULONG DosWrite(ULONG hf, const void *buf, ULONG cb, ULONG *written);
void DosExit(ULONG action, ULONG result);
int somPrintf(const char *format);
static void say(const char *s) { ULONG n = 0, w; while (s[n]) n++; DosWrite(1, s, n, &w); }
void _start(void) {
    ULONG w;
    say(DosWrite(1, (const void *)0x200000000UL, 4, &w) == 87 ? "ok high pointer\n" : "FAIL high pointer\n");
#ifdef UNAVAILABLE
    somPrintf("");
#endif
    say("faulting\n");
    *(volatile int *)16 = 1;
    say("FAIL after the fault\n");
    DosExit(1, 0);
}
"#).expect("write the source");
    let build = |name: &str, more: &[&str]| {
        let (obj, exe) = (dir.path().join(format!("{name}.o")), dir.path().join(format!("{name}.exe")));
        let out = Command::new("gcc").args(["-m64", "-O1", "-ffreestanding", "-fno-pic", "-mcmodel=small", "-fno-stack-protector", "-c"])
            .args(more).arg(&src).arg("-o").arg(&obj).output().expect("run gcc");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).arg("--we").arg(&obj).arg("-o").arg(&exe)
            .output().expect("run lx-link");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        exe
    };
    let (out, code) = run_and_hear(&build("needs", &["-DUNAVAILABLE"]), dir.path());
    assert!(out.contains("NEEDS.EXE needs calls that Warpine") && out.contains("\n  SOM.35 somPrintf\n"), "{out}");
    assert!(!out.contains("ok high pointer") && code != 0, "it does not start:\n{out}");
    let (out, code) = run_sample_args(build("edge", &[]).to_str().unwrap(), &[], 15, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(out.contains("ok high pointer") && out.contains("faulting"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert_ne!(code, 0, "the fault ends the program:\n{out}");
    // Through WE's 64-bit IDT, not a triple fault (ADR-0180 addendum).
    assert!(out.contains("CPU Exception #14") && !out.contains("Triple Fault"), "{out}");
}

/// What `exe` prints and Warpine says of it, without the log, and the exit
/// code; `home` has its drive C.
fn run_and_hear(exe: &Path, home: &Path) -> (String, i32) {
    let out = Command::new("timeout").arg("20").arg(warpine()).arg(exe)
        .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null()).output().expect("run warpine");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (text.replace('\r', ""), out.status.code().unwrap_or(-1))
}

/// ADR-0245: a WE program or DLL that needs a call Warpine lacks, or a DLL
/// that is nowhere, is refused before it runs, with everything it needs in
/// one message; DosExecPgm and DosLoadModule give the error, and
/// DosQueryProcAddr finds no call that only 32-bit programs have
/// (samples/missing_call_test, we.mk).
fn test_we_missing_calls(compiler: &str) {
    if !kvm_available() || !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new("make").args(["-s", "-C", "samples/missing_call_test", "-f", "we.mk", &format!("CC={compiler}"), &shared_sdk::build(compiler),
                                         shared_sdk::READY, &format!("BUILD={}", dir.path().display()), &format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))])
        .output().expect("run make");
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // On drive C, where DosExecPgm looks.
    let drive = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive).expect("drive C");
    for name in ["we_missing_test.exe", "we_needs.exe", "we_needs.dll", "we_nowhere.exe", "we_nowhr.dll"] {
        std::fs::copy(dir.path().join(name), drive.join(name)).expect("copy to drive C");
    }
    let run = |name: &str| run_and_hear(&drive.join(name), dir.path());
    let (out, code) = run("we_needs.exe");
    let text = format!("WE_NEEDS.EXE needs calls that Warpine {} does not have:\n  PMGPI.366 GpiCorrelateChain\nA newer Warpine may have them.\n", env!("CARGO_PKG_VERSION"));
    assert!(out.contains(&text) && !out.contains("FAIL") && code == 1, "{compiler}: {code}\n{out}");
    let (out, code) = run("we_nowhere.exe");
    assert!(out.contains("WE_NOWHERE.EXE needs modules that cannot be loaded:\n  NOWHERE.DLL, which was not found\n") && code == 1, "{compiler}: {code}\n{out}");
    let (out, code) = run("we_missing_test.exe");
    assert!(!out.contains("FAIL") && out.contains(concat!("we_missing_test: done, on Warpine ", env!("CARGO_PKG_VERSION"), "\n")) && code == 0, "{compiler}: {code}\n{out}");
    assert_eq!(out.matches("ok   ").count(), WE_MISSING_CHECKS, "{compiler}:\n{out}");
}
/// The checks of we_missing_test.
const WE_MISSING_CHECKS: usize = 12;

tests! {
    test_we_missing_calls_from_gcc: test_we_missing_calls("gcc");
    test_we_missing_calls_from_clang: test_we_missing_calls("clang");
}

/// ADR-0253: WE DLLs that import from each other, as the 32-bit ones
/// (samples/dll_circle_test, we.mk).
fn test_we_dll_circle(compiler: &str) {
    if !kvm_available() || !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let out = Command::new("make").args(["-s", "-C", "samples/dll_circle_test", "-f", "we.mk", &format!("CC={compiler}"), &shared_sdk::build(compiler),
                                         shared_sdk::READY, &format!("BUILD={}", dir.path().display()), &format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))])
        .output().expect("run make");
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    for (program, want) in [("dll_circle_test.exe", CIRCLE_OUTPUT), ("dll_circle_start.exe", CIRCLE_START_OUTPUT)] {
        let (out, code) = run_and_hear(&dir.path().join(program), dir.path());
        assert_eq!((out.as_str(), code), (want, 0), "{compiler}: {program}");
    }
}

tests! {
    we_dlls_import_from_each_other_from_gcc: test_we_dll_circle("gcc");
    we_dlls_import_from_each_other_from_clang: test_we_dll_circle("clang");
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
/// list runs with `TC_EXCEPTION` after a fault on thread 1, on another thread
/// (thread 1 runs it), and after its stack ran out; a routine that faults
/// itself ends, and the next one runs.
#[test]
fn we_faults_run_the_exit_list() {
    if !kvm_available() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let common = "ULONG DosExitList(ULONG op, void (*fn)(ULONG)); \
        ULONG DosCreateThread(ULONG *tid, void (*fn)(unsigned long), unsigned long param, ULONG flags, ULONG cb); \
        ULONG DosSleep(ULONG ms); \
        static void r1(ULONG tc) { say(tc == 4 ? \"r1 trap\\n\" : \"r1 other\\n\"); *(volatile int *)16 = 1; say(\"FAIL r1\\n\"); DosExitList(3, 0); } \
        static void r2(ULONG tc) { say(tc == 4 ? \"r2 trap\\n\" : \"r2 other\\n\"); DosExitList(3, 0); } \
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
    let ran = |(screen, value): (&str, &str)| {
        let out = Command::new("timeout").arg("30").arg(warpine()).arg(&wap)
            .env(screen, value).env("SDL_VIDEODRIVER", "dummy")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &state).env("XDG_RUNTIME_DIR", &run)
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "warn")
            .stdin(Stdio::null())
            .output().expect("run warpine");
        let (text, err) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
        assert_eq!(out.status.code(), Some(5), "its exit code:\n{text}\n{err}");
        (text, err)
    };
    let (text, err) = ran(("WARPINE_HEADLESS", "1"));
    assert!(text.contains("hello from a WE package"), "{text}\n{err}");
    // In a window, the session's first program: the process outside its
    // namespace starts the desktop, which the one inside cannot.
    let (_, err) = ran(("WARPINE_VIO", "window"));
    assert!(!err.contains("no desktop server"), "{err}");
}

/// we_xcpt_test (ADR-0180 addendum, robustness part 7): a WE program's
/// exception handlers through the SDK's 64-bit layouts — a handler fixing
/// a write to a NULL page and continuing (the SSE state kept across it), a
/// breakpoint passed on by an inner handler, DosRaiseException with
/// parameters, DosUnwindException, `longjmp` out of a handler unwinding
/// it, signals to a handler (part 9) — then a fault with no handler left
/// ending it as a trap; and a raise nobody handles running the exit list.
/// GCC and clang.
fn we_exception_handlers(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_xcpt_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_xcpt_test.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("we_xcpt_test: done 29/29"), "{compiler}:\n{out}");
    // Its records off the stack lie in the reservation area.
    if out.contains("no reservation area") {
        assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{compiler}: no reservation area, and it is required:\n{out}");
    }
    assert_ne!(code, 0, "{compiler}: the last fault ends it as a trap:\n{out}");
    // A raise nobody handles: the exit list runs, given TC_EXCEPTION.
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &["raise"], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("the exit list ran with TC_EXCEPTION: ok"), "{compiler} raise:\n{out}");
    assert_ne!(code, 0, "{compiler}: an unhandled raise ends the program:\n{out}");
}

tests! {
    we_exception_handlers_from_gcc: we_exception_handlers("gcc");
    we_exception_handlers_from_clang: we_exception_handlers("clang");
}

/// we_struct_test (ADR-0180 addendum, robustness part 11): structures a WE
/// program passes laid out for 64-bit code — EAOP2 to DosOpen,
/// DosCreateDir, DosQueryPathInfo and DosSetPathInfo, FILELOCKL, LISTIO
/// and LISTIOL arrays, PRFPROFILE — converted for the handlers and back;
/// an EAOP2 pointer above 4 GB refused. GCC and clang.
fn we_structures(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_struct_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_struct_test.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("we_struct_test: done 19/19"), "{compiler}:\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");
}

tests! {
    we_structures_from_gcc: we_structures("gcc");
    we_structures_from_clang: we_structures("clang");
}

/// Mesa's software Vulkan, which every host with Mesa has and CI's image
/// pins: the same device, and picture, everywhere.
const LAVAPIPE: &str = "/usr/share/vulkan/icd.d/lvp_icd.json";

/// Whether the Vulkan tests can run here. With `WARPINE_REQUIRE_VULKAN` set
/// (CI, `ci/matrix.sh`), what they lack fails them.
fn can_run_vulkan() -> bool {
    let missing = [LAVAPIPE, "vendor/vulkan/include/vulkan/vulkan.h"].into_iter().find(|p| !Path::new(p).exists());
    let Some(missing) = missing else { return kvm_available() };
    assert!(std::env::var_os("WARPINE_REQUIRE_VULKAN").is_none(), "no {missing}, and it is required");
    eprintln!("skipping: no {missing}");
    false
}

/// we_vulkan_test (ADR-0217): a WE program's Vulkan through the session's
/// graphics process, on lavapipe: instance, devices, a queue that runs
/// command buffers, fences and semaphores; its own memory in the
/// reservation area too; and with Vulkan off the program goes without.
/// we_vulkan_memory: what each side of mapped memory writes the other sees,
/// and images. we_vulkan_sync: events, queries, timeline semaphores, a
/// thread waiting for a queue while another ends that. we_vulkan_compute:
/// shaders, pipelines and descriptors. we_vulkan_draw: render passes and
/// rendering without them, by the pels they leave. we_vulkan_cts: chosen
/// cases of Khronos' conformance tests.
/// GCC and clang.
#[test]
fn we_vulkan_from_gcc() { check_vulkan_samples("gcc"); }

/// The same from clang.
#[test]
fn we_vulkan_from_clang() { check_vulkan_samples("clang"); }

fn check_vulkan_samples(compiler: &str) {
    if !can_run_vulkan() || !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    for sample in ["we_vulkan_test", "we_vulkan_memory", "we_vulkan_sync", "we_vulkan_compute", "we_vulkan_draw", "we_vulkan_cts"] {
        let exe = make_we_sample(sample, compiler, dir.path());
        for env in [("WARPINE_HIGH_MEMORY", "pool"), ("WARPINE_HIGH_MEMORY", "area"), ("WARPINE_GPU_COPIES", "1"), ("WARPINE_GPU", "off")] {
            let (out, code) = run_sample_args(&exe, &[], 60, &[("VK_DRIVER_FILES", LAVAPIPE), ("WARPINE_CRASH_DIALOG", "off"), env]);
            assert!(!out.contains("FAIL") && out.contains(&format!("{sample}: all checks passed")), "{compiler} {env:?}:\n{out}");
            assert_eq!(out.contains("skip: no Vulkan driver"), env.0 == "WARPINE_GPU", "{compiler} {env:?}:\n{out}");
            // Memory past 4 GB is the device's itself, and any other a copy.
            if sample == "we_vulkan_memory" && env.0 != "WARPINE_GPU" {
                assert_eq!(out.contains("mapped memory is the device's"), env.1 == "area", "{compiler} {env:?}:\n{out}");
            }
            assert_eq!(code, 0, "{compiler} {env:?}:\n{out}");
        }
    }
}

/// Run `program` with `args` in `home` until it says it waits, end the
/// graphics process of that session as a crash would, and read on.
fn run_and_lose_the_gpu(program: &str, args: &[&str], home: &Path) -> (String, i32) {
    use std::io::BufRead;
    let mut child = Command::new("timeout").arg("60").arg(warpine()).arg(program).args(args)
        .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .envs(PINNED_ENV.iter().copied()).env("VK_DRIVER_FILES", LAVAPIPE).envs(SOFTWARE_OPENGL).env("RUST_LOG", "warn").env("SDL_VIDEODRIVER", "dummy")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().expect("run warpine");
    let mut out = String::new();
    for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        out.push_str(&line);
        out.push('\n');
        if !line.contains("waiting to lose it") { continue; }
        // Its environment names this test's directory.
        let ours: Vec<u32> = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok())
            .filter(|pid| {
                let holds = |file: &str, text: &str| std::fs::read(format!("/proc/{pid}/{file}")).is_ok_and(|c| String::from_utf8_lossy(&c).contains(text));
                holds("cmdline", "--gpu-server") && holds("environ", home.to_str().unwrap())
            }).collect();
        assert_eq!(ours.len(), 1, "one graphics process a program: {ours:?}\n{out}");
        assert!(Command::new("kill").args(["-KILL", &ours[0].to_string()]).status().unwrap().success());
    }
    (out, child.wait().unwrap().code().unwrap_or(-1))
}

/// A graphics process that dies takes no program with it (ADR-0217): the
/// calls say the device is lost, and the next instance gets a new process,
/// on its own and in a package, which has to ask its anchor for that. A
/// package without the grant gets no Vulkan.
#[test]
fn we_vulkan_survives_its_process_and_needs_a_packages_grant() {
    if !can_run_vulkan() { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = make_we_sample("we_vulkan_test", compiler, dir.path());
    let home = |name: &str| {
        let home = dir.path().join(name);
        std::fs::create_dir_all(home.join("warpine/drive_c")).unwrap();
        std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        home
    };
    let lost = |(out, code): (String, i32)| {
        assert!(!out.contains("FAIL") && out.contains("the old device stays lost") && out.contains("vkDeviceWaitIdle"), "{out}");
        assert!(out.contains("we_vulkan_test: all checks passed") && code == 0, "exit {code}:\n{out}");
    };
    lost(run_and_lose_the_gpu(&exe, &["lost"], &home("alone")));
    let (out, code) = run_and_lose_the_gpu(&exe, &["crash"], &home("crash"));
    assert!(!out.contains("FAIL") && out.contains("a driver that crashes is a lost device") && code == 0, "exit {code}:\n{out}");

    let package = |name: &str, devices: &str| {
        let pkg = dir.path().join(format!("{name}-pkg"));
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::copy(&exe, pkg.join("VK.EXE")).unwrap();
        std::fs::write(pkg.join("WAP.TOML"), format!("[package]\nformat = \"6\"\nid = \"org.warpine.tests.{name}\"\nname = \"Vulkan\"\nversion = \"1\"\n\
                                                     program = \"VK.EXE\"\n[permissions]\ndevices = [{devices}]\n")).unwrap();
        let wap = dir.path().join(format!("{name}.wap"));
        let out = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
        assert!(out.status.success(), "wap build: {}", String::from_utf8_lossy(&out.stderr));
        wap.to_string_lossy().into_owned()
    };
    lost(run_and_lose_the_gpu(&package("vkyes", "\"gpu\""), &["lost"], &home("granted")));
    let (out, code) = run_and_lose_the_gpu(&package("vkno", ""), &["lost"], &home("kept"));
    assert!(out.contains("skip: no Vulkan driver here") && code == 0, "without the grant:\n{out}");
}

/// we_vulkan_window (ADR-0217): VK_WRP_pm_surface and a swapchain on a PM
/// window, on lavapipe: frames in the display's rhythm, a window that
/// changed its size, a new swapchain, a picture presented behind work that
/// waits for the program; its last picture in the window as the
/// golden has it, and all of it let go when the window is closed.
#[test]
fn gui_we_vulkan_presents_into_a_window() {
    if !can_run_vulkan() { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = make_we_sample("we_vulkan_window", compiler, dir.path());
    let (script, dump) = (dir.path().join("s.script"), dir.path().join("d.ppm"));
    std::fs::write(&script, format!("9000 dump {}\n9300 key alt+f4\n17000 quit\n", dump.display())).unwrap();
    let out = run_gui_script_env(&exe, &script, true, &[("VK_DRIVER_FILES", LAVAPIPE)]);
    assert!(!out.contains("FAIL") && out.contains("we_vulkan_window: all checks passed"), "{out}");
    assert!(out.contains("we_vulkan_window: closed, and Vulkan with it"), "{out}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the dump"));
    assert_matches_golden("we_vulkan_window", w, h, &rgb, true);
}

/// we_teapot (ADR-0217): the Utah teapot drawn by OpenGL, OpenGL ES and
/// Vulkan from one scene. All three pictures are held to one golden picture,
/// so they are the same one. In one process the three follow each other, and
/// the menu changes between them while the teapot turns.
#[test]
fn gui_we_teapot_is_one_picture_by_three_renderers() {
    if !can_run_vulkan() || !can_run_opengl() { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = make_we_sample("we_teapot", compiler, dir.path());
    let run = |tag: &str, args: &[&str], steps: &str, memory: &str| {
        let script = dir.path().join(format!("{tag}.script"));
        std::fs::write(&script, steps).unwrap();
        let env = [&[("VK_DRIVER_FILES", LAVAPIPE), ("WARPINE_HIGH_MEMORY", memory)][..], &SOFTWARE_OPENGL].concat();
        let out = run_gui_script_args(&exe, args, &script, true, &env);
        assert!(!out.contains("FAIL") && !out.contains("skip"), "{tag}:\n{out}");
        out
    };
    let shot = |tag: &str, args: &[&str], ms: u32, memory: &str| {
        let dump = dir.path().join(format!("{tag}.ppm"));
        let out = run(tag, args, &format!("{ms} dump {}\n{} key alt+f4\n25000 quit\n", dump.display(), ms + 300), memory);
        assert!(out.contains("we_teapot: all checks passed") && out.contains("we_teapot: closed"), "{tag}:\n{out}");
        assert_eq!(out.matches(" draws 30 frames").count(), if tag == "all" { 3 } else { 1 }, "{tag}:\n{out}");
        parse_ppm(&std::fs::read(&dump).expect("the dump"))
    };
    // Two at a time, and compared afterwards, one after the other.
    let (run, shot) = (&run, &shot);
    let shots = std::thread::scope(|s| {
        let singles = s.spawn(move || ["gl", "gles", "vulkan"].map(|tag| (tag, shot(tag, &["test", tag], 9000, "pool"))));
        let all = shot("all", &["test"], 18000, "area");
        // Drawn while the window grows (a double click on its title), too.
        let out = run("menu", &[], "5000 key f10\n5300 text r\n5600 text e\n8000 key f10\n8300 text r\n8600 text o\n11000 key f10\n11300 text r\n\
                                    11600 text v\n14000 dblclick 300 220\n16000 key alt+f4\n25000 quit\n", "pool");
        let started: Vec<_> = out.lines().filter_map(|l| l.strip_prefix("     ")?.split(':').next()).collect();
        assert_eq!(started, ["Vulkan", "OpenGL ES", "OpenGL", "Vulkan"], "{out}");
        assert!(out.contains("we_teapot: closed"), "{out}");
        singles.join().unwrap().into_iter().chain([("all", all)]).collect::<Vec<_>>()
    });
    for (tag, (w, h, rgb)) in shots {
        eprintln!("we_teapot by {tag}");
        assert_matches_golden("we_teapot", w, h, &rgb, tag == "gl");
    }
}

/// we_vulkan_triangle (ADR-0217): a triangle drawn by shaders turns in a PM
/// window, on lavapipe, and rests as the golden has it.
#[test]
fn gui_we_vulkan_turns_a_triangle() {
    if !can_run_vulkan() { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = make_we_sample("we_vulkan_triangle", compiler, dir.path());
    let (script, dump) = (dir.path().join("s.script"), dir.path().join("d.ppm"));
    std::fs::write(&script, format!("9000 dump {}\n9300 key alt+f4\n17000 quit\n", dump.display())).unwrap();
    let out = run_gui_script_env(&exe, &script, true, &[("VK_DRIVER_FILES", LAVAPIPE)]);
    assert!(!out.contains("FAIL") && out.contains("we_vulkan_triangle: all checks passed"), "{out}");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).expect("the dump"));
    assert_matches_golden("we_vulkan_triangle", w, h, &rgb, true);
}

/// we_gl_test (ADR-0217): OpenGL for a WE program built by GCC and clang,
/// with its high memory in the pool and in the area, the scene it ends with
/// as the 32-bit program's (`gui_opengl_in_a_window`), and with the user's
/// `WARPINE_GPU=off` none.
#[test]
fn gui_we_opengl_from_gcc() { check_we_opengl("gcc"); }

#[test]
fn gui_we_opengl_from_clang() { check_we_opengl("clang"); }

fn check_we_opengl(compiler: &str) {
    if !can_run_opengl() || !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = make_we_sample("we_gl_test", compiler, dir.path());
    std::thread::scope(|s| {
        for memory in ["pool", "area"] { let exe = &exe; s.spawn(move || check_opengl_scene(exe, &[("WARPINE_HIGH_MEMORY", memory)])); }
    });
    let script = dir.path().join("off.script");
    std::fs::write(&script, "3000 key alt+f4\n9000 quit\n").unwrap();
    let out = run_gui_script_env(&exe, &script, true, &[("WARPINE_GPU", "off")]);
    assert!(out.contains("skip gl_test: no OpenGL here") && out.contains("gl_test: closed"), "{out}");
}

/// we_gl_glu_test and we_gl_pgl_test (ADR-0217): GLU's calls into a WE
/// program, and the rest of PGL, built by GCC and clang, their pictures
/// those of the 32-bit programs.
#[test]
fn gui_we_glu_calls_the_program_back() { check_we_opengl_sample("gl_glu_test"); }

#[test]
fn gui_we_opengl_and_gpi_share_a_window() { check_we_opengl_sample("gl_pgl_test"); }

fn check_we_opengl_sample(sample: &str) {
    if !can_run_opengl() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let built: Vec<_> = [("gcc", "pool"), ("clang", "area")].into_iter().filter(|(c, _)| compiler_available(c)).map(|(compiler, memory)| {
        let to = dir.path().join(compiler);
        std::fs::create_dir(&to).unwrap();
        (make_we_sample(&format!("we_{sample}"), compiler, &to), memory)
    }).collect();
    std::thread::scope(|s| {
        for (exe, memory) in &built { s.spawn(move || check_opengl_sample(sample, exe, &[("WARPINE_HIGH_MEMORY", memory)])); }
    });
}

/// A program whose graphics process dies keeps running, and gets another
/// with its next context, on its own and in a package.
#[test]
fn we_opengl_survives_its_process() {
    if !can_run_opengl() { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = make_we_sample("we_gl_test", compiler, dir.path());
    let home = |name: &str| {
        let home = dir.path().join(name);
        std::fs::create_dir_all(home.join("warpine/drive_c")).unwrap();
        std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        home
    };
    let lost = |(out, code): (String, i32)| {
        assert!(!out.contains("FAIL") && out.contains("a new context has a new process") && out.contains("gl_test: all checks passed"), "{out}");
        assert!(out.contains("gl_test: closed") && code == 0, "exit {code}:\n{out}");
    };
    lost(run_and_lose_the_gpu(&exe, &["lost"], &home("alone")));
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(&exe, pkg.join("GL.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nformat = \"6\"\nid = \"org.warpine.tests.gl\"\nname = \"OpenGL\"\nversion = \"1\"\n\
                                         program = \"GL.EXE\"\n[permissions]\ndevices = [\"gpu\"]\n").unwrap();
    let wap = dir.path().join("gl.wap");
    let out = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(out.status.success(), "wap build: {}", String::from_utf8_lossy(&out.stderr));
    lost(run_and_lose_the_gpu(wap.to_str().unwrap(), &["lost"], &home("packed")));

    let exe = make_we_sample("we_gles_test", compiler, dir.path());
    let (out, code) = run_and_lose_the_gpu(&exe, &["lost"], &home("es"));
    assert!(!out.contains("FAIL") && out.contains("a new context has a new process") && out.contains("we_gles_test: closed") && code == 0, "exit {code}:\n{out}");
}

/// we_gles_test (ADR-0217): OpenGL ES 2.0 to 3.2 through EGL, its pels read
/// back, built by GCC and clang, with high memory in the pool and in the
/// area, and the triangle it ends with; none with `WARPINE_GPU=off`.
#[test]
fn gui_we_opengl_es_from_gcc() { check_we_opengl_es("gcc"); }

#[test]
fn gui_we_opengl_es_from_clang() { check_we_opengl_es("clang"); }

fn check_we_opengl_es(compiler: &str) {
    if !can_run_opengl() || !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let exe = make_we_sample("we_gles_test", compiler, dir.path());
    let shots = std::thread::scope(|s| {
        let runs = ["pool", "area"].map(|memory| {
            let (exe, dir) = (&exe, dir.path());
            s.spawn(move || {
                let (script, dump) = (dir.join(format!("{memory}.script")), dir.join(format!("{memory}.ppm")));
                std::fs::write(&script, format!("11000 dump {}\n11500 key alt+f4\n25000 quit\n", dump.display())).unwrap();
                let out = run_gui_script_env(exe, &script, true, &[&[("WARPINE_HIGH_MEMORY", memory)][..], &SOFTWARE_OPENGL].concat());
                assert!(!out.contains("FAIL") && !out.contains("skip") && out.contains("we_gles_test: all checks passed"), "{memory}:\n{out}");
                assert!(out.contains("we_gles_test: ended") && out.contains("we_gles_test: closed"), "{memory}:\n{out}");
                (parse_ppm(&std::fs::read(&dump).expect("the dump")), memory)
            })
        });
        runs.map(|r| r.join().unwrap())
    });
    for ((w, h, rgb), memory) in shots { assert_matches_golden("we_gles_test", w, h, &rgb, compiler == "gcc" && memory == "pool"); }
    let script = dir.path().join("off.script");
    std::fs::write(&script, "3000 key alt+f4\n9000 quit\n").unwrap();
    let out = run_gui_script_env(&exe, &script, true, &[("WARPINE_GPU", "off")]);
    assert!(out.contains("skip we_gles_test: no OpenGL ES here") && out.contains("we_gles_test: closed"), "{out}");
}

/// Build WE sample `name` in `dir` with `compiler`: its program's path.
fn make_we_sample(name: &str, compiler: &str, dir: &Path) -> String {
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    let out = Command::new("make").args(["-s", "-C", &format!("samples/{name}")]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make {name} ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    dir.join(name).with_extension("exe").to_string_lossy().into_owned()
}

/// we_vio_test (ADR-0180 addendum, part 17): a WE program's VIO, KBD and
/// MOU calls through os2/sub.h, arguments in WE's order reaching the
/// subsystems as Pascal stack slots: VioGetMode with the 64-bit
/// VIOMODEINFO, cells written and read back, the cursor, VioWrtTTY from
/// memory above 4 GB and with every pointer in the reservation area
/// (ADR-0213 addendum 2026-12-20), KbdGetStatus, KbdCharIn, the mouse. GCC
/// and clang.
fn we_vio_kbd_mou(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    we_vio_kbd_mou_from_gcc: we_vio_kbd_mou("gcc");
    we_vio_kbd_mou_from_clang: we_vio_kbd_mou("clang");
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
fn we_pm_program(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
        "we_pm_test: done 96/96"
    };
    assert!(!out.contains("FAIL") && out.contains(done), "{compiler}:\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");
}

tests! {
    we_pm_program_from_gcc: we_pm_program("gcc");
    we_pm_program_from_clang: we_pm_program("clang");
}

/// we_xproc_test (round eight W4, ADR-0188 addendum 10): two WE programs
/// on the session's desktop server; the parent's WinSendMsg, WinPostMsg
/// and WinBroadcastMsg(HWND_DESKTOP) give the child's window procedure
/// parameters past 32 bits whole (desktop protocol 30), and the child's
/// MRESULT past 32 bits comes back whole (round nine W2, protocol 31).
/// GCC and clang.
fn we_programs_pass_whole_mparams_to_each_other(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_xproc_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_xproc_test.exe");
    let script = dir.path().join("session.script");
    std::fs::write(&script, "20000 quit\n").unwrap();
    let out = run_gui_script_env(exe.to_str().unwrap(), &script, true, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("we_xproc_test: done 11/11"), "{compiler}:\n{out}");
}

tests! {
    we_programs_pass_whole_mparams_to_each_other_from_gcc: we_programs_pass_whole_mparams_to_each_other("gcc");
    we_programs_pass_whole_mparams_to_each_other_from_clang: we_programs_pass_whole_mparams_to_each_other("clang");
}

/// we_callin_test (round thirty): the calls Warpine makes into a WE program
/// that no other WE sample checks, each a System V call with its
/// structures at the program's width: WM_MINMAXFRAME's SWP (from
/// WinSetWindowPos and WinSetMultWindowPos), a subclassed frame's
/// WM_QUERYFRAMECTLCOUNT / WM_FORMATFRAME, WM_PRESPARAMCHANGED,
/// WinSendDlgItemMsg, the help hook, the message-control hook's seven
/// arguments, a message dispatched by interest, the journal-playback
/// hook's QMSG, the check-filter and message-input hooks', the
/// device-context hook, the seven hook kinds Warpine calls for no program refused,
/// WM_DDE_INITIATE / WM_DDE_INITIATEACK with a DDEINIT at 64
/// bits (it was the 32-bit one), a notebook's BKN_PAGESELECTED and a user
/// button's BN_PAINT. GCC and clang.
fn we_program_is_called_with_its_structures_at_64_bits(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_callin_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_callin_test.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("we_callin_test: done 33/33"), "{compiler} (exit {code:?}):\n{out}");
}

tests! {
    we_program_is_called_with_its_structures_at_64_bits_from_gcc: we_program_is_called_with_its_structures_at_64_bits("gcc");
    we_program_is_called_with_its_structures_at_64_bits_from_clang: we_program_is_called_with_its_structures_at_64_bits("clang");
}

/// The test engine (ADR-0215), built in `dir`; `None` where it cannot be.
fn test_engine(dir: &Path) -> Option<PathBuf> {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make || !compiler_available("gcc") { return None; }
    let vars = [shared_sdk::build("gcc"), shared_sdk::READY.to_string(), format!("BUILD={}", dir.display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_test_engine", "CC=gcc"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Some(dir.join("we_test_engine.dll"))
}

/// `engine` in a package of its own, `org.example.engine`, in `dir`.
fn engine_package(dir: &Path, engine: &Path) -> PathBuf {
    let tree = dir.join("pkg");
    std::fs::create_dir(&tree).unwrap();
    std::fs::copy(engine, tree.join("ENGINE.DLL")).unwrap();
    std::fs::write(tree.join("WAP.TOML"), "[package]\nformat = \"5\"\nid = \"org.example.engine\"\nname = \"E\"\nversion = \"1\"\n\
        program = \"ENGINE.DLL\"\n[input-engine]\nlanguages = [\"ja\"]\n").unwrap();
    let package = dir.join("engine.wap");
    let out = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&tree).arg("-o").arg(&package).output().expect("run wap");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    package
}

/// `warpine --try-engine` of `engine` in a session of its own in `dir`.
fn trial(dir: &Path, engine: &Path) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.arg("60").arg(warpine()).arg("--try-engine").arg(engine).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .env("XDG_RUNTIME_DIR", dir).env("XDG_DATA_HOME", dir).env("XDG_STATE_HOME", dir.join("state")).stdin(Stdio::piped()).stdout(Stdio::piped());
    cmd
}

/// What an engine is asked and answers, through the launcher and the input
/// service (ADR-0215): words converted, a key passed on, a password's keys
/// never told, and an engine that hangs, ends or talks nonsense given up,
/// its keys passed on, and another started. The answers' times are held to
/// the round's budget.
#[test]
fn an_input_method_engine_is_asked_through_the_service() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(engine) = test_engine(dir.path()) else { return };
    // The C interface by itself.
    let checked = Command::new("timeout").arg("30").arg(warpine()).arg(engine.with_extension("exe")).envs(PINNED_ENV.iter().copied())
        .env("XDG_RUNTIME_DIR", dir.path()).env("XDG_DATA_HOME", dir.path()).output().expect("run warpine");
    let said = String::from_utf8_lossy(&checked.stdout);
    assert!(checked.status.success() && !said.contains("FAIL") && said.matches("ok: ").count() == 19, "{said}");
    let once = |steps: &str| {
        let mut child = trial(dir.path(), &engine).spawn().expect("run warpine");
        child.stdin.take().unwrap().write_all(steps.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success(), "{text}");
        text
    };
    // An engine has a real second: on a machine that stalls one may be given
    // up that the steps do not end, and then they are run again.
    let run = |steps: &str, ended: usize| {
        let mut text = String::new();
        for _ in 0..3 {
            text = once(steps);
            if text.matches("the engine is gone").count() == ended { break; }
        }
        text
    };
    let text = run("engine\nfocus text\ntext nihonkyou\nkey space\nkey space\nkey enter\ntext ka\nkey left\nfocus password\ntext pw\n\
                    focus text\nkey f1\nkey f12\nkey f8\nkey f9\nengine\nkey a\nkey f10\nengine\nkey f11\nfocus none\nkey a\n", 3);
    let (lines, _) = text.trim_end().rsplit_once('\n').unwrap();
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines[2..], [
        "key n: taken, composes n with the cursor at 1, mode あ",
        "key i: taken, composes ni with the cursor at 2, mode あ",
        "key h: taken, composes nih with the cursor at 3, mode あ",
        "key o: taken, composes niho with the cursor at 4, mode あ",
        "key n: taken, composes nihon with the cursor at 5, mode あ",
        "key k: taken, composes nihonk with the cursor at 6, mode あ",
        "key y: taken, composes nihonky with the cursor at 7, mode あ",
        "key o: taken, composes nihonkyo with the cursor at 8, mode あ",
        "key u: taken, composes nihonkyou with the cursor at 9, mode あ",
        "key space: taken, composes (日本)[今日] with the cursor at 4, offers 今日 京 きょう and chose 今日, mode あ",
        "key space: taken, composes (日本)[京] with the cursor at 3, offers 今日 京 きょう and chose 京, mode あ",
        "key enter: taken, commits 日本京, mode A",
        "key k: taken, composes k with the cursor at 1, mode あ",
        "key a: taken, composes ka with the cursor at 2, mode あ",
        "key left: passed on, commits ka, mode A",
        "focus password: passed on, mode A",
        "key p: passed on",
        "key w: passed on",
        "focus text: passed on, mode A",
        // 16 keys were told to it: not the password's two.
        "key f1: taken, commits 16, mode A",
        "key f12: taken, commits two, mode A",
        // ERROR_NO_PROC_SLOTS: an engine starts no program.
        "key f8: taken, commits 89, mode A",
        "the engine is gone",
        "key f9: passed on",
        "an engine is ready",
        "key a: taken, composes a with the cursor at 1, mode あ",
        "the engine is gone",
        "key f10: passed on",
        "an engine is ready",
        "the engine is gone",
        "key f11: passed on",
        "focus none: passed on",
        "key a: passed on",
    ], "{text}");
    // The budget (ADR-0215 addendum): half of the keys within 10 ms.
    let text = run(&format!("engine\nfocus text\n{}", "text kaka\nkey space\nkey enter\n".repeat(50)), 0);
    let last = text.trim_end().lines().last().unwrap();
    let middle: u32 = last.strip_prefix("300 keys, answered in ").and_then(|l| l.split_once(' ')).and_then(|(n, _)| n.parse().ok()).expect(last);
    assert!(middle < 10_000, "{last}");
}

/// The code lookup engine (apps/codeinput), built in `dir` from the Rust
/// SDK; `None` where it cannot be.
fn lookup_engine(dir: &Path) -> Option<PathBuf> {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !guest_rust_toolchain("the code lookup engine") { return None; }
    install_rust_tool("codeinput", "all", dir, dir);
    Some(dir.join("codeinput.dll"))
}

/// `warpine --try-engine ENGINE` given `steps` in `dir`: what it printed.
fn tried(dir: &Path, engine: &Path, steps: &str) -> String {
    let mut child = trial(dir, engine).spawn().expect("run warpine");
    child.stdin.take().unwrap().write_all(steps.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// What `engine` says on its error output up to `last`, given `steps` in
/// `dir`; then it is ended, as the trial would wait a minute for another.
fn heard(dir: &Path, engine: &Path, var: Option<(&str, &str)>, steps: &str, last: &str) -> String {
    let mut child = trial(dir, engine).envs(var).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().expect("run warpine");
    let _ = child.stdin.as_mut().unwrap().write_all(steps.as_bytes());
    let (mut from, mut said) = (std::io::BufReader::new(child.stderr.take().unwrap()), String::new());
    while !said.contains(last) && from.read_line(&mut said).is_ok_and(|n| n != 0) {}
    // SAFETY: kill(2) on a child of this test, not yet waited for.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM); }
    let _ = child.wait();
    assert!(said.contains(last), "no {last:?} in:\n{said}");
    said
}

/// The test engine's F7 answer `told` of a package on `drive`: it reached
/// nothing, and what it wrote in its own folder is on no drive.
fn assert_kept_in(told: &str, drive: &Path) {
    assert!(!told.contains("read 0 ") && !told.contains("write 0 ") && told.contains(" net 0 ") && !told.contains("bus 0 "), "{told}");
    assert!(told.contains("pipe 0 queue 0 memory 0"), "a session of its own: {told}");
    assert!(told.contains("keep 0 "), "a folder of its own: {told}");
    assert!(!drive.join("ENGINE.OUT").exists());
    let data = drive.join("WARPINE/DATA/org.example.engine");
    assert!(data.is_dir() && !data.join("KEPT.TXT").exists(), "seen by no other program");
}

/// An engine in a package (ADR-0215 stage 3) reaches nothing that could take
/// what is typed further: none of the user's files, no network, no bus, no
/// program, and none of the names the session's other programs share. The
/// same engine as a plain program, which only its writer names, is the
/// control. Nothing but the launcher starts the package.
#[test]
fn an_input_method_engines_package_can_tell_nobody() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(engine) = test_engine(dir.path()) else { return };
    let drive = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::write(drive.join("ENGINE.TXT"), "private").unwrap();
    let package = engine_package(dir.path(), &engine);

    // The plain engine makes the session's names, and stays while the
    // others are asked.
    let mut holder = trial(dir.path(), &engine).spawn().expect("run warpine");
    let mut steps = holder.stdin.take().unwrap();
    steps.write_all(b"engine\nfocus text\nkey f7\n").unwrap();
    let mut said = std::io::BufReader::new(holder.stdout.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("key f7") {
        line.clear();
        assert_ne!(std::io::BufRead::read_line(&mut said, &mut line).unwrap(), 0, "the plain engine answered");
    }
    assert!(line.contains("commits read 0 write 0 keep 0 net 1 bus 0 pipe 0 queue 0 memory 0"), "{line}");
    let ask = "engine\nfocus text\nkey f7\nkey f8\n";
    let another = tried(dir.path(), &engine, ask);
    assert!(another.contains("pipe 231 queue 332 memory 183"), "the session's names are taken: {another}");
    std::fs::remove_file(drive.join("ENGINE.OUT")).unwrap();
    let packaged = tried(dir.path(), &package, ask);
    drop(steps);
    let _ = holder.wait();
    assert!(packaged.contains("an engine is ready"), "{packaged}");
    let told = packaged.lines().find(|l| l.starts_with("key f7")).unwrap_or_else(|| panic!("{packaged}"));
    assert_kept_in(told, &drive);
    assert!(packaged.contains("key f8: taken, commits 89"), "it starts no program: {packaged}");

    // What the user allows a package of its ID is not the engine's.
    let settings = dir.path().join("settings.toml");
    std::fs::write(&settings, "[package-1]\nid = \"org.example.engine\"\nallow = [\"C::rw\", \"network:client\"]\n").unwrap();
    let mut asked = trial(dir.path(), &package).env("WARPINE_SETTINGS_FILE", &settings).spawn().expect("run warpine");
    asked.stdin.take().unwrap().write_all(ask.as_bytes()).unwrap();
    let said = String::from_utf8(asked.wait_with_output().unwrap().stdout).unwrap();
    assert_kept_in(said.lines().find(|l| l.starts_with("key f7")).unwrap_or_else(|| panic!("{said}")), &drive);

    // Another version of it is tried without being installed, and takes the
    // installed one's place by the command (ADR-0232).
    let installed = drive.join("WARPINE/APPS/ENGINE.WAP");
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::copy(&package, &installed).unwrap();
    let (tree, two) = (dir.path().join("pkg"), dir.path().join("two.wap"));
    let manifest = std::fs::read_to_string(tree.join("WAP.TOML")).unwrap().replace("version = \"1\"", "version = \"2\"");
    std::fs::write(tree.join("WAP.TOML"), manifest).unwrap();
    assert!(Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&tree).arg("-o").arg(&two).status().expect("run wap").success());
    let text = tried(dir.path(), &two, "engine\n");
    assert!(text.contains("an engine is ready"), "{text}");
    let out = Command::new(warpine()).arg("--update-package").arg(&two).envs(PINNED_ENV.iter().copied())
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).output().expect("run warpine");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(&installed).unwrap(), std::fs::read(&two).unwrap());

    // Without its sandbox it does not run at all.
    for var in [("WARPINE_NAMESPACES", "off"), ("WARPINE_SANDBOX", "off"), ("WARPINE_NAMESPACES_FAIL", "1")] {
        heard(dir.path(), &package, Some(var), "engine\n", "does not run without");
    }
    // Its crash report holds nothing it worked on; the plain program's does.
    let report = heard(dir.path(), &package, None, "engine\nfocus text\nkey f6\n", "left out");
    assert!(report.contains("Crash Dump") && !report.contains("Registers") && !report.contains("EIP"), "{report}");
    heard(dir.path(), &engine, None, "engine\nfocus text\nkey f6\n", "Registers");
    // Nor is any other file one: a program, though of the same source, a
    // DLL that exports no engine, a 32-bit program.
    const NO_ENGINE: &str = "an input method engine is a WE DLL";
    heard(dir.path(), &engine.with_extension("exe"), None, "engine\n", NO_ENGINE);
    let sdk = |file: &str| shared_sdk::folder("gcc").join("we").join(file);
    let bare = dir.path().join("bare.dll");
    let out = Command::new(env!("CARGO_BIN_EXE_lx_link")).args(["--we", "--dll", "--export", "check"]).arg(sdk("dll0.o"))
        .arg(dir.path().join("we_test_engine.o")).arg(sdk("libos2c.a")).arg("-o").arg(&bare).output().expect("run lx-link");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    heard(dir.path(), &bare, None, "engine\n", "the DLL exports no WrpImeEngine");
    if sample_exists("samples/hello/hello.exe") {
        heard(dir.path(), Path::new(&sample_path("samples/hello/hello.exe")), None, "engine\n", NO_ENGINE);
    }

    let alone = Command::new("timeout").arg("30").arg(warpine()).arg(&package).envs(PINNED_ENV.iter().copied())
        .env("XDG_RUNTIME_DIR", dir.path()).env("XDG_DATA_HOME", dir.path()).output().expect("run warpine");
    assert_eq!(alone.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&alone.stderr).contains("which the desktop starts"), "{}", String::from_utf8_lossy(&alone.stderr));
}

/// What an engine's package learns (ADR-0227) is there after a restart, in
/// a folder of the state directory and on no drive; the user clears it, an
/// engine that is running keeping no way to write it again. No drive is mapped
/// into it, and where drive C holds the state directory nothing is kept.
#[test]
fn what_an_input_method_engine_learns_is_kept_for_it_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(engine) = test_engine(dir.path()) else { return };
    let drive = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::write(drive.join("ENGINE.TXT"), "private").unwrap();
    let package = engine_package(dir.path(), &engine);
    let ask = "engine\nfocus text\nkey f7\n";
    let told = |said: &str| said.lines().rfind(|l| l.starts_with("key f7")).unwrap_or_else(|| panic!("{said}")).to_string();
    let all = dir.path().join("state/warpine-engine-data");
    let kept = all.join("org.example.engine/KEPT.TXT");
    for before in ["kept 0", "kept 1"] {
        let line = told(&tried(dir.path(), &package, ask));
        assert_kept_in(&line, &drive);
        assert!(line.contains(before) && kept.exists(), "{line}");
    }
    let clear = |args: &[&str]| {
        let out = Command::new(warpine()).arg("--clear-engine-data").args(args).envs(PINNED_ENV.iter().copied())
            .env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_DATA_HOME", dir.path()).output().expect("run warpine");
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    assert_eq!(clear(&[]).0, Some(2));
    assert_eq!(clear(&["../warpine"]).0, Some(1));

    // Cleared under an engine that runs: it can keep nothing any more.
    let mut child = trial(dir.path(), &package).spawn().expect("run warpine");
    let mut steps = child.stdin.take().unwrap();
    let mut said = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut answer = |keys: &[u8]| {
        steps.write_all(keys).unwrap();
        let mut line = String::new();
        while !line.starts_with("key f7") {
            line.clear();
            assert_ne!(std::io::BufRead::read_line(&mut said, &mut line).unwrap(), 0, "the engine answered");
        }
        line
    };
    let line = answer(ask.as_bytes());
    assert!(line.contains("kept 1"), "{line}");
    let (code, text) = clear(&["org.example.engine"]);
    assert!(code == Some(0) && text.contains("is deleted"), "{text}");
    let line = answer(b"key f7\n");
    assert!(!line.contains("keep 0 "), "{line}");
    drop(steps);
    let _ = child.wait();
    assert_eq!(std::fs::read_dir(&all).unwrap().count(), 0, "nothing is left of it");
    assert!(clear(&["org.example.engine"]).1.contains("kept nothing"));

    // A drive mapped to the engines' folder, or inside it, is refused.
    if sample_exists("samples/hello/hello.exe") {
        let settings = dir.path().join("settings.toml");
        for folder in [all.clone(), all.join("org.example.other")] {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(&settings, format!("[settings]\nformat = \"1\"\n[drive-D]\npath = \"{}\"\n", folder.display())).unwrap();
            let out = Command::new("timeout").arg("30").arg(warpine()).arg(sample_path("samples/hello/hello.exe")).envs(PINNED_ENV.iter().copied())
                .env("WARPINE_SETTINGS_FILE", &settings).env("RUST_LOG", "warn").env("XDG_RUNTIME_DIR", dir.path())
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).output().expect("run warpine");
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(said.contains("not mounted"), "{}: {said}", folder.display());
            let out = Command::new(warpine()).args(["--settings", "map-drive", "D:"]).arg(&folder).envs(PINNED_ENV.iter().copied())
                .env("WARPINE_SETTINGS_FILE", dir.path().join("mapped.toml")).env("XDG_RUNTIME_DIR", dir.path())
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).output().expect("run warpine");
            assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("Warpine's own"),
                    "{}: {}", folder.display(), String::from_utf8_lossy(&out.stderr));
        }
    }

    // The state directory on drive C.
    let state = drive.join("STATE");
    for _ in 0..2 {
        let mut child = trial(dir.path(), &package).env("XDG_STATE_HOME", &state).spawn().expect("run warpine");
        child.stdin.take().unwrap().write_all(ask.as_bytes()).unwrap();
        let line = told(&String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap());
        assert_kept_in(&line, &drive);
        assert!(line.contains("kept 0") && !state.join("warpine-engine-data/org.example.engine").exists(), "{line}");
    }
}

/// The code lookup engine asked through the service (ADR-0215, decision 8):
/// a character by its code point and by its UTF-8 bytes, and a code that
/// names none. It shows the Rust SDK's engine interface at work.
#[test]
fn the_code_lookup_engine_types_a_character_by_its_code() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(engine) = lookup_engine(dir.path()) else { return };
    let mut child = trial(dir.path(), &engine).spawn().expect("run warpine");
    child.stdin.take().unwrap().write_all(b"engine\nfocus text\ntext 4e2d\nkey space\nkey shift+space\ntext e4b8ad\nchoose 0\n\
        key shift+space\ntext d800\nkey enter\nkey esc\nkey x\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    // It and the engine's process left their session (review 2026-12-27:
    // the trial's record stayed). The engine ends a moment later.
    let uid = { use std::os::unix::fs::MetadataExt; std::fs::metadata(dir.path()).unwrap().uid() };
    let session = dir.path().join(format!("warpine-pipes-{uid}"));
    let members = || std::fs::read_dir(&session).map_or(0, |d| d.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("p-")).count());
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while members() != 0 && std::time::Instant::now() < until { std::thread::sleep(Duration::from_millis(50)); }
    assert_eq!(members(), 0, "records left in {}", session.display());
    let (lines, _) = text.trim_end().rsplit_once('\n').unwrap();
    assert_eq!(lines.lines().collect::<Vec<_>>(), [
        "an engine is ready",
        "focus text: passed on, mode U+",
        "key 4: taken, composes 4 with the cursor at 1, mode U+",
        "key e: taken, composes [4E] with the cursor at 2, offers N and chose N, mode U+",
        "key 2: taken, composes [4E2] with the cursor at 3, offers Ӣ and chose Ӣ, mode U+",
        "key d: taken, composes [4E2D] with the cursor at 4, offers 中 and chose 中, mode U+",
        "key space: taken, commits 中, mode U+",
        "key shift+space: taken, mode UTF-8",
        "key e: taken, composes E with the cursor at 1, mode UTF-8",
        "key 4: taken, composes E4 with the cursor at 2, mode UTF-8",
        "key b: taken, composes E4B with the cursor at 3, mode UTF-8",
        "key 8: taken, composes E4B8 with the cursor at 4, mode UTF-8",
        "key a: taken, composes E4B8A with the cursor at 5, mode UTF-8",
        "key d: taken, composes [E4B8AD] with the cursor at 6, offers 中 and chose 中, mode UTF-8",
        "choose 0: taken, commits 中, mode UTF-8",
        "key shift+space: taken, mode U+",
        "key d: taken, composes D with the cursor at 1, mode U+",
        "key 8: taken, composes [D8] with the cursor at 2, offers Ø and chose Ø, mode U+",
        "key 0: taken, composes [D80] with the cursor at 3, offers \u{D80} and chose \u{D80}, mode U+",
        "key 0: taken, composes D800 with the cursor at 4, mode U+",
        "key enter: taken, composes D800 with the cursor at 4, mode U+",
        "key esc: taken, mode U+",
        "key x: passed on, mode U+",
    ], "{text}");
    // As its package, installed and named by its ID (stage 3).
    install_rust_tool("codeinput", "install-package", dir.path(), &dir.path().join("warpine/drive_c"));
    let text = tried(dir.path(), Path::new("org.warpine.codeinput"), "engine\nfocus text\ntext 6f22\nkey space\n");
    assert!(text.contains("key space: taken, commits 漢, mode U+"), "{text}");
}

/// The table lookup engine (ADR-0228) as its packages, installed and named by
/// their IDs: each types by its own table, and so does one a user makes.
#[test]
fn the_table_engine_types_by_the_table_of_its_package() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !guest_rust_toolchain("the table lookup engine") { return; }
    install_rust_tool("tableinput", "install-package", dir.path(), &dir.path().join("warpine/drive_c"));
    for (id, steps, said) in [
        ("array30", "text if\nkey space\nkey 3\n", ["key space: taken, composes [8⇡4-] with the cursor at 4, offers 針 羊 并 and chose 針, mode 行30, keys 1234567890",
                                                     "key 3: taken, commits 并, mode 行30"]),
        ("array40", "text aadd\ntext [\n", ["key [: taken, commits 刓, mode 行40", "key a: taken, composes 1- with the cursor at 2, offers 一 and chose 一, mode 行40, keys '[]-=\"{}_"]),
        ("cangjie3", "text om\nkey space\nkey 2\n", ["key o: taken, composes 人 with the cursor at 1, offers 人 and chose 人, mode 倉3, keys 123456789",
                                                      "key 2: taken, commits 仜, mode 倉3"]),
        ("cangjie5", "text om\nkey space\nkey esc\ntext hqi\nkey enter\n", ["key o: taken, composes 人 with the cursor at 1, offers 人 and chose 人, mode 倉5, keys 123456789",
                                                                       "key enter: taken, commits 我, mode 倉5"]),
        ("cangjie3", "text hqi\nkey enter\nkey shift+space\n", ["key enter: taken, commits 我, mode 倉3", "key shift+space: taken, mode 全倉3"]),
    ] {
        let text = tried(dir.path(), Path::new(&format!("org.warpine.{id}")), &format!("engine\nfocus text\n{steps}"));
        for line in said { assert!(text.lines().any(|l| l == line), "{id}: no {line}\n{text}"); }
    }
    // A user's own table.
    let table = dir.path().join("my.cin");
    std::fs::write(&table, "%selkey 12\n%keyname begin\nx X\n%keyname end\n%chardef begin\nxx smile\nxx laugh\n%chardef end\n").unwrap();
    let out = Command::new("make").arg("-C").arg(env!("CARGO_MANIFEST_DIR")).args(["-C", "apps/tableinput", "own-package", "ID=org.example.mine", "MODE=M"])
        .arg(format!("TABLE={}", table.display())).arg(format!("BUILD={}", dir.path().display())).output().expect("make");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = tried(dir.path(), &dir.path().join("own.wap"), "engine\nfocus text\ntext xx2\n");
    assert!(text.contains("key 2: taken, commits laugh"), "{text}");
    assert!(text.contains("mode M, keys 12"), "{text}");
    // What cannot be packed is refused with a reason.
    std::fs::write(dir.path().join("big5.cin"), b"%chardef begin\na \xA4\x40\n%chardef end\n").unwrap();
    for (table, name, why) in [("big5.cin", "Mine", "not in UTF-8"), ("my.cin", "R&D", "without quotes"), ("my.cin", "It's", "without quotes"), ("tableinput.dll", "Mine", "")] {
        let out = Command::new("make").args(["-C", concat!(env!("CARGO_MANIFEST_DIR"), "/apps/tableinput"), "own-package", "ID=org.example.mine"])
            .arg(format!("NAME={name}")).arg(format!("TABLE={}", dir.path().join(table).display())).arg(format!("BUILD={}", dir.path().display())).output().expect("make");
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stdout).contains(why), "{table} {name}: {out:?}");
    }
    // One without a code is no engine, and says why.
    let plain = dir.path().join("warpine/drive_c/PLAIN");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::copy(dir.path().join("tableinput.dll"), plain.join("TABLEIN.DLL")).unwrap();
    std::fs::write(plain.join("TABLE.CIN"), "%gen_inp\n").unwrap();
    heard(dir.path(), &plain.join("TABLEIN.DLL"), None, "engine\n", "TABLE.CIN: Empty");
}

/// The Bopomofo engine's package (ADR-0229), built in `dir`; `None` where it
/// cannot be, and without libchewing (`./vendor/setup_chewing.sh`).
fn bopomofo(dir: &Path) -> Option<PathBuf> {
    if !Path::new("vendor/chewing/state").exists() {
        println!("skip: no vendor/chewing (./vendor/setup_chewing.sh)");
        return None;
    }
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !guest_rust_toolchain("the Bopomofo engine") { return None; }
    install_rust_tool("bopomofo", "package", dir, dir);
    Some(dir.join("bopomofo.wap"))
}

/// The Pinyin engine's package (ADR-0230), built in `dir`; `None` where it
/// cannot be.
fn pinyin(dir: &Path) -> Option<PathBuf> {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !guest_rust_toolchain("the Pinyin engine") { return None; }
    install_rust_tool("pinyin", "package", dir, dir);
    Some(dir.join("pinyin.wap"))
}

/// The Japanese engine's package (ADR-0241), built in `dir`; `None` where it
/// cannot be, and without Mozc's dictionary (`./vendor/setup_mozc.sh`).
fn japanese(dir: &Path) -> Option<PathBuf> {
    if !Path::new("vendor/mozc/state").exists() {
        println!("skip: no vendor/mozc (./vendor/setup_mozc.sh)");
        return None;
    }
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !guest_rust_toolchain("the Japanese engine") { return None; }
    install_rust_tool("japanese", "package", dir, dir);
    Some(dir.join("japanese.wap"))
}

/// The Japanese engine (ADR-0241) as its package, with Mozc's dictionary: a
/// sentence, another choice that comes first after a restart, what goes to
/// the program. The rest of its behaviour is tested on the host
/// (`input::sdk_tests`).
#[test]
fn the_japanese_engine_types_and_learns() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(package) = japanese(dir.path()) else { return };
    let typed = |steps: &str, lines: &[&str]| {
        let text = tried(dir.path(), &package, &format!("engine\nfocus text\n{steps}"));
        for line in lines { assert!(text.lines().any(|l| l == *line), "no {line}\n{text}"); }
    };
    typed("text kyouhaiitenkidesune\nkey space\nkey enter\nkey enter\nkey ctrl+c\n", &[
        "key enter: taken, commits 今日はいい天気ですね, mode あ",
        "key enter: passed on, mode あ",
        "key ctrl+c: passed on, mode あ",
    ]);
    typed("text kaki\nkey space\nkey space\nkey enter\n", &[]);
    let file = std::fs::read_to_string(dir.path().join("state/warpine-engine-data/org.warpine.japanese/LEARNED.DAT")).expect("the file of what was chosen");
    let chosen = file.lines().find_map(|l| l.strip_prefix("かき\t")).unwrap_or_else(|| panic!("{file}"));
    typed("text kaki\nkey space\nkey enter\n", &[&format!("key enter: taken, commits {chosen}, mode あ")]);
}

/// The Pinyin engine (ADR-0230) as its package: a sentence, a phrase put
/// together of single words and kept, what goes to the program, and a
/// damaged file of learned words is as none. The rest of its behaviour is
/// tested on the host (`input::sdk_tests`).
#[test]
fn the_pinyin_engine_types_and_learns() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(package) = pinyin(dir.path()) else { return };
    let typed = |steps: &str, lines: &[&str]| {
        let text = tried(dir.path(), &package, &format!("engine\nfocus text\n{steps}"));
        for line in lines { assert!(text.lines().any(|l| l == *line), "no {line}\n{text}"); }
    };
    typed("text nihao\nkey space\nkey enter\nkey ctrl+c\ntext xi'an\nkey esc\n", &[
        "key space: taken, commits 你好, mode 拼",
        "key enter: passed on, mode 拼",
        "key ctrl+c: passed on, mode 拼",
        "key esc: taken, mode 拼",
    ]);
    typed("text zhangtaiji\nkey 3\nkey 1\n", &[]);
    let learned = dir.path().join("state/warpine-engine-data/org.warpine.pinyin/LEARNED.DAT");
    let file = std::fs::read_to_string(&learned).expect("the file of learned words");
    let phrase = file.lines().find_map(|l| l.strip_prefix("zhang tai ji\t")).unwrap_or_else(|| panic!("{file}")).split('\t').next().unwrap();
    let said = format!("key space: taken, commits {phrase}, mode 拼");
    typed("text zhangtaiji\nkey space\n", &[&said]);
    std::fs::write(&learned, &file[..file.len() - 4]).unwrap();
    let text = tried(dir.path(), &package, "engine\nfocus text\ntext zhangtaiji\nkey space\n");
    assert!(text.contains("key space: taken, commits ") && !text.lines().any(|l| l == said), "{text}");
    // A newer engine's file (ADR-0252) stays as it is, whatever is typed.
    let newer = format!("WPY2{}", &file[4..]);
    std::fs::write(&learned, &newer).unwrap();
    typed("text zhangtaiji\nkey 3\nkey 1\ntext nihao\nkey space\n", &["key space: taken, commits 你好, mode 拼"]);
    assert_eq!(std::fs::read_to_string(&learned).unwrap(), newer);
    assert!(!learned.with_extension("NEW").exists());
}

/// The words an old release's engines learned are offered by today's
/// (ADR-0252).
#[test]
fn what_an_old_release_learned_is_offered() {
    use std::ffi::OsStr;
    let dir = tempfile::tempdir().expect("tempdir");
    let (Some(pinyin), Some(bopomofo)) = (pinyin(dir.path()), bopomofo(dir.path())) else { return };
    let japanese = japanese(dir.path());
    for release in super::old_data::RELEASES {
        let home = super::old_data::Home::of(release);
        let words = std::fs::read_to_string(home.path("state/warpine-engine-data/org.warpine.pinyin/LEARNED.DAT")).expect("the learned words");
        let phrase = words.lines().find_map(|l| l.strip_prefix("zhang tai ji\t")).expect("the phrase").split('\t').next().unwrap();
        // The Japanese engine is one from v0.8.0 on.
        let chosen = std::fs::read_to_string(home.path("state/warpine-engine-data/org.warpine.japanese/LEARNED.DAT")).ok();
        let chosen = chosen.as_deref().map(|f| f.lines().find_map(|l| l.strip_prefix("かき\t")).unwrap_or_else(|| panic!("{f}")));
        let mut tries = vec![(&pinyin, "text zhangtaiji\nkey space\n", phrase), (&bopomofo, "text hk4g4\nkey enter\n", "側室")];
        tries.extend(japanese.as_ref().zip(chosen).map(|(engine, word)| (engine, "text kaki\nkey space\nkey enter\n", word)));
        for (engine, keys, commits) in tries {
            let mut child = home.command(&[OsStr::new("--try-engine"), engine.as_os_str()]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("run warpine");
            child.stdin.take().unwrap().write_all(format!("engine\nfocus text\n{keys}").as_bytes()).unwrap();
            let text = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
            assert!(text.contains(&format!("taken, commits {commits}, mode ")), "{release}, {}:\n{text}", engine.display());
        }
    }
}

/// The desktop an old release left, shown by today's Workplace Shell
/// (ADR-0252): no object is lost, and all opens afterwards.
#[test]
fn gui_an_old_releases_desktop_comes_up() {
    if !can_run("samples/kept_data_test/kept_data_test.exe") || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (_, shell) = install_the_shell(dir.path());
    let objects = |home: &super::old_data::Home| -> Vec<String> {
        let profile = std::fs::read_to_string(home.drive_c().join("OS2/OS2.INI")).expect("the user profile");
        // What is in them: a title of each kind.
        for title in ["Kept Folder", "Kept Program", "Text Editor", "System Setup", "Trash Bin", "LaunchPad"] {
            assert!(profile.contains(title), "no {title}:\n{profile}");
        }
        let records = profile.split("[\"WrpWPS:Objects\"]\n").nth(1).expect("the desktop's objects").split("\n[").next().unwrap();
        records.lines().map(|l| l.split(" = ").next().unwrap().to_string()).collect()
    };
    for release in super::old_data::RELEASES {
        let home = super::old_data::Home::of(release);
        let before = objects(&home);
        let place = home.drive_c().join("WARPINE/SHELL");
        std::fs::create_dir_all(&place).unwrap();
        for file in std::fs::read_dir(&shell).unwrap().map(|f| f.unwrap()).filter(|f| f.path().is_file()) { std::fs::copy(file.path(), place.join(file.file_name())).unwrap(); }
        // Installed again, as an upgrade does: the shell drops the object of
        // an application that is gone.
        for app in ["CONFIG", "TEXTEDIT"] {
            let folder = home.drive_c().join("WARPINE/APPS").join(app);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::copy(shell.join("WPSHELL.EXE"), folder.join(format!("{app}.EXE"))).unwrap();
        }
        let script = home.path("shell.script");
        std::fs::write(&script, "8000 quit\n").unwrap();
        let out = home.command(&[place.join("WPSHELL.EXE").as_os_str(), "/DESKTOP".as_ref()]).env("WARPINE_GUI_SCRIPT", &script)
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").output().expect("run the shell");
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(said.contains("serving"), "{release}:\n{said}");
        let after = objects(&home);
        let lost: Vec<&String> = before.iter().filter(|o| !after.contains(o)).collect();
        assert!(before.len() > 2 && lost.is_empty(), "{release}: {lost:?} of {before:?} are gone\n{said}");
        home.still_opens();
    }
}

/// The Bopomofo engine (ADR-0229): a sentence converted, a syllable begun
/// within it, candidates by word and page, symbols, what goes to the
/// program; the word that was picked comes first after a restart, and a
/// damaged file of learned words is as none.
#[test]
fn the_bopomofo_engine_types_and_learns() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(package) = bopomofo(dir.path()) else { return };
    let typed = |steps: &str, lines: &[&str]| {
        let text = tried(dir.path(), &package, &format!("engine\nfocus text\n{steps}"));
        for line in lines { assert!(text.lines().any(|l| l == *line), "no {line}\n{text}"); }
    };
    typed("text hk4g4\nkey left\ntext s\nkey esc\ntext su3cl3\nkey enter\nkey shift+a\nkey enter\nkey f1\nkey ctrl+c\nkey left\n", &[
        "key h: taken, composes ㄘ with the cursor at 1, mode 注",
        "key 4: taken, composes (測試) with the cursor at 2, mode 注",
        "key s: taken, composes (測)ㄋ(試) with the cursor at 2, mode 注",
        "key esc: taken, mode 注",
        "key enter: taken, commits 你好, mode 注",
        "key shift+a: passed on, mode 注",
        "key enter: passed on, mode 注",
        "key f1: passed on, mode 注",
        "key ctrl+c: passed on, mode 注",
        "key left: passed on, mode 注",
    ]);
    typed("key shift+space\ntext `\nkey 3\nkey 1\nkey enter\ntext u4\nkey down\nkey pagedown\nchoose 11\nkey enter\n", &[
        "key shift+space: taken, mode 全注",
        "key enter: taken, commits ，, mode 全注",
    ]);
    typed("text hk4g4\nkey down\nkey 1\nkey enter\n", &[
        "key down: taken, composes [測試] with the cursor at 1, offers 側室 側視 測試 策士 策試 and chose 側室, mode 注, keys 1234567890",
        "key enter: taken, commits 側室, mode 注",
    ]);
    let again = "text hk4g4\nkey enter\n";
    typed(again, &["key enter: taken, commits 側室, mode 注"]);
    // A phrase of the user's own: the four characters before the cursor.
    typed("text hk4g4su3cl3\nkey ctrl+4\nkey enter\n", &["key ctrl+4: taken, composes (側室你好) with the cursor at 4, mode 注"]);
    typed("text hk4g4su3cl3\nkey enter\n", &["key 3: taken, composes (側室你好) with the cursor at 4, mode 注"]);
    // The keypad's digits are digits; Ctrl gives a syllable no tone; what was
    // offered in a field that was left moves no cursor in the next.
    typed("key pad+5\ntext hk\nkey ctrl+4\nkey 4\ntext g4\nkey pad+5\nkey esc\ntext hk4g4\nkey down\nfocus none\nfocus text\ntext hk4g4hk4\nkey `\nkey 3\nkey 1\ntext s\n", &[
        "key pad+5: passed on, mode 注",
        "key ctrl+4: taken, composes ㄘㄜ with the cursor at 2, mode 注",
        "key pad+5: taken, composes (側室)(5) with the cursor at 3, mode 注",
        "key s: taken, composes (側室)(測)(，)ㄋ with the cursor at 5, mode 注",
    ]);
    // England's flag, of seven characters: more of them than an engine may
    // compose are typed, and the engine goes on.
    let flags = "key `\nkey pagedown\nkey pagedown\nkey 4\nkey pageup\nkey 8\n".repeat(40) + "key esc\ntext su3\nkey enter\n";
    typed(&flags, &["key enter: taken, commits 你, mode 注"]);
    let learned = dir.path().join("state/warpine-engine-data/org.warpine.bopomofo/LEARNED.DAT");
    // Ended while the new file was taking the old one's place.
    let fresh = learned.with_extension("NEW");
    std::fs::rename(&learned, &fresh).unwrap();
    typed(again, &["key enter: taken, commits 側室, mode 注"]);
    std::fs::rename(&learned, &fresh).unwrap();
    typed("", &[]);
    assert!(learned.is_file() && !fresh.exists(), "read, it is in its place before another is written");
    let mut file = std::fs::read(&learned).expect("the file of learned words");
    let last = file.len() - 1;
    file[last] ^= 1;
    std::fs::write(&learned, file).unwrap();
    typed(again, &["key enter: taken, commits 測試, mode 注"]);
}

/// The input service killed while it serves (ADR-0215): the launcher starts
/// another, with an engine of its own; and nothing is left when the desktop
/// goes, whatever the engine does.
#[test]
fn a_killed_input_service_starts_again_and_all_end_with_the_desktop() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(engine) = test_engine(dir.path()) else { return };
    // The processes of this session with `word` among their arguments.
    let running = |word: &str| -> Vec<u32> {
        let home = format!("XDG_RUNTIME_DIR={}", dir.path().display());
        std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).filter(|pid| {
            let has = |file: &str, what: &str| std::fs::read(format!("/proc/{pid}/{file}")).is_ok_and(|b| b.split(|&c| c == 0).any(|a| a == what.as_bytes()));
            has("cmdline", word) && has("environ", &home) && std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|e| e == Path::new(warpine()))
        }).collect()
    };
    let mut child = trial(dir.path(), &engine).spawn().expect("run warpine");
    let (mut steps, mut lines) = (child.stdin.take().unwrap(), std::io::BufReader::new(child.stdout.take().unwrap()).lines());
    let mut ask = |step: &str| {
        writeln!(steps, "{step}").unwrap();
        lines.next().expect("an answer").unwrap()
    };
    assert_eq!(ask("engine"), "an engine is ready");
    ask("focus text");
    assert_eq!(ask("key a"), "key a: taken, composes a with the cursor at 1, mode あ");
    let service = running("--input-service");
    let own = engine.display().to_string();
    let engines = || { let mut e = running(&own); e.retain(|p| !running("--try-engine").contains(p) && !running("--input-launcher").contains(p)); e };
    let before = engines();
    assert_eq!((service.len(), before.len()), (1, 1), "{service:?} {before:?}");
    // It runs filtered.
    let status = std::fs::read_to_string(format!("/proc/{}/status", service[0])).unwrap();
    assert!(status.contains("Seccomp:\t2"), "{status}");
    assert!(Command::new("kill").args(["-9", &service[0].to_string()]).status().unwrap().success());
    let until = Instant::now() + Duration::from_secs(20);
    while engines().is_empty() || engines() == before || running("--input-service").is_empty() || running("--input-service") == service {
        assert!(Instant::now() < until, "no other was started");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(ask("engine"), "the service ended");
    assert_eq!(ask("# until the next one"), "an engine is ready");
    // The new service has not heard of the field yet.
    assert_eq!(ask("focus text"), "focus text: passed on, mode A");
    assert_eq!(ask("key b"), "key b: taken, composes b with the cursor at 1, mode あ");
    let after = engines();
    assert!(after.len() == 1 && after != before && running("--input-service") != service, "{before:?} {after:?}");
    // The desktop ends while the engine hangs.
    writeln!(steps, "key f9").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    child.kill().unwrap();
    child.wait().unwrap();
    for pid in running("--try-engine") { let _ = Command::new("kill").args(["-9", &pid.to_string()]).status(); }
    let until = Instant::now() + Duration::from_secs(20);
    while !(running("--input-service").is_empty() && running("--input-launcher").is_empty() && engines().is_empty()) {
        assert!(Instant::now() < until, "left running: {:?} {:?} {:?}", running("--input-launcher"), running("--input-service"), engines());
        std::thread::sleep(Duration::from_millis(50));
    }

    // The launcher killed while the engine hangs: nobody is left to end it.
    let mut child = trial(dir.path(), &engine).spawn().expect("run warpine");
    let (mut steps, mut lines) = (child.stdin.take().unwrap(), std::io::BufReader::new(child.stdout.take().unwrap()).lines());
    writeln!(steps, "engine\nfocus text").unwrap();
    for _ in 0..2 { lines.next().unwrap().unwrap(); }
    writeln!(steps, "key f9").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let launcher = running("--input-launcher");
    assert_eq!((launcher.len(), engines().len()), (1, 1), "{launcher:?}");
    assert!(Command::new("kill").args(["-9", &launcher[0].to_string()]).status().unwrap().success());
    let until = Instant::now() + Duration::from_secs(20);
    while !engines().is_empty() {
        assert!(Instant::now() < until, "the engine is left running");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(steps);
    let _ = child.wait();
}

/// we_input_test (round thirty-seven): the calls Warpine makes into a WE
/// program that need the pointer's or the keyboard's input, each a System
/// V call with its structures at the program's width: WM_CONTROLPOINTER,
/// the menu's messages and an owner-drawn item (its handle of 64 bits),
/// the drag notifications of a (subclassed) container and a value set,
/// CN_ENTER, CN_CONTEXTMENU, WM_QUERYTRACKINFO; and those a painted
/// control makes. The drags' images, a slider's, a value set's and a
/// picture button's control data and a menu's template lie in the
/// reservation area. GCC and clang.
fn gui_we_program_is_called_by_the_users_input(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")), format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_input_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_input_test.exe");
    assert_scripted_checks_pass(exe.to_str().unwrap(), "we_input_test", 33, WE_INPUT_STEPS);
}

tests! {
    gui_we_program_is_called_by_the_users_input_from_gcc: gui_we_program_is_called_by_the_users_input("gcc");
    gui_we_program_is_called_by_the_users_input_from_clang: gui_we_program_is_called_by_the_users_input("clang");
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
fn we_program_holds_a_memory_object_of_more_than_4_gb(compiler: &str) {
    /// The checks of its "buffers" run.
    const BUFFER_CHECKS: usize = 20;
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_big_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_big_test.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    if out.contains("skipped: no memory past 4 GB") {
        assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "{compiler}: no memory past 4 GB, and it is required:\n{out}");
        return;
    }
    assert!(!out.contains("FAIL") && out.contains("we_big_test: done 32/32"), "{compiler} (exit {code:?}):\n{out}");
    // Calls given more than 1 MB of the area at once (round forty-two).
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &["buffers"], 60, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("we_big_test: buffers, all ok") && out.matches(": ok").count() == BUFFER_CHECKS && code == 0,
            "{compiler} (exit {code}):\n{out}");
}

tests! {
    we_program_holds_a_memory_object_of_more_than_4_gb_from_gcc: we_program_holds_a_memory_object_of_more_than_4_gb("gcc");
    we_program_holds_a_memory_object_of_more_than_4_gb_from_clang: we_program_holds_a_memory_object_of_more_than_4_gb("clang");
}

/// we_big_test with "commit" and "touch" (round thirty-nine, ADR-0210
/// addendum 2026-12-22): how much of the area a program may commit is the
/// host's setting, 3 GB unless it says otherwise, the variable before the
/// settings file, passed into a package's namespaces, and never past what
/// the session's memory limit leaves one program; and more than the first
/// 3 GB in use at once, each page holding what was written there. One
/// compiler: the memory is Warpine's, whichever built the program. The
/// second part writes 3 GB and 64 MB, so it is left out on a machine
/// without 8 GB to spare.
#[test]
fn we_program_uses_more_memory_than_the_first_frames() {
    const SPARE_KB: u64 = 8 << 20;
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_big_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_big_test.exe");
    let settings = dir.path().join("frames.toml");
    std::fs::write(&settings, "[settings]\nformat = \"1\"\n[high-memory]\nframes = \"4G\"\n").unwrap();
    let file = ("WARPINE_SETTINGS_FILE", settings.to_str().unwrap());
    let commits = |out: &str| out.lines().find_map(|l| l.strip_prefix("we_big_test: commits ")?.strip_suffix(" GB")?.parse::<u32>().ok())
        .unwrap_or_else(|| panic!("no count:\n{out}"));
    let run = |env: &[(&str, &str)]| commits(&run_sample_args(exe.to_str().unwrap(), &["commit"], 30, env).0);
    let got = run(&[]);
    if got == 0 {
        assert!(std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_none(), "no memory past 4 GB, and it is required");
        return;
    }
    const FRAMES: &str = "WARPINE_HIGH_MEMORY_FRAMES";
    const LIMIT: &str = "WARPINE_SESSION_MEMORY_MAX";
    assert_eq!((got, run(&[file]), run(&[file, (FRAMES, "2G")])), (3, 4, 2), "the default, the file's, the variable's");
    assert_eq!(run(&[(FRAMES, "48G")]), 5, "8 GB for a session leave 5 beside the program's other 3");
    // A session with more: as far as this machine and the cgroup the tests
    // run in have it (12 GB and more in both of the suite's places).
    let raised = run(&[(FRAMES, "48G"), (LIMIT, "64G")]);
    assert!((6..=48).contains(&raised), "a session with more: {raised} GB");
    // Past 48 GB, where the program's CPU has to be told how wide its
    // physical addresses are (ADR-0242): all of it, or the least of what
    // this machine and the cgroup have, which the warning says.
    let alone = tempfile::tempdir().expect("tempdir");
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(&exe).arg("commit")
        .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", alone.path()).env("XDG_STATE_HOME", alone.path())
        .env("XDG_RUNTIME_DIR", alone.path()).envs(PINNED_ENV.iter().copied())
        .env(FRAMES, "56G").env(LIMIT, "128G").env("RUST_LOG", "warn")
        .stdin(Stdio::null()).output().expect("run warpine");
    let (past, err) = (commits(&String::from_utf8_lossy(&out.stdout)), String::from_utf8_lossy(&out.stderr));
    let is_lowered = err.contains("high-memory frames: 56 GB asked for");
    assert!(if is_lowered { past < 56 } else { past == 56 }, "past 48 GB: {past}\n{err}");
    assert_eq!(run(&[(FRAMES, "6G"), (LIMIT, "64G")]), 6, "what was asked for, where it fits");
    // A package, where the settings file is not seen: passed in.
    let (home, run_dir, pkg) = (dir.path().join("home"), dir.path().join("run"), dir.path().join("pkg"));
    for d in [home.join("warpine/drive_c"), run_dir.clone(), pkg.clone()] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&run_dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::copy(&exe, pkg.join("BIG.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.big\"\nname = \"Big\"\nversion = \"1\"\nprogram = \"BIG.EXE\"\n").unwrap();
    let wap = home.join("warpine/drive_c/BIG.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(&wap).arg("commit")
        .env("WARPINE_NAMESPACES", "on").env("WARPINE_HEADLESS", "1")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &run_dir)
        .envs(PINNED_ENV.iter().copied()).env(file.0, file.1).env("RUST_LOG", "warn")
        .stdin(Stdio::null()).output().expect("run warpine");
    let (text, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if err.contains("no namespaces here") {
        assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required:\n{err}");
    } else {
        assert_eq!(commits(&text), 4, "the file's inside the package\n{err}");
    }
    let spare = std::fs::read_to_string("/proc/meminfo").ok()
        .and_then(|m| m.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().strip_suffix(" kB")?.parse::<u64>().ok())).unwrap_or(0);
    if spare < SPARE_KB {
        eprintln!("skipped: {} MB of memory to spare, 8 GB wanted to use more than 3", spare >> 10);
        return;
    }
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &["touch"], 180, &[(FRAMES, "5G")]);
    assert!(!out.contains("FAIL") && out.contains("we_big_test: touched, all ok") && out.matches(": ok").count() == 6 && code == 0, "{out}");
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
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
fn we_pm_controls(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_pm_controls"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_pm_controls.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("we_pm_controls: done 27/27"), "{compiler}:\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");
}

tests! {
    we_pm_controls_from_gcc: we_pm_controls("gcc");
    we_pm_controls_from_clang: we_pm_controls("clang");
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
fn we_cnr_test(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    we_cnr_test_from_gcc: we_cnr_test("gcc");
    we_cnr_test_from_clang: we_cnr_test("clang");
}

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
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
fn we_calls_answer_alike_at_three_places(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/we_places"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("we_places.exe");
    // (arguments, the calls made, the fewest that succeed)
    for (args, calls, succeed) in [(&[][..], WE_PLACES_DOS_CALLS, 142), (&["pm"][..], WE_PLACES_PM_CALLS, 160)] {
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
        // Warpine's own calls whose records hold pointers read what those
        // name: 0x32, no host desktop, only comes after every string. UCONV's
        // need a real object, or they end before they read a pointer.
        let own: &[(&str, u32)] = if args.is_empty() {
            &[("UniQueryUconvObject", 0), ("UniSetUconvObject", 0), ("UniMapCpToUcsCp", 0), ("UniStrFromUcs", 0), ("UniStrToUcs", 0)]
        } else { &[("WrpIoStart", 0), ("WrpIoCollect", 0), ("WrpNotifyHost", 0x32)] };
        for (name, answer) in own {
            let line = format!("ok   {name}: {answer:#x} at the three places");
            assert!(out.contains(&line), "{compiler}: no \"{line}\"\n{out}");
        }
        assert!(numbers[1] >= succeed, "{compiler} {args:?}: {} calls succeeded, fewer than {succeed}\n{out}", numbers[1]);
    }
}

tests! {
    we_calls_answer_alike_at_three_places_from_gcc: we_calls_answer_alike_at_three_places("gcc");
    we_calls_answer_alike_at_three_places_from_clang: we_calls_answer_alike_at_three_places("clang");
}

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
fn test_c_sdk(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_sdk_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/c_sdk_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/c_sdk_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("c_sdk_test.exe");
    // It calls strftime and printf, but no setlocale (ADR-0235).
    assert!(!std::fs::read(&exe).expect("the program").windows(6).any(|w| w == b"LIBUNI"), "{compiler}: a program in the C locale imports LIBUNI");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &["alpha", "\"beta gamma\""], 30, &[]);
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "{compiler}: {failures:?}\n{out}");
    assert!(out.contains(&format!("c_sdk_test: built by {compiler}")), "{compiler}:\n{out}");
    assert!(out.contains(concat!("c_sdk_test: on Warpine ", env!("CARGO_PKG_VERSION"), "\n")), "{compiler}:\n{out}");
    let done = out.lines().find_map(|l| l.strip_prefix("c_sdk_test: done ")).unwrap_or("");
    let (passed, total) = done.split_once('/').unwrap_or(("", "?"));
    assert!(total.parse::<u32>().is_ok_and(|t| t >= 50) && passed == total,
            "{compiler}: done {done}\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");
}

tests! {
    test_c_sdk_from_gcc: test_c_sdk("gcc");
    test_c_sdk_from_clang: test_c_sdk("clang");
}

/// ADR-0235: samples/c_locale_test, the C library's `<locale.h>`, as a
/// 32-bit and as a WE program, for a reader of Chinese who lives in Japan.
fn test_c_locale(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_locale_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/c_locale_test", "all", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/c_locale_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    for (name, area) in [("c_locale_test.exe", None), ("c_locale_test_we.exe", None), ("c_locale_test_we.exe", Some(("WARPINE_HIGH_MEMORY", "area")))] {
        for (codepage, mode, done) in [("--codepage=1208", None, "done 27/27"), ("--codepage=932", Some("932"), "done 4/4")] {
            let out = Command::new("timeout").arg("60").arg(warpine()).args(["--language=zh_TW", "--country=JP", codepage]).arg(dir.path().join(name)).args(mode)
                .envs(PINNED_ENV.iter().copied()).envs(NO_PINNED_LOCALE.iter().copied()).envs(area)
                .env("XDG_DATA_HOME", dir.path()).stdin(Stdio::null()).output().expect("run warpine");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains(done), "{compiler} {name} {codepage}: {text}{}", String::from_utf8_lossy(&out.stderr));
        }
    }
}

tests! {
    test_c_locale_from_gcc: test_c_locale("gcc");
    test_c_locale_from_clang: test_c_locale("clang");
}

/// ADR-0236: samples/c_lang_test, a program in English with translations
/// beside it, as a 32-bit program, a WE one and that in a package. Its
/// first user is a Taiwanese worker in Japan who reads Mandarin, then
/// Japanese, then English: each text falls back on its own.
fn test_c_lang(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_lang_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc")), format!("OS2_MSG={}", env!("CARGO_BIN_EXE_os2msg")),
                format!("WAP={}", env!("CARGO_BIN_EXE_wap"))];
    let out = Command::new("make").args(["-s", "-C", "samples/c_lang_test", "all", "package"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/c_lang_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let run = |name: &str, args: &[&str], languages: &str, area: Option<(&str, &str)>| {
        let out = Command::new("timeout").arg("60").arg(warpine()).args([&format!("--language={languages}"), "--country=DE"])
            .arg(dir.path().join(name)).args(args)
            .envs(PINNED_ENV.iter().copied().filter(|(k, _)| !matches!(*k, "WARPINE_COUNTRY" | "WARPINE_CODEPAGE" | "WARPINE_LANGUAGE")))
            .env_remove("WARPINE_CODEPAGE").env_remove("WARPINE_HEADLESS").envs(area)
            .envs([("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy"), ("WARPINE_DESKTOP", "local"), ("RUST_LOG", "error")])
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .stdin(Stdio::null()).output().expect("run warpine");
        let text = String::from_utf8_lossy(&out.stdout).replace('\r', "");
        assert_eq!(out.status.code(), Some(0), "{compiler} {name} {languages}: {text}{}", String::from_utf8_lossy(&out.stderr));
        text
    };
    const JAPANESE_MENU: &str = "menu: ファイル(~F) オープン(~O) やめる(~Q) ヘルプ(~H)\nc_lang_test: WinLoadAccelTable: ok\nkey: Ctrl+y\n";
    let area = Some(("WARPINE_HIGH_MEMORY", "area"));
    for (name, area) in [("c_lang_test.exe", None), ("we/c_lang_test.exe", None), ("we/c_lang_test.exe", area), ("c_lang_test.wap", None)] {
        let text = run(name, &[], "zh_TW:ja:en_US", area);
        // The word for goodbye and the menu, which has an item more than
        // its Mandarin translation, are Japanese, and so is the menu's key;
        // the version is English.
        for line in ["languages: zh_TW:ja_JP:en_US\n", "string 100: 早安\nstring 101: 檔案\nstring 102: さようなら\nstring 103: Version 1\n",
                     JAPANESE_MENU, "dialog: 關於 / 會說三種語言的程式 / 確定\n", "message: APP0001: 找不到檔案 NOTES.TXT。\n", "done 8/8\n"] {
            assert!(text.contains(line), "{compiler} {name}: {line}{text}");
        }
        // Big5 has no 続: a 32-bit program in it says that in English.
        let second = if name == "c_lang_test.exe" { "message: Continue (Y/N)?\n" } else { "message: 続けますか (Y/N)?\n" };
        assert!(text.contains(second), "{compiler} {name}: {second}{text}");
        // English before Japanese is the program's own; a text in its
        // code has other languages.
        let text = run(name, &[], "de:en_GB:ja", area);
        for line in ["in code: Guten Morgen\n", "string 100: Good morning\n", "menu: ~File ~Open ~Quit ~Help\n", "key: Ctrl+q\n", "dialog: About /", "message: Continue (Y/N)?\n"] {
            assert!(text.contains(line), "{compiler} {name}: {line}{text}");
        }
        assert!(run(name, &[], "ja", area).contains(JAPANESE_MENU), "{compiler} {name}");
    }
    // One program in another language than its user's, as a program object
    // starts it: its texts and code page, and not the region's dates.
    for (name, codepage) in [("c_lang_test.exe", 932), ("we/c_lang_test.exe", 1208)] {
        let text = run(name, &["start", "ja_JP"], "zh_TW", None);
        assert!(text.contains(&format!("started: languages ja_JP dates de_DE codepage {codepage} translated 1\n")), "{compiler} {name}: {text}");
    }
}

tests! {
    test_c_lang_from_gcc: test_c_lang("gcc");
    test_c_lang_from_clang: test_c_lang("clang");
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
    std::fs::create_dir(&build).unwrap();
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", build.display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/c_sdk_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/c_sdk_test:\n{}", String::from_utf8_lossy(&out.stderr));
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
fn test_c_socket_headers(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_socket_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/c_socket_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/c_socket_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("c_socket_test.exe");
    let (out, code) = run_sample(exe.to_str().unwrap(), 30);
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "{compiler}: {failures:?}\n{out}");
    assert!(out.contains("c_socket_test: done 36/36"), "{compiler}:\n{out}");
    assert_eq!(code, 0, "{compiler}:\n{out}");
}

tests! {
    test_c_socket_headers_from_gcc: test_c_socket_headers("gcc");
    test_c_socket_headers_from_clang: test_c_socket_headers("clang");
}

/// ADR-0181: samples/we_socket_test, a WE program built by GCC and clang,
/// networks through TCPIP64: getaddrinfo's 64-bit records, a TCP exchange
/// over 127.0.0.1 (and ::1 where the host has it) with poll, a 64-bit
/// timeval for SO_RCVTIMEO and select, sock_errno's E* numbers.
fn we_sockets_through_tcpip64(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping we_socket_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    we_sockets_through_tcpip64_from_gcc: we_sockets_through_tcpip64("gcc");
    we_sockets_through_tcpip64_from_clang: we_sockets_through_tcpip64("clang");
}

/// ADR-0181: samples/c_socket6_test, built with the SDK's headers by GCC
/// and clang: inet_pton / inet_ntop, getaddrinfo / getnameinfo, and (where
/// the host has an IPv6 loopback) AF_INET6 over ::1 and a v4-mapped sender.
fn ipv6_and_getaddrinfo(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_socket6_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/c_socket6_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/c_socket6_test ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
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

tests! {
    ipv6_and_getaddrinfo_from_gcc: ipv6_and_getaddrinfo("gcc");
    ipv6_and_getaddrinfo_from_clang: ipv6_and_getaddrinfo("clang");
}

/// ADR-0101: every structure the C SDK declares that Open Watcom's headers
/// declare too has the same size and field offsets: tests/sdk_layout/
/// layout.c prints them, built by Open Watcom with its headers and by GCC
/// and clang with the SDK's, and the three outputs must match.
fn sdk_structure_layouts_match_open_watcom(compiler: &str) {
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
    if !compiler_available(compiler) { return; }
    let sdk_build = shared_sdk::folder(compiler);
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

tests! {
    sdk_structure_layouts_match_open_watcom_from_gcc: sdk_structure_layouts_match_open_watcom("gcc");
    sdk_structure_layouts_match_open_watcom_from_clang: sdk_structure_layouts_match_open_watcom("clang");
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
        assert!(out.contains("libcxx_test: done 28/28"), "{cc} {name}: {out}");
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
/// WinSetMsgInterest, WinSendMsg, WinGetMsg and WinDrawText; since round
/// eighty-one also a container's sort and filter functions, dialogs in
/// dialogs, and, with a second program and the session's script, a drag's
/// messages, a send another program's message comes into, and WinTrackRect.
/// One thrown in a REXX program's external function ends the program
/// through std::terminate. A throw out of a DLL's initialization or
/// termination is caught around DosLoadModule or DosFreeModule, and one out
/// of WM_DESTROY around WinDestroyWindow, the windows gone (ADR-0207
/// addenda 2026-12-18). As a WE program too
/// (`make we`, round nine follow-ups).
fn cxx_exceptions_leave_calls_into_the_program(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let cxx = if compiler == "gcc" { "g++" } else { "clang++" };
    if !compiler_available(compiler) || !compiler_available(cxx) {
        eprintln!("skipping cxx_callback_test with {cxx}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    // The 32-bit program, then the WE one (round nine follow-ups).
    for (target, goal) in [("samples/cxx_callback_test", "all"), ("samples/cxx_callback_test", "we")] {
        let out = Command::new("make").args(["-s", "-C", target, goal]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make -C {target} {goal} ({cxx}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    for name in ["cxx_callback_test.exe", "cxx_callback_test_we.exe"] {
        let exe = dir.path().join(name);
        let (out, code) = run_sample(exe.to_str().unwrap(), 30);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
        assert!(failures.is_empty(), "{cxx} {name}: {failures:?}\n{out}");
        assert!(out.contains("cxx_callback_test: done 55/55"), "{cxx} {name}:\n{out}");
        assert_eq!(code, 0, "{cxx} {name}:\n{out}");

        // Drags, sends and tracking with a second program: button 2 goes
        // from the left window to the right one, over and over, and button
        // 1 a little way in the left one, until the program has all it
        // waits for.
        let script = dir.path().join("pair.script");
        let mouse: String = (0..18).map(|i| 2000 + 1500 * i)
            .map(|t| format!("{t} rdrag 200 500 640 500 700\n{} drag 200 520 230 530 200\n", t + 950)).collect();
        std::fs::write(&script, format!("{mouse}29000 quit\n")).unwrap();
        let out = run_gui_script_args(exe.to_str().unwrap(), &["pair"], &script, true, &[]);
        assert!(!out.contains("FAIL"), "{cxx} {name} pair:\n{out}");
        assert!(out.contains("cxx_callback_test: done 22/22"), "{cxx} {name} pair:\n{out}");

        // The refused kind: WE programs have no REXX.
        if name.contains("_we") { continue; }
        let (out, _) = run_sample_args(exe.to_str().unwrap(), &["refused"], 30, &[]);
        assert!(out.contains("cxx_callback_test: throwing from a REXX function"), "{cxx} {name}:\n{out}");
        assert!(out.contains("cxx_callback_test: std::terminate"), "{cxx} {name}: its terminate handler ran\n{out}");
        // Not caught around RexxStart, which never returns either
        // (each would print a FAIL line).
        assert!(!out.contains("FAIL"), "{cxx} {name}:\n{out}");
    }
}

tests! {
    cxx_exceptions_leave_calls_into_the_program_from_gcc: cxx_exceptions_leave_calls_into_the_program("gcc");
    cxx_exceptions_leave_calls_into_the_program_from_clang: cxx_exceptions_leave_calls_into_the_program("clang");
}

/// ADR-0103: samples/cxx_test, C++ built by g++ and by clang++ with the
/// SDK's C++ runtime and lx-link's unwind tables: static construction and
/// destruction, new and delete, virtual calls, typeid and dynamic_cast,
/// exceptions through frames with destructors, rethrow, catch by base and
/// by pointer, std::bad_alloc and std::bad_cast, static locals, a second
/// thread, and an OS/2 exception handler leaving the chain when an
/// exception passes its frame. An uncaught exception ends the program
/// through std::terminate with exit code 3.
fn test_cxx(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let cxx = if compiler == "gcc" { "g++" } else { "clang++" };
    if !compiler_available(compiler) || !compiler_available(cxx) {
        eprintln!("skipping cxx_test with {cxx}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/cxx_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make -C samples/cxx_test ({cxx}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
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

tests! {
    test_cxx_from_gcc: test_cxx("gcc");
    test_cxx_from_clang: test_cxx("clang");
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
fn test_cxx_we(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let cxx = if compiler == "gcc" { "g++" } else { "clang++" };
    if !compiler_available(compiler) || !compiler_available(cxx) {
        eprintln!("skipping cxx_test (WE) with {cxx}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/cxx_test", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make we ({cxx}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("cxx_test_we.exe");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL")).collect();
    assert!(failures.is_empty(), "{cxx}: {failures:?}\n{out}");
    assert!(out.contains(&format!("cxx_test: built by {cxx}")) && out.contains("cxx_test: done 54/54"), "{cxx}:\n{out}");
    assert!(out.ends_with("cxx_test: the global's destructor ran at exit\n"), "{cxx}: destructors at exit\n{out}");
    assert_eq!(code, 0, "{cxx}:\n{out}");
    let (out, code) = run_sample_args(exe.to_str().unwrap(), &["uncaught"], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(out.contains("cxx_test: throwing with no handler"), "{cxx}:\n{out}");
    assert_eq!(code, 3, "{cxx}: std::terminate ends the program with abort's code\n{out}");
}

tests! {
    test_cxx_we_from_gcc: test_cxx_we("gcc");
    test_cxx_we_from_clang: test_cxx_we("clang");
}

/// ADR-0097: samples/c_pm_test — a PM program built with the SDK's pm.h by
/// GCC and by clang (each when installed): a frame and client, the message
/// loop, window procedures called back by Warpine, sent and posted
/// messages, a timer, window words and text, rectangles, atoms, and GPI
/// drawing read back. It ends itself; the script only bounds it.
fn gui_c_pm(compiler: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_pm_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    gui_c_pm_from_gcc: gui_c_pm("gcc");
    gui_c_pm_from_clang: gui_c_pm("clang");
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
    let vars = ["CC=gcc".to_string(), shared_sdk::build("gcc"), shared_sdk::READY.to_string(),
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
fn gdb_debugs_a_c_program_at_the_source_level(compiler: &str) {
    let has = |tool: &str| Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has("make") || !has("gdb") { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_gdb_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    gdb_debugs_a_c_program_at_the_source_level_from_gcc: gdb_debugs_a_c_program_at_the_source_level("gcc");
    gdb_debugs_a_c_program_at_the_source_level_from_clang: gdb_debugs_a_c_program_at_the_source_level("clang");
}

/// DosGetMessage with Warpine's message files (ADR-0105): `os2msg`
/// compiles `app.txt` and `dsk.txt`; `lx-link` binds `app.msg` into
/// `c_msg_test.exe`; `DSK.MSG` lies in `C:\MSGS`, on CONFIG.SYS's DPATH.
fn dos_get_message_reads_bound_and_drive_message_files(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_msg_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
    assert!(text.contains("c_msg_test: done 14/14"), "{compiler}:\n{text}");
    assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
}

tests! {
    dos_get_message_reads_bound_and_drive_message_files_from_gcc: dos_get_message_reads_bound_and_drive_message_files("gcc");
    dos_get_message_reads_bound_and_drive_message_files_from_clang: dos_get_message_reads_bound_and_drive_message_files("clang");
}

/// Warpine Application Packages, step 1 (ADR-0165): samples/wap_hello's
/// program and WAPGREET.DLL, built by GCC and clang, run (the DLL beside
/// the program) and are packed by `make package` with `wap build`, the DLL
/// in LIB/; `wap verify` and `wap list` read the package; a second build
/// gives the same bytes; a package missing the DLL its program imports is
/// refused, as is a manifest with an unknown key.
fn wap_packages_verify(compiler: &str) {
    if Command::new("make").arg("--version").output().is_err() { return; }
    let wap = env!("CARGO_BIN_EXE_wap");
    if !compiler_available(compiler) {
        eprintln!("skipping wap_hello with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
        let done = if landlock { "wap_hello: done 36/36" } else { "wap_hello: done 33/33" };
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
            // Also with the state directory in the data directory: the
            // crash reports' folder then holds drive C, and a package may
            // write reports, not reach the drive (round fifty-nine).
            for state in [state.as_path(), dir.path()] {
                let out = Command::new("timeout").arg("30").arg(warpine()).arg(&bare_wap).arg("default")
                    .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                    .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", state).env("XDG_RUNTIME_DIR", &runtime)
                    .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null())
                    .output().expect("run warpine");
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && !text.contains("FAIL") && text.contains("wap_hello: default sandbox 10/10"),
                        "{compiler}: the default sandbox, state in {}:\n{text}{}", state.display(), String::from_utf8_lossy(&out.stderr));
            }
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
            let run_plain_in = |state: &Path, mode: &str| Command::new("timeout").arg("30").arg(warpine()).arg(plain.join("WAP_HELLO.EXE")).arg(mode)
                .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy")
                .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", state).env("XDG_RUNTIME_DIR", &runtime)
                .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null())
                .output().expect("run warpine");
            let run_plain = |mode: &str| run_plain_in(&state, mode);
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
            // With the state directory in the data directory, as above.
            let out = run_plain_in(dir.path(), "program");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && !text.contains("FAIL") && text.contains("wap_hello: program 6/6"),
                    "{compiler}: a program's permissions file, one directory for all:\n{text}{}", String::from_utf8_lossy(&out.stderr));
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
        signed_packages(dir.path(), &package, &|p| run(p), done);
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

tests! {
    wap_packages_built_by_gcc_verify: wap_packages_verify("gcc");
    wap_packages_built_by_clang_verify: wap_packages_verify("clang");
}

/// A home of `gpg`'s own for a test, whose agent ends with it.
pub(super) struct GpgHome(tempfile::TempDir);

impl GpgHome {
    /// None, said so, where there is no `gpg`; CI's image has one.
    pub(super) fn new() -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        if Command::new("gpg").arg("--version").output().is_err() {
            assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "CI's image has gpg");
            eprintln!("skipped: no gpg");
            return None;
        }
        // A short path: the agent's socket is in it.
        let home = tempfile::tempdir().expect("tempdir");
        std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        Some(Self(home))
    }

    pub(super) fn path(&self) -> &Path { self.0.path() }

    /// What `gpg` with `args` writes, given `input`.
    pub(super) fn gpg(&self, args: &[&str], input: &str) -> Vec<u8> {
        let mut child = Command::new("gpg").args(["--quiet", "--yes", "--no-tty", "--pinentry-mode", "loopback", "--passphrase", ""]).args(args)
            .env("GNUPGHOME", self.path()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("gpg");
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "gpg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }
}

impl Drop for GpgHome {
    fn drop(&mut self) { let _ = Command::new("gpgconf").args(["--kill", "all"]).env("GNUPGHOME", self.path()).output(); }
}

/// A copy of `package` signed by `wap sign` with a real `gpg` in a home of
/// its own (ADR-0226) verifies without one and runs; a key that never
/// expires is refused before it signs, a revocation is learnt from a newer
/// certificate. An ID is held to its key and moves from an old one; the
/// user is asked about a new key, trusts it and imports what `gpg` says of
/// it later. `run` starts a package, whose program says `done`, with its
/// state in `dir`'s `state`.
fn signed_packages(dir: &Path, package: &Path, run: &dyn Fn(&Path) -> std::process::Output, done: &str) {
    let Some(home) = GpgHome::new() else { return };
    let gpg = |args: &[&str], input: &str| home.gpg(args, input);
    let wap = |args: &[&std::ffi::OsStr]| {
        let out = Command::new(env!("CARGO_BIN_EXE_wap")).args(args).env("GNUPGHOME", home.path()).output().expect("run wap");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let copy = |name: &str| { let to = dir.join(name); std::fs::copy(package, &to).unwrap(); to };
    let signed = copy("signed.wap");
    let sign = |p: &Path, more: &[&std::ffi::OsStr]| wap(&[&["sign".as_ref(), p.as_os_str()], more].concat());
    let (ok, said) = sign(&signed, &[]);
    assert!(!ok && said.contains("no secret key"), "{said}");
    // A key without a date signs nothing; the command wap names gives it one.
    gpg(&["--batch", "--quick-gen-key", "A Publisher <publisher@example.org>", "ed25519", "cert,sign", "never"], "");
    let (ok, said) = sign(&signed, &[]);
    assert!(!ok && said.contains("never expires"), "{said}");
    assert_eq!(std::fs::read(&signed).unwrap(), std::fs::read(package).unwrap(), "nothing written");
    let advice = said.split("gpg --quick-set-expire ").nth(1).expect("the command").trim().to_string();
    gpg(&[&["--batch", "--quick-set-expire"][..], &advice.split(' ').collect::<Vec<_>>()].concat(), "");
    let (ok, said) = sign(&signed, &["--key".as_ref(), "publisher@example.org".as_ref()]);
    assert!(ok && said.contains("A Publisher"), "{said}");
    // Asked for a certificate's signature, none is a failure.
    let publisher = dir.join("publisher.key");
    std::fs::write(&publisher, gpg(&["--export", "publisher@example.org"], "")).unwrap();
    let (ok, said) = wap(&["verify".as_ref(), package.as_os_str(), "--key".as_ref(), publisher.as_os_str()]);
    assert!(!ok && said.contains("no OpenPGP signature"), "{said}");
    // Checked without gpg, and run.
    let checked = Command::new(env!("CARGO_BIN_EXE_wap")).arg("verify").arg(&signed).env("PATH", "").output().expect("run wap");
    let text = String::from_utf8_lossy(&checked.stdout);
    assert!(checked.status.success() && text.contains("signature:   valid, OpenPGP") && text.contains("A Publisher") && !text.contains("warning:"), "{text}");
    let out = run(&signed);
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains(done), "a signed package runs");
    // Signed again, by one signature only.
    assert!(sign(&signed, &[]).0);
    let listed = wap(&["list".as_ref(), signed.as_os_str()]).1;
    assert!(listed.matches("WAP.PGP").count() == 1 && listed.matches("WAP.KEY").count() == 1, "{listed}");
    // Revoked as compromised: whoever has the newer certificate refuses it.
    let fingerprint = advice.split(' ').next().unwrap();
    let revocation = gpg(&["--command-fd", "0", "--gen-revoke", fingerprint], "y\n1\n\ny\n");
    let newer = dir.join("newer.key");
    std::fs::write(&newer, gpg(&["--export", fingerprint], "")).unwrap();
    let verify_with = |key: &Path| wap(&["verify".as_ref(), signed.as_os_str(), "--key".as_ref(), key.as_os_str()]);
    assert!(verify_with(&newer).0, "the same certificate");

    // The first start recorded the key. One recorded by an old key, as
    // Warpine did before: only a package that key signed too moves the ID.
    const ID: &str = "org.warpine.samples.hello";
    let record = dir.join("state/warpine-package-keys").join(ID);
    let recorded = || std::fs::read_to_string(&record).unwrap_or_default();
    assert!(recorded().contains(fingerprint) && !recorded().contains("trusted"), "{}", recorded());
    let old_key = |name: &str, digit: &str| { let f = dir.join(name); std::fs::write(&f, format!("WARPINE WAP KEY 1\n{}\n", digit.repeat(64))).unwrap(); f };
    let (mine, other) = (old_key("my.key", "5"), old_key("other.key", "6"));
    let (both, resigned) = (copy("both.wap"), copy("resigned.wap"));
    assert!(sign(&both, &["--old-key".as_ref(), mine.as_os_str()]).0 && sign(&resigned, &["--old-key".as_ref(), other.as_os_str()]).0);
    let text = wap(&["verify".as_ref(), both.as_os_str()]).1;
    assert!(text.contains("valid, OpenPGP") && text.contains("(the old format)"), "{text}");
    let bytes = std::fs::read(&both).unwrap();
    let at = bytes.windows(8).position(|w| w == b"WAPSIG1\0").expect("WAP.SIG, stored") + 8;
    std::fs::write(&record, bytes[at..at + 32].iter().map(|b| format!("{b:02x}")).collect::<String>() + "\n").unwrap();
    let refused = |p: &Path, why: &str| {
        let out = run(p);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(why), "{}: {err}", p.display());
    };
    let runs = |p: &Path| { let out = run(p); assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains(done), "{}: {}", p.display(), String::from_utf8_lossy(&out.stderr)); };
    for p in [resigned.as_path(), signed.as_path(), package] { refused(p, "was signed by"); }
    runs(&both);
    // Moved: what counts now is the OpenPGP key.
    runs(&signed);
    refused(package, "was signed by");

    // The user's commands, and the question on a terminal.
    let warpine_says = |args: &[&str]| {
        let out = Command::new(warpine()).args(args).env("XDG_STATE_HOME", dir.join("state")).env("XDG_DATA_HOME", dir)
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").stdin(Stdio::null()).output().expect("run warpine");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let (ok, said) = warpine_says(&["--list-package-keys"]);
    assert!(ok && said.contains(ID) && said.contains("A Publisher") && said.contains("trusted: no"), "{said}");
    assert!(warpine_says(&["--trust-package", ID, fingerprint]).0 && recorded().ends_with("\ntrusted\n"));
    assert!(warpine_says(&["--untrust-package", ID]).0 && !recorded().contains("trusted"));
    assert!(warpine_says(&["--forget-package-key", ID]).0 && !record.exists());
    if Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success()) {
        let session = dir.join("session.script");
        std::fs::write(&session, "15000 quit\n").unwrap();
        // `early` is typed before the question is there; `answer` once it is.
        // `--foreground`: `timeout` otherwise makes a group of its own, which
        // the terminal stops, unless the shell became `timeout` itself (it
        // does not in CI's image).
        let asked = |early: &str, answer: &str| {
            let mut child = Command::new("script").args(["-qec", &format!("timeout --foreground 30 {} {}", warpine(), signed.display())]).arg("/dev/null")
                .env_remove("WARPINE_HEADLESS").env_remove("WARPINE_DESKTOP").env_remove("WARPINE_VIO").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
                .env("XDG_DATA_HOME", dir).env("XDG_STATE_HOME", dir.join("state")).env("XDG_RUNTIME_DIR", dir.join("runtime"))
                .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("WARPINE_GUI_SCRIPT", &session)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("run script");
            let (mut typing, mut screen) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
            std::io::Write::write_all(&mut typing, early.as_bytes()).unwrap();
            let (mut typing, mut text, mut piece) = (Some(typing), Vec::new(), [0u8; 4096]);
            while let Ok(n @ 1..) = std::io::Read::read(&mut screen, &mut piece) {
                text.extend_from_slice(&piece[..n]);
                if String::from_utf8_lossy(&text).contains("Your answer") && let Some(mut t) = typing.take() {
                    std::io::Write::write_all(&mut t, answer.as_bytes()).unwrap();
                }
            }
            child.wait().unwrap();
            String::from_utf8_lossy(&text).into_owned()
        };
        const QUESTION: &str = "is signed by a key you have not trusted for it";
        let text = asked("", "n\n");
        assert!(text.contains(QUESTION) && text.contains("A Publisher") && text.contains("not started, as you answered"), "{text}");
        assert!(!record.exists(), "nothing recorded");
        let text = asked("t\nt\n", "n\n");
        assert!(text.contains("not started, as you answered") && !record.exists(), "typed before the question: {text}");
        let text = asked("", "r\n");
        assert!(text.contains(QUESTION) && !text.contains("not started") && recorded().contains(fingerprint) && !recorded().contains("trusted"), "{text}");
        let text = asked("", "t\n");
        assert!(text.contains(QUESTION) && recorded().ends_with("\ntrusted\n"), "{text}");
        let text = asked("", "");
        assert!(!text.contains(QUESTION) && !text.contains("not started"), "asked once: {text}");
    } else {
        runs(&signed);
    }

    // Refused for what it asks, a package leaves nothing behind: its ID is
    // not held to its key, and what another of its ID was granted stays
    // (code review of round 63).
    const GREEDY: &str = "org.warpine.tests.greedy";
    let folder = dir.join("greedy");
    std::fs::create_dir_all(&folder).unwrap();
    copy_tree(&dir.join("pkg"), &folder);
    std::fs::write(folder.join("WAP.TOML"), format!("[package]\nid = \"{GREEDY}\"\nname = \"Greedy\"\nversion = \"1\"\nprogram = \"WAP_HELLO.EXE\"\n[permissions]\nnetwork = \"server\"\n")).unwrap();
    let (mine, evil) = (dir.join("greedy.wap"), dir.join("evil.wap"));
    let (ok, said) = wap(&["build".as_ref(), folder.as_os_str(), "-o".as_ref(), mine.as_os_str()]);
    assert!(ok, "{said}");
    std::fs::copy(&mine, &evil).unwrap();
    assert!(sign(&evil, &[]).0);
    let kept = (dir.join("state/warpine-package-keys").join(GREEDY), dir.join("state/warpine-package-grants").join(GREEDY));
    refused(&evil, "are not allowed yet");
    assert!(!kept.0.exists() && !kept.1.exists());
    let (ok, said) = warpine_says(&["--allow-grants", mine.to_str().unwrap()]);
    assert!(ok, "{said}");
    let granted = std::fs::read(&kept.1).unwrap();
    refused(&evil, "are not allowed yet");
    assert!(!kept.0.exists() && std::fs::read(&kept.1).unwrap() == granted);

    let armored = dir.join("revocation.asc");
    std::fs::write(&armored, revocation).unwrap();
    gpg(&["--batch", "--import", armored.to_str().unwrap()], "");
    std::fs::write(&newer, gpg(&["--export", fingerprint], "")).unwrap();
    let (ok, said) = verify_with(&newer);
    assert!(!ok && said.contains("revoked"), "{said}");
    assert!(!sign(&copy("late.wap"), &[]).0, "a revoked key signs nothing");
    // Learnt by an import, and kept against the package's older copy.
    runs(&signed);
    let (ok, said) = warpine_says(&["--import-package-key", newer.to_str().unwrap()]);
    assert!(ok && said.contains("revoked") && said.contains(ID), "{said}");
    refused(&signed, "revoked");
    assert!(!warpine_says(&["--import-package-key", armored.to_str().unwrap()]).0, "text form");
}

/// SOM in WE programs (ADR-0189): c_som_test and som_idl_test built as
/// x86-64 code, SOM's structures at the pointer's width — the data
/// exports, the initializer protocol, TypeCodes sized as LP64 lays them
/// out, somidl's bindings, apply stubs reading a System V va_list,
/// somDispatch / somApply / somVaBuf, somDispatchD, exceptions. GCC and
/// clang.
fn som_in_we_programs(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))];
    // Each in a folder of its own: several name an object `we_main.o`.
    let build = |sample: &str| {
        let folder = dir.path().join(sample);
        std::fs::create_dir(&folder).unwrap();
        format!("BUILD={}", folder.display())
    };
    for (sample, exe, done) in [("c_som_test", "c_som_test_we.exe", "c_som_test: done 80/80"),
                                ("som_idl_test", "som_idl_test_we.exe", "som_idl_test: done 73/73")] {
        let out = Command::new("make").args(["-s", "-C", &format!("samples/{sample}"), "we"]).args(&vars).arg(build(sample)).output().expect("run make");
        assert!(out.status.success(), "make {sample} ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let (out, code) = run_sample_args(dir.path().join(sample).join(exe).to_str().unwrap(), &[], 30, &[("WARPINE_CRASH_DIALOG", "off")]);
        assert!(!out.contains("FAIL") && out.contains(done), "{sample} ({compiler}):\n{out}");
        assert_eq!(code, 0, "{sample} ({compiler}):\n{out}");
    }
    // The SDK's class libraries as x86-64 code: the Interface
    // Repository reading SOMIR files, and the Workplace Shell's objects
    // stored by one process and found by the next.
    for sample in ["som_ir_test", "wps_object_test", "bus_test", "wps_dll_test"] {
        let out = Command::new("make").args(["-s", "-C", &format!("samples/{sample}"), "we"]).args(&vars).arg(build(sample))
            .arg(format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))).output().expect("run make");
        assert!(out.status.success(), "make {sample} we ({compiler}):\n{}{}",
                String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    std::fs::copy(dir.path().join("som_ir_test/som.ir"), drive_c.join("SOM.IR")).unwrap();
    std::fs::copy(dir.path().join("som_ir_test/zoo.ir"), drive_c.join("ZOO.IR")).unwrap();
    // The WE SOMIR.DLL, on the LIBPATH for som_ir_dyn_we alone (round
    // seven W5): som_ir_test_we checks that no class is found without it.
    std::fs::create_dir_all(drive_c.join("WEDLL")).unwrap();
    std::fs::copy(dir.path().join("som_ir_test/we/dll/somir.dll"), drive_c.join("WEDLL/SOMIR.DLL")).unwrap();
    std::fs::write(drive_c.join("CONFIG.SYS"), "SET SOMIR=C:\\SOM.IR;C:\\ZOO.IR\r\n").unwrap();
    // And the message bus's any values at the pointer's width: a long, a
    // struct with a string and a sequence, errors, a signal.
    // The checked WE classes too (round four): their invariants hold.
    // WPSCLS.DLL and SOMIR.DLL as WE DLLs (round seven W5): a class
    // registered from a WE DLL's SOMInitModule over the WE WPSCLS.DLL,
    // and the Interface Repository's classes from the WE SOMIR.DLL.
    let runs: [(&str, &[&str], &str); 8] = [("som_ir_test/som_ir_test_we.exe", &[], "som_ir_test: done 38/38"),
                                             ("som_ir_test/som_ir_dyn_we.exe", &[], "som_ir_dyn: done 5/5"),
                                             ("wps_dll_test/we/wps_dll_test.exe", &[], "wps_dll_test: done 8/8"),
                                             ("wps_object_test/wps_object_test_we.exe", &["save"], "wps_object_test: done 2/2"),
                                             ("wps_object_test/wps_object_test_we.exe", &["load"], "wps_object_test: done 4/4"),
                                             ("wps_object_test/wps_object_test_we_checked.exe", &["save"], "wps_object_test: done 2/2"),
                                             ("wps_object_test/wps_object_test_we_checked.exe", &["load"], "wps_object_test: done 4/4"),
                                             ("bus_test/bus_test_we.exe", &[], "bus_test: done 17/17")];
    for (exe, args, done) in runs {
        let libpath = if exe == "som_ir_test/som_ir_dyn_we.exe" { "LIBPATH=C:\\WEDLL\r\n" } else { "" };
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

tests! {
    som_in_we_programs_from_gcc: som_in_we_programs("gcc");
    som_in_we_programs_from_clang: som_in_we_programs("clang");
}

/// c_som_test (ADR-0122): SOM from GCC and clang with the SDK's som.h —
/// the data exports through WrpSomDataExport, and Warpine's initializer
/// protocol over a diamond, a class that inherits its initializer and a
/// multiple-inheritance merge; then TypeCodes (ADR-0128), sized against
/// each compiler's own `sizeof` and `__alignof__`.
fn som_runs_the_initializer_protocol(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping c_som_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
    assert!(text.contains("c_som_test: done 80/80"), "{compiler}:\n{text}");
    assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
}

tests! {
    som_from_gcc_runs_the_initializer_protocol: som_runs_the_initializer_protocol("gcc");
    som_from_clang_runs_the_initializer_protocol: som_runs_the_initializer_protocol("clang");
}

/// A notification `Notify` carried: its application name, summary and
/// body, and its `image-data` hint's width, height and byte count when it
/// had one (ADR-0171 addendum).
type HostNotification = (String, String, String, Option<(i32, i32, usize)>);

/// A fake host session bus at `socket` (ADR-0171): every connection logs
/// in with `EXTERNAL`, says `Hello`, asks `GetCapabilities` (answered with
/// `caps`), reads the Settings portal's `reduced-motion` (1 with
/// `reduced-motion` in `caps`, after 2.4 s with `late`, ADR-0216) and sends `Notify` calls, which
/// are kept. A notification with
/// actions gets its first action chosen and then is dismissed: the
/// signals `ActionInvoked` and `NotificationClosed` (reason 2) go to the
/// connections that asked `GetNameOwner` after their `AddMatch` (ADR-0171
/// addendum), from `:1.9`, the name given them. The D-Bus wire format
/// written and read by hand, little-endian, as Warpine writes it.
pub fn fake_host_bus(socket: &Path, caps: &'static [&'static str]) -> std::sync::Arc<std::sync::Mutex<Vec<HostNotification>>> {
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
            } else if has("ReadOne") && m[body_at..].windows(14).any(|w| w == b"reduced-motion") {
                // The Settings portal's variant of a `u` (ADR-0216).
                if caps.contains(&"late") { std::thread::sleep(Duration::from_millis(2400)); }
                let mut body = vec![1, b'u', 0, 0];
                body.extend(u32::from(caps.contains(&"reduced-motion")).to_le_bytes());
                reply(serial, call, "v", &body)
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

/// host_notify_test (ADR-0171 step 2): `WrpNotifyHost` (ADR-0246) from a
/// PM program of either width, through the desktop server and with `WARPINE_DESKTOP=local`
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
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", build.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/host_notify_test", "all", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = build.path().join("host_notify_test.exe");
    // Each run in a session of its own, so each has a desktop server of its
    // own with the bus address it was started with.
    let run_of = |exe: &Path, desktop: Option<&str>, address: &str, mode: Option<&str>, target: &str| {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cmd = Command::new("timeout");
        cmd.arg("90").arg(warpine()).arg(exe).args(mode)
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
    let run = |desktop: Option<&str>, address: &str, mode: Option<&str>, target: &str| run_of(&exe, desktop, address, mode, target);
    // A WE program's own value comes back whole, through the server and not.
    for desktop in [None, Some("local")] {
        let socket = build.path().join(format!("bus-we-{}", desktop.unwrap_or("server")));
        let _kept = fake_host_bus(&socket, &["body"]);
        let text = run_of(&build.path().join("host_notify_test_we.exe"), desktop, &format!("unix:path={}", socket.display()), None, "auto");
        assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 17/17"), "WE, {desktop:?}:\n{text}");
    }
    for desktop in [None, Some("local")] {
        let socket = build.path().join(format!("bus-{}", desktop.unwrap_or("server")));
        let kept = fake_host_bus(&socket, &["body", "body-markup"]);
        let text = run(desktop, &format!("unix:path={}", socket.display()), None, "auto");
        assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 17/17"), "{desktop:?}:\n{text}");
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
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 6/6"), "no bus:\n{text}");
    // ADR-0171 step 3: WARPINE_NOTIFICATIONS=desktop never asks the host;
    // `host` shows a notification nowhere when the host fails.
    let socket = build.path().join("bus-desktop");
    let kept = fake_host_bus(&socket, &["body"]);
    let text = run(None, &format!("unix:path={}", socket.display()), Some("none"), "desktop");
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 6/6"), "desktop:\n{text}");
    assert!(kept.lock().unwrap().is_empty(), "the host was asked");
    let text = run(None, &nobody, Some("nowhere"), "host");
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 6/6"), "host:\n{text}");
    // ci/check_desktop.sh's mode: a plain one, one with an icon, one with
    // actions, and what came back (the fake host chooses the first, then
    // closes it, dismissed).
    let socket = build.path().join("bus-one");
    let kept = fake_host_bus(&socket, &["body"]);
    let text = run(None, &format!("unix:path={}", socket.display()), Some("one"), "host");
    assert!(!text.contains("FAIL") && text.contains("host_notify_test: done 8/8"), "one:\n{text}");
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
fn programs_talk_over_the_session_bus(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping bus_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/bus_test"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let settings = dir.path().join("settings.toml");
    std::fs::write(&settings, "[sound]\nenabled = false\n").unwrap();
    let out = Command::new("timeout").arg("60").arg(warpine()).args(["--cgroup", "off"]).arg(dir.path().join("bus_test.exe"))
        .env("WARPINE_HEADLESS", "1")
        // bus_test imports PMWIN (its `settings` mode), so it is a PM
        // program with a desktop server: never the user's display.
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .env("XDG_DATA_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .envs(PINNED_ENV.iter().copied())
        .env("WARPINE_SETTINGS_FILE", &settings).env("WARPINE_NAMESPACES", "on")
        .env("RUST_LOG", "error")
        .stdin(Stdio::null())
        .output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAIL"), "{compiler}:\n{text}");
    assert!(text.contains("bus_test: done 17/17"), "{compiler}:\n{text}");
    assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
    // The launcher the confined program started has the settings it
    // cannot read, and the user's variables, but not the protection
    // switched off for that run (ADR-0225; code review 2026-12-23).
    let marker = dir.path().display().to_string();
    let environment = std::fs::read_dir("/proc").expect("/proc").flatten().find_map(|e| {
        let cmd = String::from_utf8_lossy(&std::fs::read(e.path().join("cmdline")).ok()?).into_owned();
        (cmd.contains("--bus-launcher") && cmd.contains(&marker)).then(|| std::fs::read(e.path().join("environ")).expect("its environment"))
    }).expect("the launcher runs on for a while");
    let environment = String::from_utf8_lossy(&environment).replace('\0', "\n");
    assert!(environment.contains("WARPINE_PASSED_SETTINGS=") && environment.contains("[sound]\nenabled = false\n")
            && environment.contains("WARPINE_NAMESPACES=on\n"), "{compiler}:\n{environment}");
    assert!(!environment.contains("WARPINE_CGROUP=") && !environment.contains("WARPINE_RUN_ONLY="), "{compiler}:\n{environment}");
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

tests! {
    programs_talk_over_the_session_bus_from_gcc: programs_talk_over_the_session_bus("gcc");
    programs_talk_over_the_session_bus_from_clang: programs_talk_over_the_session_bus("clang");
}

/// The bus killed while programs use it (ADR-0223), at both widths: with a
/// call and a WrpBusReceive waiting, the broker is killed; both end with
/// ERROR_BROKEN_PIPE, WrpBusOpen starts a new broker, and a service answers
/// on it. Then the new broker's launcher is killed, and a call starts the
/// installed package that provides the name by itself.
#[test]
fn a_killed_bus_gives_errors_and_starts_again() {
    use std::io::{BufRead, Write};
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = ["CC=gcc".to_string(), shared_sdk::build("gcc"), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/bus_test", "all", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    std::thread::scope(|s| for exe in ["bus_test.exe", "bus_test_we.exe"] {
        let dir = dir.path();
        s.spawn(move || {
            let home = dir.join(format!("{exe}.home"));
            let (apps, svc) = (home.join("warpine/drive_c/WARPINE/APPS"), home.join("svc"));
            for d in [&apps, &svc] { std::fs::create_dir_all(d).unwrap(); }
            std::fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            std::fs::copy(dir.join(exe), svc.join("LATESVC.EXE")).unwrap();
            std::fs::write(svc.join("WAP.TOML"), "[package]\nformat = \"2\"\nid = \"org.example.late\"\nname = \"Late service\"\n\
                version = \"1\"\nprogram = \"LATESVC.EXE\"\n[bus]\nprovides = [\"org.example.late\"]\n").unwrap();
            let built = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&svc).arg("-o").arg(apps.join("LATE.WAP")).output().expect("wap build");
            assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
            let mut child = Command::new("timeout").arg("100").arg(warpine()).arg(dir.join(exe)).arg("broken")
                .env("WARPINE_HEADLESS", "1").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
                .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
                .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_BUS_LAUNCHER")
                .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
                .spawn().expect("run warpine");
            let mut told = child.stdin.take().unwrap();
            let mut text = String::new();
            for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
                match line.as_str() {
                    "bus_test: kill the broker in a call" => {
                        // The call is made right after the line.
                        std::thread::sleep(Duration::from_secs(1));
                        kill_session_process(&home, "--bus-server");
                    }
                    "bus_test: kill the launcher" => {
                        kill_session_process(&home, "--bus-launcher");
                        told.write_all(b"done\r\n").unwrap();
                    }
                    _ => {}
                }
                text += &line;
                text.push('\n');
            }
            let status = child.wait().expect("bus_test");
            end_session(&home);
            assert!(!text.contains("FAIL") && text.contains("bus_test: done 13/13"), "{exe}:\n{text}");
            assert!(status.success(), "{exe}:\n{text}");
        });
    });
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
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

/// A makefile that includes `sdk/os2.mk` gets every part of the SDK built
/// that its rules name, in a folder of its own: the other tests share one
/// that is there already ([`shared_sdk`]), without those rules.
#[test]
fn os2_mk_builds_each_part_of_the_sdk() {
    const PARTS: [&str; 17] = ["OS2_LIBC", "OS2_CRT0", "OS2_DLL0", "OS2_LIBCXX", "OS2_LIBWPS", "OS2_WPS_DLL", "OS2_LIBWPS_CHECKED",
                               "OS2_LIBSOMIR", "OS2_SOM_IR", "OS2_SOMIR_DLL", "OS2_WE_LIBC", "OS2_WE_LIBCXX", "OS2_WE_LIBWPS",
                               "OS2_WE_LIBWPS_CHECKED", "OS2_WE_LIBSOMIR", "OS2_WE_WPS_DLL", "OS2_WE_SOMIR_DLL"];
    if Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let parts = PARTS.map(|p| format!("$({p})")).join(" ");
    let makefile = dir.path().join("Makefile");
    let sdk = std::env::current_dir().unwrap().join("sdk");
    std::fs::write(&makefile, format!("WARPINE_SDK = {}\nall: parts\ninclude $(WARPINE_SDK)/os2.mk\n\
                                       parts: {parts}\n\t@echo built $(words $(wildcard $^))\n", sdk.display())).unwrap();
    let make = |more: &[&str]| {
        let out = Command::new("make").args(["-s", "--no-print-directory", "-C"]).arg(dir.path())
            .args(["CC=gcc", &format!("OS2_BUILD={}", dir.path().join("sdk").display())])
            .args([format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")), format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))])
            .args(more).env("LC_ALL", "C").output().expect("run make");
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    // Told that it is ready, make builds none of it and says what is missing.
    let (built, text) = make(&[shared_sdk::READY]);
    assert!(!built && text.contains("No rule to make target"), "{text}");
    let (built, text) = make(&[]);
    assert!(built && text.contains(&format!("built {}", PARTS.len())), "{text}");
}

tests! {
    /// Text Editor (apps/textedit, ADR-0148), built by GCC and clang: opened
    /// on C:\NOTE.TXT, Ctrl+End and typing append a line, Ctrl+S saves it,
    /// Ctrl+F finds a word ignoring case, and Alt+F4 closes the unchanged text
    /// at once; a second run types at the start, and Alt+F4's "save the
    /// changes?" box saves on Enter (Yes). Then `make install` puts it on
    /// drive C with its help library, and F1 shows a help panel (golden
    /// picture `textedit_help`).
    text_editor_built_by_gcc_edits_and_saves: text_editor_session("gcc", false);
    text_editor_built_by_clang_edits_and_saves: text_editor_session("clang", false);
}

tests! {
    /// The Text Editor built as a WE program (`make we`, ADR-0148 addendum),
    /// by GCC and clang: the same sessions as the 32-bit build's, the same
    /// files saved and the same golden pictures (the help panel through the
    /// 64-bit HELPINIT, the owner-drawn Edit menu); installed by
    /// `make install-we`. The package step stays 32-bit's.
    text_editor_built_as_we_by_gcc_edits_and_saves: text_editor_session("gcc", true);
    text_editor_built_as_we_by_clang_edits_and_saves: text_editor_session("clang", true);
}

/// System Setup (`apps/config`, ADR-0204), built by GCC and clang at both
/// widths, against host settings mapping a read-only drive D: and an
/// 800 x 600 desktop:
/// - `CONFIG /LIST` shows drive D: with its label and the desktop size;
/// - on the Language page (ADR-0233), keys choose Taiwanese Mandarin, Japan
///   and a code page, and Enter saves them in CONFIG.SYS: the next program
///   has Japan's formats and that language; a single aspect set in its
///   dialog is a line of its own;
/// - on the Colours page, a desktop colour typed and saved reaches the
///   next process with `/APPLY` (as the Workplace Shell's desktop applies
///   it at a session's start), and a desktop server the next program
///   starts draws the desktop in it without either;
/// - the installed Text Editor package's permissions are listed.
fn system_setup_shows_and_saves_settings(compiler: &str, we: bool) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) { eprintln!("skipping config with {compiler}: not installed"); return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    let (target, program) = if we { ("we", "config_we.exe") } else { ("all", "config.exe") };
    let out = Command::new("make").args(["-s", "-C", "apps/config", target]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make ({compiler}, we {we}):\n{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let program = as_installed(dir.path(), program);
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
    // So long a manifest that its lines alone fill the page: what warns of
    // the package has its room still.
    let long = format!("read = [\n{}]\n", (0..150).map(|i| format!("  \"D:\\\\FOLDER WITH A LONG NAME, NUMBER {i:03}\",\n")).collect::<String>());
    std::fs::write(risky.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.risky\"\nname = \"Risky\"\nversion = \"1\"\n\
                                            program = \"RISKY.EXE\"\n[permissions]\nwrite = [\"D:\"]\nnetwork = \"server\"\n".to_string() + &long).unwrap();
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
            .envs(PINNED_ENV.iter().copied().filter(|(k, _)| !matches!(*k, "WARPINE_COUNTRY" | "WARPINE_CODEPAGE" | "WARPINE_LANGUAGE")))
            .env_remove("WARPINE_COUNTRY").env_remove("WARPINE_CODEPAGE").env_remove("WARPINE_LANGUAGE")
            // Nor does the host's own language decide.
            .env("LC_ALL", "C").env_remove("LANGUAGE")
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
    assert!(list.contains("config: input methods host next CTRL+SHIFT bar FLOATING") && !list.contains("config: input engine"), "{what}:\n{list}");
    if package.exists() {
        assert!(list.contains("config: package org.warpine.textedit") && list.contains("network = \"none\""), "{what}:\n{list}");
    }
    // What the lists have, "(not set)" first.
    let down = |from: u32, n: u32| (0..n).map(|i| format!("{} key down\n", from + i * 25)).collect::<String>();
    const CHINESE_TAIWAN: u32 = 6;
    // The page speaks Mandarin once it is saved, and its lists are in the
    // order of the Mandarin names (ADR-0237).
    const GERMANY_IN_MANDARIN: u32 = 48;
    const JAPAN: u32 = 26;
    let out = run(&["/PAGE", "LANGUAGE"], Some(&format!("{}1700 key tab\n1710 key tab\n1720 key tab\n{}2500 key tab\n2550 text 950\n2700 key enter\n3400 key alt+f4\n20000 quit\n",
                                                        down(1500, CHINESE_TAIWAN), down(1750, JAPAN))));
    assert!(out.contains("config: saved locale COUNTRY=JP;LANG=zh_TW codepage 950 (0)"), "{what}:\n{out}");
    let config_sys = std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap();
    assert_eq!(config_sys, "COUNTRY=081,C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\nCODEPAGE=950\r\nSET LANG=zh_TW\r\n", "{what}");
    let list = run(&["/LIST"], None);
    assert!(list.contains("config: country 81 codepage 950") && list.contains("config: locales zh_TW zh_TW zh_TW ja_JP ja_JP ja_JP"),
            "{what}: CONFIG.SYS's choices for the next program:\n{list}");
    // Germany's numbers alone, in the dialog of the single aspects; the
    // focus is on the page again after it, and Alt+S saves.
    let out = run(&["/PAGE", "LANGUAGE"], Some(&format!("1500 key alt+a\n2100 key tab\n2200 key tab\n{}4000 key enter\n4600 key alt+s\n5300 key alt+f4\n20000 quit\n",
                                                        down(2300, GERMANY_IN_MANDARIN))));
    assert!(out.contains("config: saved locale COUNTRY=JP;LANG=zh_TW;LC_NUMERIC=de_DE codepage 950 (0)"), "{what}:\n{out}");
    let one = std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap();
    assert_eq!(one, format!("{config_sys}SET LC_NUMERIC=de_DE\r\n"), "{what}");
    assert!(run(&["/LIST"], None).contains("config: locales zh_TW zh_TW zh_TW ja_JP ja_JP de_DE"), "{what}");
    // A second and a third language (ADR-0236), chosen on the page: the
    // next program has them, and one behind them is kept.
    const JAPANESE_IN_MANDARIN: u32 = 6;
    const ENGLISH_IN_MANDARIN: u32 = 21;
    let out = run(&["/PAGE", "LANGUAGE"], Some(&format!("1500 key tab\n{}2300 key tab\n{}2900 key alt+s\n3600 key alt+f4\n20000 quit\n",
                                                        down(1550, JAPANESE_IN_MANDARIN), down(2350, ENGLISH_IN_MANDARIN))));
    assert!(out.contains("config: saved locale COUNTRY=JP;LANG=zh_TW;LANGUAGE=zh_TW:ja_JP:en_US;LC_NUMERIC=de_DE codepage 950 (0)"), "{what}:\n{out}");
    assert_eq!(std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap(),
               format!("{config_sys}SET LANGUAGE=zh_TW:ja_JP:en_US\r\nSET LC_NUMERIC=de_DE\r\n"), "{what}");
    assert!(run(&["/LIST"], None).contains("config: languages zh_TW:ja_JP:en_US\n"), "{what}");
    std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), "SET LANGUAGE = zh_TW:ja::en_US.UTF-8:de_DE\r\n").unwrap();
    let out = run(&["/PAGE", "LANGUAGE"], Some(&format!("1500 key tab\n{}2900 key alt+s\n3600 key alt+f4\n20000 quit\n",
        down(1550, 45).replace("down", "up"))));
    assert!(out.contains("config: saved locale LANG=zh_TW;LANGUAGE=zh_TW:en_US:de_DE codepage 0 (0)"), "{what}: the second one taken out:\n{out}");
    assert_eq!(std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap(), "SET LANG=zh_TW\r\nSET LANGUAGE=zh_TW:en_US:de_DE\r\n", "{what}");
    // One aspect of another region of the country's code (3) stays that one
    // aspect; the old lines go.
    std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"),
                   "SET LC_ALL_X=1\r\nset lang = de_DE.UTF-8\r\nSET LC_TIME=es_AR\r\ncountry=3\r\nREM kept").unwrap();
    let out = run(&["/PAGE", "COUNTRY"], Some("1700 key alt+s\n2400 key alt+f4\n20000 quit\n"));
    assert!(out.contains("config: saved locale COUNTRY=MX;LANG=de_DE;LC_TIME=es_AR codepage 0 (0)"), "{what}: the page's old name too:\n{out}");
    let shared = std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap();
    assert_eq!(shared, "SET LC_ALL_X=1\r\nREM kept\r\nCOUNTRY=003,C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\nSET LANG=de_DE\r\n\
                        SET LC_TIME=es_AR\r\n", "{what}");
    // What CONFIG.SYS holds, saved as it is: the text the session gets, and
    // the file unchanged. A region of a shared code is told by its aspects;
    // a language's own in its region (fr_CH) is no aspect apart; messages
    // in another language than the rest stay so; and a locale Warpine does
    // not know is kept in the file and left out of the session's.
    for (lines, text) in [
        ("COUNTRY=003|SET LANG=de_DE|SET LC_TIME=es_AR|SET LC_MONETARY=es_AR|SET LC_NUMERIC=es_AR", "COUNTRY=AR;LANG=de_DE"),
        ("COUNTRY=003|SET LANG=es_AR|SET LC_TIME=es_CL|SET LC_MONETARY=es_AR|SET LC_NUMERIC=es_AR", "COUNTRY=AR;LANG=es_AR;LC_TIME=es_CL"),
        ("COUNTRY=007|SET LANG=ru_RU|SET LC_TIME=ru_KZ|SET LC_MONETARY=ru_KZ|SET LC_NUMERIC=ru_KZ", "COUNTRY=KZ;LANG=ru_RU"),
        ("COUNTRY=041|SET LANG=fr_CH|SET LC_TIME=de_CH", "COUNTRY=CH;LANG=fr_CH;LC_TIME=de_CH"),
        ("COUNTRY=049|SET LANG=ja_JP|SET LC_COLLATE=en_US", "COUNTRY=DE;LANG=ja_JP;LC_COLLATE=en_US"),
        ("COUNTRY=049|SET LANG=de_LU|SET LC_COLLATE=et_EE", "COUNTRY=DE")] {
        let country = |l: &str| l.strip_prefix("COUNTRY=").map_or_else(|| format!("{l}\r\n"), |c| format!("COUNTRY={c},C:\\OS2\\SYSTEM\\COUNTRY.SYS\r\n"));
        let file: String = lines.split('|').map(country).collect();
        std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), &file).unwrap();
        let out = run(&["/PAGE", "LANGUAGE"], Some("1700 key alt+s\n2400 key alt+f4\n20000 quit\n"));
        assert!(out.contains(&format!("config: saved locale {text} codepage 0 (0)")), "{what}: {lines}:\n{out}");
        assert_eq!(std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap(), file, "{what}: {lines}");
    }
    std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), "SET LANG=en_US\r\nSET LC_MESSAGES=ja_JP\r\n").unwrap();
    let out = run(&["/PAGE", "LANGUAGE"], Some("1700 key alt+s\n2400 key alt+f4\n20000 quit\n"));
    assert!(out.contains("config: saved locale LANG=ja_JP;LC_TIME=en_US;LC_MONETARY=en_US;LC_NUMERIC=en_US;LC_COLLATE=en_US;LC_CTYPE=en_US codepage 0 (0)"), "{what}:\n{out}");
    std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), &config_sys).unwrap();
    // A country the settings file gives wins, and the page says so
    // (ADR-0225).
    let kept = std::fs::read_to_string(&settings).unwrap();
    std::fs::write(&settings, format!("{kept}\n[locale]\ncountry = 49\n")).unwrap();
    let out = run(&["/PAGE", "LANGUAGE"], Some("2600 key alt+f4\n20000 quit\n"));
    assert!(out.contains("config: The host's settings decide the region."), "{what}:\n{out}");
    assert!(run(&["/LIST"], None).contains("config: country 49 codepage 950"), "{what}");
    std::fs::write(&settings, kept).unwrap();
    // A CONFIG.SYS past what it reads whole (256 KB) is left as it is,
    // not written back as the two lines alone (code review 2026-12-16).
    let big = format!("REM {}\r\n", "x".repeat(300 * 1024));
    std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), &big).unwrap();
    let out = run(&["/PAGE", "LANGUAGE"], Some("1500 key down\n1900 key enter\n2600 key alt+f4\n20000 quit\n"));
    assert!(out.contains("config: locale not saved"), "{what}:\n{out}");
    assert_eq!(std::fs::read_to_string(home.join("warpine/drive_c/CONFIG.SYS")).unwrap(), big, "{what}: CONFIG.SYS kept");
    // A second code page is kept behind the new first one (round nine
    // S1: CODEPAGE=ppp,sss lost its sss).
    std::fs::write(home.join("warpine/drive_c/CONFIG.SYS"), "REM kept\r\nCODEPAGE=437,850\r\n").unwrap();
    let out = run(&["/PAGE", "LANGUAGE"], Some("1500 key tab\n1550 key tab\n1600 key tab\n1700 key tab\n1800 text 850\n1900 key enter\n2600 key alt+f4\n20000 quit\n"));
    assert!(out.contains("config: saved locale  codepage 850 (0)"), "{what}:\n{out}");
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
            && !kbd.to_ascii_lowercase().contains("kbd, us") && kbd.contains("COUNTRY=081"), "{what}:\n{kbd}");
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

tests! {
    system_setup_built_by_gcc_shows_and_saves_settings: system_setup_shows_and_saves_settings("gcc", false);
    system_setup_built_by_clang_shows_and_saves_settings: system_setup_shows_and_saves_settings("clang", false);
    system_setup_built_as_we_by_gcc_shows_and_saves_settings: system_setup_shows_and_saves_settings("gcc", true);
    system_setup_built_as_we_by_clang_shows_and_saves_settings: system_setup_shows_and_saves_settings("clang", true);
}

tests! {
    /// System Setup in Japanese (ADR-0237): the texts of its script and of
    /// its code from LANG beside the program (golden picture
    /// `system_setup_keyboard_ja`, the Keyboard page by a click on its tab);
    /// `CONFIG /LIST`, for scripts to read, stays English.
    system_setup_in_japanese: system_setup_speaks_japanese(false);
    system_setup_as_we_in_japanese: system_setup_speaks_japanese(true);
}

/// System Setup under the name it is installed by, whose translations it
/// finds in LANG.
fn as_installed(dir: &Path, program: &str) -> &'static str {
    std::fs::rename(dir.join(program), dir.join("CONFIG.EXE")).unwrap();
    "CONFIG.EXE"
}

fn system_setup_speaks_japanese(we: bool) {
    let compiler = "gcc";
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !compiler_available(compiler) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (target, program) = if we { ("we", "config_we.exe") } else { ("all", "config.exe") };
    let out = Command::new("make").args(["-s", "-C", "apps/config", target])
        .args([format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(), format!("BUILD={}", dir.path().display()),
               format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")), format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))])
        .output().expect("run make");
    assert!(out.status.success(), "make: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let program = dir.path().join(as_installed(dir.path(), program));
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let home = home.to_str().unwrap();
    let japanese = [("XDG_DATA_HOME", home), ("XDG_STATE_HOME", home), ("WARPINE_LANGUAGE", "ja_JP"), ("WARPINE_CODEPAGE", "932")];
    check_gui_golden_with("system_setup_keyboard_ja", program.to_str().unwrap(),
                          "1500 click 520 342\n2500 dump {dump}\n2700 quit\n", &japanese, !we);
    let listed = Command::new("timeout").arg("30").arg(warpine()).arg(&program).arg("/LIST")
        .envs(PINNED_ENV.iter().copied()).envs(japanese).env("XDG_RUNTIME_DIR", home).env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null()).stderr(Stdio::null()).output().expect("run warpine");
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(listed.is_ascii() && listed.contains("config: colours not saved") && listed.contains("config: languages ja_JP"), "{listed}");
}

/// The Text Editor's sessions, for its 32-bit build or (`we`) its WE one.
fn text_editor_session(compiler: &str, we: bool) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    let (target, program, install) = if we { ("we", "textedit_we.exe", "install-we") }
                                     else { ("all", "textedit.exe", "install") };
    if !compiler_available(compiler) {
        eprintln!("skipping textedit with {compiler}: not installed");
        return;
    }
    let compiler_name = compiler;
    let compiler = &*if we { format!("{compiler_name} (WE)") } else { compiler_name.to_owned() };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler_name}"), shared_sdk::build(compiler_name), shared_sdk::READY.to_string(),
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
    // File > Job properties (ADR-0238): the next paper after the region's
    // Letter, Legal, on its side; then the print is of that paper.
    run_with(&["C:\\REPL.TXT"], "1200 key f10\n1400 text f\n1600 text j\n2200 key down\n2400 key tab\n2600 key right\n2800 key enter\n\
                                  3300 key f10\n3500 text f\n3700 text p\n4700 key enter\n5100 key alt+f4\n20000 quit\n");
    let printed = std::fs::read_dir(drive_c.join("SPOOL")).ok().and_then(|mut d| d.next()?.ok()).map(|e| std::fs::read(e.path()).unwrap());
    let (_, pages) = super::pdf_reader::read(&printed.expect("a print"));
    assert_eq!((pages.len(), pages[0].size), (1, (1008.0, 612.0)), "{compiler}: Legal on its side");
    assert_eq!(pages[0].text().trim(), "x A b a", "{compiler}: its text is text");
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
    // The same menu in Japanese (ADR-0237), from LANG beside the program:
    // the items the editor draws have the menu's texts.
    check_gui_golden_with("textedit_edit_menu_ja", exe.to_str().unwrap(),
                          "1200 key f10\n1400 key right\n1600 key down\n1800 key down\n1900 key down\n\
                           2400 dump {dump}\n2500 quit\n",
                          &[("XDG_DATA_HOME", home), ("XDG_STATE_HOME", home), ("WARPINE_LANGUAGE", "ja_JP"), ("WARPINE_CODEPAGE", "932")], writes);
    if we { return; }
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
    // The package has the translations too: the Replace dialog and a
    // message of the code's in Mandarin.
    check_gui_golden_with("textedit_replace_zh_tw", dir.path().join("textedit.wap").to_str().unwrap(),
                          "1500 key ctrl+h\n2000 text abc\n2300 key alt+f\n3000 dump {dump}\n3100 quit\n",
                          &[("XDG_DATA_HOME", home), ("XDG_STATE_HOME", home), ("WARPINE_LANGUAGE", "zh_TW"), ("WARPINE_CODEPAGE", "950")], writes);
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

/// `samples/wps_object_test` built by `compiler`, with a home (`XDG_DATA_HOME`)
/// in the same folder whose drive C holds the packages its checks open.
fn wps_object_test(compiler: &str) -> Option<tempfile::TempDir> {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return None; }
    let publisher = GpgHome::new()?;
    publisher.gpg(&["--batch", "--quick-gen-key", "A Publisher", "ed25519", "cert,sign", "1y"], "");
    if !compiler_available(compiler) {
        eprintln!("skipping wps_object_test with {compiler}: not installed");
        return None;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
    // Signed, for its Settings notebook's Package page, which shows the
    // old signature (ADR-0165 addendum).
    let wap = |args: &[&std::ffi::OsStr]| {
        let out = Command::new(env!("CARGO_BIN_EXE_wap")).args(args).env("GNUPGHOME", publisher.path()).output().expect("wap");
        assert!(out.status.success(), "wap {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let key = dir.path().join("test.key");
    std::fs::write(&key, format!("WARPINE WAP KEY 1\n{}\n", "5".repeat(64))).unwrap();
    wap(&["sign".as_ref(), dir.path().join("warpine/drive_c/PKG.WAP").as_os_str(), "--old-key".as_ref(), key.as_os_str()]);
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
    Some(dir)
}

/// The checked program (libwps with its invariants checked after every
/// change of a list, ADR-0191 addendum) makes the same checks as
/// [`wps_object_classes_run`]'s, which take it far longer.
fn checked_wps_classes_keep_their_invariants(compiler: &str) {
    let Some(dir) = wps_object_test(compiler) else { return };
    // The checked program checks every list after every change (its
    // threads check makes hundreds), so it gets longer than the other:
    // about 2 minutes on CI's runners, past 3 on a loaded one (the gcc
    // entry of 2026-12-17 stopped at 619 of 621 checks at 180 s).
    let out = Command::new("timeout").arg("400").arg(warpine()).arg(dir.path().join("wps_object_test_checked.exe"))
        .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path()).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .env("WARPINE_DESKTOP", "local").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("broke an invariant") && !text.contains("FAIL"), "{compiler}, checked libwps:\n{text}");
    assert!(text.contains("wps_object_test: done 694/694"), "{compiler}, checked libwps:\n{text}");
    // And it stops at a break: an object listed as holding a lock it
    // was never given.
    let out = Command::new("timeout").arg("30").arg(warpine()).arg(dir.path().join("wps_object_test_checked.exe"))
        .arg("brokencheck")
        .env("WARPINE_HEADLESS", "1").env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path()).envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .env("WARPINE_DESKTOP", "local").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null()).output().expect("run warpine");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("libwps: wpAddToContent (locked) broke an invariant: listings hold more locks than the object has"),
            "{compiler}, checked libwps on a break:\n{text}");
    assert_eq!(out.status.code(), Some(3), "{compiler}: the checked libwps ends the program");
}

tests! {
    checked_wps_classes_built_by_gcc_keep_their_invariants: checked_wps_classes_keep_their_invariants("gcc");
    checked_wps_classes_built_by_clang_keep_their_invariants: checked_wps_classes_keep_their_invariants("clang");
}

/// The Workplace Shell classes' own checks, objects stored by one process
/// and found by the next, and two programs making objects at once.
fn wps_object_classes_run(compiler: &str) {
    let Some(dir) = wps_object_test(compiler) else { return };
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
    assert!(text.contains("wps_object_test: done 694/694"), "{compiler}:\n{text}\n{}", String::from_utf8_lossy(&out.stderr));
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

tests! {
    wps_object_classes_built_by_gcc_run: wps_object_classes_run("gcc");
    wps_object_classes_built_by_clang_run: wps_object_classes_run("clang");
}

/// wps_dll_test (ADR-0162): a Workplace class in a DLL of its own. The
/// program and WPSMEMO.DLL (Memo, derived from WPAbstract) both link
/// WPSCLS.DLL, the SDK's classes as a DLL; the program registers Memo,
/// creates one and asks for it, so libwps loads the class from its DLL and
/// its parent is the program's own WPAbstract. Built by GCC and clang.
fn wps_class_dll_loads(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping wps_dll_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    wps_class_dll_built_by_gcc_loads: wps_class_dll_loads("gcc");
    wps_class_dll_built_by_clang_loads: wps_class_dll_loads("clang");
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
    let vars = ["CC=gcc".to_string(), shared_sdk::build("gcc"), shared_sdk::READY.to_string(),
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
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 5/5"), "pose:\n{text}");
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
    assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 79/79"), "buspkg:\n{text}");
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
    let noted = (0..300).any(|_| {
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
                 "bus create WPProgram refused to org.warpine.tests.shell: the object is of another class",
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
    // once (the script answers) and the answer kept; the command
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
    // The box's first button, Tab going round from the last, its default. A
    // letter alone answers nothing: it may have been meant for another window.
    std::fs::write(&script, "8500 text a\n9000 key tab\n9300 key enter\n").unwrap();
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
fn som_interface_repository_runs(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping som_ir_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    som_interface_repository_built_by_gcc_runs: som_interface_repository_runs("gcc");
    som_interface_repository_built_by_clang_runs: som_interface_repository_runs("clang");
}

/// file_thread_test (ADR-0168): one thread waits in DosRead on a host FIFO
/// in drive C, fed a byte only 3 s later, while the other creates, writes,
/// reads, queries and deletes a file, all before the byte comes: file I/O
/// runs without the drive manager's lock. GCC and clang.
fn a_threads_slow_read_holds_up_no_other_file_call(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping file_thread_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    a_threads_slow_read_holds_up_no_other_file_call_from_gcc: a_threads_slow_read_holds_up_no_other_file_call("gcc");
    a_threads_slow_read_holds_up_no_other_file_call_from_clang: a_threads_slow_read_holds_up_no_other_file_call("clang");
}

/// wrp_aio_test (ADR-0185): asynchronous I/O through a completion queue —
/// two file reads at offsets, an anonymous pipe read completed by a later
/// write, a loopback receive and send, four bytes past 4 GB, requests of a
/// later size (ADR-0246) — the queue's event semaphore waking
/// DosWaitMuxWaitSem, and a waiting read cancelled by closing its queue.
/// GCC and clang.
fn asynchronous_io_completes_through_a_queue(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping wrp_aio_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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
    assert!(!text.contains("FAIL") && text.contains("wrp_aio_test: done 38/38"), "{compiler}:\n{text}");
    assert_eq!(out.status.code(), Some(0), "{compiler}:\n{text}");
}

tests! {
    asynchronous_io_completes_through_a_queue_from_gcc: asynchronous_io_completes_through_a_queue("gcc");
    asynchronous_io_completes_through_a_queue_from_clang: asynchronous_io_completes_through_a_queue("clang");
}

/// som_bus_test (ADR-0166, step 3): an IDL interface over the bus through
/// the proxies and skeleton `somidl -s bus` writes, from GCC and clang: a
/// service object in a second process, a long, a struct with a string
/// and a sequence, a struct result, an enum, an exception, a `nobus`
/// method, arguments of the wrong type, and a signal into an object of
/// the caller's; then all of it again in C++ (`somidl -s xbus`).
fn som_interfaces_cross_the_bus_through_somidl_bindings(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping som_bus_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    som_interfaces_cross_the_bus_through_somidl_bindings_from_gcc: som_interfaces_cross_the_bus_through_somidl_bindings("gcc");
    som_interfaces_cross_the_bus_through_somidl_bindings_from_clang: som_interfaces_cross_the_bus_through_somidl_bindings("clang");
}

/// som_idl_test (ADR-0122): classes declared in SOM IDL, bound by somidl's
/// C emitters, built by GCC and clang: instance data, a derived class, an
/// override calling its parent's, out arguments, versions, and
/// initializers and destructors in Warpine's protocol; stage S3's two
/// parents, directinitclasses, an init method and copy / assign; stage
/// S4's exceptions in the Environment, a union and an any; and Open Watcom's
/// hello and animals (metaclasses, attributes, sequences, module-scoped
/// names), their C sources unchanged.
fn som_idl_classes_run(compiler: &str) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() { return; }
    if !compiler_available(compiler) {
        eprintln!("skipping som_idl_test with {compiler}: not installed");
        return;
    }
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

tests! {
    som_idl_classes_built_by_gcc_run: som_idl_classes_run("gcc");
    som_idl_classes_built_by_clang_run: som_idl_classes_run("clang");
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

/// ADR-0233: locale_test built as a WE program passes the same checks.
#[test]
fn locale_test_runs_as_a_we_program() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/locale_test", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make we ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    check_locale_test(&dir.path().join("locale_test_we.exe"));
}

/// ADR-0234: uni_test built as a WE program passes the same checks, its
/// stack and its heap past 4 GB too.
#[test]
fn uni_test_runs_as_a_we_program() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/uni_test", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make we ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let exe = dir.path().join("uni_test_we.exe");
    check_uni_test(&exe, &[]);
    check_uni_test(&exe, &[("WARPINE_HIGH_MEMORY", "area")]);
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
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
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

/// Sample `name`, built as a WE program by its `make we`, passes its
/// `count` checks under `script`, its memory below 4 GB and in the area
/// past it.
fn assert_make_we_passes(name: &str, count: u32, script: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    let out = Command::new("make").args(["-s", "-C", &format!("samples/{name}"), "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make we ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let steps = dir.path().join("session.script");
    std::fs::write(&steps, script).unwrap();
    let exe = dir.path().join(format!("{name}_we.exe"));
    let envs: [&[(&str, &str)]; 2] = [&[], &[("WARPINE_HIGH_MEMORY", "area")]];
    let runs = std::thread::scope(|s| {
        envs.map(|env| s.spawn(|| run_gui_script_args(exe.to_str().unwrap(), &[], &steps, true, env))).map(|t| t.join().unwrap())
    });
    for (env, out) in envs.iter().zip(&runs) {
        let failed: Vec<&str> = out.lines().filter(|l| l.starts_with(&format!("{name}: ")) && l.contains("FAIL")).collect();
        assert!(failed.is_empty(), "{env:?}: {failed:#?}\n{out}");
        assert!(out.contains(&format!("{name}: done {count}/{count}")), "{env:?}: {out}");
    }
}

/// ADR-0218: pm_extras_test as a WE program.
#[test]
fn gui_pm_extras_test_runs_as_a_we_program() {
    // (Its window stays until then.)
    assert_make_we_passes("pm_extras_test", 45, "10000 quit\n");
}

/// ADR-0249: pm_over_test as a WE program.
#[test]
fn gui_pm_over_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_over_test", 27, "15000 quit\n");
}

/// ADR-0249: pm_place_test as a WE program.
#[test]
fn gui_pm_place_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_place_test", 44, "15000 quit\n");
}

/// ADR-0249: pm_asked_test as a WE program.
#[test]
fn gui_pm_asked_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_asked_test", 46, ASKED_STEPS);
}

/// ADR-0254: pm_ddf_test as a WE program.
#[test]
fn gui_pm_ddf_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_ddf_test", 36, "6000 key f7\n9000 quit\n");
}

/// ADR-0249: pm_fields_test as a WE program.
#[test]
fn gui_pm_fields_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_fields_test", 45, "9000 quit\n");
}

/// ADR-0249: pm_journal_test as a WE program.
#[test]
fn gui_pm_journal_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_journal_test", 20, "9000 quit\n");
}

/// ADR-0249: pm_class_test as a WE program.
#[test]
fn gui_pm_class_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_class_test", 46, "15000 quit\n");
}

/// ADR-0249: pm_ctlcolor_test as a WE program.
#[test]
fn gui_pm_ctlcolor_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_ctlcolor_test", 28, "15000 quit\n");
}

/// ADR-0249: pm_notice_test as a WE program.
#[test]
fn gui_pm_notice_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_notice_test", 16, "9000 quit\n");
}

/// ADR-0249: pm_ctls_test as a WE program.
#[test]
fn gui_pm_ctls_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_ctls_test", 62, "15000 quit\n");
}

/// ADR-0249: pm_dlgloop_test as a WE program.
#[test]
fn gui_pm_dlgloop_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_dlgloop_test", 55, "9000 quit\n");
}

/// ADR-0249: pm_menus_test as a WE program.
#[test]
fn gui_pm_menus_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_menus_test", 61, MENUS_STEPS);
}

/// ADR-0249: pm_menulook_test as a WE program.
#[test]
fn gui_pm_menulook_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_menulook_test", 29, MENULOOK_STEPS);
}

/// ADR-0249: pm_boxes_test as a WE program.
#[test]
fn gui_pm_boxes_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_boxes_test", 29, "15000 quit\n");
}

/// ADR-0250: pm_drawing_test as a WE program.
#[test]
fn gui_pm_drawing_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_drawing_test", 202, "20000 quit\n");
}

/// ADR-0249: pm_sysbitmap_test as a WE program.
#[test]
fn gui_pm_sysbitmap_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_sysbitmap_test", 34, "4000 quit\n");
}

/// ADR-0249: pm_clipshare_test as WE programs.
#[test]
fn gui_pm_clipshare_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_clipshare_test", 40, "30000 quit\n");
}

/// ADR-0249: pm_newwin_test as a WE program.
#[test]
fn gui_pm_newwin_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_newwin_test", 48, "15000 quit\n");
}

/// ADR-0249: pm_focus_test as a WE program (its dialog is made by
/// WinCreateDlg, which WE has not yet).
#[test]
fn gui_pm_focus_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_focus_test", 25, FOCUS_TEST_SCRIPT);
}

/// ADR-0249: pm_queue_test as a WE program.
#[test]
fn gui_pm_queue_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_queue_test", 34, "30000 quit\n");
}

/// ADR-0249: pm_sysmodal_test as a WE program.
#[test]
fn gui_pm_sysmodal_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_sysmodal_test", 52, SYSMODAL_TEST_SCRIPT);
}

/// ADR-0249: pm_input_test as a WE program.
#[test]
fn gui_pm_input_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_input_test", 25, INPUT_TEST_SCRIPT);
}

/// ADR-0249: pm_send_test as a WE program.
#[test]
fn gui_pm_send_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_send_test", 55, "30000 quit\n");
}

/// ADR-0110: pm_longjmp_test as a WE program.
#[test]
fn gui_pm_longjmp_test_runs_as_a_we_program() {
    assert_make_we_passes("pm_longjmp_test", 12, "30000 quit\n");
}

/// ADR-0238: pm_printer_test built as a WE program (`make we`) passes the
/// same checks (its records have pointers of its width), its memory below 4 GB and in the area past it.
#[test]
fn gui_pm_printer_test_runs_as_a_we_program() {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make { return; }
    let Some(compiler) = ["gcc", "clang"].into_iter().find(|c| compiler_available(c)) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let vars = [format!("CC={compiler}"), shared_sdk::build(compiler), shared_sdk::READY.to_string(),
                format!("BUILD={}", dir.path().display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/pm_printer_test", "we"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make we ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let script = dir.path().join("session.script");
    std::fs::write(&script, super::PRINTER_STEPS).unwrap();
    let exe = dir.path().join("pm_printer_test_we.exe");
    for memory in [None, Some(("WARPINE_HIGH_MEMORY", "area"))] {
        let env: Vec<(&str, &str)> = [("WARPINE_PAPER", "a4")].into_iter().chain(memory).collect();
        let out = run_gui_script_args(exe.to_str().unwrap(), &[], &script, true, &env);
        let failed: Vec<&str> = out.lines().filter(|l| l.starts_with("pm_printer_test: ") && l.contains("FAIL")).collect();
        assert!(failed.is_empty(), "{env:?}: {failed:#?}\n{out}");
        assert!(out.contains("pm_printer_test: done 68/68"), "{env:?}: {out}");
    }
}

/// A run of `program` in the session of its own that `home` holds, on that
/// session's desktop, in a process group of its own.
fn in_the_session(home: &Path, program: &Path, args: &[&str], script: Option<&Path>) -> Command {
    let mut c = Command::new(warpine());
    c.arg(program).args(args)
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    match script { Some(s) => { c.env("WARPINE_GUI_SCRIPT", s); } None => { c.env_remove("WARPINE_GUI_SCRIPT"); } }
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    c
}

/// Two swatches of the Shell's Color Palette dragged onto the sample of
/// another program's font dialog, one after the other (ADR-0218): the
/// dialog's procedure is told of both, the sample shows the second, and OK
/// writes it into the program's FONTDLG.
#[test]
fn gui_a_swatch_dropped_on_a_font_dialogs_sample_is_the_dialogs_colour() {
    const SAMPLE: &str = "samples/pm_extras_test/pm_extras_test.exe";
    if !can_run(SAMPLE) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let dump = home.join("dropped.ppm");
    let script = dir.path().join("session.script");
    std::fs::write(&script, format!("{SAMPLE_DROP_STEPS}9600 dump {}\n10000 click 378 533\n", dump.display())).unwrap();
    let mut shell = in_the_session(&home, &shell_dir.join("WPSHELL.EXE"), &["/COLORPALETTE"], Some(&script)).spawn().expect("start the shell");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let serving = lines.next().and_then(Result::ok).unwrap_or_default();
    let mut program = in_the_session(&home, Path::new(&sample_path(SAMPLE)), &["font"], None).spawn().expect("start the sample");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while program.try_wait().expect("wait").is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(200)); }
    for p in [&shell, &program] {
        // SAFETY: killpg(2) on a process group this test made (its other
        // members: the desktop server, the bus).
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    }
    let _ = shell.wait();
    let out = program.wait_with_output().expect("the sample's output");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(serving.contains("wpshell: serving"), "the shell's first line: {serving}");
    if let Some(keep) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") { let _ = std::fs::copy(&dump, Path::new(&keep).join("sample_drop.ppm")); }
    let shot = parse_ppm(&std::fs::read(&dump).expect("the dump"));
    assert_eq!(gui_pixel(&shot, 360, 420), 0x800080, "the sample in the second colour");
    assert_eq!(gui_pixel(&shot, 520, 540), 0xCCCCCC, "the dialog in its own");
    let said: Vec<&str> = text.lines().filter(|l| l.contains(": told ") || l.contains(": written ")).collect();
    assert_eq!(said, SAMPLE_DROP_SAID, "{text}");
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
    let start = |program: &Path, args: &[&str], script: Option<&Path>| in_the_session(&home, program, args, script);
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

/// clock_change_test (ADR-0222): while the host's clock jumps two hours on,
/// then four back, `DosSleep`, a semaphore's timeout, `DosStartTimer`,
/// `WinStartTimer`, `QSV_MS_COUNT` and `DosTmrQueryTime` count the time that
/// passed, and only the date jumps. The clock is moved for this program
/// alone, by a preloaded `clock_gettime` (`tests/clock_shim`).
#[test]
fn only_the_date_follows_a_jump_of_the_hosts_clock() {
    if !can_run(CLOCK_CHANGE_TEST) || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (shim, moved) = (dir.path().join("shim.so"), dir.path().join("moved"));
    let out = Command::new("gcc").args(["-shared", "-fPIC", "-O1", "-Wall", "-Werror", "-o"]).arg(&shim)
        .arg("tests/clock_shim/clock_shim.c").output().expect("run gcc");
    assert!(out.status.success(), "gcc:\n{}", String::from_utf8_lossy(&out.stderr));
    std::fs::write(&moved, 0i64.to_ne_bytes()).unwrap();
    // In place: the program has the file mapped.
    let clock = std::fs::OpenOptions::new().write(true).open(&moved).unwrap();
    let move_clock = |secs: i64| std::os::unix::fs::FileExt::write_all_at(&clock, &secs.to_ne_bytes(), 0).unwrap();
    let mut child = Command::new("timeout").arg("60").arg(warpine()).arg(sample_path(CLOCK_CHANGE_TEST))
        .envs(PINNED_ENV.iter().copied())
        .env("LD_PRELOAD", &shim).env("CLOCK_SHIM", &moved)
        .env("WARPINE_HEADLESS", "1").env("RUST_LOG", "error")
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().expect("start warpine");
    let mut text = String::new();
    for line in std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap())).map_while(Result::ok) {
        // In the middle of the program's waits of two seconds.
        let jump = match line.trim() { "ready 1" => Some(7200), "ready 2" => Some(-7200), _ => None };
        if let Some(secs) = jump {
            std::thread::sleep(Duration::from_millis(500));
            move_clock(secs);
        }
        text.push_str(&line);
        text.push('\n');
    }
    let status = child.wait().unwrap();
    assert_eq!(text.matches("the date follows the clock OK").count(), 2, "{text}");
    assert!(status.success() && !text.contains("FAIL"), "{status:?}:\n{text}");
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
    let vars = ["CC=gcc".to_string(), shared_sdk::build("gcc"), shared_sdk::READY.to_string(),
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
    let (exe, dll) = if we { ("we/wpshell.exe", "we/wpscls.dll") } else { ("wpshell.exe", "wpscls.dll") };
    std::fs::copy(dir.join(exe), shell_dir.join("WPSHELL.EXE")).unwrap();
    std::fs::copy(shared_sdk::folder("gcc").join(dll), shell_dir.join("WPSCLS.DLL")).unwrap();
    // The translations of both (ADR-0237).
    let copied = Command::new("cp").arg("-r").arg(dir.join("LANG")).arg(&shell_dir).status().expect("run cp");
    assert!(copied.success());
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
/// open when the desktop was added; it ends now (2026-12-11). Before
/// that the desktop server is killed: both go on, on the next one
/// (ADR-0224), with the picture they had.
#[test]
fn the_shell_and_its_programs_end_with_the_session_s_desktop() {
    const PM: &str = "samples/pm_font_test/pm_font_test.exe";
    if !can_run(PM) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let script = dir.path().join("quit.script");
    let (before, after) = (dir.path().join("before.ppm"), dir.path().join("after.ppm"));
    std::fs::write(&script, format!("8000 dump {}\n14000 dump {}\n15000 quit\n", before.display(), after.display())).unwrap();
    // Both name the script: whichever comes first starts the server after
    // the one that dies, and that one has to quit too.
    let start = |program: &std::path::Path, arg: Option<&str>| {
        let mut c = Command::new(warpine());
        c.arg(program).args(arg)
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
            .envs(PINNED_ENV.iter().copied())
            .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        c.env("WARPINE_GUI_SCRIPT", &script);
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    };
    let mut shell = start(&shell_dir.join("WPSHELL.EXE"), Some("/DESKTOP")).spawn().expect("start the shell");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(shell.stdout.take().unwrap()));
    let first = lines.next().and_then(Result::ok).unwrap_or_default();
    assert!(first.contains("the desktop open"), "{first}");
    let mut program = start(std::path::Path::new(&sample_path(PM)), None).stdout(Stdio::null())
        .spawn().expect("start the program");
    let rest = std::thread::spawn(move || lines.map_while(Result::ok).collect::<Vec<_>>());
    let old = picture_at(&before);
    if !old.is_empty() { kill_server(session_server_pid(&home)); }
    let new = picture_at(&after);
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
    // The same but for the Task Bar's clock.
    let ((w, h, old), (.., new)) = (parse_ppm(&old), parse_ppm(&new));
    let other = old.chunks(3).zip(new.chunks(3)).filter(|(a, b)| a != b).count();
    assert!(old.len() == new.len() && other < w * h / 100, "{other} of {} pels differ on the new server", w * h);
}

/// The Workplace Shell killed while programs call it (ADR-0223), at both
/// widths: a request it has taken from its pipe and a call over the bus end
/// with an error at once, and a call waiting for its turn at the pipe starts
/// a new Shell, which carries it out. Then the bus's broker is killed: the
/// same Shell goes back on a new one.
#[test]
fn a_killed_shell_gives_errors_and_starts_again() {
    use std::io::{BufRead, Write};
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    std::thread::scope(|s| for we in [false, true] { s.spawn(move || {
        let dir = tempfile::tempdir().expect("tempdir");
        let (home, _) = install_the_shell_at(dir.path(), we);
        let vars = ["CC=gcc".to_string(), shared_sdk::build("gcc"), shared_sdk::READY.to_string(),
                    format!("BUILD={}", dir.path().display()), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")),
                    format!("SOMIDL={}", env!("CARGO_BIN_EXE_somidl"))];
        let out = Command::new("make").args(["-s", "-C", "samples/wps_shell_test"]).args(&vars).output().expect("run make");
        assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let mut child = Command::new("timeout").arg("100").arg(warpine()).arg(dir.path().join("wps_shell_test.exe")).arg("dies")
            .env("WARPINE_HEADLESS", "1").env("WARPINE_DESKTOP", "local")
            .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
            .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_BUS_LAUNCHER")
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().expect("run warpine");
        let mut told = child.stdin.take().unwrap();
        // The one process running WPSHELL.EXE.
        let shell = || {
            let of = session_processes(&home, None).into_iter().filter(|p| std::fs::read_to_string(format!("/proc/{p}/cmdline"))
                .is_ok_and(|c| c.contains("WPSHELL.EXE"))).collect::<Vec<_>>();
            assert_eq!(of.len(), 1, "one Shell: {of:?}");
            of[0]
        };
        let (mut text, mut second) = (String::new(), 0);
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
            match line.as_str() {
                "wps_shell_test: stop the shell" => {
                    stop_process(shell());
                    told.write_all(b"done\r\n").unwrap();
                }
                "wps_shell_test: kill the shell in three calls" => {
                    // The calls are made right after the line.
                    std::thread::sleep(Duration::from_secs(1));
                    // SAFETY: as above.
                    assert_eq!(unsafe { libc::kill(shell(), libc::SIGKILL) }, 0);
                }
                "wps_shell_test: kill the bus" => {
                    second = shell();
                    kill_session_process(&home, "--bus-server");
                    told.write_all(b"done\r\n").unwrap();
                }
                _ => {}
            }
            text += &line;
            text.push('\n');
        }
        let status = child.wait().expect("wps_shell_test");
        let last = session_processes(&home, None).contains(&second);
        end_session(&home);
        assert!(!text.contains("FAIL") && text.contains("wps_shell_test: done 9/9"), "we {we}:\n{text}");
        assert!(status.success() && last, "we {we}: the same Shell to the end: {last}\n{text}");
    }); });
}

/// The Workplace Shell's desktop with nobody at it keeps to the budgets of
/// a waiting process (ADR-0222), as do the session's services.
#[test]
fn the_idle_shell_uses_almost_no_cpu() {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    // Its end by `timeout` ends the read below too.
    let mut shell = Command::new("timeout").arg("90").arg(warpine()).arg(shell_dir.join("WPSHELL.EXE")).arg("/DESKTOP")
        .env("XDG_DATA_HOME", &home).env("XDG_STATE_HOME", &home).env("XDG_RUNTIME_DIR", &home)
        .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().expect("start the shell");
    let mut first = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(shell.stdout.take().unwrap()), &mut first).unwrap();
    // Its first pictures are drawn after it says so.
    std::thread::sleep(Duration::from_secs(4));
    let used = idle_use(&home, Duration::from_secs(5));
    end_session(&home);
    let _ = shell.wait();
    assert!(first.contains("the desktop open"), "{first}");
    assert!(used.iter().any(|u| u.command.ends_with("WPSHELL.EXE")), "the shell was measured");
    for u in &used {
        // The shell: its pipe's instances, the desktop's and the Task
        // Bar's threads.
        assert_idle(u, if u.command.ends_with("WPSHELL.EXE") { 8 } else { 1 });
    }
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
    // (The shell sends WM_SAVEAPPLICATION at Shut down.)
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
    assert!(text.contains(r#"PROGRAM=C:\\APPS\\FONTTEST.EXE\nPARAMETERS=first\n"#), "the record WM_SAVEAPPLICATION makes: {text}");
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

/// `program` in the session of the Shell installed at `home`, in a process
/// group of its own (for `killpg`); the one that starts the desktop server
/// is given the GUI `script`.
fn on_the_shells_drive(home: &Path, program: &Path, args: &[&str], script: Option<&Path>) -> Command {
    let mut c = Command::new(warpine());
    c.arg(program).args(args)
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .env_remove("WARPINE_PIPE_DIR").env_remove("WARPINE_SESSION").env_remove("WARPINE_DESKTOP")
        .envs(PINNED_ENV.iter().copied())
        .env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    match script {
        Some(script) => c.env("WARPINE_GUI_SCRIPT", script),
        None => c.env_remove("WARPINE_GUI_SCRIPT"),
    };
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    c
}

tests! {
    /// The Workplace Shell in the user's languages (ADR-0237).
    gui_the_shell_in_japanese: shell_speaks("ja_JP", "932", "ja", 166, false);
    gui_the_shell_as_we_in_japanese: shell_speaks("ja_JP", "932", "ja", 166, true);
    gui_the_shell_in_mandarin: shell_speaks("zh_TW", "950", "zh_TW", 100, false);
}

/// The desktop with the Warpine menu, a page of the System folder's
/// Settings and its General page are in `language` (golden pictures
/// `wps_*_NAME`), and a shown title becomes no name on the disk.
/// `folder_x` is where the folder's icon lies, by the order of the titles.
fn shell_speaks(language: &str, codepage: &str, name: &str, folder_x: i32, we: bool) {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell_at(dir.path(), we);
    // One colour behind the pictures.
    std::fs::remove_dir_all(home.join("warpine/drive_c/WARPINE/WALLPAPERS")).unwrap();
    let picture = |n: usize| dir.path().join(format!("{n}.ppm"));
    let mut steps = format!("5000 click 52 14\n6000 dump {}\n6200 key esc\n6600 rclick {folder_x} 55\n7400 key s\n9000 dump {}\n", picture(0).display(), picture(1).display());
    // The pages up to General, the last one; then the window is closed.
    let mut at = 9200;
    for _ in 0..12 {
        steps += &format!("{at} click 399 548\n");
        at += 300;
    }
    at += 700;
    steps += &format!("{at} dump {}\n", picture(2).display());
    // A letter after the shown title, which renames the folder; Undo gives
    // it its own name again, and so does Backspace after another letter.
    // Then a copy of it to C:\, under the name the window offers.
    steps += &format!("{} click 250 262\n{} key end\n{} text x\n{} dump {}\n{} click 122 571\n{} dump {}\n", at + 200, at + 400, at + 500, at + 1200, picture(3).display(), at + 1400, at + 2100, picture(4).display());
    at += 2200;
    steps += &format!("{at} click 250 262\n{} key end\n{} text x\n{} key backspace\n{} key alt+f4\n", at + 200, at + 300, at + 1000, at + 2000);
    steps += &format!("{} rclick {folder_x} 55\n{} key c\n{} click 129 566\n{} quit", at + 3000, at + 3800, at + 5400, at + 7000);
    let script = dir.path().join("script");
    // (A slow machine of the CI had no Settings open after 1.6 s.)
    std::fs::write(&script, slower(&steps, 2)).unwrap();
    let mut shell = on_the_shells_drive(&home, &shell_dir.join("WPSHELL.EXE"), &["/DESKTOP", "/NOLAUNCHPAD"], Some(&script))
        .env("WARPINE_LANGUAGE", language).env("WARPINE_CODEPAGE", codepage).stdout(Stdio::null()).spawn().expect("start the shell");
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while shell.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(100)); }
    // SAFETY: killpg(2) on the process group this test made.
    unsafe { libc::killpg(shell.id() as i32, libc::SIGKILL); }
    let _ = shell.wait();
    for (n, what) in ["menu", "view_page", "general_page"].iter().enumerate() {
        let (w, h, mut rgb) = parse_ppm(&std::fs::read(picture(n)).unwrap_or_else(|e| panic!("{what}: {e}")));
        // The clock.
        for y in 0..28 { rgb[(y * w + 940) * 3..(y * w + w) * 3].fill(0); }
        assert_matches_golden(&format!("wps_{what}_{name}"), w, h, &rgb, !we);
    }
    let rows = |n: usize, rows: std::ops::Range<usize>| {
        let (w, _, rgb) = parse_ppm(&std::fs::read(picture(n)).unwrap());
        rows.flat_map(|y| rgb[(y * w + 130) * 3..(y * w + 400) * 3].to_vec()).collect::<Vec<u8>>()
    };
    let (field, title_bar) = (254..270, 171..187);
    assert_ne!(rows(2, field.clone()), rows(3, field.clone()), "nothing typed");
    assert_eq!(rows(2, field.clone()), rows(4, field), "Undo shows the title it began with");
    // The window's own title follows, in the user's language again at last.
    assert_ne!(rows(2, title_bar.clone()), rows(3, title_bar.clone()), "the window keeps the old title");
    assert_eq!(rows(2, title_bar.clone()), rows(4, title_bar), "the window's title after Undo");
    let names = |folder: &str| std::fs::read_dir(home.join("warpine/drive_c").join(folder)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
    for folder in ["Desktop", ""] {
        let names = names(folder);
        assert!(names.contains(&"System".to_string()) && names.iter().all(|n| n.is_ascii()), "C:\\{folder}: {names:?}");
    }
}

/// The user ends the Workplace Shell in the process manager (ADR-0231):
/// only after a question of its own, for Close too; then it ends in order.
#[test]
fn gui_the_user_ends_the_shell_in_the_process_manager() {
    if !can_run("samples/pm_font_test/pm_font_test.exe") || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell(dir.path());
    let file = |name: &str| dir.path().join(name);
    // The key works over the Shell's desktop as over any program's, and the
    // Shell is the first of the list. Enter is Cancel's.
    let script = file("script");
    std::fs::write(&script, format!("7000 key ctrl+shift+esc\n 9000 key alt+c\n 9500 dump {}\n 9600 key enter\n 12000 dump {}\n 12200 key alt+c\n 12500 key c\n 18000 key esc\n 18200 quit",
                                    file("asked.ppm").display(), file("kept.ppm").display())).unwrap();
    let mut shell = on_the_shells_drive(&home, &shell_dir.join("WPSHELL.EXE"), &["/DESKTOP"], Some(&script)).stdout(Stdio::null()).spawn().expect("start the shell");
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !file("kept.ppm").exists() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(50)); }
    let kept = shell.try_wait().unwrap().is_none();
    // Before the script ends the desktop, which would end it as well.
    let limit = std::time::Instant::now() + Duration::from_millis(5500);
    let mut end = None;
    while end.is_none() && std::time::Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(50));
        end = shell.try_wait().unwrap();
    }
    end_session(&home);
    let _ = shell.wait();
    let title = |name: &str| gui_pixel(&parse_ppm(&std::fs::read(file(name)).expect("a picture")), 600, 219);
    // The question lies over the window, whose title bar is inactive then.
    assert_ne!(title("asked.ppm"), title("kept.ppm"), "Close asks about the Shell");
    assert!(kept, "it ended though the user cancelled");
    assert!(end.is_some(), "it did not end");
}

/// A window minimized shrinks towards its own button on the Shell's Task
/// Bar (`WrpSetTaskbarButtonRect`, ADR-0216), not the middle of the bar.
#[test]
fn gui_a_minimized_window_goes_to_its_task_bar_button() {
    const PM: &str = "samples/pm_font_test/pm_font_test.exe";
    if !can_run(PM) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell_at(dir.path(), false);
    // The script's times are fixed, and a busy machine may not show the
    // program's window by then: a second try gives it far longer.
    let seen = minimized_window_columns(&home, &shell_dir, PM, 5000)
        .or_else(|| { end_session(&home); minimized_window_columns(&home, &shell_dir, PM, 25000) });
    end_session(&home);
    let (left, right) = seen.expect("a picture on its way");
    // The program's frame, 640 pels wide at 32, and the Task Bar's first
    // button (BUTTONS_X and BUTTON_MAX_CX of taskbar.c), 66 % along.
    let along = |from: f64, to: f64| from + (to - from) * (1.0 - 0.7f64.powi(3));
    let (l, r) = (along(32.0, 212.0), along(672.0, 212.0 + 178.0));
    // A shadow reaches out to the right, less than 18 pels.
    assert!((left - l).abs() <= 18.0 && (right - r).abs() <= 18.0, "columns {left}..{right}, not about {l}..{r}");
}

/// The first and last column of the picture of `program`'s window, on its
/// way to the Shell's Task Bar, minimized `at` ms after the Shell's start;
/// none when no window was there to minimize.
fn minimized_window_columns(home: &Path, shell_dir: &Path, program: &str, at: u64) -> Option<(f64, f64)> {
    let (away, after) = (home.join("away.ppm"), home.join("after.ppm"));
    let script = home.join("session.script");
    // The click into it: a Shell slow to start may be active instead.
    // 60 ms into the 200: 66 % of the way (ease-out cubic), a third opaque.
    std::fs::write(&script, format!("{at} effects 1000\n{} click 500 400\n{} key alt+f9\n{} effects 60\n{} dump {}\n{} effects 1000\n{} dump {}\n{} quit\n",
                                    at + 200, at + 500, at + 1500, at + 1700, away.display(), at + 2000, at + 2500, after.display(), at + 3000)).unwrap();
    let start = |program: &Path, args: &[&str], script: Option<&Path>| {
        let mut c = on_the_shells_drive(home, program, args, script);
        c.env("WARPINE_ANIMATIONS", "on").stdout(Stdio::null()).spawn().expect("start a program")
    };
    let mut shell = start(&shell_dir.join("WPSHELL.EXE"), &["/DESKTOP"], Some(&script));
    std::thread::sleep(Duration::from_millis(1500));
    let mut program = start(Path::new(&sample_path(program)), &[], None);
    let deadline = std::time::Instant::now() + Duration::from_millis(at + 25000);
    while std::time::Instant::now() < deadline && shell.try_wait().unwrap().is_none() { std::thread::sleep(Duration::from_millis(100)); }
    for p in [&shell, &program] {
        // SAFETY: killpg(2) on a process group this test made.
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    }
    let _ = (shell.wait(), program.wait());
    if let Some(keep) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") {
        let _ = std::fs::copy(&away, Path::new(&keep).join("wps_minimize.ppm"));
    }
    let (w, h, away) = parse_ppm(&std::fs::read(&away).expect("the dump in the effect"));
    let (_, _, after) = parse_ppm(&std::fs::read(&after).expect("the dump after it"));
    // The picture on its way: the columns that differ, below the bar.
    const BAR_CY: usize = 28;
    let differs = |x: usize| (BAR_CY..h).filter(|y| { let i = (y * w + x) * 3; away[i..i + 3] != after[i..i + 3] }).count() > 40;
    let columns: Vec<usize> = (0..w).filter(|&x| differs(x)).collect();
    Some((*columns.first()? as f64, *columns.last()? as f64))
}

/// A package started without a terminal, signed by a key not trusted yet,
/// is asked about in the Shell's box (ADR-0226, stage 3), over a desktop
/// darkened with the Task Bar, which no window of a package can do. *Do
/// not run*, the default, starts nothing and records nothing; *Trust* is
/// kept, and the next start asks nothing but tells that the key expired.
#[test]
fn gui_a_packages_signer_is_asked_about_on_the_desktop() {
    const SAMPLE: &str = "samples/proc_test/proc_test.exe";
    const ID: &str = "org.warpine.tests.signed";
    if !can_run(SAMPLE) || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let Some(publisher) = GpgHome::new() else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell_at(dir.path(), false);
    let (pkg, signed) = (dir.path().join("pkg"), dir.path().join("signed.wap"));
    std::fs::create_dir(&pkg).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("PROC.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), format!("[package]\nid = \"{ID}\"\nname = \"Signed Test\"\nversion = \"1\"\nprogram = \"PROC.EXE\"\n")).unwrap();
    // Expired when the package starts the last time.
    publisher.gpg(&["--batch", "--quick-gen-key", "A Publisher <publisher@example.org>", "ed25519", "cert,sign", "seconds=12"], "");
    let made = std::time::Instant::now();
    for args in [vec!["build".as_ref(), pkg.as_os_str(), "-o".as_ref(), signed.as_os_str()], vec!["sign".as_ref(), signed.as_os_str()]] {
        let out = Command::new(env!("CARGO_BIN_EXE_wap")).args(&args).env("GNUPGHOME", publisher.path()).output().expect("wap");
        assert!(out.status.success(), "wap {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    let record = home.join("warpine-package-keys").join(ID);
    // The Shell's session, whose script presses `key` every second once
    // the box was there to be seen; the package's exit code, what the
    // Shell said, and the desktop before the first press.
    let session = |key: &str| {
        let seen = home.join("seen.ppm");
        let script = home.join("session.script");
        // The letters first: no answer, as they may have been meant for
        // another window.
        let mut presses = String::from("9200 text t\n9300 text r\n");
        for i in 0..20 { for (n, k) in key.split(' ').enumerate() { presses += &format!("{} key {k}\n", 9500 + i * 1000 + n * 200); } }
        std::fs::write(&script, format!("9000 dump {}\n{presses}", seen.display())).unwrap();
        let mut shell = on_the_shells_drive(&home, &shell_dir.join("WPSHELL.EXE"), &["/DESKTOP"], Some(&script)).spawn().expect("the Shell");
        let mut log = std::io::BufReader::new(shell.stdout.take().unwrap());
        let mut first = String::new();
        std::io::BufRead::read_line(&mut log, &mut first).expect("the Shell's first line");
        let out = on_the_shells_drive(&home, &signed, &["child", "exit", "7"], None).stderr(Stdio::piped()).output().expect("the package");
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !seen.exists() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(100)); }
        // The dump is written whole within a moment.
        std::thread::sleep(Duration::from_millis(500));
        // SAFETY: killpg(2) on a process group this test made.
        unsafe { libc::killpg(shell.id() as i32, libc::SIGKILL); }
        let _ = shell.wait();
        let mut said = String::new();
        let _ = std::io::Read::read_to_string(&mut log, &mut said);
        end_session(&home);
        if let Some(keep) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") {
            let _ = std::fs::copy(&seen, Path::new(&keep).join(format!("signer_{}.ppm", key.replace(' ', "_"))));
        }
        let picture = parse_ppm(&std::fs::read(&seen).expect("the desktop's dump"));
        std::fs::remove_file(&seen).unwrap();
        (out.status.code(), first + &said, String::from_utf8_lossy(&out.stderr).into_owned(), picture)
    };
    let (code, said, errors, (w, _, asked)) = session("enter");
    assert!(code == Some(1) && said.contains(&format!("bus confirm signer of {ID} -> no")) && errors.contains("not started, as you answered")
            && !record.exists(), "{code:?}\n{said}\n{errors}");
    let (code, said, errors, _) = session("tab enter");
    assert!(code == Some(7) && said.contains(&format!("bus confirm signer of {ID} -> trust")), "{code:?}\n{said}\n{errors}");
    assert!(std::fs::read_to_string(&record).unwrap().ends_with("\ntrusted\n"));
    std::thread::sleep(Duration::from_secs(13).saturating_sub(made.elapsed()));
    let (code, said, errors, (_, _, plain)) = session("f12");
    assert!(code == Some(7) && !said.contains("confirm signer") && said.contains("bus notify 'Package Signed Test': Its signature is"),
            "{code:?}\n{said}\n{errors}");
    // The Task Bar's empty part, which a package's window never covers.
    let at = |p: &[u8]| { let i = (10 * w + 700) * 3; [p[i], p[i + 1], p[i + 2]] };
    let (dark, light) = (at(&asked), at(&plain));
    assert!(dark.iter().zip(light).all(|(d, l)| u32::from(*d) < u32::from(l) * 2 / 3), "{dark:?} beside {light:?}");
    // The key trusted: no Shell runs to show the notification, and none is
    // started for it.
    let alone = || {
        let out = on_the_shells_drive(&home, &signed, &["child", "exit", "7"], None).stderr(Stdio::piped()).output().expect("the package");
        end_session(&home);
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let shell = shell_dir.join("WPSHELL.EXE");
    std::fs::write(&shell, "not a program").unwrap();
    let (code, errors) = alone();
    assert_eq!(code, Some(7), "{errors}");
    // Not trusted, and the Shell there is does not start: nobody answered,
    // which is not the same as nobody to ask (review before 0.4.1).
    std::fs::remove_file(&record).unwrap();
    let (code, errors) = alone();
    assert!(code == Some(1) && errors.contains("the question about its signer was not answered"), "{code:?}\n{errors}");
    // Without a Shell nobody can be asked, and it runs.
    std::fs::remove_file(&shell).unwrap();
    let (code, errors) = alone();
    assert_eq!(code, Some(7), "{errors}");
}

/// A newer version of a signed package that never ran (ADR-0232): nothing
/// of another key, or of none, takes its place, not even by the command;
/// the user is asked on a terminal, after the question about its signer.
#[test]
fn a_package_is_updated_by_its_own_key_alone() {
    const ID: &str = "org.warpine.tests.updated";
    if !can_run("samples/proc_test/proc_test.exe") { return; }
    if !Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success()) { return; }
    let (Some(mine), Some(other)) = (GpgHome::new(), GpgHome::new()) else { return };
    let dir = tempfile::tempdir().expect("tempdir");
    let apps = dir.path().join("warpine/drive_c/WARPINE/APPS");
    std::fs::create_dir_all(&apps).unwrap();
    let make = |home: Option<&GpgHome>, version: &str, to: &Path| {
        proc_package(dir.path(), ID, version, "", to);
        let Some(home) = home else { return };
        let out = Command::new(env!("CARGO_BIN_EXE_wap")).arg("sign").arg(to).env("GNUPGHOME", home.path()).output().expect("wap sign");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    for home in [&mine, &other] { home.gpg(&["--batch", "--quick-gen-key", "A Publisher <publisher@example.org>", "ed25519", "cert,sign", "1y"], ""); }
    let (installed, new, unsigned, foreign) = (apps.join("MINE.WAP"), dir.path().join("new.wap"), dir.path().join("unsigned.wap"), dir.path().join("foreign.wap"));
    make(Some(&mine), "1", &installed);
    make(Some(&mine), "2", &new);
    make(None, "3", &unsigned);
    make(Some(&other), "3", &foreign);
    // Nor does one of the same version run over its data.
    let again = dir.path().join("again.wap");
    make(Some(&other), "1", &again);
    let first = std::fs::read(&installed).unwrap();
    let env = |c: &mut Command| {
        c.env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path().join("state")).env("XDG_RUNTIME_DIR", dir.path())
            .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy");
    };
    for (file, why) in [(&unsigned, "unsigned"), (&foreign, "was signed by"), (&again, "was signed by")] {
        for args in [vec!["--update-package".as_ref(), file.as_os_str()], vec![file.as_os_str()]] {
            let mut c = Command::new(warpine());
            c.args(&args).env("WARPINE_HEADLESS", "1").stdin(Stdio::null());
            env(&mut c);
            let out = c.output().expect("run warpine");
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success() && said.contains(why), "{args:?}: {said}");
        }
    }
    let session = dir.path().join("session.script");
    std::fs::write(&session, "15000 quit\n").unwrap();
    // The answers, each typed once its question is there.
    let open = |answers: &[&str]| {
        let mut c = Command::new("script");
        c.args(["-qec", &format!("timeout --foreground 30 {} {} child exit 7", warpine(), new.display())]).arg("/dev/null")
            .env_remove("WARPINE_HEADLESS").env_remove("WARPINE_DESKTOP").env_remove("WARPINE_VIO").env("WARPINE_GUI_SCRIPT", &session)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        env(&mut c);
        let mut child = c.spawn().expect("run script");
        let (mut typing, mut screen) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (mut text, mut piece, mut given) = (Vec::new(), [0u8; 4096], 0);
        while let Ok(n @ 1..) = std::io::Read::read(&mut screen, &mut piece) {
            text.extend_from_slice(&piece[..n]);
            if String::from_utf8_lossy(&text).matches("Your answer").count() > given && let Some(answer) = answers.get(given) {
                std::io::Write::write_all(&mut typing, format!("{answer}\n").as_bytes()).unwrap();
                given += 1;
            }
        }
        (child.wait().unwrap().code(), String::from_utf8_lossy(&text).into_owned())
    };
    let (code, said) = open(&["r", "n"]);
    assert!(code == Some(1) && said.contains(&format!("Package {ID} is installed, version 1. This is version 2 (signed by the installed one's key)"))
            && said.contains("not started: as you answered"), "{code:?} {said}");
    let record = dir.path().join("state/warpine-package-keys").join(ID);
    assert!(std::fs::read(&installed).unwrap() == first && !record.exists(), "nothing changed, no key recorded");
    let (code, said) = open(&["r", "u"]);
    assert!(code == Some(7) && said.contains("version 2 replaces 1"), "{code:?} {said}");
    assert!(std::fs::read(&installed).unwrap() == std::fs::read(&new).unwrap() && record.exists());
    let (code, said) = open(&["r"]);
    assert!(code == Some(7) && !said.contains("is installed, version"), "no more to replace: {code:?} {said}");
}

/// A newer version of an installed package opened without a terminal is
/// asked about in the Shell's box (ADR-0232): *Do not run*, the default,
/// changes nothing, *Replace* puts it in the old one's place and runs it.
#[test]
fn gui_a_packages_update_is_asked_about_on_the_desktop() {
    const ID: &str = "org.warpine.tests.updated";
    if !can_run("samples/proc_test/proc_test.exe") || Command::new("make").arg("--version").output().is_err() || !compiler_available("gcc") { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let (home, shell_dir) = install_the_shell_at(dir.path(), false);
    let apps = home.join("warpine/drive_c/WARPINE/APPS");
    std::fs::create_dir_all(&apps).unwrap();
    let (installed, new) = (apps.join("MINE.WAP"), dir.path().join("new.wap"));
    proc_package(dir.path(), ID, "1.9", "", &installed);
    proc_package(dir.path(), ID, "1.10", "", &new);
    let first = std::fs::read(&installed).unwrap();
    let session = |key: &str| {
        let script = home.join("session.script");
        let seen = home.join("seen.ppm");
        // A letter answers nothing: it may have been meant for another window.
        let mut presses = format!("9000 dump {}\n9200 text r\n", seen.display());
        for i in 0..20 { for (n, k) in key.split(' ').enumerate() { presses += &format!("{} key {k}\n", 9500 + i * 1000 + n * 200); } }
        std::fs::write(&script, presses).unwrap();
        let mut shell = on_the_shells_drive(&home, &shell_dir.join("WPSHELL.EXE"), &["/DESKTOP"], Some(&script)).spawn().expect("the Shell");
        let mut log = std::io::BufReader::new(shell.stdout.take().unwrap());
        let mut said = String::new();
        std::io::BufRead::read_line(&mut log, &mut said).expect("the Shell's first line");
        let out = on_the_shells_drive(&home, &new, &["child", "exit", "7"], None).stderr(Stdio::piped()).output().expect("the package");
        // SAFETY: killpg(2) on a process group this test made.
        unsafe { libc::killpg(shell.id() as i32, libc::SIGKILL); }
        let _ = shell.wait();
        let _ = std::io::Read::read_to_string(&mut log, &mut said);
        end_session(&home);
        if let Some(keep) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") {
            let _ = std::fs::copy(&seen, Path::new(&keep).join(format!("update_{}.ppm", key.replace(' ', "_"))));
        }
        (out.status.code(), said, String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (code, said, errors) = session("enter");
    assert!(code == Some(1) && said.contains(&format!("bus confirm update of {ID} -> no")) && errors.contains("as you answered"), "{code:?}\n{said}\n{errors}");
    assert_eq!(std::fs::read(&installed).unwrap(), first);
    let (code, said, errors) = session("tab enter");
    assert!(code == Some(7) && said.contains(&format!("bus confirm update of {ID} -> replace")), "{code:?}\n{said}\n{errors}");
    assert_eq!(std::fs::read(&installed).unwrap(), std::fs::read(&new).unwrap());
    // The Shell is not there: no box, no update, no start.
    proc_package(dir.path(), ID, "2", "", &dir.path().join("two.wap"));
    std::fs::remove_file(shell_dir.join("WPSHELL.EXE")).unwrap();
    let out = on_the_shells_drive(&home, &dir.path().join("two.wap"), &["child", "exit", "7"], None).stderr(Stdio::piped()).output().expect("the package");
    end_session(&home);
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.code() == Some(1) && errors.contains("nobody could be asked"), "{errors}");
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
    let start = |program: &Path, args: &[&str], scripted: bool| on_the_shells_drive(&home, program, args, scripted.then_some(&*script));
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

/// pm_ime_test's window under `script` with the test engine, in a session
/// of its own in `dir`; `during` runs meanwhile.
fn type_with_the_engine(dir: &Path, engine: &Path, script: &str, during: impl FnOnce()) -> String {
    let text = said_in_session("samples/pm_ime_test/pm_ime_test.exe", dir, script, &[("WARPINE_INPUT_ENGINE", engine.to_str().unwrap()), ("WARPINE_CODEPAGE", "1208")], during);
    assert!(text.contains("pm_ime_test: list ["), "it did not end by itself:\n{text}");
    text
}

/// Pinyin typed into an entry field (ADR-0230), as a user does: a sentence, a
/// word picked twice from the list, which then comes first in the next
/// session, and Chinese signs (golden picture of the list).
#[test]
fn gui_pm_ime_test_types_pinyin() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(package) = pinyin(dir.path()) else { return };
    let typed = |dir: &Path, keys: &str| {
        let out = type_with_the_engine(dir, &package, &format!("1000 click 140 316\n{keys}\n8000 key alt+f4\n30000 quit\n"), || {});
        holds(&out, "entry").to_string()
    };
    let dump = dir.path().join("list.ppm");
    assert_eq!(typed(dir.path(), &format!("3000 text womenxihuanshurufa\n4000 dump {}\n4200 key space\n4500 text ,\n4800 text shijie5\n5400 text shijie2", dump.display())), "我们喜欢输入法，视界视界");
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).unwrap());
    assert_matches_golden("pm_ime_test_pinyin", w, h, &rgb, true);
    let next = tempfile::tempdir().expect("tempdir");
    const LEARNED: &str = "warpine-engine-data";
    std::fs::rename(dir.path().join(LEARNED), next.path().join(LEARNED)).expect("something was learned");
    assert_eq!(typed(next.path(), "3000 text shijie\n3600 key space"), "视界");
}

/// Japanese typed into an entry field (ADR-0241), as a user does: a sentence
/// in two phrases, another choice for the first from the list (golden
/// picture), and Katakana.
#[test]
fn gui_pm_ime_test_types_japanese() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(package) = japanese(dir.path()) else { return };
    let dump = dir.path().join("list.ppm");
    let out = type_with_the_engine(dir.path(), &package, &format!("1000 click 140 316\n3000 text kisyagakisyasita\n3700 key space\n4000 key space\n5000 dump {}\n\
        5200 key enter\n5500 text wa-pu\n5800 key f7\n6000 key enter\n8000 key alt+f4\n30000 quit\n", dump.display()), || {});
    let (w, h, rgb) = parse_ppm(&std::fs::read(&dump).unwrap());
    assert_matches_golden("pm_ime_test_japanese", w, h, &rgb, true);
    assert_eq!(holds(&out, "entry"), "貴社が帰社したワープ");
}

/// Bopomofo typed into an entry field (ADR-0229), as a user does: a word, one
/// picked from the list, and it again in the next session.
#[test]
fn gui_pm_ime_test_types_bopomofo() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(package) = bopomofo(dir.path()) else { return };
    let typed = |dir: &Path, keys: &str| {
        let out = type_with_the_engine(dir, &package, &format!("1000 click 140 316\n{keys}\n7000 key alt+f4\n30000 quit\n"), || {});
        holds(&out, "entry").to_string()
    };
    assert_eq!(typed(dir.path(), "3000 text su3cl3\n3600 key enter\n4000 text hk4g4\n4600 key down\n5000 text 1\n5400 key enter"), "你好側室");
    // Another session at once, with what this one learned.
    let next = tempfile::tempdir().expect("tempdir");
    const LEARNED: &str = "warpine-engine-data";
    std::fs::rename(dir.path().join(LEARNED), next.path().join(LEARNED)).expect("something was learned");
    assert_eq!(typed(next.path(), "3000 text hk4g4\n3600 key enter"), "側室");
}

/// An input method typed with on the on-screen keyboard (ADR-0215 stage 7),
/// whose keys have the engine's labels, but not for a password.
#[test]
fn gui_the_on_screen_keyboard_types_through_the_engine() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(engine) = test_engine(dir.path()) else { return };
    let dump = |n: &str| dir.path().join(format!("{n}.ppm"));
    // k, a, space bar.
    let script = format!("1000 tap 140 316\n1900 tap 630 644\n2100 tap 155 644\n2400 dump {}\n2600 tap 545 740\n3000 tap 943 644\n3500 tap 140 356\n4200 tap 155 644\n4600 dump {}\n\
        5000 key alt+f4\n30000 quit\n", dump("labels").display(), dump("password").display());
    let out = type_with_the_engine(dir.path(), &engine, &script, || {});
    assert_eq!(["entry", "password"].map(|f| holds(&out, f)), ["か", "a"], "{out}");
    for n in ["labels", "password"] {
        let (w, h, rgb) = parse_ppm(&std::fs::read(dump(n)).unwrap());
        assert_matches_golden(&format!("screen_keyboard_{n}"), w, h, &rgb, true);
    }
}

/// What pm_ime_test's `field` holds, by its report.
fn holds<'a>(out: &'a str, field: &str) -> &'a str {
    out.lines().find_map(|l| l.strip_prefix(&format!("pm_ime_test: {field} ["))?.strip_suffix(']')).unwrap_or_else(|| panic!("no {field}:\n{out}"))
}

/// Keys typed into a PM window go through the input service and the test
/// engine (ADR-0215 stage 1): converted in an entry field, an MLE and a
/// window that shows a text cursor, the composition shown at the caret
/// (golden pictures); a password's, a read-only field's and a list box's
/// keys never reach the engine, which counts what it was asked; a
/// composition is given up when the focus leaves it. Half of the keys take
/// the way through program, service and engine within the budget.
#[test]
fn gui_pm_ime_test_types_through_the_input_service() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(engine) = test_engine(dir.path()) else { return };
    let dump = |n: &str| dir.path().join(format!("{n}.ppm"));
    // Asked: 9 + 2 + 1, x and Left (14); ka, given up by the click on the
    // password (16); nothing then until the own window's ka, Space, Enter
    // (20); the MLE's kyou, Space, Enter, ni, Esc (29); End and F1 (31).
    let script = format!("1000 click 140 316\n1300 text nihonkyou\n1900 key space\n2000 key space\n2400 dump {}\n2500 key enter\n2600 text x\n2700 key left\n\
        2900 text ka\n3100 click 140 356\n3200 text pw\n3500 dump {}\n3600 click 140 396\n3700 text ab\n4000 click 140 597\n4100 key down\n4200 key down\n\
        4500 click 140 548\n4600 text ka\n4900 key space\n5200 dump {}\n5300 key enter\n5500 click 140 463\n5600 text kyou\n6000 key space\n6100 key enter\n\
        6200 text ni\n6600 dump {}\n6700 key esc\n6900 click 140 316\n7000 key end\n7100 key f1\n7600 dump {}\n7700 key alt+f4\n30000 quit\n",
        dump("entry").display(), dump("password").display(), dump("own").display(), dump("mle").display(), dump("end").display());
    let out = type_with_the_engine(dir.path(), &engine, &script, || {});
    assert_eq!(["entry", "password", "read-only", "mle", "own", "list"].map(|f| holds(&out, f)),
               ["日本京x31", "pw", "fixed", "今日", "か", "2"], "{out}");
    for n in ["entry", "password", "own", "mle"] {
        let (w, h, rgb) = parse_ppm(&std::fs::read(dump(n)).unwrap());
        assert_matches_golden(&format!("pm_ime_test_{n}"), w, h, &rgb, true);
    }
    let record = std::fs::read_to_string(dir.path().join("end.ppm.input")).unwrap();
    let mut words = record.lines().nth(1).unwrap_or_else(|| panic!("no times: {record}")).split(' ').filter_map(|w| w.parse::<u64>().ok());
    let (keys, middle) = (words.next().unwrap(), words.next().unwrap());
    eprintln!("{record}");
    assert_eq!(keys, 31);
    assert!(middle <= KEY_BUDGET_US, "half of the keys take longer than {KEY_BUDGET_US} µs: {record}");
    assert!(record.starts_with("password\n"), "the host's input method keeps out of the way: {record}");
}

/// The candidates of the test engine (ADR-0215 stage 2): listed at the caret
/// in pages of nine (golden pictures), taken by a digit and by a click, which
/// the field under the list does not get; gone with the composition when a
/// click elsewhere gives it up.
#[test]
fn gui_pm_ime_test_lists_the_candidates() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(engine) = test_engine(dir.path()) else { return };
    let dump = |n: &str| dir.path().join(format!("{n}.ppm"));
    let spaces: String = (0..10).map(|i| format!("{} key space\n", 1600 + 50 * i)).collect();
    // The third row, 木, over the password field; then 器 is the third of
    // the second page.
    let script = format!("1000 click 140 316\n1300 text ki\n{spaces}2500 dump {}\n2600 text 3\n2900 text ki\n3200 key space\n3600 dump {}\n3700 click 90 365\n\
        4300 text ki\n4600 key space\n5000 click 140 463\n5400 dump {}\n5500 key alt+f4\n30000 quit\n",
        dump("page2").display(), dump("page1").display(), dump("gone").display());
    let out = type_with_the_engine(dir.path(), &engine, &script, || {});
    assert_eq!(["entry", "password", "mle"].map(|f| holds(&out, f)), ["器木", "", ""], "{out}");
    for n in ["page1", "page2", "gone"] {
        let (w, h, rgb) = parse_ppm(&std::fs::read(dump(n)).unwrap());
        assert_matches_golden(&format!("pm_ime_test_{n}"), w, h, &rgb, true);
    }
}

/// The mode indicator (ADR-0215 stage 2) is in the place the Workplace
/// Shell's Task Bar keeps for it beside the clock: it shows the engine's
/// mode, and a click on it switches the engine off and on, the program typed
/// into staying active. The engine is an installed package, named by its ID
/// as the setting `input.engine` does (stage 3).
#[test]
fn gui_the_task_bar_shows_the_input_methods_mode() {
    const PM: &str = "samples/pm_ime_test/pm_ime_test.exe";
    if !sample_exists(PM) { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(engine) = test_engine(dir.path()) else { return };
    let (home, shell_dir) = install_the_shell(dir.path());
    let apps = shell_dir.with_file_name("APPS");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::copy(engine_package(dir.path(), &engine), apps.join("ENGINE.WAP")).unwrap();
    let drive = home.join("warpine/drive_c");
    std::fs::write(drive.join("ENGINE.TXT"), "private").unwrap();
    std::fs::create_dir_all(drive.join("OS2")).unwrap();
    std::fs::write(drive.join("OS2/OS2.INI"), "; warpine-profile 1\n[\"Warpine_Input\"]\n\"Bar\" = \"DOCKED\\0\"\n").unwrap();
    let script = dir.path().join("session.script");
    let dump = |i: usize| home.join(format!("mode{i}.ppm"));
    // Composing (あ); the click types the letters and switches it off; the
    // next passes them on; the second click switches it on again.
    std::fs::write(&script, format!("4600 click 140 316\n5000 text ka\n5400 dump {}\n5500 click 926 14\n5900 dump {}\n6000 text ka\n6400 click 926 14\n6700 text ka\n\
        7000 key space\n7200 key enter\n7600 dump {}\n7700 click 140 450\n8000 key f7\n8700 key alt+f4\n9500 quit\n", dump(0).display(), dump(1).display(), dump(2).display())).unwrap();
    let start = |program: &Path, args: &[&str], script: Option<&Path>| {
        let mut c = on_the_shells_drive(&home, program, args, script);
        c.env("WARPINE_INPUT_ENGINE", "org.example.engine").env("WARPINE_CODEPAGE", "1208");
        c
    };
    let mut shell = start(&shell_dir.join("WPSHELL.EXE"), &["/DESKTOP"], Some(&script)).stdout(Stdio::null()).spawn().expect("start the shell");
    std::thread::sleep(Duration::from_millis(1500));
    let mut program = start(Path::new(&sample_path(PM)), &[], None).spawn().expect("start the program");
    let out = read_while_it_runs(program.stdout.take());
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while program.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(50)); }
    for p in [&shell, &program] {
        // SAFETY: killpg(2) on a process group this test made.
        unsafe { libc::killpg(p.id() as i32, libc::SIGKILL); }
    }
    let _ = (shell.wait(), program.wait());
    let out = out.join().unwrap();
    let shots: Vec<_> = (0..3).map(|i| parse_ppm(&std::fs::read(dump(i)).unwrap_or_else(|e| panic!("no dump {i}: {e}\n{out}")))).collect();
    if let Some(keep) = std::env::var_os("WARPINE_GOLDEN_DUMP_DIR") {
        for i in 0..3 { let _ = std::fs::copy(dump(i), Path::new(&keep).join(format!("task_bar_mode{i}.ppm"))); }
    }
    end_session(&home);
    assert_eq!(holds(&out, "entry"), "kakaか", "{out}");
    // Started through the package starter, as the desktop is confined, it
    // is kept in as well.
    assert_kept_in(holds(&out, "mle"), &drive);
    // Its place on the bar (GAP, CLOCK_CX and MODE_CX of taskbar.c).
    let ink = |i: usize| {
        let (w, _, rgb) = &shots[i];
        (914..938).flat_map(|x| (4..24).map(move |y| (x, y))).filter(|(x, y)| rgb[(y * w + x) * 3] < 0x60).collect::<Vec<_>>()
    };
    let (composing, off, on) = (ink(0), ink(1), ink(2));
    let rows = |ink: &[(usize, usize)]| ink.iter().map(|p| p.1).collect::<std::collections::BTreeSet<_>>().len();
    assert!(rows(&composing) >= 8, "あ: {composing:?}");
    assert!((1..=3).contains(&rows(&off)), "a dash: {off:?}");
    assert!(rows(&on) >= 8 && on != composing, "A: {on:?}");
}

/// Ctrl+Space switches the engine off and on (ADR-0215 stage 2): what was
/// being composed is typed, and the key itself reaches no text field.
#[test]
fn gui_pm_ime_test_ctrl_space_switches_the_engine() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(engine) = test_engine(dir.path()) else { return };
    let out = type_with_the_engine(dir.path(), &engine, "1000 click 140 316\n1300 text ni\n1600 key ctrl+space\n1800 text ka\n2100 key ctrl+space\n\
        2300 text ka\n2600 key space\n2800 key enter\n3100 key alt+f4\n30000 quit\n", || {});
    assert_eq!(holds(&out, "entry"), "nikaか", "{out}");
}

/// System Setup built at one width, and the Cangjie engine installed on a
/// drive C of its own, in `dir`.
fn setup_with_cangjie(dir: &Path, we: bool) -> Option<PathBuf> {
    if !kvm_available() || Command::new("make").arg("--version").output().is_err() || !guest_rust_toolchain("the table engine") { return None; }
    let (target, program) = if we { ("we", "config_we.exe") } else { ("all", "config.exe") };
    let vars = [shared_sdk::build("gcc"), shared_sdk::READY.to_string(), format!("BUILD={}", dir.display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link")), format!("OS2_RC={}", env!("CARGO_BIN_EXE_os2rc"))];
    let out = Command::new("make").args(["-s", "-C", "apps/config", "CC=gcc", target]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    install_rust_tool("tableinput", "package", dir, dir);
    let apps = dir.join("warpine/drive_c/WARPINE/APPS");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::copy(dir.join("cangjie3.wap"), apps.join("CANGJIE3.WAP")).unwrap();
    Some(dir.join(program))
}

/// System Setup's Input page (ADR-0215 stage 5): an engine taken into use
/// before the host's input method is there at once in a program that runs;
/// Ctrl+Shift goes to the next, what was composed typed first, and the one in
/// use is so after the desktop server died (ADR-0224).
#[test]
fn gui_system_setup_chooses_the_input_methods() {
    const PM: &str = "samples/pm_ime_test/pm_ime_test.exe";
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists(PM) { return; }
    let Some(setup) = setup_with_cangjie(dir.path(), false) else { return };
    let (up, host, file) = (dir.path().join("up.ppm"), dir.path().join("host.ppm"), dir.path().join("session.script"));
    std::fs::write(&file, format!("1300 click 690 316\n1500 text a\n1700 dump {}\n\
        5000 click 400 430\n5200 key alt+a\n5500 key alt+u\n5800 key alt+s\n\
        8000 click 690 316\n8200 text a\n8400 key space\n8800 key ctrl+shift\n9000 text a\n9300 dump {}\n\
        15000 text a\n15300 key ctrl+shift\n17500 text a\n17700 key space\n18000 key enter\n18500 key alt+f4\n19500 key alt+f4\n40000 quit\n",
        up.display(), host.display())).unwrap();
    let env = [("WARPINE_GUI_SCRIPT", file.to_str().unwrap()), ("WARPINE_CODEPAGE", "1208")];
    let mut types = spawn_in_session(PM, &["x"], dir.path(), &env);
    let typed = read_while_it_runs(types.stdout.take());
    assert!(!picture_at(&up).is_empty());
    let mut sets = spawn_in_session(setup.to_str().unwrap(), &["/PAGE", "INPUT"], dir.path(), &env);
    let said = read_while_it_runs(sets.stdout.take());
    assert!(!picture_at(&host).is_empty());
    kill_server(session_server_pid(dir.path()));
    let until = std::time::Instant::now() + Duration::from_secs(60);
    for child in [&mut types, &mut sets] {
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < until { std::thread::sleep(Duration::from_millis(50)); }
        let _ = child.kill();
        let _ = child.wait();
    }
    let (typed, said) = (typed.join().unwrap(), said.join().unwrap());
    assert!(said.contains("config: saved input methods org.warpine.cangjie3;host next CTRL+SHIFT bar FLOATING") && said.contains("config: input methods applied 0"), "{said}");
    assert_eq!(holds(&typed, "entry"), "a日aa日", "{typed}");
    // Started first by a program whose permissions file lets it see neither
    // the profile nor the packages, a session has them too.
    end_session(dir.path());
    let (plain, session) = (dir.path().join("plain"), dir.path().join("second"));
    for d in [&plain, &session] { std::fs::create_dir_all(d).unwrap(); }
    std::fs::set_permissions(&session, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let program = plain.join("TYPES.EXE");
    std::fs::copy(sample_path(PM), &program).unwrap();
    std::fs::write(plain.join("TYPES.PERMISSIONS"), "[permissions]\nnetwork = \"none\"\n").unwrap();
    std::fs::write(&file, "3700 click 690 316\n4000 text a\n4200 key space\n4500 key enter\n5000 key alt+f4\n30000 quit\n").unwrap();
    let child = spawn_in_session(program.to_str().unwrap(), &["x"], dir.path(), &[env[0], env[1], ("XDG_RUNTIME_DIR", session.to_str().unwrap())]);
    let out = child.wait_with_output().unwrap();
    end_session(&session);
    let typed = String::from_utf8_lossy(&out.stdout);
    assert_eq!(holds(&typed, "entry"), "日", "{typed}{}", String::from_utf8_lossy(&out.stderr));
}

/// The input bar (ADR-0215 addendum) floats beside what is typed into, over
/// no text; dragged by its grip it stays there; its last part puts it into
/// the desktop's corner, as there is no Task Bar, and out again beside the
/// text (golden pictures). The composition goes on, and the profile keeps
/// where the bar is.
#[test]
fn gui_the_input_bar_floats_is_dragged_and_docked() {
    const PM: &str = "samples/pm_ime_test/pm_ime_test.exe";
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists(PM) || setup_with_cangjie(dir.path(), false).is_none() { return; }
    let profile = dir.path().join("warpine/drive_c/OS2/OS2.INI");
    std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
    std::fs::write(&profile, "; warpine-profile 1\n[\"Warpine_Input\"]\n\"Engines\" = \"org.warpine.cangjie3\\0\"\n").unwrap();
    let (file, dump) = (dir.path().join("session.script"), |n: &str| dir.path().join(format!("{n}.ppm")));
    std::fs::write(&file, format!("1000 click 140 316\n1500 text a\n2100 dump {}\n2300 drag 65 252 565 652 300\n3000 dump {}\n3200 text a\n\
        3500 click 670 652\n4300 dump {}\n4500 click 1014 754\n5300 dump {}\n5500 key space\n5800 key enter\n6200 key alt+f4\n30000 quit\n",
        dump("floats").display(), dump("dragged").display(), dump("docked").display(), dump("again").display())).unwrap();
    let child = spawn_in_session(PM, &[], dir.path(), &[("WARPINE_GUI_SCRIPT", file.to_str().unwrap()), ("WARPINE_CODEPAGE", "1208")]);
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    end_session(dir.path());
    assert_eq!(holds(&out, "entry"), "昌", "{out}");
    for n in ["floats", "dragged", "docked", "again"] {
        let (w, h, rgb) = parse_ppm(&std::fs::read(dump(n)).unwrap_or_else(|e| panic!("no {n}: {e}\n{out}")));
        assert_matches_golden(&format!("input_bar_{n}"), w, h, &rgb, true);
    }
    let kept = std::fs::read_to_string(&profile).unwrap();
    assert!(kept.contains("\"Bar\" = \"FLOATING") && kept.contains("org.warpine.cangjie3"), "{kept}");
}

/// The methods not in use are listed by their names, whatever order drive C
/// gives their packages in: the first is taken into use, four times. Each
/// table's package says which Chinese it types.
#[test]
fn gui_system_setup_lists_the_input_methods_by_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(setup) = setup_with_cangjie(dir.path(), false) else { return };
    let apps = dir.path().join("warpine/drive_c/WARPINE/APPS");
    for table in ["cangjie5", "array40", "array30"] {
        std::fs::copy(dir.path().join(format!("{table}.wap")), apps.join(format!("{}.WAP", table.to_uppercase()))).unwrap();
    }
    let file = dir.path().join("session.script");
    let adds: String = (0..4).map(|i| format!("{} click 400 430\n{} key alt+a\n", 1500 + 600 * i, 1800 + 600 * i)).collect();
    std::fs::write(&file, format!("{adds}4200 key alt+s\n6500 key alt+f4\n30000 quit\n")).unwrap();
    let run = |args: &[&str]| {
        let child = spawn_in_session(setup.to_str().unwrap(), args, dir.path(), &[("WARPINE_GUI_SCRIPT", file.to_str().unwrap())]);
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let said = run(&["/PAGE", "INPUT"]);
    assert!(said.contains("config: saved input methods host;org.warpine.array30;org.warpine.array40;org.warpine.cangjie3;org.warpine.cangjie5 next"), "{said}");
    let listed = run(&["/LIST"]);
    end_session(dir.path());
    for (table, languages) in [("array30", "zh-Hant, zh-Hans"), ("array40", "zh-Hant"), ("cangjie3", "zh-Hant"), ("cangjie5", "zh-Hant")] {
        assert!(listed.contains(&format!("config: input engine org.warpine.{table} ({languages}) installed")), "{table}: {listed}");
    }
}

/// "Clear what it learned" deletes that engine's words and no other's, once
/// the user has said yes, with System Setup as a WE program; the engine in
/// use too, which goes on. The words lie where no program's sandbox lets it.
#[test]
fn gui_system_setup_clears_what_an_engine_learned() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(setup) = setup_with_cangjie(dir.path(), true) else { return };
    let (state, session) = (dir.path().join("state"), dir.path().join("run"));
    std::fs::create_dir_all(&session).unwrap();
    std::fs::set_permissions(&session, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let data = state.join("warpine-engine-data");
    let words = ["org.warpine.cangjie3", "org.example.other"].map(|id| data.join(id).join("WORDS.DAT"));
    let learn = || for w in &words {
        std::fs::create_dir_all(w.parent().unwrap()).unwrap();
        std::fs::write(w, "learned").unwrap();
    };
    learn();
    let run = |answer: &str, engine: &str| {
        let file = dir.path().join("session.script");
        std::fs::write(&file, format!("1500 click 400 430\n1800 key alt+c\n2500 key {answer}\n5000 key alt+f4\n30000 quit\n")).unwrap();
        let child = spawn_in_session(setup.to_str().unwrap(), &["/PAGE", "INPUT"], dir.path(), &[("WARPINE_GUI_SCRIPT", file.to_str().unwrap()),
            ("XDG_STATE_HOME", state.to_str().unwrap()), ("XDG_RUNTIME_DIR", session.to_str().unwrap()), ("WARPINE_INPUT_ENGINE", engine)]);
        let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        end_session(&session);
        out
    };
    let out = run("esc", "");
    assert!(!out.contains("cleared") && words.iter().all(|w| w.exists()), "{out}");
    for engine in ["", "org.warpine.cangjie3"] {
        learn();
        let out = run("tab\n2800 key enter", engine);
        assert!(out.contains("config: cleared org.warpine.cangjie3 0"), "{engine:?} in use: {out}");
        assert_eq!([&words[0], &words[1]].map(|w| w.exists()), [false, true], "{engine:?}");
    }
}

/// im_test at both widths, and the test engine, in `dir`.
fn im_test(dir: &Path) -> Option<[PathBuf; 2]> {
    test_engine(dir)?;
    let vars = [shared_sdk::build("gcc"), shared_sdk::READY.to_string(), format!("BUILD={}", dir.display()),
                format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))];
    let out = Command::new("make").args(["-s", "-C", "samples/im_test", "CC=gcc"]).args(&vars).output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Some(["im_test.exe", "im_test_we.exe"].map(|n| dir.join(n)))
}

/// `program`, an im_test, under `script` in a session of its own.
fn run_im_test(program: &Path, script: &str, args: &[&str], env: &[(&str, &str)]) -> (String, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("tempdir");
    let file = home.path().join("session.script");
    std::fs::write(&file, script.replace("DUMPS", home.path().to_str().unwrap())).unwrap();
    let mut vars = vec![("WARPINE_GUI_SCRIPT", file.to_str().unwrap()), ("WARPINE_CODEPAGE", "1208")];
    vars.extend(env);
    let mut child = spawn_in_session(program.to_str().unwrap(), args, home.path(), &vars);
    let out = read_while_it_runs(child.stdout.take());
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(50)); }
    let _ = child.kill();
    let _ = child.wait();
    let text = out.join().unwrap();
    assert!(!text.contains("FAIL") && text.contains("im_test: told ["), "{}:\n{text}", program.display());
    (text, home)
}

fn told<'a>(out: &'a str, what: &str) -> &'a str {
    out.lines().find_map(|l| l.strip_prefix(&format!("im_test: {what} ["))?.strip_suffix(']')).unwrap_or_else(|| panic!("no {what}:\n{out}"))
}

/// The input method calls of programs (ADR-0215 stage 4), at both widths:
/// the calls themselves; a window that says where the text is composed and
/// listed, one that shows both itself, asks for a candidate, the end of a
/// composition or giving it up, and switches the input method off and on;
/// and one without any (golden pictures, alike at both widths).
#[test]
fn gui_im_test_takes_part_in_what_is_typed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(programs) = im_test(dir.path()) else { return };
    let engine = dir.path().join("we_test_engine.dll");
    let script = "1500 click 240 208\n1900 text nihon\n2300 key space\n2900 dump DUMPS/placed.ppm\n3000 key enter\n\
        3400 click 240 328\n3800 text ka\n4100 key space\n4500 key enter\n4800 text ki\n5100 key space\n5600 dump DUMPS/own.ppm\n5700 text 3\n\
        6000 text kyou\n6400 key space\n6900 text x\n7300 text z\n7700 key f2\n7900 text ka\n8200 key f2\n8400 text ka\n\
        8800 click 240 448\n9200 text ka\n9600 click 240 208\n9800 text kyou\n10100 key space\n10500 key enter\n10900 key alt+f4\n30000 quit\n";
    let run = |p: &Path, env: &[(&str, &str)]| {
        let env: Vec<_> = [("WARPINE_INPUT_ENGINE", engine.to_str().unwrap())].into_iter().chain(env.iter().copied()).collect();
        run_im_test(p, script, &[], &env)
    };
    let [narrow, we] = &programs;
    let runs = std::thread::scope(|s| {
        let area: &[_] = &[("WARPINE_HIGH_MEMORY", "area")];
        [(narrow, &[][..]), (we, &[]), (we, area)].map(|(p, env)| s.spawn(|| run(p, env))).map(|t| t.join().unwrap())
    });
    for (out, home) in &runs {
        assert!(out.contains("im_test: done 38/38"), "{out}");
        assert_eq!(["placed", "own", "none"].map(|w| told(out, w)), ["日本今日", "か木京zka", "ka"], "{out}");
        // Each step once and in order; the mode's name comes when the
        // engine says it.
        let steps: Vec<&str> = told(out, "told").split(' ').filter(|w| *w != "mode").collect();
        assert_eq!(steps.join(" "), "active start k/1/1@1 ka/2/1@2 か/3/1@0 2:0 result /0/0@0 hide end \
            start k/1/1@1 ki/2/1@2 き/3/1@0 12:0 result /0/0@0 hide end \
            start k/1/1@1 ky/2/1@2 kyo/3/1@3 kyou/4/1@4 今日/6/1@0 3:0 result /0/0@0 hide end \
            start x/1/1@1 /0/0@0 end start z/1/1@1 result /0/0@0 end start k/1/1@1 ka/2/1@2 /0/0@0 end inactive");
        for n in ["placed", "own"] {
            let (w, h, rgb) = parse_ppm(&std::fs::read(home.path().join(format!("{n}.ppm"))).unwrap());
            assert_matches_golden(&format!("im_test_{n}"), w, h, &rgb, true);
        }
    }
}

/// The same calls where there is no input method: they say so, and what is
/// typed comes as ever.
#[test]
fn gui_im_test_without_an_input_method() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(programs) = im_test(dir.path()) else { return };
    for program in &programs {
        let (out, _home) = run_im_test(program, "1500 click 240 328\n1900 text ka\n2300 key alt+f4\n30000 quit\n", &["/NONE"], &[]);
        assert!(out.contains("im_test: done 35/35"), "{out}");
        assert_eq!((told(&out, "own"), told(&out, "told")), ("ka", "active"), "{out}");
    }
}

/// What a window says it takes (WrpSetWindowInputType) without any input
/// method call: nothing, for one that shows a text cursor; text, for one
/// that shows none; single keys, which the user switches the engine on for.
#[test]
fn gui_im_test_windows_say_what_they_take() {
    let dir = tempfile::tempdir().expect("tempdir");
    let Some(programs) = im_test(dir.path()) else { return };
    let engine = dir.path().join("we_test_engine.dll");
    let script = "1500 click 240 208\n1900 text ka\n2200 click 240 328\n2600 text ka\n2900 key space\n3400 dump DUMPS/type.ppm\n3500 key enter\n\
        3800 click 240 448\n4100 text ka\n4400 key ctrl+space\n4700 text ka\n5000 key space\n5300 key enter\n5700 key alt+f4\n30000 quit\n";
    for program in &programs {
        let (out, home) = run_im_test(program, script, &["/TYPE"], &[("WARPINE_INPUT_ENGINE", engine.to_str().unwrap())]);
        assert!(out.contains("im_test: done 4/4"), "{out}");
        assert_eq!(["placed", "own", "none", "told"].map(|w| told(&out, w)), ["ka", "か", "kaか", ""], "{out}");
        let (w, h, rgb) = parse_ppm(&std::fs::read(home.path().join("type.ppm")).unwrap());
        assert_matches_golden("im_test_type", w, h, &rgb, true);
    }
}

/// Switched off stays off on the desktop server after one that died
/// (ADR-0224; review of round fifty-six: the keys went to the engine again).
#[test]
fn gui_pm_ime_test_the_engine_stays_off_on_a_new_desktop_server() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(engine) = test_engine(dir.path()) else { return };
    let dump = dir.path().join("off.ppm");
    let script = format!("1000 click 140 316\n1300 key ctrl+space\n3000 dump {}\n9000 text ka\n9300 key ctrl+space\n\
        9600 text ka\n9900 key space\n10100 key enter\n10400 key alt+f4\n30000 quit\n", dump.display());
    let out = type_with_the_engine(dir.path(), &engine, &script, || {
        assert!(!picture_at(&dump).is_empty());
        kill_server(session_server_pid(dir.path()));
    });
    assert_eq!(holds(&out, "entry"), "kaか", "{out}");
}

/// The engine in a text window (ADR-0215 stage 2), in the program that opened
/// it and in a child of that one: on for a line read by KbdStringIn or
/// DosRead, off with echo off and for single keys, for which Ctrl+Space
/// switches it on. The composition shows at the window's cursor (golden).
#[test]
fn gui_vio_ime_test_types_through_the_input_service() {
    let sample = "samples/vio_ime_test/vio_ime_test.exe";
    let first = tempfile::tempdir().expect("tempdir");
    let has_script = Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success());
    if !sample_exists(sample) || !has_script { return; }
    let Some(engine) = test_engine(first.path()) else { return };
    let run = |dir: &Path, args: &[&str]| {
        let drive_c = dir.join("warpine/drive_c");
        std::fs::create_dir_all(&drive_c).unwrap();
        let (file, dump, result) = (dir.join("session.script"), dir.join("line.ppm"), drive_c.join("IME.TXT"));
        std::fs::write(&file, format!("1500 text ka\n1800 dump {}\n1900 key space\n2000 key enter\n2100 key enter\n\
            2400 text ka\n2600 key enter\n2900 text ka\n3100 key ctrl+space\n3200 text ka\n3400 key space\n3500 key enter\n3700 key ctrl+space\n3900 key enter\n\
            4200 text ka\n4400 key space\n4500 key enter\n4600 key enter\n20000 quit\n", dump.display())).unwrap();
        // A text program opens its window on a terminal.
        let mut child = Command::new("script").args(["-qec", &format!("timeout 50 {} {} {}", warpine(), sample_path(sample), args.join(" "))]).arg("/dev/null")
            .env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_DESKTOP").env_remove("WARPINE_HEADLESS").env_remove("WARPINE_VIO")
            .env("XDG_DATA_HOME", dir).env("XDG_STATE_HOME", dir).env("XDG_RUNTIME_DIR", dir)
            .envs(PINNED_ENV.iter().copied())
            .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("RUST_LOG", "error")
            .env("WARPINE_GUI_SCRIPT", &file).env("WARPINE_INPUT_ENGINE", &engine).env("WARPINE_CODEPAGE", "1208")
            .stdin(Stdio::null()).stdout(Stdio::null()).spawn().expect("run script");
        let deadline = std::time::Instant::now() + Duration::from_secs(50);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline
            && !std::fs::read_to_string(&result).is_ok_and(|t| t.ends_with("end\r\n")) { std::thread::sleep(Duration::from_millis(50)); }
        end_session(dir);
        let _ = child.wait();
        assert_eq!(std::fs::read_to_string(&result).unwrap_or_default(), "line [か]\r\nhidden [ka]\r\nkeys [kaか]\r\nread [か]\r\nend\r\n", "{args:?}");
        dump
    };
    std::thread::scope(|s| {
        s.spawn(|| {
            let dump = run(first.path(), &[]);
            let (w, h, rgb) = parse_ppm(&std::fs::read(dump).unwrap());
            assert_matches_golden("vio_ime_test_line", w, h, &rgb, true);
        });
        s.spawn(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            run(dir.path(), &["parent"]);
        });
    });
}

/// A click on another program while composing goes there, and the
/// composition is given up (review of round fifty-five: it took all input as
/// a menu does, so the click was lost and the keys went on to the first).
#[test]
fn gui_pm_ime_test_a_click_on_another_program_ends_the_composition() {
    let dir = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(engine) = test_engine(dir.path()) else { return };
    let up = dir.path().join("up.ppm");
    let script = format!("1000 click 140 316\n1200 dump {}\n8000 click 140 316\n8300 text ka\n8800 click 600 316\n9200 text x\n9400 key enter\n\
        9700 click 140 316\n10300 key alt+f4\n11000 click 600 316\n11300 key alt+f4\n60000 quit\n", up.display());
    let mut second = None;
    let first = type_with_the_engine(dir.path(), &engine, &script, || {
        assert!(!picture_at(&up).is_empty());
        let mut child = spawn_in_session("samples/pm_ime_test/pm_ime_test.exe", &["beside"], dir.path(), &[("WARPINE_CODEPAGE", "1208")]);
        second = Some((read_while_it_runs(child.stdout.take()), child));
    });
    let (out, mut child) = second.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(Duration::from_millis(50)); }
    let _ = child.kill();
    let _ = child.wait();
    let second = out.join().unwrap();
    assert_eq!((holds(&first, "entry"), holds(&second, "entry")), ("", "x"), "{first}{second}");
}

/// The time half of the keys may take from the desktop to the program, the
/// engine and back (ADR-0215).
const KEY_BUDGET_US: u64 = 10_000;

/// Nothing of the input methods holds the keyboard (ADR-0215): with an
/// engine that hangs, ends or talks nonsense, a service that is killed or
/// stands still, and a program that is busy, the keys arrive as typed and in
/// order, and are converted again later.
#[test]
fn gui_pm_ime_test_keys_arrive_whatever_fails() {
    let first = tempfile::tempdir().expect("tempdir");
    if !sample_exists("samples/pm_ime_test/pm_ime_test.exe") { return; }
    let Some(engine) = test_engine(first.path()) else { return };
    // "no" is typed while there is no engine, or the next one is there and
    // Enter commits it.
    let rounds = |keys: &[&str]| {
        let mut script = String::from("1000 click 140 316\n");
        for (i, key) in keys.iter().enumerate() {
            let t = 1500 + i * 5000;
            script += &format!("{t} text ka\n{} key {key}\n{} text no\n{} key enter\n{} text ka\n{} key space\n{} key enter\n", t + 300, t + 310, t + 2000, t + 4000, t + 4300, t + 4400);
        }
        script + &format!("{} key alt+f4\n60000 quit\n", 1500 + keys.len() * 5000)
    };
    std::thread::scope(|s| {
        // What was being composed goes with its engine.
        s.spawn(|| {
            let out = type_with_the_engine(first.path(), &engine, &rounds(&["f9", "f10"]), || {});
            assert_eq!(holds(&out, "entry"), "noかnoか", "{out}");
        });
        s.spawn(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            let out = type_with_the_engine(dir.path(), &engine, &rounds(&["f11"]), || {});
            assert_eq!(holds(&out, "entry"), "noか", "{out}");
        });
        // The service killed, with a composition under way (the dump).
        s.spawn(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            let seen = dir.path().join("seen.ppm");
            let script = format!("1000 click 140 316\n1500 text ka\n1900 dump {}\n6000 text no\n6500 key enter\n8000 text ka\n8400 key space\n8500 key enter\n8800 key alt+f4\n60000 quit\n", seen.display());
            let out = type_with_the_engine(dir.path(), &engine, &script, || {
                assert!(!picture_at(&seen).is_empty());
                kill_session_process(dir.path(), "--input-service");
            });
            assert_eq!(holds(&out, "entry"), "noか", "{out}");
        });
        // The service standing still: the desktop gives it up itself.
        s.spawn(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            let seen = dir.path().join("seen.ppm");
            let script = format!("1000 click 140 316\n1500 text ka\n1900 dump {}\n5000 text no\n9000 key alt+f4\n60000 quit\n", seen.display());
            let out = type_with_the_engine(dir.path(), &engine, &script, || {
                assert!(!picture_at(&seen).is_empty());
                let services = session_processes(dir.path(), Some("--input-service"));
                assert_eq!(services.len(), 1);
                stop_process(services[0]);
            });
            assert_eq!(holds(&out, "entry"), "no", "{out}");
            end_session(dir.path());
        });
        // The program busy: what is typed meanwhile is not lost or changed.
        s.spawn(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            let out = type_with_the_engine(dir.path(), &engine, "1000 click 140 548\n1500 key f5\n1600 text ka\n5500 text ka\n5900 key space\n6000 key enter\n6300 key alt+f4\n60000 quit\n", || {});
            assert_eq!(holds(&out, "own"), "kaか", "{out}");
        });
    });
}
