# Warpine TODO List

Open work only, highest priority first. Finished work is in the [CHANGELOG](../CHANGELOG.md), the [Developer Guide](developer_guide.md), the [Reference Manual](reference_manual.md) and the [ADRs](adr/README.md); unconfirmed behaviour in [Unverified behaviour](unverified.md). Everything follows the near-clean-room policy (CLAUDE.md). Items marked 🚧 wait on a source: see [Blockers](#blockers).

## Security

- [ ] **Namespaces for packages** (ADR-0169; steps 1, 2 and 4 done and on by default, `WARPINE_NAMESPACES=off` turns them off)
  - [ ] `ci/check_desktop.sh` on X11 and other GPUs (passed on Wayland with PipeWire and NVIDIA, 2026-12-07).
  - [ ] Step 3: the desktop server and the Workplace Shell on the same check.
  - [ ] `ci/check_desktop.sh` sees a blank window only with `CHECK_SHOTS=1` on KDE (`spectacle`, 2026-12-11): a screenshot tool for X11, GNOME and wlroots desktops, and a `wps-desktop` check (the shell's desktop below a program on a real display).
  - [ ] Packages run without namespaces (`WARPINE_NAMESPACES=off`, or where they cannot be made) can still `connect` to any Unix socket they can name (the host's session bus, agents): Landlock does not mediate `connect`, and a seccomp filter cannot read the address. Consider refusing to run a package without namespaces unless asked, or a Landlock ABI that scopes path sockets once one exists.
- [ ] **The desktop server and packages** (ADR-0169 addendum, code review 2026-12-08)
  - [ ] A package run without namespaces is known to the server only by its own `Confine`; a process that opens a second connection without it is not confined there (its link's own checks still apply). Only namespaces close this.
- [ ] **Per-application permissions** (packages' manifests are enforced since ADR-0165 step 6; this item is for programs outside packages and for asking the user)
  - [ ] A manifest per program naming the drives, network and devices it gets, and whether it needs execute protection off (ADR-0131).
  - [ ] Landlock / seccomp narrowed per process from it (ADR-0066, 0111, 0124).
  - [ ] The desktop server asking the user when a program reaches for more.
- [ ] **Host confinement** (Landlock ADR-0111, seccomp ADR-0124; `ci/check_desktop.sh` passed on Wayland with PipeWire and NVIDIA, all five checks, the desktop server compositing on the GPU; the shader cache and `/proc` thread naming stay refused, ADR-0111 addendum)
  - [ ] Run it on X11, native PulseAudio and other GPU drivers, widening the policy where it reports a difference; namespaces only if those leave gaps.
  - [ ] Close the runtime directory's Unix sockets to an escaped process (the user's D-Bus can start an unconfined unit; ADR-0111 addendum 2026-12-03): Landlock socket scoping, a narrower read-write rule, or a seccomp `connect` rule after the display and audio sockets are open.
- [ ] **Fuzzing** (ADR-0112)
  - [ ] Font readers, once Warpine reads guest-supplied fonts (none today).
  - [ ] The `ipf_file` target grows with the INF / HLP reader (ADR-0132).
  - [ ] A libFuzzer target for the whole loader (page loading, DLL dependencies, NE fixups): LX fixup application is fuzzed (`lx_fixup`, `src/loader/lx_fixup.rs`, code review 2026-12-08); the rest still needs Warpine split into a library and a binary (an ADR first). Meanwhile `damaged_modules_load_or_fail_without_a_panic` loads 3000 damaged copies each of a DLL and a program (LX only).
- [ ] **`--gdb`'s TCP port**: a package's process of the same user with `network = "client"` or `"server"` can still reach `--gdb <port>` on 127.0.0.1; `--gdb unix:PATH` (2026-12-09, ADR-0102 addendum) closes that for packages in their namespaces. A confined Warpine cannot look into another process to tell a package's client (Landlock keeps `/proc/<pid>` of processes outside its domain from it), so the port stays as it is; a token is not possible either, as GDB's attach sequence reads registers before any `monitor` command.
- [ ] **Guest ASLR**, opt-in (`WARPINE_ASLR`): a random start of each process's allocator region, when Warpine hosts network servers (ADR-0125's revisit condition).

## SOM / Workplace Shell

The SOM kernel (ADR-0059–0063, 0070–0073, 0122, 0126) is done; the WPS is to be a PM application on it. Sources: the Warp 4 Toolkit's SOM and WPS guides and references, IBM's OS/390 SOMobjects books and the SOMobjects 3.0 Toolkit books (`doc/references/`, never committed; URLs in the README). The object model is SOM (ADR-0127).

- [ ] **A view on another thread when its object is freed, what is left** (round three): `destroy_views` has a libwps view frame (a folder view, a Settings notebook) that `WinDestroyWindow` refuses forget its object and posts it `WM_WRPCLOSEVIEW`, which its own thread handles by destroying it (`wrp_wps_close_view_later`). Until then a folder view's client still holds the folder in `QW_FOLDER`, and a view of a program's own class, which libwps does not subclass, is not reached at all.
- [ ] **Drag items by serial** (ADR-0191 addendum 2026-12-12): a `DRM_OBJECT` item's `ulItemID` is still the object's pointer, checked against the live objects, as Workplace programs read it; an object made at a freed one's address during a drag would pass. A serial would need a field of the item that programs do not read.
- [ ] **Invariants and junk, what is left** (ADR-0191 addendum S6): the checked libwps (`$(OS2_LIBWPS_CHECKED)`) is built for 32-bit programs only: a checked `$(OS2_WE_LIBWPS)` is not built yet. `wpFree` frees an object another thread holds locked (a lock keeps it from going dormant, not from deletion): round three's threads check found a populate listing such an object, which `add_item` now refuses (it lists only live objects), but a caller holding the pointer may still use it after the free.
- [ ] **libwps races left by round three's review**: a populate (`wrp_wps_add_located`) and a `wpMoveObject` of the same abstract object on two threads can list it in two folders (neither updates `folder` and the lists in one critical section); `wrp_wps_add_located` still asks a looked-up object for its folder before listing it, which another thread's `wpFree` may have freed; an orphaned view's client keeps its object in its own words (`QW_FOLDER`, a settings page's) until its frame goes; and `wps_object_test`'s threads check populates each folder once only (`FOI_POPULATEDWITHALL`), so it races mostly moves and frees.
- [ ] **Kernel calls missing**: applying IBM-built classes (their apply-stub protocol is not public).
- [ ] 🚧 **IBM's SOM.DLL ordinals 48+ and control blocks**: Warpine's own ordinals (3072+, ADR-0123) serve programs built from source; IBM-built binaries need IBM's.
  - [ ] IBM's ordinals and the initializer / destructor / assignment control blocks.
  - [ ] Unused by `somBuildClass` (ADR-0073): DirectToSOM classes, migrated methods, `somDynamicSCI` (not in the public documentation), `inheritVars` (the Reference gives no meaning to its bits).
  - [ ] The Interface Repository (ADR-0145): IBM's `.ir` files are not read.
- [ ] **`somidl`**, if needed: OIDL `.csc` input, `TC_<Name>` TypeCode constants for declared types (the kernel has TypeCodes, ADR-0128), DSOM.
- [ ] **Smaller**: C++ SOM objects on the stack and in static storage; `SOMU` classes, IDL metadata.
- [ ] **The Task Bar and LaunchPad, what is left** (ADR-0192): the bar's menus open over it, kept on screen, instead of hanging below it (the guest cannot ask a menu's height before it shows); the LaunchPad's drawers and a drop onto a program's button starting it with the file; a desktop whose icons were placed before the bar came (saved positions) keeps them under it; a program whose first frame is made before the server's `WorkArea` reaches it (right after `Welcome`) places it from the screen's top, under the bar (seen under load).
- [ ] **WPS classes** (ADR-0129: guest code in the SDK's `libwps.a`)
  - [ ] Pop-up menus: the Print item, the Help submenu's Using help and Keys help, every drive in the folder picker.
  - [ ] The folder menu bar: fuller pull-downs (Find, Copy / Move / Delete on the selection, Arrange's choices) and a system-wide menu bar setting.
  - [ ] `WPDataFile`'s own methods.
  - [ ] `WPFolder`'s views: the details columns' owner drawing, comparison and sorting functions, abstract objects between processes (only files cross by their path), one sort per view and `wpQuery/SetFldrSortClass`.
  - [ ] Several threads at once, what is left (ADR-0130 addendum 2026-12-11: the profile's lock, one handle allocator and the lists are done; ADR-0191: lock counts, `wpclsQueryObject`'s find-and-lock and one file's object for two threads at once): the details views' field chains, statics linked at each `wpclsQueryDetailsInfo` (their walk is bounded, not per thread).
  - [ ] The LaunchPad's bar is no `USAGE_OPENVIEW` use item (it closes with its object, but `wpClose` does not close it).
  - [ ] A file's or abstract object is listed as awake (`awake_files`, the handle table) before its state is restored, and freed with `_somFree` if that fails, while another thread may already have found and locked it (code review 2026-12-12): listing it only once initialized needs the second thread to wait for it rather than make its own.
  - [ ] A removable drive's disk on the desktop, with `WPDisk`'s Lock and Eject items, once Warpine has removable drives.
  - [ ] `WPDesktop`'s lockup and archive settings and menu items (its Shut down is in, ADR-0190).
  - [ ] `WPProgram`'s Session and Association pages; the Associations menu page (`*pulHowMatched` 0; the Open as submenu lists matches by type and filter only); `WPProgramFile` associations, its DOS / WIN-OS/2 types.
  - [ ] The other settings pages (Menu, Include, Background, View; the File pages' key phrases and history, `.KEYPHRASES` / `.HISTORY`), the General page's icon editing, page numbers ("Page 1 of 3").
- [ ] **The system message bus's follow-ups** (ADR-0166 and its follow-ups ADR-0167, 0170 and 0171: the steps done are in their addenda)
  - [ ] A package's own `ICONFILE` / `ICONRESOURCE` (ADR-0170 step 2): the Workplace classes read icons through the drives (`WinLoadFileIcon`, `DosOpen`), so the drives must read a file inside a `.WAP`; today only the program-starting calls do (ADR-0170 addendum).
  - [ ] `org.warpine.Settings` signals only colour changes: country and fonts do not change at run time yet; with `WARPINE_DESKTOP=local` each program keeps colours of its own (ADR-0154), so there is no session-wide change to signal.
  - [ ] The user's own choice, in a dialog as "Open as" offers it, of the program that opens a package's file (the package can choose with `QueryOpeners` / `OpenFileWith`, ADR-0167 addendum).
  - [ ] Notifications on the host (ADR-0171): the XDG portal when Warpine runs in a Flatpak.
  - [ ] Notifications' actions and closing for packages: `org.warpine.Shell`'s `Notify` has no actions and returns nothing; it needs a `Notify` with actions returning an id, and `ActionInvoked` / `Closed` signals to the caller only (`wrpsvc.idl`, an addendum first). Programs have them through `WrpShowHostNotificationEx`.
- [ ] **`.WAP` packages, what is left** (ADR-0165, all eight steps built; the addenda say what each step left)
  - [ ] A manifest's `[service-sync]` and `[service-SYNC]` both pass and become two services named `SYNC`: refuse a name met twice after upper-casing (code review 2026-12-12).
  - [ ] The `serial` and `printer` grants, once Warpine has serial ports and printers (`sound` is enforced).
  - [ ] Drags from a package to other programs: the target must read a copy the package can no longer change (today a package's drags count as no drop over other programs' windows, and its messages reach none of them but DDE's).
  - [ ] CMD.EXE's `TYPE` and `COPY`, and the programs it starts by path, inside a package (scripts, REXX routines and `<` input are read through the drives).
  - [ ] Package DLLs for the GDB stub (it takes host files).
  - [ ] A way for the user to allow an unsigned package started by another package (today the started one must be the starter's own ID or signed by a key Warpine already holds, code review 2026-12-06).

## Kernel and processes

- [ ] **Host paths handed out of the drive backend** (ADR-0009 addendum 2026-12-10): everything reads and writes drive files through descriptors opened beneath the root, but a `.WAP` named from outside its package, whose checked host path the child opens again (`program_in_package`: a swap between that check and the child's open is not caught; passing the child the descriptor itself, `/proc/self/fd/N`, needs the package's namespace and Landlock rules to follow it).
- [ ] **Processes** (ADR-0090)
  - [ ] Unchecked writes to a program's output pointers (ADR-0193 rule 6): 45 left in `doscalls.rs`, all into a buffer the call checked first (file reads' characters, `FILESTATUS` fields, find buffers' entries, EA lists), and those of `process.rs`, `npipe_api.rs` and `seh.rs`; the calls that change something before they write (waits, handles, queues, limits) check first, with `guest_output_ok`. The rule's table test (`every_dos_call_with_an_unwritable_output_changes_nothing`) judges the 18 calls that succeed on the mock with zeroed inputs or a recipe (`RECIPES`): more recipes (a handle made first, a file on a mounted drive, a muxwait list) widen it to the calls that need them.
  - [ ] Locks held across a wait on other processes, what is left (ADR-0193 rule 5): the shared semaphores' segment lock is waited for with no `sem_mgr` held but in a mixed muxwait list (a list of shared and private semaphores, `try_mux`'s `with_many`), at most 10 s for a program's call (round three). `thread_slots` stays held across the session directory's `flock`: it is the in-process half of that lock (`flock` does not keep two threads of one descriptor apart), and no other lock is held with it. `threads.table` across `create_vcpu` (a KVM ioctl, short) is left.
  - [ ] Kernel invariants (ADR-0193 rule 8): debug builds check the memory, semaphore, queue, thread, critical-section and file-handle tables after every DOSCALLS and QUECALLS call (`check_kernel_invariants`; the last three by `try_lock`, as their locks are held across waits); checks across two tables (mutex owners against live threads, handle tables against the allocator) are not made, as a thread ending between the two looks would make them fail in a program with several threads. The `session_records` fuzz target covers queue requests, thread-directory records and `/proc` stat lines (round three); the shared semaphore slots (`shared_sem.rs`'s `Slot` codec, tied to its module's types), the `shmem` arena table (`shared_arena.rs`), the `queues` table and the `trees` lines still need pure decoders first (ADR-0112).
  - [ ] An asynchronous `DosExecPgm` child of a program in a window, and the first programs of a CMD.EXE pipeline, still read the host's standard input, not the window's keys (ADR-0014 addendum: only a child waited for gets them).
  - [ ] `DCWA_PROCESSTREE` (ADR-0090 addendum 2026-12-10): the `trees` table's lines are read as written, not checked against the start times they name (the v0.0.34 review's suggestion); and an integration test with a grandchild that outlives its child (`samples/proc_test` checks a napping grandchild only through its parent).
- [ ] **Asynchronous I/O** (ADR-0185): a queue's event semaphore is checked when the queue opens, not again, so a closed one whose number is reused is still posted (a nit). A file request resolves its target when submitted (round three: its number stays reserved until it is done, and a closed file's request fails rather than reading another); a pipe's or socket's request is still looked up when a worker runs it (ADR-0193 rule 1; each needs a resolved form of its own: the pipe end's connection, the socket's descriptor).
- [ ] **Queues between processes** (ADR-0172 addendum)
  - [ ] Package records (ADR-0172 addendum 2026-12-10, part 2) name each package's anchored process to queue owners; a process a package's process starts without namespaces (its starter already confined, so unable to write the guarded directory) has none, and there the namespace and the writer's own check remain.
- [ ] **Signals** (ADR-0035, 0093)
- [ ] **Pipes**: muxwait semaphores as pipe semaphores and a real `NPSS_WAIT` (on hold: the reference names muxwait pipe semaphores without saying what posting one means, and `NPSS_WAIT` needs to know of a thread waiting at the other end, maybe in another process; no public description found).
- [ ] **Profiles**
  - [ ] A writer waiting for another process's profile lock (up to 5 s) holds this process's profile table meanwhile (`holding_write_lock` waits with the drive manager's lock released since ADR-0193 rule 5, but under the table's own), so the process's other profile calls wait too; only Warpine's own writers contend (packages cannot reach `C:\OS2\LOCKS`).
  - [ ] 🚧 Binary OS/2 INI files.
  - [ ] The 1.x program-list calls are stubs (an empty list: 🚧 no public description of the list). Now that `WPProgram` objects exist (stored in the user profile, ADR-0129 addendum), the calls could become a layer over them (needs the profile's records read on the host side).
- [ ] **CONFIG.SYS** (ADR-0032, 0092): 🚧 `THREADS=`'s lower bound and the parsing details (clamping, case, spaces, `REM`): `CMDREF.INF` confirms the maximum 4095 and the default 64, nothing more.
- [ ] **Compatibility chart** (ADR-0033)
  - [ ] Date the `unknown` exports (22 of os2386.lib, 7 elsewhere).
  - [ ] Check the Warp 3 data and dates (SOM 2.0, the VIO / MOU threshold, `VioGlobalReg`).
  - [ ] Chart Open32 (PMWINX), OpenGL, DIVE, MMIO, MCIAPI, LIBUNI (TCPIP32 is served, ADR-0182, and counted through SO32DLL / TCP32DLL).

## Presentation Manager

- [ ] **Fuzzing the rest of PM's parsers** (ADR-0112, ADR-0191 addendum P5): `pm_records` covers window positions, the profile path, font values and start options. These still read their structures from guest memory through the loader, so they need pure decoders over bytes first: DDE names and `DDESTRUCT` (`pm_dde.rs`), `DRAGINFO` / `DRAGITEM` / `DRAGTRANSFER` (`pm_drag.rs`), the font and file dialog structures (`pm_fontdlg.rs`, `pm_stddlg`), slider and value set control data, `WinSetSysColors`' table (`parse_sys_colors` takes words already read but uses the colour table's slots), and container record chains (`SWCNTRL` and a matrix's elements are `pm_structs.rs`'s since round three, fuzzed as `pm_structs`).

**Controls**
- [ ] **Drag and drop** (ADR-0045, 0057, 0068)
  - [ ] 🚧 `DrgQueryFormat`: only its declaration is public (`pmstddlg.h`: `ULONG DrgQueryFormat(PDRAGITEM, PSZ pszAppMech, ULONG cbBuffer, PSZ pBuffer, ULONG ulFMTIndex)`, PMDRAG.107), not what it does.
  - [ ] Lazy drag (ADR-0045 addendum), what is left:
    - over another program's windows (today only the program's own windows are targets: its GUI thread sees only their pointer input; the desktop server would have to feed the source's program the moves and route `DM_*` as for `DrgDrag`, ADR-0057);
    - `CRA_PICKED` drawn (`CN_PICKUP` / `CN_DROPNOTIFY` are done, ADR-0045 addendum 2026-12-09): no public page shows how a picked record looks.
  - [ ] 🚧 `DRG_MINIBITMAP` images: only its value is public (`pmstddlg.h`).
  - [ ] Host drop positions on real displays.
- [ ] **Text Editor** (ADR-0148, 0150): printing.

**Dialogs, menus, message boxes**
- [ ] **Dialogs**: confirm `WinProcessDlg` leaves its dialog to the caller.
- [ ] **Frame controls as windows** (ADR-0142, option B done): painting by a subclassed control (option A, a later ADR).
- [ ] **Message boxes**: `MB_SYSTEMMODAL` over other programs' windows (today only this process's are disabled).
- [ ] **Standard dialogs**
  - [ ] 🚧 `FNTM_COLORCHANGED`: only its parameters are public (`pmstddlg.h`: mp1 the colour, mp2 `codeClr`), not when it is sent.
  - [ ] 🚧 The file dialog's read-only check box (`DID_READ_ONLY`, 269): only its value is public, not what it sets.
  - [ ] The sample's outline emphasis (Warpine draws no outline glyphs).
- [ ] **Help viewer** (ADR-0146 phase 2: the viewer draws a panel's styles, colours and fonts and follows its links)
  - [ ] Links into other libraries by panel number (wipfc crashes on `res=` with `database=`).
  - [ ] The rest of the INF / HLP reader (ADR-0132): the NLS table's DBCS ranges and grammar, the index's synonyms and `:icmd.` entries.
  - [ ] The help window's menus and buttons (Previous, Search, Print).
  - [ ] `HM_TUTORIAL`, `Ddf*`.

**Frames, input, messages**
- [ ] **Frames**
  - [ ] Min / max for dialogs (`WinSetWindowPos` minimizes and maximizes standard frames only: a dialog has no client to tell).
  - [ ] Minimized frames' icons arranged by the user (an Arrange command on the desktop: no public description of where it is offered).
  - [ ] `WinSetActiveWindow` on minimized or disabled frames.
  - [ ] `SWP_ZORDER` in a subclassed `WM_FORMATFRAME`; `QWS_FLAGS`; `WM_MINMAXFRAME` from `WinSetMultWindowPos`.
- [ ] **System and pop-up menus**
  - [ ] The greyed Window list item; Alt+F11.
  - [ ] `WM_TRACKFRAME` / `WM_QUERYTRACKINFO` for subclassed frames (ADR-0089 phase 2), the pointer taking over keyboard tracking, `WinTrackRect` on the desktop.
  - [ ] A cascade's items changed in its `WM_INITMENU` showing at once (they show from the next opening).
- [ ] **Input**
  - [ ] The horizontal wheel.
  - [ ] `WM_HITTEST` for frame-chrome clicks: designed in ADR-0058's addendum of 2026-12-11 (Proposed; only subclassed frames wait, the press queued as `InputEvent::Chrome`, the answer within 1 s), not built yet.
- [ ] **Call chains and destroyed windows, what is left** (ADR-0191 addendum): the chains that only act on their window (`ContainerSort`, `ContainerFilter`, `DialogMnemonic`, `MleOverflow`, `HelpAfterHooks`) end with 0 through one check in `finish_chain` when it is gone (`ChainThen::acting_window`); `StdDialog`, `DropFileError`, `HitTest` and `ModalLoop` let go of something or route an event, and still look their window up again in their own helpers.
- [ ] **A check and its action under one lock, what is left** (ADR-0191 rule 2; `checked_hwnd` hands back the guard it checked under): round three moved the 15 callers whose action took the window manager on the next line to `checked_hwnd`, `WinSetFocus` checks the window under the lock the focus changes under (`set_focus_sending`), and `create_ps` makes no PS for a window that is gone. Left: the GPI calls that check `ps_map` and then call `ps_target`, `cnr_alloc`'s fit, arena and carve steps, and the other `pm_check_hwnd` callers (about 85) whose action goes through helpers that take the window manager again.
- [ ] **PM errors**
  - [ ] The PMWIN error table (round three) accepts any `PMERR_*`: a call that fails first on a NULL argument passes without checking its handle. Each handle type's own code (`PMERR_INVALID_HWND`, `PMERR_INV_HPS`, `PMERR_INVALID_HMQ` …) is to be expected, with the calls that check another argument first listed with their reason.
  - [ ] Failing paths that return 0 without setting an error (ADR-0191, code review 2026-12-12): `WinSendMsg`, `WinDispatchMsg`, `WinDefWindowProc`, `WinDefDlgProc` and `WinSendDlgItemMsg` when a WE program's parameter past 32 bits is no pointer, and `WinBroadcastMsg` with one.
  - [ ] 🚧 `PMERR_INVALID_FLAG` from `WinQueryWindowPos` and `WinCreateWindow`'s parameter errors: the PM Reference lists the error for both but names no parameter.
  - [ ] 🚧 `PMERR_CANNOT_SET_FOCUS`: its value is not settled (Open Watcom's `pmerr.h` gives 0x1037 to `PMERR_WIN_DEBUGMSG`, a Toolkit copy to `PMERR_CANNOT_SET_FOCUS`), nor when `WinSetFocus` fails with it.
- [ ] **Hooks**
  - [ ] `MSGF_TRACK`'s held message (`track_held`, by thread) is not dropped when the thread ends or its window is destroyed, so a reused thread id could replay a stale message (code review 2026-12-12).
  - [ ] `HK_JOURNALPLAYBACK` and the other hook types (stored, never called); hooks across processes (`HK_JOURNALRECORD` is called, within the process).
  - [ ] `WinSetMsgInterest` and `WinSetClassMsgInterest`: the PM Reference makes them work only while a message-control hook (`HK_MSGCONTROL`) is set, which Warpine stores and never calls, so they come with that hook type.
  - [ ] `BMSG_FRAMEONLY` reaching the client with the frame's handle.
- [ ] **Windows and colours**
  - [ ] The session's system colours saved between sessions (with the configuration program; ADR-0154).
  - [ ] Direct messages to subclassed controls passing their subclass.
  - [ ] `WM_SETFOCUS` sent to another thread's windows (`WinSetFocus` sends it to the calling thread's, posts it to others'), and sent by focus changes Warpine makes itself (clicks, dialogs, Tab), which still post it.
  - [ ] Dialogs under a client placed frame-relative.
- [ ] **Presentation parameters**
  - [ ] Title and menu bars, and pop-up menus' rows, growing with a larger `PP_FONTNAMESIZE` (their fonts are fitted to the bars' and rows' heights).
  - [ ] A circular slider's `PP_BORDERLIGHTCOLOR` / `PP_BORDERDARKCOLOR` and disabled light / dark borders: the PM Guide's table names them but not which part of the dial they edge.
  - [ ] `WM_PRESPARAMCHANGED` sent (not posted) to other threads' windows.
  - [ ] `SS_ICON` / `SS_BITMAP` from the dialog's module; locking one window.
  - [ ] 🚧 `DB_RAISED` / `DB_DEPRESSED`: only an unofficial source names them (Rick Papo's *Undocumented Features of OS/2*, OS2World/DEV-SAMPLES-CPI-UnDoc: 0x0400 raised, 0x0800 sunken, "not official"), not how they draw.
- [ ] **Applications, switch list**
  - [ ] `WinStartApp`'s `pszIcon`; `SAF_STARTCHILDAPP` children ending with the parent.
  - [ ] `WinSwitchToProgram` restoring minimized frames; titles following `WinSetWindowText`.
  - [ ] 🚧 `WinSwitchProgramRegister`: only its trace points (Redbook SG24-4640, PMSHAPI: `pfnwp`, `hmq`, `hwnd`) and ordinals (`bseord.h`: 16-bit 70, 32-bit 156) are public, not what it does.
  - [ ] Real `.MSG` files; a real Window List window.
  - [ ] A thread's end flushes no switch-list notes: they go with the next API call of any thread of the process (`send_switch_notes`), and the server forgets a client's entries when it leaves.
- [ ] **Desktop server** (ADR-0052–0057)
  - [ ] Text-mode programs keep their own window.
  - [ ] Composited on the CPU (presented with vsync on a real display).
  - [ ] A program that stops reading its input stalls the others for 5 s once a button, key or text went to it (ADR-0160).
  - [ ] Pointers over 128 × 128 show as the arrow.
  - [ ] The clipboard between programs is asynchronous (the race ADR-0108 fixed for activation).

**Graphics**
- [ ] **GPI**
  - [ ] `GpiSetPatternSet`; `GpiCreateLogColorTable(LCOLF_PALETTE)` and palettes realized on a palette display (Warpine's surfaces are true colour, `pm_palette.rs`).
  - [ ] 16-bit and `BCA_HUFFMAN1D` bitmaps, compressed `GpiQueryBitmapBits`.
  - [ ] 🚧 Elliptic, rounded and polygon regions (`GpiCreateEllipticRegion`, `GpiCreateRoundRectRegion`, `GpiCreatePolygonRegion`, PMGPI 662 / 661 / 663): only their declarations are public; EDM/2 lists them as not documented (S13).
  - [ ] Segments.
  - [ ] A cheaper wide brush in region scan conversion (row runs): `MAX_RASTER_STEPS` bounds the time of a wide brush along long edges (about 64 M span pushes), but does not make it small (code review 2026-12-08).
  - [ ] 🚧 `GpiTabbedCharStringAt` (PMGPI 659) and `GpiQueryTabbedTextExtent`: only their declarations are public (Open Watcom's `pmgpi.h`); EDM/2 lists them as not documented (doc/compat/SOURCES.md S13).
  - [ ] Char-box width scaling; outline text in paths and areas; GPOS pair kerning.
  - [ ] Transforms for geometric line widths, glyphs, the char box and blits.
  - [ ] Per-primitive colour and mix; window origins for child-window PSs.
- [ ] **Printing**: printer and metafile DCs (only `OD_MEMORY` / `OD_INFO` now), a real spooler (PostScript / PDF).
- [ ] 🚧 **DIVE**: framebuffer blitting onto the per-window surfaces, with DART audio.
- [ ] 🚧 **OpenGL / PGL**: GL 1.x forwarded to the host's compatibility profile; PGL contexts and swaps, guest pointers in array and pixel calls, an offscreen framebuffer as the window's texture.

**Rendering** (measure with `RUST_LOG=warpine::gui=debug` and `samples/pm_bench`)
- [ ] **Smoothness** (ADR-0052 addendum; `ci/measure_smoothness.sh`; HiDPI: ADR-0159)
  - [ ] A debug build scrolls an MLE by the wheel at 16-ms frames at the median but 24 ms at the 95th percentile, missing 7 refreshes in 5 s (real display, 2026-12-05; ADR-0161 addendum; a release build keeps up).
  - [ ] A shared glyph atlas, if profiling asks for it.
- [ ] **The desktop server's GPU path on other drivers** (ADR-0161; measured on the developer's Wayland / OpenGL desktop, ADR-0161 addendum)
  - [ ] `ci/measure_smoothness.sh` on other GPU drivers and X11.
  - [ ] The input-to-present outliers (227–490 ms, likely each scenario's start).

## Desktop integration

Features for people using Warpine day to day. Each PM program keeps drawing on Warpine's own desktop (ADR-0011); one host window per PM window is not planned.

- [ ] **HiDPI** (ADR-0159: OS/2 pels as density-independent pels drawn at the display's scale, `WARPINE_SCALE`, and a text scale for the system font, `WARPINE_TEXT_SCALE`; fractional scales with snapped lines, one per session; steps 1–4, 6 and 7 done and step 5 in part, 2026-12-09)
  - [ ] Step 5, icons, pointers and bitmaps at the scale: the system icons are drawn from 64-pel renders wherever they are drawn whole, by `SPTR_*` or through a handle (message boxes, `SS_SYSICON` statics, `WinDrawPointer`, icon buttons, containers, value sets, the chrome; 2026-12-09, ADR-0159 addenda). The icon library's icons (`WrpLoadIcon`, packages' icons) are rendered from their SVG sources at the scale, any size (ADR-0177), and the system icons' mini forms take their 64-pel renders (ADR-0164 addendum). Left: programs' own icons (no larger picture exists for them), `WinDrawPointer`'s `DP_MINI`, and the host pointer at the scale (SDL's alternate cursor images, `SDL_AddSurfaceAlternateImage`, are not in the safe `sdl3` API, and need a real display to check).
  - [ ] More drawing at the scale: a blit's source at a fractional scale, a stretched one and a memory bitmap's are their pels enlarged (raster operations themselves are applied to the host pixels, ADR-0159 addendum).

**Input methods** (the host's fcitx5 / IBus through SDL3: committed text already reaches `WM_CHAR` in each program's codepage, DBCS ones included, and the caret's area goes to `SDL_SetTextInputArea`)
- [ ] **Inline preedit**: draw the text being composed (SDL's `TextEditing`, ignored today) at the caret, underlined with the input method's cursor, in entry fields, MLEs, combo boxes and VIO windows, through the desktop server too; a GUI-script test simulating composition.
- [ ] **Per-control switching**: the input method on in text controls, off in password fields, other controls and programs reading raw keys (start and stop on focus changes).
- [ ] **Candidate placement everywhere**: VIO windows, the out-of-process desktop server, scrolled controls, HiDPI, several monitors.
- [ ] 🚧 **An input method API for programs**: query and switch the input mode, as OS/2's DBCS editions offered; public documentation first, otherwise Warpine's own calls in `WARPINE.DLL` (an ADR).
- [ ] **Input methods as OS/2 programs** (optional, after the above): a framework for guest-side input method engines.

**Host and session**
- [ ] **Launching from the host**
  - [ ] A MIME type for LX executables, so the file manager starts them; optionally a `binfmt_misc` registration.
  - [ ] `.desktop` menu entries with the program's icon taken from its LX resources.
- [ ] **A configuration program**: a PM program for drive mappings, codepage and country, theme, sound, the desktop window size and per-application permissions, in place of environment variables and text files; needs an ADR for where the settings live.
- [ ] **Host drag and drop and portals** (ADR-0066; notifications reach the host's desktop through its notification service since ADR-0171)
  - [ ] Host files dropped onto PM programs and the desktop.
  - [ ] Host documents and URLs opened through XDG desktop portals, with the user's consent.
- [ ] **Host fonts**: fontconfig's fonts offered to PM programs, read-only through the sandbox policy (ADR-0012, 0111, 0119).
- [ ] **Translations**: Warpine's own text (system menus, CMD messages, standard dialogs, error boxes) in other languages, following the country setting.
- [ ] **Accessibility**
  - [ ] An AT-SPI bridge so screen readers read PM controls.
  - [ ] A high-contrast theme.
  - [ ] Checked keyboard navigation in every control.
- [ ] **Installing software**: WarpIN archives (`.wpi`; licence first) and a simple install from a ZIP archive.
- [ ] **Session restore**: reopening the last session's programs where their windows were (extends PMWP's window positions).
- [ ] **A Warpine login session, level 1**: the PM desktop full screen (only VIO has `WARPINE_VIO=fullscreen` today) under the kiosk compositor cage, started from a `wayland-sessions/warpine.desktop` entry and a start script, so the login screen offers "Warpine"; cage keeps the display, input and seat, so the sandbox stays as it is.
- [ ] **A Warpine login session, level 2** (first step done: one session directory per login, ADR-0163)
  - [ ] The Workplace Shell as the session's shell, what is left (ADR-0190: its desktop as the screen's background, started with the session by `WPSHELL.SVC`, its Shut down; it ends with the session's desktop, `the_shell_and_its_programs_end_with_the_session_s_desktop`): the desktop view is not resized with the session's desktop.
  - [ ] Log out, restart and shut down through logind; a screen lock.
  - [ ] Display, audio and network settings in the configuration program.
  - [ ] A desktop server that restarts and recovers instead of ending the session.

## Console and multimedia

- [ ] **CMD.EXE** (ADR-0075–0080, 0082)
  - [ ] START's sessions on the shared desktop.
  - [ ] `XCOPY /P`, `/T` and `/O`.
  - [ ] `2>&1` into a pipe (programs' standard error goes to the shell's while the output feeds the next command), and the shell's own messages on standard error rather than with the output.
  - [ ] Further OS/2 commands, case by case.
  - [ ] MORE.EXE: keys other than "next screenful" (one line, quit), and a test of it going on after a key — in a VIO window (stdout a terminal) a program's standard input redirected from a host file (`warpine more.exe < file`) does not reach it as handle 0, and headless the keyboard and the input are one stream.
- [ ] **TCP/IP** (Warpine's ordinals, ADR-0123)
  - [ ] The resolver: `_res` state and options, `res_mkquery`'s other ops, `dn_find`, `dn_comp` compression, `gethostbyname` through `%ETC%\RESOLV2`'s servers (today only the `res_*` calls use them).
  - [ ] `rexec` (TCP32DLL 45): a remote command with the user's password sent in the clear; needs a security decision first.
  - [ ] SOCKS: `Raccept`, `Rbind`, `Rconnect`, `Rlisten`, `Rgetsockname`, `Rgethostbyname`.
  - [ ] TCPIP32 (ADR-0182; served since 2026-12-10), its step 3: `gethostbyname2`, `herror` / `hstrerror`, `socketpair` (a local pair), BIND 4.9's `inet_neta` / `inet_net_ntop` / `inet_net_pton` / `inet_nsap_*`, `sock_strerror`, `accept_and_recv`, `send_file`, `os2_ioctl`.
  - [ ] 🚧 The other exports of TCP/IP 4.0's lists (ADR-0173) that the TCP/IP Programming Reference does not describe: `soabort`, `getinetversion`, `gethostbyname_r` / `gethostbyaddr_r` / `getservbyname_r`; and the `h_errno` / `_res` data exports.
- [ ] **KBD**
  - [ ] The other layouts of the Command Reference's table (ADR-0139).
  - [ ] Dead keys: the Control Program Reference's `KBD_SETTRANSTABLE` ([cp2/1315](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2/1315_L3H_KBD_SETTRANSTABLE50h.html)) describes them (AccentKey `0Bh`, the `AccentTbl`, the next key's mapping or the `NonAccent` character followed by it) and lists the layout and subcountry IDs (FR 120 / 189, UK 166 / 168, IT 141 / 142 …).
  - [ ] 🚧 The alternate subcountries' key tables (FR 120, UK 168, IT 142): no public table.
  - [ ] Reading `KbdSetCustXt`'s table (its format, the Set Code Page IOCTL's, has no public description at hand).
- [ ] **VIO**
  - [ ] Fonts of other cell sizes (`VioGetFont` / `VioSetFont` take 8 × 16 only; another free font with native sizes, ADR-0012 addenda).
  - [ ] Printing the screen (PrtSc, Ctrl+PrtSc), once there is a spooler.
  - [ ] Several VIO sessions on one desktop.
  - [ ] Advanced VIO (`VioCreatePS`, `VioAssociate`).
- [ ] **DBCS code pages**
  - [ ] IBM's own tables for 942 / 943 / 1381 / 1386 (now decoded as Shift-JIS and GBK) and for CP950's user-defined areas (Windows' EUDC layout now), where a public table becomes available.
  - [ ] 944 (IBM Korean) and 948 (IBM Traditional Chinese), which have no relative Warpine decodes.
  - [ ] Cell sizes other than 8 × 16 for DBCS (a font with native sizes, checked for coverage as Unifont is, ADR-0012 addendum).
- [ ] **Audio**
  - [ ] A channel's level changed while a sound plays (its balance follows at the next play).
  - [ ] Sound in headless runs.
  - [ ] `MCI_RECORD` from SDL3.
  - [ ] MIDI (deferred).

## Application compatibility

- [ ] **REXX** (ADR-0081, 0083–0085)
  - [ ] The macro space (stubs), tokenized images.
  - [ ] `RXFNC` / `RXCMD` / `RXMSQ` / `RXTRC` exits; 16-bit entry points.
  - [ ] System-wide queues and registrations; `RxFuncAdd` of DLL packages.
  - [ ] rxSock's later functions (`SockSelect`, the socket options, `SockIoctl`, `SockSendTo` / `SockRecvFrom`; their documentation is not at hand, ADR-0153).
  - [ ] REXXUTIL's `SysSaveObject` (with `WinSaveObject`) and `SysSetIcon`, `SysWaitNamedPipe`, `SysGetMessage`, `SysGetKey` under RexxStart.
  - [ ] `TRACE ?`; a separate error output.

## WE (Warpine Executable), a 64-bit platform with an OS/2-style API

A platform for new native programs (Warpine's own apps first), never called a 64-bit OS/2: the LX layout carried to 64-bit as PE32+ carries PE (ADR-0179), long mode at ring 3 with memory below 4 GB first (ADR-0180), the System V AMD64 psABI with LP64 (ADR-0109 and its addendum).

The first milestone is reached (2026-12-10): `samples/we_hello` from GCC and clang and `samples/rust_we_hello` from Rust run in long mode, with integration tests (ADR-0180 addendum).

- [ ] **Then**
  - [ ] The 64-bit layouts of the structures that hold pointers, so their calls take more than NULL: `EAOP2`, `FILELOCKL`, `PRFPROFILE`, `LISTIO` / `LISTIOL` are converted (ADR-0180 addendum, part 11); `PROGDETAILS` / `PROGTITLE` (part 15); left: the help, font and file dialogs' and drag structures (with PM for WE) (`DosFindFirst`'s EA level: part 16; the bus calls' `any`: ADR-0189).
  - [ ] PM for WE past stage 1 (ADR-0188): `MPARAM`s past 32 bits through call chains (another thread's window, hooks, broadcasts) and to other programs (the desktop protocol at 64 bits; within the program they go whole, addendum 2); the structures messages point to that Warpine builds as 32-bit words with pointers in them (control notifications such as the containers' `CNRDRAWITEMINFO` / `CNREDITDATA` / `CNRDRAGINFO`, the containers' records); the PM calls whose structures hold pointers (`WNDPARAMS`, `HELPINIT`, `FILEDLG` / `FONTDLG`, `DRAGINFO`, `DEVOPENSTRUC` …, NULL only; `CLASSINFO` is converted, and `MENUITEM`, `OWNERITEM`, `SWCNTRL`, `FRAMECDATA` are laid out alike: ADR-0188 addendum); hooks and other callback types; the Rust crates' PM.
  - [ ] Memory above 4 GB: built through a window onto a 2 GB pool below 4 GB (ADR-0187, `DosAllocMem(OBJ_ANY)`); left: guest-physical memory past 4 GB, a larger pool or memory past the window (`u64` guest-physical addresses in the host) (`--gdb` reaches the window: ADR-0187 addendum).
  - [ ] From the code review of 2026-12-12 (Low): an owner-draw or `WM_FORMATFRAME` call into a WE program builds its block and frame up to about 1300 bytes below RSP, past the 1056 `frame_fits` checks at the thunk (`MAX_HOST_FRAME_BYTES`; the writes are refused, not escaped); `INOUT_PLACES` writes each lowered pointer back before checking the next, so a failing call leaves a pool address in the program's place; `DosFindFirst`'s `EAOP2.fpGEA2List` from a WE program is narrowed with `u32::try_from` instead of `we_lower`, refusing a list above 4 GB.
  - [ ] SOM in WE programs past ADR-0189 (built: the kernel's structures at the pointer's width, the calls, `va_list`s, TypeCodes, the bus's `any`, `$(OS2_WE_LIBWPS)` / `$(OS2_WE_LIBSOMIR)`): class libraries as WE DLLs (WE programs load no DLLs, so `SOMLoadModule` finds none); the Workplace Shell's views in a WE program (containers' records, `DRAGINFO`, `HELPINIT`, with PM above); `somCheckArgs`, `somConstructClass` and the metrics calls, which the SDK never declared.

## Development toolchain

Open Watcom stays the ABI baseline; a modern toolchain enters only through stable formats (i386 ELF in, LX out, `lx-link` the bridge).

- [ ] **C SDK** (ADR-0095–0100)
  - [ ] 🚧 `os2rc`: `ASSOCTABLE` and `FONTDIR` (ADR-0099 addendum 2026-12-11): Open Watcom's `wrc` has no OS/2 grammar for them, so there is no oracle for their binary layout, and no public document describes it.
  - [ ] `printf`'s `%a` (hexadecimal floating point): it prints nothing for it yet.
- [ ] **CI and C++** (ADR-0101–0110)
  - [ ] C++ exceptions through Warpine's callbacks (ADR-0103: the unwinder ends at a window procedure's return; looked into 2026-12-09, needs an ADR first). What it takes:
    - the SDK's unwinder (`sdk/libcxx/unwind.c`) stepping from a frame returning to `CALLBACK_RET_TRAP` into the frame that called the API, as it steps through `XCPT_RET_TRAP` into a trapping context: Warpine would keep, for each callback it starts, the calling frame's ESP, EIP and callee-saved registers where the unwinder can read them (in the thread's TIB area, a chain like the exception handlers');
    - Warpine dropping the call chain the exception leaves, and undoing what that API had half done (a `WinDispatchMsg` or `WinSendMsg` in progress, a hook's state), the way `longjmp` out of a callback is handled now (ADR-0110), checked API by API;
    - a sample throwing from a window procedure, a hook and a `WinSendMsg` reply, caught by the caller of `WinDispatchMsg`.
  - [ ] clang ignores `-fnon-call-exceptions` (ADR-0110), so its code has no cleanups for an instruction that traps; nothing Warpine can change: the SDK documents the workaround (the trapping call through a pointer, as `cxx_test` does).
  - [ ] A C++ standard library: LLVM's libc++, pinned and configured for the C runtime (ADR-0103 addendum 2026-12-11, Proposed). libc++ 19.1.7 is pinned (`vendor/setup_libcxx.sh`) and the C parts its headers include are there (C99's math whole, 2026-12-11); next: its `__config_site` for the SDK (`LIBCXX_CXX_ABI=none`, which has libc++ define `new` / `delete` and the exception classes beside this runtime's `__cxa_*`, the likely fit), its header-only parts built against the SDK, then its compiled parts and a `cxx_test` mode.
- [ ] **Rust as a first-class SDK language** (the raw bindings are generated from `os2.h` for both widths, PM included, ADR-0015 addendum 2026-12-11): safe wrappers in `warpine-os2` beyond files, memory, threads, VIO, KBD, sockets and the `pm` module (windows, controls by `WinCreateWindow`, messages, a message box, GPI lines and boxes): dialogs from resources (a Rust program's `.res` given to `lx-link`), menus, the controls' own messages, fonts and text, profiles; bindings for the headers outside `os2.h` (32-bit programs' sockets, REXX, SOM).
- [ ] **A declarative UI layer** (guest-side library code over PM, like `libwps`, ADR-0129; Warpine's own names and API; needs an ADR)
  - [ ] A view tree diffed into real PM windows (`WinCreateWindow`, `WinSetWindowText`, `LM_*`, `WinDestroyWindow`), notifications turned into callbacks that update the state.
  - [ ] A layout engine (stacks, grids, fill) applied with `WinSetMultWindowPos`.
  - [ ] Rust first (macro syntax over `warpine-os2`), then a markup language compiled to C by a Warpine tool, with state from SOM attributes.
- [ ] **Ported software** (licences checked, ADR-0175: GCC and LIBCx adopted, LIBCn but its BSD files with an advertising clause). Pinned as regression inputs (2026-12-09: `vendor/setup_ported.sh`, LIBCn 0.1.14's tools and DLLs, LIBCx 0.7.5, GCC 9.2.0's `GCC1.DLL`; `ported_libcn_tools_load`): all 18 tools run to their end (`emxexp` does its work). What is left:
  - [ ] **Their debug format for `--gdb`** (looked into 2026-12-09): bitwiseworks' GCC writes IBM's HLL format (emxomf's `stabshll.c`, GPL-2.0-or-later, converts GCC's stabs to "HLL 3"), and their `*-debuginfo` packages ship it as separate `.dbg` files with `NB04` at both ends (LIBCx 0.7.2's `libcx0.dbg`; none for the pinned LIBCn 0.1.14 or LIBCx 0.7.5). `--gdb` reads only Warpine's own ELF/DWARF companions (ADR-0102): serving them means an HLL reader that writes a DWARF companion, an own design (ADR first) after emxomf's writer.
  - [ ] LIBCn's `fork` and signals between processes, run end to end with its tools (its `DosFlagProcess` to another process is served since 2026-12-11, `ne_dos_test`'s "flagged" child; `fork` reads pages with `DosQueryMemState`).
  - [ ] 🚧 `DosSysCtl` (DOSCALLS 876; LIBCn asks it whether it is being debugged): no public description.

## Blockers

Each waits on a permissive public source; where none turns up and the original cannot be rebuilt, a design of Warpine's own may close it, agreed first and recorded in an ADR naming the compatibility given up. Most valuable: the SOM ordinals, then the DIVE / PGL export lists (the IPF format has a route now, ADR-0132).

- **Unpublished formats**: binary OS/2 INI, `ERRINFO`.
- **Missing export lists**: DIVE, OpenGL / PGL, dates of `unknown` exports, SOM.DLL 48+ (and with them IBM-built SOM classes, Stage B2/B3, and WPS compatibility).
- **Undocumented behaviour**: `DB_RAISED` / `DB_DEPRESSED` (only an unofficial source); `THREADS=`'s lower bound and clamping (IBM's Command Reference gives neither; a GitHub search, 2026-12-08, found nothing more); `WinQueryWindowPos` / `WinCreateWindow` errors.

## Long-term: Warpine as a Wayland compositor

- [ ] **Linux applications in a Warpine session** (after level 2 of the login session): the desktop server as a Wayland compositor (Smithay), Linux windows as surfaces in Warpine's own compositor (ADR-0011) beside OS/2 programs; its own seccomp role and Landlock policy for the larger surface; needs an ADR.
