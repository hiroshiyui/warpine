# Warpine TODO List

Open work only, highest priority first.
Finished work is in the [CHANGELOG](../CHANGELOG.md), the [Developer Guide](developer_guide.md), the [Reference Manual](reference_manual.md) and the [ADRs](adr/README.md); unconfirmed behaviour in [Unverified behaviour](unverified.md).
Everything follows the near-clean-room policy (CLAUDE.md). Items marked 🚧 wait on a source: see [Blockers](#blockers).

## Primary goals

Every item below serves these goals, in this order:

1. **Security is the most critical consideration.**
2. **A robust and sound system architecture and API design.**
3. **The best practices of software engineering, applied as far as possible.**
4. **Usability and accessibility matter, and are always to be considered.**
5. **Not only keeping the OS/2 API alive, but giving it new life: able to support modern operating-system and computing concepts.**

## Stable APIs before 1.0.0

ADR-0243 says what 1.0 promises, and `targets/api_marks.toml` marks each call. What makes the promise true, in this order:

- [ ] **69 missing calls that cannot wait until after 1.0** (`before 1.0` in `targets/missing_calls.toml`, ADR-0245), each with its area:
  6 of the kernel and its sessions, 15 of windows, 48 of drawing (kept segments the largest part); and in `[WE]` 14 that only WE programs lack.
- [ ] **Two DLLs that import from each other:** what the one loaded second needs of the first counts as missing, so a WE pair is refused and a 32-bit one ends at the call. OS/2 links them.
- [ ] **25 stable calls are in no header** (`NO_PROTOTYPE` in `src/bin/gen_api/record.rs`):
  five of UCONV, `bsdselect` and 19 of TCPIP32.
  Each gets a prototype, or is no longer marked stable.
- [ ] **The record's gaps:** the bodies of inline functions (the VIO, KBD and MOU wrappers), and the C++ headers.
- [ ] **What the lists of errors left open** (`targets/call_errors.toml`, `targets/libc_errors.toml`): a stub that reports success for nothing done should fail instead.
  - [ ] **Found by the calls under abuse** (ADR-0244 addendum):
    - messages to controls with wrong parameters are not made yet (`WinSendMsg` to list boxes, entry fields, containers …);
    - reads of less than 64 KB from memory the program does not have give old bytes or zeros instead of failing, but in `DosWrite`;
    - `WinFillRect` and `WinInvertRect` with an empty rectangle draw a row of pels;
    - how often a process holds a shared block that it got several times (once, ADR-0049).
  - [ ] **Two answers that differ from the reference:**
    - `DosResetBuffer` on a named pipe returns at once; it should wait until the other end has read everything. That needs a counter both ends share:
      a frame that reports it would lie unread in the writer's socket, and a clean close would then look like `ERROR_DISCARDED`.
    - another process's queue handle goes by the queue's name: a new queue of the same name is reached through an old handle, instead of `ERROR_QUE_INVALID_HANDLE`.
  - [ ] Stubs a program may count on: `DosDevIOCtl` (no device has any function), `DosQuerySysState`.
  - [ ] **Sessions:** the icon of a text program's window (`IconFile`), tracing (`TraceOpt`, with `DosDebug`).
  - [ ] **The table of related sessions** is believed whoever wrote it: a package's process that got out of its guest could keep another program out of the Window List.
    The desktop server knows whose window it is, and could hold it.
  - [ ] **Ctrl+C at a terminal** ends a packaged text program without its handlers: its anchor ends by it.
  - [ ] **What a killed process leaves running:** a tree's kill or change of priority does not reach what an already ended child had started.

## Security

- [ ] **Namespaces for packages** (ADR-0169; steps 1, 2 and 4 done and on by default, `WARPINE_NAMESPACES=off` turns them off)
  - [ ] `ci/check_desktop.sh` on X11 and other GPUs (passed on Wayland with PipeWire and NVIDIA, 2026-12-07).
  - [ ] Step 3: the desktop server and the Workplace Shell on the same check.
  - [ ] `ci/check_desktop.sh` sees a blank window only with `CHECK_SHOTS=1` on KDE (`spectacle`, 2026-12-11):
    a screenshot tool for X11, GNOME and wlroots desktops, and a `wps-desktop` check (the shell's desktop below a program on a real display).
  - [ ] Packages run without namespaces can still `connect` to any Unix socket they can name (Landlock does not mediate `connect`, a seccomp filter cannot read the address):
    since ADR-0200 only where no package starter answers (`WARPINE_PACKAGE_STARTER=off`, a confined program that outlived every program the host started by more than 5 s), under `--gdb`, with `WARPINE_NAMESPACES=off`, or where the kernel refuses namespaces (then refused unless started by a confined process).
- [ ] **The desktop server and packages** (ADR-0169 addendum, code review 2026-12-08)
  - [ ] A package run without namespaces is known to the server only by its own `Confine`; a process that opens a second connection without it is not confined there (its link's own checks still apply).
    Only namespaces close this: since ADR-0200 they are made for packages that confined programs start too, so this is left only in the cases of the item above.
- [ ] **Per-application permissions** (packages' manifests are enforced since ADR-0165 step 6; this item is for programs outside packages and for asking the user)
  - [ ] **A program's permissions file: what is left** (`PROG.PERMISSIONS`, ADR-0211 addendum, step 6 built). It runs in no namespaces:
    `network = "loopback"` narrows to no network, and it can `connect` to a Unix socket it can name. It gets no bus (no ID to hold a policy to).
    Its children's user profile is read-only where its own is not (`ProfileTable::confine`). A file on the host beside the program only:
    none for a program inside a drive's `.WAP`, and no System Setup page writes one.
  - [ ] The desktop server asking the user when a program reaches for more.
- [ ] **Application permissions after Flatpak's model** ([Flatpak's sandbox permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html); requested 2026-12-18; designed in ADR-0211, accepted 2026-12-18, whose open steps are the items below; Warpine's own design, unverified).
  Grow the `.WAP` manifest's `[permissions]` (ADR-0165: `read` / `write`, `network`, `devices`, `[bus]`) into a full vocabulary,
  in a new manifest format, and give programs outside packages the same one (with the item above):
  - [ ] **The default sandbox's other rows in the one test.** Stated in the reference manual (*Application Packages:
    the Default Sandbox*) and tested as one set for files, network and profile (`wap_hello default`, a manifest granting nothing); the bus, windows and devices rows are held only by their own tests.
  - [ ] **Devices.**
    `sound` and `gpu` (enforced), `printer`, `serial` as today, plus input devices (game controllers) and USB devices chosen by vendor, product or class with denials winning (Flatpak's `--usb=vnd:…+dev:…`, `cls:CC:SS`, `--nousb`), each when Warpine reaches that device class.
    `--device=all` gets no equivalent.
  - [ ] **The bus.** As Flatpak's session-bus default:
    own the package's ID and its sub-names, talk to the names it owns and Warpine's services; anything wider named one by one (`talk`), and whole-bus access only as a marked dangerous grant.
    The host's session bus stays out of reach (ADR-0171).
  - [ ] **The file portal's limits** (ADR-0211 addendum, step 3 built):
    only a package's first process has it (a program it starts, or a package run without namespaces, shows its own dialog over its grants);
    only opens go through it (`DosQueryPathInfo`, `DosDelete`, `DosMove`, `DosFindFirst` of a portal file fail until a kept grant's next start);
    dialogs with the program's template or procedure, modeless ones and multiple selection stay in the package; the package's thread does not dispatch messages while the Shell's dialog is up; folders cannot be picked.
    Check the dialog on a real desktop (`ci/check_desktop.sh`).
  - [ ] **Other portals.** Opening a URI with its associated program; screenshots and inhibiting the session's end, later.
  - [ ] **Overrides and stored grants changed from System Setup.**
    The Packages page lists a package's overrides and its portal files (`WrpQueryPackageGrants`), but changes none:
    only `warpine --settings deny-grant | allow-grant | forget-grant` does (ADR-0211 addendum, step 4).
    A way for the page to ask the host, with the user confirming outside the guest, is not designed.
    Denying a place inside a granted folder drops the whole grant (Landlock takes nothing out of a granted folder); the bus has no override words.
  - [ ] **Dangerous grants: what is left** (ADR-0211 addenda, step 5 built; answers taken back by `--forget-grants` since round ten K1):
    the question on a real desktop (`ci/check_desktop.sh`); a package that starts a file of its own ID with wider grants through the package starter has only the unit test of the decision (`asks_about_dangerous`), as no test host refuses namespaces to one process and not to the starter; whole-bus access and USB classes join the list when a manifest can ask for them.
  - [ ] **The Shell grants a file opened from a folder** (precondition for narrowing the Text Editor's package).
    The Text Editor keeps `write = ["C:\\"]`, a dangerous grant asked about once at its first start (the user's decision, 2026-12-18):
    with named folders alone it could not open a file elsewhere on drive C by its name.
    It can move to format `"4"` with named folders and the file portal once the Workplace Shell, starting a package's program with a file the user opened from a folder view (or dropped on it), records that file in the permission store as it does one picked in the dialog (`WrpGrantFile`), so the program's portal opens it.
  - [ ] **Conditional grants** (Flatpak 1.17's `--socket-if` / `--device-if`): only if a real package needs one; otherwise left out.
- [ ] **Host confinement** (Landlock ADR-0111, seccomp ADR-0124; `ci/check_desktop.sh` passed on Wayland with PipeWire and NVIDIA, all five checks, the desktop server compositing on the GPU; the shader cache and `/proc` thread naming stay refused, ADR-0111 addendum)
  - [ ] Run it on X11, native PulseAudio and other GPU drivers, widening the policy where it reports a difference; namespaces only if those leave gaps.
  - [ ] Close the runtime directory's Unix sockets to an escaped process (the user's D-Bus can start an unconfined unit; ADR-0111 addendum 2026-12-03):
    Landlock socket scoping, a narrower read-write rule, or a seccomp `connect` rule after the display and audio sockets are open.
- [ ] **Fuzzing** (ADR-0112)
  - [ ] Font readers, once Warpine reads guest-supplied fonts (none today).
  - [ ] The `ipf_file` target grows with the INF / HLP reader (ADR-0132).
  - [ ] The loader under a fuzzer, what is left: the initialisation calls themselves (they run guest code) and resource objects' allocation.
    Everything before a module's first instruction is fuzzed as `loader_image` since round six (ADR-0112 addendum 2026-12-13), and the module tables at run time (handles, counts, pending initialisations, resources, module names) as `loader_runtime` since round eleven (addendum 2026-12-19).

- [ ] **What CPU programs see, and side channels** (ADR first; 2026-12-21): Warpine passes the host's CPUID through, NX enforced (`kvm_backend.rs`). Not decided:
  a fixed, documented feature set, so programs behave alike on every host and do not rely on features Warpine does not support; and the stance on speculative-execution attacks between a guest and its own Warpine process, and between programs (the host kernel's KVM mitigations do most of it; the record states what Warpine adds or relies on).
- [ ] **A flash of an empty Text Editor** (seen 2026-12-25 in recordings):
  a frame composed while a built-in control paints shows it erased, its text not yet drawn, as the control draws straight into the frame's surface (`pm_controls.rs`'s `Painter`).
  A script's `dump` asks for such a frame at any time; on the screen it takes another change in the same moment. To do: a control's paint shown as one.
- [ ] **The process manager, what is left** (ADR-0231 addendum): a button in the Shell's Window List and Task Bar menu; suspending a process, priorities, open files; Ctrl+Shift+Esc tried on host desktops other than KDE's.
- [ ] **The Shell's desktop after the Shell died** (ADR-0223): a Shell started again at a call serves its objects without the desktop, and a login session ends with its Shell. To decide: who brings the desktop back.

## SOM / Workplace Shell

The SOM kernel (ADR-0059–0063, 0070–0073, 0122, 0126) is done; the WPS is to be a PM application on it. Sources:
the Warp 4 Toolkit's SOM and WPS guides and references, IBM's OS/390 SOMobjects books and the SOMobjects 3.0 Toolkit books (`doc/references/`, never committed; URLs in the README).
The object model is SOM (ADR-0127).

- [ ] **The LaunchPad's mark of a running program goes by the title** (`wplaunch.c`'s `running_entry`):
  a program whose window title does not start with its object's, such as the Text Editor's "Untitled - Text Editor", is not marked, and its button starts a second one.
  ADR-0192 says it is matched by its executable path; the switch entry's process gives that.
- [ ] 🚧 **What IBM's SOM holds that no public document describes** (its ordinals 48 and up and its control blocks are given up, ADR-0218)
  - [ ] Unused by `somBuildClass` (ADR-0073): DirectToSOM classes, migrated methods, `somDynamicSCI` (not in the public documentation), `inheritVars` (the Reference gives no meaning to its bits).
  - [ ] The Interface Repository (ADR-0145): IBM's `.ir` files are not read.
- [ ] **`somidl`**, if needed: OIDL `.csc` input, `TC_<Name>` TypeCode constants for declared types (the kernel has TypeCodes, ADR-0128), DSOM.
- [ ] **Smaller**: C++ SOM objects on the stack and in static storage; `SOMU` classes, IDL metadata.
- [ ] **Texts cut inside a character** (review of round fifty-two):
  the Text Editor's printed lines (`fit_chars`), and what the Shell and libwps shorten for display (program titles in the Menu page's list, a chooser's caption, notifications), are cut by bytes; and a path's last `\` is looked for by bytes, where codepages 932, 936 and 950 have it as a trail byte.
- [ ] **WPS classes** (ADR-0129: guest code in the SDK's `libwps.a`)
  - [ ] Pop-up menus: Print for objects other than plain text files (a folder's contents, a program's details), and a choice of printer (no printer objects:
    Print uses the PDF printer); a plain text file's long lines are wrapped by bytes, so a DBCS character at the edge can be split between two lines.
  - [ ] `WPDataFile`'s own methods left:
    the Settings notebook's Type and Become pages (`wpAddFileTypePage`, `wpAddBecomePage`), and printing other than plain text and Warpine's metafiles (`wpPrintPifFile`, `wpPrintPrinterSpecificFile`, `wpPrintUnknownFile`); `wpRenderFromClipboard` writes text formats only.
  - [ ] `WPFolder`'s views:
    the Include criteria of several classes at once (the Reference's `CLASSCRITERIA` list; Warpine's criteria name the details class's fields only), abstract objects moved between processes (copied and shadowed by their handle since round eight S8; a move needs one owner of the awake object, the Shell, ADR-0170).
  - [ ] Several threads at once, what is left (ADR-0130 addendum 2026-12-11: the profile's lock, one handle allocator and the lists are done; ADR-0191:
    lock counts, `wpclsQueryObject`'s find-and-lock and one file's object for two threads at once): a program's classes' details chains (above).
  - [ ] A removable drive's disk on the desktop, with `WPDisk`'s Lock and Eject items, once Warpine has removable drives.
  - [ ] `WPDesktop`'s lockup settings and menu items (its Shut down is in, ADR-0190; the Archive page since round eight S7); an archive of the desktop's own objects (their EAs in `C:\Desktop`) beside the profiles and `CONFIG.SYS`.
  - [ ] `WPProgramFile` associations, its DOS / WIN-OS/2 types; menu items other than programs on a data file's Menu page, and a folder's own menu items on its Menu page (round eight S9 gave it the menu bar's choices; ADR-0144 addendum 2026-12-16).
  - [ ] The other settings pages (Include criteria over dates, sizes, names, titles, a class's own fields since round eight S2, and a file's type and attributes since round nine S5;
    the tree and details View pages, `ICONVIEW=INVISIBLE` and the views' fonts since S3; the File pages' key phrases and history, an icon file on the General page and page numbers since S4; `.HISTORY` entries added since round nine S5; open:
    editing an icon's pels); JPEG folder backgrounds (`.BMP`, RLE4 and RLE8 since round eight S5, PNG and the filling mode since ADR-0208, which draws them on the host; JPEG under *Backgrounds and wallpapers* below).
- [ ] **The system message bus's follow-ups** (ADR-0166 and its follow-ups ADR-0167, 0170 and 0171: the steps done are in their addenda)
  - [ ] `org.warpine.Settings` signals colour, country and locale changes (round nine S6, ADR-0233):
    fonts and the code page do not change at run time yet; with `WARPINE_DESKTOP=local` each program keeps colours of its own (ADR-0154), so there is no session-wide change to signal.
  - [ ] Notifications on the host (ADR-0171): the XDG portal when Warpine runs in a Flatpak.
- [ ] **`.WAP` packages, what is left** (ADR-0165, all eight steps built; the addenda say what each step left)
  - [ ] Each package start reads every file in `C:\WARPINE\APPS` whole, twice, for the installed versions (ADR-0232): read only the archive's directory and manifest.
  - [ ] The refusal to update a running package names a session service that restarts itself.
  - [ ] The `serial` and `printer` grants, once Warpine has serial ports and printers (`sound` is enforced).
  - [ ] Drags from a package to other programs: the target must read a copy the package can no longer change (today a package's drags count as no drop over other programs' windows, and its messages reach none of them but DDE's).
  - [ ] Package DLLs for the GDB stub (it takes host files).
  - [ ] A question about a package outlives the package's start:
    withdraw the Shell's box (`ConfirmSigner`, `ConfirmUpdate`, `ConfirmGrants`) when its caller is gone or has waited 15 minutes.
    Until it is answered, no other question is asked.
  - [ ] A package's start reads every file in `C:\WARPINE\APPS` whole to learn the versions installed (ADR-0232): read only each one's directory and `WAP.TOML`.
  - [ ] A Workplace Shell object shows an updated package's title and icon only at the Shell's next start.
  - [ ] The Shell's Package page shows the signer's fingerprint, not the name the signer claims, nor whether the user trusts the key.
  - [ ] A private session's `-services` directory stays in the runtime directory with its lock files until logout (`npipe_dir::sweep` takes the session's directory only).
  - [ ] Asking the user on the desktop when a package starts an unsigned one of another ID:
    since round eight K3 the user allows it beforehand (`warpine --allow-package-start STARTER TARGET`), and the refusal names that command; a box shown at the start (Warpine's own, beyond a package's reach, as the crash box) would ask instead.

## Kernel and processes

- [ ] **A SOM class load that cannot be interrupted** (review of round forty-seven):
  where a program replaces `SOMClassInitFuncName`, the load runs at a chain's end, so its wait for another thread's initialization does not see `DosKillThread` or a signal until that initialization ends.

- [ ] **Processes** (ADR-0090)
  - [ ] Locks held across a wait on other processes, what is left (ADR-0193 rule 5): `thread_slots` stays held across the session directory's `flock`:
    it is the in-process half of that lock (`flock` does not keep two threads of one descriptor apart), and no other lock is held with it.
    `threads.table` is let go before a thread's vCPU is made (`Threads::reserve_thread`, 2026-12-15).
    (A mixed muxwait list and a profile writer wait with no lock of the process held since 2026-12-12.)
  - [ ] Kernel invariants (ADR-0193 rule 8):
    debug builds check the memory, semaphore, queue, thread, critical-section and file-handle tables after every DOSCALLS and QUECALLS call (`check_kernel_invariants`; the last three by `try_lock`, as their locks are held across waits);
    checks across two tables (mutex owners against running threads, the pipe table against the drive manager's reserved numbers) are made with other threads running too since round forty-eight, and at the process's end.
    A busy table is left for a later call.
    The `session_records` fuzz target covers queue requests, thread-directory records, `/proc` stat lines (round three) and the shared semaphore slots (round four:
    their codec moved into `session_records.rs`), and since round seven the `shmem` arena table, the `queues` table and the `trees` lines (ADR-0112 addendum 2026-12-15).
- [ ] **What the review since 0.8.0 left** (2027-01-01):
  - another process that keeps a shared semaphore's record locked past the bound makes a call on it answer `ERROR_INVALID_HANDLE`;
  - `arena_set_mem` whose table write fails after the pages were changed does not change them back (`shared_arena.rs`; the table's folder would have to be full).
- [ ] **Queues between processes** (ADR-0172 addendum)
  - [ ] Package records (ADR-0172 addendum 2026-12-10, part 2) name each package's anchored process to queue owners; a process a package's process starts without namespaces (its starter already confined, so unable to write the guarded directory) has none, and there the namespace and the writer's own check remain.
- [ ] **Pipes**: muxwait semaphores as pipe semaphores and a real `NPSS_WAIT` (on hold:
  the reference names muxwait pipe semaphores without saying what posting one means, and `NPSS_WAIT` needs to know of a thread waiting at the other end, maybe in another process; no public description found).
- [ ] **CONFIG.SYS** (ADR-0032, 0092): 🚧 `THREADS=`'s lower bound and the parsing details (clamping, case, spaces, `REM`): `CMDREF.INF` confirms the maximum 4095 and the default 64, nothing more.
- [ ] **Compatibility chart** (ADR-0033)
  - [ ] Date the `unknown` exports (22 of os2386.lib, 7 elsewhere, and DIVE's 19): EDM/2's pages, looked up again 2026-12-16, give no version (doc/compat/SOURCES.md, group `addons`).
  - [ ] Check the Warp 3 data and dates (SOM 2.0, the VIO / MOU threshold, `VioGlobalReg`).
  - [ ] Chart Open32 (PMWINX): no public export list at hand (OpenGL, DIVE, MMIO, MCIAPI and LIBUNI are charted since round eight K5, from Open Watcom's import libraries; TCPIP32 is served, ADR-0182, and counted through SO32DLL / TCP32DLL).
- [ ] **A drive with 8.3 names** (the user, 2026-12-23): perhaps a drive option (reports FAT, takes only 8.3 names) if a real program needs it. Drives keep HPFS's long names, without `~1` aliases.

## Presentation Manager

- [ ] **Messages and input, left by round 7** (ADR-0249's addendum):
  `WM_TRANSLATEMNEMONIC`, `WM_JOURNALNOTIFY` and `WM_MOUSEMAP`; `WM_TRANSLATEACCEL` in the loops of modal dialogs and menus; an error for a full queue;
  a posted message whose built-in handling minimizes or maximizes a frame is dropped in a modal dialog's loop; a send to another program that a signal interrupts begins again from its start.
  The other messages: `targets/pm_messages.toml`, `open`.

- [ ] **What the review since 0.8.0 left** (2027-01-01):
  - a control's own Paste of what another program promised waits, for 10 seconds at most, without taking sent messages;
  - a second program's `WinSetSysModalWindow` takes the place of the first's without telling it, and a capture of another program has no mark that it was let go.

- [ ] **Windows, left by round 7b** (ADR-0249's addendum):
  - these calls do not know another program's window yet: `WinMapWindowPoints`, `WinIsChild`, `WinInvalidateRect`, `WinInvalidateRegion`, `WinEnableWindow`, `WinFlashWindow`;
  - `WM_ADJUSTFRAMEPOS`, `WM_OWNERPOSCHANGE`; `WM_NEXTMENU` asked by the menu itself;
  - `WinTrackRect` and `WinIsWindow` with `HWND_DESKTOP`, `WinGetMaxPosition` leaving room for the Task Bar, `WinQueryClassInfo`'s window words of the built-in classes, an error of `WinCreateStdWindow` without a queue;
  - drawing through `WinGetScreenPS` shown on the screen.

- [ ] **Dialogs, menus and controls, left by round 7c** (ADR-0249's addendum):
  - list boxes that scroll sideways (`LS_HORZSCROLL`, `LM_SETITEMWIDTH`, `LN_SCROLL`), `CBN_LBSCROLL`, `LS_NOADJUSTPOS`;
  - overtyping (`EM_SETINSERTMODE`, `EN_INSERTMODETOGGLE`), `ES_SBCS` / `ES_DBCS` / `ES_MIXED`, `ES_COMMAND`, `WM_QUERYCONVERTPOS` of the fields;
  - in an MLE: a line break as one character, `MLN_MARGIN`, `MLN_SEARCHPAUSE`, what `MLM_QUERYUNDO` names, the wait pointer while drawing is off;
  - in menus: pictures (`MIS_BITMAP`), several columns (`MIS_BREAK*`), `MIS_BUTTONSEPARATOR`, `MIA_FRAMED`, `MS_VERTICALFLIP`, `MS_TITLEBUTTON`, items of the bar and of pop-up menus drawn by their owner;
  - a control's data asked for with `WM_QUERYWINDOWPARAMS` (sliders and value sets have it);
  - `SPBS_NOBORDER` drawn without a border.

- [ ] **Containers and notebooks, left by round 7d** (ADR-0249's addendum):
  - `CM_ARRANGE` with `CMA_ARRANGESELECTED`: the user points at the place for the selected records;
  - the list of all pages of a `BKS_TABBEDDIALOG` notebook, by button 2;
  - `CRA_DROPONABLE` acted on by the container itself.

**Window effects** (the maintainer's request, 2026-12-19; ADR-0216, accepted 2026-12-23: built in four stages by 2026-12-24)
- [ ] The effects' frames on an actual graphics card compared with the CPU's (the tests run on SDL's software renderer).
- [ ] The host's reduced-motion preference changed while a desktop runs (the portal's `SettingChanged`): today it counts from the next desktop.

**Controls**
- [ ] **Drag and drop** (ADR-0045, 0057, 0068)
  - [ ] Lazy drag (ADR-0045 addendum), what is left:
    - over another program's windows (today only the program's own windows are targets:
      its GUI thread sees only their pointer input; the desktop server would have to feed the source's program the moves and route `DM_*` as for `DrgDrag`, ADR-0057);
    - `CRA_PICKED` drawn (`CN_PICKUP` / `CN_DROPNOTIFY` are done, ADR-0045 addendum 2026-12-09): no public page shows how a picked record looks.
  - [ ] `DrgDragFiles` (provisional):
    files the source makes on demand (`fSourceRender`, `DM_RENDERFILE`, `DM_FILERENDERED`), `DM_DRAGFILECOMPLETE` and `DM_DRAGERROR` to its caller, an object window of its own for them; a file's type from its `.TYPE` attribute.
  - [ ] `DM_DRAGOVERNOTIFY` in a lazy drag.
  - [ ] Host drop positions on real displays.
- [ ] **Backgrounds and wallpapers, what is left** (ADR-0208)
  - [ ] JPEG pictures (no decoder is vendored).
  - [ ] The WPS palette classes (`WPColorPalette`, `WPSchemePalette`, `WPFontPalette`), whose settings are not public, and object IDs for Warpine's palettes; a scheme palette's whole set of colours at once.
  - [ ] Apply to...
    naming the controls inside a window, not only its client (it needs a desktop call listing another program's window's children by class, text and ID); menus and title bars over a picture (the compositor draws them, and sees no program's pictures; spin buttons' arrows show it since round nine P6).
  - [ ] A kept choice following a window whose path changes (another class or ID).

**Dialogs, menus, message boxes**
- [ ] **Frame controls as windows** (ADR-0142, option B done): painting by a subclassed control (option A, a later ADR).
- [ ] **Standard dialogs**
  - [ ] The file dialog's read-only check box (`WRP_FDS_READONLYBOX`, ADR-0218) in the dialog the Workplace Shell shows for a package: the Shell's answer has no place for its state yet, so a package's program gets `fl` back as it set it.
  - [ ] The sample's outline emphasis (Warpine draws no outline glyphs).
- [ ] **Help viewer** (ADR-0146 phase 2: the viewer draws a panel's styles, colours and fonts and follows its links)
  - [ ] Links into other libraries by panel number (wipfc crashes on `res=` with `database=`).
  - [ ] The rest of the INF / HLP reader (ADR-0132): the NLS table's DBCS ranges and grammar, the index's synonyms and `:icmd.` entries.
  - [ ] `HM_TUTORIAL` (a Tutorial item on the help window's Help menu, its program's name kept from the caller's memory), a program's own menu items (`HM_ACTIONBAR_COMMAND`), `HM_CONTROL`, `HM_NOTIFY`.
  - [ ] Panels a program makes: `Ddf*` and their messages, `HM_SET_USERDATA`.
  - [ ] The help window beside the window `HM_SET_ACTIVE_WINDOW` names, and `HM_SET_COVERPAGE_SIZE`'s position.

**Frames, input, messages**
- [ ] **Frames**
  - [ ] Minimized frames' icons arranged by the user (an Arrange command on the desktop: no public description of where it is offered).
- [ ] **PM errors**
  - [ ] `WM_CREATE`'s `hwndInsertBehind` is `HWND_TOP` for a dialog template's items and for a standard window's client.
  - [ ] 🚧 `PMERR_INVALID_FLAG` from `WinQueryWindowPos` and `WinCreateWindow`'s parameter errors: the PM Reference lists the error for both but names no parameter.
- [ ] **Hooks**
  - [ ] 🚧 Hook types stored and never called:
    `HK_PLIST_ENTRY` and `HK_PLIST_EXIT` (no public values or packet layouts), `HK_CALLHOOK` (only its number is public), `HK_LOADER` and `HK_REGISTERUSERMSG` (their pages leave the arguments unclear).
  - [ ] `HK_LOCKUP` and `HK_FLUSHBUF`, once Warpine has a lock-up or a restart to tell of.
  - [ ] Hooks across processes (`HK_JOURNALRECORD` and `HK_JOURNALPLAYBACK` are called within the process).
- [ ] **Windows and colours**
  - [ ] Direct messages to subclassed controls passing their subclass:
    repaints do since round eight P3, a dialog's keys pressing a button since round nine P3 (`BM_CLICK` through the subclass), the check states a click changes since the round nine follow-ups (`BM_SETCHECK` through the subclass),
    and a spin button's or combination box's field text since round thirteen P2 (`WM_SETWINDOWPARAMS` through the field's subclass, in a modal dialog's loop too since round fifty-one;
    the standard dialogs' own field texts are still set directly).
    The window-parameter sends (ADR-0209) run no `HK_SENDMSG` hooks, across threads either.
- [ ] **Presentation parameters**
  - [ ] A circular slider's `PP_BORDERLIGHTCOLOR` / `PP_BORDERDARKCOLOR` and disabled light / dark borders: the PM Guide's table names them but not which part of the dial they edge.
  - [ ] Locking one window (`SS_ICON` / `SS_BITMAP` from the dialog's module are done, round seven P5).

**Graphics**
- [ ] **GPI**
  - [ ] Fonts as pattern sets (`GpiSetPatternSet` with a logical font's identifier, the symbol a character; bitmaps are, round eight P7); `GpiCreateLogColorTable(LCOLF_PALETTE)` and palettes realized on a palette display (Warpine's surfaces are true colour, `pm_palette.rs`).
  - [ ] 🚧 16-bit and `BCA_HUFFMAN1D` bitmaps, compressed `GpiQueryBitmapBits`:
    the public descriptions (EDM/2's `BITMAPINFOHEADER2` and `GpiQueryBitmapBits`) list no bit counts, call Huffman 1D only "modified Huffman encoding" for one bit per pel (not its end-of-line codes, row alignment, first run's colour or white's index), and do not say which compression `GpiQueryBitmapBits` writes (round eight P7).
  - [ ] Element editing, tags and `GpiCorrelate*`, and fonts of a program's own files (ADR-0245: *later*).
  - [ ] Outline text in paths and areas; GPOS pair kerning (char-box width scaling since round nine P7); a negative character box mirroring the characters (Warpine draws them at the font's own width).
  - [ ] A desktop `WinTrackRect` outline's overlay is a picture of its whole bounding box, rebuilt at each move (code review 2026-12-17, round nine P5): only its strips need pels.
  - [ ] Transforms for glyphs, the char box and blits (geometric line widths scale with the transform since round eight P8).
  - [ ] The MLE draws no line under or through its text for a font with `FATTR_SEL_UNDERSCORE` or `FATTR_SEL_STRIKEOUT` (`MLM_SETFONT`).
- [ ] **Printing** (ADR-0202, 0238, 0239: the PDF printer, files in `C:\SPOOL`):
  - [ ] Metafiles (ADR-0212, accepted 2026-12-18): steps 1 to 4 are built as recorded pictures (`pm_metafile.rs`, `metafile_codec.rs`). Left:
    drawing orders (step 5, undecided:
    a resolution-independent metafile, white a recording drew told from the page, smoothed text without pale edges, and whether IBM's `.MET` files become readable);
    tests of a write that fails and of a package's inactive process being refused the clipboard.
  - [ ] Jobs passed to a host printer.
  - [ ] A test that compares the look of a PDF page with its pels (now by eye with three readers; the tests compare what is written).
  - [ ] Bitmaps in the PDF at their own resolution (`GpiDrawBits`, `WinDrawBitmap`: now pels of the page at 96 dpi), and hatched areas as PDF patterns (now pictures; ADR-0239).
- [ ] 🚧 **DIVE**: framebuffer blitting onto the per-window surfaces, with DART audio.
- [ ] **OpenGL and Vulkan** (ADR-0217; built:
  stage 1, the graphics process and a swapchain in a PM window, stage 2, the rest of Vulkan 1.3, stages 3 and 4, OpenGL 1.1 with GLU and PGL, and stage 5, shared memory; addenda 2026-12-25 and 26):
  - [ ] A pipeline that takes the driver long to make holds up the program's other threads, and one over 60 s counts as a hung driver:
    a second link, or a longer limit for these calls.
    A shader of more than about 1 MB in one call is refused, and of a larger cache's data only the first part comes back.
  - [ ] More of Khronos' conformance tests: the whole suite needs its framework (C++, `dlopen`, a `vk_platform` for Warpine) as a WE program.
  - [ ] `vkAcquireNextImageKHR` signals through the device's first queue, which work that waits for the program can hold up: a queue of Warpine's own, where the family has one more.
  - [ ] Device groups (`vkEnumeratePhysicalDeviceGroups` gives an array of handles) and sparse binding (`vkQueueBindSparse`).
  - [ ] **A program that a package or a confined program starts** gets no link to the graphics process, though the grant is its starter's; and without namespaces a link lost is not replaced.
  - [ ] `VK_KHR_swapchain` past revision 68 (`vkAcquireNextImage2KHR`, device groups).
  - [ ] **Colour-index contexts of PGL** with `pglSelectColorIndexPalette`:
    no host driver has them, so they would need a rasteriser of Warpine's own (ADR-0217, *Stage 4*).
    `glAccum` in a display list is refused for want of a place to keep it.
  - [ ] **GLUT, `aux` and `tk`**: Open Watcom has headers and import libraries for these DLLs of IBM's, which are not free. A free `GLUT.DLL` of our own, from freeglut or the specification, would let such programs run.
  - [ ] A WE program built in Rust has no OpenGL bindings (`warpine-os2-sys` leaves `GL/` out).
  - [ ] **Shaders compiled again at every start:**
    programs' own pipeline caches and program binaries are not taken from an earlier run, since they could be forged (ADR-0217).
    Data signed with a key of the session user's would let them back in.
  - [ ] **OpenGL ES, what is left out** (ADR-0217, *Built in round sixty-seven b*):
    EGL images, platform displays, `eglBindAPI(EGL_OPENGL_API)` for modern OpenGL without PGL, calls of `glDebugMessageCallback`, Rust bindings, 32-bit programs.
  - [ ] Memory allocated for one image or buffer alone (`VkMemoryDedicatedAllocateInfo`) is mapped as a copy still, not shared (stage 5).

**Rendering** (measure with `RUST_LOG=warpine::gui=debug` and `samples/pm_bench`)
- [ ] **Smoothness** (ADR-0052 addendum; `ci/measure_smoothness.sh`; HiDPI: ADR-0159)
  - [ ] A debug build scrolls an MLE by the wheel at 16-ms frames at the median but 24 ms at the 95th percentile, missing 7 refreshes in 5 s (real display, 2026-12-05; ADR-0161 addendum; a release build keeps up).
  - [ ] A shared glyph atlas, if profiling asks for it.
- [ ] **The desktop server's GPU path on other drivers** (ADR-0161; measured on the developer's Wayland / OpenGL desktop, ADR-0161 addendum)
  - [ ] `ci/measure_smoothness.sh` on other GPU drivers and X11.
  - [ ] The input-to-present outliers (227–490 ms, likely each scenario's start).

## Desktop integration

Features for people using Warpine day to day. Each PM program keeps drawing on Warpine's own desktop (ADR-0011); one host window per PM window is not planned.

- [ ] **HiDPI** (ADR-0159:
  OS/2 pels as density-independent pels drawn at the display's scale, `WARPINE_SCALE`, and a text scale for the system font, `WARPINE_TEXT_SCALE`; fractional scales with snapped lines, one per session; steps 1–4, 6 and 7 done 2026-12-09, step 5 2026-12-13 and 2026-12-27)
  - [ ] Step 5, what is left (ADR-0159 addenda):
    a look at the pointer on real displays (Wayland and X11, at a whole and a fractional scale); a program's own pointer sent to the desktop server with its larger picture (a protocol change); bitmaps past `MAX_BITMAP_HOST_PX` stay their pels enlarged.


**Input methods** (ADR-0215:
a framework and service of Warpine's own, so that text input does not depend on the host; without an engine the host's fcitx5 / IBus reaches programs through SDL3, which stays as a bridge;
stages 1 to 5, the service, the candidate list, the mode indicator, text windows, the engine interface, engines as packages, the calls for programs and System Setup's page, are there since round sixty-one, but for the text around the caret;
stage 7, the on-screen keyboard, since round seventy-seven)
- [ ] **The rest of stage 4:**
  - [ ] The text around the caret for an engine, from the built-in controls and by a call; with the first engine that uses it (stage 6).
  - [ ] An input type for several lines, once an engine or the on-screen keyboard tells it apart.
  - [ ] OS2IM's stubs: a program's own conversion strings (`ImSetConversionString`, `ImConvertString`), registered words, an engine's dialogs; readings of what was typed. The engine interface has none of these.
  - [ ] Composition along another angle than the x axis (`ImSetConversionAngle`).
  - [ ] Text programs: their editions' calls for VIO are not looked for.
- [ ] **Stage 6:** engines with a dictionary (sources and licences looked up 2026-12-24; each checked file by file again before it is ported, ADR-0175).
  - [ ] **Pinyin's next steps** (ADR-0230): sounds that are mixed up (`z` for `zh`), double Pinyin (Shuangpin), a cursor within the letters.
  - [ ] **Japanese's next steps** (ADR-0241): suggestions while typing, words of the user's own, typing by the Kana on the keys (JIS), dates and numbers in their many forms, corrections of slips.
- [ ] **Stage 7:** the on-screen keyboard is there since round seventy-seven; what is left:
  - [ ] A try on a real touch screen.
  - [ ] Letters with accents by holding a key.
  - [ ] Its setting on System Setup's *Input* page.
  - [ ] It stays open over a new start of the desktop server.
- [ ] **Until then, with the host's:** its candidate window's place on several monitors is seen by no GUI script, only by unit tests.
- [ ] **Touch input** (ADR-0240): what is left.
  - [ ] A try on a real touch screen; the gestures are tested by script only.
  - [ ] Scrolling that runs on after a flick, and zooming with two fingers.
  - [ ] Sizing a frame from outside its border.
  - [ ] Text windows (VIO): a finger is only the mouse there.
  - [ ] Calls for programs that want the fingers themselves, once one needs them.

**Host and session**
- [ ] **System Setup** (`apps/config`, ADR-0204: host settings in `settings.toml`, language, region and code page in CONFIG.SYS, colours in the user profile)
  - [ ] The user's fonts on a page of their own.
  - [ ] The pointer settings for the programs already running, and for packages:
    a saved change reaches a program at its first message queue (`WrpPM:Pointer`), so running programs keep theirs until restarted, and a package's process reads its own profile and keeps the defaults.
  - [ ] Changing a package's permissions; it shows them only, as they are the signed manifest's.
  - [ ] A code page change for the programs already running: the formats of a new region reach them (`WrpSetSessionLocale`, ADR-0233), but their strings stay in the code page they started with.
  - [ ] A drive's read-only state on the Drives page (its file system is shown since 2026-12-21):
    no call the Control Program Reference documents reports it (`DosQueryFSAttach`'s `FSQBUFFER2` and `DosQueryFSInfo` carry none), so it needs a Warpine call of its own or a setting read from the host.
- [ ] **Options for a package that a program starts** (ADR-0225 addendum): it gets the locale, the code page and how it is shown; its other options are those of the session's first program.
- [ ] **Host drag and drop and portals** (ADR-0066; host files dropped onto programs reach them when inside a drive, ADR-0068, and files from outside stay left out, the maintainer's choice of 2026-12-13; notifications reach the host's desktop through its notification service since ADR-0171)
  - [ ] Host documents and URLs opened through XDG desktop portals, with the user's consent.
- [ ] **Host fonts** (ADR-0205, round eight D2; fontconfig's `<dir>` / `<include>` and a listing per face since round nine D1):
  fontconfig's aliases, substitutions and `<selectfont>` rejections; non-ASCII family names; hinting host faces; `GpiLoadFonts`' private fonts.
- [ ] **Accessibility** (WCAG 2.2 the primary rules, ADR-0208: text over a chosen background is held to its contrast, and the Shell's palettes work by keyboard alone)
  - [ ] An AT-SPI bridge so screen readers read PM controls.
  - [ ] A high-contrast theme.
  - [ ] Checked keyboard navigation in every control.
- [ ] **Installing software**: WarpIN archives (`.wpi`; licence first) and a simple install from a ZIP archive.
- [ ] **A Warpine login session, level 1** (ADR-0206, round eight D3: `dist/session/`, `warpine --login-session`):
  a run on a real display manager with cage (checked headless only, with a stand-in cage), a `ci/check_desktop.sh` check for it.
- [ ] **A Warpine login session, level 2** (first step done: one session directory per login, ADR-0163)
  - [ ] Log out, restart and shut down through logind; a screen lock.
  - [ ] Display, audio and network settings in the configuration program.

## Console and multimedia

- [ ] **An undo nobody hears** (review since 0.8.0, 2027-01-01):
  a signal handler that leaves thread 1's `VioSavRedrawWait` or `VioModeWait` by `longjmp`, and another thread that undoes the wait then:
  thread 1's next wait ends at once with `ERROR_VIO_RETURN`.

- [ ] **A child's standard error in its parent's window**:
  `DosExecPgm` and CMD relay a child's standard output to the window, but its standard error goes to the host's, where nobody may see it.
  Warpine's own log goes there too, so the two need separate descriptors.
- [ ] **`tool > file 2>&1` may mix the lines' order**: CMD passes a child's standard output on into the file itself, while its standard error goes there directly.
- [ ] **Ctrl+C at the prompt of a CMD.EXE window ends the shell**; at a terminal it drops the line.
- [ ] **A character typed at a terminal is not turned into the program's codepage**: output is UTF-8 there, input goes in as it is (`é` at codepage 437 is two characters).
- [ ] **A child in another codepage than its parent's** (a `--utf8` program started from CMD at 437): its output is shown in the parent's codepage.

- [ ] **Recording** (round nine C3):
  SDL3's recording device path (`SdlAudio`'s `Record` streams) has no test, CI having no device; a package records nothing until a manifest grant for the microphone exists (a new grant needs a manifest format).
- [ ] **CMD.EXE** (ADR-0075–0080, 0082)
  - [ ] A package's VIO window program, which now opens its early desktop link (round nine C4), has no integration test of its own.
  - [ ] The window's keys beside a data stdin (round eight C3): a package entering its namespaces with the relay has no test of its own (`DosExecPgm`'s `ChildStdio::Host` path is tested since round nine C4, `kbd_relay_test`).
  - [ ] Further OS/2 commands, case by case.
- [ ] **TCP/IP** (Warpine's ordinals, ADR-0123)
  - [ ] The resolver's `_res` state and options: they need its data export (TCPIP32 143, below); until then the default options hold.
  - [ ] `rexec` (TCP32DLL 45): a remote command with the user's password sent in the clear; needs a security decision first.
  - [ ] 🚧 TCPIP32's `os2_ioctl` `SIOSTATSO` (`sostats`: no public source says what its 13 shorts a socket hold) and `send_file`'s `SF_REUSE` (no value in a public header).
  - [ ] 🚧 The other exports of TCP/IP 4.0's lists (ADR-0173) that the TCP/IP Programming Reference does not describe:
    `soabort`, `getinetversion`, `gethostbyname_r` / `gethostbyaddr_r` / `getservbyname_r`; and the `h_errno` / `_res` data exports.
- [ ] **KBD**
  - [ ] The rest of the Command Reference's table (ADR-0139 addendum, round eight C7):
    the Baltic, Albanian, Bosnian, Estonian and Turkish ones (SQ, BA, EE, LV, LT, TR) need their codepages (775, 857 …) and, for the Baltic ones, the macron as a dead accent (the Latin-2 CZ, SK, HU, HR, SL, PL 214 / 457 and RO are there since round nine C2);
    the Cyrillic, Greek, Hebrew, Arabic and Thai ones (BG, MK, RU 441 / 443, SR, GK, HE, AR, TH) need a second (national) shift state; TW a DBCS input method; IS and CF a description of OS/2's own keyboard (Canada's French one has several).
  - [ ] Reading `KbdSetCustXt`'s table (its format, the Set Code Page IOCTL's, has no public description at hand); the call is provisional until then (ADR-0251).
- [ ] **VIO**
  - [ ] A window for a detached program's pop-up (`VioPopUp` there fails with `ERROR_VIO_DETACHED`, ADR-0251).
  - [ ] `DosExecPgm` during a pop-up is not refused; `VioPopUp`'s page says it may not be called then, without naming an error.
  - [ ] Printing the screen (PrtSc, Ctrl+PrtSc), to the PDF printer (ADR-0202).
  - [ ] Advanced VIO's rest (round eight C9 built the presentation spaces, `avio.rs`):
    the cursor drawn in an associated window (`VioSetCurType` on a space), the attribute formats past the VGA one, `VioCreateLogFont` / `VioQueryFonts` / `VioQuerySetIds` / `VioDeleteSetId` (VIOCALLS 60, 64, 62, 57), and `WinDefAVioWindowProc`.
- [ ] **DBCS code pages**
  - [ ] IBM's own tables for 942 / 943 / 1381 / 1386 (now decoded as Shift-JIS and GBK) and for CP950's user-defined areas (Windows' EUDC layout now), where a public table becomes available.
  - [ ] 944 (IBM Korean) and 948 (IBM Traditional Chinese), which have no relative Warpine decodes.
  - [ ] Cell sizes other than 8 × 16 for DBCS (a font with native sizes, checked for coverage as Unifont is, ADR-0012 addendum).
- [ ] **Audio**
  - [ ] MIDI (deferred).

## Application compatibility

- [ ] **REXX** (ADR-0081, 0083–0085)
  - [ ] The macro space (stubs), tokenized images.
  - [ ] `RXFNC` / `RXCMD` / `RXMSQ` / `RXTRC` exits.
  - [ ] System-wide queues and registrations; `RxFuncAdd` of DLL packages.
  - [ ] rxSock's later functions (`SockSelect`, the socket options, `SockIoctl`, `SockSendTo` / `SockRecvFrom`; their documentation is not at hand, ADR-0153).
  - [ ] REXXUTIL's `SysGetKey` under RexxStart; `WinSetFileIcon`'s `ICON_RESOURCE` (an icon resource of a module by its handle) and `WinSetFileIconN`; `WinSaveObject` of an object awake in the calling program's own libwps (round seven K7).
  - [ ] `TRACE ?`; a separate error output.

- [ ] **A PDF reader as a PM application** (requested 2026-12-27, deferred by the user: large). A WE program in a `.WAP`, granted only the files it is given:
  page view with zoom, search, copying text, printing. The renderer runs in the guest, as it reads untrusted files.
  Candidates, both to be judged by ADR-0175 first:
  [hayro](https://github.com/LaurenzV/hayro) (Rust, Apache-2.0; to check: encrypted files, text extraction) and [Poppler](https://poppler.freedesktop.org/) (C++, GPL; needs FreeType and more ported).
  Needs an ADR.

## I18N, M17N & L10N

Preparing Warpine for any language and region (I18N), programs that use several languages (M17N), and the texts and formats of each (L10N).
In this order, rounds seventy-two to seventy-three d; the test case throughout is messages in Taiwanese Mandarin with Japan's dates and yen.

- [ ] **What the locale leaves open** (ADR-0233, built in round seventy-two)
  - [ ] `DosQueryCollate` has one table for all languages; LIBUNI's `UniStrcoll` sorts by the user's.
  - [ ] A running program keeps its language, and so does what it starts by `DosExecPgm`: a command window opened before a change gives its programs the old `LANG`. The desktop server keeps the shapes of Han characters it started with.
  - [ ] A territory where two languages have formats of their own (Switzerland, Belgium, Canada) is told apart by the language alone; System Setup lists each territory once.
- [ ] **What LIBUNI leaves open** (ADR-0234, 0235)
  - [ ] Items with nothing in them today: Windows' locale numbers (`LOCI_xWinLocale`), Japan's eras (`LOCI_sEra`, the alternate formats, and `%E…` in dates).
  - [ ] A user's own locales (`UniMakeUserLocale` and three more): blocked, as no public source has the numbers of the types `UniSetUserLocaleItem` takes.
  - [ ] The calls in the Rust crates: the bindings follow `os2.h`, which does not include `unidef.h`.
- [ ] **What translated programs leave open** (ADR-0236, built in round seventy-three b)
  - [ ] Help files (`.HLP`) and pictures have no translation; a program's help is in the language it was written in.
  - [ ] Han characters have one regional shape for a whole program, so a Japanese text in a program whose first language is Chinese has Chinese shapes.
  - [ ] REXX's `SysGetMessage` reads the message file as it is.
  - [ ] The parameters `WinStartApp` gives a program are in its starter's code page. A program in another one, as a program object with its own language may be, reads a name in Han characters wrongly; UTF-8 programs have had the same gap.
  - [ ] A running program keeps its languages; it has to be started again after the user chooses others.
  - [ ] The Rust crates have the call `WrpQueryLanguages` in `warpine-os2-sys` only, and no build of `LANG` folders.
- [ ] **What Warpine's own translations leave open** (ADR-0237, built in round seventy-three c)
  - [ ] Somebody has to read them: both, into Taiwanese Mandarin and Japanese, are by Claude. Another language when somebody who reads it can check it.
  - [ ] The help files, and the names in packages' manifests (an application's name in the LaunchPad, an input method's).
  - [ ] The Settings pages show dates in one form, not in the user's.
  - [ ] The Menu page's list of programs cuts a title at 64 bytes (`WRP_WPS_TITLE_SHOWN`), perhaps in the middle of a double-byte character; and `WinStartApp` is given a program object's English title, so a program that sets no title of its own may be listed by it.
  - [ ] No test covers two things the round's review found: a third class's menu items (`wpInsertPopupMenuItems`) stay as they are, and a program object the user calls by one of the Shell's words is not translated.
  - [ ] The C library's `stricmp` compares the second bytes of double-byte characters as if they were letters, and Warpine's C programs look for a path's last `\` byte by byte (`strrchr`):
    in Shift-JIS and Big5 that byte can be the second half of a character.
- [ ] **Right-to-left and complex scripts** (round seventy-three d, on hold until somebody can check the result): Arabic, Hebrew and the Indic scripts need shaping, reordering and fonts; text is drawn a character at a time today.

## WE (Warpine Executable), a 64-bit platform with an OS/2-style API

A platform for new native programs (Warpine's own apps first), never called a 64-bit OS/2:
the LX layout carried to 64-bit as PE32+ carries PE (ADR-0179), long mode at ring 3 (ADR-0180), the System V AMD64 psABI with LP64 (ADR-0109 and its addendum).
Its contract is the reference manual's chapter *The WE Platform*:
the calling convention, the memory map, what a program may call and how refusals answer, the calls into a program, DLLs, and what is not there.

Built:
console and PM programs from GCC, clang and Rust, WE DLLs (ADR-0198), SOM (ADR-0189) with the Workplace Shell classes, TCPIP64 (ADR-0181), Warpine's own applications as WE programs (`make -C apps we`), memory past 4 GB in the pool's window (ADR-0187) and the reservation area (ADR-0203, 0210;
as much of it committed as the host sets and the machine has), `OBJ_ANY` going from the one to the other, and every call taking its pointers wherever the program's memory lies (ADR-0213).
The measures are tests: `REACH_COUNTS` (330 calls of values, 671 whole, none partly) and the empty `tests/we_area_gaps.txt`.
What is left, none of it blocking a program known today:

- [ ] **Memory in the reservation area**
  - [ ] Stand-ins with no keeper known (`we_alias::Keeper::Memory`: the standard dialogs' structures) live until their memory is freed:
    a program that gives a dialog ever new addresses inside one object it keeps can use up the table's 65536 steps (ADR-0213 addendum 2026-12-22, round forty-six).
  - [ ] What is stricter there than below 4 GB (the reference manual's *Where a call's memory may lie*):
    arrays given with a count (PMGPI's points) copied, at most 1 MB, two answers into one place refused, a copied buffer good for its whole stated size.
    Each goes when its handler reads the memory where it lies.
  - [ ] Stand-ins kept longer than needed (never shorter):
    a control's data given to `WinCreateWindow`, a container's title it replaced, those of a window destroyed outside `WinDestroyWindow` until the next one is (ADR-0213 addendum, round thirty-six).
  - [ ] A memory pool of 4 GB or more (`DosSubSetMem`'s size is a `ULONG`): left out by decision until a program needs it (ADR-0210 addendum 2026-12-22).
- [ ] **Values too narrow for a pointer** (ADR-0214)
  - [ ] `FILEDLG.ulUser` and `FONTDLG.ulUser` pass through a converted copy (`we_structs.rs`), so widening them needs a member the conversion keeps whole.
    `DRAGITEM.ulItemID`, `REQUESTDATA.ulData` and `SEMRECORD.ulUser` stay 32 bits by decision (shared between programs of both widths, or returned through a `PULONG`).
  - [ ] A drag's polygon image (`DRG_POLYGON`) names its points in `DRAGIMAGE.hImage`, an `LHANDLE` of 32 bits, so a WE program must have them below 4 GB.
- [ ] **Servo** (ADR-0248)
  - [ ] GDB prints a thread-local variable: today its address is counted by hand from `fs_base`.
  - [ ] After 1.0, each stage on the maintainer's word:
    images past 16 MB and a GOT; a POSIX library and libc++ with threads; Rust's `std`; SpiderMonkey; Servo in a PM window; then its input, packages, JIT and processes.
- [ ] **SOM:** the metrics calls (`somSaveMetrics`, `somWriteMetrics`) no public header declares, so neither the SDK nor WE programs have them.
- [ ] **Built for both widths when they are built:**
  any further hook kind (PM's *Hooks* item; `we_calls_in.rs`'s test fails until it is decided there), and the messages with pointers not built yet (`LM_INSERTMULTITEMS`).
- [ ] **Elsewhere in this list, for both widths:** the Rust crates' PM wrappers (*Rust as a first-class SDK language*: each new one needs its WE build and sample check), and C++ exceptions through the calls still refused (*CI and C++*).

## Development toolchain

Open Watcom stays the ABI baseline; a modern toolchain enters only through stable formats (i386 ELF in, LX out, `lx-link` the bridge).

- [ ] **C SDK** (ADR-0095–0100)
  - [ ] 🚧 `os2rc`: `ASSOCTABLE` and `FONTDIR` (ADR-0099 addenda 2026-12-11, 2026-12-16):
    Open Watcom's `wrc` has no OS/2 grammar for them, so there is no oracle for their binary layout.
    `ASSOCTABLE`'s syntax and meaning are public (the Resource Compiler reference), but neither its compiled layout nor its resource type is; an own layout for Warpine's own readers would need an addendum first.
- [ ] **CI and C++** (ADR-0101–0110)
  - [ ] C++ exceptions through the calls into a program still refused (ADR-0207 addendum 2026-12-27, `callback_leave.rs`'s `leave_of`):
    a REXX handler (the interpreter would have to be halted from the handler's thread) and a DLL's initialization before the program's entry.
  - [ ] A `WinDdeInitiate` that an exception or a thread's end cuts short leaves the `DDEINIT`s it had not yet sent with their receivers, until those programs end: allocate each just before its call.
  - [ ] clang ignores `-fnon-call-exceptions` (ADR-0110), so its code has no cleanups for an instruction that traps; nothing Warpine can change: the SDK documents the workaround (the trapping call through a pointer, as `cxx_test` does).
  - [ ] A C++ standard library: LLVM's libc++ (ADR-0103 addendum, round eight T5):
    its headers over this runtime with clang (`$(OS2_STDCXXFLAGS)`, `sdk/libcxx/config`'s `__config_site` and `__assertion_handler`), with `$(OS2_LIBSTDCXX)` of four compiled sources and the exception classes' out-of-line members (`make -C sdk stdcxx`, `samples/libcxx_test`).
    g++ 14 builds it too, and `std::exception_ptr` works over the runtime's reference counts and dependent exceptions (round nine T3), and WE programs build it (round nine follow-ups, `$(OS2_WE_LIBSTDCXX)`).
    Open:
    g++ 16, which rejects libc++ 19's `__decay` in a signature (a later libc++ release); the rest of libc++'s compiled library (`<iostream>` needs localization, `<thread>` threads); `sdk/include/c++`'s headers giving way to libc++'s for every C++ program; `<uchar.h>`'s conversion functions.
- [ ] **Rust as a first-class SDK language** (the raw bindings are generated from `os2.h` for both widths, PM included, ADR-0015 addendum 2026-12-11):
  safe wrappers in `warpine-os2` beyond files, memory, threads, VIO, KBD, sockets and the `pm` module (windows, controls by `WinCreateWindow`, messages, a message box, GPI lines and boxes, menus and dialogs from resources, round seven D2;
  the MLE's, list box's and entry field's own messages, fonts and profiles, round eight T2; combination boxes, spin buttons, sliders, notebooks, containers of text records and the file and font dialogs, round nine T1;
  menu items added and removed, pop-up menus, accelerator tables, value sets, a container's records by index, the clipboard's text, help instances and drag and drop, round thirty-two;
  containers with columns, trees and icons, the clipboard's bitmaps and own formats, fonts and bitmaps, and a drag's rendering, round eighty):
  the clipboard's metafiles, a value set's items other than text, help panels shown by message (`HM_*`) and help tables, lazy drags and `DrgDragFiles`, a target's second request after `DMFL_RENDERRETRY`, a container's sorting, filters and editing, notebooks' minor tabs and status lines, the MLE's import and export;
  safe wrappers over the other generated modules (`sockets` for 32-bit programs, `rexx`, `som`).
- [ ] **A declarative UI layer** (guest-side library code over PM, like `libwps`, ADR-0129; Warpine's own names and API; needs an ADR)
  - [ ] A view tree diffed into real PM windows (`WinCreateWindow`, `WinSetWindowText`, `LM_*`, `WinDestroyWindow`), notifications turned into callbacks that update the state.
  - [ ] A layout engine (stacks, grids, fill) applied with `WinSetMultWindowPos`.
  - [ ] Rust first (macro syntax over `warpine-os2`), then a markup language compiled to C by a Warpine tool, with state from SOM attributes.
- [ ] **Ported software** (licences checked, ADR-0175: GCC and LIBCx adopted, LIBCn but its BSD files with an advertising clause).
  Pinned as regression inputs (2026-12-09:
  `vendor/setup_ported.sh`, LIBCn 0.1.14's tools and DLLs, LIBCx 0.7.5, GCC 9.2.0's `GCC1.DLL`; `ported_libcn_tools_load`):
  all 18 tools run to their end (`emxexp` does its work). What is left:
  - [ ] **Their debug format for `--gdb`** (looked into 2026-12-09):
    bitwiseworks' GCC writes IBM's HLL format (emxomf's `stabshll.c`, GPL-2.0-or-later, converts GCC's stabs to "HLL 3"), and their `*-debuginfo` packages ship it as separate `.dbg` files with `NB04` at both ends (LIBCx 0.7.2's `libcx0.dbg`; none for the pinned LIBCn 0.1.14 or LIBCx 0.7.5).
    `--gdb` reads only Warpine's own ELF/DWARF companions (ADR-0102):
    serving them means an HLL reader that writes a DWARF companion, an own design (ADR first) after emxomf's writer.
  - [ ] LIBCn's `fork` and signals between processes, run end to end with its tools (its `DosFlagProcess` to another process finds the process and is ignored there, ADR-0220; `fork` reads pages with `DosQueryMemState`).

## RIIR: Rewrite It in Rust

Evaluated 2026-12-15.
The host (`src/`) is Rust already; what is left in other languages is mostly guest code, which runs under KVM at ring 3 inside Landlock and seccomp, so a rewrite makes Warpine's own programs sturdier and tests the Rust SDK, but adds nothing to the host's safety.
Warpine's applications are C by ADR-0148:
porting one needs an ADR-0148 addendum first, and `make -C apps` (`we`, `install`, `install-we`) building it with cargo and the custom targets.
Step 1 is done (round eight T1, the addendum of 2026-12-16): FIND, SORT and MORE are Rust, built by `apps/common/rust_tool.mk`.
Step 2 too (round nine T2, the addendum of 2026-12-17): PING, HOST and HOSTNAME, on `warpine_os2::net` at both widths.

- [ ] **`apps/textedit`** (about 1.2k lines):
  the Rust PM wrappers it waited for are there (dialogs and menus from a `.res`, the MLE's messages, fonts, profiles, the clipboard's text, the file dialog); it needs the ADR-0148 addendum first, and would show what the wrappers still lack.
- [ ] **`assets/src/*.py`** (the icon library, the OS/2 icon writer, the packs; about 700 lines), optional:
  as `gen_*`-style binaries they would use one pinned toolchain and could share the icon format's code with `src/gui`; only if the Python dependency becomes a problem.

Kept in their languages:

- The Open Watcom samples: they are the test oracle.
- `sdk/include/`, `somidl`'s C / C++ output, `sdk/os2.mk`: the C API is the product (source-level compatibility).
- `sdk/libc`, `sdk/libcxx` (crt0, `printf` / `strtod` / `dtoa`, `setjmp`, the unwinder, `__cxa_*`):
  a `no_std` Rust replacement would make every C / C++ user build with nightly Rust and `build-std`, and the C++ runtime must keep GCC's and clang's ABI exactly; libc++ is to replace it anyway (ADR-0103 addendum).
- `sdk/wps` (`libwps`, about 11k lines), `sdk/somir`, `apps/wpshell`:
  SOM classes linked by C programs, WE programs and `WPSCLS.DLL`'s users through somidl's C bindings, at both widths and in checked builds; a port needs SOM bindings in Rust, a somidl Rust emitter and a stable C ABI out of Rust first.
  Revisit only then, starting with the `WPSHELL.EXE` process, not the library.
- The shell scripts (`ci/`, `vendor/setup_*.sh`, `fuzz/`): glue for podman, curl and `sha256sum`.
- The test-data scripts in `samples/` (`make_ptr.py`, `make_icons.py`): too small to matter.

## Blockers

Each 🚧 item waits for a permissive public source. ADR-0218 (accepted 2026-12-22) sorted them:
what is given up left this list, with the compatibility lost named in the record, and what Warpine designed itself is built.
Any of them reopens, as an addendum there, if a suitable source appears. Still waiting:

- **Graphics:** DIVE's export list and documentation (lower priority since ADR-0217); 16-bit and Huffman-compressed bitmaps; IBM's `.MET` metafiles (Warpine reads its own).
- **SOM:** IBM's `.ir` files (Warpine reads its own); what `somBuildClass` leaves unused.
- **TCP/IP:** `SIOSTATSO`, `SF_REUSE` and the undescribed exports of TCP/IP 4.0's lists.
- **Exports:** Open32's (PMWINX) list, and the dates of the `unknown` ones.
- **Formats:** `ERRINFO`; `os2rc`'s `ASSOCTABLE` and `FONTDIR`.
- **Behaviour:** `THREADS=`'s lower bound and clamping (IBM's Command Reference gives neither; a GitHub search, 2026-12-08, found nothing more); `PMERR_INVALID_FLAG` from `WinQueryWindowPos` and `WinCreateWindow`'s parameter errors.

## Long-term: Warpine as a Wayland compositor

- [ ] **Linux applications in a Warpine session** (after level 2 of the login session):
  the desktop server as a Wayland compositor (Smithay), Linux windows as surfaces in Warpine's own compositor (ADR-0011) beside OS/2 programs; its own seccomp role and Landlock policy for the larger surface; needs an ADR.

## Long-term: the host

- [ ] **Saving and restoring a running program** (optional, an ADR first; 2026-12-21):
  a VM's state (registers, memory) can be saved and restored, so a program could be closed and brought back where it was; the host resources it holds (files, sockets, windows) make it hard.
  The Shell's desktop is restored already (`session_restore.rs`), running programs are not.
- [ ] **Other hosts' hypervisors** (2026-12-21): the VM sits behind `VmBackend`, so Apple's Hypervisor.framework or FreeBSD's bhyve could serve as backends one day. ARM hosts would need x86 emulation: out of scope.
