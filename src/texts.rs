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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::codepage::{cp_decode, cp_encode};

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
