// SPDX-License-Identifier: GPL-3.0-or-later
//! The errors of the kernel's calls (ADR-0247) and of PM's (ADR-0249):
//! `samples/kernel_errors` and `samples/pm_errors` provoke them at both
//! widths, and what they show is what `targets/call_errors.toml` says. A debug build also ends the program at
//! an answer the list does not have. `samples/process_control_test` shows
//! that the calls on priorities and on other programs do what they say,
//! `samples/session_test` that those on sessions do.

use super::*;
use std::collections::BTreeSet;

#[path = "../../src/loader/call_errors.rs"]
mod call_errors;
use call_errors::{is_for_all, CallErrors};

/// The calls of PM's a WE program does not have yet
/// (`targets/missing_calls.toml`).
const NOT_FOR_WE: [&str; 1] = ["WinCreateDlg"];

/// The folder with `sample`'s program for `width` (`lx`, `we`).
fn built(sample: &str, width: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{sample}-{width}"));
    std::fs::create_dir_all(&folder).expect("the program's folder");
    // Another `cargo test` may build it too.
    let lock = std::fs::File::create(folder.join("lock")).expect("the build's lock");
    lock.lock().expect("lock the build");
    let out = Command::new("make").args(["-s", "-C", &format!("samples/{sample}"), width]).arg(format!("BUILD={}", folder.display()))
        .args([shared_sdk::build("gcc"), shared_sdk::READY.to_string(), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))])
        .output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    folder
}

/// What the sample's lines and the list, of PM's calls when `pm` or else of
/// the kernel's, say otherwise. The calls `without` are not looked for.
fn differences(list: &CallErrors, shown: &BTreeSet<(&str, &str)>, pm: bool, without: &[&str]) -> Vec<String> {
    let mut wrong: Vec<String> = shown.iter().filter(|(call, error)| list.entry(call, error).is_none_or(|e| !e.fate.is_given()))
        .map(|(call, error)| format!("{call} {error} is shown, and the list does not have it")).collect();
    for (&name, call) in list.calls.iter().filter(|(n, c)| c.pm == pm && !is_for_all(n) && !without.contains(n)) {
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

/// `samples/kernel_errors` or, when `pm`, `samples/pm_errors`.
fn errors_are_as_listed(sample: &str, width: &str, pm: bool) {
    if !can_build() { return; }
    let program = built(sample, width).join(format!("{sample}{}.exe", if width == "we" { "_we" } else { "" }));
    let (out, code) = run_sample(program.to_str().expect("a path in UTF-8"), 120);
    let lines = || out.lines().filter_map(|l| l.strip_prefix("ok   "));
    assert!(code == 0 && !out.lines().any(|l| l.starts_with("FAIL")) && out.contains("done, "), "exit code {code}:\n{out}");
    let shown: BTreeSet<(&str, &str)> = lines().map(|l| l.split_once(": ").and_then(|(what, _)| what.split_once(' ')).expect("CALL ERROR: when")).collect();
    let text = std::fs::read_to_string(call_errors::LIST).expect(call_errors::LIST);
    let wrong = differences(&CallErrors::parse(&text).expect("the list"), &shown, pm, if width == "we" { &NOT_FOR_WE } else { &[] });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

tests! {
    /// A 32-bit program's calls.
    a_32_bit_program_gets_the_listed_errors: errors_are_as_listed("kernel_errors", "lx", false);
    /// A WE program's calls.
    a_we_program_gets_the_listed_errors: errors_are_as_listed("kernel_errors", "we", false);
    /// A 32-bit program's window calls.
    gui_a_32_bit_programs_window_calls_give_the_listed_errors: errors_are_as_listed("pm_errors", "lx", true);
    /// A WE program's window calls.
    gui_a_we_programs_window_calls_give_the_listed_errors: errors_are_as_listed("pm_errors", "we", true);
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
    let kernel = |list: &CallErrors, shown| differences(list, &shown, false, &[]);
    assert_eq!(kernel(&list, [("B", "ERROR_X")].into()), Vec::<String>::new());
    assert_eq!(kernel(&list, [("A", "ERROR_X"), ("A", "ERROR_Y")].into()),
               ["A ERROR_Y is shown, and the list does not have it", "B shows none of its errors"]);
    assert_eq!(kernel(&list, [("B", "ERROR_Z")].into()), ["A ERROR_X is in the list without a test, and not shown"]);
    // PM's calls are another sample's.
    let list = CallErrors::parse("[A]\nERROR_X = \"answers: x\"\n[every PM call]\nPMERR_E = \"own: e\"\n[W, V]\nPMERR_X = \"answers: x\"\n").unwrap();
    assert_eq!(differences(&list, &[("W", "PMERR_X")].into(), true, &[]), ["V PMERR_X is in the list without a test, and not shown"]);
    assert_eq!(differences(&list, &[("W", "PMERR_X"), ("W", "PMERR_E")].into(), true, &["V"]), Vec::<String>::new());
}
