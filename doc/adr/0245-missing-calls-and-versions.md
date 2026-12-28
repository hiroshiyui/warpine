# 0245. Missing calls, and Warpine's version

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

Of OS/2's public 32-bit calls and those of its libraries, 452 are missing in Warpine, stubs counted as missing. Nothing says which will come, so an author cannot tell a gap from a decision.
Some would change calls that ADR-0243 promises to keep as they are, and so cannot wait until after 1.0.

A program that needs a missing call learns it late, or never:

- A missing number is found only when the program calls it. The call then answers 0 or an error, and in PM 0 may be taken for a good answer.
- A missing name leaves the address as the linker wrote it. A program that calls it jumps anywhere.
- A missing DLL is only logged. Its calls answer 0, which for many calls means success.
- `DosQueryProcAddr` says that a missing call is there, for the text console's modules.
- No call tells which Warpine is running. `DosQuerySysInfo` gives OS/2's version, 4.5.

## Decision

### 1. Every missing call has one answer

`targets/missing_calls.toml` holds it with its reason: a line for each module, and one for each call that differs, as `api_marks.toml` does for the marks.

| Answer | Meaning | Calls |
|---|---|---|
| **before 1.0** | ordinary programs use it, or adding it later would change a stable call | 69 |
| **later** | described publicly, and changes no other call: it may come in any 1.x | 259 |
| **never** | not planned: no public description, or something Warpine does not have. A new source or a program that needs it opens the question again | 124 |

`gen_compat check` and a test fail for a missing call without an answer, and for an answer to a call that is there. The manual's list is made from the file.
The 310 missing 16-bit calls have one answer together, *never*, by ADR-0220: one is added when a 32-bit program is found to make it.

### 2. Before 1.0

They are built by the round of their area (6, 7 or 8), not by this one.

| Module | Calls | Reason |
|---|---|---|
| DOSCALLS (2) | `DosError`, `DosSetPriority` | A stub that says it did what it did not (round 6) |
| PMGPI (21) | `GpiCallSegmentMatrix`, `GpiDrawDynamics`, `GpiDrawFrom`, `GpiPop`, `GpiQueryAttrMode`, `GpiQueryBoundaryData`, `GpiQueryDrawControl`, `GpiQueryInitialSegmentAttrs`, `GpiQuerySegmentAttrs`, `GpiQuerySegmentPriority`, `GpiQuerySegmentTransformMatrix`, `GpiQueryStopDraw`, `GpiRemoveDynamics`, `GpiResetBoundaryData`, `GpiSetAttrMode`, `GpiSetDrawControl`, `GpiSetInitialSegmentAttrs`, `GpiSetSegmentAttrs`, `GpiSetSegmentPriority`, `GpiSetSegmentTransformMatrix`, `GpiSetStopDraw` | Kept segments are drawn with the transforms and attributes of the moment, as orders: changes GpiDrawSegment and GpiDrawChain (round 8) |
| PMGPI (19) | `GpiImage`, `GpiPtVisible`, `GpiQueryBitmapDimension`, `GpiQueryCharSet`, `GpiQueryColorData`, `GpiQueryDefCharBox`, `GpiQueryDevice`, `GpiQueryKerningPairs`, `GpiQueryNearestColor`, `GpiQueryNumberSetIds`, `GpiQueryRealColors`, `GpiQuerySetIds`, `GpiRectVisible`, `GpiSetBitmapDimension`, `GpiSetCurrentPosition`, `GpiPolyLineDisjoint`, `GpiFloodFill`, `GpiQueryLogicalFont`, `DevQueryDeviceNames` | Ordinary programs use it (round 8) |
| PMGPI (8) | `GpiMarker`, `GpiPolyMarker`, `GpiQueryMarker`, `GpiQueryMarkerBox`, `GpiQueryMarkerSet`, `GpiSetMarker`, `GpiSetMarkerBox`, `GpiSetMarkerSet` | Markers: charts use them, and GpiSetAttrs has them as a kind of its own (round 8) |
| PMWIN (6) | `WinCancelShutdown`, `WinGetSysBitmap`, `WinLockVisRegions`, `WinQueryObjectWindow`, `WinSubstituteStrings`, `WinWindowFromDC` | Ordinary programs use it (round 7) |
| PMWIN (6) | `WinEnablePhysInput`, `WinFocusChange`, `WinIsPhysInputEnabled`, `WinQuerySysModalWindow`, `WinSetSysModalWindow`, `WinSetKeyboardStateTable` | System-modal windows change who gets input, which stable calls depend on (round 7) |
| PMWIN (3) | `WinQueryQueueInfo`, `WinSetMsgMode`, `WinSetSynchroMode` | They change the order and way messages arrive (round 7) |
| SESMGR (4) | `DosStartSession`, `DosSelectSession`, `DosSetSession`, `DosStopSession` | Programs start and end others by it (round 6) |

The segments are the largest part. Round 8 is therefore split: 8 is drawing, 8b is profiles, printing, drag and drop, and help.
`GpiOpenSegment` empties a segment that exists already. With the orders, round 8 checks that against the GPI Guide.

### 3. Later

| Module | Calls | Reason |
|---|---|---|
| DOSCALLS (5) | `DosSuppressPopUps`, `DosReplaceModule`, `DosQueryThreadContext`, `DosPerfSysCall`, `DosCreateThread2` | Described publicly, changes no other call |
| DOSCALLS (3) | `DosDevIOCtl`, `DosFSCtl`, `DosQuerySysState` | A stub that fails honestly; functions come as programs need them |
| DOSCALLS (1) | `DosShutdown` | Comes with shutting the session down (WinShutdownSystem) |
| HELPMGR (15) | `DdfInitialize`, `DdfPara`, `DdfSetFormat`, `DdfSetTextAlign`, `DdfSetColor`, `DdfInform`, `DdfSetFontStyle`, `DdfHyperText`, `DdfBeginList`, `DdfListItem`, `DdfEndList`, `DdfText`, `DdfMetafile`, `DdfSetFont`, `DdfBitmap` | Building help text at run time (Ddf): described publicly, changes no other call |
| PMGPI (19) | `GpiBeginElement`, `GpiComment`, `GpiDeleteElement`, `GpiDeleteElementRange`, `GpiDeleteElementsBetweenLabels`, `GpiElement`, `GpiEndElement`, `GpiErrorSegmentData`, `GpiGetData`, `GpiLabel`, `GpiOffsetElementPointer`, `GpiPutData`, `GpiQueryEditMode`, `GpiQueryElement`, `GpiQueryElementPointer`, `GpiQueryElementType`, `GpiSetEditMode`, `GpiSetElementPointer`, `GpiSetElementPointerAtLabel` | Editing the elements of a segment: needs the orders of round 8, changes nothing without being asked for |
| PMGPI (11) | `GpiCorrelateChain`, `GpiCorrelateFrom`, `GpiQueryPickAperturePosition`, `GpiQueryPickApertureSize`, `GpiQueryTag`, `GpiSetPickAperturePosition`, `GpiSetTag`, `GpiQueryDefTag`, `GpiSetDefTag`, `GpiCorrelateSegment`, `GpiSetPickApertureSize` | Finding what lies under the pointer (tags, correlation): off until a program turns it on |
| PMGPI (8) | `GpiLoadFonts`, `GpiQueryFontFileDescriptions`, `GpiUnloadFonts`, `GpiQueryFaceString`, `GpiQueryFontAction`, `GpiLoadPublicFonts`, `GpiUnloadPublicFonts`, `GpiQueryFullFontFileDescs` | A program's own font files: a parser of files from outside, needing its own ADR |
| PMSPL (18) | `SplMessageBox`, `SplControlDevice`, `SplReleaseJob`, `SplHoldJob`, `SplDeleteJob`, `SplQueryJob`, `SplSetJob`, `SplEnumJob`, `SplCreateQueue`, `SplHoldQueue`, `SplReleaseQueue`, `SplDeleteQueue`, `SplSetQueue`, `SplCreateDevice`, `SplSetDevice`, `SplDeleteDevice`, `SplPurgeQueue`, `SplCopyJob` | A print queue that keeps jobs, which Warpine does not have yet; changes no other call |
| PMWIN (10) | `WinQueryWindowModel`, `WinSetDesktopBkgnd`, `WinQueryDesktopBkgnd`, `WinSaveWindowPos`, `WinSetPointerOwner`, `WinLockPointerUpdate`, `WinQueryVisibleRegion`, `WinSetVisibleRegionNotify`, `WinSetSysPointerData`, `WinQuerySysPointerData` | Described publicly, changes no other call |
| PMWP (6) | `WinShutdownSystem`, `WinRestartWorkplace`, `WinQueryActiveDesktopPathname`, `WinUnlockSystem`, `WinLockupSystem`, `WinWaitForShell` | Described publicly; the module is provisional |
| VIOCALLS (4) | `VioDeleteSetId`, `VioCreateLogFont`, `VioQuerySetIds`, `VioQueryFonts` | Character sets of a program's own in a text window |
| REXXAPI (7) | `RexxAddMacro`, `RexxDropMacro`, `RexxClearMacroSpace`, `RexxLoadMacroSpace`, `RexxQueryMacro`, `RexxReorderMacro`, `RexxSaveMacroSpace` | The macro space (ADR-0085); the module is provisional |
| MDM (2) | `mciMakeGroup`, `mciDeleteGroup` | Groups of devices; the module is provisional |
| TCP32DLL (1) | `rexec` | Runs a command on another host: obsolete, but described |
| SOM (9) | `SOMCreateMutexSem`, `SOMDestroyMutexSem`, `SOMEndThread`, `SOMGetThreadHandle`, `SOMGetThreadId`, `SOMKillThread`, `SOMReleaseMutexSem`, `SOMRequestMutexSem`, `SOMStartThread` | A program's own thread and semaphore routines for SOM: no public ordinal, so by name |
| MCIAPI (16) | all that are missing | Playing and recording by one call; needs its own plan |
| MMIO (105) | all that are missing | Multimedia files; needs its own plan |
| DIVE (19) | all that are missing | Direct video; needs its own plan |

### 4. Never

| Module | Calls | Reason |
|---|---|---|
| DOSCALLS (9) | `DosQueryRASInfo`, `DosDynamicTrace`, `DosAliasPerfCtrs`, `DosConfigurePerf`, `DosDeconPerf`, `DosRegisterPerfCtrs`, `DosQueryABIOSSupport`, `DosProfile`, `DosForceSystemDump` | For tracing, dumps and performance counters of the OS/2 kernel |
| DOSCALLS (1) | `DosFSAttach` | Drives are mapped by the user, not attached by programs |
| DOSCALLS (1) | `DosPhysicalDisk` | No program may reach a raw disk |
| DOSCALLS (14) | `DosSetCp`, `DosOpenChangeNotify`, `DosResetChangeNotify`, `DosCloseChangeNotify`, `DosInitializePorthole`, `DosQueryHeaderInfo`, `DosPMPostEventSem`, `DosPMWaitEventSem`, `DosPMRequestMutexSem`, `DosPMWaitMuxWaitSem`, `DosPM16SemChk`, `DosPM16SemRst`, `DosSGQueryTopmost`, `DosSystemService` | OS/2's own, without a public description |
| DOSCALLS (5) | `DosOpenVDD`, `DosRequestVDD`, `DosCloseVDD`, `DosQueryDOSProperty`, `DosSetDOSProperty` | Warpine has no DOS sessions and no virtual drivers |
| DOSCALLS (1) | `DosDebug` | Debuggers attach from outside (--gdb, ADR-0102) |
| DOSCALLS (1) | `DosTIB` | No call: a value the loader gives (it does) |
| PMGPI (17) | `GpiSuspendPlay`, `GpiResumePlay`, `DevStdOpen`, `GpiQueryTabbedTextExtent`, `GpiTabbedCharStringAt`, `GpiQueryRasterizerCaps`, `GpiSetFontMappingFlags`, `GpiQueryFontMappingFlags`, `GpiBeginInkPath`, `GpiEndInkPath`, `GpiStrokeInkPath`, `GpiAbortPath`, `GpiQueryMitreLimit`, `GpiQueryPath`, `GpiSetMitreLimit`, `DevPostEscape`, `GpiOval` | Without a public description |
| PMSHAPI (1) | `WinSwitchProgramRegister` | Without a public description |
| PMSPL (15) | `SplInit`, `SplStdOpen`, `SplStdClose`, `SplStdStart`, `SplStdStop`, `SplStdDelete`, `SplStdGetBits`, `SplStdQueryLength`, `PrtOpen`, `PrtWrite`, `PrtDevIOCtl`, `PrtClose`, `PrtAbort`, `SplQueryJobId`, `SplQmSetup` | For printer drivers and queue processors of OS/2 1.x, without a public description |
| PMWIN (8) | `KbdPacket`, `WinMsgSemWait`, `WinMsgMuxSemWait`, `WinGetErasePS`, `WinReleaseErasePS`, `WinStretchPointer`, `WinSetClipRegion`, `WinQueryClipRegion` | Without a public description |
| PMWIN (4) | `WinSetClassThunkProc`, `WinQueryClassThunkProc`, `WinSetWindowThunkProc`, `WinQueryWindowThunkProc` | For windows of 16-bit programs, which are not run (ADR-0220) |
| PMWP (9) | `WinShutdownAndReboot`, `WinShutdown`, `OldWinCreateObject`, `ShlGetUserWordPtr`, `WinRestartWPDServer`, `WinRestartSOMDD`, `WinIsWPDServerReady`, `WinIsSOMDDReady`, `WinNotebookButtonFromID` | Distributed SOM, or without a public description |
| VIOCALLS (3) | `VioDeRegister`, `VioRegister`, `VioGlobalReg` | Replaces the text console for all programs: from 16-bit OS/2 |
| KBDCALLS (2) | `KbdRegister`, `KbdDeRegister` | Replaces the keyboard calls for all programs: from 16-bit OS/2 |
| REXXAPI (5) | `RexxLoadSubcom`, `RexxCallExit`, `RexxCallSubcom`, `RexxCallFunction`, `RexxExecuteMacroFunction` | The interpreter's own, without a public description |
| TCP32DLL (6) | `Raccept`, `Rbind`, `Rconnect`, `Rgethostbyname`, `Rgetsockname`, `Rlisten` | SOCKS versions of the socket calls: obsolete |
| SOM (2) | `somSaveMetrics`, `somWriteMetrics` | Without a public description |
| MCIAPI (5) | all that are missing | 16-bit |
| LIBUNI (9) | `UniMakeKey`, `UniGetOverride`, `UniGetColval`, `UniProcessUconv`, `Locale`, `UniMakeUserLocale`, `UniSetUserLocaleItem`, `UniDeleteUserLocale`, `UniCompleteUserLocale` | For OS/2's own locale editor, or without a public description |
| OPENGL (5) | `gluDeleteMesh`, `pglConfigList`, `pglInternalGetCharBitmap`, `pglSelectColorIndexPalette`, `pglNoop` | Without a public description, or for screens with palettes |
| PMDRAG (1) | `DrgQueryFormat` | Without a public description |

### 5. What WE programs lack

The same file answers for calls that 32-bit programs have and WE programs do not.

- **Before 1.0:**
  the large-file calls (`DosOpenL`, `DosSetFilePtrL`, `DosSetFileSizeL` and their `DosProtect` forms), `DosDumpProcess`, `WinCreateDlg`, `WinSetErrorInfo`, and the calls that only lack a prototype:
  the four time calls and five of UCONV.
- **Later:** REXX and MMPM/2, and the raw pipe calls.
- **Never:** what is about selectors or 16-bit programs.

### 6. A WE program that needs a missing call is refused

Before its first instruction it is told in one message everything that is missing, with the name of each:

    TOOL.EXE needs calls that Warpine 0.9.0 does not have:
      PMGPI.366 GpiCorrelateChain
    A newer Warpine may have them.

- A missing DLL is named the same way.
- `DosExecPgm` fails with `ERROR_INVALID_ORDINAL` (182) or `ERROR_PROC_NOT_FOUND` (127), and `DosLoadModule` too, for a DLL with such an import.
- A program that can do without a call asks for it with `DosQueryProcAddr`, which answers 127 for what is missing, in every module.
- A stub is no missing call: it is there and answers.

WE is young, and its programs are linked with an SDK that knows the calls, so this stops few programs and none by surprise.

### 7. A 32-bit program starts, and stops at the call

OS/2 programs often import calls they never make, so refusing them would stop programs that work today. Such a program starts, and the log names what is missing.
If it makes the call, it ends as after an error it did not handle: its exit list runs, the crash box and the crash report name the call, and nothing is answered for it.

This is stricter than today, where the call answers 0 or an error and the program goes on.
A program may have worked that way by luck. For it there is a setting, `calls.missing = "fail"` (`WARPINE_MISSING_CALLS=fail`), with which the call answers as today. The default is `"stop"`.

### 8. `WrpQueryVersion`

    APIRET APIENTRY WrpQueryVersion(PWRPVERSION pver);

- `WRPVERSION` begins with its size, `cb`, set by the caller, then `ulMajor`, `ulMinor` and `ulPatch`. Later fields go to the end; a caller with the shorter structure gets the shorter answer.
- It is WARPINE.61, for both widths, and *stable*.
- A program that must also run on an older Warpine gets it by `DosQueryProcAddr`: 127 means older than this call.
- A program should ask for the call it needs rather than compare versions. The version is for messages, reports and known faults.
- `DosQuerySysInfo` stays with OS/2's version, which old programs compare.

By the twelve factors (https://12factor.net/): a program's dependencies are declared and checked, not assumed (factor II); the setting comes from the environment as all do (factor III); a release has its own number (factor V).

## As built

- **What WE programs lack** was one list too short:
  SO32DLL, TCP32DLL and TCPIP32 as a whole are *never* (TCPIP64 has their sockets, ADR-0181), `somPrintf`, `somLPrintf` and `TypeCodeNew` *later* (a variable number of arguments), `somSaveMetrics` and `somWriteMetrics` *never*.
  A test holds the list against the loader.
- **`DosExecPgm`** looks for calls of Warpine's own modules, and answers before a process is made. Whether a DLL is there and has what is wanted is found by the new process, which knows its own search path: it says so and ends with code 1.
- **The error** is that of the first missing import: 182 by number, 127 by name, 126 for a DLL.
- **With `calls.missing = "fail"`** a call answers `ERROR_INVALID_FUNCTION` in the modules whose calls give a code (the Control Program's, the spooler's, REXX's, Warpine's own), `ULS_NOTIMPLEMENTED` for LIBUNI's that do, else 0:
  what most others give when they fail, but success for a multimedia call or one of a program's own DLL.
- **4095 missing imports** have a place each. More share the last one, whose message then says "one of its many missing calls". No more than 4096 of a file are looked at.
- **Two DLLs that import from each other** are not linked both ways: what the one loaded second needs of the first counts as missing. Warpine never linked it; the calls answered 0, and the log said "circular import".
- **`WrpQueryVersion`** sets `cb` to what it filled, so that a program built for a later Warpine sees which fields an older one knew.

**Tests:** `loader/missing.rs`; `samples/missing_call_test` at both widths (`test_a_missing_call_ends_a_32_bit_program`, `test_we_missing_calls_from_gcc` and `_clang`); `gen_compat`'s for the list.

## Considered

- **Refusing 32-bit programs too, as OS/2 does:** correct, but it stops programs that never make the call.
- **Going on with 0, as today:** the program fails later, far from the cause, or writes wrong data.
- **No setting:** simpler, but a program that runs today might stop with no way back.
- **All 452 before 1.0:** a call added later breaks nothing. Only the ones in section 2 do, or are missed by ordinary programs.
- **A version in the program's file ("needs 1.2"):** its imports say the same more exactly.

## Consequences

- An author sees what is missing, and whether to wait for it.
- Rounds 6 to 8 get 69 more calls, and round 8 becomes two.
- A new entry in the lists of OS/2's calls has to be answered at once.
- The message needs its translations.

**Warpine's choices (unverified):** the answers; the order of the message; that a 32-bit program ends at the call; the setting; `WrpQueryVersion`.

**Sources:** `doc/compat/SOURCES.md` (which reference describes each call); the EDM/2 pages of [DosSuppressPopUps](https://www.edm2.com/index.php/DosSuppressPopUps) and [DosReplaceModule](https://www.edm2.com/index.php/DosReplaceModule).
