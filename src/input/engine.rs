// SPDX-License-Identifier: GPL-3.0-or-later

//! What an engine is and how it runs (ADR-0215 stage 3): the DLL or the
//! package an engine's name stands for, the command that starts it, and the
//! mark its process carries.
//!
//! An engine is a WE DLL that exports [`EXPORT`]. It is loaded by a process
//! of its own, which runs nothing else (`Loader::load_library_program`),
//! and by no program: it would see the program's memory, and end with it.
//!
//! An engine reads what is typed, so its package gets nothing that could
//! take it further: no grants, no bus, no windows, no programs of its own,
//! no folder another program can read, and a session of its own, whose pipes, queues and shared memory no other
//! program has. The mark comes from the launcher through the host's
//! environment, which no guest writes, so nothing else starts an engine's
//! package, and the launcher starts nothing else as one.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;


/// Set in an engine's process by the launcher: [`MARK_PROGRAM`] or
/// [`MARK_PACKAGE`]. It is one of a process's own variables
/// (`bus::launcher::PROCESS_ENV`), so no other program gets it, and the
/// package starter passes it on.
pub const MARK_ENV: &str = "WARPINE_AS_ENGINE";
const MARK_PROGRAM: &str = "program";
const MARK_PACKAGE: &str = "package";

/// What an engine exports: `APIRET WrpImeEngine(VOID)`, which answers
/// Warpine's requests until they end. The process ends with its result.
pub const EXPORT: &str = "WrpImeEngine";

/// Whether this process is an engine.
pub fn running() -> bool { std::env::var_os(MARK_ENV).is_some() }

/// Whether this process is an engine's package.
pub fn packaged() -> bool { std::env::var_os(MARK_ENV).is_some_and(|m| m == MARK_PACKAGE) }

/// Whether this process takes a session of its own whatever session it was
/// started in: an engine's package, but for the process inside its
/// namespaces, which is in the session its anchor made. It was started in
/// the desktop's, where the package starter is (ADR-0200): the desktop, and
/// so the launcher, may be confined.
pub fn own_session() -> bool {
    packaged() && !crate::namespace::inside()
}

/// Why an engine's process does not load a file, if it does not: an engine
/// is a WE DLL without windows.
pub fn refusal(we: bool, library: bool, windows: bool) -> Option<&'static str> {
    match (we && library, windows) {
        (false, _) => Some("an input method engine is a WE DLL"),
        (true, true) => Some("an input method engine has no windows: Warpine draws for it"),
        (true, false) => None,
    }
}

/// Why this process does not start a package, if it does not: `declared`
/// says that its manifest declares an engine, `marked` that the launcher
/// asks for one.
pub fn package_refusal(declared: bool, marked: bool) -> Option<&'static str> {
    match (declared, marked) {
        (true, false) => Some("an input method engine, which the desktop starts when it is chosen (warpine --settings set input.engine ID)"),
        (false, true) => Some("no input method engine"),
        _ => None,
    }
}

/// The host file of the engine `name`: a path (with a `/`: a file that lies
/// where the desktop happens to be started is never taken for an ID), for an
/// engine being written, else the ID of a package in `C:\WARPINE\APPS` that
/// declares one.
pub fn file_of(name: &OsStr) -> Result<PathBuf, String> {
    let path = Path::new(name);
    let shown = path.display();
    if name.as_encoded_bytes().contains(&b'/') {
        return if path.is_file() { Ok(path.to_path_buf()) } else { Err(format!("{shown}: no such file")) };
    }
    match name.to_str().filter(|id| crate::wap::manifest::check_id(id).is_ok()) {
        None => Err(format!("{shown}: neither a path nor a package's ID")),
        Some(id) => match crate::installed_package(id) {
            None => Err(format!("{shown}: no package of this ID in C:\\WARPINE\\APPS")),
            Some((_, manifest, _)) if manifest.engine.is_none() => Err(format!("{shown}: this package is no input method engine")),
            Some((file, ..)) => Ok(file),
        },
    }
}

/// `warpine` for the engine in host file `engine`, its standard streams
/// still to be given. A package takes a session of its own ([`own_session`]);
/// a program, which only whoever writes it names, stays in `session`.
pub fn command(exe: &Path, session: &Path, engine: &Path) -> Command {
    let mut cmd = crate::bus::launcher::session_command(exe, session);
    cmd.arg(crate::settings::start::END_OF_OPTIONS).arg(engine)
        .env(MARK_ENV, if crate::is_package(engine) { MARK_PACKAGE } else { MARK_PROGRAM })
        // Its launcher may be, and then the package starter is asked.
        .env(crate::namespace::STARTED_CONFINED_ENV, "1")
        // It starts no program: it has the last level.
        .env(crate::loader::inherit::DEPTH_ENV, crate::loader::inherit::MAX_PROCESS_DEPTH.to_string());
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_is_a_we_dll_without_windows_that_only_the_launcher_starts() {
        assert!(refusal(true, true, false).is_none() && refusal(true, true, true).is_some());
        assert!(refusal(true, false, false).is_some() && refusal(false, true, false).is_some());
        assert!(package_refusal(true, true).is_none() && package_refusal(false, false).is_none());
        assert!(package_refusal(true, false).is_some() && package_refusal(false, true).is_some());
    }

    #[test]
    fn the_mark_says_whether_an_engine_is_a_package() {
        let env = |engine: &str| {
            let cmd = command(Path::new("/warpine"), Path::new("/run/s"), Path::new(engine));
            let args: Vec<_> = cmd.get_args().map(OsStr::to_os_string).collect();
            assert_eq!(args, ["--", engine]);
            let get = |name: &str| cmd.get_envs().find(|(n, _)| *n == name).and_then(|(_, v)| v).map(OsStr::to_os_string);
            assert_eq!(get(crate::loader::npipe::PIPE_DIR_ENV), Some("/run/s".into()), "where the package starter is found");
            assert_eq!(get(crate::loader::inherit::DEPTH_ENV), Some(crate::loader::inherit::MAX_PROCESS_DEPTH.to_string().into()));
            get(MARK_ENV)
        };
        assert_eq!((env("/x/e.wap"), env("/x/e.dll")), (Some(MARK_PACKAGE.into()), Some(MARK_PROGRAM.into())));
        assert!(crate::package_starter::passed_on_vars().contains(&MARK_ENV));
    }

    #[test]
    fn a_name_that_is_no_engine_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("e.dll");
        assert!(file_of(file.as_os_str()).unwrap_err().contains("no such file"));
        std::fs::write(&file, "").unwrap();
        assert_eq!(file_of(file.as_os_str()), Ok(file));
        // Cargo runs the tests in the repository's folder.
        assert!(Path::new("Cargo.toml").is_file() && file_of(OsStr::new("Cargo.toml")).is_err(), "a file is named by its path");
        assert!(file_of(OsStr::new("org.example.nobody-has-this")).unwrap_err().contains("no package of this ID"));
    }
}
