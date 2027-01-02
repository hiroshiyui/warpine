// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs built with an older release's SDK still run (ADR-0243): those of
//! `tests/old_programs`, which `tools/old_programs.sh` made once.

use super::*;
use sha2::{Digest, Sha256};

/// A program of an old release: its arguments, more environment, and what
/// it writes when all it checks holds.
struct Old { name: &'static str, args: &'static [&'static str], env: &'static [(&'static str, &'static str)], done: &'static str, code: i32,
             /// More lines it writes.
             lines: &'static [&'static str] }

const fn old(name: &'static str, done: &'static str) -> Old { Old { name, args: &[], env: &[], done, code: 0, lines: &[] } }

/// A reader of Chinese in Japan, as the locales' test has it.
const IN_JAPAN: &[(&str, &str)] = &[("WARPINE_LANGUAGE", "zh_TW"), ("WARPINE_COUNTRY", "81"), ("WARPINE_CODEPAGE", "1208")];

/// Calls that have ended since (ADR-0246) tell a WE program so:
/// `ERROR_NOT_SUPPORTED`, not success.
const ENDED: &[&str] = &["ok   WrpIoSubmit: 0x32 at", "ok   WrpIoSubmit2: 0x32 at", "ok   WrpIoWait: 0x32 at", "ok   WrpShowHostNotification: 0x32 at",
                         "ok   WrpQueryPackageInfo: 0x32 at", "ok   WrpBusReceive: 0x32 at"];

const V0_7_0: &[Old] = &[
    // 32-bit.
    old("kernel2_test", "done 96/96"),
    old("fs_ops_test", "done 21/21"),
    old("npipe_test", "done 77/77"),
    old("semquery_test", "done 82/84"),
    old("shmem_test", "done 47/47"),
    old("xcpt_unwind_test", "done 28/28"),
    old("pm_profile_test", "done 110/110"),
    old("c_pm_test", "done 54/54"),
    old("c_socket_test", "done 24/24"),
    old("cxx_test", "the global's destructor ran at exit"),
    old("we_dll_lx", "we_dll_lx: done"),
    // Its excused checks make it end with 1.
    Old { args: &["alpha", "\"beta gamma\""], code: 1, ..old("c_sdk_test", "done 117/119") },
    Old { env: IN_JAPAN, ..old("c_locale_test", "done 27/27") },
    // WE.
    Old { env: IN_JAPAN, ..old("c_locale_test_we", "done 27/27") },
    old("cxx_test_we", "the global's destructor ran at exit"),
    old("we_callin_test", "done 29/29"),
    old("we_cnr_test", "done 26/28"),
    // Its excused check makes it end with 1.
    Old { code: 1, ..old("we_dll_test", "we_dll_test: failed") },
    old("we_places", "0 failed"),
    Old { args: &["pm"], lines: ENDED, ..old("we_places", "0 failed") },
    old("we_pm_controls", "done 27/27"),
    // Its excused check makes it end with 1.
    Old { code: 1, ..old("we_pm_test", "done 93/94") },
    old("we_socket_test", "done 43/43"),
    old("we_struct_test", "done 19/19"),
    old("we_vio_test", "done 20/20"),
    // It ends as a trap, on purpose.
    Old { code: 1, ..old("we_xcpt_test", "done 29/29") },
];

/// What v0.9.0's programs say, the first release that answers as the lists
/// of errors say.
const V0_9_0: &[Old] = &[
    // 32-bit.
    old("kernel2_test", "done 96/96"),
    old("fs_ops_test", "done 21/21"),
    old("npipe_test", "done 77/77"),
    old("semquery_test", "done 84/84"),
    old("shmem_test", "done 51/51"),
    old("xcpt_unwind_test", "done 28/28"),
    old("pm_profile_test", "done 110/110"),
    old("c_pm_test", "done 54/54"),
    old("c_socket_test", "done 24/24"),
    old("cxx_test", "the global's destructor ran at exit"),
    old("we_dll_lx", "we_dll_lx: done"),
    Old { args: &["alpha", "\"beta gamma\""], ..old("c_sdk_test", "done 125/125") },
    Old { env: IN_JAPAN, ..old("c_locale_test", "done 27/27") },
    // WE.
    Old { env: IN_JAPAN, ..old("c_locale_test_we", "done 27/27") },
    old("cxx_test_we", "the global's destructor ran at exit"),
    old("we_callin_test", "done 33/33"),
    old("we_cnr_test", "done 28/28"),
    old("we_dll_test", "we_dll_test: done"),
    old("we_places", "0 failed"),
    Old { args: &["pm"], ..old("we_places", "0 failed") },
    old("we_pm_controls", "done 27/27"),
    old("we_pm_test", "done 96/96"),
    old("we_socket_test", "done 43/43"),
    old("we_struct_test", "done 19/19"),
    old("we_vio_test", "done 20/20"),
    // It ends as a trap, on purpose.
    Old { code: 1, ..old("we_xcpt_test", "done 29/29") },
];

/// What v0.10.0's programs say, the first release whose stable calls are
/// frozen (ADR-0243).
const V0_10_0: &[Old] = &[
    // 32-bit.
    old("kernel2_test", "done 96/96"),
    old("fs_ops_test", "done 21/21"),
    old("npipe_test", "done 88/88"),
    old("semquery_test", "done 84/84"),
    old("shmem_test", "done 51/51"),
    old("xcpt_unwind_test", "done 28/28"),
    old("pm_profile_test", "done 110/110"),
    old("c_pm_test", "done 54/54"),
    old("c_socket_test", "done 36/36"),
    old("cxx_test", "the global's destructor ran at exit"),
    old("we_dll_lx", "we_dll_lx: done"),
    Old { args: &["alpha", "\"beta gamma\""], ..old("c_sdk_test", "done 128/128") },
    Old { env: IN_JAPAN, ..old("c_locale_test", "done 27/27") },
    // WE.
    Old { env: IN_JAPAN, ..old("c_locale_test_we", "done 27/27") },
    old("cxx_test_we", "the global's destructor ran at exit"),
    old("we_callin_test", "done 33/33"),
    old("we_cnr_test", "done 28/28"),
    old("we_dll_test", "we_dll_test: done"),
    old("we_places", "0 failed"),
    Old { args: &["pm"], ..old("we_places", "0 failed") },
    old("we_pm_controls", "done 27/27"),
    old("we_pm_test", "done 96/96"),
    old("we_socket_test", "done 43/43"),
    old("we_struct_test", "done 19/19"),
    old("we_vio_test", "done 20/20"),
    // It ends as a trap, on purpose.
    Old { code: 1, ..old("we_xcpt_test", "done 29/29") },
];

/// The releases whose programs are kept, each a folder of [`KEPT`].
const RELEASES: &[(&str, &[Old])] = &[("v0.7.0", V0_7_0), ("v0.9.0", V0_9_0), ("v0.10.0", V0_10_0)];
const KEPT: &str = "tests/old_programs";

/// Checks of old programs that fail and break no promise, with the reason.
const EXCUSED: &[(&str, &str)] = &[
    // DosFSCtl, provisional, no longer says it did what it does not know (ADR-0247).
    ("c_sdk_test", "FAIL DosQuerySysState, DosDebug and DosFSCtl as declared"),
    // It fails as before, with the error the reference has for it (ADR-0247).
    ("c_sdk_test", "FAIL a size of 4 GB is in no block of a 32-bit program"),
    // The 64K semaphores of a process are in use: the documented error (ADR-0247).
    ("semquery_test", "one more event -> ERROR_TOO_MANY_SEMAPHORES"),
    ("semquery_test", "one more mutex -> ERROR_TOO_MANY_SEMAPHORES"),
    // DosQueryProcAddr says as documented what it did not find (ADR-0247).
    ("we_dll_test", "an entry point it does not have"),
    // A filter that leaves nothing out answers FALSE, as its page says (ADR-0249).
    ("we_cnr_test", "CM_FILTER with a pStorage above 4 GB"),
    // The owner of a CA_OWNERDRAW container draws its title too, which has no record (ADR-0249).
    ("we_cnr_test", "WM_DRAWITEM's CNRDRAWITEMINFO"),
    // It asks for a print queue and expects none: there is the PDF printer's now.
    ("we_pm_test", "SplQmOpen reads a 64-bit DEVOPENSTRUC: no queue: FAIL"),
];

fn still_run(release: &str, programs: &[Old]) {
    let dir = Path::new(KEPT).join(release);
    // The files are those the release's SDK made.
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).expect("SHA256SUMS");
    let mut kept = Vec::new();
    for line in sums.lines() {
        let (sum, name) = line.split_once("  ").expect("a sum and a name");
        let bytes = std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let is: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(is, sum, "{name} is not the file {release}'s SDK made");
        kept.extend(name.strip_suffix(".exe"));
    }
    for name in &kept { assert!(programs.iter().any(|p| p.name == *name), "{release}'s {name} is not run"); }
    for p in programs { assert!(kept.contains(&p.name), "{release} has no {}", p.name); }
    if !kvm_available() { return; }
    // A host without memory past 4 GB makes some WE programs do fewer
    // checks: there it is enough that none fails.
    let whole_host = std::env::var_os("WARPINE_REQUIRE_HIGH_MEMORY").is_some();
    let failed: Vec<String> = programs.iter().filter_map(|p| {
        let exe = dir.join(p.name).with_extension("exe");
        let (out, code) = run_sample_args(exe.to_str().unwrap(), p.args, 60, p.env);
        let failures: Vec<&str> = out.lines().filter(|l| l.contains("FAIL") && !EXCUSED.iter().any(|e| e.0 == p.name && l.contains(e.1))).collect();
        let done = out.contains(p.done) || (!whole_host && (out.contains("done") || out.contains("skip")));
        let missing: Vec<&&str> = p.lines.iter().filter(|l| !out.contains(**l) && !(out.contains("skip") && !whole_host)).collect();
        (!failures.is_empty() || !missing.is_empty() || !done || code != p.code)
            .then(|| format!("{} {:?} (exit {code}): {failures:?}, missing {missing:?}\n{out}", p.name, p.args))
    }).collect();
    assert!(failed.is_empty(), "programs built with {release}'s SDK no longer run as they did:\n{}", failed.join("\n\n"));
}

/// Programs of v0.7.0, the last release before the promise, and of the later
/// ones kept: the kernel's
/// calls, PM, profiles, sockets, the C library, C++ with a DLL, and WE's
/// calls with pointers at three places.
#[test]
fn old_programs_still_run() {
    for (release, programs) in RELEASES { still_run(release, programs); }
}

/// A release's tag as numbers, in whose order 0.10.0 comes after 0.9.0.
pub fn version(tag: &str) -> Vec<u32> {
    tag.trim_start_matches('v').split('.').map(|n| n.parse().unwrap_or_else(|_| panic!("{tag} is no release's tag"))).collect()
}

/// Every folder of kept programs has its table here.
#[test]
fn every_release_kept_is_run() {
    let mut folders: Vec<String> = std::fs::read_dir(KEPT).unwrap().map(|e| e.unwrap()).filter(|e| e.path().is_dir())
        .map(|e| e.file_name().into_string().unwrap()).collect();
    folders.sort_by_key(|f| version(f));
    assert_eq!(folders, RELEASES.iter().map(|r| r.0).collect::<Vec<_>>());
}
