# 0243. What version 1.0 promises to programs

- **Status:** Accepted
- **Date:** 2026-12-27

## Context

The maintainer wants the fundamental APIs stable, robust and sound before 1.0.0. Today no document says what a program may count on in a later Warpine.
Every change is decided for itself, and the tests compare the ordinals and layouts with today's headers, so a change made in both places passes.

Three kinds of thing are mixed in one list of 2,459 entry points (`targets/os2api.def`):

- **OS/2's own calls.** Their names, prototypes and 32-bit layouts are OS/2's and cannot change. What they do can, where Warpine had to guess (`doc/unverified.md`).
- **Warpine's own calls and modules,** the WE platform among them. Nothing but Warpine's own word holds them still. Some are a few days old.
- **Calls made for Warpine's own programs,** such as the Task Bar's. They are in a public header, and nothing tells a reader not to use them.

A program also carries parts of Warpine inside itself: the C library, the C++ runtime and the Workplace Shell classes are linked into it. An old program therefore goes on making the calls that the SDK of its day made.

## Decision

### 1. Every call and header has one of three marks

| Mark | A program built for 1.0.0 | Who should use it |
|---|---|---|
| **stable** | runs unchanged on every 1.x | everybody |
| **provisional** | may need a change or a new build after a minor version; the changelog says so | those who can follow |
| **private** | has no promise at all | Warpine's own programs |

ADR-0246 adds a fourth, *retired*, for a call of Warpine's own that has ended.

What OS/2 fixes stays fixed whatever the mark: the public ordinals, names, prototypes and 32-bit layouts of its calls. For such a call "provisional" is about what it does.

### 2. What "stable" covers

- the module, name and ordinal, Warpine's own ordinals included;
- the prototype, the values of its constants, and the layout of its structures, at both widths;
- the behaviour the reference manual describes, its error codes included;
- for WE programs: the format, the calling convention, the data model, and the rules on where memory and code may lie (the manual's chapter *The WE Platform*).

It does not cover how long a call takes, what a window looks like to the pixel, the text of messages and logs, the addresses memory lies at, what the manual does not describe, or a limit being raised. A limit is not lowered.

### 3. The marks

A module's mark holds for all its calls but those named.

| Mark | Modules | But for |
|---|---|---|
| **stable** (1,029 with those of the next columns and table) | DOSCALLS, QUECALLS, NLS, MSG, UCONV; VIOCALLS, KBDCALLS, MOUCALLS; PMWIN, PMGPI, PMSHAPI, PMCTLS, PMDRAG, PMSPL, HELPMGR; SO32DLL, TCP32DLL, TCPIP32, TCPIP64 | the stubs: `DOS16REQUESTVDD`, `DosFSCtl`, `DosDebug`, `DosShutdown`, `DosError`, `DosSetPriority`, `DosDevIOCtl`, `DosQuerySysState`, `GpiLoadFonts`, `GpiLoadPublicFonts`, `GpiUnloadPublicFonts` are provisional |
| **provisional** (1,417 with those) | SOM, PMWP, LIBUNI, OS2IM, REXX, REXXAPI, MDM, OPENGL, EGL, GLESV2, VULKAN | the 11 calls of LIBUNI that the C library makes (rule 4) are stable: `UniQueryLocaleObject`, `UniCreateLocaleObject`, `UniFreeLocaleObject`, `UniQueryLocaleItem`, `UniQueryLocaleInfo`, `UniFreeLocaleInfo`, `UniFreeMem`, `UniStrlen`, `UniStrcoll`, `UniStrxfrm`, `UniStrftime` |

Warpine's own module, WARPINE, call by call:

| Mark | Calls |
|---|---|
| **stable** (15) | time: `WrpTime64`, `WrpGetDateTime64`, `WrpLocalTime64`, `WrpMakeTime64`; memory: `WrpAllocMem`, `WrpSetMem`, `WrpQueryMem`; locale: `WrpQueryLocale`, `WrpQueryLanguages`; and what the C and C++ runtime in every program calls: `WrpRegisterUnwindTables`, `WrpDeregisterUnwindTables`, `WrpQueryUnwindTables`, `WrpQueryRuntimeBlock`, `WrpQueryCallbackCaller`, `WrpLeaveCallback` |
| **provisional** (31) | the bus: the 15 `WrpBus…` calls; asynchronous I/O: `WrpIoOpenQueue`, `WrpIoSubmit`, `WrpIoSubmit2`, `WrpIoWait`, `WrpIoCloseQueue`; host notifications: `WrpShowHostNotification`, `…Icon`, `…Ex`; icons and packages: `WrpLoadIcon`, `WrpLoadPackageIcon`, `WrpLoadModuleIcon`, `WrpQueryPackageInfo`, `WrpQueryPackageSigner`; `WrpSetWindowInputType`; and what the Workplace Shell's classes in a program call: `WrpWpsReserveHandle`, `WrpSetDesktopWindow` |
| **private** (13) | the Shell's and System Setup's: `WrpSetTaskbarWindow`, `WrpSetTaskbarButtonRect`, `WrpQueryPipeClient`, `WrpSetSessionCountry` (replaced by the next), `WrpSetSessionLocale`, `WrpQueryLocaleInfo`, `WrpQueryHostLocale`, `WrpApplyInputMethods`, `WrpClearEngineData`, `WrpQueryEngineLanguages`, `WrpGrantFile`, `WrpQueryPackageGrants`; and `WrpBuiltinWindowProc`, whose address programs get from PM |

Headers follow most of the calls they declare. A call's own mark comes before its header's, and the list calls a header with several kinds mixed:

- **stable:**
  `os2.h` with `os2def.h`, `dos.h`, `errors.h`, `sub.h`, `pm.h`, `pmctl.h`, `pmhelp.h`, `pmshl.h`, `pmspl.h`, `pmstddlg.h` and `uconv.h`; the C library's, the socket headers, and those of the SDK's C++ runtime (`c++/`, `unwind.h`).
- **provisional:**
  `im.h`, `unidef.h`, `ulsitem.h`, `ulserrno.h`; SOM's and the Workplace Shell's headers and IDL files; `wrpime.h` and the engines' protocol; `wrpsvc.idl`; `rexxsaa.h`; `os2me.h`; OpenGL's, EGL's and `wrpvk.h`; the libc++ configuration; the Rust crates.
- **mixed:** `warpine.h`, declaration by declaration. Its `WM_WRP…`, `MLM_WRP…` and drag formats are provisional.

Outside the calls:
the package format, the `.msg` format, the settings file, and the command line options and variables listed in `settings/table.rs` are stable.
Any other option is provisional, any other `WARPINE_…` variable private.
So are the desktop, graphics and session protocols between Warpine's own processes, which always come from one build.

### 4. What a program carries keeps working

A call that a library linked into programs makes has at least the library's mark.
This is why the six runtime calls are stable though no program should call them itself, and the header says so beside them; and why 11 calls of LIBUNI are, with the items and structures `sdk/libc/locale.c` uses.

### 5. Adding, replacing, retiring

- **Adding** is a minor version: a new call under an ordinal never used before.
- **Room to grow is kept shut.** A stable call refuses flag bits and reserved fields it does not know, so that they can mean something later. A structure of Warpine's own that may grow begins with its size.
- **An ordinal is never used twice,** whatever its mark, from this record on.
  A provisional or private call of Warpine's own that changes incompatibly gets a new ordinal, and the old one fails with an error. (OS/2's calls keep theirs:
  rule 1 fixes their prototypes, so only what they do can change.) An old program then hears "no" and never has its arguments misread.
- **Retiring a stable call:** it is marked deprecated in the header, the manual and the changelog, names what replaces it, and works through all of 1.x. Only 2.0 may drop it.
- **A provisional call becomes stable** in any minor version, once it meets rule 6. The way back does not exist within 1.x.

### 6. A call is stable only when it is robust and sound

The marks above are the goal for 1.0.0.
A call keeps "stable" only if, by then, its errors are documented and tested, it survives the abuse test (planned as ADR-0244) at both widths, and it meets the rules of ADR-0191 and ADR-0193.
One that does not is released as provisional.

### 7. Two reasons outweigh the promise

- **Security and soundness.** A fix may change a stable call in 1.x when nothing else helps.
- **A public source that shows a guess wrong.** Warpine follows OS/2.

The changelog names both under "Changed", with what a program may notice.

### 8. Versions

From 1.0.0 on, Warpine's version follows [Semantic Versioning](https://semver.org/) for what is stable. Before that, a minor version may still change anything; the marks say what is meant to stay.

### 9. Where the marks live

One file, `targets/api_marks.toml`, holds a line per module and the exceptions with their reasons.
`gen_api` checks it (every module and header has a mark, every exception exists, no library in a program makes a call that promises less than the library), and makes the manual's list from it.
`warpine --compat` shows the marks. The recorded state that later changes are compared with is the next round's work.

By the twelve factors (https://12factor.net/): a release has its own number and is never changed afterwards (factor V), and a program can say what it depends on and be told when it is missing (factor II).

## Considered

- **Stable or not, two marks:** then the Task Bar's calls would be either promised for ever or look like the bus calls that others are invited to use.
- **SOM stable for 32-bit programs, provisional for WE:** the calls are the same and share their handlers. OS/2's part of it is fixed anyway (rule 1), and no round before 1.0 examines the rest.
- **REXX and MMPM/2 stable:** they are OS/2's too, but have open gaps (the macro space, few of the multimedia calls), and no round examines them.
- **All of it stable:** 1,098 of the 2,459 entry points (OpenGL, OpenGL ES, EGL, Vulkan, LIBUNI) are days old. A promise nobody has tested is worth little.

## Consequences

- An author can look up what will hold. A reader of a change can ask one question: is this call stable?
- Changes to stable calls cost more: a new call instead of an edited one.
- Warpine's own calls have one last round for corrections before 1.0.0 (round 5 of the plan). What it changes there moves to new ordinals too.
- An older Shell or System Setup left on a drive C gets errors from private calls that changed, not wrong behaviour.

**Warpine's choices:** all of it; OS/2 published no such marks.

**Sources:** Semantic Versioning 2.0.0, https://semver.org/; The Twelve-Factor App, https://12factor.net/.

**As built (2026-12-27):**
`targets/api_marks.toml`; `src/loader/api_marks.rs` reads it for `--compat` and `gen_api`; `gen_api check-marks` / `gen-marks` (`src/bin/gen_api/marks.rs`) check it against the calls and headers and write the manual's *What Stays the Same*.
`WrpStartProcess` (WARPINE.6), where Warpine starts a program that has DLLs, is no call of the list and shown as private.

**Tests:**
`gen_api`'s `every_call_and_header_has_its_mark`, `each_mistake_is_named` and `the_list_counts_each_call_by_its_own_mark`; `api_registry.rs`'s `the_report_says_what_each_call_promises` and `the_manuals_summary_has_the_reports_counts`; `api_marks.rs`'s own.

**Corrected after the round's review (2026-12-27):**
the 11 LIBUNI calls in the C library are stable by rule 4, which nothing had checked; `DosError`, `DosSetPriority`, `DosDevIOCtl` and `DosQuerySysState` are stubs the list of stubs had missed; the new-ordinal rule is for Warpine's own calls.
Before: 1,022 stable and 1,424 provisional. Test: `a_library_calls_nothing_that_promises_less`.

## Addendum (2026-12-27): the guard

The promise needs something outside the headers to be compared with. Two things are kept:

- **The record,** `targets/api_record.txt`:
  every ordinal, whatever its mark, and for what is stable the mark itself, each header and whether `os2.h` includes it, prototype, variable, type, structure with its fields, constant and macro with its text, at both widths, as clang reads them.
  `gen_api gen-record` only adds.
  A line that changed or went away fails `check-record` (a unit test, `ci/gen.sh` and CI's lint job), and has to be deleted by hand to be written anew, so every broken promise is a visible line in a commit.
- **Old programs,** `tests/old_programs/v0.7.0`:
  25 programs (13 32-bit, 12 WE) built once with v0.7.0's SDK, compared by their SHA-256, run by `old_programs_still_run` on each change.
  They hold what a record cannot: the C library, the start-up code, the linker's output and the calling rules inside a program that is not built again.
  From 1.0.0 on each minor release adds its own.

A name's type is written resolved (`HWND` is `u32`), so a changed typedef shows wherever it is used, and `const` counts. This is stricter than the ABI: such a line is deleted with a word in the commit.

**What it found at once:**

- Between v0.7.0 and today one stable thing changed: `PDRIVDATA` was `void *` and points to its structure now, and with it `DEVOPENSTRUC`'s `pdriv` and `DevPostDeviceModes`. The binary interface is the same.
- `struct icmp` was wrong for WE programs: `n_time`, `n_long` and `id_mask` had 64 bits, and the wire has 32 (RFC 792). It is corrected before it is recorded.
- `h_errno` was defined for WE programs too, which have no `tcp_h_errno`: the macro could not be used. It is the 32-bit programs' alone now. A macro that is an expression for one kind of program only fails the check.
- 34 stable calls are in no header (`NO_PROTOTYPE` in `record.rs`): `WrpTime64` and its three companions, `DosRawReadNPipe`, five of UCONV, 19 of TCPIP32 and others. Each gets a prototype or loses its mark before 1.0.0.

**Left out:** the bodies of inline functions, the C++ headers, and `const` or `volatile` of a pointer itself. Ordinals given up before this record began (sockets' of 0.0.30, SOM's own) are not listed as gone: no version since 0.1 has them.

**Tests:**
`record.rs`'s `a_record_reads_as_it_was_written`, `what_is_new_is_counted_only`, `what_changed_or_went_away_is_named`, `a_change_of_a_header_or_a_mark_breaks_the_record`, `a_missing_record_is_an_error`; `gen_api`'s `what_is_promised_is_kept`; `old_programs_still_run`, `every_release_kept_is_run`.

## Addendum (2027-01-01): what is promised is declared and recorded

1. **No stable call is without a prototype.** UCONV's five and 16 of TCPIP32's are in the headers now, two were in `resolv.h`, and `bsdselect` and `tcpip32_set_errno` are provisional (ADR-0182 addendum). `NO_PROTOTYPE` is gone: such a call fails the check.
2. **What a program compiles into itself is recorded as its text:** the parameters' names and the body of each inline function of a stable header (`inline`), and each declaration of the C++ headers (`c++`), with who may use a member, and the sizes of their classes and the order of their fields and virtual functions.
   The text is that after the preprocessor: no comments or line ends, and constants and macros as what they stand for. An old program keeps the old text; a new text must still do what it did with the same calls, so that a change is a line a reviewer sees.
3. **UCONV is whole for WE programs,** by the handlers of 32-bit programs, which now take their pointers at both widths.

**Left out:** `const` or `volatile` of a pointer itself, a prototype's parameter names, what a C header says to C++ alone, and which C++ header declares a name.

**Tests:** `record_cxx.rs`'s `a_text_is_tidied_without_touching_its_strings`, `a_change_of_a_cxx_header_shows`; `samples/uni_test` as a 32-bit and a WE program.

## Addendum (2027-01-02): 0.10.0 is the trial

Decision 8 let any minor version before 1.0.0 change anything. From 0.10.0 on, what is stable changes only for the two reasons of decision 7, as if 1.0.0 were out, so that a fault in the promise shows before it is given for good.
A stable call that turns out not to be robust and sound may still become provisional in 1.0.0; after that no call can.
What is provisional or private is as free as before.
