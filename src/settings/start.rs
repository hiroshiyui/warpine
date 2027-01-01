// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine's first step: the options before the program's name, and what
//! the settings file gives (ADR-0225), become the environment variables
//! that every reader of a setting, every child process and every server of
//! the session looks at. The environment of a running process must not be
//! changed (`std::env::set_var` is forbidden here), so a process that
//! lacks some runs itself again with them, once, before any thread starts;
//! the GPU drivers' switches (`sandbox::missing_shader_switches`) come in
//! the same run.
//!
//! `warpine [options] [--] PROGRAM [arguments]`: an option is `--name
//! VALUE` or `--name=VALUE`. All from the program's name on is the
//! program's. Whatever starts Warpine for a guest puts [`END_OF_OPTIONS`]
//! before the program, so no guest names an option.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt;

use super::Settings;
use super::table::{self, Kind, Scope, Setting};
use crate::wap::manifest::Value;

/// The environment, as [`std::env::var_os`] reads it.
type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;
/// Variables to set, or with `None` to take away.
type Changes = Vec<(&'static str, Option<OsString>)>;

/// Ends the options: what follows is the program, whatever its name.
pub const END_OF_OPTIONS: &str = "--";
/// The variables of the protections an option switched for this run, `,`
/// between them ([`without_run_only`]).
const RUN_ONLY_ENV: &str = "WARPINE_RUN_ONLY";
/// The option for a debugger, which `main` takes itself: it has no
/// variable, so no child process gets it.
const GDB: &str = "gdb";

/// What asks Warpine for something other than running a program. A command
/// is the first word, and reads what it needs itself.
const COMMANDS: &[&str] = &[
    "--help", super::SETTINGS_SWITCH, "--compat", crate::LICENSES_SWITCH, crate::INSTALL_ENTRIES_SWITCH, crate::REMOVE_ENTRIES_SWITCH,
    crate::INF_TOC_SWITCH, crate::INF_PANEL_SWITCH, crate::ALLOW_GRANTS_SWITCH, crate::FORGET_GRANTS_SWITCH,
    crate::login_session::LOGIN_SESSION_SWITCH, crate::sandbox::CHECK_SWITCH, crate::syscall_filter::CHECK_SWITCH,
    crate::loader::vfs_package::ALLOW_START_SWITCH, crate::loader::vfs_package::FORBID_START_SWITCH,
    crate::desktop::client::SERVER_SWITCH, crate::package_starter::STARTER_SWITCH, crate::bus::client::SERVER_SWITCH,
    crate::bus::launcher::LAUNCHER_SWITCH, crate::hostbus::NOTIFY_SWITCH, crate::services::manager::SERVICES_SWITCH,
    crate::input::service::SERVICE_SWITCH, crate::input::launcher::LAUNCHER_SWITCH, crate::input::try_engine::TRY_SWITCH,
    crate::input::learned::CLEAR_SWITCH, crate::gpu::SERVER_SWITCH, crate::gpu::CHECK_SWITCH,
    crate::package_trust::TRUST_SWITCH, crate::package_trust::UNTRUST_SWITCH, crate::package_trust::LIST_KEYS_SWITCH,
    crate::package_trust::IMPORT_KEY_SWITCH, crate::package_trust::FORGET_KEY_SWITCH, crate::package_update::UPDATE_SWITCH, crate::keeper::KEEPER_SWITCH,
];

/// Whether `word` asks for one of Warpine's own commands or processes.
pub fn is_command(word: &OsStr) -> bool {
    COMMANDS.iter().any(|c| word == *c)
}

/// The options before the program, each with its value, and the arguments
/// without them: the debugger's kept, then `--` and the program.
#[derive(Debug, PartialEq)]
struct Options {
    given: Vec<(&'static Setting, Value)>,
    args: Vec<OsString>,
}

/// The program that `words` (a command line without its first word) run.
pub fn program_of<S: AsRef<str>>(words: &[S]) -> Option<String> {
    let args: Vec<OsString> = std::iter::once("").chain(words.iter().map(AsRef::as_ref)).map(OsString::from).collect();
    let mut args = parse(&args).ok()?.args.into_iter();
    args.by_ref().find(|w| w == END_OF_OPTIONS)?;
    args.next()?.into_string().ok()
}

/// Read the options of `args` (the first is this program's own name).
fn parse(args: &[OsString]) -> Result<Options, String> {
    let mut given = Vec::new();
    let mut kept: Vec<OsString> = args.first().cloned().into_iter().collect();
    let mut rest = args.get(1..).unwrap_or_default();
    while let [word, after @ ..] = rest {
        if word == END_OF_OPTIONS { rest = after; break; }
        // A program's name may be no text; an option's word is.
        let Some(option) = word.to_str().and_then(|w| w.strip_prefix("--")) else { break };
        if is_command(word) { return Err(format!("{}: a command comes first, before any option", word.display())); }
        let (name, inline) = match option.split_once('=') { Some((n, v)) => (n, Some(v)), None => (option, None) };
        let setting = table::by_option(name).ok_or_else(|| format!("--{name}: no such option (`warpine --help` lists them)"))?;
        let needs = || format!("--{name} takes {}", setting.kind.takes());
        let text = match (inline, after) {
            (Some(v), _) => { rest = after; v }
            (None, [v, after @ ..]) => { rest = after; v.to_str().ok_or_else(needs)? }
            (None, []) => return Err(needs()),
        };
        let value = setting.kind.read(text).filter(|_| setting.kind != Kind::Clock || crate::loader::clock::parse_clock_setting(text).is_some())
            .ok_or_else(|| format!("{}, not {text:?}", needs()))?;
        // A child may run in another folder.
        let value = match value {
            Value::Str(p) if setting.kind == Kind::Path => Value::Str(std::path::absolute(&p).ok()
                .and_then(|p| p.into_os_string().into_string().ok()).unwrap_or(p)),
            v => v,
        };
        if setting.option == GDB { kept.extend([word_of(GDB), text.into()]); } else { given.push((setting, value)); }
    }
    if !rest.is_empty() { kept.push(END_OF_OPTIONS.into()); }
    kept.extend_from_slice(rest);
    Ok(Options { given, args: kept })
}

fn word_of(option: &str) -> OsString {
    format!("--{option}").into()
}

/// The variables `settings` gives and the environment lacks: a variable
/// that is set wins over the file, an empty one does not.
fn from_file(settings: &Settings, env: Env) -> Changes {
    table::SETTINGS.iter().filter_map(|s| Some((s, settings.values.get(s.key)?)))
        .flat_map(|(s, value)| s.to_variables(value))
        .filter(|(name, value)| value.is_some() && env(name).is_none_or(|v| v.is_empty()))
        .map(|(name, value)| (name, value.map(OsString::from))).collect()
}

/// The variables `options` give, the last of two for one setting.
fn from_options(options: &[(&'static Setting, Value)]) -> Changes {
    let mut out = Changes::new();
    for (name, value) in options.iter().flat_map(|(s, value)| s.to_variables(value)) {
        out.retain(|(n, _)| *n != name);
        out.push((name, value.map(OsString::from)));
    }
    out
}

/// The protections options switch, as [`RUN_ONLY_ENV`] names them: with
/// those of the program that started this one (`before`).
fn run_only(options: &[(&'static Setting, Value)], before: Option<OsString>) -> Option<OsString> {
    let mut names: Vec<String> = before.and_then(|b| b.into_string().ok()).iter()
        .flat_map(|b| b.split(',')).filter(|n| !n.is_empty()).map(str::to_string).collect();
    for (s, _) in options.iter().filter(|(s, _)| s.is_run_protection()) { names.extend(s.variables().iter().map(|v| v.to_string())); }
    names.sort();
    names.dedup();
    (!names.is_empty()).then(|| names.join(",").into())
}

/// Take the protections an option switched out of what `cmd`, a process
/// that serves the whole session, inherits: it outlives this run, and
/// starts programs for others (code review 2026-12-23). One the user
/// exported as a variable stays: that is their environment, not one run.
pub fn without_run_only(cmd: &mut std::process::Command) {
    let named = std::env::var(RUN_ONLY_ENV).unwrap_or_default();
    for name in run_only_names(&named) { cmd.env_remove(name); }
    cmd.env_remove(RUN_ONLY_ENV);
}

/// The protections' variables that `text` ([`RUN_ONLY_ENV`]) names.
fn run_only_names(text: &str) -> Vec<&'static str> {
    table::SETTINGS.iter().filter(|s| s.is_run_protection()).flat_map(|s| s.variables())
        .filter(|v| text.split(',').any(|n| n == *v)).collect()
}

/// Take the options and the file's settings: run this process again with
/// the variables it lacks, if any. A bad option ends it with exit code 1;
/// a failed `exec` too when options were given (none is dropped without a
/// word), else it goes on without the file's settings, and says so.
pub fn take_settings() {
    let args: Vec<OsString> = std::env::args_os().collect();
    let end = |why: String| -> ! { eprintln!("warpine: {why}"); std::process::exit(1) };
    let mut changes = Changes::new();
    let mut options = Options { given: Vec::new(), args };
    if options.args.get(1).is_some_and(|a| !is_command(a)) && !crate::namespace::inside() {
        options = parse(&options.args).unwrap_or_else(|why| end(why));
        changes = from_options(&options.given);
        if options.given.iter().any(|(s, _)| s.is_run_protection()) {
            changes.push((RUN_ONLY_ENV, run_only(&options.given, std::env::var_os(RUN_ONLY_ENV))));
        }
        let own = changes.clone();
        let env = |n: &str| match own.iter().find(|(name, _)| *name == n) {
            Some((_, value)) => value.clone(),
            None => std::env::var_os(n),
        };
        if let Some(note) = already_fixed(&options.given, &env) { eprintln!("warpine: {note}"); }
        match (named_file(&options.given), super::find()) {
            // A file named for this run has to be there, and good.
            (Some(path), _) => match super::read(path) {
                Ok(Some(settings)) => changes.extend(from_file(&settings, &env)),
                Ok(None) => end(format!("{}: no such settings file", path.display())),
                Err(why) => end(why),
            },
            (None, Ok(settings)) => changes.extend(from_file(&settings, &env)),
            // A newer Warpine's: the drives and the packages' denials in it
            // would be lost without a word (ADR-0252).
            (None, Err(why)) if why.ends_with(super::file::NEWER) => end(why),
            // Told once the log is there (`settings::current`).
            (None, Err(_)) => {}
        }
    }
    let told = !changes.is_empty();
    let sandbox = changes.iter().find(|(n, _)| *n == crate::sandbox::SANDBOX_ENV).map_or_else(
        || std::env::var_os(crate::sandbox::SANDBOX_ENV), |(_, v)| v.clone());
    changes.extend(crate::sandbox::missing_shader_switches(sandbox.as_deref(), &|n| std::env::var_os(n).is_some())
        .into_iter().map(|(n, v)| (n, Some(v.into()))));
    if changes.is_empty() { return; }
    let e = run_again(&options.args, changes);
    if !options.given.is_empty() { end(format!("the options cannot be taken: {e}")); }
    if told { eprintln!("warpine: the settings file is not used: {e}"); }
}

/// The settings file an option names.
fn named_file<'a>(given: &'a [(&'static Setting, Value)]) -> Option<&'a std::path::Path> {
    given.iter().rev().find_map(|(s, value)| match value {
        Value::Str(p) if s.variables() == [super::SETTINGS_FILE_ENV] => Some(std::path::Path::new(p)),
        _ => None,
    })
}

/// What to say of options this program is too late to give (ADR-0225
/// decision 7): the session's desktop runs, with what it started with.
fn already_fixed(given: &[(&'static Setting, Value)], env: Env) -> Option<String> {
    use crate::desktop::{client::DESKTOP_ENV, transport};
    use crate::loader::npipe;
    let late: Vec<String> = given.iter().filter(|(s, _)| s.scope == Scope::Session).map(|(s, _)| format!("--{}", s.option)).collect();
    if late.is_empty() || env(DESKTOP_ENV).is_some_and(|v| v == "local")
        || (env(npipe::PIPE_DIR_ENV).is_none() && env(npipe::SESSION_ENV).is_some_and(|v| v == npipe::SESSION_PRIVATE)) { return None; }
    let session = npipe::PipeDir::from_env();
    let services = npipe::services_dir(session.path()?);
    transport::Conn::connect_named(&services, transport::SOCKET_NAME).ok()?;
    Some(format!("{}: without effect, the session's desktop runs already (end its programs first, or add --session private)", late.join(", ")))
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
    }

    fn words(line: &str) -> Vec<OsString> { std::iter::once("warpine").chain(line.split_whitespace()).map(OsString::from).collect() }

    /// Options end at the program's name: what follows is the program's,
    /// whatever it looks like.
    #[test]
    fn options_come_before_the_program() {
        let options = parse(&words("--scale 1.5 --country=81 --headless on prog.exe --scale 9 -- x")).unwrap();
        assert_eq!(options.args, words("-- prog.exe --scale 9 -- x"));
        let vars: Vec<_> = from_options(&options.given);
        assert_eq!(vars, [("WARPINE_SCALE", Some("1.5".into())), ("WARPINE_COUNTRY", Some("81".into())), ("WARPINE_HEADLESS", Some("1".into()))]);
        // The run after it takes none, and changes nothing.
        let again = parse(&options.args).unwrap();
        assert!(again.given.is_empty() && again.args == options.args);
        // A program named as an option or a command, after `--` (how a
        // guest's program is started).
        for name in ["--scale", "--settings", "--sandbox=off", "--"] {
            let o = parse(&words(&format!("-- {name} 2"))).unwrap();
            assert!(o.given.is_empty() && o.args == words(&format!("-- {name} 2")), "{name}");
        }
        // The debugger's stays an argument, its last value and form.
        assert_eq!(parse(&words("--gdb=unix:/s --sound off a.exe")).unwrap().args, words("--gdb unix:/s -- a.exe"));
        // The last of two holds; one that takes a variable away does.
        let twice = parse(&words("--sound off --sound on --headless off a.exe")).unwrap();
        assert_eq!(from_options(&twice.given), [("WARPINE_NO_SOUND", Some("0".into())), ("WARPINE_HEADLESS", None)]);
        assert_eq!(parse(&words("--scale 2")).unwrap().args, words(""), "no program: main says so");
        let log = parse(&words("--desktop-log here.log a.exe")).unwrap();
        assert!(matches!(&log.given[0].1, Value::Str(p) if p.starts_with('/') && p.ends_with("/here.log")));
    }

    #[test]
    fn a_mistyped_option_is_refused() {
        for (line, what) in [("--scal 2 a.exe", "--scal: no such option"), ("--scale", "--scale takes a number from 1 to 4"),
                             ("--scale 9 a.exe", "not \"9\""), ("--scale= a.exe", "not \"\""), ("--sound a.exe", "--sound takes on or off"),
                             ("--clock tomorrow a.exe", "YYYY-MM-DD"), ("--sound off --settings", "a command comes first"),
                             ("--threads 63 a.exe", "64 to 4095")] {
            let why = parse(&words(line)).expect_err(line);
            assert!(why.contains(what), "{line}: {why}");
        }
    }

    /// An option and a command never share a word; every switch the source
    /// has is known here, or it would be refused as an option nobody knows.
    #[test]
    fn options_and_commands_are_told_apart() {
        for c in COMMANDS {
            assert!(c.starts_with("--") && table::by_option(&c[2..]).is_none(), "{c}");
        }
        let commands = include_str!("start.rs").split("const COMMANDS").nth(1).unwrap().split("];").next().unwrap();
        let mut found = 0;
        for line in include_str!("../commands.rs").lines() {
            let name = line.trim_start().split_once(" =>").and_then(|(arm, _)| arm.split(' ').next());
            let Some(name) = name.filter(|n| n.ends_with("_SWITCH") || n.starts_with("\"--")) else { continue };
            // `settings::SETTINGS_SWITCH` stands there from `super::`, the
            // others from `crate::`.
            let listed = [format!("{name},"), format!("crate::{name},"), format!("super::{},", name.trim_start_matches("settings::"))];
            assert!(commands.split_whitespace().any(|w| listed.iter().any(|l| l == w)), "{name} is not in COMMANDS");
            found += 1;
        }
        // `package_trust` knows its five itself.
        assert_eq!(found, COMMANDS.len() - 5, "each command has its arm");
        assert!(is_command(OsStr::new("--settings")) && !is_command(OsStr::new("--")) && !is_command(OsStr::new("--gdb")));
    }

    /// Code review 2026-12-23: what serves the session outlives the run.
    #[test]
    fn a_protection_switched_for_a_run_is_named() {
        let given = |line: &str| parse(&words(line)).unwrap().given;
        assert_eq!(run_only(&given("--sound off --headless on a.exe"), None), None);
        let named = run_only(&given("--sandbox off --nx off a.exe"), Some("WARPINE_CGROUP".into())).unwrap();
        assert_eq!(named, "WARPINE_CGROUP,WARPINE_NX,WARPINE_SANDBOX");
        assert_eq!(run_only_names(named.to_str().unwrap()), ["WARPINE_SANDBOX", "WARPINE_NX", "WARPINE_CGROUP"]);
        assert!(run_only_names("HOME,WARPINE_SCALE,").is_empty(), "nothing but a protection");
    }

    #[test]
    fn an_empty_variable_leaves_the_file_its_value() {
        let s = super::super::file::parse("[locale]\ncountry = 49\n").unwrap();
        assert_eq!(from_file(&s, &|_| Some("".into())), [("WARPINE_COUNTRY", Some("49".into()))]);
        assert!(from_file(&s, &|_| Some("1".into())).is_empty());
    }

    /// ADR-0216's off switches: the variable (or option) before the file.
    #[test]
    fn the_effects_are_switched_by_the_variable_then_the_file() {
        use crate::gui::effects::{ANIMATIONS_ENV, enabled};
        let s = super::super::file::parse("[desktop]\nanimations = false\n").unwrap();
        assert_eq!(from_file(&s, &|_| None), [(ANIMATIONS_ENV, Some("off".into()))]);
        assert!(from_file(&s, &|_| Some("on".into())).is_empty(), "the variable stands");
        let given = from_options(&parse(&words("--animations off a.exe")).unwrap().given);
        assert_eq!(given, [(ANIMATIONS_ENV, Some("off".into()))]);
        assert_eq!(enabled(given[0].1.as_deref().and_then(OsStr::to_str)), Some(false));
    }

    #[test]
    fn an_option_wins_over_the_file_and_the_variable() {
        let s = super::super::file::parse("[sound]\nenabled = false\n[locale]\ncountry = 49\n").unwrap();
        let options = from_options(&parse(&words("--sound on a.exe")).unwrap().given);
        let env = |n: &str| options.iter().find(|(name, _)| *name == n).and_then(|(_, v)| v.clone());
        assert_eq!(from_file(&s, &env), [("WARPINE_COUNTRY", Some("49".into()))], "sound stays on");
    }
}
