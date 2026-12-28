// SPDX-License-Identifier: GPL-3.0-or-later
//! The errors of the kernel's calls (ADR-0247): `samples/kernel_errors`
//! provokes them at both widths, and what it shows is what
//! `targets/call_errors.toml` says. A debug build also ends the program at
//! an answer the list does not have.

use super::*;
use std::collections::BTreeSet;

#[path = "../../src/loader/call_errors.rs"]
mod call_errors;
use call_errors::{CallErrors, EVERY_CALL};

/// The folder with the program for `width` (`lx`, `we`).
fn built(width: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("kernel_errors-{width}"));
    std::fs::create_dir_all(&folder).expect("the program's folder");
    // Another `cargo test` may build it too.
    let lock = std::fs::File::create(folder.join("lock")).expect("the build's lock");
    lock.lock().expect("lock the build");
    let out = Command::new("make").args(["-s", "-C", "samples/kernel_errors", width]).arg(format!("BUILD={}", folder.display()))
        .args([shared_sdk::build("gcc"), shared_sdk::READY.to_string(), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))])
        .output().expect("run make");
    assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    folder
}

/// What the sample's lines and the list say otherwise.
fn differences(list: &CallErrors, shown: &BTreeSet<(&str, &str)>) -> Vec<String> {
    let mut wrong: Vec<String> = shown.iter().filter(|(call, error)| list.entry(call, error).is_none_or(|e| !e.fate.is_given()))
        .map(|(call, error)| format!("{call} {error} is shown, and the list does not have it")).collect();
    for (&name, call) in list.calls.iter().filter(|(n, _)| **n != EVERY_CALL) {
        // What one of the calls that are like each other shows holds for all.
        let alike: Vec<&str> = list.calls.iter().filter(|(n, c)| **n == name || c.like == Some(name)).map(|(n, _)| *n).collect();
        for (error, _) in call.errors.iter().filter(|(_, e)| e.fate.is_given() && e.test.is_none()) {
            if !alike.iter().any(|&n| shown.contains(&(n, *error))) { wrong.push(format!("{name} {error} is in the list without a test, and not shown")); }
        }
        if call.like.is_some() && !shown.iter().any(|(n, _)| *n == name) { wrong.push(format!("{name} shows none of its errors")); }
    }
    wrong
}

fn errors_are_as_listed(width: &str, program: &str) {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make || !compiler_available("gcc") { return; }
    let program = built(width).join(program);
    let (out, code) = run_sample(program.to_str().expect("a path in UTF-8"), 120);
    let lines = || out.lines().filter_map(|l| l.strip_prefix("ok   "));
    assert!(code == 0 && !out.lines().any(|l| l.starts_with("FAIL")) && out.contains("done, "), "exit code {code}:\n{out}");
    let shown: BTreeSet<(&str, &str)> = lines().map(|l| l.split_once(": ").and_then(|(what, _)| what.split_once(' ')).expect("CALL ERROR: when")).collect();
    let text = std::fs::read_to_string(call_errors::LIST).expect(call_errors::LIST);
    let wrong = differences(&CallErrors::parse(&text).expect("the list"), &shown);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

tests! {
    /// A 32-bit program's calls.
    a_32_bit_program_gets_the_listed_errors: errors_are_as_listed("lx", "kernel_errors.exe");
    /// A WE program's calls.
    a_we_program_gets_the_listed_errors: errors_are_as_listed("we", "kernel_errors_we.exe");
}

/// The comparison names what is on one side only.
#[test]
fn a_difference_from_the_list_is_named() {
    let list = CallErrors::parse("[A]\nERROR_X = \"answers: x\"\nERROR_Y = \"never: y\"\nERROR_Z = \"own (t): z\"\n[B]\nlike = \"A\"\n").unwrap();
    assert_eq!(differences(&list, &[("B", "ERROR_X")].into()), Vec::<String>::new());
    assert_eq!(differences(&list, &[("A", "ERROR_X"), ("A", "ERROR_Y")].into()),
               ["A ERROR_Y is shown, and the list does not have it", "B shows none of its errors"]);
    assert_eq!(differences(&list, &[("B", "ERROR_Z")].into()), ["A ERROR_X is in the list without a test, and not shown"]);
}
