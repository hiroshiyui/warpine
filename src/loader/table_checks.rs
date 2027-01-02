// SPDX-License-Identifier: GPL-3.0-or-later
//! The consistency checks of the kernel's tables (ADR-0193 rule 8): in debug
//! builds each table's invariants after a DOSCALLS call, and the tables
//! against each other, also at the process's end; and that a call that
//! failed changed none of them (ADR-0244 rule 4). An error a call gives,
//! PM's, the text console's, a socket's, Unicode's and Warpine's own too, is
//! one of its list (ADR-0247, 0249, 0251).

use super::api_trace::module_for_ordinal;
use super::call_errors::{CallErrors, Kind};
use super::constants::NO_ERROR;
use super::mutex_ext::MutexExt;

/// The errors of the kernel's calls (ADR-0247).
static CALL_ERRORS: std::sync::LazyLock<Result<CallErrors<'static>, String>> =
    std::sync::LazyLock::new(|| CallErrors::parse(include_str!("../../targets/call_errors.toml")));
static ERROR_NUMBERS: std::sync::LazyLock<std::collections::BTreeMap<&str, u32>> =
    std::sync::LazyLock::new(|| super::call_errors::numbers(include_str!("../../sdk/include/os2/errors.h")));
static PM_ERROR_NUMBERS: std::sync::LazyLock<std::collections::BTreeMap<&str, u32>> =
    std::sync::LazyLock::new(|| {
        let mut all = super::call_errors::numbers(include_str!("../../sdk/include/os2/pmctl.h"));
        all.extend(super::call_errors::numbers(include_str!("../../sdk/include/os2/pmhelp.h")));
        all
    });

/// The sockets' errors (`sock_errno`'s, without `SOCBASEERR`), POSIX's names
/// of them, and the resolver's (`h_errno`'s, and `getaddrinfo`'s).
static SOCKET_ERROR_NUMBERS: std::sync::LazyLock<std::collections::BTreeMap<&str, u32>> =
    std::sync::LazyLock::new(|| super::call_errors::numbers(include_str!("../../sdk/include/nerrno.h")));
static ERRNO_NUMBERS: std::sync::LazyLock<std::collections::BTreeMap<&str, u32>> =
    std::sync::LazyLock::new(|| super::call_errors::numbers(include_str!("../../sdk/include/errno.h")));
static RESOLVER_ERROR_NUMBERS: std::sync::LazyLock<std::collections::BTreeMap<&str, u32>> =
    std::sync::LazyLock::new(|| super::call_errors::numbers(include_str!("../../sdk/include/netdb.h")));
/// Universal Language Support's.
static ULS_ERROR_NUMBERS: std::sync::LazyLock<std::collections::BTreeMap<&str, u32>> =
    std::sync::LazyLock::new(|| super::call_errors::numbers(include_str!("../../sdk/include/os2/ulserrno.h")));

/// What is wrong with the call `name` answering `rc`: nothing for a call
/// the list has no table of.
fn unlisted_answer(name: &str, rc: u32) -> Option<String> { unlisted(name, rc, |_| true) }

/// [`unlisted_answer`] for an error whose name `family` accepts: a socket
/// call's and the resolver's errors have the same numbers.
fn unlisted(name: &str, rc: u32, family: impl Fn(&str) -> bool) -> Option<String> {
    let list = match &*CALL_ERRORS { Ok(list) => list, Err(e) => return Some(e.clone()) };
    // A call of Unicode's without errors answers no code: `UniStrlen`.
    let table = list.calls.get(name).filter(|t| rc != NO_ERROR && t.any.is_none() && (t.kind != Kind::Uls || !t.errors.is_empty()))?;
    let numbers: &[_] = match (table.kind, table.answers_codes()) {
        (Kind::Kernel | Kind::Console, _) => &[&*ERROR_NUMBERS],
        (Kind::Pm, true) => &[&*ERROR_NUMBERS, &*PM_ERROR_NUMBERS],
        (Kind::Pm | Kind::Gpi, _) => &[&*PM_ERROR_NUMBERS],
        (Kind::Sockets, _) => &[&*SOCKET_ERROR_NUMBERS, &*RESOLVER_ERROR_NUMBERS],
        (Kind::Uls, _) => &[&*ULS_ERROR_NUMBERS],
        (Kind::WeSockets | Kind::Library, _) => &[&*ERRNO_NUMBERS, &*RESOLVER_ERROR_NUMBERS],
    };
    let mut errors = numbers.iter().flat_map(|n| n.iter()).filter(|&(e, &n)| n == rc && family(e)).map(|(e, _)| *e).peekable();
    let error = *errors.peek().unwrap_or(&"no error of the SDK");
    if errors.any(|e| list.entry(name, e).is_some_and(|e| e.fate.is_given())) { return None; }
    Some(format!("{name} answered {rc} ({error}), which {} does not have for it", super::call_errors::LIST))
}

/// How many things the kernel's tables hold for the program: memory blocks
/// (Warpine's own left out), semaphores, queues, pipes, and files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Holdings { memory: usize, semaphores: usize, queues: usize, pipes: usize, files: usize }

/// What [`super::Loader::watch_call`] saw before a call.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Watched {
    /// What the kernel's tables held, when that can be compared after it.
    holdings: Option<Holdings>,
    /// How many errors PM's calls had left the thread.
    pm_errors: u64,
}

/// PM's modules whose calls are in the registry: what they leave for
/// `WinGetLastError` is looked at after each. PMWIN's and PMGPI's
/// sub-dispatchers look at theirs themselves ([`super::Loader::pm_checked`]).
const PM_MODULES: [&str; 6] = ["PMCTLS", "PMMERGE", "PMSHAPI", "PMSPL", "PMDRAG", "HELPMGR"];

/// The text console's modules: their calls are not in the registry.
const CONSOLE_MODULES: [&str; 3] = ["VIOCALLS", "KBDCALLS", "MOUCALLS"];
/// The sockets' modules: a call's error is what it left for `sock_errno`
/// and `h_errno`, or the `EAI_*` that [`ANSWERS_EAI`] answer.
const SOCKET_MODULES: [&str; 4] = ["SO32DLL", "TCP32DLL", "TCPIP32", "TCPIP64"];
/// The modules whose calls answer their error, besides the kernel's: what
/// one answers that has a table is looked at.
const ANSWERING_MODULES: [&str; 3] = ["WARPINE", "UCONV", "LIBUNI"];
const ANSWERS_EAI: [&str; 4] = ["getaddrinfo", "getnameinfo", "tcpip64_getaddrinfo", "tcpip64_getnameinfo"];

/// Calls that may fail (with the error named, or any) and still have ended
/// or made something, and why.
const FAILS_AFTER_A_CHANGE: &[(&str, Option<u32>, &str)] = &[
    ("DosClose", None, "a file is closed even when its last write failed"),
    ("DosLoadModule", None, "a DLL whose initialization failed ran, and what it made is its own"),
    ("DosStartSession", Some(super::constants::ERROR_SMG_START_IN_BACKGROUND), "a warning: the session runs, in the background"),
    ("DosFindFirst", Some(super::constants::ERROR_EAS_DIDNT_FIT), "it gives the first entry and the search's handle all the same"),
];

/// Tables up to this many entries are checked after every call
/// (`check_kernel_invariants`); larger ones less often.
const KERNEL_CHECK_FULL: usize = 256;

/// Calls checked so far, for spacing the checks of large tables.
static KERNEL_CHECK_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The kernel's tables against each other (round eight K2, ADR-0193
/// rule 8): every mutex held is held by a running thread, and the pipe
/// table holds exactly the numbers the drive manager reserved for it.
/// Sound with other threads running (ADR-0193 addendum, round
/// forty-eight): a thread gives up its mutexes before the thread table says
/// it ended, and its number is never another's; the pipe table's lock is
/// held through every change of the two tables (`add_pipe_handle`,
/// `put_pipe_handle_at`, `close_pipe_handle`), so both are read under it. A
/// table whose lock is busy is left for a later call, as in
/// `check_kernel_invariants`. `handle_mgr` comes before `drive_mgr`.
pub fn cross_table_invariants(shared: &super::SharedState) -> Result<(), String> {
    compare_tables(shared, false).map(|_| ())
}

/// The comparisons of [`cross_table_invariants`]: whether each was made
/// (mutexes, pipes), or left as a table was busy; with `wait`, both are.
fn compare_tables(shared: &super::SharedState, wait: bool) -> Result<(bool, bool), String> {
    let held = shared.sem_mgr.lock_or_recover().held_mutexes();
    let threads = if wait { Some(shared.threads.table.lock_or_recover()) } else { shared.threads.table.try_lock().ok() };
    let stale: Option<Vec<(u32, u32)>> = threads.map(|threads| held.into_iter()
        .filter(|&(_, v)| !threads.is_running(super::threads::tid_of_vcpu(v))).collect());
    let mutexes = stale.is_some();
    // A thread that ended between the two looks gave up its mutexes
    // before the thread table said so (`owner_ended` first): looked at
    // again, only one still held is broken.
    if let Some(stale) = stale.filter(|s| !s.is_empty()) {
        let now = shared.sem_mgr.lock_or_recover().held_mutexes();
        if let Some((h, v)) = stale.iter().find(|p| now.contains(p)) {
            return Err(format!("mutex {h:#x} held by thread {} (vCPU {v}), which is not running",
                               super::threads::tid_of_vcpu(*v)));
        }
    }
    let hm = if wait { Some(shared.handle_mgr.lock_or_recover()) } else { shared.handle_mgr.try_lock() };
    let Some(hm) = hm else { return Ok((mutexes, false)) };
    let dm = if wait { Some(shared.drive_mgr.lock_or_recover()) } else { shared.drive_mgr.try_lock() };
    let Some(dm) = dm else { return Ok((mutexes, false)) };
    let (pipes, reserved) = (hm.numbers(), dm.pipe_handle_numbers());
    if pipes != reserved {
        return Err(format!("the pipe table holds {pipes:?}, the drive manager reserved {reserved:?}"));
    }
    Ok((mutexes, true))
}

/// At the process's end, after its threads ended (round eight K2): the
/// cross-table checks in debug builds; a broken one panics.
pub fn check_tables_at_end(shared: &super::SharedState) {
    if !cfg!(debug_assertions) { return; }
    // Mutexes of threads that ended went to the owner-died state, so
    // none is held now; pipes as after any call.
    // No later call looks again: the locks are waited for.
    if let Err(e) = compare_tables(shared, true) {
        panic!("the process ended with its kernel tables inconsistent with each other: {e}");
    }
}

impl super::Loader {
    /// Before a call of either width on thread `tid`, in debug builds: what
    /// [`Self::check_call`] compares with.
    pub(crate) fn watch_call(&self, tid: u32, ordinal: u32) -> Watched {
        if !cfg!(debug_assertions) { return Watched::default(); }
        if SOCKET_MODULES.contains(&module_for_ordinal(ordinal)) { super::sock_errors::begin_call(); }
        let pm_errors = if PM_MODULES.contains(&module_for_ordinal(ordinal)) { self.shared.pm_errors.sets(tid) } else { 0 };
        Watched { holdings: self.kernel_holdings(ordinal), pm_errors }
    }

    /// What the kernel's tables hold: `None` when `ordinal` is no kernel
    /// call, or when they may change meanwhile, another thread running.
    fn kernel_holdings(&self, ordinal: u32) -> Option<Holdings> {
        if !is_kernel_call(ordinal) { return None; }
        if self.shared.threads.table.try_lock().ok()?.running_count() != 1 { return None; }
        // The end of a session it started frees memory, or adds an element to a queue.
        if self.shared.sessions.lock_or_recover().running() != 0 { return None; }
        Some(self.holdings())
    }

    fn holdings(&self) -> Holdings {
        // One lock at a time: guards in one expression live to its end.
        let memory = self.shared.mem_mgr.lock_or_recover().program_blocks();
        let semaphores = self.shared.sem_mgr.lock_or_recover().table_size();
        let queues = self.shared.queue_mgr.lock_or_recover().table_size();
        let pipes = self.shared.handle_mgr.lock_or_recover().table_size();
        let files = self.shared.drive_mgr.lock_or_recover().table_size();
        Holdings { memory, semaphores, queues, pipes, files }
    }

    /// After a call of either width, in debug builds: the tables it may
    /// have changed are consistent, and when it is a kernel call that
    /// failed (`rc`), they hold as much as `before` and the error is one of
    /// the call's (ADR-0247); the error a PM call left or answered is one
    /// of its (ADR-0249). A broken one panics, naming the call.
    pub(crate) fn check_call(&self, tid: u32, ordinal: u32, before: Watched, rc: Option<u32>) {
        if !cfg!(debug_assertions) { return; }
        let module = module_for_ordinal(ordinal);
        // PMWIN's and PMGPI's check their own (`handle_pmwin_call`).
        if matches!(module, "PMDRAG" | "HELPMGR" | "PMWP" | "PMCTLS" | "PMSHAPI") { self.check_window_invariants(module, ordinal); }
        let name = || super::api_registry::find(ordinal).map_or("?", |e| e.name);
        if PM_MODULES.contains(&module) && !self.shutting_down() {
            let left = (self.shared.pm_errors.sets(tid) != before.pm_errors).then(|| self.shared.pm_errors.last(tid) & 0xFFFF);
            if let Some(wrong) = left.and_then(|e| unlisted_answer(name(), e)) { panic!("{wrong}"); }
            let code = rc.filter(|_| CALL_ERRORS.as_ref().is_ok_and(|l| l.calls.get(name()).is_some_and(|c| c.answers_codes())));
            if let Some(wrong) = code.and_then(|rc| unlisted_answer(name(), rc)) { panic!("{wrong}"); }
        }
        // A call cut short (the program's end, its thread killed) or to be
        // made again: nobody gets its answer.
        let has_answer = !self.shutting_down() && !super::interrupt::is_made_again();
        if has_answer {
            let wrong = if CONSOLE_MODULES.contains(&module) {
                rc.and_then(|rc| unlisted_answer(super::api_trace::ordinal_to_name(ordinal), rc & 0xFFFF))
            } else if SOCKET_MODULES.contains(&module) {
                unlisted_socket_error(name(), rc)
            } else if ANSWERING_MODULES.contains(&module) {
                rc.and_then(|rc| unlisted_answer(name(), rc))
            } else {
                None
            };
            if let Some(wrong) = wrong { panic!("{wrong}"); }
        }
        if !is_kernel_call(ordinal) { return; }
        self.check_kernel_invariants(ordinal);
        if !has_answer { return; }
        let Some(rc) = rc.filter(|&rc| rc != NO_ERROR) else { return };
        let name = name();
        if let Some(wrong) = unlisted_answer(name, rc) { panic!("{wrong}"); }
        let Some(before) = before.holdings else { return };
        if FAILS_AFTER_A_CHANGE.iter().any(|&(n, code, _)| n == name && code.is_none_or(|c| c == rc)) { return; }
        let now = self.holdings();
        assert!(now == before, "{name} failed with error {rc} and changed what the program holds: {before:?}, now {now:?}");
    }

    /// A 32-bit program's call of the text console, `ordinal`, made by
    /// `call`: [`Self::check_call`] after it.
    pub(crate) fn text_call_checked(&self, tid: u32, ordinal: u32, call: impl FnOnce() -> super::ApiResult) -> super::ApiResult {
        let result = call();
        if let super::ApiResult::Normal(rc) = result { self.check_call(tid, ordinal, Watched::default(), Some(rc)); }
        result
    }

    /// PM's call `name` made by `call` on thread `tid`: in debug builds the
    /// error it leaves for `WinGetLastError`, if any, is one of its
    /// list (ADR-0249). Another panics, naming the call. What a window
    /// procedure it calls leaves is not looked at: that runs later.
    pub(crate) fn pm_checked(&self, tid: u32, name: impl FnOnce() -> Option<&'static str>, call: impl FnOnce() -> super::ApiResult) -> super::ApiResult {
        if !cfg!(debug_assertions) { return call(); }
        let before = self.shared.pm_errors.sets(tid);
        let result = call();
        if self.shared.pm_errors.sets(tid) != before {
            let error = self.shared.pm_errors.last(tid) & 0xFFFF;
            if let Some(wrong) = name().and_then(|name| unlisted_answer(name, error)) { panic!("{wrong}"); }
        }
        result
    }

    /// The kernel's tables' invariants (ADR-0193 rule 8), checked after
    /// each DOSCALLS call in debug builds: a call that leaves one broken
    /// panics there, naming itself. Each manager's lock is taken alone.
    pub(crate) fn check_kernel_invariants(&self, ordinal: u32) {
        if !cfg!(debug_assertions) { return; }
        // One table at a time: guards made inside one expression would all
        // live to its end, holding `sem_mgr` (40) while `queue_mgr` (30) is
        // taken.
        // A walk of every table after every call is quadratic in a program
        // filling a table (65,536 semaphores, `semquery_test`): past
        // `KERNEL_CHECK_FULL` entries a table is walked every
        // size / `KERNEL_CHECK_FULL` calls, so checking costs about the
        // same per call at any size.
        let calls = KERNEL_CHECK_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let due = |size: usize| calls.is_multiple_of((size / KERNEL_CHECK_FULL).max(1) as u64);
        let check = |size: usize, run: &dyn Fn() -> Result<(), String>| if due(size) { run() } else { Ok(()) };
        let memory = { let m = self.shared.mem_mgr.lock_or_recover(); check(m.table_size(), &|| m.check_invariants()) };
        let queues = { let q = self.shared.queue_mgr.lock_or_recover(); check(q.table_size(), &|| q.check_invariants()) };
        let semaphores = { let s = self.shared.sem_mgr.lock_or_recover(); check(s.table_size(), &|| s.check_invariants()) };
        // These tables' locks are held across waits (a blocked thread's
        // bookkeeping, a file call in a FIFO's open): taken only if free,
        // a busy one checked at a later call.
        let threads = self.shared.threads.table.try_lock().map_or(Ok(()), |t| t.check_invariants());
        let crit = self.shared.threads.crit.try_lock().map_or(Ok(()), |c| c.check_invariants());
        let files = self.shared.drive_mgr.try_lock().map_or(Ok(()), |d| check(d.table_size(), &|| d.check_invariants()));
        for (what, r) in [("memory", memory), ("queues", queues), ("semaphores", semaphores), ("thread", threads),
                          ("critical section", crit), ("file handle", files)] {
            if let Err(e) = r { panic!("DOSCALLS.{ordinal} left the {what} table inconsistent: {e}"); }
        }
        // Across tables, spaced by the semaphore table's size, as the walks
        // above are.
        let sems = self.shared.sem_mgr.lock_or_recover().table_size();
        if due(sems) && let Err(e) = cross_table_invariants(&self.shared) {
            panic!("DOSCALLS.{ordinal} left the kernel's tables inconsistent with each other: {e}");
        }
    }
}

/// What is wrong with what the socket call `name` left for `sock_errno` and
/// `h_errno` since [`super::sock_errors::begin_call`], and answered (`rc`).
fn unlisted_socket_error(name: &str, rc: Option<u32>) -> Option<String> {
    /// BIND's `NETDB_INTERNAL`: "see `errno`", which has its own line.
    const SEE_ERRNO: u32 = u32::MAX;
    let (sock, host) = super::sock_errors::of_this_call();
    let eai = |e: &str| e.starts_with("EAI_");
    let resolver = |e: &str| !eai(e) && RESOLVER_ERROR_NUMBERS.contains_key(e);
    sock.and_then(|e| unlisted(name, e as u32, |e| !RESOLVER_ERROR_NUMBERS.contains_key(e)))
        .or_else(|| host.filter(|&e| e != SEE_ERRNO).and_then(|e| unlisted(name, e, resolver)))
        .or_else(|| rc.filter(|_| ANSWERS_EAI.contains(&name)).and_then(|e| unlisted(name, e, eai)))
}

/// Whether `ordinal` is a call on the kernel's tables.
fn is_kernel_call(ordinal: u32) -> bool {
    matches!(module_for_ordinal(ordinal), "DOSCALLS" | "QUECALLS" | "SESMGR" | "NLS" | "MSG")
}

#[cfg(test)]
mod tests {
    use super::super::mutex_ext::MutexExt;
    use super::super::Loader;
    use super::super::call_errors::{numbers, Fate, Kind};
    use super::CallErrors;
    use std::collections::BTreeMap;

    const LIST_OF_ERRORS: &str = "# x\n[every call]\nERROR_E = \"own: any\"\n[A]\nERROR_X = \"answers: then\"\nERROR_Y = \"never: not here\"\n\
                          [B]\nlike = \"A\"\nERROR_Y = \"own (a_test): there\"\n";

    #[test]
    fn gpis_calls_have_their_own_errors_for_all() {
        let list = CallErrors::parse("[every PM call]\nPMERR_E = \"own: any\"\n[A]\n[every GPI call]\nPMERR_G = \"own: any\"\n[B]\n").unwrap();
        let has = |call, error| list.entry(call, error).is_some();
        assert_eq!([has("A", "PMERR_E"), has("A", "PMERR_G"), has("B", "PMERR_E"), has("B", "PMERR_G")], [true, false, true, true]);
    }

    #[test]
    fn a_table_is_for_all_the_calls_it_names() {
        let list = CallErrors::parse("[every PM call]\nPMERR_E = \"own: any\"\n[A, B]\nPMERR_X = \"answers: then\"\n[C, D]\nany = \"its window's\"\n").unwrap();
        for call in ["A", "B"] { assert!(list.entry(call, "PMERR_X").is_some() && list.entry(call, "PMERR_E").is_some(), "{call}"); }
        assert!(list.calls["C"].any.is_some() && list.calls["D"].any.is_some() && list.calls["A"].any.is_none());
        assert!(CallErrors::parse("[A, A]\n").is_err() && CallErrors::parse("[A]\nany = \"x\"\nany = \"y\"\n").is_err());
        assert_eq!(numbers("#define PMERR_E 0x10\n#define ERROR_F 12\n#define OTHER 3\n"), BTreeMap::from([("ERROR_F", 12), ("PMERR_E", 16)]));
        assert_eq!(numbers("#define SOCBASEERR 10000\n#define SOCEF (SOCBASEERR+14)\n#define EF 14\n#define E_F 1\n#define NO_DATA 4\n#define EAI_F 4\n"),
                   BTreeMap::from([("SOCEF", 14), ("EF", 14), ("NO_DATA", 4), ("EAI_F", 4)]));
    }

    #[test]
    fn a_call_like_another_has_its_errors_and_its_own() {
        let list = CallErrors::parse(LIST_OF_ERRORS).unwrap();
        let fate = |call, error| list.entry(call, error).map(|e| e.fate);
        assert_eq!([fate("A", "ERROR_X"), fate("A", "ERROR_Y"), fate("A", "ERROR_E"), fate("A", "ERROR_Z")],
                   [Some(Fate::Answers), Some(Fate::Never), Some(Fate::Own), None]);
        assert_eq!([fate("B", "ERROR_X"), fate("B", "ERROR_Y"), fate("C", "ERROR_E")], [Some(Fate::Answers), Some(Fate::Own), None]);
        assert_eq!(list.entry("B", "ERROR_Y").unwrap().test, Some("a_test"));
        assert_eq!(numbers("#define NO_ERROR 0\n#define ERROR_X   5\nx\n"), BTreeMap::from([("ERROR_X", 5)]));
    }

    /// The review of round 6b: a wait that the program's end cut short
    /// ended it as if Warpine had an error.
    #[test]
    fn an_ending_program_gets_no_answer_to_judge() {
        let loader = Loader::new_mock();
        let wait = super::super::api_registry::find_by_module_and_name("DOSCALLS", "DosWaitChild").unwrap();
        let judged = || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| loader.check_call(1, wait, super::Watched::default(), Some(1)))).is_ok();
        assert!(!judged(), "no answer of the call");
        loader.shared.exit_requested.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(judged());
    }

    #[test]
    fn a_line_that_says_nothing_is_named() {
        for (text, what) in [("ERROR_X = \"never: x\"", ":1: before"), ("[A]\nERROR_X = \"never\"", ":2: no text"), ("[A]\nERROR_X = \"maybe: x\"", ":2: no such fate"),
                             ("[A]\n[A]", ":2: a call twice"), ("[A]\nlike = \"B\"", "no table"), ("[A]\nERROR_X = \"never (t): x\"", ":2: a test"),
                             ("[A]\nERROR_X = \"never: x\"\nERROR_X = \"never: x\"", ":3: an error twice"), ("[A\n", ":1: no closing")] {
            let e = CallErrors::parse(text).unwrap_err();
            assert!(e.contains(what), "{text:?}: {e}");
        }
    }

    /// ADR-0247: the list is well formed, each of its calls and errors
    /// exists, and so does each test it names; an answer it does not have
    /// is named, for a call it has.
    #[test]
    fn a_calls_answers_are_those_of_the_list() {
        use super::super::{api_marks::Mark, call_errors::is_for_all, descriptors::{pm_dispatched, text_calls}};
        let list = super::CALL_ERRORS.as_ref().expect("targets/call_errors.toml");
        let sources: Vec<String> = std::fs::read_dir("src/loader").unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
            .map(|e| e.path()).chain(["src/hostbus/notifier.rs", "src/loader/libuni/locales.rs"].map(Into::into))
            .map(|path| std::fs::read_to_string(path).unwrap()).collect();
        let registered = |module, name| super::super::api_registry::find_by_module_and_name(module, name).is_some();
        let pmwin = pm_dispatched("PMWIN").expect("the PMWIN table");
        let gpi = pm_dispatched("PMGPI").expect("the PMGPI table");
        for (&name, call) in list.calls.iter().filter(|(n, _)| !is_for_all(n)) {
            let known = match call.kind {
                Kind::Kernel => ["DOSCALLS", "SESMGR", "QUECALLS", "NLS", "MSG", "WARPINE"].into_iter().any(|m| registered(m, name)),
                Kind::Pm => super::PM_MODULES.iter().any(|m| registered(m, name)) || pmwin.iter().any(|(n, _)| *n == name),
                Kind::Gpi => gpi.iter().any(|(n, _)| *n == name),
                Kind::Console => text_calls().any(|(_, n, _)| *n == name),
                Kind::Sockets => ["SO32DLL", "TCP32DLL", "TCPIP32"].into_iter().any(|m| registered(m, name)),
                Kind::WeSockets => registered("TCPIP64", name),
                Kind::Uls => ["UCONV", "LIBUNI"].into_iter().any(|m| registered(m, name)),
                // `gen_api` holds the library's list against its headers.
                Kind::Library => false,
            };
            assert!(known, "{name} is no call");
        }
        for (name, kind, error, entry) in list.calls.iter().flat_map(|(n, c)| c.errors.iter().map(move |(e, entry)| (n, c.kind, e, entry))) {
            let numbers = match kind {
                _ if error.starts_with("ERROR_") => &*super::ERROR_NUMBERS,
                Kind::Sockets | Kind::WeSockets if super::RESOLVER_ERROR_NUMBERS.contains_key(error) => &*super::RESOLVER_ERROR_NUMBERS,
                Kind::Sockets => &*super::SOCKET_ERROR_NUMBERS,
                Kind::WeSockets => &*super::ERRNO_NUMBERS,
                Kind::Uls => &*super::ULS_ERROR_NUMBERS,
                _ => &*super::PM_ERROR_NUMBERS,
            };
            assert!(numbers.contains_key(error), "{name}: the SDK has no {error}");
            let Some(test) = entry.test else { continue };
            assert!(sources.iter().any(|s| s.contains(&format!("    #[test]\n    fn {test}()"))), "{name} {error}: no test {test}");
        }
        // Every call a program may count on has its table.
        let marks = super::super::api_marks::parse(super::super::api_marks::MARKS).unwrap();
        let without: Vec<&str> = super::super::api_registry::all().iter()
            .map(|e| (e.module, e.name)).chain(pmwin.iter().map(|(n, _)| ("PMWIN", *n)))
            .chain(gpi.iter().map(|(n, _)| ("PMGPI", *n))).chain(text_calls().map(|&(m, n, _)| (m, n)))
            .filter(|(module, name)| marks.iter().find(|t| t.name == *module).and_then(|t| t.of(name)).is_some_and(|(m, _)| m == Mark::Stable))
            .map(|(_, n)| n).filter(|n| !list.calls.contains_key(n)).collect();
        assert_eq!(without, [""; 0], "stable, and not in {}", super::super::call_errors::LIST);
        let wrong = super::unlisted_answer;
        for (name, rc) in [("DosOpen", 0), ("DosOpen", 2), ("DosOpenL", 2), ("DosClose", 87), ("DosShutdown", 9999)] { assert_eq!(wrong(name, rc), None); }
        assert!(wrong("DosClose", 2).unwrap().contains("DosClose answered 2 (ERROR_FILE_NOT_FOUND)"), "never given");
        assert!(wrong("DosDupHandle", 9999).unwrap().contains("no error of the SDK"));
        for (name, error) in [("WinShowWindow", 0x1001), ("WinDispatchMsg", 0x1F04), ("WinIsRectEmpty", 0x1003)] { assert_eq!(wrong(name, error), None); }
        // A socket's, the resolver's and `getaddrinfo`'s errors with the same number.
        let left = |name, sock: i32, host, rc| {
            super::super::sock_errors::begin_call();
            if sock != 0 { super::super::sock_errors::set_sock_error(sock); }
            if host != 0 { super::super::sock_errors::set_host_error(host); }
            super::unlisted_socket_error(name, Some(rc))
        };
        for (name, sock, host, rc) in [("recv", 4, 0, u32::MAX), ("gethostbyname", 65, 1, 0), ("getaddrinfo", 0, 0, 8), ("recv", 0, 0, 8), ("tcpip64_recv", 9, 0, u32::MAX)] {
            assert_eq!(left(name, sock, host, rc), None, "{name}");
        }
        assert!(left("listen", 37, 0, u32::MAX).unwrap().contains("listen answered 37 (SOCEALREADY)"));
        assert!(left("listen", 0, 1, u32::MAX).unwrap().contains("HOST_NOT_FOUND") && left("getaddrinfo", 0, 0, 77).is_some());
        // Unicode's, and a length that is no code; Warpine's own, and a handle.
        for (name, rc) in [("UniFreeUconvObject", 0x2040F), ("UniStrlen", 7), ("WrpTime64", 87), ("WrpLoadIcon", 0x8001)] { assert_eq!(wrong(name, rc), None, "{name}"); }
        assert!(wrong("UniFreeUconvObject", 0x20412).unwrap().contains("answered 132114 (ULS_BUFFERFULL)") && wrong("WrpTime64", 6).is_some());
        assert!(wrong("WinShowWindow", 0x101B).unwrap().contains("WinShowWindow answered 4123 (PMERR_INVALID_HPTR)"));
    }

    /// Round eight K2: the kernel's tables are held to each other. A mutex
    /// held by a thread that is not running, and a pipe-table number the
    /// drive manager did not reserve (or one reserved for nothing), are
    /// caught; a sound state passes.
    #[test]
    fn cross_table_checks_catch_a_dead_owner_and_unreserved_pipes() {
        use super::super::threads::MAIN_VCPU_ID;
        let loader = Loader::new_mock();
        let shared = &loader.shared;
        assert_eq!(super::cross_table_invariants(shared), Ok(()));
        // Thread 1 holds a mutex: sound while it runs.
        let h = shared.sem_mgr.lock_or_recover().create_mutex(None, 0, Some(MAIN_VCPU_ID)).expect("mutex");
        assert_eq!(super::cross_table_invariants(shared), Ok(()));
        // Held by vCPU 7, a thread that never started.
        let other = shared.sem_mgr.lock_or_recover().create_mutex(None, 0, Some(7)).expect("mutex");
        let e = super::cross_table_invariants(shared).expect_err("a mutex of a thread not running");
        assert!(e.contains("not running"), "{e}");
        let _ = (h, other);
        let loader = Loader::new_mock();
        let shared = &loader.shared;
        // A pipe number reserved, but the pipe table empty.
        let n = shared.drive_mgr.lock_or_recover().reserve_pipe_handle().expect("a handle");
        assert!(super::cross_table_invariants(shared).expect_err("reserved, no pipe").contains("pipe table"));
        // The pipe put there: sound again.
        let (r, _w) = std::io::pipe().expect("pipe");
        let file = std::fs::File::from(std::os::fd::OwnedFd::from(r));
        shared.handle_mgr.lock_or_recover().replace(n, super::super::managers::PipeHandle {
            obj: super::super::managers::PipeObject::Host(std::sync::Arc::new(file)), fh_state: 0 });
        assert_eq!(super::cross_table_invariants(shared), Ok(()));
        // The reservation dropped while the pipe stays.
        shared.drive_mgr.lock_or_recover().release_pipe_handle(n);
        assert!(super::cross_table_invariants(shared).is_err());
    }

    /// Round forty-eight: the cross-table checks hold while other threads
    /// change both tables: pipes made, replaced and closed, mutexes taken by
    /// threads that then end.
    #[test]
    fn cross_table_checks_hold_while_threads_change_the_tables() {
        use super::super::managers::{PipeHandle, PipeObject};
        use super::super::threads::ThreadMemory;
        let loader = Loader::new_mock();
        let shared = &loader.shared;
        let done = std::sync::atomic::AtomicBool::new(false);
        let checks = std::thread::scope(|s| {
            let pipes = s.spawn(|| {
                let null = std::sync::Arc::new(std::fs::File::open("/dev/null").expect("/dev/null"));
                let pipe = || PipeHandle { obj: PipeObject::Host(null.clone()), fh_state: 0 };
                for _ in 0..3000 {
                    let h = loader.add_pipe_handle(pipe()).expect("a handle");
                    loader.put_pipe_handle_at(h + 1, pipe());
                    assert!(loader.close_pipe_handle(h) && loader.close_pipe_handle(h + 1));
                }
            });
            let threads = s.spawn(|| for _ in 0..3000 {
                let tid = {
                    let mut t = shared.threads.table.lock_or_recover();
                    let tid = t.next_tid().expect("a tid");
                    t.start(tid, ThreadMemory { stack: 0, tib: 0, paging: 0 });
                    tid
                };
                let h = shared.sem_mgr.lock_or_recover().create_mutex(None, 0, Some(tid)).expect("mutex");
                // As a thread ends (`vcpu.rs`): its mutexes first.
                shared.sem_mgr.lock_or_recover().owner_ended(tid, tid);
                shared.threads.table.lock_or_recover().end(tid);
                shared.sem_mgr.lock_or_recover().close(super::super::ipc::SemKind::Mutex, h);
            });
            let checker = s.spawn(|| {
                let mut made = (0, 0);
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let (mutexes, pipes) = super::compare_tables(shared, false).expect("the tables agree");
                    made = (made.0 + usize::from(mutexes), made.1 + usize::from(pipes));
                }
                assert_eq!(super::compare_tables(shared, true), Ok((true, true)));
                made
            });
            let ended = (pipes.join(), threads.join());
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(ended.0.is_ok() && ended.1.is_ok());
            checker.join().expect("the tables agree throughout")
        });
        assert!(checks.0 > 0 && checks.1 > 0, "both were compared meanwhile: {checks:?}");
    }

    /// ADR-0244 rule 4: a kernel call that failed holds what it held.
    #[test]
    fn a_failed_call_that_changed_a_table_is_told() {
        use crate::loader::constants::ERROR_INVALID_PARAMETER;
        const DOS_CREATE_EVENT_SEM: u32 = 324;
        let l = crate::loader::Loader::new_mock();
        let before = l.watch_call(1, DOS_CREATE_EVENT_SEM);
        assert!(before.holdings.is_some(), "one thread runs");
        l.check_call(1, DOS_CREATE_EVENT_SEM, before, Some(ERROR_INVALID_PARAMETER));
        l.shared.sem_mgr.lock_or_recover().create_event(None, 0, false).unwrap();
        l.check_call(1, DOS_CREATE_EVENT_SEM, before, Some(0));
        let told = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            l.check_call(1, DOS_CREATE_EVENT_SEM, before, Some(ERROR_INVALID_PARAMETER));
        })).unwrap_err();
        let text = told.downcast_ref::<String>().unwrap();
        assert!(text.contains("DosCreateEventSem failed with error 87"), "{text}");
    }
}
