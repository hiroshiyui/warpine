// SPDX-License-Identifier: GPL-3.0-or-later
//! The calls under abuse (ADR-0244): `samples/api_abuse` makes every stable
//! call with wrong pointers, sizes, handles and in a wrong order, from
//! several threads, with the tables full, and killed at any moment. After
//! each run Warpine has not failed, nothing is left of the program, and
//! another program of the session has seen none of it.
//!
//! The runs here have seeds that never change. `ABUSE_SEEDS=N` adds N new
//! ones of each kind and a long run that looks at the memory (the weekly
//! run, `ci/run.sh abuse`); one that finds a bug is named in its failure and
//! goes into `tests/abuse_seeds.txt`.

use super::*;
use std::sync::OnceLock;

/// Runs whose seeds found a bug.
const FOUND: &str = include_str!("../abuse_seeds.txt");

/// How long a run may take, and how long what serves its session: a minute
/// and a half for the longest here, and past five with three others on a
/// slow machine of the CI.
const RUN: Duration = Duration::from_secs(900);
/// How long the witness may take to begin, and to end when it is told.
const WITNESS_ANSWERS: Duration = Duration::from_secs(60);
const SESSION_END: Duration = Duration::from_secs(60);

/// The memory of its own a program under abuse may come to, and what a long
/// run may add to it (MB): the program loses some of what it makes, as when
/// a handle is written to a wrong place.
const MOST_MEMORY: u64 = 1024;
const MOST_GROWTH: u64 = 100;
/// How often a run's memory is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// What an ended session leaves in its folder: the drives, the empty
/// folders packages' grants and keys go to, and the desktop server's log.
const LEFT: [&str; 4] = ["warpine", "warpine-package-grants", "warpine-package-keys", DESKTOP_LOG];

/// What the session's desktop server says, in its folder.
const DESKTOP_LOG: &str = "desktop.log";

/// The parts of Warpine whose calls are made together, and how much of each
/// mode with the seeds that never change.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Base, Console, Sockets, Pm,
    /// PM's messages, each to the windows that take it. (Calls in any
    /// order have them among PM's.)
    Messages,
}

/// The parts calls in any order are of.
const PARTS: [Part; 4] = [Part::Base, Part::Console, Part::Sockets, Part::Pm];

impl Part {
    /// Its word for the program.
    fn name(self) -> &'static str {
        match self { Part::Base => "BASE", Part::Console => "CONSOLE", Part::Sockets => "SOCKETS", Part::Pm => "PM", Part::Messages => "MESSAGES" }
    }
    /// Its program for `width`: the Presentation Manager's calls have one
    /// of their own, as a program that imports them has no text screen.
    fn program(self, width: &str) -> &'static str {
        match (matches!(self, Part::Pm | Part::Messages), width) {
            (false, "lx") => "api_abuse.exe",
            (false, _) => "api_abuse_we.exe",
            (true, "lx") => "api_abuse_pm.exe",
            (true, _) => "api_abuse_pm_we.exe",
        }
    }
    fn of(name: &str) -> Part {
        *PARTS.iter().find(|p| p.name() == name).unwrap_or_else(|| panic!("no part {name}"))
    }
}

/// Descriptors a program's process may have, so that `full` uses them up.
const DESCRIPTORS: &str = "1024";

/// Runs its arguments with a network of their own, which has the loopback
/// alone: nothing the calls send leaves it.
const OWN_NETWORK: &str = r#"
import fcntl, os, socket, struct, sys
SIOCSIFFLAGS, IFF_UP = 0x8914, 1
fcntl.ioctl(socket.socket(socket.AF_INET, socket.SOCK_DGRAM), SIOCSIFFLAGS, struct.pack("16sh14x", b"lo", IFF_UP))
os.execvp(sys.argv[1], sys.argv[1:])
"#;
const UNSHARE: [&str; 8] = ["unshare", "--user", "--net", "--map-current-user", "--keep-caps", "python3", "-I", "-c"];

/// Whether this host can give a program a network of its own.
fn own_network() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| {
        let out = Command::new(UNSHARE[0]).args(&UNSHARE[1..]).args([OWN_NETWORK, "true"]).output();
        let can = out.as_ref().is_ok_and(|o| o.status.success());
        assert!(can || std::env::var_os("WARPINE_REQUIRE_NAMESPACES").is_none(), "no network of its own here, and it is required: {out:?}");
        if !can { eprintln!("skipping the sockets' calls: no network of its own here"); }
        can
    })
}

/// The folder with the programs for `width` (`lx`, `we`), built once.
fn built(width: &str) -> PathBuf {
    static LX: OnceLock<PathBuf> = OnceLock::new();
    static WE: OnceLock<PathBuf> = OnceLock::new();
    let once = if width == "lx" { &LX } else { &WE };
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
        folder
    }).clone()
}

/// A program of the test's session at `home`, its working folder drive C's
/// root: the console's calls in a text window, the sockets' with a network
/// of their own, PM's on a desktop nobody sees.
fn start(home: &Path, part: Part, args: &[&str]) -> std::process::Child {
    let drive = home.join("warpine/drive_c");
    let mut command = Command::new("prlimit");
    command.arg(format!("--nofile={DESCRIPTORS}"));
    if part == Part::Sockets { command.args(UNSHARE).arg(OWN_NETWORK); }
    match part {
        Part::Console => command.env("WARPINE_VIO", "window").env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy"),
        Part::Pm | Part::Messages => command.env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy"),
        _ => command.env("WARPINE_HEADLESS", "1"),
    };
    command.arg(warpine()).arg(drive.join("API_ABUSE.EXE")).args(args).current_dir(&drive)
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home)
        .env("WARPINE_DESKTOP_LOG", home.join(DESKTOP_LOG))
        .envs(PINNED_ENV.iter().copied()).env("RUST_LOG", "error")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("run warpine")
}

/// Process `pid`'s memory that no file holds, in MB.
fn own_memory(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kb: u64 = status.lines().find_map(|l| l.strip_prefix("RssAnon:"))?.split_whitespace().next()?.parse().ok()?;
    Some(kb / 1024)
}

/// Its output, its errors, its exit code and its memory over time; ended
/// after [`RUN`].
fn end_of(mut child: std::process::Child) -> (String, String, i32, Vec<u64>) {
    let mut memory = Vec::new();
    let (out, err) = (read_while_it_runs(child.stdout.take()), read_while_it_runs(child.stderr.take()));
    let started = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().expect("wait for warpine") { break status.code().unwrap_or(-1); }
        if started.elapsed() > RUN {
            child.kill().ok();
            child.wait().ok();
            break -1;
        }
        if started.elapsed() >= LOOK_EVERY * memory.len() as u32 { memory.extend(own_memory(child.id())); }
        std::thread::sleep(Duration::from_millis(20));
    };
    (out.join().unwrap(), err.join().unwrap(), code, memory)
}

/// The last lines of a long output.
fn end_part(text: &str) -> String {
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

/// How a run ends.
#[derive(Clone, Copy)]
enum End {
    /// It says that it is done.
    Itself,
    /// The host kills it, this often, after a time that depends on the
    /// number (`SIGKILL`: nothing of Warpine's can clean up).
    Killed(u64, u32),
}

/// Run the program for `width` with `args`, beside a witness, and hold it
/// to ADR-0244's rule 4. Its last line, with what it did, and its memory
/// over time.
fn abuse(width: &str, part: Part, args: &[&str], end: End) -> Option<(String, Vec<u64>)> {
    let has_make = Command::new("make").arg("--version").output().is_ok_and(|o| o.status.success());
    if !kvm_available() || !has_make || !compiler_available("gcc") || (part == Part::Sockets && !own_network()) { return None; }
    // As `abuse_seeds.txt` names it.
    let what = match end {
        End::Itself => format!("api_abuse: {width} {}", args.join(" ")),
        End::Killed(seed, times) => format!("api_abuse: {width} {BY_THE_HOST} {seed} {times} {}", part.name()),
    };
    let home = tempfile::tempdir().expect("tempdir");
    let drive = home.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive).expect("drive C");
    std::fs::copy(built(width).join(part.program(width)), drive.join("API_ABUSE.EXE")).expect("copy the program");

    let mut witness = start(home.path(), Part::Base, &["witness", &RUN.as_millis().to_string()]);
    let mut lines = std::io::BufReader::new(witness.stdout.take().expect("the witness's output"));
    let (first, ready) = std::sync::mpsc::channel();
    let seen = std::thread::spawn(move || {
        let (mut line, mut rest) = (String::new(), String::new());
        lines.read_line(&mut line).expect("the witness's first line");
        first.send(line).ok();
        std::io::Read::read_to_string(&mut lines, &mut rest).expect("the witness's output");
        rest
    });
    let witness_err = read_while_it_runs(witness.stderr.take());
    let ready = ready.recv_timeout(WITNESS_ANSWERS).unwrap_or_default();
    let run = || {
        let (_, err, code, memory) = end_of(start(home.path(), part, args));
        // (What it says goes to a file too: in a window nobody sees it.)
        (std::fs::read(drive.join("ABUSE.OUT")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(), err, code, memory)
    };
    let (out, err, code, memory) = match end {
        End::Itself => run(),
        End::Killed(seed, times) => killed_by_the_host(home.path(), part, args, seed, times),
    };
    std::fs::write(drive.join("WITNESS.END"), "").expect("end the witness");
    // One that waits for something the program left held fails, not the test's time.
    let asked = Instant::now();
    let witness_code = loop {
        if let Some(status) = witness.try_wait().expect("wait for the witness") { break status.code(); }
        if asked.elapsed() > WITNESS_ANSWERS {
            witness.kill().expect("end the witness");
            witness.wait().expect("wait for the witness");
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (seen, witness_err) = (seen.join().unwrap(), witness_err.join().unwrap());

    // (A program ended in the middle of a line leaves any bytes there.)
    let last = || std::fs::read(drive.join("ABUSE.LOG")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    // (`herror` writes the resolver's own "internal error", `NETDB_INTERNAL`.)
    let failed = |t: &str| ["panicked", "internal error", "invariant"].iter().any(|w| t.replace("Resolver internal error", "").contains(w));
    let done = out.lines().rev().find(|l| l.contains("api_abuse: ") && l.contains(" done, "));
    assert!(code == 0 && done.is_some() && !out.contains("FAIL") && !failed(&err),
            "{what}: exit {code}\n{}\n{}\nits last calls:\n{}", end_part(&out), end_part(&err), last());
    assert!(ready.contains("ready") && witness_code == Some(0) && seen.contains(", 0 wrong") && !failed(&witness_err),
            "{what}: the witness, exit {witness_code:?}:\n{ready}{}\n{}", end_part(&seen), end_part(&witness_err));

    assert!(memory.iter().all(|&mb| mb < MOST_MEMORY), "{what}: its memory in MB: {memory:?}\nits last calls:\n{}", last());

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
        .filter(|n| !LEFT.contains(&n.as_str()) && !is_the_logins_empty_services_folder(&home.path().join(n))).collect();
    let inside: Vec<_> = left.iter().map(|f| (f, std::fs::read_dir(home.path().join(f)).into_iter().flatten().flatten().map(|e| e.file_name()).collect::<Vec<_>>())).collect();
    assert!(left.is_empty(), "{what}: left in the session's folder: {inside:?}");
    let desktop = std::fs::read(home.path().join(DESKTOP_LOG)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    assert!(!failed(&desktop), "{what}: the desktop server:\n{}\nits last calls:\n{}", end_part(&desktop), last());
    done.map(|d| (d.to_owned(), memory))
}

/// `args` begun `times` times and killed by the host; after each, the
/// program can make everything it had by name again. What was said to
/// standard error, and 0 as the exit code, with a line that says so.
fn killed_by_the_host(home: &Path, part: Part, args: &[&str], seed: u64, times: u32) -> (String, String, i32, Vec<u64>) {
    let mut errors = String::new();
    for i in 0..times {
        let mut child = start(home, part, args);
        let err = read_while_it_runs(child.stderr.take());
        let out = read_while_it_runs(child.stdout.take());
        // Knuth's multiplier: times that look like chance, 100 to 1100 ms.
        let ms = 100 + (seed + u64::from(i)).wrapping_mul(2_654_435_761) % (1 << 32) % 1000;
        std::thread::sleep(Duration::from_millis(ms));
        child.kill().expect("kill the program");
        let status = child.wait().expect("wait for the killed program");
        errors += &err.join().unwrap();
        out.join().unwrap();
        if let Some(code) = status.code() { return (format!("ended by itself before {ms} ms"), errors, code.max(1), Vec::new()); }
        let (_, err, code, _) = end_of(start(home, part, &["setup"]));
        errors += &err;
        if code != 0 { return (format!("killed after {ms} ms, it left its names"), errors, code, Vec::new()); }
    }
    (format!("api_abuse: killed by the host done, {times} rounds"), errors, 0, Vec::new())
}

/// `count` of the line's "N calls", "N succeed" ...
fn count(line: &str, of: &str) -> usize {
    line.split(", ").find_map(|p| p.trim().strip_suffix(of)?.trim().parse().ok()).unwrap_or(0)
}

/// Each call by itself, right first and then with each argument wrong in
/// each way. Enough are right that their work is tested, not their refusal
/// alone.
fn one_by_one(width: &str, parts: &[(Part, usize, usize)]) {
    for &(part, calls, succeed) in parts {
        let Some((done, _)) = abuse(width, part, &["single", part.name()], End::Itself) else { continue };
        assert!(count(&done, "calls") > calls && count(&done, "succeed") > succeed, "{}: {done}", part.name());
    }
}

/// The fewest calls of each part, and the fewest of them that succeed.
const CALLS: [(Part, usize, usize); 4] = [(Part::Base, 10_000, 5_000), (Part::Console, 4_000, 1_700), (Part::Sockets, 1_800, 900), (Part::Pm, 4_000, 1_000)];
const MESSAGES: [(Part, usize, usize); 1] = [(Part::Messages, 30_000, 4_000)];

/// How many new seeds of each kind `ABUSE_SEEDS` asks for.
fn new_seeds() -> u64 { std::env::var("ABUSE_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(0) }

fn a_new_seed() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() }

/// In the weekly run: calls in a random order for minutes, whose memory
/// does not grow. That of the last quarter against the second's, as the
/// first fills the tables.
fn for_long(width: &str) {
    if new_seeds() == 0 { return; }
    let seed = a_new_seed().to_string();
    for (part, steps) in [(Part::Base, "60000"), (Part::Console, "60000"), (Part::Sockets, "20000"), (Part::Pm, "12000")] {
        let Some((_, memory)) = abuse(width, part, &["random", &seed, steps, part.name()], End::Itself) else { continue };
        let quarter = memory.len() / 4;
        let most = |n: usize| memory[n * quarter..(n + 1) * quarter].iter().max().copied().unwrap_or(0);
        println!("{width} {} seed {seed}: {} MB, then {} MB", part.name(), most(1), most(3));
        assert!(most(3) <= most(1) + MOST_GROWTH, "api_abuse ({width}) {} seed {seed}: its memory grows: {memory:?}", part.name());
    }
}

/// One run, as a line of `abuse_seeds.txt` names it.
fn one_seed(width: &str, mode: &str, seed: &str, steps: &str, part: Part) {
    if mode == BY_THE_HOST {
        let number = |t: &str| t.parse().unwrap_or_else(|_| panic!("a number: {t}"));
        abuse(width, part, &["random", seed, "100000000", part.name()], End::Killed(number(seed), number(steps) as u32));
    } else {
        abuse(width, part, &[mode, seed, steps, part.name()], End::Itself);
    }
}

/// With the seed of this kind that never changes, and `ABUSE_SEEDS` new
/// ones: the base's calls in `steps`, the others' in fewer.
fn with_seeds(width: &str, mode: &str, steps: u32) {
    let (new, now) = (new_seeds(), a_new_seed());
    for seed in std::iter::once(1).chain((0..new).map(|i| now + i)) {
        for part in PARTS {
            let steps = if part == Part::Base { steps } else { steps.div_ceil(3) };
            let (word, number) = (seed.to_string(), steps.to_string());
            println!("{width} {mode} {seed} {steps} {}", part.name());
            one_seed(width, mode, &word, &number, part);
        }
    }
}

/// The mode that is not the program's: the host ends it.
const BY_THE_HOST: &str = "sigkill";

tests! {
    each_call_one_by_one_lx: one_by_one("lx", &CALLS);
    each_call_one_by_one_we: one_by_one("we", &CALLS);
    each_message_one_by_one_lx: one_by_one("lx", &MESSAGES);
    each_message_one_by_one_we: one_by_one("we", &MESSAGES);
    in_a_random_order_lx: with_seeds("lx", "random", 4000);
    in_a_random_order_we: with_seeds("we", "random", 4000);
    from_four_threads_lx: with_seeds("lx", "threads", 6000);
    from_four_threads_we: with_seeds("we", "threads", 6000);
    with_the_tables_full_lx: with_seeds("lx", "full", 1500);
    with_the_tables_full_we: with_seeds("we", "full", 1500);
    killed_at_any_moment_lx: with_seeds("lx", "killed", 8);
    killed_at_any_moment_we: with_seeds("we", "killed", 8);
    killed_by_the_host_lx: with_seeds("lx", BY_THE_HOST, 6);
    killed_by_the_host_we: with_seeds("we", BY_THE_HOST, 6);
    for_long_with_level_memory_lx: for_long("lx");
    for_long_with_level_memory_we: for_long("we");
}

/// The seeds that found a bug, again.
#[test]
fn the_seeds_that_found_bugs() {
    for line in FOUND.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()) {
        let [width, mode, seed, steps, part] = line.split_whitespace().collect::<Vec<_>>()[..] else { panic!("abuse_seeds.txt: {line}") };
        one_seed(width, mode, seed, steps, Part::of(part));
    }
}

/// Every message that Warpine has (`targets/pm_messages.toml`) is in the
/// program's table, but the names that are only a range's ends and the
/// first number of a program's own.
#[test]
fn every_message_is_abused() {
    const NOT_THERE: [&str; 3] = ["WM_DDE_FIRST", "WM_DDE_LAST", "WM_USER"];
    const PREFIXES: [&str; 18] = ["WM_", "BM_", "SM_", "EM_", "LM_", "CBM_", "MM_", "MLM_", "SBM_", "SPBM_", "CM_", "BKM_", "SLM_", "CSM_", "VM_", "TBM_", "DM_", "HM_"];
    let table = include_str!("../../samples/api_abuse/messages.inc");
    let sent: std::collections::HashSet<&str> = table.split("M(").skip(1).filter_map(|row| row.split(", ").nth(1)).collect();
    let mut missing = Vec::new();
    for line in include_str!("../../targets/pm_messages.toml").lines() {
        let Some((names, fate)) = line.split_once(" = \"").filter(|(n, _)| !n.starts_with('#')) else { continue };
        if fate.starts_with("missing") || fate.starts_with("never:") { continue; }
        missing.extend(names.trim_matches(['[', ']']).split(", ")
            .filter(|n| PREFIXES.iter().any(|p| n.starts_with(p)) && !sent.contains(n) && !NOT_THERE.contains(n)));
    }
    assert!(missing.is_empty(), "not in samples/api_abuse/messages.inc: {missing:?}");
}
