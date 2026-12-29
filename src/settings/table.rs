// SPDX-License-Identifier: GPL-3.0-or-later
//! Every user setting of Warpine, one row each (ADR-0225): its key in
//! `settings.toml`, its environment variable, its option on the command
//! line, the values it takes and a line of help. The file's reader, the
//! command line, `--help`, `--settings` and the manual's table all come
//! from here. Pure, so the fuzz target `host_settings` reads it through
//! `#[path]`.
//!
//! Warpine's own (unverified): the keys, the options and their values.

use super::file;
use super::locale_names::{known_languages, LocaleName, Region, MAX_COUNTRY};
use super::manifest::Value;

/// The values a setting takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// `true` / `false` in the file, `on` / `off` elsewhere.
    Bool,
    /// One of these words.
    Choice(&'static [&'static str]),
    /// A number with an optional fraction, within the bounds.
    Number { min: f64, max: f64 },
    /// A whole number within the bounds.
    Integer { min: u64, max: u64 },
    /// A code page Warpine has ([`CODEPAGES`]).
    Codepage,
    /// A locale's name (`ja_JP`), of a territory Warpine knows.
    Locale,
    /// Locales' names, best first, `:` between two (ADR-0236).
    Languages,
    /// A region: an OS/2 country code, or ISO 3166's two letters.
    Region,
    /// `WxH`, in pels.
    Size,
    /// Whole gigabytes as `64G`, within the bounds.
    Gigabytes { min: u32, max: u32 },
    /// An amount of memory: digits and `K`, `M`, `G` or `T`.
    Memory,
    /// `RUST_LOG`'s filter: a level, or `module=level`, `,` between them.
    LogFilter,
    /// Absolute host directories: an array in the file, `:` between them
    /// elsewhere.
    Directories,
    /// A date and time (`clock::parse_clock_setting` reads it).
    Clock,
    /// A host path.
    Path,
    /// The ID of an installed package.
    PackageId,
    /// `unix:PATH` or a port (`GdbAddress::parse` reads it).
    Debugger,
}

/// The code pages a setting may name (`stubs::is_supported_codepage`, a
/// test compares them).
pub const CODEPAGES: &[u32] = &[437, 850, 852, 866, 932, 936, 942, 943, 949, 950, 1208, 1250, 1251, 1252, 1253, 1254, 1255,
                                1256, 1257, 1258, 1381, 1386];
/// The log levels of [`Kind::LogFilter`].
const LEVELS: [&str; 6] = ["off", "error", "warn", "info", "debug", "trace"];
/// The most directories a setting names, and the longest text of one.
const MAX_DIRECTORIES: usize = 64;
const MAX_TEXT: usize = 4096;
/// The least a session's limit may be, in bytes and in tasks: with less no
/// program starts, and `8` is meant as `8G`.
const MIN_MEMORY: u64 = 256 << 20;
const MIN_TASKS: u64 = 64;

/// How a value is written into the environment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Variable {
    /// Its text ([`text`]).
    Same(&'static str),
    /// One word for on, one for off; `None` takes the variable away.
    Flag(&'static str, Option<&'static str>, Option<&'static str>),
    /// A size's width and height.
    Sides(&'static str, &'static str),
    /// No variable: `main` takes the option itself (`--gdb`).
    None,
}

/// Where a setting may be given (ADR-0225 decisions 1 and 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// In the file, too.
    Kept,
    /// Kept, and fixed when the session's desktop starts (decision 7).
    Session,
    /// For one run only: an option or a variable, never the file.
    Run,
}

/// One setting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Setting {
    /// Its table and key in the file, `desktop.scale`; for one of a run
    /// alone the group `--help` lists it in, and its name.
    pub key: &'static str,
    /// Its option, without the `--`.
    pub option: &'static str,
    pub variable: Variable,
    pub kind: Kind,
    pub scope: Scope,
    /// What it is without being set, for the help and the manual.
    pub default: &'static str,
    pub help: &'static str,
}

/// The settings, in the order the file, the help and the manual list them.
pub const SETTINGS: &[Setting] = {
    use Kind::*;
    use Scope::*;
    use Variable::{Flag, Same, Sides};
    const fn row(key: &'static str, option: &'static str, variable: Variable, kind: Kind, scope: Scope,
                 default: &'static str, help: &'static str) -> Setting {
        Setting { key, option, variable, kind, scope, default, help }
    }
    &[
        row("desktop.size", "desktop-size", Sides("WARPINE_DESKTOP_W", "WARPINE_DESKTOP_H"), Size, Session, "1024x768",
            "the PM desktop's width and height, in pels"),
        row("desktop.scale", "scale", Same("WARPINE_SCALE"), Number { min: 1.0, max: 4.0 }, Session, "the display's",
            "host pixels for each pel"),
        row("desktop.text-scale", "text-scale", Same("WARPINE_TEXT_SCALE"), Number { min: 1.0, max: 4.0 }, Session, "1",
            "the system font's further enlargement"),
        row("desktop.compositor", "compositor", Same("WARPINE_COMPOSITOR"), Choice(&["layered", "software"]), Session,
            "layered on a display", "how windows reach the screen: by the graphics card, or drawn by Warpine"),
        row("desktop.animations", "animations", Flag("WARPINE_ANIMATIONS", Some("on"), Some("off")), Bool, Session, "the host's, else on",
            "windows and menus open, close, minimize and maximize with motion"),
        row("desktop.fullscreen", "fullscreen", Flag("WARPINE_DESKTOP_FULLSCREEN", Some("1"), Some("0")), Bool, Session, "off",
            "the desktop's window covers the whole screen"),
        row("desktop.shared", "shared-desktop", Flag("WARPINE_DESKTOP", Some("shared"), Some("local")), Bool, Kept, "on",
            "PM programs share one desktop; off, each has its own"),
        row("text.font", "text-font", Same("WARPINE_VIO_FONT"), Choice(&["auto", "plex", "unifont"]), Kept, "auto",
            "a text window's font at a display scale"),
        row("fonts.host", "host-fonts", Flag("WARPINE_HOST_FONTS", Some("on"), Some("off")), Bool, Kept, "on",
            "the host's fonts are offered to PM programs"),
        row("fonts.directories", "font-directories", Same("WARPINE_HOST_FONT_DIRS"), Directories, Kept, "fontconfig's",
            "the directories the host's fonts come from"),
        row("input.engine", "input-engine", Same("WARPINE_INPUT_ENGINE"), PackageId, Session, "System Setup's, else the host's input method",
            "the package of the input method engine that is asked about typed text"),
        row("input.screen-keyboard", "screen-keyboard", Same("WARPINE_SCREEN_KEYBOARD"), Choice(&["touch", "on", "off"]), Session, "touch",
            "a keyboard on the screen: where a finger taps a text field, for every text field, or never"),
        row("graphics.vulkan", "vulkan", Flag("WARPINE_GPU", Some("on"), Some("off")), Bool, Kept, "on",
            "programs may use the graphics card, through Vulkan, OpenGL or OpenGL ES"),
        row("sound.enabled", "sound", Flag("WARPINE_NO_SOUND", Some("0"), Some("1")), Bool, Kept, "on",
            "programs may play and record sound"),
        row("locale.language", "language", Same("WARPINE_LANGUAGE"), Languages, Kept, "CONFIG.SYS's, else the host's",
            "the languages of programs' texts, best first; the first is their sorting's and their code page's too; wins over System Setup's"),
        row("locale.country", "country", Same("WARPINE_COUNTRY"), Kind::Region, Kept, "CONFIG.SYS's, else the host's",
            "the region: its dates, money and numbers; wins over System Setup's"),
        row("locale.time", "locale-time", Same("WARPINE_LOCALE_TIME"), Locale, Kept, "the region's",
            "dates and times as somewhere else"),
        row("locale.money", "locale-money", Same("WARPINE_LOCALE_MONEY"), Locale, Kept, "the region's",
            "amounts of money as somewhere else"),
        row("locale.numbers", "locale-numbers", Same("WARPINE_LOCALE_NUMBERS"), Locale, Kept, "the region's",
            "numbers as somewhere else"),
        row("locale.sorting", "locale-sorting", Same("WARPINE_LOCALE_SORTING"), Locale, Kept, "the language's",
            "sorting as in another language"),
        row("locale.paper", "paper", Same("WARPINE_PAPER"), Choice(&["a3", "a4", "a5", "b5", "letter", "legal", "tabloid"]), Kept, "the region's",
            "the paper of a print job that does not choose its own"),
        row("locale.codepage", "codepage", Same("WARPINE_CODEPAGE"), Codepage, Kept, "CONFIG.SYS's, else the language's",
            "the code page of programs; wins over System Setup's"),
        row("notifications.show-on", "notifications", Same("WARPINE_NOTIFICATIONS"), Choice(&["auto", "host", "desktop"]), Kept, "auto",
            "where notifications show: the host's desktop or Warpine's"),
        row("session.memory-max", "session-memory-max", Same("WARPINE_SESSION_MEMORY_MAX"), Memory, Kept, "8G",
            "the memory a program and all it starts may use together"),
        row("session.tasks-max", "session-tasks-max", Same("WARPINE_SESSION_TASKS_MAX"), Integer { min: MIN_TASKS, max: 4_194_304 }, Kept, "8192",
            "the host tasks a program and all it starts may have together"),
        row("session.threads", "threads", Same("WARPINE_THREADS"), Integer { min: 64, max: 4095 }, Kept, "CONFIG.SYS's THREADS=, else 64",
            "the OS/2 threads all programs of a session may have together"),
        row("session.services", "session-services", Flag("WARPINE_SERVICES", Some("on"), Some("off")), Bool, Kept, "on",
            "a session starts its services"),
        row("high-memory.area", "high-memory-area", Same("WARPINE_HIGH_MEMORY_AREA"),
            Gigabytes { min: file::MIN_AREA_GB, max: file::MAX_AREA_GB }, Kept, "64G", "a WE program's address space past 4 GB"),
        row("high-memory.frames", "high-memory-frames", Same("WARPINE_HIGH_MEMORY_FRAMES"),
            Gigabytes { min: file::MIN_FRAMES_GB, max: file::MAX_FRAMES_GB }, Kept, "3G", "the memory that may lie behind it"),
        row("protection.aslr", "aslr", Flag("WARPINE_ASLR", Some("1"), Some("0")), Bool, Kept, "off",
            "each process's memory starts at a random place"),
        row("crash.dialog", "crash-dialog", Flag("WARPINE_CRASH_DIALOG", Some("on"), Some("off")), Bool, Kept, "on",
            "a crashed PM program shows what happened"),
        row("calls.missing", "missing-calls", Same("WARPINE_MISSING_CALLS"), Choice(&["stop", "fail"]), Kept, "stop",
            "a 32-bit program that makes a call Warpine does not have ends, or gets an error"),
        row("log.level", "log-level", Same("RUST_LOG"), LogFilter, Kept, "info", "what is logged: a level, or module=level,..."),
        row("log.trace", "trace", Same("WARPINE_TRACE"), Choice(&["off", "strace", "json"]), Kept, "off",
            "each API call is logged, as text or as JSON"),
        // One run's own: what takes protection away (decision 4), and what
        // says how this one program runs.
        row("protection.sandbox", "sandbox", Flag("WARPINE_SANDBOX", Some("on"), Some("off")), Bool, Run, "on",
            "Landlock and the system-call filter confine every process"),
        row("protection.namespaces", "namespaces", Flag("WARPINE_NAMESPACES", Some("on"), Some("off")), Bool, Run, "on",
            "packages run in namespaces of their own"),
        row("protection.nx", "nx", Flag("WARPINE_NX", Some("on"), Some("off")), Bool, Run, "on",
            "only code runs; off, a program may run its data"),
        row("protection.cgroup", "cgroup", Flag("WARPINE_CGROUP", Some("on"), Some("off")), Bool, Run, "on",
            "a session's memory and tasks are limited"),
        row("protection.start-helper", "start-helper", Flag("WARPINE_PACKAGE_STARTER", Some("on"), Some("off")), Bool, Run, "on",
            "packages that confined programs start get namespaces too"),
        row("run.headless", "headless", Flag("WARPINE_HEADLESS", Some("1"), None), Bool, Run, "off",
            "a text program uses standard input and output, with no window"),
        row("run.text-window", "text-window", Flag("WARPINE_VIO", Some("window"), None), Bool, Run, "off",
            "a text program opens its window even when its output is a file"),
        row("run.session", "session", Same("WARPINE_SESSION"), Choice(&["shared", "private"]), Run, "shared",
            "private: a session of this program's own"),
        row("run.clock", "clock", Same("WARPINE_CLOCK"), Clock, Run, "the host's",
            "the date and time the session's clock starts at"),
        row("run.high-memory", "high-memory", Same("WARPINE_HIGH_MEMORY"), Choice(&["all", "pool", "off"]), Run, "all",
            "how much memory past 4 GB a WE program gets"),
        row("run.desktop-log", "desktop-log", Same("WARPINE_DESKTOP_LOG"), Path, Run, "none",
            "the file a desktop server started now writes its log to"),
        row("run.settings-file", "settings-file", Same("WARPINE_SETTINGS_FILE"), Path, Run, "$XDG_CONFIG_HOME/warpine/settings.toml",
            "another settings file"),
        row("run.gdb", "gdb", Variable::None, Debugger, Run, "none", "a debugger may attach there"),
        row("run.gdb-tcp", "gdb-tcp", Flag("WARPINE_GDB_TCP", Some("1"), None), Bool, Run, "off",
            "--gdb may name a TCP port, which every local program can reach"),
    ]
};

/// The options `--help` lists, grouped as the file's tables are.
pub fn options_help() -> String {
    let mut out = String::new();
    let mut last = ("", true);
    for s in SETTINGS {
        let group = s.table_and_key().0;
        if (group, s.kept()) != last {
            out.push_str(&format!("\n{group}{}:\n", if s.kept() { "" } else { " (for one run only)" }));
            last = (group, s.kept());
        }
        let limits = match s.kind {
            Kind::Number { min, max } => format!(", {min} to {max}"),
            Kind::Integer { min, max } => format!(", {min} to {max}"),
            _ => String::new(),
        };
        out.push_str(&format!("  {:<42} {} (default: {}{limits})\n", format!("--{} {}", s.option, s.kind.placeholder()), s.help, s.default));
    }
    out
}

/// The other `WARPINE_*` variables, which are no settings: what Warpine
/// passes the processes it starts, and what only tests and tools use.
pub const NOT_SETTINGS: &[&str] = &[
    // Passed to the processes Warpine starts.
    "WARPINE_ARENA_FD", "WARPINE_AS_ENGINE", "WARPINE_BEGINLIBPATH", "WARPINE_BUS_FD", "WARPINE_BUS_LAUNCH_FD", "WARPINE_CLIENT_NETWORK",
    "WARPINE_CLOCK_OFFSET", "WARPINE_DEPTH", "WARPINE_DESKTOP_COLORS", "WARPINE_DETACHED", "WARPINE_ENDLIBPATH", "WARPINE_EXIT_FD",
    "WARPINE_GPU_FD", "WARPINE_GUEST_READ_ONLY", "WARPINE_HANDLES", "WARPINE_IN_NAMESPACE", "WARPINE_KBD_LAYOUT", "WARPINE_PRIORITY", "WARPINE_KBD_RELAY",
    "WARPINE_KBD_RELAY_NOECHO", "WARPINE_KBD_REPORT", "WARPINE_KEPT_GRANTS", "WARPINE_NO_NETWORK", "WARPINE_OS2ARG0", "WARPINE_OS2ARGS", "WARPINE_OS2CWD",
    "WARPINE_OS2ENV", "WARPINE_PACKAGE_DRIVES", "WARPINE_PACKAGE_IDENTITY", "WARPINE_PACKAGE_PROGRAM", "WARPINE_PACKAGE_SHA256", "WARPINE_PASSED_SETTINGS", "WARPINE_RUN_ONLY",
    "WARPINE_PID", "WARPINE_PIPE_DIR", "WARPINE_PLACE_FDS", "WARPINE_PORTAL_FD", "WARPINE_PPID", "WARPINE_SEM_FD",
    "WARPINE_SESSION_ID", "WARPINE_SESSION_TITLE", "WARPINE_STARTAPP", "WARPINE_STARTED_CONFINED", "WARPINE_STARTED_FROM_PACKAGE", "WARPINE_START_FD", "WARPINE_STREAMS", "WARPINE_THREAD_DIR",
    "WARPINE_THREAD_SLOT",
    // For tests and tools.
    "WARPINE_AUDIO_CAPTURE", "WARPINE_AUDIO_SOURCE", "WARPINE_BUS_LAUNCHER", "WARPINE_GPU_COPIES", "WARPINE_GUI_SCRIPT", "WARPINE_HOST_DUMP",
    "WARPINE_NAMESPACES_FAIL", "WARPINE_REQUIRE_IPV6", "WARPINE_REQUIRE_NAMESPACES", "WARPINE_UPDATE_PLACES", "WARPINE_UPDATE_SETTINGS",
];

/// The table of the reference manual's *Settings*.
pub fn manual() -> String {
    let mut out = String::from("| Setting | In `settings.toml` | Option | Variable | Takes | Without it |\n|---|---|---|---|---|---|\n");
    for s in SETTINGS {
        let mut help = s.help.to_string();
        help[..1].make_ascii_uppercase();
        let key = if s.kept() { format!("`{}`", s.key) } else { "for one run only".into() };
        let variables = match s.variable {
            Variable::None => "none".into(),
            Variable::Flag(v, on, off) => format!("`{v}`: {}, {}", on.map_or("unset".into(), |w| format!("`{w}`")),
                                                  off.map_or("unset".into(), |w| format!("`{w}`"))),
            _ => s.variables().iter().map(|v| format!("`{v}`")).collect::<Vec<_>>().join(", "),
        };
        out.push_str(&format!("| {help}{} | {key} | `--{}` | {variables} | {} | {} |\n",
                              if s.scope == Scope::Session { " (session)" } else { "" }, s.option, s.kind.takes(), s.default));
    }
    out
}

impl Setting {
    /// Its table in the file, and its key there.
    pub fn table_and_key(&self) -> (&'static str, &'static str) {
        self.key.split_once('.').unwrap_or(("", self.key))
    }

    /// Whether the file may hold it.
    pub fn kept(&self) -> bool {
        self.scope != Scope::Run
    }

    /// The names of its variables.
    pub fn variables(&self) -> Vec<&'static str> {
        match self.variable {
            Variable::Same(v) | Variable::Flag(v, ..) => vec![v],
            Variable::Sides(w, h) => vec![w, h],
            Variable::None => Vec::new(),
        }
    }

    /// Whether it is a protection, switched for one run only.
    pub fn is_run_protection(&self) -> bool {
        self.scope == Scope::Run && self.key.starts_with("protection.")
    }

    /// `value` as its variables hold it; `None` for one to take away.
    pub fn to_variables(&self, value: &Value) -> Vec<(&'static str, Option<String>)> {
        match self.variable {
            Variable::Same(v) => vec![(v, Some(text(value)))],
            Variable::Flag(v, on, off) => vec![(v, if *value == Value::Bool(true) { on } else { off }.map(str::to_string))],
            Variable::Sides(w, h) => match file::parse_size(&text(value)) {
                Some((cx, cy)) => vec![(w, Some(cx.to_string())), (h, Some(cy.to_string()))],
                None => Vec::new(),
            },
            Variable::None => Vec::new(),
        }
    }
}

/// The setting `key` (`desktop.scale`) names.
pub fn by_key(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.key == key)
}

/// The setting option `name` (without its `--`) gives.
pub fn by_option(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.option == name)
}

/// A value as an option, a variable and `--settings` write it.
pub fn text(value: &Value) -> String {
    match value {
        Value::Str(s) | Value::Num(s) => s.clone(),
        Value::Bool(b) => if *b { "on" } else { "off" }.to_string(),
        Value::Array(a) => a.join(":"),
    }
}

impl Kind {
    /// What it takes, for messages, the help and the manual.
    pub fn takes(&self) -> String {
        match self {
            Kind::Bool => "on or off".into(),
            Kind::Choice(words) => match words {
                [all @ .., last] if !all.is_empty() => format!("{} or {last}", all.join(", ")),
                _ => words.concat(),
            },
            Kind::Number { min, max } => format!("a number from {min} to {max}"),
            Kind::Integer { min, max } => format!("a whole number from {min} to {max}"),
            Kind::Codepage => format!("a code page: {}", CODEPAGES.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")),
            Kind::Locale => "a language and a territory such as `ja_JP`".into(),
            Kind::Languages => "a language and a territory such as `ja_JP`, or up to eight with `:` between them".into(),
            Kind::Region => format!("two letters such as `JP`, or an OS/2 country code from 1 to {MAX_COUNTRY}"),
            Kind::Size => format!("WxH, each side {} to {}", file::MIN_DESKTOP_SIDE, file::MAX_DESKTOP_SIDE),
            Kind::Gigabytes { min, max } => format!("gigabytes as {min}G to {max}G"),
            Kind::Memory => "an amount of memory as 512M or 8G, at least 256M".into(),
            Kind::LogFilter => "off, error, warn, info, debug or trace, or module=level with commas between".into(),
            Kind::Directories => "absolute directories".into(),
            Kind::Clock => "YYYY-MM-DD, or YYYY-MM-DDTHH:MM:SS".into(),
            Kind::Path => "a path".into(),
            Kind::PackageId => "a package's ID".into(),
            Kind::Debugger => "unix:PATH or a port".into(),
        }
    }

    /// The placeholder its value has in the help.
    pub fn placeholder(&self) -> String {
        match self {
            Kind::Bool => "on|off".into(),
            Kind::Choice(words) => words.join("|"),
            Kind::Number { .. } | Kind::Integer { .. } | Kind::Codepage => "N".into(),
            Kind::Locale => "LOCALE".into(),
            Kind::Languages => "LOCALE[:LOCALE]".into(),
            Kind::Region => "REGION".into(),
            Kind::Size => "WxH".into(),
            Kind::Gigabytes { .. } | Kind::Memory => "SIZE".into(),
            Kind::LogFilter => "LEVEL".into(),
            Kind::Directories => "DIR:DIR".into(),
            Kind::Clock => "DATE".into(),
            Kind::Path => "PATH".into(),
            Kind::PackageId => "ID".into(),
            Kind::Debugger => "unix:PATH|PORT".into(),
        }
    }

    /// Whether `value`, as the file has it, is one it takes.
    pub fn accepts(&self, value: &Value) -> bool {
        let whole = |s: &str| (!s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u64>().ok()).flatten();
        match (self, value) {
            (Kind::Bool, Value::Bool(_)) => true,
            (Kind::Choice(words), Value::Str(s)) => words.contains(&s.as_str()),
            (Kind::Number { min, max }, Value::Num(s)) => s.parse::<f64>().is_ok_and(|n| (*min..=*max).contains(&n)),
            (Kind::Integer { min, max }, Value::Num(s)) => whole(s).is_some_and(|n| (*min..=*max).contains(&n)),
            (Kind::Codepage, Value::Num(s)) => whole(s).is_some_and(|n| CODEPAGES.iter().any(|&c| u64::from(c) == n)),
            (Kind::Locale, Value::Str(s)) => LocaleName::parse(s).is_some_and(|n| n.is_known()),
            (Kind::Languages, Value::Str(s)) => known_languages(s).is_some(),
            (Kind::Region, Value::Num(s)) => whole(s).is_some_and(|n| (1..=u64::from(MAX_COUNTRY)).contains(&n)),
            (Kind::Region, Value::Str(s)) => Region::of_territory(s).is_some(),
            (Kind::Size, Value::Str(s)) => file::parse_size(s).is_some(),
            (Kind::Gigabytes { min, max }, Value::Str(s)) => file::gigabytes(s, *min..=*max).is_some(),
            (Kind::Memory, Value::Str(s)) => {
                let digits = s.strip_suffix(['K', 'M', 'G', 'T', 'k', 'm', 'g', 't']).unwrap_or(s);
                let shift = match s.bytes().last().map(|b| b.to_ascii_uppercase()) { Some(b'K') => 10, Some(b'M') => 20, Some(b'G') => 30, Some(b'T') => 40, _ => 0 };
                whole(digits).and_then(|n| n.checked_mul(1 << shift)).is_some_and(|n| n >= MIN_MEMORY)
            }
            (Kind::LogFilter, Value::Str(s)) => s.len() <= MAX_TEXT && s.split(',').all(is_log_part),
            (Kind::Directories, Value::Array(dirs)) => dirs.len() <= MAX_DIRECTORIES
                && dirs.iter().all(|d| file::is_host_dir(d) && !d.contains(':')) && !dirs.is_empty(),
            (Kind::PackageId, Value::Str(s)) => super::manifest::check_id(s).is_ok(),
            (Kind::Clock | Kind::Path | Kind::Debugger, Value::Str(s)) => !s.is_empty() && s.len() <= MAX_TEXT && !s.contains('\0'),
            _ => false,
        }
    }

    /// The value an option's or a command's `text` gives, if it is one.
    pub fn read(&self, text: &str) -> Option<Value> {
        let value = match self {
            Kind::Bool => Value::Bool(match text {
                "on" | "true" | "yes" | "1" => true,
                "off" | "false" | "no" | "0" => false,
                _ => return None,
            }),
            // As the file writes a number, so what is read is written back.
            Kind::Number { .. } | Kind::Integer { .. } | Kind::Codepage => super::manifest::number(text).map(Value::Num)?,
            Kind::Region => super::manifest::number(text).map_or_else(|| Value::Str(text.to_string()), Value::Num),
            Kind::Directories => Value::Array(text.split(':').map(str::to_string).collect()),
            _ => Value::Str(text.to_string()),
        };
        self.accepts(&value).then_some(value)
    }
}

/// One part of a log filter: `level`, or `module=level`.
fn is_log_part(part: &str) -> bool {
    let (module, level) = part.rsplit_once('=').unwrap_or(("m", part));
    LEVELS.contains(&level) && !module.is_empty()
        && module.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b':')
}

/// A value each setting takes, as text.
#[cfg(test)]
pub fn example(s: &Setting) -> String {
    match s.kind {
        Kind::Bool => "off".into(),
        Kind::Choice(words) => words[words.len() - 1].into(),
        Kind::Number { .. } => "1.5".into(),
        Kind::Integer { min, .. } => min.to_string(),
        Kind::Codepage => "850".into(),
        Kind::Locale => "zh_TW".into(),
        Kind::Languages => "zh_TW:ja_JP".into(),
        Kind::Region => "JP".into(),
        Kind::Size => "800x600".into(),
        Kind::Gigabytes { .. } | Kind::Memory => "4G".into(),
        Kind::LogFilter => "warn,warpine::loader=debug".into(),
        Kind::Directories => "/a:/b c".into(),
        Kind::Clock => "1999-12-31".into(),
        Kind::Path => "/tmp/x".into(),
        Kind::PackageId => "org.example.engine".into(),
        Kind::Debugger => "unix:/tmp/g".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names are unique; a kept setting's every value stands in its
    /// variable, or an option could not win over the file (taking the
    /// variable away would let the file's value in again).
    #[test]
    fn every_row_is_sound() {
        for (i, s) in SETTINGS.iter().enumerate() {
            for o in &SETTINGS[..i] {
                assert!(o.key != s.key && o.option != s.option, "{} and {}", o.key, s.key);
                assert!(s.variables().iter().all(|v| !o.variables().contains(v)), "{} and {}", o.key, s.key);
            }
            let value = s.kind.read(&example(s)).unwrap_or_else(|| panic!("{}: its example", s.key));
            assert!(s.kind.accepts(&value) && s.kind.read(&text(&value)).as_ref() == Some(&value), "{}: read back", s.key);
            assert!(s.kind.read("").is_none() && !s.help.is_empty() && !s.default.is_empty(), "{}", s.key);
            let values = if s.kind == Kind::Bool { vec![Value::Bool(true), Value::Bool(false)] } else { vec![value] };
            for v in values {
                let vars = s.to_variables(&v);
                assert_eq!(vars.iter().map(|(n, _)| *n).collect::<Vec<_>>(), s.variables(), "{}", s.key);
                assert!(!s.kept() || vars.iter().all(|(_, v)| v.is_some()), "{}", s.key);
            }
        }
    }

    const MANUAL: &str = "doc/reference_manual.md";
    const BEGIN: &str = "<!-- settings:begin (generated: WARPINE_UPDATE_SETTINGS=1 cargo test --bin warpine settings::table) -->\n";
    const END: &str = "<!-- settings:end -->\n";

    #[test]
    fn the_manual_lists_the_settings() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(MANUAL);
        let text = std::fs::read_to_string(&path).expect("the manual");
        let start = text.find(BEGIN).expect("its settings begin") + BEGIN.len();
        let end = start + text[start..].find(END).expect("and end");
        if std::env::var_os("WARPINE_UPDATE_SETTINGS").is_some() {
            std::fs::write(&path, format!("{}{}{}", &text[..start], manual(), &text[end..])).expect("write the manual");
            return;
        }
        assert!(text[start..end] == manual(), "{MANUAL} is stale: WARPINE_UPDATE_SETTINGS=1 cargo test --bin warpine settings::table");
    }

    /// Every `WARPINE_*` variable the source names is a setting or listed
    /// as none, so a new one is decided here.
    #[test]
    fn every_variable_of_the_source_is_decided() {
        fn walk(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
            for e in std::fs::read_dir(dir).expect("src").map(|e| e.expect("an entry").path()) {
                if e.is_dir() { walk(&e, found); continue; }
                if e.extension().is_none_or(|x| x != "rs") || e.ends_with("settings/table.rs") { continue; }
                let text = std::fs::read_to_string(&e).expect("a source file");
                // A constant's or a call's whole string; test data apart.
                for (at, _) in text.match_indices("\"WARPINE_") {
                    let name = text[at + 1..].split('"').next().unwrap_or("");
                    let before = text[..at].trim_end();
                    if (before.ends_with('=') || before.ends_with('(') && !before.ends_with("insert("))
                        && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
                        found.insert(name.to_string());
                    }
                }
            }
        }
        let mut found = std::collections::BTreeSet::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        // A test's own, and a constant's name a generator reads.
        for name in ["WARPINE_TEST_NO_SUCH_VARIABLE", "WARPINE_BASE"] { found.remove(name); }
        let settings: Vec<&str> = SETTINGS.iter().flat_map(|s| s.variables()).filter(|v| v.starts_with("WARPINE_")).collect();
        for name in &found {
            assert!(settings.contains(&name.as_str()) != NOT_SETTINGS.contains(&name.as_str()), "{name}: a setting, or none? (settings/table.rs)");
        }
        for name in settings.iter().chain(NOT_SETTINGS).filter(|n| **n != "WARPINE_UPDATE_SETTINGS") {
            assert!(found.contains(*name), "{name}: nothing reads it");
        }
    }

    /// The table's own copies of what other modules decide.
    #[test]
    fn the_table_agrees_with_the_readers() {
        for cp in 0..=65535u32 {
            // UTF-8 counts once a run has opted in to it, as this does.
            let known = cp == crate::loader::codepage::CP_UTF8 || crate::loader::stubs::is_supported_codepage(cp);
            assert_eq!(CODEPAGES.contains(&cp), known, "code page {cp}");
        }
        for m in ["8G", "512M", "1", "9k", "0", "0G", "G", "-1", "8 G", "1.5G", "8", "255M", "256M", "268435456", "9999999999T"] {
            assert_eq!(Kind::Memory.read(m).is_some(), crate::cgroup::parse_size(m).is_some_and(|n| n >= MIN_MEMORY), "{m}");
        }
        use crate::loader::config_sys::{MAX_THREADS, MIN_THREADS};
        assert_eq!(by_key("session.threads").unwrap().kind, Kind::Integer { min: MIN_THREADS.into(), max: MAX_THREADS.into() });
        use crate::gui::scale::{MAX_SCALE, MIN_SCALE};
        assert_eq!(by_key("desktop.scale").unwrap().kind, Kind::Number { min: MIN_SCALE.into(), max: MAX_SCALE.into() });
    }

    #[test]
    fn values_out_of_bounds_are_refused() {
        for (key, bad) in [("desktop.scale", "0.5"), ("desktop.scale", "5"), ("desktop.scale", "nan"), ("desktop.scale", "1e0"),
                           ("desktop.size", "10x10"), ("locale.country", "0"), ("locale.country", "8.1"), ("locale.codepage", "851"),
                           ("session.threads", "63"), ("sound.enabled", "maybe"), ("fonts.directories", "rel"),
                           ("fonts.directories", "/a:"), ("log.level", "loud"), ("log.level", "a b=info"), ("log.level", "info,"),
                           ("desktop.compositor", "Layered"), ("high-memory.area", "64")] {
            assert!(by_key(key).unwrap().kind.read(bad).is_none(), "{key} = {bad}");
        }
    }
}
