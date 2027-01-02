// SPDX-License-Identifier: GPL-3.0-or-later
//! The errors of the kernel's calls, Warpine's own and those of LIBUNI and
//! UCONV (ADR-0247), of PM's (ADR-0249), of the
//! text console's and of the sockets' (ADR-0251): `samples/kernel_errors`,
//! `pm_errors`, `console_errors` and `socket_errors` provoke them at both
//! widths, and what they show is what `targets/call_errors.toml` says.
//! `samples/libc_errors` does it with the C library's (ADR-0248), built by
//! GCC and clang, for `targets/libc_errors.toml`. A debug build also ends the program at an answer the list does not have. `samples/process_control_test` shows
//! that the calls on priorities and on other programs do what they say,
//! `samples/session_test` that those on sessions do.

use super::*;
use std::collections::BTreeSet;

#[path = "../../src/loader/call_errors.rs"]
mod call_errors;
use call_errors::{is_for_all, CallErrors, Kind};

/// The calls of PM's a WE program does not have yet
/// (`targets/missing_calls.toml`).
const NOT_FOR_WE: [&str; 1] = ["WinCreateDlg"];

/// The folder with `sample`'s program for `width` (`lx`, `we`).
fn built(sample: &str, width: &str) -> PathBuf { built_by("gcc", sample, width) }

/// The same by `compiler`.
fn built_by(compiler: &str, sample: &str, width: &str) -> PathBuf {
    let by = if compiler == "gcc" { String::new() } else { format!("-{compiler}") };
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{sample}-{width}{by}"));
    std::fs::create_dir_all(&folder).expect("the program's folder");
    // Another `cargo test` may build it too.
    let lock = std::fs::File::create(folder.join("lock")).expect("the build's lock");
    lock.lock().expect("lock the build");
    let out = Command::new("make").args(["-s", "-C", &format!("samples/{sample}"), width]).arg(format!("BUILD={}", folder.display()))
        .arg(format!("CC={compiler}"))
        .args([shared_sdk::build(compiler), shared_sdk::READY.to_string(), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))])
        .output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    folder
}

/// What the sample's lines and the list, of the calls of `kinds`, say
/// otherwise. The calls `without` are not looked for.
fn differences(list: &CallErrors, shown: &BTreeSet<(&str, &str)>, kinds: &[Kind], without: &[&str]) -> Vec<String> {
    let mut wrong: Vec<String> = shown.iter().filter(|(call, error)| list.entry(call, error).is_none_or(|e| !e.fate.is_given()))
        .map(|(call, error)| format!("{call} {error} is shown, and the list does not have it")).collect();
    for (&name, call) in list.calls.iter().filter(|(n, c)| kinds.contains(&c.kind) && !is_for_all(n) && !without.contains(n)) {
        // What one of the calls that are like each other shows holds for all.
        let alike: Vec<&str> = list.calls.iter().filter(|(n, c)| **n == name || c.like == Some(name)).map(|(n, _)| *n).collect();
        for (error, _) in call.errors.iter().filter(|(_, e)| e.fate.is_given() && e.test.is_none()) {
            if !alike.iter().any(|&n| shown.contains(&(n, *error))) { wrong.push(format!("{name} {error} is in the list without a test, and not shown")); }
        }
        if call.like.is_some() && !shown.iter().any(|(n, _)| *n == name) { wrong.push(format!("{name} shows none of its errors")); }
    }
    wrong
}

/// Whether the samples can be built and run here.
fn can_build() -> bool {
    kvm_available() && compiler_available("gcc") && Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success())
}

/// `samples/process_control_test`: priorities, programs ended by others, and
/// the reports of the dump it asks for and of its child that crashes.
fn programs_are_controlled(width: &str, program: &str) {
    if !can_build() { return; }
    let program = built("process_control_test", width).join(program);
    let state = tempfile::tempdir().expect("tempdir");
    let (out, code) = run_sample_args(program.to_str().expect("a path in UTF-8"), &[], 120,
                                      &[("WARPINE_CRASH_DIALOG", "off"), ("XDG_STATE_HOME", state.path().to_str().expect("a path in UTF-8"))]);
    assert!(code == 0 && !out.contains("FAIL") && out.contains("process_control_test: done 47, 0 failed"), "exit code {code}:\n{out}");
    let reports: Vec<String> = std::fs::read_dir(state.path().join("warpine")).expect("the reports").filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("warpine-crash-"))
        .map(|e| std::fs::read_to_string(e.path()).expect("a report")).collect();
    for what in ["Process dump the program asked for", "CPU Exception #14"] {
        let report = reports.iter().find(|r| r.contains(what)).unwrap_or_else(|| panic!("no report of {what}: {reports:#?}"));
        assert_eq!(report.contains("  R14=0x"), width == "we", "{report}");
        // The program's name, as a call of its start wrote it.
        assert!(report.contains("DOSCALLS.DosQueryModuleName(hmod="), "{report}");
        assert!(!report.contains("0x00000000: ?? ??") && !report.contains("???????? ???????? ???????? ????????"), "{report}");
    }
}

/// The same program in a package, which a program outside asks and ends:
/// the process that runs it is not the one that was started (ADR-0169).
fn packages_are_controlled(width: &str, program: &str) {
    if !can_build() { return; }
    let program = built("process_control_test", width).join(program);
    let dir = tempfile::tempdir().expect("tempdir");
    let (pkg, drive_c) = (dir.path().join("pkg"), dir.path().join("warpine/drive_c"));
    for d in [&pkg, &drive_c] { std::fs::create_dir_all(d).expect("a folder"); }
    for d in [&pkg, &drive_c] { std::fs::copy(&program, d.join("CONTROL.EXE")).expect("copy the program"); }
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.control\"\nname = \"Control\"\nversion = \"1\"\nprogram = \"CONTROL.EXE\"\n")
        .expect("write the manifest");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(drive_c.join("CONTROL.WAP")).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    let path = dir.path().to_str().expect("a path in UTF-8");
    let mut run = Command::new("timeout");
    run.arg("120").arg(warpine()).arg(&program).args(["package", "C:\\CONTROL.WAP", "C:\\CONTROL.EXE"]).envs(PINNED_ENV.iter().copied())
        .envs([("WARPINE_NAMESPACES", "on"), ("WARPINE_HEADLESS", "1"), ("WARPINE_CRASH_DIALOG", "off"), ("RUST_LOG", "warn"),
               ("XDG_DATA_HOME", path), ("XDG_STATE_HOME", path), ("XDG_RUNTIME_DIR", path), ("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy")])
        .stdin(Stdio::null());
    let out = run.output().expect("run warpine");
    let (text, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if err.contains("no namespaces here") {
        assert!(std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no namespaces here, and they are required:\n{err}");
        return;
    }
    assert!(out.status.success() && !text.contains("FAIL") && text.lines().filter(|l| l.starts_with("ok   ")).count() == 21, "{text}\n{err}");
}

/// `samples/session_test`: programs in windows of their own, on one desktop.
fn sessions_do_as_they_are_told(width: &str, program: &str) {
    if !can_build() { return; }
    let dir = tempfile::tempdir().expect("tempdir");
    // Nothing is typed: the script only ends a stuck run.
    let script = dir.path().join("session.script");
    std::fs::write(&script, "100000 quit\n").expect("write the script");
    let program = built("session_test", width).join(program);
    let out = run_gui_script_env(program.to_str().expect("a path in UTF-8"), &script, true, &[("WARPINE_CRASH_DIALOG", "off")]);
    assert!(!out.contains("FAIL") && out.contains("session_test: done 59, 0 failed"), "{out}");
}

/// `sample`'s program for `width`.
fn errors_program(sample: &str, width: &str) -> String {
    let file = built(sample, width).join(format!("{sample}{}.exe", if width == "we" { "_we" } else { "" }));
    file.into_os_string().into_string().expect("a path in UTF-8")
}

/// The sample `sample` shows the errors of the calls of `kinds`.
fn errors_are_as_listed(sample: &str, width: &str, kinds: &[Kind]) {
    if !can_build() { return; }
    let (out, code) = run_sample(&errors_program(sample, width), 120);
    lines_are_as_listed(&out, code, width, kinds);
}

/// The lines `out` of such a sample, which ended with `code`, are the list's.
fn lines_are_as_listed(out: &str, code: i32, width: &str, kinds: &[Kind]) {
    let text = std::fs::read_to_string(call_errors::LIST).expect(call_errors::LIST);
    lines_are_those_of(&CallErrors::parse(&text).expect("the list"), out, code, kinds, if width == "we" { &NOT_FOR_WE } else { &[] });
}

/// The same for `list`, whose calls `without` are not looked for.
fn lines_are_those_of(list: &CallErrors, out: &str, code: i32, kinds: &[Kind], without: &[&str]) {
    let lines = || out.lines().filter_map(|l| l.strip_prefix("ok   "));
    assert!(code == 0 && !out.lines().any(|l| l.starts_with("FAIL")) && out.contains("done, "), "exit code {code}:\n{out}");
    let shown: BTreeSet<(&str, &str)> = lines().map(|l| l.split_once(": ").and_then(|(what, _)| what.split_once(' ')).expect("CALL ERROR: when")).collect();
    let wrong = differences(list, &shown, kinds, without);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `samples/console_errors`, which writes its lines to a file: it runs in
/// a window of its own, so on a terminal.
fn console_errors_are_as_listed(width: &str) {
    if !can_build() || !Command::new("script").arg("--version").output().is_ok_and(|o| o.status.success()) { return; }
    let program = errors_program("console_errors", width);
    let (dir, runtime) = (tempfile::tempdir().expect("tempdir"), runtime_dir());
    // Nothing is typed: the script only ends a stuck run.
    let script = dir.path().join("session.script");
    std::fs::write(&script, "60000 quit\n").expect("write the script");
    let status = Command::new("script").args(["-qec", &format!("timeout 90 {} {program}", warpine()), "/dev/null"])
        .envs(PINNED_ENV.iter().copied())
        .envs([("SDL_VIDEODRIVER", "dummy"), ("SDL_AUDIODRIVER", "dummy"), ("RUST_LOG", "error")])
        .env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", runtime.path())
        .env("WARPINE_GUI_SCRIPT", &script).env_remove("WARPINE_VIO").stdout(Stdio::null())
        .status().expect("run script");
    let lines = std::fs::read_to_string(dir.path().join("warpine/drive_c/CONSOLE_ERRORS.OUT")).expect("the sample's file");
    lines_are_as_listed(&lines, status.code().unwrap_or(-1), width, &[Kind::Console]);
}

/// Where a 32-bit program's library can fail and a WE program's cannot: a
/// position in a file past 2 GB, which a WE program's `long` holds.
const LIBRARY_LX_ONLY: [(&str, &str); 1] = [("ftell", "EOVERFLOW")];

/// `samples/libc_errors` by `compiler`: its errors are the list's, and what
/// else the library promises holds, with memory for a block past 4 GB.
fn library_errors_are_as_listed(compiler: &str, width: &str) {
    if !can_build() || !compiler_available(compiler) { return; }
    let file = built_by(compiler, "libc_errors", width).join(format!("libc_errors{}.exe", if width == "we" { "_we" } else { "" }));
    let program = file.to_str().expect("a path in UTF-8");
    let (out, code) = run_sample(program, 60);
    let text = std::fs::read_to_string(call_errors::LIBRARY_LIST).expect(call_errors::LIBRARY_LIST);
    let mut list = CallErrors::parse_library(&text).expect("the list");
    for (function, error) in LIBRARY_LX_ONLY {
        let errors = &mut list.calls.get_mut(function).expect("a function of the list").errors;
        assert!(errors.contains_key(error), "{function} {error}");
        if width == "we" { errors.remove(error); }
    }
    lines_are_those_of(&list, &out, code, &[Kind::Library], &[]);
    let (out, code) = run_sample_args(program, &["behaviour"], 60, &[("WARPINE_HIGH_MEMORY_FRAMES", "5G")]);
    assert!(code == 0 && !out.contains("FAIL") && out.contains("libc_errors: done, "), "exit code {code}:\n{out}");
    // The program's end, while a thread waits in a stream and others open and
    // close theirs.
    let (ending, code) = run_sample_args(program, &["ending"], 60, &[]);
    assert!(code == 0 && ending.ends_with("ok   the exit list has the stream of a stopped thread\n") && !ending.contains("FAIL"), "exit code {code}:\n{ending}");
    // Past 4 GB, as far as this computer has the memory.
    let large = out.contains("ok   fwrite of 4 GB and 16 bytes") || out.contains("skip malloc of 4 GB");
    assert!(width == "lx" || large, "{out}");
}

tests! {
    /// The C library of a 32-bit program, by GCC.
    a_32_bit_programs_library_gives_the_listed_errors: library_errors_are_as_listed("gcc", "lx");
    /// And by clang.
    a_32_bit_programs_library_by_clang_gives_the_listed_errors: library_errors_are_as_listed("clang", "lx");
    /// The C library of a WE program, by GCC.
    a_we_programs_library_gives_the_listed_errors: library_errors_are_as_listed("gcc", "we");
    /// And by clang.
    a_we_programs_library_by_clang_gives_the_listed_errors: library_errors_are_as_listed("clang", "we");
    /// A 32-bit program's text console calls.
    a_32_bit_programs_console_calls_give_the_listed_errors: console_errors_are_as_listed("lx");
    /// A WE program's text console calls.
    a_we_programs_console_calls_give_the_listed_errors: console_errors_are_as_listed("we");
    /// A 32-bit program's socket calls.
    a_32_bit_programs_socket_calls_give_the_listed_errors: errors_are_as_listed("socket_errors", "lx", &[Kind::Sockets]);
    /// A WE program's socket calls.
    a_we_programs_socket_calls_give_the_listed_errors: errors_are_as_listed("socket_errors", "we", &[Kind::WeSockets]);
    /// A 32-bit program's calls.
    a_32_bit_program_gets_the_listed_errors: errors_are_as_listed("kernel_errors", "lx", &[Kind::Kernel, Kind::Uls]);
    /// A WE program's calls.
    a_we_program_gets_the_listed_errors: errors_are_as_listed("kernel_errors", "we", &[Kind::Kernel, Kind::Uls]);
    /// A 32-bit program's window calls.
    gui_a_32_bit_programs_window_calls_give_the_listed_errors: errors_are_as_listed("pm_errors", "lx", &[Kind::Pm, Kind::Gpi]);
    /// A WE program's window calls.
    gui_a_we_programs_window_calls_give_the_listed_errors: errors_are_as_listed("pm_errors", "we", &[Kind::Pm, Kind::Gpi]);
    /// A 32-bit program and its children.
    a_32_bit_program_controls_others: programs_are_controlled("lx", "process_control_test.exe");
    /// A WE program and its children.
    a_we_program_controls_others: programs_are_controlled("we", "process_control_test_we.exe");
    /// A package of a 32-bit program, asked and ended by it.
    a_32_bit_program_controls_a_package: packages_are_controlled("lx", "process_control_test.exe");
    /// And of a WE program.
    a_we_program_controls_a_package: packages_are_controlled("we", "process_control_test_we.exe");
    /// A 32-bit program's sessions.
    a_32_bit_program_has_sessions: sessions_do_as_they_are_told("lx", "session_test.exe");
    /// A WE program's sessions.
    a_we_program_has_sessions: sessions_do_as_they_are_told("we", "session_test_we.exe");
}

/// The comparison names what is on one side only.
#[test]
fn a_difference_from_the_list_is_named() {
    let list = CallErrors::parse("[A]\nERROR_X = \"answers: x\"\nERROR_Y = \"never: y\"\nERROR_Z = \"own (t): z\"\n[B]\nlike = \"A\"\n").unwrap();
    let kernel = |list: &CallErrors, shown| differences(list, &shown, &[Kind::Kernel], &[]);
    assert_eq!(kernel(&list, [("B", "ERROR_X")].into()), Vec::<String>::new());
    assert_eq!(kernel(&list, [("A", "ERROR_X"), ("A", "ERROR_Y")].into()),
               ["A ERROR_Y is shown, and the list does not have it", "B shows none of its errors"]);
    assert_eq!(kernel(&list, [("B", "ERROR_Z")].into()), ["A ERROR_X is in the list without a test, and not shown"]);
    // PM's calls are another sample's.
    let list = CallErrors::parse("[A]\nERROR_X = \"answers: x\"\n[every PM call]\nPMERR_E = \"own: e\"\n[W, V]\nPMERR_X = \"answers: x\"\n").unwrap();
    assert_eq!(differences(&list, &[("W", "PMERR_X")].into(), &[Kind::Pm], &[]), ["V PMERR_X is in the list without a test, and not shown"]);
    assert_eq!(differences(&list, &[("W", "PMERR_X"), ("W", "PMERR_E")].into(), &[Kind::Pm], &["V"]), Vec::<String>::new());
}
