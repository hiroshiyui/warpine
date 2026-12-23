// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine's first step: what the settings file (ADR-0225) gives becomes
//! the environment variables that every reader of a setting, every child
//! process and every server of the session looks at. The environment of a
//! running process must not be changed (`std::env::set_var` is forbidden
//! here), so a process that lacks some runs itself again with them, once,
//! before any thread starts; the GPU drivers' switches
//! (`sandbox::missing_shader_switches`) come in the same run.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;

use super::Settings;
use super::table;

/// The environment, as [`std::env::var_os`] reads it.
type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;
/// Variables to set, or with `None` to take away.
type Changes = Vec<(&'static str, Option<OsString>)>;

/// Whether `word` asks Warpine for something other than running a program
/// (`--settings`, `--desktop-server`, ...): a command reads what it needs
/// itself.
fn is_command(word: &OsStr) -> bool {
    word.as_encoded_bytes().starts_with(b"--") && word != "--" && word != "--gdb"
}

/// The variables `settings` gives and the environment lacks: a variable
/// that is set wins over the file.
fn from_file(settings: &Settings, env: Env) -> Changes {
    table::SETTINGS.iter().filter_map(|s| Some((s, settings.values.get(s.key)?)))
        .flat_map(|(s, value)| s.to_variables(value))
        .filter(|(name, value)| value.is_some() && env(name).is_none())
        .map(|(name, value)| (name, value.map(OsString::from))).collect()
}

/// Run this process again with the variables it lacks, if any. A failed
/// `exec` leaves it as it was, without the file's settings, and says so.
pub fn take_settings() {
    let env = |n: &str| std::env::var_os(n);
    let args: Vec<OsString> = std::env::args_os().collect();
    let mut changes = Changes::new();
    if args.get(1).is_some_and(|a| !is_command(a)) && !crate::namespace::inside() {
        // A bad file is told once the log is there (`settings::current`).
        if let Ok(settings) = super::find() { changes = from_file(&settings, &env); }
    }
    let told = !changes.is_empty();
    let sandbox = env(crate::sandbox::SANDBOX_ENV);
    changes.extend(crate::sandbox::missing_shader_switches(sandbox.as_deref(), &|n| env(n).is_some())
        .into_iter().map(|(n, v)| (n, Some(v.into()))));
    if changes.is_empty() { return; }
    let e = run_again(&args, changes);
    if told { eprintln!("warpine: the settings file is not used: {e}"); }
}

/// This program in place of itself, with `args` and `changes`; returns
/// only why it could not.
fn run_again(args: &[OsString], changes: Changes) -> std::io::Error {
    let exe = match std::env::current_exe() { Ok(e) => e, Err(e) => return e };
    let mut cmd = std::process::Command::new(exe);
    if let Some((arg0, rest)) = args.split_first() { cmd.arg0(arg0).args(rest); }
    for (name, value) in changes {
        match value { Some(v) => cmd.env(name, v), None => cmd.env_remove(name) };
    }
    cmd.exec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_fills_what_the_environment_lacks() {
        let s = super::super::file::parse("[desktop]\nsize = \"800x600\"\nscale = 1.5\nshared = false\n\
                                           [sound]\nenabled = false\n[fonts]\ndirectories = [\"/a\", \"/b\"]\n").unwrap();
        let env = |n: &str| (n == "WARPINE_DESKTOP_W" || n == "WARPINE_SCALE").then(|| OsString::from("x"));
        let got: Vec<(&str, String)> = from_file(&s, &env).into_iter().map(|(n, v)| (n, v.unwrap().into_string().unwrap())).collect();
        assert_eq!(got, [("WARPINE_DESKTOP_H", "600".into()), ("WARPINE_DESKTOP", "local".into()),
                         ("WARPINE_HOST_FONT_DIRS", "/a:/b".into()), ("WARPINE_NO_SOUND", "1".into())]);
        // The run after it has them all: never a second one.
        let all = |n: &str| env(n).or_else(|| got.iter().find(|(g, _)| *g == n).map(|(_, v)| v.into()));
        assert!(from_file(&s, &all).is_empty());
        assert!(is_command(OsStr::new("--settings")) && !is_command(OsStr::new("--")) && !is_command(OsStr::new("a.exe")));
    }
}
