// SPDX-License-Identifier: GPL-3.0-or-later
//! The calls under abuse (ADR-0244): `samples/api_abuse` makes every stable
//! call with wrong pointers, sizes, handles and in a wrong order, from
//! several threads, with the tables full, and killed at any moment. After
//! each run Warpine has not failed, nothing is left of the program, and
//! another program of the session has seen none of it.
//!
//! The runs here have seeds that never change. `ABUSE_SEEDS=N` adds N new
//! ones of each kind (the weekly run); they are printed, and one that finds
//! a bug goes into `tests/abuse_seeds.txt`.

use super::*;
use std::sync::OnceLock;

/// Runs whose seeds found a bug.
const FOUND: &str = include_str!("../abuse_seeds.txt");

/// How long a run may take, and how long what serves its session.
const RUN: Duration = Duration::from_secs(150);
const SESSION_END: Duration = Duration::from_secs(60);

/// What an ended session leaves in its folder: the drives, and the empty
/// folders packages' grants and keys go to.
const LEFT: [&str; 3] = ["warpine", "warpine-package-grants", "warpine-package-keys"];

/// The program for `width` (`lx`, `we`), built once.
fn built(width: &str) -> PathBuf {
    static LX: OnceLock<PathBuf> = OnceLock::new();
    static WE: OnceLock<PathBuf> = OnceLock::new();
    let (once, name) = if width == "lx" { (&LX, "api_abuse.exe") } else { (&WE, "api_abuse_we.exe") };
    once.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("api_abuse-{width}"));
        std::fs::create_dir_all(&folder).expect("the program's folder");
        // Another `cargo test` may build it too.
        let lock = std::fs::File::create(folder.join("lock")).expect("the build's lock");
        lock.lock().expect("lock the build");
        let out = Command::new("make").args(["-s", "-C", "samples/api_abuse", width]).arg(format!("BUILD={}", folder.display()))
            .args([shared_sdk::build("gcc"), shared_sdk::READY.to_string(), format!("LX_LINK={}", env!("CARGO_BIN_EXE_lx_link"))])
            .output().expect("run make");
        assert!(out.status.success(), "make:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        folder.join(name)
    }).clone()
}

/// A program of the test's session at `home`, its working folder drive C's root.
fn start(home: &Path, args: &[&str]) -> std::process::Child {
    let drive = home.join("warpine/drive_c");
    Command::new(warpine()).arg(drive.join("API_ABUSE.EXE")).args(args).current_dir(&drive)
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .env("WARPINE_HEADLESS", "1").envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("run warpine")
}

/// Its output, its errors and its exit code; ended after [`RUN`].
fn end_of(mut child: std::process::Child) -> (String, String, i32) {
    let (out, err) = (read_while_it_runs(child.stdout.take()), read_while_it_runs(child.stderr.take()));
    let started = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().expect("wait for warpine") { break status.code().unwrap_or(-1); }
        if started.elapsed() > RUN {
            child.kill().ok();
            child.wait().ok();
            break -1;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    (out.join().unwrap(), err.join().unwrap(), code)
}

/// The last lines of a long output.
fn end_part(text: &str) -> String {
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

/// Run the program for `width` with `args`, beside a witness, and hold it
/// to ADR-0244's rule 4. Its last line, with what it did.
fn abuse(width: &str, args: &[&str]) -> Option<String> {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make || !compiler_available("gcc") { return None; }
    let what = format!("api_abuse ({width}) {}", args.join(" "));
    let home = tempfile::tempdir().expect("tempdir");
    let drive = home.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive).expect("drive C");
    std::fs::copy(built(width), drive.join("API_ABUSE.EXE")).expect("copy the program");

    let mut witness = start(home.path(), &["witness", &RUN.as_millis().to_string()]);
    let mut ready = String::new();
    let mut lines = std::io::BufReader::new(witness.stdout.take().expect("the witness's output"));
    lines.read_line(&mut ready).expect("the witness's first line");
    let (out, err, code) = end_of(start(home.path(), args));
    std::fs::write(drive.join("WITNESS.END"), "").expect("end the witness");
    let mut seen = String::new();
    std::io::Read::read_to_string(&mut lines, &mut seen).expect("the witness's output");
    let witness_err = read_while_it_runs(witness.stderr.take()).join().unwrap();
    let witness_code = witness.wait().expect("wait for the witness").code();

    let last = || std::fs::read_to_string(drive.join("ABUSE.LOG")).unwrap_or_default();
    let failed = |t: &str| ["panicked", "internal error", "invariant"].iter().any(|w| t.contains(w));
    // (The program writes to the screen too, before its own lines.)
    let done = out.lines().rev().find(|l| l.contains("api_abuse: ") && l.contains(" done, "));
    assert!(code == 0 && done.is_some() && !out.contains("FAIL") && !failed(&err),
            "{what}: exit {code}\n{}\n{}\nits last calls:\n{}", end_part(&out), end_part(&err), last());
    assert!(ready.contains("ready") && witness_code == Some(0) && seen.contains(", 0 wrong") && !failed(&witness_err),
            "{what}: the witness, exit {witness_code:?}:\n{ready}{}\n{}", end_part(&seen), end_part(&witness_err));

    let ended = Instant::now();
    loop {
        let left = session_processes(home.path(), None);
        if left.is_empty() { break; }
        if ended.elapsed() > SESSION_END {
            let which: Vec<_> = left.iter().map(|p| std::fs::read_to_string(format!("/proc/{p}/cmdline")).unwrap_or_default().replace('\0', " ")).collect();
            end_session(home.path());
            panic!("{what}: still running: {which:#?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let left: Vec<_> = std::fs::read_dir(home.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !LEFT.contains(&n.as_str())).collect();
    assert!(left.is_empty(), "{what}: left in the session's folder: {left:?}");
    done.map(str::to_owned)
}

/// `count` of the line's "N calls", "N succeed" ...
fn count(line: &str, of: &str) -> usize {
    line.split(", ").find_map(|p| p.trim().strip_suffix(of)?.trim().parse().ok()).unwrap_or(0)
}

/// Each call by itself, right first and then with each argument wrong in
/// each way. Enough are right that their work is tested, not their refusal
/// alone.
fn one_by_one(width: &str) {
    let Some(done) = abuse(width, &["single"]) else { return };
    assert!(count(&done, "calls") > 10_000 && count(&done, "succeed") > 5_000, "{done}");
}

/// With the seed of this kind that never changes, and `ABUSE_SEEDS` new ones.
fn with_seeds(width: &str, mode: &str, steps: &str) {
    let new = std::env::var("ABUSE_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    for seed in std::iter::once(1).chain((0..new).map(|i| now + i)) {
        println!("api_abuse ({width}) {mode} {seed} {steps}");
        abuse(width, &[mode, &seed.to_string(), steps]);
    }
}

tests! {
    each_call_one_by_one_lx: one_by_one("lx");
    each_call_one_by_one_we: one_by_one("we");
    in_a_random_order_lx: with_seeds("lx", "random", "4000");
    in_a_random_order_we: with_seeds("we", "random", "4000");
    from_four_threads_lx: with_seeds("lx", "threads", "6000");
    from_four_threads_we: with_seeds("we", "threads", "6000");
    with_the_tables_full_lx: with_seeds("lx", "full", "1500");
    with_the_tables_full_we: with_seeds("we", "full", "1500");
    killed_at_any_moment_lx: with_seeds("lx", "killed", "8");
    killed_at_any_moment_we: with_seeds("we", "killed", "8");
}

/// The seeds that found a bug, again.
#[test]
fn the_seeds_that_found_bugs() {
    for line in FOUND.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()) {
        let [width, mode, seed, steps] = line.split_whitespace().collect::<Vec<_>>()[..] else { panic!("abuse_seeds.txt: {line}") };
        abuse(width, &[mode, seed, steps]);
    }
}
