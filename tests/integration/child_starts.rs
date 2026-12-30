// SPDX-License-Identifier: GPL-3.0-or-later

//! What a program is given by whatever starts it: CMD.EXE (a program run,
//! `START`, `DETACH`), `DosExecPgm`, `WinStartApp`, and a program of the
//! session started on demand (the Workplace Shell). Each child's environment
//! is read from `/proc`, as the host gave it.

use super::*;
use std::collections::{BTreeMap, HashMap};

const STARTS_APPS: &str = "samples/pm_startchild_test/pm_startchild_test.exe";

/// Variables a process may have from its own parent: none is its child's
/// but where it says so.
const FROM_THE_PARENT: &[(&str, &str)] = &[
    ("WARPINE_STARTAPP", "4;;;"),
    ("WARPINE_SESSION_TITLE", "old title"),
    ("WARPINE_OS2ARG0", "OLD.EXE"),
    ("WARPINE_OS2CWD", "Q:\\OLD"),
    ("WARPINE_HANDLES", "old"),
    ("WARPINE_KBD_RELAY", "old"),
    ("WARPINE_KBD_REPORT", "old"),
    ("WARPINE_KBD_RELAY_NOECHO", "1"),
    ("WARPINE_DETACHED", "1"),
    ("WARPINE_HOST_DUMP", "/nonexistent/old.ppm"),
];
/// The command line of a child: the shell has its own there, as if started
/// by a program.
const ARGS: &str = "WARPINE_OS2ARGS";
/// Variables every child gets of its own.
const ITS_OWN: &[&str] = &["WARPINE_OS2ENV", "WARPINE_PID", "WARPINE_PPID", "WARPINE_STARTED_CONFINED", "WARPINE_THREAD_SLOT",
                           "WARPINE_EXIT_FD"];

type Variables = HashMap<String, String>;

/// Beside a process's variables: its host process group.
const GROUP: &str = "(process group)";

/// The processes seen in a session, by host process id: the program each
/// runs (the last part of its path) and its variables.
type Seen = BTreeMap<i32, (String, Variables)>;

/// The host processes `pid`'s threads started and that still run.
fn children_of_process(pid: i32) -> Vec<i32> {
    let Ok(threads) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
    threads.flatten().filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
        .flat_map(|c| c.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<_>>()).collect()
}

/// Note the programs under `shell` and under those `seen`, by the process
/// tree: the short ones end before all of `/proc` could be read.
fn look(shell: i32, seen: &mut Seen) {
    let mut to_ask: Vec<i32> = std::iter::once(shell).chain(seen.keys().copied()).collect();
    while let Some(parent) = to_ask.pop() {
        let parents_id = seen.get(&parent).map(|(_, v)| v["WARPINE_PID"].clone());
        for pid in children_of_process(parent) {
            let read = |what: &str| std::fs::read(format!("/proc/{pid}/{what}")).unwrap_or_default();
            let strings = |b: Vec<u8>| -> Vec<String> { b.split(|&c| c == 0).map(|s| String::from_utf8_lossy(s).into_owned()).collect() };
            // `warpine -- PROGRAM ...`; before its `exec` a child still has
            // its starter's command line and variables: the next look sees it.
            let command = strings(read("cmdline"));
            let mut variables: Variables = strings(read("environ")).iter().filter_map(|v| v.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string())).collect();
            // After the name in parentheses: the state, the parent, the group.
            let stat = String::from_utf8_lossy(&read("stat")).into_owned();
            if let Some(group) = stat.rsplit(") ").next().and_then(|s| s.split(' ').nth(2)) { variables.insert(GROUP.into(), group.into()); }
            if let [_, dashes, program, ..] = command.as_slice() && dashes == "--"
                && variables.get("WARPINE_PID").is_some_and(|id| Some(id) != parents_id.as_ref())
                && seen.insert(pid, (program.rsplit(['/', '\\']).next().unwrap_or_default().to_string(), variables)).is_none() {
                to_ask.push(pid);
            }
        }
    }
}

/// `CMD.EXE /C line` with `env`, on a drive C with cmd_tool under each of
/// `names` and what `prepare` adds: the processes seen until the session
/// has ended, or `enough` of them were.
fn children_of(line: &str, env: &[(&str, &str)], names: &[&str], enough: impl Fn(&Seen) -> bool,
               prepare: impl FnOnce(&Path)) -> Seen {
    let dir = tempfile::tempdir().expect("tempdir");
    let drive_c = dir.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    for name in names {
        std::fs::create_dir_all(drive_c.join(name).parent().unwrap()).unwrap();
        std::fs::copy(sample_path(CMD_TOOL), drive_c.join(name)).unwrap();
    }
    prepare(&drive_c);
    let mut shell = Command::new(warpine()).args(["CMD.EXE", "/C", line]).envs(PINNED_ENV.iter().copied())
        .env_remove("WARPINE_VIO").env_remove("WARPINE_SESSION").env_remove("WARPINE_PIPE_DIR").envs(env.iter().copied())
        .env(ARGS, format!("/C {line}"))
        .env("RUST_LOG", "error").env("XDG_DATA_HOME", dir.path()).env("XDG_STATE_HOME", dir.path()).env("XDG_RUNTIME_DIR", dir.path())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("spawn warpine");
    let mut seen = Seen::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    // What it started goes on after it: until no program is left.
    let programs = |seen: &Seen| seen.keys().any(|pid| Path::new(&format!("/proc/{pid}")).exists());
    while shell.try_wait().unwrap().is_none() || programs(&seen) {
        look(shell.id() as i32, &mut seen);
        if enough(&seen) {
            let _ = shell.kill();
            break;
        }
        if std::time::Instant::now() >= deadline {
            end_session(dir.path());
            let _ = shell.wait();
            panic!("{line}: did not end; seen: {:?}", seen.values().map(|(p, _)| p).collect::<Vec<_>>());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    end_session(dir.path());
    let _ = shell.wait();
    seen
}

/// The variables of the process running `program`; of several, the one
/// started last.
fn variables_of<'a>(seen: &'a Seen, program: &str) -> &'a Variables {
    let os2_pid = |v: &Variables| v["WARPINE_PID"].parse::<u32>().unwrap();
    seen.values().filter(|(p, _)| p.eq_ignore_ascii_case(program)).map(|(_, v)| v).max_by_key(|v| os2_pid(v))
        .unwrap_or_else(|| panic!("{program} was not started: {:?}", seen.values().map(|(p, _)| p).collect::<Vec<_>>()))
}

/// How `variables` compare with `FROM_THE_PARENT`: `old` ones got through,
/// `new` ones have another value; one not there is not named.
fn compared(variables: &Variables) -> (Vec<&'static str>, Vec<&'static str>) {
    let of = |old: bool| FROM_THE_PARENT.iter()
        .filter(|(name, value)| variables.get(*name).is_some_and(|v| (v == value) == old))
        .map(|(name, _)| name.trim_start_matches("WARPINE_")).collect();
    (of(true), of(false))
}

/// A program started, and what it is to have: the variables of its parent's
/// own it got, those it got anew, and its OS/2 command line.
struct Start<'a> {
    seen: &'a Seen,
    program: &'a str,
    old: &'a [&'a str],
    new: &'a [&'a str],
    command_line: Option<&'a str>,
}

#[test]
fn every_start_gives_a_child_its_own_variables() {
    if !can_run(CMD_TOOL) || !can_run(STARTS_APPS) { return; }
    let line = "RUN cwd & DETACH DETACHED cwd & START /N STARTED cwd & EXECS exec C:\\ & SHELL.CMD";
    let names = ["RUN.EXE", "DETACHED.EXE", "STARTED.EXE", "EXECS.EXE", "WARPINE/SHELL/WPSHELL.EXE"];
    // The Shell never serves (it is cmd_tool), and CMD.EXE waits for it: not
    // to the end, only until each was seen, `EXECS` started by itself too.
    let count = |seen: &Seen, name: &str| seen.values().filter(|(p, _)| p == name).count();
    let all = |seen: &Seen| count(seen, "EXECS.EXE") == 2 && names.iter().all(|n| count(seen, n.rsplit('/').next().unwrap()) > 0);
    let mut seen = children_of(line, FROM_THE_PARENT, &names, all, |c| std::fs::write(c.join("SHELL.CMD"),
        "/* REXX */\r\ncall RxFuncAdd 'SysOpenObject', 'RexxUtil', 'SysOpenObject'\r\ncall SysOpenObject 'C:\\', 'DEFAULT', 1\r\n").unwrap());
    // Its first copy is the shell's child, the second WinStartApp's.
    seen.extend(children_of("APPS", FROM_THE_PARENT, &[], |seen| count(seen, "APPS.EXE") >= 2,
                            |c| { std::fs::copy(sample_path(STARTS_APPS), c.join("APPS.EXE")).unwrap(); }));
    // A program's own start of the Shell.
    let shell = "WARPINE/SHELL/WPSHELL.EXE";
    let of_a_program = children_of("OPENS open C:\\", FROM_THE_PARENT, &["OPENS.EXE", shell], |seen| count(seen, "WPSHELL.EXE") > 0, |_| {});
    // Each program, by what started it.
    let starts = [
        // A program CMD.EXE runs.
        Start { seen: &seen, program: "RUN.EXE", old: &["DETACHED", "HOST_DUMP"], new: &["OS2CWD", "KBD_RELAY", "KBD_REPORT"],
                command_line: None },
        // DETACH.
        Start { seen: &seen, program: "DETACHED.EXE", old: &["DETACHED", "HOST_DUMP"], new: &["OS2CWD"],
                command_line: None },
        // START.
        Start { seen: &seen, program: "STARTED.EXE", old: &[], new: &["OS2CWD"],
                command_line: None },
        // DosExecPgm.
        Start { seen: &seen, program: "EXECS.EXE", old: &["DETACHED", "HOST_DUMP"], new: &["OS2ARG0", "OS2CWD", "KBD_RELAY", "KBD_REPORT"],
                command_line: Some("cwd") },
        // The Workplace Shell, started for a REXX program.
        Start { seen: &seen, program: "WPSHELL.EXE", old: &["DETACHED", "HOST_DUMP"], new: &["OS2ARG0", "OS2CWD"],
                command_line: None },
        // The same, for a program CMD.EXE gave the keys of its window.
        Start { seen: &of_a_program, program: "WPSHELL.EXE", old: &["DETACHED", "HOST_DUMP"], new: &["OS2ARG0", "OS2CWD"],
                command_line: Some("") },
        // WinStartApp.
        Start { seen: &seen, program: "APPS.EXE", old: &[], new: &["STARTAPP", "OS2ARG0", "OS2CWD"],
                command_line: Some("frame") },
    ];
    for Start { seen, program, old, new, command_line } in starts {
        let variables = variables_of(seen, program);
        assert_eq!(compared(variables), (old.to_vec(), new.to_vec()), "{program}: (its parent's, new ones)");
        for name in ITS_OWN { assert!(variables.contains_key(*name), "{program} without {name}"); }
        assert_eq!(variables.get(ARGS).map(String::as_str), command_line, "{program}: its command line");
    }
}

/// A private session is one session: what CMD.EXE starts joins the shell's,
/// as a `DosExecPgm` child does, and makes none of its own.
#[test]
fn a_private_sessions_programs_share_it() {
    const PIPE_DIR: &str = "WARPINE_PIPE_DIR";
    if !can_run(CMD_TOOL) { return; }
    let names = ["RUN.EXE", "DETACHED.EXE", "STARTED.EXE", "EXECS.EXE"];
    let line = "RUN cwd & DETACH DETACHED cwd & START /N STARTED cwd & EXECS exec C:\\";
    let seen = children_of(line, &[("WARPINE_SESSION", "private")], &names, |_| false, |_| {});
    let folders: Vec<_> = names.iter().map(|n| (*n, variables_of(&seen, n).get(PIPE_DIR))).collect();
    assert!(folders[0].1.is_some_and(|f| f.contains("pipes")), "{folders:?}");
    assert!(folders.iter().all(|(_, f)| *f == folders[0].1), "{folders:?}");
}

/// What `START` begins is a session of its own, as with `WinStartApp`: not
/// detached when its shell is, and in a process group of its own, so that
/// it cannot take the terminal's Ctrl+C from the shell's programs
/// (ADR-0093). A program the shell runs, or detaches, stays in its group.
#[test]
fn start_begins_a_session_of_its_own() {
    const DETACHED: &str = "WARPINE_DETACHED";
    if !can_run(CMD_TOOL) { return; }
    let names = ["RUN.EXE", "DETACHED.EXE", "STARTED.EXE"];
    // Each writes on until all were seen, and the shell waits for the last:
    // a short one that START began was missed once its shell had ended
    // (CI, 2026-12-30), as it is no longer the shell's child then.
    let all = |seen: &Seen| names.iter().all(|n| seen.values().any(|(p, _)| p == n));
    let seen = children_of("DETACH DETACHED yes & START /N STARTED yes & RUN yes", &[(DETACHED, "1")], &names, all, |_| {});
    let [run, detached, started] = names.map(|n| variables_of(&seen, n));
    assert!(run.contains_key(DETACHED) && detached.contains_key(DETACHED), "the shell's own stay detached with it");
    assert!(!started.contains_key(DETACHED), "START");
    assert_eq!(run[GROUP], detached[GROUP]);
    let pid = seen.iter().find(|(_, (p, _))| p == "STARTED.EXE").map(|(pid, _)| pid.to_string());
    assert_eq!(Some(&started[GROUP]), pid.as_ref(), "the leader of its own group");
}
