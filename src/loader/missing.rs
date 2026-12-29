// SPDX-License-Identifier: GPL-3.0-or-later
//! What a module imports and Warpine does not have (ADR-0245): a call, a
//! module's export, or the whole module.
//!
//! A WE module is refused before its first instruction, with all that is
//! missing in one message. A 32-bit program starts, as OS/2 programs often
//! import calls they never make: each missing import gets a thunk of its
//! own past the modules' (`MISSING_BASE`), and calling it ends the program
//! as an error it did not handle does, naming the call. With
//! `WARPINE_MISSING_CALLS=fail` the call answers with an error instead.

use std::collections::{HashMap, HashSet};

use super::constants::*;
use super::crash_dump::CrashContext;
use super::lx_loader::DllLoadError;
use super::mutex_ext::MutexExt;
use super::{api_registry, api_trace, descriptors, we_exec, Loader};
use crate::lx::header::FixupTarget;
use crate::lx::LxFile;

/// The setting `calls.missing`: `stop` (the default) or `fail`.
pub(crate) const MISSING_CALLS_ENV: &str = "WARPINE_MISSING_CALLS";
const FAIL: &str = "fail";
/// The longest name of a module or an export a message shows.
const MAX_NAME_SHOWN: usize = 80;
/// The most lines of one kind a refusal has.
const MAX_LINES: usize = 40;
/// The most missing imports of a file that are looked at: a file can name
/// millions, and each keeps its names. As many as there are thunks.
const MAX_MISSING: usize = MISSING_SLOTS as usize;

/// The public names of ordinals (`doc/compat/*.tsv`), by module and
/// ordinal: build.rs.
mod public_names {
    include!(concat!(env!("OUT_DIR"), "/public_names.rs"));
}

/// What an import names in its module.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Entry { Ordinal(u32), Name(String) }

/// Why an import leads nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// One of Warpine's own modules, without that call.
    NoCall,
    /// A module that was loaded, without that export.
    NoExport,
    /// The module was not found.
    NoModule,
    /// The module is being loaded: it imports this one in turn.
    Circle,
}

impl Why {
    /// As a crash report says it after the call's name.
    pub fn words(self) -> &'static str {
        match self {
            Why::NoCall => concat!("which Warpine ", env!("CARGO_PKG_VERSION"), " does not have"),
            Why::NoExport => "which its module does not have",
            Why::NoModule => "whose module was not found",
            Why::Circle => "whose module needs its caller's in turn, which Warpine cannot load",
        }
    }
}

/// An import that leads nowhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Missing { module: String, entry: Entry, pub why: Why }

/// `name` out of a program's file, as a message shows it: no control or
/// direction characters, and no more than [`MAX_NAME_SHOWN`].
fn shown(name: &str) -> String {
    if name.is_empty() { return "?".into(); }
    name.chars().take(MAX_NAME_SHOWN).map(|c| if c.is_ascii_graphic() { c } else { '?' }).collect()
}

/// The file name `name` as a message shows it: letters of any script stay,
/// a control or direction character does not.
fn shown_file(name: &str) -> String {
    name.chars().map(|c| if c.is_alphanumeric() || c.is_ascii_graphic() || c == ' ' { c } else { '?' }).collect()
}

/// The name of `module`'s call `ordinal`: Warpine's own, or the public one.
fn name_of(module: &str, ordinal: u32) -> Option<&'static str> {
    let own = module_base(module).and_then(|base| base.checked_add(ordinal)).and_then(api_registry::find).map(|e| e.name);
    own.or_else(|| {
        let names = public_names::PUBLIC_NAMES;
        names.binary_search_by(|&(m, o, _)| (m, o).cmp(&(module, ordinal))).ok().map(|i| names[i].2)
    })
}

impl Missing {
    /// Any of those that share the last thunk.
    fn one_of_many() -> Missing { Missing { module: String::new(), entry: Entry::Name(String::new()), why: Why::NoCall } }

    /// `PMGPI.366 GpiCorrelateChain`, `MYLIB.7`, `MYLIB.Open`.
    pub(crate) fn call(&self) -> String {
        if *self == Self::one_of_many() { return "one of its many missing calls".into(); }
        let module = shown(&self.module);
        match &self.entry {
            Entry::Name(name) => format!("{module}.{}", shown(name)),
            Entry::Ordinal(n) => match name_of(&self.module, *n) {
                Some(name) => format!("{module}.{n} {name}"),
                None => format!("{module}.{n}"),
            },
        }
    }

    /// The error of a module that needs it.
    fn code(&self) -> u32 {
        match (self.why, &self.entry) {
            (Why::NoModule, _) => ERROR_FILE_NOT_FOUND,
            (Why::Circle, _) => ERROR_MOD_NOT_FOUND,
            (_, Entry::Ordinal(_)) => ERROR_INVALID_ORDINAL,
            (_, Entry::Name(_)) => ERROR_PROC_NOT_FOUND,
        }
    }

    /// What the call answers with `calls.missing = "fail"`: an error code
    /// from the modules that give one, else 0, a BOOL's or a handle's
    /// failure (LIBUNI has both).
    fn failure(&self) -> u32 {
        match &self.entry {
            _ if api_trace::returns_a_code(&self.module) => ERROR_INVALID_FUNCTION,
            Entry::Ordinal(n) if self.module == "LIBUNI" => super::libuni::unbuilt(LIBUNI_BASE.saturating_add(*n)),
            _ => 0,
        }
    }
}

/// The message that refuses `owner`, which needs `missing`.
fn refusal(owner: &str, missing: &[Missing]) -> String {
    let owner = shown_file(owner);
    let lines = |of: &[Why], line: &dyn Fn(&Missing) -> String| -> Vec<String> {
        // A file can name very many: each looked up, not compared with all.
        let mut seen = HashSet::new();
        let mut out: Vec<String> = missing.iter().filter(|m| of.contains(&m.why)).map(line).filter(|text| seen.insert(text.clone())).collect();
        let more = out.len().saturating_sub(MAX_LINES);
        out.truncate(MAX_LINES);
        if more > 0 { out.push(format!("and {more} more")); }
        out
    };
    let mut parts = Vec::new();
    let mut part = |head: String, lines: Vec<String>, end: &str| {
        if !lines.is_empty() { parts.push(format!("{owner} needs {head}:\n  {}{end}", lines.join("\n  "))); }
    };
    part(format!("calls that Warpine {} does not have", env!("CARGO_PKG_VERSION")), lines(&[Why::NoCall], &Missing::call), "\nA newer Warpine may have them.");
    part("what its modules do not have".into(), lines(&[Why::NoExport], &Missing::call), "");
    part("modules that cannot be loaded".into(), lines(&[Why::NoModule, Why::Circle], &|m| {
        format!("{}.DLL, {}", shown(&m.module), if m.why == Why::Circle { "which needs it in turn" } else { "which was not found" })
    }), "");
    parts.join("\n")
}

/// The thunk of every missing import past the first `LAST_SLOT`.
const LAST_SLOT: u32 = MISSING_SLOTS - 1;

/// The missing imports of a process, each with its thunk.
#[derive(Debug)]
pub(crate) struct Imports {
    /// Calling one answers with an error instead of ending the program.
    pub fails: bool,
    list: Vec<Missing>,
    places: HashMap<(String, Entry), u32>,
}

impl Default for Imports {
    fn default() -> Self {
        let fails = std::env::var(MISSING_CALLS_ENV).is_ok_and(|v| v.eq_ignore_ascii_case(FAIL));
        Imports { fails, list: Vec::new(), places: HashMap::new() }
    }
}

impl Imports {
    /// The ordinal of `missing`'s thunk, the same each time. The last one
    /// is all others' once the rest are taken, and names none of them.
    fn place(&mut self, missing: Missing) -> u32 {
        let key = (missing.module.clone(), missing.entry.clone());
        if let Some(&at) = self.places.get(&key) { return at; }
        let index = self.list.len() as u32;
        if index >= LAST_SLOT { return MISSING_BASE + LAST_SLOT; }
        self.list.push(missing);
        self.places.insert(key, MISSING_BASE + index);
        MISSING_BASE + index
    }
}

/// Whether a program has the call behind thunk `ordinal`: a WE one, or a
/// 32-bit one.
pub(crate) fn has_call(we: bool, ordinal: u32) -> bool {
    if we { return we_exec::route(ordinal) != we_exec::Route::Unavailable; }
    api_registry::find(ordinal).is_some() || descriptors::is_sub_dispatched(ordinal) || api_registry::retired(ordinal).is_some()
}

/// The module of `lx` an import names (`""` for one the file does not list).
pub(crate) fn module_of(lx: &LxFile, target: &FixupTarget) -> String {
    let (FixupTarget::ExternalOrdinal { module_ordinal, .. } | FixupTarget::ExternalName { module_ordinal, .. }) = target else { return String::new() };
    // In any case, as OS/2's (LIBCN0.DLL imports `doscalls`).
    lx.imported_modules.get(usize::from(*module_ordinal).wrapping_sub(1)).map(|m| m.to_ascii_uppercase()).unwrap_or_default()
}

/// What an import of `lx` names in its module.
pub(crate) fn entry_of(lx: &LxFile, target: &FixupTarget) -> Entry {
    match target {
        FixupTarget::ExternalOrdinal { proc_ordinal, .. } => Entry::Ordinal(*proc_ordinal),
        FixupTarget::ExternalName { proc_name_offset, .. } => Entry::Name(lx.get_proc_name(*proc_name_offset).unwrap_or_default()),
        FixupTarget::Internal { .. } | FixupTarget::InternalEntry { .. } => Entry::Name(String::new()),
    }
}

/// The calls of Warpine's own modules that the WE module `lx` needs and
/// WE programs do not have, before it is loaded: `DosExecPgm`'s answer
/// about a program, and what to say of it.
pub(crate) fn refused_program(name: &str, lx: &LxFile) -> Option<(u32, String)> {
    lx.we.as_ref()?;
    let missing: Vec<Missing> = super::lx_fixup::imports(lx).into_iter().filter_map(|t| {
        let (module, entry) = (module_of(lx, t), entry_of(lx, t));
        module_base(&module)?;
        descriptors::builtin_ordinal(&module, &entry).filter(|&o| has_builtin(true, &module, o)).is_none()
            .then_some(Missing { module, entry, why: Why::NoCall })
    }).take(MAX_MISSING).collect();
    Some((missing.first()?.code(), refusal(name, &missing)))
}

/// Whether Warpine's own `module` has `ordinal`, a call or data.
fn has_builtin(we: bool, module: &str, ordinal: u32) -> bool {
    let data = module == "SOM" && (super::som::SOM_FIRST_DATA..=super::som::SOM_LAST_DATA).contains(&ordinal);
    let in_range = ordinal != 0 && ordinal < descriptors::builtin_ordinal_limit(module);
    in_range && (data || !we && descriptors::is_absolute_import(module, ordinal)
        || module_base(module).is_some_and(|base| has_call(we, base + ordinal)))
}

impl Loader {
    /// The address import `entry` of `module` (in capitals) leads to, or
    /// why it leads nowhere.
    pub(crate) fn find_import(&self, module: &str, entry: &Entry) -> Result<u32, Why> {
        if module_base(module).is_some() {
            let ordinal = descriptors::builtin_ordinal(module, entry).filter(|&o| has_builtin(self.is_we(), module, o)).ok_or(Why::NoCall)?;
            return Ok(self.resolve_import(module, ordinal) as u32);
        }
        let modules = self.shared.dll_mgr.lock_or_recover();
        match entry {
            Entry::Ordinal(n) => modules.resolve_ordinal(module, *n),
            Entry::Name(name) => modules.resolve_name(module, name),
        }.ok_or_else(|| if modules.find_by_name(module).is_some() { Why::NoExport } else { Why::NoModule })
    }

    /// Look at what module `lx`, `owner`, imports, its own modules loaded
    /// but those in `loading`, which are being loaded: a WE module that
    /// needs what is missing is refused, a 32-bit one goes on, the log
    /// naming it.
    pub(crate) fn check_imports(&self, owner: &str, lx: &LxFile, loading: &HashSet<String>) -> Result<(), DllLoadError> {
        let mut missing = Vec::new();
        for target in super::lx_fixup::imports(lx) {
            let (module, entry) = (module_of(lx, target), entry_of(lx, target));
            let Err(why) = self.find_import(&module, &entry) else { continue };
            let why = if why == Why::NoModule && loading.contains(&module) { Why::Circle } else { why };
            missing.push(Missing { module, entry, why });
            if missing.len() == MAX_MISSING { break; }
        }
        let Some(first) = missing.first() else { return Ok(()) };
        if self.is_we() { return Err(DllLoadError::new(first.code(), refusal(owner, &missing)).of(&first.module)); }
        log::warn!("{}", refusal(owner, &missing));
        // With the reasons known here, before the fixups ask for them.
        let mut imports = self.shared.missing_imports.lock_or_recover();
        for m in missing { imports.place(m); }
        Ok(())
    }

    /// The address an import gets that leads nowhere: its own thunk, past
    /// the modules'.
    pub(crate) fn missing_import(&self, module: String, entry: Entry, why: Why) -> u32 {
        MAGIC_API_BASE as u32 + self.shared.missing_imports.lock_or_recover().place(Missing { module, entry, why })
    }

    /// The missing import behind thunk `ordinal`, if it is one.
    fn missing_at(&self, ordinal: u32) -> Option<Missing> {
        let index = ordinal.checked_sub(MISSING_BASE)?;
        let imports = self.shared.missing_imports.lock_or_recover();
        if index == LAST_SLOT && imports.list.len() as u32 == LAST_SLOT { return Some(Missing::one_of_many()); }
        imports.list.get(index as usize).cloned()
    }

    /// The program called thunk `ordinal`: how it ends, when that is a
    /// missing import's and the program is to end there.
    pub(crate) fn missing_call(&self, ordinal: u32) -> Option<CrashContext> {
        let missing = self.missing_at(ordinal)?;
        if self.shared.missing_imports.lock_or_recover().fails { return None; }
        Some(CrashContext::MissingCall { call: missing.call(), why: missing.why })
    }

    /// The answer of the missing import behind `ordinal`, where it answers.
    pub(crate) fn missing_answer(&self, ordinal: u32) -> Option<u32> {
        let missing = self.missing_at(ordinal)?;
        log::warn!("{} was called: Warpine does not have it", missing.call());
        Some(missing.failure())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing(module: &str, entry: Entry, why: Why) -> Missing { Missing { module: module.into(), entry, why } }

    #[test]
    fn a_missing_call_is_named() {
        let call = |module, entry| missing(module, entry, Why::NoCall).call();
        assert_eq!(call("PMGPI", Entry::Ordinal(366)), "PMGPI.366 GpiCorrelateChain");
        assert_eq!(call("DOSCALLS", Entry::Ordinal(981)), "DOSCALLS.981 DosOpenL");
        assert_eq!(call("MYLIB", Entry::Ordinal(7)), "MYLIB.7");
        assert_eq!(call("MYLIB", Entry::Name("Open".into())), "MYLIB.Open");
        assert_eq!(call("", Entry::Name("a\x1b[2J\u{202e}".into())), "?.a?[2J?", "nothing a terminal takes for a command");
    }

    #[test]
    fn a_refusal_names_everything_once() {
        let text = refusal("TOOL.EXE", &[
            missing("PMGPI", Entry::Ordinal(366), Why::NoCall), missing("MYLIB", Entry::Ordinal(1), Why::NoModule),
            missing("MYLIB", Entry::Ordinal(2), Why::NoModule), missing("OTHER", Entry::Name("Gone".into()), Why::NoExport),
            missing("BACK", Entry::Ordinal(2), Why::Circle)]);
        assert_eq!(text, format!("TOOL.EXE needs calls that Warpine {} does not have:\n  PMGPI.366 GpiCorrelateChain\nA newer Warpine may have them.\n\
            TOOL.EXE needs what its modules do not have:\n  OTHER.Gone\n\
            TOOL.EXE needs modules that cannot be loaded:\n  MYLIB.DLL, which was not found\n  BACK.DLL, which needs it in turn", env!("CARGO_PKG_VERSION")));
        let many: Vec<Missing> = (0..100).map(|n| missing("MYLIB", Entry::Ordinal(n), Why::NoExport)).collect();
        assert!(refusal("A", &many).ends_with("\n  and 60 more"));
        // Neither the file's own name reaches the terminal as it is.
        assert!(refusal("\u{202e}\x1b[2J\u{e4}.EXE", &many).starts_with("??[2J\u{e4}.EXE needs "));
    }

    /// A file that names a million calls is refused at once, and what is
    /// kept of them is bounded.
    #[test]
    fn a_file_that_needs_a_million_calls_is_soon_refused() {
        use crate::lx::header::{FixupTarget, LxFixupRecord};
        let record = |n: u32| LxFixupRecord { source_type: 0x07, target_flags: 0, source_offsets: vec![0], additive: None,
                                         target: FixupTarget::ExternalOrdinal { module_ordinal: 1, proc_ordinal: 100_000 + n } };
        let lx = LxFile {
            header: Default::default(), object_table: vec![], page_map: vec![], fixup_page_table: vec![],
            fixup_records_by_page: vec![(0..1_000_000).map(record).collect()],
            resources: vec![], imported_modules: vec!["DOSCALLS".into()], import_procedure_names: vec![], exports: vec![],
            nonresident_names: vec![], resident_names: vec![],
            we: Some(crate::lx::we::WeExtension { cpu_level: 1, image_base: 0x10000, stack_reserve: 0, stack_commit: 0, unwind_object: 0 }),
        };
        let (code, text) = refused_program("MANY.EXE", &lx).expect("refused");
        assert_eq!((code, text.lines().count()), (ERROR_INVALID_ORDINAL, MAX_LINES + 3));
        assert_eq!(missing("DOSCALLS", Entry::Name("DosNoSuch".into()), Why::NoCall).code(), ERROR_PROC_NOT_FOUND, "one needed by its name");
        assert!(text.contains(&format!("\n  and {} more\n", MAX_MISSING - MAX_LINES)), "{text}");
        let l = Loader::new_mock();
        l.check_imports("MANY.EXE", &lx, &HashSet::new()).expect("a 32-bit program goes on");
        assert_eq!(l.shared.missing_imports.lock_or_recover().list.len() as u32, LAST_SLOT);
    }

    #[test]
    fn each_missing_import_has_its_own_thunk_until_they_are_taken() {
        let mut imports = Imports { fails: false, list: Vec::new(), places: HashMap::new() };
        let one = missing("A", Entry::Ordinal(1), Why::NoModule);
        assert_eq!(imports.place(one.clone()), MISSING_BASE);
        assert_eq!(imports.place(missing("A", Entry::Ordinal(2), Why::NoModule)), MISSING_BASE + 1);
        assert_eq!(imports.place(one), MISSING_BASE);
        for n in 0..MISSING_SLOTS { imports.place(missing("B", Entry::Ordinal(n), Why::NoModule)); }
        assert_eq!(imports.place(missing("C", Entry::Ordinal(1), Why::NoModule)), MISSING_BASE + LAST_SLOT);
        assert_eq!(imports.list.len() as u32, LAST_SLOT);
        // The shared one names no call: any it named would be a wrong one.
        let l = Loader::new_mock();
        *l.shared.missing_imports.lock_or_recover() = imports;
        let called = |ordinal| match l.missing_call(ordinal) { Some(CrashContext::MissingCall { call, .. }) => Some(call), _ => None };
        assert_eq!(called(MISSING_BASE + LAST_SLOT).as_deref(), Some("one of its many missing calls"));
        assert_eq!(called(MISSING_BASE + LAST_SLOT - 1), Some(format!("B.{}", LAST_SLOT - 3)));
        assert_eq!(called(MISSING_BASE + MISSING_SLOTS), None);
    }

    /// A 32-bit program's missing calls: each with its thunk, which ends
    /// the program, or answers with an error where that is set.
    #[test]
    fn a_missing_import_stops_or_fails() {
        let l = Loader::new_mock();
        l.shared.missing_imports.lock_or_recover().fails = false;
        let find = |module: &str, entry: Entry| l.find_import(module, &entry).map_err(|why| l.missing_import(module.into(), entry.clone(), why));
        assert_eq!(find("DOSCALLS", Entry::Ordinal(234)), Ok(MAGIC_API_BASE as u32 + 234));
        assert_eq!(find("KBDCALLS", Entry::Name("KBDFLUSHBUFFER".into())), Ok(MAGIC_API_BASE as u32 + KBDCALLS_BASE + 13));
        assert_eq!(find("DOSCALLS", Entry::Ordinal(DOSCALLS_DOS32TIB)), Ok(u32::from(TIB_SEL)), "a value, no call");
        let at = |r: Result<u32, u32>| r.unwrap_err() - MAGIC_API_BASE as u32;
        for (module, entry, call, why, failure) in [
            ("PMGPI", Entry::Ordinal(366), "PMGPI.366 GpiCorrelateChain", Why::NoCall, 0),
            ("PMWIN", Entry::Ordinal(5000), "PMWIN.5000", Why::NoCall, 0),
            ("PMSPL", Entry::Name("SplSetJob".into()), "PMSPL.SplSetJob", Why::NoCall, ERROR_INVALID_FUNCTION),
            ("DOSCALLS", Entry::Name("DosNoSuch".into()), "DOSCALLS.DosNoSuch", Why::NoCall, ERROR_INVALID_FUNCTION),
            ("MYLIB", Entry::Ordinal(3), "MYLIB.3", Why::NoModule, 0)] {
            let ordinal = at(find(module, entry));
            assert!((MISSING_BASE..STUB_AREA_SIZE).contains(&ordinal), "{call}");
            let Some(CrashContext::MissingCall { call: named, why: because }) = l.missing_call(ordinal) else { panic!("{call} goes on") };
            assert_eq!((named.as_str(), because), (call, why));
            assert_eq!(l.missing_answer(ordinal), Some(failure), "{call}");
        }
        assert!(l.missing_call(234).is_none() && l.missing_call(STUB_AREA_SIZE - 1).is_none());
        l.shared.missing_imports.lock_or_recover().fails = true;
        assert!(l.missing_call(MISSING_BASE).is_none());
        let locale = at(find("LIBUNI", Entry::Ordinal(152)));
        assert_ne!(l.missing_answer(locale), Some(0), "UniMakeUserLocale: 0 would be a success");
    }

    /// Every call of the def is there for 32-bit programs, so that none is
    /// taken for missing, and every one for WE programs but those that
    /// `targets/missing_calls.toml` answers for.
    #[test]
    fn what_is_there_is_what_the_def_lists() {
        let toml = include_str!("../../targets/missing_calls.toml");
        let mut answered: HashSet<&str> = toml.split("\n[WE]\n").nth(1).and_then(|t| t.split("\n[").next()).expect("a table [WE]")
            .lines().filter_map(|l| l.split_once(" = ")).map(|(name, _)| name).collect();
        let modules: HashSet<&str> = answered.iter().copied().filter(|n| !n.contains('.')).collect();
        let (mut used, mut silent) = (HashSet::new(), Vec::new());
        for line in include_str!("../../targets/os2api.def").lines() {
            let mut words = line.split_whitespace();
            let Some((module, ordinal)) = words.next().and_then(|w| w.split_once('.')) else { continue };
            let (Ok(ordinal), Some(name)) = (ordinal.parse::<u32>(), words.next()) else { continue };
            assert!(has_builtin(false, module, ordinal), "{line}: missing for 32-bit programs");
            if has_builtin(true, module, ordinal) { continue; }
            if modules.contains(module) { used.insert(module); continue; }
            let key = format!("{module}.{name}");
            if !answered.remove(key.as_str()) { silent.push(key); }
        }
        assert!(silent.is_empty(), "WE programs lack these, and [WE] does not say why: {silent:?}");
        answered.retain(|n| !used.contains(n));
        assert!(answered.is_empty(), "[WE] answers for what WE programs have: {answered:?}");
    }
}
