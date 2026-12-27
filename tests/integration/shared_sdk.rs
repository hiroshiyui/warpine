// SPDX-License-Identifier: GPL-3.0-or-later
//! The C SDK built once for all the tests, for each compiler. A test that
//! built it for itself spent 11 s on it and less than one on its program.
//!
//! The build's folder, in cargo's `target/tmp`, is named after everything
//! that goes into it, so a later run finds it again, and one with a changed
//! source, tool or compiler does not. No sample's makefile builds in it:
//! [`READY`] takes `sdk/os2.mk`'s rules for the SDK away, and what is
//! missing there fails the make. `os2_mk_builds_each_part_of_the_sdk` tests
//! those rules.

use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// For the make that is given [`build`]: use the SDK as it is.
pub(super) const READY: &str = "OS2_SDK_READY=1";

/// All of `sdk/Makefile` but libc++'s parts, which few tests need.
const GOALS: [&str; 8] = ["all", "we", "we-wps", "we-wps-checked", "we-somir", "we-wps-dll", "we-somir-dll", "checked"];

/// The tools that make a part of it.
const TOOLS: [&str; 3] = [env!("CARGO_BIN_EXE_lx_link"), env!("CARGO_BIN_EXE_somidl"), env!("CARGO_BIN_EXE_os2rc")];

/// Written last into a whole build.
const WHOLE: &str = "whole";
/// How long to wait before looking again whether a build is there.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(20);

/// A build, held by its shared lock for as long as this process runs.
struct Sdk {
    folder: PathBuf,
    _in_use: File,
}

/// The SDK built by `compiler` (`gcc` or `clang`), for a file of it.
pub(super) fn folder(compiler: &str) -> &'static Path {
    static GCC: OnceLock<Sdk> = OnceLock::new();
    static CLANG: OnceLock<Sdk> = OnceLock::new();
    let sdk = match compiler {
        "gcc" => &GCC,
        "clang" => &CLANG,
        _ => panic!("no SDK is built by {compiler}"),
    };
    &sdk.get_or_init(|| find_or_build(compiler)).folder
}

/// The variable that names the SDK's build to a make, [`READY`] beside it.
pub(super) fn build(compiler: &str) -> String {
    format!("OS2_BUILD={}", folder(compiler).display())
}

fn find_or_build(compiler: &str) -> Sdk {
    let all = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let prefix = format!("sdk-{compiler}-");
    let folder = all.join(format!("{prefix}{:016x}", what_goes_in(compiler)));
    std::fs::create_dir_all(all).expect("cargo's folder for tests");
    let lock = File::options().create(true).truncate(false).write(true).open(folder.with_extension("lock")).expect("the SDK's lock");
    // Another process (a second `cargo test`) may be building it, or using
    // it. The lock is held shared for as long as a process runs, so nobody
    // waits for it alone: two processes waiting for each other's compiler's
    // would never end. Waiting to share it ends with the build it waits for.
    loop {
        lock.lock_shared().expect("share the SDK");
        if folder.join(WHOLE).exists() { return Sdk { folder, _in_use: lock }; }
        lock.unlock().expect("give the SDK's lock back");
        if lock.try_lock().is_err() {
            // Somebody builds it, or looks as this process did.
            std::thread::sleep(LOOK_AGAIN);
            continue;
        }
        let _ = std::fs::remove_dir_all(&folder);
        remove_unused(all, &prefix);
        let jobs = std::thread::available_parallelism().map_or(1, usize::from);
        let out = Command::new("make").args(["-s", "-C", "sdk", &format!("-j{jobs}"), &format!("CC={compiler}")])
            .arg(format!("OS2_BUILD={}", folder.display()))
            .args([format!("LX_LINK={}", TOOLS[0]), format!("SOMIDL={}", TOOLS[1]), format!("OS2_RC={}", TOOLS[2])]).args(GOALS)
            .output().expect("run make");
        assert!(out.status.success(), "make -C sdk ({compiler}):\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        std::fs::write(folder.join(WHOLE), "").unwrap();
        lock.unlock().expect("give the SDK's lock back");
    }
}

/// The builds of before whose sources are no more, unless a process uses
/// them: each is 10 MB or so, and every change of the SDK makes one.
fn remove_unused(all: &Path, prefix: &str) {
    for entry in std::fs::read_dir(all).into_iter().flatten().flatten() {
        let path = entry.path();
        if !entry.file_name().to_string_lossy().starts_with(prefix) || !path.is_dir() { continue; }
        let Ok(lock) = File::options().write(true).open(path.with_extension("lock")) else { continue };
        if lock.try_lock().is_ok() { let _ = std::fs::remove_dir_all(&path); }
    }
}

/// A number for the SDK's sources, the tools and the compiler.
fn what_goes_in(compiler: &str) -> u64 {
    let mut h = DefaultHasher::new();
    GOALS.hash(&mut h);
    for program in [compiler, if compiler == "gcc" { "g++" } else { "clang++" }] {
        Command::new(program).arg("--version").output().map(|o| o.stdout).unwrap_or_default().hash(&mut h);
    }
    let mut files: Vec<PathBuf> = TOOLS.iter().map(PathBuf::from).collect();
    sources(Path::new("sdk"), &mut files);
    for file in files {
        file.hash(&mut h);
        std::fs::read(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display())).hash(&mut h);
    }
    h.finish()
}

/// Every file below `folder` in order, but `sdk/build`'s.
fn sources(folder: &Path, files: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder).expect("the SDK's sources").map(|e| e.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path == Path::new("sdk/build") { continue; }
        if path.is_dir() { sources(&path, files); } else { files.push(path); }
    }
}
