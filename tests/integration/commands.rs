// SPDX-License-Identifier: GPL-3.0-or-later

//! What `warpine --SWITCH ...` says and answers when it is asked wrongly
//! (`src/commands.rs`): the texts and the exit codes scripts see.

use super::*;

/// `warpine args` in a home of its own, with nothing on its standard input:
/// its exit code, output and errors.
fn ask(home: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let mut command = Command::new(warpine());
    command.args(args).envs(PINNED_ENV.iter().copied()).env("HOME", home).env("RUST_LOG", "error").stdin(Stdio::null());
    for dir in ["XDG_RUNTIME_DIR", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME"] { command.env(dir, home); }
    let out = command.output().expect("run warpine");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

/// Each command, given too little or too much, says how it is used and does
/// nothing, with its own exit code: 2 for most of the user's commands, 1 for
/// Warpine's own processes, the checks and the INF reader.
#[test]
fn a_command_asked_wrongly_says_how_it_is_used() {
    let home = tempfile::tempdir().expect("tempdir");
    let folder = home.path().join("s");
    std::fs::create_dir(&folder).unwrap();
    let services = home.path().join("s-services");
    let (folder, services) = (folder.to_str().unwrap(), services.to_str().unwrap());
    const ONE_PACKAGE: &str = "ID|FILE.WAP";
    const ROLES: &str = "--syscall-check needs a role: guest, desktop-server, bus-server, input-service, process-keeper or gpu";
    const SERVICES: &str = "usage: warpine --services DIR [--start NAME | --status NAME | --runs NAME PID]";
    const LINKED: &str = "--input-launcher needs a services directory and the desktop's link";
    const PAIRED: &str = "--bus-launcher needs the services directory and the broker's pair";
    let usage = |rest: &str| format!("usage: warpine {rest}");
    let cases: Vec<(Vec<&str>, i32, String)> = vec![
        (vec!["--allow-grants"], 2, usage(&format!("--allow-grants {ONE_PACKAGE}"))),
        (vec!["--allow-grants", "a", "b"], 2, usage(&format!("--allow-grants {ONE_PACKAGE}"))),
        (vec!["--forget-grants"], 2, usage(&format!("--forget-grants {ONE_PACKAGE}"))),
        (vec!["--forget-grants", "a", "b"], 2, usage(&format!("--forget-grants {ONE_PACKAGE}"))),
        (vec!["--clear-engine-data"], 2, usage("--clear-engine-data ID")),
        (vec!["--clear-engine-data", "a", "b"], 2, usage("--clear-engine-data ID")),
        (vec!["--allow-package-start", "a"], 2, usage("--allow-package-start STARTER-ID TARGET-ID")),
        (vec!["--forbid-package-start", "a", "b", "c"], 2, usage("--forbid-package-start STARTER-ID TARGET-ID")),
        (vec!["--untrust-package"], 2, usage("--untrust-package ID")),
        (vec!["--update-package"], 2, usage("--update-package FILE.WAP")),
        (vec!["--try-engine"], 2, usage("--try-engine ENGINE.DLL < steps")),
        (vec!["--try-engine", "a", "b"], 2, usage("--try-engine ENGINE.DLL < steps")),
        (vec!["--inf-toc"], 1, usage("--inf-toc <file.inf|file.hlp>")),
        (vec!["--inf-panel", "a.inf"], 1, usage("--inf-panel <file.inf|file.hlp> <title text or TOC number>")),
        (vec!["--desktop-server"], 1, "--desktop-server needs the session directory".into()),
        (vec!["--input-service"], 1, "--input-service is started by --input-launcher".into()),
        (vec!["--input-launcher"], 1, LINKED.into()),
        (vec!["--input-launcher", services], 1, LINKED.into()),
        (vec!["--process-keeper", services, "/proc"], 1, "--process-keeper is started by the desktop server".into()),
        (vec!["--bus-server"], 1, "--bus-server needs the session directory".into()),
        (vec!["--bus-server", folder], 1, "--bus-server needs the bus's address".into()),
        (vec!["--bus-launcher", services], 1, PAIRED.into()),
        (vec!["--package-starter", folder], 1, "--package-starter needs a services directory".into()),
        (vec!["--services"], 1, "--services needs the services directory".into()),
        (vec!["--services", folder], 1, "--services needs a services directory".into()),
        (vec!["--services", services, "--start"], 1, SERVICES.into()),
        (vec!["--services", services, "--status"], 1, SERVICES.into()),
        (vec!["--services", services, "--what", "x"], 1, SERVICES.into()),
        (vec!["--host-notification"], 1, "--host-notification needs a summary".into()),
        (vec!["--sandbox-check"], 1, "--sandbox-check needs a path".into()),
        (vec!["--syscall-check"], 1, ROLES.into()),
        (vec!["--syscall-check", "what"], 1, ROLES.into()),
        (vec!["--gdb", "nonsense", "x.exe"], 1, "Invalid GDB port or socket (a port, or unix:PATH): nonsense".into()),
        (vec!["no.exe"], 1, "Cannot run 'no.exe': No such file or directory (os error 2)".into()),
    ];
    for (args, code, says) in cases {
        assert_eq!(ask(home.path(), &args), (Some(code), String::new(), format!("{says}\n")), "warpine {args:?}");
    }
    assert!(!Path::new(services).exists(), "nothing was started for it");
}

/// Without a program there is nothing to run: how it is used, as an error;
/// `--help` says the same, and more, as its answer.
#[test]
fn without_a_program_the_usage_is_told() {
    let home = tempfile::tempdir().expect("tempdir");
    let (code, out, usage) = ask(home.path(), &[]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert!(usage.starts_with("Usage: ") && usage.contains("--help"), "{usage}");
    assert_eq!(ask(home.path(), &["--"]), (Some(1), String::new(), usage.clone()));
    let (code, help, err) = ask(home.path(), &["--help"]);
    assert!(code == Some(0) && err.is_empty() && help.starts_with(&usage) && help.contains("\nOptions, before the program's name."), "{help}\n{err}");
}
