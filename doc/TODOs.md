# Warpine TODO List

Open work only, highest priority first. Finished work is in the [CHANGELOG](../CHANGELOG.md), the [Developer Guide](developer_guide.md), the [Reference Manual](reference_manual.md) and the [ADRs](adr/README.md); unconfirmed behaviour in [Unverified behaviour](unverified.md). Everything follows the near-clean-room policy (CLAUDE.md). Items marked 🚧 wait on a source: see [Blockers](#blockers).

## Primary goals

Every item below serves these goals, in this order:

1. **Security is the most critical consideration.**
2. **A robust and sound system architecture and API design.**
3. **The best practices of software engineering, applied as far as possible.**
4. **Usability and accessibility matter, and are always to be considered.**
5. **Not only keeping the OS/2 API alive, but giving it new life: able to support modern operating-system and computing concepts.**

## Security

- [ ] **Namespaces for packages** (ADR-0169; steps 1, 2 and 4 done and on by default, `WARPINE_NAMESPACES=off` turns them off)
  - [ ] `ci/check_desktop.sh` on X11 and other GPUs (passed on Wayland with PipeWire and NVIDIA, 2026-12-07).
  - [ ] Step 3: the desktop server and the Workplace Shell on the same check.
  - [ ] `ci/check_desktop.sh` sees a blank window only with `CHECK_SHOTS=1` on KDE (`spectacle`, 2026-12-11): a screenshot tool for X11, GNOME and wlroots desktops, and a `wps-desktop` check (the shell's desktop below a program on a real display).
  - [ ] Packages run without namespaces can still `connect` to any Unix socket they can name (Landlock does not mediate `connect`, a seccomp filter cannot read the address): since ADR-0200 only where no package starter answers (`WARPINE_PACKAGE_STARTER=off`, a confined program that outlived every program the host started by more than 5 s), under `--gdb`, with `WARPINE_NAMESPACES=off`, or where the kernel refuses namespaces (then refused unless started by a confined process).
- [ ] **The desktop server and packages** (ADR-0169 addendum, code review 2026-12-08)
  - [ ] A package run without namespaces is known to the server only by its own `Confine`; a process that opens a second connection without it is not confined there (its link's own checks still apply). Only namespaces close this: since ADR-0200 they are made for packages that confined programs start too, so this is left only in the cases of the item above.
- [ ] **Per-application permissions** (packages' manifests are enforced since ADR-0165 step 6; this item is for programs outside packages and for asking the user)
  - [ ] **A program's permissions file: what is left** (`PROG.PERMISSIONS`, ADR-0211 addendum, step 6 built). It runs in no namespaces: `network = "loopback"` narrows to no network, and it can `connect` to a Unix socket it can name. It gets no bus (no ID to hold a policy to). Its children's user profile is read-only where its own is not (`ProfileTable::confine`). A file on the host beside the program only: none for a program inside a drive's `.WAP`, and no System Setup page writes one.
  - [ ] The desktop server asking the user when a program reaches for more.
- [ ] **Application permissions after Flatpak's model** ([Flatpak's sandbox permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html); requested 2026-12-18; designed in ADR-0211, accepted 2026-12-18, whose open steps are the items below; Warpine's own design, unverified). Grow the `.WAP` manifest's `[permissions]` (ADR-0165: `read` / `write`, `network`, `devices`, `[bus]`) into a full vocabulary, in a new manifest format, and give programs outside packages the same one (with the item above):
  - [ ] **The default sandbox's other rows in the one test.** Stated in the reference manual (*Application Packages: the Default Sandbox*) and tested as one set for files, network and profile (`wap_hello default`, a manifest granting nothing); the bus, windows and devices rows are held only by their own tests.
  - [ ] **Devices.** `sound` (enforced), `printer`, `serial` as today, plus the GPU, input devices (game controllers) and USB devices chosen by vendor, product or class with denials winning (Flatpak's `--usb=vnd:…+dev:…`, `cls:CC:SS`, `--nousb`), each when Warpine reaches that device class. `--device=all` gets no equivalent.
  - [ ] **The bus.** As Flatpak's session-bus default: own the package's ID and its sub-names, talk to the names it owns and Warpine's services; anything wider named one by one (`talk`), and whole-bus access only as a marked dangerous grant. The host's session bus stays out of reach (ADR-0171).
  - [ ] **The file portal's limits** (ADR-0211 addendum, step 3 built): only a package's first process has it (a program it starts, or a package run without namespaces, shows its own dialog over its grants); only opens go through it (`DosQueryPathInfo`, `DosDelete`, `DosMove`, `DosFindFirst` of a portal file fail until a kept grant's next start); dialogs with the program's template or procedure, modeless ones and multiple selection stay in the package; the package's thread does not dispatch messages while the Shell's dialog is up; folders cannot be picked. The portal's round trip to the anchor runs inside `DriveManager::open_file`, under the drive manager's lock (ADR-0168 wants I/O after it): for each refused or missing open of a package, 5 s at worst, after which the portal is closed. Check the dialog on a real desktop (`ci/check_desktop.sh`).
  - [ ] **Other portals.** Opening a URI with its associated program; screenshots and inhibiting the session's end, later.
  - [ ] **Overrides and stored grants changed from System Setup.** The Packages page lists a package's overrides and its portal files (`WrpQueryPackageGrants`), but changes none: only `warpine --settings deny-grant | allow-grant | forget-grant` does (ADR-0211 addendum, step 4). A way for the page to ask the host, with the user confirming outside the guest, is not designed. Denying a place inside a granted folder drops the whole grant (Landlock takes nothing out of a granted folder); the bus has no override words.
  - [ ] **Dangerous grants: what is left** (ADR-0211 addenda, step 5 built; answers taken back by `--forget-grants` since round ten K1): the question on a real desktop (`ci/check_desktop.sh`); a package that starts a file of its own ID with wider grants through the package starter has only the unit test of the decision (`asks_about_dangerous`), as no test host refuses namespaces to one process and not to the starter; whole-bus access and USB classes join the list when a manifest can ask for them.
  - [ ] **The Shell grants a file opened from a folder** (precondition for narrowing the Text Editor's package). The Text Editor keeps `write = ["C:\\"]`, a dangerous grant asked about once at its first start (the user's decision, 2026-12-18): with named folders alone it could not open a file elsewhere on drive C by its name. It can move to format `"4"` with named folders and the file portal once the Workplace Shell, starting a package's program with a file the user opened from a folder view (or dropped on it), records that file in the permission store as it does one picked in the dialog (`WrpGrantFile`), so the program's portal opens it.
  - [ ] **Conditional grants** (Flatpak 1.17's `--socket-if` / `--device-if`): only if a real package needs one; otherwise left out.
- [ ] **Host confinement** (Landlock ADR-0111, seccomp ADR-0124; `ci/check_desktop.sh` passed on Wayland with PipeWire and NVIDIA, all five checks, the desktop server compositing on the GPU; the shader cache and `/proc` thread naming stay refused, ADR-0111 addendum)
  - [ ] Run it on X11, native PulseAudio and other GPU drivers, widening the policy where it reports a difference; namespaces only if those leave gaps.
  - [ ] Close the runtime directory's Unix sockets to an escaped process (the user's D-Bus can start an unconfined unit; ADR-0111 addendum 2026-12-03): Landlock socket scoping, a narrower read-write rule, or a seccomp `connect` rule after the display and audio sockets are open.
- [ ] **Fuzzing** (ADR-0112)
  - [ ] Font readers, once Warpine reads guest-supplied fonts (none today).
  - [ ] The `ipf_file` target grows with the INF / HLP reader (ADR-0132).
  - [ ] The loader under a fuzzer, what is left: the initialisation calls themselves (they run guest code) and resource objects' allocation. Everything before a module's first instruction is fuzzed as `loader_image` since round six (ADR-0112 addendum 2026-12-13), and the module tables at run time (handles, counts, pending initialisations, resources, module names) as `loader_runtime` since round eleven (addendum 2026-12-19).

- [ ] **What CPU programs see, and side channels** (ADR first; 2026-12-21): Warpine passes the host's CPUID through, NX enforced (`kvm_backend.rs`). Not decided: a fixed, documented feature set, so programs behave alike on every host and do not rely on features Warpine does not support; and the stance on speculative-execution attacks between a guest and its own Warpine process, and between programs (the host kernel's KVM mitigations do most of it; the record states what Warpine adds or relies on).
- [ ] **Trusting and updating packages** (ADR first; 2026-12-21): `.WAP` packages may be signed (ADR-0165), but there is no trust store: which keys are trusted, how a key is revoked, and how a newer version of a package replaces an installed one, its data kept.
- [ ] **A session service that dies** (2026-12-21): a test kills the desktop server, the message bus, the service manager (and the GPU process of ADR-0217, once built) in the middle of a call, and checks that programs get errors rather than hang, and that the service starts again.

## SOM / Workplace Shell

The SOM kernel (ADR-0059–0063, 0070–0073, 0122, 0126) is done; the WPS is to be a PM application on it. Sources: the Warp 4 Toolkit's SOM and WPS guides and references, IBM's OS/390 SOMobjects books and the SOMobjects 3.0 Toolkit books (`doc/references/`, never committed; URLs in the README). The object model is SOM (ADR-0127).

- [ ] **Drag items by serial** (ADR-0191 addendum 2026-12-12): a `DRM_OBJECT` item's `ulItemID` is still the object's pointer, checked against the live objects, as Workplace programs read it; an object made at a freed one's address during a drag would pass. A serial would need a field of the item that programs do not read.
- [ ] **Kernel calls missing**: applying IBM-built classes (their apply-stub protocol is not public).
- [ ] 🚧 **IBM's SOM.DLL ordinals 48+ and control blocks**: Warpine's own ordinals (3072+, ADR-0123) serve programs built from source; IBM-built binaries need IBM's.
  - [ ] IBM's ordinals and the initializer / destructor / assignment control blocks.
  - [ ] Unused by `somBuildClass` (ADR-0073): DirectToSOM classes, migrated methods, `somDynamicSCI` (not in the public documentation), `inheritVars` (the Reference gives no meaning to its bits).
  - [ ] The Interface Repository (ADR-0145): IBM's `.ir` files are not read.
- [ ] **`somidl`**, if needed: OIDL `.csc` input, `TC_<Name>` TypeCode constants for declared types (the kernel has TypeCodes, ADR-0128), DSOM.
- [ ] **Smaller**: C++ SOM objects on the stack and in static storage; `SOMU` classes, IDL metadata.
- [ ] **WPS classes** (ADR-0129: guest code in the SDK's `libwps.a`)
  - [ ] Pop-up menus: Print for objects other than plain text files (a folder's contents, a program's details), and a choice of printer (no printer objects: Print uses the PDF printer); a plain text file's long lines are wrapped by bytes, so a DBCS character at the edge can be split between two lines.
  - [ ] `WPDataFile`'s own methods left: the Settings notebook's Type and Become pages (`wpAddFileTypePage`, `wpAddBecomePage`), and printing other than plain text and Warpine's metafiles (`wpPrintPifFile`, `wpPrintPrinterSpecificFile`, `wpPrintUnknownFile`); `wpRenderFromClipboard` writes text formats only.
  - [ ] `WPFolder`'s views: the Include criteria of several classes at once (the Reference's `CLASSCRITERIA` list; Warpine's criteria name the details class's fields only), abstract objects moved between processes (copied and shadowed by their handle since round eight S8; a move needs one owner of the awake object, the Shell, ADR-0170), a program's own classes whose `wpclsQueryDetailsInfo` link their static `CLASSFIELDINFO`s after their parent returns, as the Programming Reference's sample does: two threads asking for two sibling program classes' columns at once share those statics as the classes' own code links them (libwps's own columns are each thread's since round nine S2, and no lock is held across a class's query).
  - [ ] Several threads at once, what is left (ADR-0130 addendum 2026-12-11: the profile's lock, one handle allocator and the lists are done; ADR-0191: lock counts, `wpclsQueryObject`'s find-and-lock and one file's object for two threads at once): a program's classes' details chains (above).
  - [ ] A removable drive's disk on the desktop, with `WPDisk`'s Lock and Eject items, once Warpine has removable drives.
  - [ ] `WPDesktop`'s lockup settings and menu items (its Shut down is in, ADR-0190; the Archive page since round eight S7); an archive of the desktop's own objects (their EAs in `C:\Desktop`) beside the profiles and `CONFIG.SYS`.
  - [ ] `WPProgramFile` associations, its DOS / WIN-OS/2 types; menu items other than programs on a data file's Menu page, and a folder's own menu items on its Menu page (round eight S9 gave it the menu bar's choices; ADR-0144 addendum 2026-12-16).
  - [ ] The other settings pages (Include criteria over dates, sizes, names, titles, a class's own fields since round eight S2, and a file's type and attributes since round nine S5; the tree and details View pages, `ICONVIEW=INVISIBLE` and the views' fonts since S3; the File pages' key phrases and history, an icon file on the General page and page numbers since S4; `.HISTORY` entries added since round nine S5; open: editing an icon's pels); JPEG folder backgrounds (`.BMP`, RLE4 and RLE8 since round eight S5, PNG and the filling mode since ADR-0208, which draws them on the host; JPEG under *Backgrounds and wallpapers* below).
- [ ] **The system message bus's follow-ups** (ADR-0166 and its follow-ups ADR-0167, 0170 and 0171: the steps done are in their addenda)
  - [ ] `org.warpine.Settings` signals colour and country changes (round nine S6): fonts and the code page do not change at run time yet; with `WARPINE_DESKTOP=local` each program keeps colours of its own (ADR-0154), so there is no session-wide change to signal.
  - [ ] Notifications on the host (ADR-0171): the XDG portal when Warpine runs in a Flatpak.
- [ ] **`.WAP` packages, what is left** (ADR-0165, all eight steps built; the addenda say what each step left)
  - [ ] The `serial` and `printer` grants, once Warpine has serial ports and printers (`sound` is enforced).
  - [ ] Drags from a package to other programs: the target must read a copy the package can no longer change (today a package's drags count as no drop over other programs' windows, and its messages reach none of them but DDE's).
  - [ ] Package DLLs for the GDB stub (it takes host files).
  - [ ] Asking the user on the desktop when a package starts an unsigned one of another ID: since round eight K3 the user allows it beforehand (`warpine --allow-package-start STARTER TARGET`), and the refusal names that command; a box shown at the start (Warpine's own, beyond a package's reach, as the crash box) would ask instead.

## Kernel and processes

- [ ] **Module loads from two threads at once** (found in round eleven K3): `DosLoadModule`, `WinLoadLibrary` and `SOMLoadModule` are not serialized. One thread's `take_pending_init` can take another's pending `_DLL_InitTerm` calls, so the other returns its handle before its DLL is initialised. Two threads loading the same new module can both load it. Thread B's chain may also run A's initialisation, and report its failure as B's `ERROR_INIT_ROUTINE_FAILED`; A, given its handle early, may free its module while B's chain still holds its entry, which then runs in freed memory (a guest fault, no host effect). A load lock from the lookup to taking the pending calls is not enough alone: a later loader's fast path (`find_by_name`, `increment_refcount`) must also wait while the module's initialisation runs, so a module needs an "initialising" state.
- [ ] **A failed `DosLoadModule` keeps what it loaded** (code review of round eleven): when module A loads its import B and then fails (its fixups, B's own refusal now stops it), B stays loaded with its initialisation pending, to run in some later, unrelated load's chain, or never. The failed load should give back the modules it loaded.
- [ ] **`DosQueryFSAttach`'s levels:** it reads the drive from `pszDeviceName` at every level: `FSAIL_DRVNUMBER` (the drive by `ulOrdinal`, 1 for A:) and `FSAIL_DEVNUMBER` (the `ulOrdinal`-th character or pseudo device) are documented in the Control Program Reference but not followed (found 2026-12-21).

- [ ] **Processes** (ADR-0090)
  - [ ] Locks held across a wait on other processes, what is left (ADR-0193 rule 5): `thread_slots` stays held across the session directory's `flock`: it is the in-process half of that lock (`flock` does not keep two threads of one descriptor apart), and no other lock is held with it. `threads.table` is let go before a thread's vCPU is made (`Threads::reserve_thread`, 2026-12-15). (A mixed muxwait list and a profile writer wait with no lock of the process held since 2026-12-12.)
  - [ ] Kernel invariants (ADR-0193 rule 8): debug builds check the memory, semaphore, queue, thread, critical-section and file-handle tables after every DOSCALLS and QUECALLS call (`check_kernel_invariants`; the last three by `try_lock`, as their locks are held across waits); checks across two tables (mutex owners against running threads, the pipe table against the drive manager's reserved numbers) are made only while the calling thread is the process's only one, and at the process's end (ADR-0193 addendum 2026-12-16): a program with several threads is not held to them between its quiet points. The `session_records` fuzz target covers queue requests, thread-directory records, `/proc` stat lines (round three) and the shared semaphore slots (round four: their codec moved into `session_records.rs`), and since round seven the `shmem` arena table, the `queues` table and the `trees` lines (ADR-0112 addendum 2026-12-15).
- [ ] **Queues between processes** (ADR-0172 addendum)
  - [ ] Package records (ADR-0172 addendum 2026-12-10, part 2) name each package's anchored process to queue owners; a process a package's process starts without namespaces (its starter already confined, so unable to write the guarded directory) has none, and there the namespace and the writer's own check remain.
- [ ] **Signals** (ADR-0035, 0093)
- [ ] **Pipes**: muxwait semaphores as pipe semaphores and a real `NPSS_WAIT` (on hold: the reference names muxwait pipe semaphores without saying what posting one means, and `NPSS_WAIT` needs to know of a thread waiting at the other end, maybe in another process; no public description found).
- [ ] **Profiles**
  - [ ] 🚧 Binary OS/2 INI files.
- [ ] **CONFIG.SYS** (ADR-0032, 0092): 🚧 `THREADS=`'s lower bound and the parsing details (clamping, case, spaces, `REM`): `CMDREF.INF` confirms the maximum 4095 and the default 64, nothing more.
- [ ] **Compatibility chart** (ADR-0033)
  - [ ] Date the `unknown` exports (22 of os2386.lib, 7 elsewhere, and DIVE's 19): EDM/2's pages, looked up again 2026-12-16, give no version (doc/compat/SOURCES.md, group `addons`).
  - [ ] Check the Warp 3 data and dates (SOM 2.0, the VIO / MOU threshold, `VioGlobalReg`).
  - [ ] Chart Open32 (PMWINX): no public export list at hand (OpenGL, DIVE, MMIO, MCIAPI and LIBUNI are charted since round eight K5, from Open Watcom's import libraries; TCPIP32 is served, ADR-0182, and counted through SO32DLL / TCP32DLL).

- [ ] **Idle CPU use** (2026-12-21): a program waiting in `WinGetMsg`, `DosSleep` or a semaphore uses almost no host CPU (no busy loop in a vCPU, no timer polling that never stops); a test measures the CPU time of idle samples (a PM window, a VIO prompt, the Shell's desktop) and holds each to a budget.
- [ ] **Startup time and memory per process** (2026-12-21): every OS/2 process is a host process with its own VM; a script like `ci/measure_smoothness.sh` measures `hello.exe`'s and a PM program's start and resident memory, with budgets that catch regressions.
- [ ] **The host's sleep, clock and time zone** (2026-12-21): what timers, `DosSleep`, `WinStartTimer` and the session clock (ADR-0039) do when the host suspends and resumes, its clock jumps, or its time zone changes while programs run; a decision on which times follow the wall clock and which the time elapsed, then tests that fake a jump.

## Presentation Manager


**Window effects** (the maintainer's request, 2026-12-19; ADR-0216, proposed: four stages)
- [ ] Animated window operations, drawn alike by every compositor path (the in-process software and layered compositors, the desktop server's CPU and GPU paths), as the shadows are (ADR-0195):
  - opening: frames, dialogs and message boxes zoom in and fade in (about 180 ms, eased out); closing: they zoom out and fade out (about 150 ms), from the window's last picture, kept after the program has destroyed it;
  - minimizing: the window shrinks and fades into its Task Bar button (its minimized icon without a Task Bar); restoring grows it back from there;
  - maximizing and restoring: the window's rectangle morphs between its two sizes;
  - pull-down and pop-up menus only fade in, quickly; the desktop and the Task Bar never animate;
  - off through the host settings (`warpine --settings`) and `WARPINE_ANIMATIONS=off`, and by itself under a host reduced-motion preference where one can be read; tests and golden pictures run with them off, a few tests driving them deterministically;
  - the desktop server's protocol tells it of each operation (a new version).

**Controls**
- [ ] **Drag and drop** (ADR-0045, 0057, 0068)
  - [ ] 🚧 `DrgQueryFormat`: only its declaration is public (`pmstddlg.h`: `ULONG DrgQueryFormat(PDRAGITEM, PSZ pszAppMech, ULONG cbBuffer, PSZ pBuffer, ULONG ulFMTIndex)`, PMDRAG.107), not what it does.
  - [ ] Lazy drag (ADR-0045 addendum), what is left:
    - over another program's windows (today only the program's own windows are targets: its GUI thread sees only their pointer input; the desktop server would have to feed the source's program the moves and route `DM_*` as for `DrgDrag`, ADR-0057);
    - `CRA_PICKED` drawn (`CN_PICKUP` / `CN_DROPNOTIFY` are done, ADR-0045 addendum 2026-12-09): no public page shows how a picked record looks.
  - [ ] 🚧 `DRG_MINIBITMAP` images: only its value is public (`pmstddlg.h`).
  - [ ] Host drop positions on real displays.
- [ ] **Backgrounds and wallpapers, what is left** (ADR-0208)
  - [ ] JPEG pictures (no decoder is vendored).
  - [ ] The WPS palette classes (`WPColorPalette`, `WPSchemePalette`, `WPFontPalette`), whose settings are not public, and object IDs for Warpine's palettes; a scheme palette's whole set of colours at once.
  - [ ] Apply to... naming the controls inside a window, not only its client (it needs a desktop call listing another program's window's children by class, text and ID); menus and title bars over a picture (the compositor draws them, and sees no program's pictures; spin buttons' arrows show it since round nine P6).
  - [ ] A kept choice following a window whose path changes (another class or ID).

**Dialogs, menus, message boxes**
- [ ] **Frame controls as windows** (ADR-0142, option B done): painting by a subclassed control (option A, a later ADR).
- [ ] **Standard dialogs**
  - [ ] 🚧 `FNTM_COLORCHANGED`: only its parameters are public (`pmstddlg.h`: mp1 the colour, mp2 `codeClr`), not when it is sent.
  - [ ] 🚧 The file dialog's read-only check box (`DID_READ_ONLY`, 269): only its value is public, not what it sets.
  - [ ] The sample's outline emphasis (Warpine draws no outline glyphs).
- [ ] **Help viewer** (ADR-0146 phase 2: the viewer draws a panel's styles, colours and fonts and follows its links)
  - [ ] Links into other libraries by panel number (wipfc crashes on `res=` with `database=`).
  - [ ] The rest of the INF / HLP reader (ADR-0132): the NLS table's DBCS ranges and grammar, the index's synonyms and `:icmd.` entries.
  - [ ] `HM_TUTORIAL` (a Tutorial item on the help window's Help menu, which has only Using help since round nine P8), `Ddf*`.

**Frames, input, messages**
- [ ] **Frames**
  - [ ] Minimized frames' icons arranged by the user (an Arrange command on the desktop: no public description of where it is offered).
- [ ] **System and pop-up menus**
- [ ] **PM errors**
  - [ ] `WM_CREATE`'s rest (round twelve P1 gave `mp2` its `CREATESTRUCT`, a WE program's at 64 bits since round thirteen W3, `WinCreateStdWindow` its client's veto and a dialog template's items of the program's classes their `WM_CREATE`): a notebook page's items get none, as its `WM_INITDLG` is queued, not sent; a template's items get theirs once all of them are made (PM sends each as its item is created, so an item's `WM_CREATE` sees the later ones already there), and `hwndInsertBehind` is `HWND_TOP` for them and for a standard window's client.
  - [ ] 🚧 `PMERR_INVALID_FLAG` from `WinQueryWindowPos` and `WinCreateWindow`'s parameter errors: the PM Reference lists the error for both but names no parameter.
  - [ ] 🚧 `PMERR_CANNOT_SET_FOCUS`: its value is not settled (Open Watcom's `pmerr.h` gives 0x1037 to `PMERR_WIN_DEBUGMSG`, a Toolkit copy to `PMERR_CANNOT_SET_FOCUS`), nor when `WinSetFocus` fails with it.
- [ ] **Hooks**
  - [ ] 🚧 `HK_LOADER` (its `LHK_*` contexts have no public values: neither the PM Reference's page nor Open Watcom's headers give them) and `HK_REGISTERUSERMSG` (its page types `arRMP` "PULONG/PUSHORT" and leaves its entries unclear): stored, never called.
  - [ ] The other hook types (`HK_PLIST_ENTRY`, `HK_PLIST_EXIT`, `HK_CALLHOOK`, `HK_WINDOWDC`, `HK_CHECKMSGFILTER`, `HK_MSGINPUT`, `HK_LOCKUP`, `HK_FLUSHBUF`: stored, never called); hooks across processes (`HK_JOURNALRECORD` and `HK_JOURNALPLAYBACK` are called within the process).
- [ ] **Windows and colours**
  - [ ] Direct messages to subclassed controls passing their subclass: repaints do since round eight P3, a dialog's keys pressing a button since round nine P3 (`BM_CLICK` through the subclass), the check states a click changes since the round nine follow-ups (`BM_SETCHECK` through the subclass), and a spin button's or combination box's field text since round thirteen P2 (`WM_SETWINDOWPARAMS` through the field's subclass, from an API call of the program; a change made outside one is still set directly: a modal dialog's loop (`WinDlgBox` / `WinProcessDlg`, where most spin buttons and combination boxes are), a timer's spin, the standard dialogs' own field texts). The window-parameter sends (ADR-0209) run no `HK_SENDMSG` hooks, across threads either.
- [ ] **Presentation parameters**
  - [ ] A circular slider's `PP_BORDERLIGHTCOLOR` / `PP_BORDERDARKCOLOR` and disabled light / dark borders: the PM Guide's table names them but not which part of the dial they edge.
  - [ ] Locking one window (`SS_ICON` / `SS_BITMAP` from the dialog's module are done, round seven P5).
  - [ ] 🚧 `DB_RAISED` / `DB_DEPRESSED`: only an unofficial source names them (Rick Papo's *Undocumented Features of OS/2*, OS2World/DEV-SAMPLES-CPI-UnDoc: 0x0400 raised, 0x0800 sunken, "not official"), not how they draw.
- [ ] **Applications, switch list**
  - [ ] 🚧 `WinSwitchProgramRegister`: only its trace points (Redbook SG24-4640, PMSHAPI: `pfnwp`, `hmq`, `hwnd`) and ordinals (`bseord.h`: 16-bit 70, 32-bit 156) are public, not what it does.
  - [ ] Real `.MSG` files.
- [ ] **Desktop server** (ADR-0052–0057)
  - [ ] Composited on the CPU (presented with vsync on a real display).

**Graphics**
- [ ] **GPI**
  - [ ] Fonts as pattern sets (`GpiSetPatternSet` with a logical font's identifier, the symbol a character; bitmaps are, round eight P7); `GpiCreateLogColorTable(LCOLF_PALETTE)` and palettes realized on a palette display (Warpine's surfaces are true colour, `pm_palette.rs`).
  - [ ] 🚧 16-bit and `BCA_HUFFMAN1D` bitmaps, compressed `GpiQueryBitmapBits`: the public descriptions (EDM/2's `BITMAPINFOHEADER2` and `GpiQueryBitmapBits`) list no bit counts, call Huffman 1D only "modified Huffman encoding" for one bit per pel (not its end-of-line codes, row alignment, first run's colour or white's index), and do not say which compression `GpiQueryBitmapBits` writes (round eight P7).
  - [ ] 🚧 Elliptic, rounded and polygon regions (`GpiCreateEllipticRegion`, `GpiCreateRoundRectRegion`, `GpiCreatePolygonRegion`, PMGPI 662 / 661 / 663): only their declarations are public; EDM/2 lists them as not documented (S13).
  - [ ] Segments past ADR-0201's step one (kept drawing operations, `GpiDrawSegment` / `GpiDrawChain`): segment attributes and chain flags, tags and `GpiCorrelate*`, element editing, segment transforms and `GpiCallSegmentMatrix`, kept segments drawn with the current transforms (orders rather than operations).
  - [ ] 🚧 `GpiTabbedCharStringAt` (PMGPI 659) and `GpiQueryTabbedTextExtent`: only their declarations are public (Open Watcom's `pmgpi.h`); EDM/2 lists them as not documented (doc/compat/SOURCES.md S13).
  - [ ] Outline text in paths and areas; GPOS pair kerning (char-box width scaling since round nine P7); a negative character box mirroring the characters (Warpine draws them at the font's own width).
  - [ ] A desktop `WinTrackRect` outline's overlay is a picture of its whole bounding box, rebuilt at each move (code review 2026-12-17, round nine P5): only its strips need pels.
  - [ ] Transforms for glyphs, the char box and blits (geometric line widths scale with the transform since round eight P8).
  - [ ] Per-primitive colour and mix.
- [ ] **Printing** (ADR-0202: the PDF printer, page pictures in `C:\SPOOL`):
  - [ ] Metafiles (ADR-0212, accepted 2026-12-18): steps 1 to 4 are built as recorded pictures (`pm_metafile.rs`, `metafile_codec.rs`). Left: drawing orders (step 5, undecided: a resolution-independent metafile, white a recording drew told from the page, smoothed text without pale edges, and whether IBM's `.MET` files become readable); a clipboard metafile stored in more than 96 KB reaching other programs (a memory file passed to the desktop server, in place of a protocol message); tests of a write that fails and of a package's inactive process being refused the clipboard. The clipboard viewer hears of another program's change only when its program opens the clipboard (round ten K2), not when the server pushes the new text.
  - [ ] The PDF printer as a spooler queue (`SplEnumQueue`, `SplQueryQueue`, `SplQm*`), job properties and other page sizes (`DevPostDeviceModes`, `DRIVDATA`), `DEVESC_RAWDATA`.
  - [ ] Text and vectors drawn into the PDF file rather than pels; jobs passed to a host printer.
- [ ] 🚧 **DIVE**: framebuffer blitting onto the per-window surfaces, with DART audio.
- [ ] 🚧 **OpenGL / PGL, and Vulkan** (ADR-0217, proposed: a GPU process per session; Vulkan for WE programs first; PGL waits for public documentation): GL 1.x forwarded to the host's compatibility profile; PGL contexts and swaps, guest pointers in array and pixel calls, an offscreen framebuffer as the window's texture.

**Rendering** (measure with `RUST_LOG=warpine::gui=debug` and `samples/pm_bench`)
- [ ] **Smoothness** (ADR-0052 addendum; `ci/measure_smoothness.sh`; HiDPI: ADR-0159)
  - [ ] A debug build scrolls an MLE by the wheel at 16-ms frames at the median but 24 ms at the 95th percentile, missing 7 refreshes in 5 s (real display, 2026-12-05; ADR-0161 addendum; a release build keeps up).
  - [ ] A shared glyph atlas, if profiling asks for it.
- [ ] **The desktop server's GPU path on other drivers** (ADR-0161; measured on the developer's Wayland / OpenGL desktop, ADR-0161 addendum)
  - [ ] `ci/measure_smoothness.sh` on other GPU drivers and X11.
  - [ ] The input-to-present outliers (227–490 ms, likely each scenario's start).

## Desktop integration

Features for people using Warpine day to day. Each PM program keeps drawing on Warpine's own desktop (ADR-0011); one host window per PM window is not planned.

- [ ] **HiDPI** (ADR-0159: OS/2 pels as density-independent pels drawn at the display's scale, `WARPINE_SCALE`, and a text scale for the system font, `WARPINE_TEXT_SCALE`; fractional scales with snapped lines, one per session; steps 1–4, 6 and 7 done 2026-12-09, step 5 but the host pointer 2026-12-13)
  - [ ] Step 5, what is left (ADR-0159 addenda; programs' icons from their bitmap arrays' larger entries, `DP_MINI`, stretched and fractional-scale blits and memory bitmaps' host copies done 2026-12-13): the host pointer at the scale (SDL's alternate cursor images, `SDL_AddSurfaceAlternateImage`, are not in the safe `sdl3` API, and need a real display to check); a stretched blit whose source rectangle passes its surface's edge, and bitmaps past `MAX_BITMAP_HOST_PX`, stay their pels enlarged.


**Input methods** (the host's fcitx5 / IBus through SDL3: committed text already reaches `WM_CHAR` in each program's codepage, DBCS ones included, and the caret's area goes to `SDL_SetTextInputArea`)
- [ ] **Per-control switching**: the input method on in text controls, off in password fields, other controls and programs reading raw keys (start and stop on focus changes).
- [ ] **Candidate placement on several monitors** (VIO windows, the desktop server, scrolled controls and HiDPI place it since round eight D4); the area is seen by no GUI script yet, so only unit tests check where it goes.
- [ ] 🚧 **An input method API for programs**: query and switch the input mode, as OS/2's DBCS editions offered; public documentation first, otherwise Warpine's own calls in `WARPINE.DLL` (ADR-0215, proposed: its stages 1–4; per-control switching is its stage 2, guest engines its stage 5).
- [ ] **Input methods as OS/2 programs** (optional, after the above): a framework for guest-side input method engines.

**Host and session**
- [ ] **System Setup** (`apps/config`, ADR-0204: host settings in `settings.toml`, country and code page in CONFIG.SYS, colours in the user profile)
  - [ ] The user's fonts on a page of their own.
  - [ ] The pointer settings for the programs already running, and for packages: a saved change reaches a program at its first message queue (`WrpPM:Pointer`), so running programs keep theirs until restarted, and a package's process reads its own profile and keeps the defaults.
  - [ ] Changing a package's permissions; it shows them only, as they are the signed manifest's.
  - [ ] A code page change for the programs already running: since round nine S6 a country change reaches them (`WrpSetSessionCountry`), but their strings stay in the code page they started with.
  - [ ] A drive's read-only state on the Drives page (its file system is shown since 2026-12-21): no call the Control Program Reference documents reports it (`DosQueryFSAttach`'s `FSQBUFFER2` and `DosQueryFSInfo` carry none), so it needs a Warpine call of its own or a setting read from the host.
- [ ] **Host drag and drop and portals** (ADR-0066; host files dropped onto programs reach them when inside a drive, ADR-0068, and files from outside stay left out, the maintainer's choice of 2026-12-13; notifications reach the host's desktop through its notification service since ADR-0171)
  - [ ] Host documents and URLs opened through XDG desktop portals, with the user's consent.
- [ ] **Host fonts** (ADR-0205, round eight D2; fontconfig's `<dir>` / `<include>` and a listing per face since round nine D1): fontconfig's aliases, substitutions and `<selectfont>` rejections; non-ASCII family names; hinting host faces; `GpiLoadFonts`' private fonts.
- [ ] **Translations**: Warpine's own text (system menus, CMD messages, standard dialogs, error boxes) in other languages, following the country setting.
- [ ] **Accessibility** (WCAG 2.2 the primary rules, ADR-0208: text over a chosen background is held to its contrast, and the Shell's palettes work by keyboard alone)
  - [ ] An AT-SPI bridge so screen readers read PM controls.
  - [ ] A high-contrast theme.
  - [ ] Checked keyboard navigation in every control.
- [ ] **Installing software**: WarpIN archives (`.wpi`; licence first) and a simple install from a ZIP archive.
- [ ] **A Warpine login session, level 1** (ADR-0206, round eight D3: `dist/session/`, `warpine --login-session`): a run on a real display manager with cage (checked headless only, with a stand-in cage), a `ci/check_desktop.sh` check for it.
- [ ] **A Warpine login session, level 2** (first step done: one session directory per login, ADR-0163)
  - [ ] Log out, restart and shut down through logind; a screen lock.
  - [ ] Display, audio and network settings in the configuration program.
  - [ ] A desktop server that restarts and recovers instead of ending the session.

## Console and multimedia

- [ ] **Recording** (round nine C3): SDL3's recording device path (`SdlAudio`'s `Record` streams) has no test, CI having no device; a package records nothing until a manifest grant for the microphone exists (a new grant needs a manifest format).
- [ ] **CMD.EXE** (ADR-0075–0080, 0082)
  - [ ] A VIO window on the session's desktop (round eight C1): Alt+Home under a GUI script is tested on a desktop of its own only (the server plays the window's part of the script); a package's VIO window program, which now opens its early desktop link (round nine C4), has no integration test of its own.
  - [ ] The window's keys beside a data stdin (round eight C3): a package entering its namespaces with the relay has no test of its own (`DosExecPgm`'s `ChildStdio::Host` path is tested since round nine C4, `kbd_relay_test`).
  - [ ] Further OS/2 commands, case by case.
- [ ] **TCP/IP** (Warpine's ordinals, ADR-0123)
  - [ ] The resolver's `_res` state and options: they need its data export (TCPIP32 143, below); until then the default options hold.
  - [ ] `rexec` (TCP32DLL 45): a remote command with the user's password sent in the clear; needs a security decision first.
  - [ ] 🚧 SOCKS: `Raccept`, `Rbind`, `Rconnect`, `Rlisten`, `Rgetsockname`, `Rgethostbyname`. IBM's TCP/IP reference ("Socket Secure Support", "The SOCKS Server", "The SOCKS Library") gives the calls and SOCKS 4, but names its configuration only (`socks_flag` in `socks.env`, the rules of `socks.cfg`): no public source gives either file's format (a GitHub search, 2026-12-16, found none), so where the server is and which connections go through it cannot be read as OS/2 does.
  - [ ] 🚧 TCPIP32's `os2_ioctl` `SIOSTATSO` (`sostats`: no public source says what its 13 shorts a socket hold) and `send_file`'s `SF_REUSE` (no value in a public header).
  - [ ] 🚧 The other exports of TCP/IP 4.0's lists (ADR-0173) that the TCP/IP Programming Reference does not describe: `soabort`, `getinetversion`, `gethostbyname_r` / `gethostbyaddr_r` / `getservbyname_r`; and the `h_errno` / `_res` data exports.
- [ ] **KBD**
  - [ ] The rest of the Command Reference's table (ADR-0139 addendum, round eight C7): the Baltic, Albanian, Bosnian, Estonian and Turkish ones (SQ, BA, EE, LV, LT, TR) need their codepages (775, 857 …) and, for the Baltic ones, the macron as a dead accent (the Latin-2 CZ, SK, HU, HR, SL, PL 214 / 457 and RO are there since round nine C2); the Cyrillic, Greek, Hebrew, Arabic and Thai ones (BG, MK, RU 441 / 443, SR, GK, HE, AR, TH) need a second (national) shift state; TW a DBCS input method; IS and CF a description of OS/2's own keyboard (Canada's French one has several).
  - [ ] 🚧 The alternate subcountries' key tables (FR 120, UK 168, IT 142): no public table.
  - [ ] Reading `KbdSetCustXt`'s table (its format, the Set Code Page IOCTL's, has no public description at hand).
- [ ] **VIO**
  - [ ] Printing the screen (PrtSc, Ctrl+PrtSc), once there is a spooler.
  - [ ] Advanced VIO's rest (round eight C9 built the presentation spaces, `avio.rs`): the cursor drawn in an associated window (`VioSetCurType` on a space), the attribute formats past the VGA one, `VioCreateLogFont` / `VioQueryFonts` / `VioQuerySetIds` / `VioDeleteSetId` (VIOCALLS 60, 64, 62, 57), and `WinDefAVioWindowProc`.
- [ ] **DBCS code pages**
  - [ ] IBM's own tables for 942 / 943 / 1381 / 1386 (now decoded as Shift-JIS and GBK) and for CP950's user-defined areas (Windows' EUDC layout now), where a public table becomes available.
  - [ ] 944 (IBM Korean) and 948 (IBM Traditional Chinese), which have no relative Warpine decodes.
  - [ ] Cell sizes other than 8 × 16 for DBCS (a font with native sizes, checked for coverage as Unifont is, ADR-0012 addendum).
- [ ] **Audio**
  - [ ] MIDI (deferred).

## Application compatibility

- [ ] **REXX** (ADR-0081, 0083–0085)
  - [ ] The macro space (stubs), tokenized images.
  - [ ] `RXFNC` / `RXCMD` / `RXMSQ` / `RXTRC` exits; 16-bit entry points.
  - [ ] System-wide queues and registrations; `RxFuncAdd` of DLL packages.
  - [ ] rxSock's later functions (`SockSelect`, the socket options, `SockIoctl`, `SockSendTo` / `SockRecvFrom`; their documentation is not at hand, ADR-0153).
  - [ ] REXXUTIL's `SysGetKey` under RexxStart; `WinSetFileIcon`'s `ICON_RESOURCE` (an icon resource of a module by its handle) and `WinSetFileIconN`; `WinSaveObject` of an object awake in the calling program's own libwps (round seven K7).
  - [ ] `TRACE ?`; a separate error output.
- [ ] **Locales: LIBUNI** (ADR first; 2026-12-21): the compatibility chart's *Locales (LIBUNI)* row is 0 of 78 exports. LIBUNI is the locale half of Warp 4's Universal Language Support (UCONV, the conversion half, is built): locale objects and their items (`UniCreateLocaleObject`, `UniQueryLocaleItem`), formatting (`UniStrftime`, numbers, money), comparing and sorting (`UniStrcoll`, `UniStrxfrm`), character types and case (`UniQueryCharType`, `UniTolower`, `UniToupper`), and Unicode string functions. Sources: IBM's *Unicode Programming Reference* (`doc/compat/SOURCES.md` S45) and Open Watcom's `libuls.lib` for the ordinals (S69).
  - [ ] **The ADR:** ICU4X (the Unicode Consortium's Rust ICU, Unicode-3.0, already allowed by `deny.toml`) as the base, not ICU4C: plain Rust in the host process instead of a C++ library through `unsafe`, and its data built in, so every host gives the same answers; which locales are built in (or a data file); how a host locale (`ja_JP.UTF-8`) maps to an OS/2 locale name; what is Warpine's own (`UniStrftime` over CLDR's names, as ICU4X has no `strftime`; currency formatting, incomplete in ICU4X); CLDR's values differing from Warp's own data, marked unverified.
  - [ ] Then in stages, each with a sample and tests at both widths: locale objects and items; formatting; comparing and sorting; character types and case.
- [ ] **Network tools ported as WE programs** (the maintainer's request, 2026-12-21: real programs as a workload for TCPIP64, ADR-0181; built from source with the SDK, since bitwiseworks' OS/2 builds are 32-bit), each with an integration test on loopback only, so CI cannot skip it:
  - [ ] **netcat** (OpenBSD's, BSD licence) first: listen and accept, half-closing a connection (`shutdown`), UDP, two WE processes talking to each other.
  - [ ] **curl** (its MIT-like licence) next: plain HTTP to a server the test starts (name lookup, non-blocking `connect`, `select` / `poll`, IPv4 and IPv6, redirects, timeouts, long transfers); HTTPS only with a TLS library ported too.
  - [ ] **The C runtime they need**, for both widths and with its own tests: no `fcntl` (nor `fcntl.h`), `signal` / `sigaction`, `gettimeofday` or `getopt` yet (a first look at the headers; a first build gives the full list).
  - [ ] **nmap** only after its licence (the Nmap Public Source License) is checked against GPL-3.0-or-later (ADR-0175); only its connect scan (`-sT`) can work, raw sockets and packet capture being denied to guests, and its tests would be held to loopback.

## WE (Warpine Executable), a 64-bit platform with an OS/2-style API

A platform for new native programs (Warpine's own apps first), never called a 64-bit OS/2: the LX layout carried to 64-bit as PE32+ carries PE (ADR-0179), long mode at ring 3 (ADR-0180), the System V AMD64 psABI with LP64 (ADR-0109 and its addendum). Its contract is the reference manual's chapter *The WE Platform*: the calling convention, the memory map, what a program may call and how refusals answer, the calls into a program, DLLs, and what is not there.

Built: console and PM programs from GCC, clang and Rust, WE DLLs (ADR-0198), SOM (ADR-0189) with the Workplace Shell classes, TCPIP64 (ADR-0181), Warpine's own applications as WE programs (`make -C apps we`), memory past 4 GB in the pool's window (ADR-0187) and the reservation area (ADR-0203, 0210), and every call taking its pointers wherever the program's memory lies (ADR-0213: `REACH_COUNTS` is 327 calls of values and 674 whole, none partly since round twenty-nine; `tests/we_area_gaps.txt` is empty). What is left:

- [ ] **Memory anywhere, the rest** (ADR-0213 addenda, stage 6 and round twenty-nine; the limits that keep area memory asked for with `WRP_OBJ_AREA`)
  - [ ] The stand-in table (`we_alias.rs`, 65536 steps a process) is emptied only when a whole object of the area is freed: a program that names more addresses than that inside objects it keeps (pieces of one long-lived heap) has further ones refused. Releasing by keeper (a window destroyed, a record removed, a SOM object freed) would lift it.
  - [ ] A pointer that goes as a copy is bounded at 1 MB a call (`GpiQueryMetaFileBits` / `GpiSetMetaFileBits` past it are refused). With the item above, this is why `OBJ_ANY` stays in the pool (ADR-0213 addenda, stage 6 and round twenty-nine).
  - [ ] Messages with pointers that are not built yet take their width with them when they are: the help manager's `HM_CREATE_HELP_TABLE` / `HM_SET_HELP_LIBRARY_NAME` and their like, `LM_INSERTMULTITEMS` (round thirty-four's survey).
  - [ ] Calls not made with memory in the area by any sample: a drag with its images there; the spooler's queries (their handlers do not touch the buffer); a menu's template, a slider's and a picture button's control data at `WinCreateWindow`.
- [ ] **Calls into the program**
  - [ ] The kinds made for WE programs without a sample check of their own (`we_calls_in.rs`'s `Check::Shared`, 19 rows): those that need the pointer's or the keyboard's input (a container's and a value set's drag notifications, `CN_ENTER`, `CN_CONTEXTMENU`, menus' `WM_INITMENU` and owner-drawn items, `WM_QUERYTRACKINFO`, `WM_CONTROLPOINTER`) want a scripted WE sample; `WM_CREATE` for a dialog template's window of the program's class; SOM's replaceable routines (`SOMError`, `SOMLoadModule`) and class-manager overrides.
  - [ ] The ten hook kinds Warpine calls for no program (PM's *Hooks* item): when one is built, it is built for both widths (`we_calls_in.rs`'s test fails until then).
- [ ] **Larger memory**
  - [ ] More frames than 3 GB behind the reservation area (ADR-0210 addendum 2026-12-20): an object of 4 GB and more is one block since round thirty-three (`WrpAllocMem`), but what is committed at once is bounded by the frames; regions added as needed would lift that.
  - [ ] A memory pool of 4 GB or more (`DosSubSetMem`'s size is a `ULONG`), safe wrappers for `WrpAllocMem` / `WrpSetMem` / `WrpQueryMem` in `warpine-os2`'s `memory`, and a fuzz target for the page map's 64-bit lengths (a fixed pseudo-random unit test stands in).
- [ ] **SOM:** the metrics calls (`somSaveMetrics`, `somWriteMetrics`), which no public header declares, so neither the SDK nor WE programs have them.
- [ ] **The Rust crates' PM for WE programs:** `warpine-os2`'s `pm` wrappers are built and tested for both widths as far as they go; what they lack is under *Rust as a first-class SDK language* below, and each new wrapper needs its WE build and sample check too.
- [ ] **Integers still too narrow for a pointer** (ADR-0214's survey, round thirty-five): `FILEDLG.ulUser` and `FONTDLG.ulUser` pass through a converted copy (`we_structs.rs`), so widening them needs a member the conversion keeps whole; `WrpNotify`'s `ulUser` (Warpine's own call) returns as a message parameter and could be a `ULONG_PTR`. `DRAGITEM.ulItemID`, `REQUESTDATA.ulData` and `SEMRECORD.ulUser` stay 32 bits by decision (shared between programs of both widths, or returned through a `PULONG`).
- [ ] **Kept values, proof and one gap** (round thirty-five): `WinBroadcastMsg` gives a built-in window a handle's low half; no sample draws an owner-drawn menu item in a WE program (its `OWNERITEM.hItem` is unit-tested), posts a handle message or sets a handle through a combination box (round thirty-seven's scripted sample).
- [ ] **C++ exceptions through Warpine's other calls** into a program: under *CI and C++* below, for both widths.

## Development toolchain

Open Watcom stays the ABI baseline; a modern toolchain enters only through stable formats (i386 ELF in, LX out, `lx-link` the bridge).

- [ ] **C SDK** (ADR-0095–0100)
  - [ ] 🚧 `os2rc`: `ASSOCTABLE` and `FONTDIR` (ADR-0099 addenda 2026-12-11, 2026-12-16): Open Watcom's `wrc` has no OS/2 grammar for them, so there is no oracle for their binary layout. `ASSOCTABLE`'s syntax and meaning are public (the Resource Compiler reference), but neither its compiled layout nor its resource type is; an own layout for Warpine's own readers would need an addendum first.
- [ ] **CI and C++** (ADR-0101–0110)
  - [ ] C++ exceptions through the calls into a program still refused (ADR-0207 addendum 2026-12-20, `callback_leave.rs`'s `leave_of`): a drag (its end sends `DM_DRAGLEAVE` / `DM_ENDCONVERSATION` to windows, some in other programs: it would need an end without calls, the other programs told by the desktop server); a message answered during a send of the thread's own, whose batch (`RemoteSends`) would be left half made; a REXX handler (the interpreter halted from the handler's thread). Tests for the kinds whose finishing no test runs (the ADR's addendum lists them: a container's sort function, the tracking's filters, SOM's, a thread that ends inside a call).
  - [ ] clang ignores `-fnon-call-exceptions` (ADR-0110), so its code has no cleanups for an instruction that traps; nothing Warpine can change: the SDK documents the workaround (the trapping call through a pointer, as `cxx_test` does).
  - [ ] A C++ standard library: LLVM's libc++ (ADR-0103 addendum, round eight T5): its headers over this runtime with clang (`$(OS2_STDCXXFLAGS)`, `sdk/libcxx/config`'s `__config_site` and `__assertion_handler`), with `$(OS2_LIBSTDCXX)` of four compiled sources and the exception classes' out-of-line members (`make -C sdk stdcxx`, `samples/libcxx_test`). g++ 14 builds it too, and `std::exception_ptr` works over the runtime's reference counts and dependent exceptions (round nine T3), and WE programs build it (round nine follow-ups, `$(OS2_WE_LIBSTDCXX)`). Open: g++ 16, which rejects libc++ 19's `__decay` in a signature (a later libc++ release); the rest of libc++'s compiled library (`<iostream>` needs localization, `<thread>` threads); `sdk/include/c++`'s headers giving way to libc++'s for every C++ program; `<uchar.h>`'s conversion functions.
- [ ] **Rust as a first-class SDK language** (the raw bindings are generated from `os2.h` for both widths, PM included, ADR-0015 addendum 2026-12-11): safe wrappers in `warpine-os2` beyond files, memory, threads, VIO, KBD, sockets and the `pm` module (windows, controls by `WinCreateWindow`, messages, a message box, GPI lines and boxes, menus and dialogs from resources, round seven D2; the MLE's, list box's and entry field's own messages, fonts and profiles, round eight T2; combination boxes, spin buttons, sliders, notebooks, containers of text records and the file and font dialogs, round nine T1; menu items added and removed, pop-up menus, accelerator tables, value sets, a container's records by index, the clipboard's text, help instances and drag and drop, round thirty-two): the clipboard's other formats (bitmaps, a program's own), a value set's items other than text, help panels shown by message (`HM_*`) and help tables, a drag's rendering conversation (`DM_RENDER`, `DrgSendTransferMsg`), lazy drags and `DrgDragFiles`, the containers' other views (details columns, trees, icons), notebooks' minor tabs and status lines, the MLE's import and export, GPI fonts (`GpiCreateLogFont`); safe wrappers over the other generated modules (`sockets` for 32-bit programs, `rexx`, `som`).
- [ ] **A declarative UI layer** (guest-side library code over PM, like `libwps`, ADR-0129; Warpine's own names and API; needs an ADR)
  - [ ] A view tree diffed into real PM windows (`WinCreateWindow`, `WinSetWindowText`, `LM_*`, `WinDestroyWindow`), notifications turned into callbacks that update the state.
  - [ ] A layout engine (stacks, grids, fill) applied with `WinSetMultWindowPos`.
  - [ ] Rust first (macro syntax over `warpine-os2`), then a markup language compiled to C by a Warpine tool, with state from SOM attributes.
- [ ] **Ported software** (licences checked, ADR-0175: GCC and LIBCx adopted, LIBCn but its BSD files with an advertising clause). Pinned as regression inputs (2026-12-09: `vendor/setup_ported.sh`, LIBCn 0.1.14's tools and DLLs, LIBCx 0.7.5, GCC 9.2.0's `GCC1.DLL`; `ported_libcn_tools_load`): all 18 tools run to their end (`emxexp` does its work). What is left:
  - [ ] **Their debug format for `--gdb`** (looked into 2026-12-09): bitwiseworks' GCC writes IBM's HLL format (emxomf's `stabshll.c`, GPL-2.0-or-later, converts GCC's stabs to "HLL 3"), and their `*-debuginfo` packages ship it as separate `.dbg` files with `NB04` at both ends (LIBCx 0.7.2's `libcx0.dbg`; none for the pinned LIBCn 0.1.14 or LIBCx 0.7.5). `--gdb` reads only Warpine's own ELF/DWARF companions (ADR-0102): serving them means an HLL reader that writes a DWARF companion, an own design (ADR first) after emxomf's writer.
  - [ ] LIBCn's `fork` and signals between processes, run end to end with its tools (its `DosFlagProcess` to another process is served since 2026-12-11, `ne_dos_test`'s "flagged" child; `fork` reads pages with `DosQueryMemState`).
  - [ ] 🚧 `DosSysCtl` (DOSCALLS 876; LIBCn asks it whether it is being debugged): no public description.

## RIIR: Rewrite It in Rust

Evaluated 2026-12-15. The host (`src/`, about 282k lines) is Rust already; what is left in other languages is mostly guest code, which runs under KVM at ring 3 inside Landlock and seccomp, so a rewrite makes Warpine's own programs sturdier and tests the Rust SDK, but adds nothing to the host's safety. Warpine's applications are C by ADR-0148: porting one needs an ADR-0148 addendum first, and `make -C apps` (`we`, `install`, `install-we`) building it with cargo and the custom targets. Step 1 is done (round eight T1, the addendum of 2026-12-16): FIND, SORT and MORE are Rust, built by `apps/common/rust_tool.mk`. Step 2 too (round nine T2, the addendum of 2026-12-17): PING, HOST and HOSTNAME, on `warpine_os2::net` at both widths.

- [ ] **`apps/textedit`** (about 1.1k lines): waits on the Rust PM wrappers (dialogs from a `.res`, menus, the MLE's messages, fonts, profiles; the Rust SDK item above), and would drive them.
- [ ] **`assets/src/*.py`** (the icon library, the OS/2 icon writer, the packs; about 700 lines), optional: as `gen_*`-style binaries they would use one pinned toolchain and could share the icon format's code with `src/gui`; only if the Python dependency becomes a problem.

Kept in their languages:

- The Open Watcom samples (about 240 C files): they are the test oracle.
- `sdk/include/`, `somidl`'s C / C++ output, `sdk/os2.mk`: the C API is the product (source-level compatibility).
- `sdk/libc`, `sdk/libcxx` (crt0, `printf` / `strtod` / `dtoa`, `setjmp`, the unwinder, `__cxa_*`): a `no_std` Rust replacement would make every C / C++ user build with nightly Rust and `build-std`, and the C++ runtime must keep GCC's and clang's ABI exactly; libc++ is to replace it anyway (ADR-0103 addendum).
- `sdk/wps` (`libwps`, about 11k lines), `sdk/somir`, `apps/wpshell`: SOM classes linked by C programs, WE programs and `WPSCLS.DLL`'s users through somidl's C bindings, at both widths and in checked builds; a port needs SOM bindings in Rust, a somidl Rust emitter and a stable C ABI out of Rust first. Revisit only then, starting with the `WPSHELL.EXE` process, not the library.
- The shell scripts (`ci/`, `vendor/setup_*.sh`, `fuzz/`): glue for podman, curl and `sha256sum`.
- The test-data scripts in `samples/` (`make_ptr.py`, `make_icons.py`): too small to matter.

## Blockers

Each waits on a permissive public source; where none turns up and the original cannot be rebuilt, a design of Warpine's own may close it, agreed first and recorded in an ADR naming the compatibility given up. ADR-0218 (proposed) sorts every 🚧 item into given up, Warpine's own design, or still waiting; once it is accepted, only the waiting ones stay here. Most valuable of those: the DIVE / PGL export lists (the IPF format has a route now, ADR-0132).

- **Unpublished formats**: binary OS/2 INI, `ERRINFO`, TCP/IP's `socks.env` / `socks.cfg`.
- **Missing export lists**: Open32 (PMWINX), dates of `unknown` exports, SOM.DLL 48+ (and with them IBM-built SOM classes, Stage B2/B3, and WPS compatibility).
- **Undocumented behaviour**: `DB_RAISED` / `DB_DEPRESSED` (only an unofficial source); `THREADS=`'s lower bound and clamping (IBM's Command Reference gives neither; a GitHub search, 2026-12-08, found nothing more); `WinQueryWindowPos` / `WinCreateWindow` errors.

## Long-term: Warpine as a Wayland compositor

- [ ] **Linux applications in a Warpine session** (after level 2 of the login session): the desktop server as a Wayland compositor (Smithay), Linux windows as surfaces in Warpine's own compositor (ADR-0011) beside OS/2 programs; its own seccomp role and Landlock policy for the larger surface; needs an ADR.

## Long-term: the host

- [ ] **Saving and restoring a running program** (optional, an ADR first; 2026-12-21): a VM's state (registers, memory) can be saved and restored, so a program could be closed and brought back where it was; the host resources it holds (files, sockets, windows) make it hard. The Shell's desktop is restored already (`session_restore.rs`), running programs are not.
- [ ] **Other hosts' hypervisors** (2026-12-21): the VM sits behind `VmBackend`, so Apple's Hypervisor.framework or FreeBSD's bhyve could serve as backends one day. ARM hosts would need x86 emulation: out of scope.
