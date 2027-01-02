// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The texts Warpine itself shows, in the user's languages (ADR-0237): its
//! windows' menus and buttons, the process manager, `CMD.EXE`'s messages.
//! Each stands once in English in the list below, and its translations in
//! `texts/<locale>/warpine.po`, which are part of the program.
//!
//! A text shown to the user is one of this list. What goes to logs, scripts
//! and developers stays English and stands where it is written.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::{LazyLock, PoisonError, RwLock, RwLockReadGuard};

use crate::po;
use crate::settings::locale_names::{translations_for, LocaleName};

/// The translations: the locale of each, and its file.
const FILES: [(&str, &str); 2] = [("zh_TW", include_str!("../texts/zh_TW/warpine.po")), ("ja", include_str!("../texts/ja/warpine.po"))];

/// The translations read, by the English text.
static TRANSLATIONS: LazyLock<Vec<(LocaleName, HashMap<String, String>)>> = LazyLock::new(|| {
    FILES.iter().filter_map(|(locale, file)| {
        let entries = po::parse(file).inspect_err(|e| log::error!("texts/{locale}/warpine.po: {e}")).ok()?;
        Some((LocaleName::parse(locale)?, entries.into_iter().map(|e| (e.english, e.text)).collect()))
    }).collect()
});

/// The languages of the program this process runs, best first.
static SPOKEN: RwLock<Vec<LocaleName>> = RwLock::new(Vec::new());

/// This process shows its texts to a reader of `languages`. One that runs a
/// program says it once, as a running program keeps its languages; the
/// desktop server again when the session's change.
pub fn speak(languages: &[LocaleName]) { *SPOKEN.write().unwrap_or_else(PoisonError::into_inner) = languages.to_vec(); }

fn spoken() -> RwLockReadGuard<'static, Vec<LocaleName>> { SPOKEN.read().unwrap_or_else(PoisonError::into_inner) }

/// One of Warpine's own texts, by its English one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Text(&'static str);

impl Text {
    pub const fn english(self) -> &'static str { self.0 }

    /// The text for this process's user, for what Warpine draws itself.
    pub fn shown(self) -> &'static str { self.shown_in(&spoken()) }

    /// The text for a reader of `languages`.
    pub fn shown_in(self, languages: &[LocaleName]) -> &'static str { self.first(languages, &|_| true) }

    /// The text for this process's user, for a program that can only write
    /// what `writes` takes: the first language's that it can.
    pub fn written(self, writes: &dyn Fn(&str) -> bool) -> &'static str { self.first(&spoken(), writes) }

    /// This text if it is what `english` says, for a name that came from
    /// another process of Warpine's.
    pub fn named(english: &str, among: &[Text]) -> Option<Text> { among.iter().copied().find(|t| t.0 == english) }

    fn first(self, languages: &[LocaleName], takes: &dyn Fn(&str) -> bool) -> &'static str {
        if languages.is_empty() { return self.0; }
        let own = LocaleName::parse("en").unwrap_or_default();
        translations_for(languages, &own).iter()
            .filter_map(|name| TRANSLATIONS.iter().find(|(l, _)| l == name)?.1.get(self.0))
            .map(String::as_str).find(|t| takes(t)).unwrap_or(self.0)
    }
}

/// `text` with each `{name}` in it replaced by that value; one that is not
/// among `values` stays.
pub fn fill(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        match after.split_once('}').and_then(|(name, after)| Some((values.iter().find(|(n, _)| *n == name)?.1, after))) {
            Some((value, after)) => {
                out.push_str(&value.to_string());
                rest = after;
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out + rest
}

/// The list: a constant for each text, and all of them for the tests.
macro_rules! own_texts {
    ($($(#[$doc:meta])* $name:ident = $english:literal;)*) => {
        $($(#[$doc])* pub const $name: Text = Text($english);)*
        #[cfg(test)]
        const ALL: &[Text] = &[$($name),*];
    };
}

/// What Warpine's own processes are called.
pub const SERVICES: [Text; 8] = [SERVICE_DESKTOP, SERVICE_KEEPER, SERVICE_STARTER, SERVICE_BUS, SERVICE_INPUT, SERVICE_GRAPHICS, SERVICE_SESSION, SERVICE_NOTIFICATIONS];

own_texts! {
    // Buttons of message boxes and dialogs
    OK = "OK";
    CANCEL = "Cancel";
    RETRY = "Retry";
    ABORT = "Abort";
    IGNORE = "Ignore";
    YES = "Yes";
    NO = "No";
    ENTER = "Enter";
    HELP = "Help";
    APPLY = "Apply";
    RESET = "Reset";

    // System menus
    RESTORE = "~Restore";
    MOVE = "~Move";
    SIZE = "~Size";
    MINIMIZE = "Mi~nimize";
    MAXIMIZE = "Ma~ximize";
    HIDE = "~Hide";
    CLOSE = "~Close";
    WINDOW_LIST = "~Window list";
    PROCESS_MANAGER_ITEM = "Process mana~ger";

    // The menu of a text window, and what it says about its keys
    VIO_HELP = "H~elp...";
    VIO_FONT_SIZE = "~Font Size...";
    /// The title of one that stays after its program (`DosStartSession`).
    VIO_ENDED = "Ended: {title}";
    VIO_SCROLL = "Scro~ll";
    VIO_MARK = "M~ark";
    VIO_COPY = "C~opy";
    VIO_COPY_ALL = "Cop~y All";
    VIO_PASTE = "~Paste";
    VIO_MARKING = "Marking: ";
    VIO_SCROLLING = "Scrolling: ";
    VIO_KEY_SYSTEM_MENU = "System menu";
    VIO_KEY_WINDOW_LIST = "Window list";
    VIO_KEY_RESTORE = "Restore";
    VIO_KEY_MOVE_SIZE = "Move, Size";
    VIO_KEY_MIN_MAX = "Minimize, Maximize";
    VIO_KEY_HIDE = "Hide";
    VIO_KEY_CLOSE = "Close";
    VIO_KEY_MARK = "Mark: drag, or move with";
    VIO_KEYS_MOVE = "arrows, PgUp, PgDn, Home, End";
    VIO_KEY_EXTEND = "Extend the mark";
    VIO_KEYS_SHIFT = "Shift+key";
    VIO_KEY_COPY = "Copy the mark";
    VIO_KEY_SCROLL = "Scroll: scroll the view with";
    VIO_KEY_TOP_BOTTOM = "Top, bottom of the screen";
    VIO_KEY_LEAVE = "Leave Mark or Scroll";

    // The file dialog
    FILE_OPEN_TITLE = "Open";
    FILE_SAVE_TITLE = "Save As";
    FILE_OPEN_NAME = "Open filename:";
    FILE_SAVE_NAME = "Save as filename:";
    FILE_TYPE = "Type of file:";
    FILE_ALL = "<All Files>";
    FILE_DRIVE = "Drive:";
    FILE_FILE = "File:";
    FILE_DIRECTORY = "Directory:";
    FILE_READ_ONLY = "Open as ~read-only";
    FILE_KEEP = "~Keep for this program's next runs";
    FILE_REPLACE = "{path} already exists.\nDo you want to replace it?";
    FILE_BAD_DRIVE = "The drive is not valid.";
    FILE_BAD_PATH = "The path or file name is not valid.";

    // The font dialog
    FONT_TITLE = "Font";
    FONT_NAME = "Name:";
    FONT_SIZE = "Size:";
    FONT_STYLE = "Style:";
    FONT_NORMAL = "Normal";
    FONT_ITALIC = "Italic";
    FONT_BOLD = "Bold";
    FONT_BOLD_ITALIC = "Bold Italic";
    FONT_EMPHASIS = "Emphasis";
    FONT_OUTLINE = "Outline";
    FONT_UNDERSCORE = "Underscore";
    FONT_STRIKEOUT = "Strikeout";
    FONT_SAMPLE = "Sample";

    // The PDF printer's job properties
    JOB_TITLE = "Job properties";
    JOB_PAPER = "Paper:";
    JOB_ORIENTATION = "Orientation";
    JOB_PORTRAIT = "Portrait";
    JOB_LANDSCAPE = "Landscape";

    // The help window
    HELP_SERVICES = "~Services";
    HELP_SEARCH = "~Search";
    HELP_PRINT = "~Print";
    HELP_OPTIONS = "~Options";
    HELP_PREVIOUS = "~Previous";
    HELP_SHOW_CONTENTS = "~Contents";
    HELP_SHOW_INDEX = "~Index";
    HELP_MENU = "~Help";
    HELP_USING = "~Using help";
    HELP_TUTORIAL = "~Tutorial";
    HELP_BACK = "~Back";
    HELP_FORWARD = "~Forward";
    HELP_CONTENTS = "Contents";
    HELP_INDEX = "Index";
    HELP_RESULTS = "Search results";
    HELP_NO_MATCH = "No panel matches \"{query}\".";

    // The box over a program that ended with an error
    CRASH_TITLE = "Program ended";
    CRASH_THE_PROGRAM = "The program";
    CRASH_SUMMARY = "{program} has ended because of an error it did not handle:\n{what}.\n\nThe crash report is in\n{file}";
    CRASH_AT = "{what} at {place}";
    CRASH_PASSED_ON = "{what} at {place}, which its exception handlers passed on";
    CRASH_TRIPLE_FAULT = "a triple fault";
    CRASH_BREAKPOINT = "an unexpected breakpoint";
    CRASH_MISSING_CALL = "it called {call}, which Warpine {version} does not have";
    CRASH_MISSING_EXPORT = "it called {call}, which its module does not have";
    CRASH_MISSING_MODULE = "it called {call}, whose module could not be loaded";
    CRASH_DETAILS = "Show ~details";

    // The process manager
    PROCESSES_TITLE = "Process manager";
    PROCESSES_PROGRAM = "Program";
    PROCESSES_ID = "ID";
    PROCESSES_STATE = "State";
    PROCESSES_MEMORY = "Memory";
    PROCESSES_CPU = "CPU";
    PROCESSES_THREADS = "Threads";
    PROCESSES_PACKAGE = "Package";
    PROCESSES_RUNNING = "Running";
    PROCESSES_NOT_ANSWERING = "Not answering";
    PROCESSES_ENDING = "Ending";
    PROCESSES_FORCE_CLOSE = "~Force close";
    PROCESSES_FORCE_CLOSE_ALL = "Force close ~with what it started";
    PROCESSES_LOOKING = "Looking for the processes...";
    PROCESSES_NO_KEEPER = "The processes cannot be looked at: Warpine's process keeper has ended.";
    PROCESSES_CLOSE_IT = "Close {program}?";
    PROCESSES_FORCE_IT = "Force {program} to close?";
    PROCESSES_WHOLE_PACKAGE = "The {count} processes of its package end.";
    PROCESSES_UNSAVED = "What it has not saved is lost.";
    PROCESSES_STARTED_ONE = "It started 1 other program.";
    PROCESSES_STARTED = "It started {count} other programs.";
    PROCESSES_SHELL = "It is the Workplace Shell: the desktop's objects and the Task Bar";
    PROCESSES_SHELL_ENDS = "go with it. In a login session, the session ends.";

    // Warpine's own processes, in the process manager
    SERVICE_DESKTOP = "Desktop";
    SERVICE_KEEPER = "Process list";
    SERVICE_STARTER = "Package starter";
    SERVICE_BUS = "Message bus";
    SERVICE_INPUT = "Input methods";
    SERVICE_GRAPHICS = "Graphics";
    SERVICE_SESSION = "Session services";
    SERVICE_NOTIFICATIONS = "Notifications";

    // The input method's bar
    INPUT_HOST = "Host";

    // CMD.EXE
    CMD_SYNTAX = "The syntax of the command is incorrect.";
    CMD_FILE_NOT_FOUND_NAMED = "File not found: {file}";
    CMD_TOO_LARGE = "larger than {size} MB";
    CMD_OS2_ERROR = "OS/2 error {number}";
    CMD_CANNOT_READ = "Cannot read '{file}': {why}";
    CMD_CANNOT_OPEN = "Cannot open '{file}': {why}";
    CMD_NESTED_COMMANDS = "Too many IF and FOR commands inside one another.";
    CMD_NESTED_GROUPS = "Too many groups inside one another.";
    CMD_INVALID_DRIVE = "Invalid drive.";
    CMD_PAUSE = "Press any key when ready . . .";
    CMD_NESTED_SCRIPTS = "Too many scripts running inside one another.";
    CMD_SCRIPT_TOO_LARGE = "The script is too large.";
    CMD_CANNOT_OPEN_SCRIPT = "Cannot open script: OS/2 error {number}";
    CMD_ECHO_ON = "ECHO is on.";
    CMD_ECHO_OFF = "ECHO is off.";
    CMD_NO_LABEL = "The label {label} was not found.";
    CMD_TOO_MANY_SETLOCALS = "Too many SETLOCALs.";
    CMD_KEYB_NOW = "Keyboard layout {layout}, code page {codepage}.";
    CMD_KEYB_DEVINFO = "KEYB needs a DEVINFO=KBD statement in CONFIG.SYS.";
    CMD_KEYB_INVALID = "The keyboard layout is not valid.";
    CMD_KEYB_UNKNOWN = "This keyboard layout is not available.";
    CMD_KEYB_SUBCOUNTRY = "This subcountry keyboard is not available.";
    CMD_ENV_FULL = "Out of environment space.";
    CMD_NO_PATH = "No Path.";
    CMD_NO_DPATH = "No DPath.";
    CMD_NO_VARIABLE_NAME = "Syntax error: no variable name.";
    CMD_NO_VARIABLE = "Environment variable not found.";
    CMD_NO_SUCH_PATH = "The system cannot find the path specified.";
    CMD_DRIVE_NOT_AVAILABLE = "Drive {drive}: is not available.";
    CMD_DIRECTORY_OF = " Directory of {path}";
    CMD_FILE_NOT_FOUND = "File not found.";
    CMD_DIR_FILES = "{count} file(s)  {bytes} bytes";
    CMD_DIR_DIRS = "{count} dir(s)";
    CMD_NO_PARAMETER = "Required parameter missing.";
    CMD_FILE_TOO_LARGE = "The file is larger than {size} MB.";
    CMD_NO_SUCH_FILE = "The system cannot find the file specified.";
    CMD_READ_ERROR = "Error reading file: {why}";
    CMD_CANNOT_MD = "Cannot create directory: {why}";
    CMD_CANNOT_RD = "Cannot remove directory: {why}";
    CMD_CANNOT_DEL = "Could not delete file: {why}";
    CMD_CANNOT_START_NAMED = "Failed to start {program}: {why}";
    CMD_CANNOT_PIPE = "Failed to make a pipe: {why}";
    CMD_CANNOT_SPAWN = "Failed to spawn program: {why}";
    CMD_NO_WARPINE = "Cannot locate warpine executable: {why}";
    CMD_UNKNOWN_COMMAND = "'{name}' is not recognized as an internal or external command.";
    CMD_UNKNOWN_PROGRAM = "'{name}' is not recognized as a program.";
    CMD_THREADS_LIMIT = "Cannot start another process: the THREADS= limit is reached";
    CMD_TOO_MANY_PROCESSES = "Cannot start another process: too many nested or running processes";
    CMD_DETACH_SCRIPT = "DETACH runs programs, not scripts.";
    CMD_DETACHED = "The Process Identification Number is {pid}.";
    CMD_NO_DOS = "DOS sessions are not supported.";
    CMD_INVALID_SWITCH = "Invalid switch: {switch}";
    CMD_NO_SUCH_FILE_NAMED = "The system cannot find the file specified: {file}";
    CMD_JOIN_NO_TARGET = "Joining files with + needs a target file.";
    CMD_ONTO_ITSELF = "The file cannot be copied onto itself: {file}";
    CMD_CANNOT_COPY_TO = "Cannot copy {file} to {target}: {why}";
    CMD_COPIED = "{count} file(s) copied.";
    CMD_JOIN_ITSELF = "The target is one of the files to join.";
    CMD_CANNOT_CREATE = "Cannot create {target}.";
    CMD_CANNOT_CREATE_WHY = "Cannot create {target}: {why}";
    CMD_REN_WITH_PATH = "The new name cannot have a drive or a directory.";
    CMD_DUPLICATE = "A duplicate file name exists: {file}";
    CMD_CANNOT_RENAME = "Cannot rename {file}: {why}";
    CMD_MOVE_SEVERAL = "Several files cannot move to one file name.";
    CMD_MOVE_EXISTS = "A file or directory named {name} exists already.";
    CMD_MOVE_DRIVES = "MOVE cannot move to another drive; use COPY and DEL.";
    CMD_CANNOT_MOVE = "Cannot move {file}: {why}";
    CMD_MOVED = "{count} file(s) moved.";
    CMD_INVALID_DATE_NAMED = "Invalid date: {value}";
    CMD_INVALID_PARAMETER_NAMED = "Invalid parameter: {value}";
    CMD_XCOPY_E = "/E needs /S.";
    CMD_CANNOT_ATTRIB = "Cannot change the attributes of {file}: {why}";
    CMD_TREE = "Directory PATH listing";
    CMD_TREE_PATH = "Path: {path}";
    CMD_TREE_DIRS = "Sub-directories:";
    CMD_TREE_FILES = "Files:";
    CMD_TREE_NONE = "None";
    CMD_CANNOT_OVERWRITE = "Cannot overwrite {file}: it is read-only, hidden or system (/O overwrites it).";
    CMD_CANNOT_COPY = "Cannot copy {file}: {why}";
    CMD_NO_REXX = "The REXX interpreter could not run.";
    CMD_DATE_NOW = "The current date is: {date}";
    CMD_DATE_ASK = "Enter the new date: ({order}) ";
    CMD_INVALID_DATE = "Invalid date.";
    CMD_TIME_NOW = "The current time is: {time}";
    CMD_TIME_ASK = "Enter the new time: ";
    CMD_INVALID_TIME = "Invalid time.";
    CMD_INVALID_DRIVE_NAMED = "Invalid drive specification.";
    CMD_VOL_NONE = " The volume in drive {drive} has no label.";
    CMD_VOL_LABEL = " The volume label in drive {drive} is {label}.";
    CMD_VOL_SERIAL = " The Volume Serial Number is {number}";
    CMD_LABEL_ASK = "Volume label (11 characters, ENTER for none)? ";
    CMD_LABEL_LONG = "The volume label is longer than 11 characters.";
    CMD_LABEL_CHARACTERS = "The volume label has characters a label cannot hold.";
    CMD_DRIVE_READ_ONLY = "Drive {drive}: is read-only.";
    CMD_DENIED = "Access is denied.";
    CMD_VERIFY_ON = "VERIFY is on.";
    CMD_VERIFY_OFF = "VERIFY is off.";
    CMD_ON_OR_OFF = "Must specify ON or OFF.";
    CMD_CODEPAGE = "Active code page: {codepage}";
    CMD_NO_CODEPAGE = "Code page {codepage} is not available.";
    CMD_INVALID_PARAMETER = "Invalid parameter.";
    CMD_HELP = "Available commands:";
    CMD_HELP_DIR = "List directory";
    CMD_HELP_CD = "Change directory";
    CMD_HELP_X = "Change drive";
    CMD_HELP_SET = "Show/set environment variable";
    CMD_HELP_ECHO = "Display text";
    CMD_HELP_TYPE = "Display file contents";
    CMD_HELP_MD = "Create directory";
    CMD_HELP_RD = "Remove directory";
    CMD_HELP_DEL = "Delete file";
    CMD_HELP_COPY = "Copy (or join) files";
    CMD_HELP_REN = "Rename files in place";
    CMD_HELP_MOVE = "Move files or a directory on one drive";
    CMD_HELP_XCOPY = "Copy files and directory trees";
    CMD_HELP_ATTRIB = "Show or change file attributes";
    CMD_HELP_TREE = "Show the directories (and files)";
    CMD_HELP_VOL = "Show the volume label and serial number";
    CMD_HELP_LABEL = "Show or change a drive's volume label";
    CMD_HELP_DATE = "Show or set the date (the session's clock)";
    CMD_HELP_TIME = "Show or set the time (the session's clock)";
    CMD_HELP_CHCP = "Show or change the code page";
    CMD_HELP_VERIFY = "Show or set the verify flag";
    CMD_HELP_DPATH = "Show, set or clear the data file search path";
    CMD_HELP_CLS = "Clear screen";
    CMD_HELP_VER = "Show version";
    CMD_HELP_KEYB = "Show or switch the keyboard layout (US UK GR FR SP IT SV SG)";
    CMD_HELP_REM = "Comment";
    CMD_HELP_ECHO_ON = "Show or hide the prompt and a script's lines";
    CMD_HELP_GOTO = "Go on after :label (in a script)";
    CMD_HELP_CALL = "Run a script and come back";
    CMD_HELP_SHIFT = "Move %1-%9 down by one (in a script)";
    CMD_HELP_SETLOCAL_ENDLOCAL = "Save / restore variables and directory (in a script)";
    CMD_HELP_PAUSE = "Wait for a key";
    CMD_HELP_PROMPT = "Set the prompt ($P path, $G >, $E ESC, $_ new line ...)";
    CMD_HELP_PATH = "Show, set or clear the program search path";
    CMD_HELP_DETACH = "Run a program in the background, without a console";
    CMD_HELP_START = "Start a session of its own";
    CMD_HELP_EXIT = "Exit shell";
    CMD_HELP_PROGRAM = "Run OS/2 executable";

    // DosGetMessage's own messages
    MSG_NO_FILE = "SYS0002: The message file {file} was not found.";
    MSG_UNREADABLE = "SYS0318: The message file {file} cannot be read.";
    MSG_BAD_FILE = "SYS0319: The message file {file} is not in Warpine's format.";
    MSG_NEWER_FILE = "SYS0319: The message file {file} needs a newer Warpine.";
    MSG_NO_MESSAGE = "SYS0317: Message {number} was not found in {file}.";
}

#[cfg(test)]
#[path = "."]
mod tests {
    use super::*;
    use crate::loader::codepage::{cp_decode, cp_encode};

    /// The resource compiler, which translates the applications' scripts.
    #[path = "rc.rs"]
    #[allow(dead_code)]
    mod rc;

    /// What has a PO file of its own: its script, and the list beside the
    /// script of the texts its C code shows.
    struct Module {
        name: &'static str,
        script: &'static str,
        list: &'static str,
    }
    const MODULES: &[Module] = &[
        Module { name: "textedit", script: "apps/textedit/textedit.rc", list: "texts.def" },
        Module { name: "config", script: "apps/config/config.rc", list: "texts.def" },
        Module { name: "wpshell", script: "apps/wpshell/wpshell.rc", list: "texts.def" },
        Module { name: "wpscls", script: "sdk/wps/wpscls.rc", list: "wptexts.def" },
    ];

    fn root() -> &'static std::path::Path { std::path::Path::new(env!("CARGO_MANIFEST_DIR")) }

    fn names(list: &str) -> Vec<LocaleName> { crate::settings::locale_names::languages(list) }

    #[test]
    fn each_text_has_its_translations_and_nothing_else_does() {
        for (locale, file) in FILES {
            let entries = po::parse(file).unwrap_or_else(|e| panic!("texts/{locale}/warpine.po: {e}"));
            let missing: Vec<_> = ALL.iter().filter(|t| !entries.iter().any(|e| e.english == t.0)).map(|t| t.0).collect();
            assert!(missing.is_empty(), "texts/{locale}/warpine.po has no translation of {missing:#?}");
            let unused: Vec<_> = entries.iter().filter(|e| !ALL.iter().any(|t| e.english == t.0)).map(|e| (e.line, &e.english)).collect();
            assert!(unused.is_empty(), "texts/{locale}/warpine.po translates what Warpine does not say: {unused:#?}");
        }
        assert_eq!(TRANSLATIONS.len(), FILES.len());
    }

    /// Every PO file of the tree, the applications' too.
    #[test]
    fn translations_keep_mnemonics_keys_and_values_and_fit_their_code_page() {
        let mut files = 0;
        for (locale, codepage) in [("zh_TW", 950), ("ja", 932)] {
            for file in std::fs::read_dir(format!("{}/texts/{locale}", env!("CARGO_MANIFEST_DIR"))).unwrap() {
                let path = file.unwrap().path();
                let entries = po::parse(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                for e in &entries {
                    let what = format!("{}:{}: {:?} as {:?}", path.display(), e.line, e.english, e.text);
                    assert_eq!(po::faults(&e.english, &e.text), [""; 0], "{what}");
                    let bytes = cp_encode(&e.text, codepage);
                    assert_eq!(cp_decode(&bytes, codepage), e.text, "{what}: code page {codepage}");
                    assert!(e.text.len() <= 254, "{what}: longer than a string resource");
                }
                files += 1;
            }
        }
        assert_eq!(files, 2 * std::fs::read_dir(format!("{}/texts/ja", env!("CARGO_MANIFEST_DIR"))).unwrap().count(), "each language has the same files");
    }

    /// Every application's script is wholly translated, and what its dialogs
    /// say has room where the English text had.
    #[test]
    fn the_applications_scripts_are_translated_and_their_dialogs_have_room() {
        let mut files: Vec<_> = std::fs::read_dir(root().join("texts/ja")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        let mut known: Vec<_> = MODULES.iter().map(|m| format!("{}.po", m.name)).chain(["warpine.po".to_string()]).collect();
        files.sort();
        known.sort();
        assert_eq!(files, known, "a PO file without its script here");
        let mut cut = Vec::new();
        for Module { name, script, .. } in MODULES {
            for locale in ["zh_TW", "ja"] {
                let po = root().join(format!("texts/{locale}/{name}.po"));
                let dialogs = rc::dialogs_of_translation(&root().join(script), &[root().join("sdk/include")], &po)
                    .unwrap_or_else(|e| panic!("{script} in {locale}:\n{e}"));
                for (id, data) in dialogs {
                    let d = crate::loader::res_templates::parse_dlg_template(&data, 0, &|b, cp| cp_decode(b, cp), &|a| format!("#{a}")).expect("a dialog");
                    cut.extend(d.items.iter().filter(|i| !has_room(i)).map(|i| format!("{script}, dialog {id}, control {}, {locale}: {:?}", i.id, i.text)));
                }
            }
        }
        assert!(cut.is_empty(), "texts wider than their controls:\n{}", cut.join("\n"));
    }

    /// The strings of C source `text` but those it prints, each with its line
    /// and what comes before it in its statement; comments left out.
    fn strings_of(text: &str) -> Vec<(usize, String, String)> {
        let mut found = Vec::new();
        let (mut statement, mut comment) = (String::new(), false);
        for (n, line) in text.lines().enumerate() {
            let b = line.as_bytes();
            let mut i = 0;
            while i < b.len() {
                if comment {
                    comment = !line.as_bytes()[i..].starts_with(b"*/");
                    i += if comment { 1 } else { 2 };
                } else if b[i..].starts_with(b"/*") {
                    comment = true;
                    i += 2;
                } else if b[i] == b'\'' {
                    i += if b.get(i + 1) == Some(&b'\\') { 4 } else { 3 };
                } else if b[i] == b'"' {
                    let end = (i + 1..b.len()).scan(false, |escaped, k| {
                        let ends = b[k] == b'"' && !*escaped;
                        *escaped = b[k] == b'\\' && !*escaped;
                        Some((k, ends))
                    }).find(|(_, ends)| *ends).map_or(b.len(), |(k, _)| k);
                    let printed = statement.match_indices("printf(").any(|(k, _)| !statement[..k].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
                    if !printed { found.push((n + 1, line[i + 1..end].to_string(), statement.clone())); }
                    i = end + 1;
                    statement.push('"');
                } else {
                    if b[i] == b';' { statement.clear() } else { statement.push(b[i] as char) }
                    i += 1;
                }
            }
        }
        found
    }

    /// The C sources beside `module`'s script, by name.
    fn sources(module: &Module) -> Vec<(String, String)> {
        let folder = root().join(module.script).parent().unwrap().to_path_buf();
        let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "c")).collect();
        files.sort();
        files.iter().map(|f| (f.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(f).unwrap())).collect()
    }

    /// The English texts of `module`'s list, as the C code writes them.
    fn listed(module: &Module) -> Vec<String> {
        let list = std::fs::read_to_string(root().join(module.script).with_file_name(module.list)).unwrap();
        list.lines().filter(|l| l.contains("TEXT( ")).map(|l| l[l.find('"').unwrap() + 1..l.rfind('"').unwrap()].to_string()).collect()
    }

    /// The applications show nothing from their code that is no text of
    /// theirs: a string of words is in their list, or is printed.
    #[test]
    fn the_applications_code_has_no_text_beside_its_list() {
        // The profile's keys, names of fonts, applications and objects, what
        // the Shell's one printed line says of its start, and a command to
        // type.
        const NO_TEXTS: &[(&str, &[&str])] = &[
            ("textedit", &["Recent", "Encoding", "Toolbar", "IBM Plex Mono"]),
            ("config", &["(warpine --settings deny-grant, allow-grant, forget-grant)\\r\\n"]),
            ("wpshell", &["Colors", "Wallpapers", "Aa", "Unknown", "Recording", "Restore", "IBM Plex Serif Bold Italic", "Warpine",
                          "Text Editor", "System Setup", "Trash Bin", "Printer", "S%lu", ", archived (%lu)", "%lu programs of the last session not restored (Restore=never)",
                          "%lu programs of the last session not restored", "%lu of %lu programs of the last session restored"]),
            // The classes' names, which name new files, and what the
            // .TYPE attribute holds.
            ("wpscls", &["Create", "Recovery", "Timeout", "Data file", "Disk", "Folder", "Unknown", "Plain Text", "Metafile", "OS/2 Command File",
                         "DOS Command File", "Executable", "Bit map", "Binary Data", "Dynamic Link Library", "C Code", "Pascal Code", "BASIC Code",
                         "COBOL Code", "FORTRAN Code", "Assembler Code", "Library", "Resource File", "Object Code", r"C:\\Trash Bin", "OBJECT_FROM_PREC finds the object"]),
        ];
        // Two words, or one written as a name in a table is.
        let is_text = |s: &str| {
            let words = s.split(|c: char| !c.is_alphabetic()).filter(|w| w.len() > 1 && w[1..].chars().all(char::is_lowercase)).count();
            let plain = s.chars().all(|c| c.is_alphabetic() || " (),.':!?%~".contains(c));
            words > 1 && s.contains(' ') || words == 1 && plain && s.starts_with(char::is_uppercase)
        };
        let mut missing = Vec::new();
        for module in MODULES {
            let listed = listed(module);
            let names = NO_TEXTS.iter().find(|(m, _)| *m == module.name).unwrap().1;
            // The Shell's answers to a package and the classes' checks of
            // themselves are for the programmer; they begin in lower case.
            let reasons = matches!(module.name, "wpshell" | "wpscls");
            for (file, source) in sources(module) {
                missing.extend(strings_of(&source).into_iter()
                    .filter(|(_, s, _)| is_text(s) && !names.contains(&s.as_str()) && !s.starts_with("WrpWPS:") && !listed.contains(s) && !(reasons && s.starts_with(char::is_lowercase)))
                    .map(|(line, s, _)| format!("{file}:{line}: {s:?}")));
            }
        }
        assert!(missing.is_empty(), "in no list of texts:\n{}", missing.join("\n"));
    }

    /// The classes find their texts by the English one: each of the list is
    /// in the code, and is looked up there, by TR or by what makes the
    /// controls and menu items.
    #[test]
    fn the_classes_look_their_texts_up() {
        const LOOKED_UP: &[&str] = &["TR(", "entry(", "radio(", "group(", "list_box(", "date_text(", "insert_item(", "insert_submenu("];
        // Tables, which are looked up where they are used, and a check's name.
        const TABLES: &[&str] = &["] = {", "field(", "WRP_WPS_CHECK("];
        // Titles, which are names on the disk too (wrp_wps_shown_title), a
        // #define's and a setup string's word.
        const OTHERWISE: &[&str] = &["(none)", "Trash Bin", "Desktop", "Drives", "Program", "Settings"];
        let module = MODULES.iter().find(|m| m.name == "wpscls").unwrap();
        let listed = listed(module);
        let (mut found, mut plain) = (std::collections::HashSet::new(), Vec::new());
        for (file, source) in sources(module) {
            for (line, s, before) in strings_of(&source) {
                if !listed.contains(&s) { continue; }
                if !LOOKED_UP.iter().chain(TABLES).any(|f| before.contains(f)) && !OTHERWISE.contains(&s.as_str()) { plain.push(format!("{file}:{line}: {s:?}")); }
                found.insert(s);
            }
        }
        assert!(plain.is_empty(), "shown in English only:\n{}", plain.join("\n"));
        // The titles of objects the Shell makes, and wpsint.h's.
        let unused: Vec<_> = listed.iter().filter(|t| !found.contains(*t) && !["Text Editor", "Drive %c", "Find results", "Printer"].contains(&t.as_str())).collect();
        assert!(unused.is_empty(), "in {} but not in the code: {unused:#?}", module.list);
    }

    /// The buttons and lists the Shell's C code makes narrower than a page:
    /// their English texts, and the pels each leaves for one.
    #[test]
    fn the_shells_small_controls_have_room() {
        use crate::gui::font::{text_width, FontSpec};
        /// The edges of a push button; the box or circle before a text.
        const EDGES: i32 = 8;
        const BEFORE_TEXT: i32 = 18;
        /// Half a Settings page, and a third of one.
        const HALF: i32 = 145;
        const THIRD: i32 = 100;
        let small: [(&str, i32, &[&str]); 9] = [
            ("wpscls", 80 - EDGES, &["Find...", "OK", "Cancel"]),       // wpsettings.c's FIND_CX, wppick.c's PICK_BUTTON_CX
            ("wpscls", 72 - EDGES, &["~Find", "Cancel"]),               // wpfind.c's FIND_BUTTON_CX
            ("wpscls", 64 - EDGES, &["~Add"]),                          // HISTORY_ADD_CX
            ("wpscls", HALF - BEFORE_TEXT, &["Archived", "Read only", "Hidden", "System"]),
            ("wpscls", HALF, &["Available programs:", "Open as:", "Available types:", "Current types:", "Add", "Remove"]),
            ("wpscls", THIRD - BEFORE_TEXT, &["Icon view", "Details view", "Both views"]),
            ("wpshell", 80 - EDGES, &["OK", "Cancel", "~Open", "~Add...", "C~hange"]),  // palette.c, recovery.c, wpshell.c
            ("wpshell", 84 - BEFORE_TEXT, &["~Centred", "~Tiled", "~Scaled", "~Fill"]),
            ("wpshell", 96 - EDGES, &["Apply ~to..."]),
        ];
        let mut cut = Vec::new();
        for locale in ["zh_TW", "ja"] {
            for (module, room, texts) in small {
                let file = std::fs::read_to_string(root().join(format!("texts/{locale}/{module}.po"))).unwrap();
                let entries = po::parse(&file).unwrap();
                for english in texts {
                    let entry = entries.iter().find(|e| e.english == *english).unwrap_or_else(|| panic!("{module} has no {english:?}"));
                    for text in [&entry.english, &entry.text] {
                        let width = text_width(&text.replace('~', ""), FontSpec::system());
                        if width > room { cut.push(format!("{locale}: {text:?} is {width} pels wide, of {room}")); }
                    }
                }
            }
        }
        assert!(cut.is_empty(), "wider than their controls:\n{}", cut.join("\n"));
    }

    /// The Settings pages' texts are on one line of a page about this wide,
    /// in pels: neither they nor their translations are wider.
    #[test]
    fn the_classes_texts_have_room() {
        use crate::gui::font::{text_width, FontSpec};
        const PAGE: i32 = 310;
        let width = |t: &str| text_width(&t.replace('~', ""), FontSpec::system());
        let mut wide = Vec::new();
        for locale in ["zh_TW", "ja"] {
            let file = std::fs::read_to_string(root().join(format!("texts/{locale}/wpscls.po"))).unwrap();
            // A message box breaks its lines.
            let one_line = po::parse(&file).unwrap().into_iter().filter(|e| !e.english.ends_with(['.', '?']));
            wide.extend(one_line.flat_map(|e| [e.english, e.text]).filter(|t| width(t) > PAGE).map(|t| format!("{locale}: {t:?}")));
        }
        assert!(wide.is_empty(), "wider than a page:\n{}", wide.join("\n"));
    }

    /// Whether a button's or a static control's text fits it.
    fn has_room(i: &crate::loader::res_templates::DlgItem) -> bool {
        use crate::gui::font::{metrics, text_width, FontSpec};
        const WC_BUTTON: &str = "#3";
        const WC_STATIC: &str = "#5";
        const DT_WORDBREAK: u32 = 0x4000;
        const BS_PRIMARY: u32 = 0xF;
        /// The box or circle before a button's text, and the edges of a
        /// push button.
        const BEFORE_TEXT: i32 = 18;
        const EDGES: i32 = 8;
        let around = match i.class_name.as_str() {
            WC_BUTTON => if i.style & BS_PRIMARY == 0 { EDGES } else { BEFORE_TEXT },
            WC_STATIC => 0,
            _ => return true,
        };
        let face = metrics(FontSpec::system());
        let px = |du: i16, unit: i32, of: i32| i32::from(du) * unit / of;
        let room = px(i.cx, face.avg_char_width, 4) - around;
        let lines = if i.style & DT_WORDBREAK != 0 { (px(i.cy, face.line_height, 8) / face.line_height).max(1) } else { 1 };
        // A line broken at a word leaves some room; Chinese and Japanese
        // break anywhere.
        i.text.split('\n').map(|t| text_width(&t.replace('~', ""), FontSpec::system()).div_euclid(room.max(1)) + 1).sum::<i32>() <= lines
    }

    #[test]
    fn a_text_is_shown_in_the_first_language_that_has_it() {
        assert_eq!(CANCEL.shown(), "Cancel", "no language said");
        for (list, text) in [("zh_TW:ja_JP", "取消"), ("ja", "キャンセル"), ("ja_JP:zh_TW", "キャンセル"), ("de_DE:ja_JP", "キャンセル"), ("en_US:ja_JP", "Cancel"),
                             ("en_GB:zh_TW", "Cancel"), ("de_DE", "Cancel"), ("zh_HK", "取消"), ("zh_CN:ja", "キャンセル")] {
            assert_eq!(CANCEL.shown_in(&names(list)), text, "{list}");
        }
        let in_codepage = |cp: u32| move |t: &str| cp_decode(&cp_encode(t, cp), cp) == t;
        let list = names("ja:zh_TW");
        assert_eq!([932, 950, 437].map(|cp| CANCEL.first(&list, &in_codepage(cp))), ["キャンセル", "キャンセル", "Cancel"]);
    }

    #[test]
    fn values_are_put_in_once() {
        assert_eq!(fill("{a} and {b}, {a}", &[("a", &"{b}"), ("b", &2)]), "{b} and 2, {b}");
        assert_eq!(fill("{no} {", &[("a", &1)]), "{no} {");
        assert_eq!(fill("plain", &[]), "plain");
    }
}
