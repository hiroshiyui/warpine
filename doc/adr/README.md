# Architecture Decision Records

Why Warpine is built the way it is. Each record states one decision, its context and its consequences, in the format of Michael Nygard's "Documenting Architecture Decisions" (ADR-0001).

To add one: copy the layout of an existing record, take the next number, and add it to this list.
The list holds each record's title and status only; what was decided is in the record (`grep -l WORD doc/adr/*.md` finds one).
A changed decision gets a new record that supersedes the old one; the old record is kept.

| ADR | Decision | Status | Date |
|---|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted | 2026-11-18 |
| [0002](0002-gpl-3-only.md) | License Warpine under GPL-3.0-only | Superseded by 0074 | 2026-03-12 |
| [0003](0003-kvm-native-execution.md) | Run OS/2 code natively on KVM | Accepted | 2026-03-12 |
| [0004](0004-near-clean-room-policy.md) | Implement OS/2 from public documentation only (near-clean-room) | Accepted | 2026-03-18 |
| [0005](0005-api-thunks-and-module-slots.md) | Dispatch API calls through INT 3 thunks with one ordinal slot per built-in module | Accepted | 2026-03-14 |
| [0006](0006-ordinal-sources-of-truth.md) | Use the Open Watcom import library and toolkit headers as the sources of ordinals and constants | Accepted | 2026-03-14 |
| [0007](0007-threads-on-vcpus.md) | Run each OS/2 thread on its own host thread and KVM vCPU | Accepted | 2026-03-12 |
| [0008](0008-unicode-inside.md) | Keep text as Unicode inside Warpine and convert at the codepage boundary | Accepted | 2026-03-17 |
| [0009](0009-drives-on-host-directories.md) | Map OS/2 drives to host directories, with C: in the user's data directory | Accepted | 2026-03-14 |
| [0010](0010-sdl3-safe-only.md) | Use SDL3 through the safe sdl3-rs API only | Accepted | 2026-11-16 |
| [0011](0011-own-desktop-compositor.md) | Draw the PM desktop in one host window with Warpine's own compositor | Accepted | 2026-04-02 |
| [0012](0012-fonts-plex-and-unifont.md) | Draw PM text with IBM Plex and text mode with GNU Unifont | Accepted | 2026-11-15 |
| [0013](0013-vio-in-pm-window.md) | Run text-mode (VIO) programs in a PM window by default | Accepted; full screen superseded by 0221 | 2026-11-17 |
| [0014](0014-builtin-cmd.md) | Provide CMD.EXE as a built-in Rust shell | Accepted | 2026-04-01 |
| [0015](0015-rust-guest-toolchain.md) | Build Rust guest programs with Warpine's own ELF-to-LX linker | Accepted | 2026-04-01 |
| [0016](0016-locale-from-host.md) | Take the country and codepage from the host locale | Accepted | 2026-11-17 |
| [0017](0017-profile-text-format.md) | Store OS/2 profiles (INI files) in Warpine's own text format | Accepted | 2026-11-18 |
| [0018](0018-testing-oracle-and-goldens.md) | Test against Open Watcom sample programs and golden screen signatures | Accepted | 2026-11-15 |
| [0019](0019-quality-gates.md) | Gate every commit on tests and lint-free code with a pinned toolchain | Accepted | 2026-03-31 |
| [0020](0020-one-process-per-host-process.md) | Run each OS/2 process as its own host process | Accepted | 2026-03-13 |
| [0021](0021-generated-architecture-diagram.md) | Generate the architecture diagram from a checked layer map | Accepted | 2026-11-18 |
| [0022](0022-named-pipes-and-inherited-handles.md) | Carry named pipes and inherited handles over host sockets and the host exec | Accepted | 2026-11-18 |
| [0023](0023-vcpu-kick.md) | Kick vCPUs out of guest code with `immediate_exit` and a real-time signal | Accepted | 2026-11-18 |
| [0024](0024-regions-and-clipping.md) | Represent regions as y-bands of x spans and clip by saving and restoring pels | Accepted | 2026-11-18 |
| [0025](0025-owner-draw-and-combo-lists.md) | Run owner-draw calls before the API returns, and drop combination-box lists inside the parent | Accepted | 2026-11-18 |
| [0026](0026-call-chains-and-process-hooks.md) | Run hooks and broadcast sends as call chains that may re-run the API, and scope system hooks to the process | Accepted | 2026-11-18 |
| [0027](0027-gpi-transforms-per-primitive.md) | Apply GPI transforms to each primitive when it is called, with an identity fast path | Accepted | 2026-11-18 |
| [0028](0028-process-nesting-limit.md) | Limit how deeply Warpine processes start one another and how many children each keeps | Accepted | 2026-11-18 |
| [0029](0029-standard-dialogs-and-print-modules.md) | Build the standard file and font dialogs in memory, and give PMCTLS and PMSPL module slots | Accepted | 2026-11-18 |
| [0030](0030-process-local-shell-services.md) | Keep the switch list, atom tables and DDE within one Warpine process | Superseded by ADR-0056 | 2026-11-18 |
| [0031](0031-capped-test-runs.md) | Run the commit checks inside a capped systemd scope | Accepted | 2026-11-18 |
| [0032](0032-session-thread-limit.md) | Enforce CONFIG.SYS THREADS= across a session with per-process records in a private directory | Accepted | 2026-11-18 |
| [0033](0033-generated-compatibility-chart.md) | Generate the API compatibility chart from Warpine's source and a dated, cited API table | Accepted | 2026-11-18 |
| [0034](0034-ending-a-process-from-outside.md) | End a process from outside with KILLPROC, its exit list and a grace period | Accepted | 2026-11-18 |
| [0035](0035-interrupting-blocking-calls.md) | Interrupt blocking calls through a per-thread call marker and one semaphore wake-up path | Accepted | 2026-11-18 |
| [0036](0036-session-unique-process-ids.md) | Give every process a session-unique id chosen by its parent; follow the documented entry ABI | Accepted | 2026-11-18 |
| [0037](0037-pipe-semaphores-and-session-directory-hygiene.md) | Post pipe semaphores from per-end watcher threads, and sweep stale session directories by liveness | Accepted | 2026-11-18 |
| [0038](0038-client-origin-and-dialog-notifications.md) | Draw client windows at their place in the frame surface; send dialog notifications through call chains | Accepted | 2026-11-18 |
| [0039](0039-session-clock-and-64-bit-time.md) | Keep a per-process session clock for DosSetDateTime; add 64-bit time calls in WARPINE.DLL | Accepted | 2026-11-18 |
| [0040](0040-reserved-tiles-for-info-segments.md) | Keep the 16-bit information segments in reserved tiles, refreshed by a host thread | Accepted | 2026-11-18 |
| [0041](0041-socket-select-fd-set.md) | Read select()'s fd_set as OS/2 TCP/IP's count-and-array layout; wait with poll(2) | Accepted | 2026-11-18 |
| [0042](0042-embedded-dialogs.md) | Embed a dialog whose parent is a window into that window | Accepted | 2026-11-18 |
| [0043](0043-container-record-memory.md) | Keep container records in guest memory, carved from per-container arenas | Accepted | 2026-11-18 |
| [0044](0044-container-sort-call-chains.md) | Run a container sort as a resumable merge sort, one comparison per call chain | Accepted | 2026-11-18 |
| [0045](0045-drag-and-drop-within-a-process.md) | Drag and drop within a process: a GUI-fed drag channel and DM_* messages as call chains | Accepted; extended by 0057 | 2026-11-18 |
| [0046](0046-container-icon-view-filter-and-editing.md) | Container icon view, filtering and direct editing: one filter chain, edits written back through the owner's buffer | Accepted | 2026-11-18 |
| [0047](0047-light-hinting-with-skrifa.md) | Light hinting of Latin text with skrifa, and a contrast curve | Accepted | 2026-11-18 |
| [0048](0048-builtin-window-procedure-and-tier-1-pm.md) | A guest-callable procedure for built-in windows; standard frames run the default procedure; child presentation spaces in the frame surface | Accepted | 2026-11-18 |
| [0049](0049-shared-memory-across-processes.md) | Shared memory across processes: a sealed memfd arena at the top of guest memory, a table in the session directory | Accepted | 2026-11-19 |
| [0050](0050-shared-semaphores-across-processes.md) | Shared semaphores across processes: a host-only memfd of slots, an OFD lock and a futex | Accepted | 2026-11-19 |
| [0051](0051-pointer-input-routed-when-read.md) | Pointer input routed when it is read: clicks hit-tested and activating at the head of the input queue | Accepted (the window found extended by ADR-0058) | 2026-11-19 |
| [0052](0052-session-desktop-server.md) | One desktop per session: a desktop server process, with Warpine processes as its clients | Accepted; built in 0053–0057 | 2026-11-19 |
| [0053](0053-calls-on-other-programs-windows.md) | Calls on other programs' windows go through the desktop server and are answered on the owner's link thread | Accepted (`WM_MINMAXFRAME` amended by ADR-0055) | 2026-11-19 |
| [0054](0054-messages-sent-to-other-programs-windows.md) | Messages sent to another program's window run on the window's thread when it reads messages | Accepted (send hooks amended by ADR-0055) | 2026-11-19 |
| [0055](0055-programs-see-each-others-windows.md) | Window lists, broadcasts, state changes and send hooks reach other programs | Accepted | 2026-11-19 |
| [0056](0056-session-shell-services.md) | The desktop server keeps the session's switch list and system atom table; DDE crosses programs | Accepted | 2026-11-19 |
| [0057](0057-drag-and-drop-between-programs.md) | Drag and drop crosses programs: targets found through the server, DM_* messages as waited calls, drag blocks in the shared arena | Accepted | 2026-11-19 |
| [0058](0058-deepest-window-hit-test-update-regions-must-complete.md) | Pointer input goes to the deepest window and asks WM_HITTEST when read; update areas are regions; must-complete sections hold signals | Accepted | 2026-11-19 |
| [0059](0059-som-runtime-kernel.md) | A built-in SOM.DLL keeps classes host-side and objects in guest memory; executables load and initialize their DLLs | Accepted (stage 1); partly superseded by 0060, 0063 | 2026-11-19 |
| [0060](0060-som-metaclasses-multiple-inheritance.md) | SOM tokens name their introducing class; derived metaclasses, multiple inheritance and a runtime heap | Accepted | 2026-11-19 |
| [0061](0061-som-cpp-bindings.md) | SOM's C++ bindings create objects through the runtime; somDefaultInit and somDestruct | Accepted | 2026-11-19 |
| [0062](0062-som-class-loading.md) | SOM loads a class's DLL by name through replaceable runtime variables; DLLs are searched by plain module name only | Accepted | 2026-11-19 |
| [0063](0063-module-lifecycle.md) | Module lifecycle — failed startup routines stop the program, OS/2 paths for DosLoadModule, zeroed memory, SOM class unloading | Accepted | 2026-11-19 |
| [0064](0064-notebook-turns-page-dialogs-and-tab-across-pages.md) | Notebook turns ask the owner first; the notebook loads page dialogs and owns its buttons; Tab crosses into embedded dialogs | Accepted | 2026-11-19 |
| [0065](0065-container-details-panes-owner-drawing-title-edits.md) | Container details panes, horizontal scrolling, owner drawing through owner calls, title and heading edits; hidden built-in windows do not paint | Accepted | 2026-11-19 |
| [0066](0066-guest-isolation-and-supply-chain-hardening.md) | Guests cannot touch the host environment or host Unix sockets; downloads and toolchains are pinned and verified; a cargo-deny policy guards dependencies | Accepted | 2026-11-19 |
| [0067](0067-context-menus-wheel-and-container-trees-grids.md) | WM_CONTEXTMENU and the mouse wheel as routed pointer input; container tree lines, tree moves, grids, erasing and stacking | Accepted | 2026-11-19 |
| [0068](0068-file-drags-host-drops-and-drag-operations.md) | File drags, host files dropped on windows, the drag's operation keys and WM_ENDDRAG | Accepted | 2026-11-20 |
| [0069](0069-embedded-dialog-chrome-and-tab.md) | An embedded dialog draws its own chrome, and Tab crosses its edge | Accepted | 2026-11-20 |
| [0070](0070-som-ordinals-from-osfree.md) | SOM.DLL's ordinals 1–47 come from osFree's export list; Warpine's own move to 512–1023 | Accepted | 2026-11-20 |
| [0071](0071-a-wider-som-ordinal-range.md) | The SOM module is 4096 ordinals wide; Warpine's own exports move to 3072–4095 | Accepted | 2026-11-20 |
| [0072](0072-som-root-class-layouts-from-the-toolkit.md) | The SOM root classes follow IBM's layouts, read from the OS/2 Warp 4 Toolkit | Accepted | 2026-11-20 |
| [0073](0073-som-build-class-from-static-class-info.md) | somBuildClass builds classes from IBM's static class information | Accepted | 2026-11-20 |
| [0074](0074-gpl-3-or-later.md) | License Warpine under GPL-3.0-or-later | Accepted | 2026-11-20 |
| [0075](0075-remove-4os2.md) | Remove 4OS2; the built-in CMD.EXE is Warpine's shell | Accepted | 2026-11-20 |
| [0076](0076-guest-crates-stay-gpl-and-the-binary-carries-its-font-notices.md) | The guest crates stay GPL; the binary carries its font notices | Accepted | 2026-11-20 |
| [0077](0077-cmd-exe-foundations.md) | The built-in CMD.EXE's foundations: OS/2 syntax, return codes and what programs inherit | Accepted | 2026-11-20 |
| [0078](0078-cmd-exe-batch-control.md) | The built-in CMD.EXE's batch control | Accepted | 2026-11-20 |
| [0079](0079-cmd-exe-file-commands.md) | The built-in CMD.EXE's file commands, and the VFS fixes they needed | Accepted | 2026-11-20 |
| [0080](0080-cmd-exe-prompt-path-detach.md) | The built-in CMD.EXE's PROMPT, PATH and DETACH | Accepted | 2026-11-20 |
| [0081](0081-rexx-in-the-built-in-cmd-exe.md) | REXX in the built-in CMD.EXE: our own interpreter, in three phases | Accepted; built in 0083–0085 | 2026-11-20 |
| [0082](0082-cmd-exe-groups-concurrent-pipes-start.md) | The built-in CMD.EXE's groups, pipelines that run at the same time, and START | Accepted | 2026-11-20 |
| [0083](0083-rexx-r1-language-core.md) | REXX R1: the language core in the built-in CMD.EXE | Accepted | 2026-11-20 |
| [0084](0084-rexx-r2-conditions-streams-trace-rexxutil.md) | REXX R2: conditions, streams, TRACE and REXXUTIL | Accepted | 2026-11-20 |
| [0085](0085-rexx-r3-api-for-programs.md) | REXX R3: the REXX API for OS/2 programs | Accepted | 2026-11-20 |
| [0086](0086-tier-one-small-calls.md) | Tier 1: small, fundamental PMWIN, DOSCALLS and PMWP calls | Accepted | 2026-11-20 |
| [0087](0087-tier-one-follow-ups.md) | Tier 1 follow-ups: PM names from the dispatchers, raw pipe records, exit lists on thread 1 | Accepted | 2026-11-20 |
| [0088](0088-guest-paging-for-thread-local-memory.md) | Guest paging for thread-local memory | Accepted (amended) | 2026-11-20 |
| [0089](0089-wintrackrect.md) | WinTrackRect: a tracking loop on the calling thread | Accepted | 2026-11-20 |
| [0090](0090-exit-codes-and-signals-across-processes.md) | Whole exit codes and signals across a session's processes | Accepted | 2026-11-20 |
| [0091](0091-file-attributes.md) | Hidden, system and archive kept beside host files | Accepted | 2026-11-20 |
| [0092](0092-config-sys-libpath-and-set.md) | LIBPATH and SET from CONFIG.SYS | Accepted | 2026-11-20 |
| [0093](0093-signals-at-the-terminal-in-modal-loops-and-mid-frame.md) | Ctrl+Break at a terminal, signals in modal loops, pipe writes cut mid-frame | Accepted | 2026-11-21 |
| [0094](0094-system-area-outside-the-program-area.md) | Warpine's structures in a system area, programs checked against their area | Accepted | 2026-11-21 |
| [0095](0095-c-programs-from-gcc-and-clang-through-lx-link.md) | C programs from GCC and clang through lx-link | Accepted | 2026-11-21 |
| [0096](0096-c-sdk-headers-and-runtime-for-gcc-and-clang.md) | A C SDK for GCC and clang: os2.h and a small runtime | Accepted | 2026-11-21 |
| [0097](0097-pm-headers-for-the-c-sdk.md) | PM headers for the C SDK, and PMWIN / PMGPI in the ordinal table | Accepted | 2026-11-21 |
| [0098](0098-c-runtime-errno-floating-point-and-more-declarations.md) | A per-thread errno, exact floating point in printf, and most of the def declared | Accepted | 2026-11-21 |
| [0099](0099-os2rc-resource-compiler.md) | os2rc, a resource compiler for the C SDK, and resources in lx-link | Accepted | 2026-11-21 |
| [0100](0100-c-sdk-strtod-math-and-the-other-pm-modules.md) | The C SDK's strtod and math.h, the other PM modules' headers, extended attributes | Accepted | 2026-11-21 |
| [0101](0101-every-c-sample-from-gcc-and-clang.md) | Every C sample from GCC and clang: the whole SDK, DLLs from lx-link, pinned compilers | Accepted | 2026-11-21 |
| [0102](0102-debug-companion-for-gdb.md) | A debug companion for GDB: lx-link keeps the DWARF beside the LX program | Accepted | 2026-11-21 |
| [0103](0103-cxx-runtime-and-unwinder.md) | A C++ runtime for the SDK: the Itanium C++ ABI, a DWARF unwinder, and OS/2 exception handlers | Accepted | 2026-11-21 |
| [0104](0104-gdb-library-list-for-dll-debug-companions.md) | GDB finds the DLLs' debug companions through the stub's library list | Accepted | 2026-11-21 |
| [0105](0105-warpine-message-files.md) | Warpine's own message files: DosGetMessage, os2msg, and messages bound by lx-link | Accepted | 2026-11-21 |
| [0106](0106-ci-matrix-in-a-pinned-image.md) | CI: the test matrix in a pinned image, on GitHub's runners and on a workstation alike | Accepted | 2026-11-21 |
| [0107](0107-cxx-exceptions-across-modules.md) | C++ exceptions across modules: registered unwind tables and a shared runtime block | Accepted | 2026-11-21 |
| [0108](0108-numbered-activation-reports.md) | Numbered activation reports, taken before the program goes on | Accepted | 2026-11-21 |
| [0109](0109-we-abi.md) | WE's ABI: the System V AMD64 psABI with LP64, and the Itanium C++ ABI | Accepted | 2026-11-21 |
| [0110](0110-dos-unwind-exception-and-traps.md) | A real DosUnwindException, NULL pointers that trap, FS through a window, and C++ exceptions from OS/2 traps | Accepted | 2026-11-21 |
| [0111](0111-landlock-sandbox.md) | Every Warpine process confines itself with Landlock; crash dumps go to the state directory | Accepted | 2026-11-21 |
| [0112](0112-fuzzing-and-advisories-in-ci.md) | Fuzzing the parsers of untrusted input, and dependency advisories in CI | Accepted | 2026-11-21 |
| [0113](0113-guests-at-ring-3.md) | Running 32-bit guests at ring 3 | Accepted | 2026-11-21 |
| [0114](0114-page-states-of-allocated-memory.md) | Page states of allocated memory, held by the page tables | Accepted | 2026-11-22 |
| [0115](0115-a-larger-paging-arena.md) | A larger paging arena: 482 threads per process | Accepted | 2026-11-22 |
| [0116](0116-a-cgroup-per-session.md) | A cgroup per session | Accepted | 2026-11-22 |
| [0117](0117-keyboard-menu-mode.md) | Keyboard menu mode taken at accelerator translation | Accepted | 2026-11-23 |
| [0118](0118-themes-and-rounded-frames.md) | Themes, and rounded frames shaped where frames are composited | Withdrawn (0121) | 2026-11-23 |
| [0119](0119-fonts-read-with-skrifa-only.md) | Fonts read with `skrifa` only | Accepted | 2026-11-23 |
| [0120](0120-circular-slider.md) | The circular slider, with its look and behaviour Warpine's own | Accepted | 2026-11-23 |
| [0121](0121-modern-theme-off-main.md) | The modern theme leaves `main` for a feature branch | Superseded (0157) | 2026-11-23 |
| [0122](0122-som-idl-compiler.md) | somidl, a SOM IDL compiler for the SDK, with SOM headers and an initializer protocol of Warpine's own | Accepted | 2026-11-23 |
| [0123](0123-own-ordinals-where-none-are-public.md) | Source-level compatibility; Warpine's own ordinals where no public source gives them | Accepted | 2026-11-24 |
| [0124](0124-seccomp-filter-per-process-role.md) | A seccomp deny list per process role, behind Landlock | Accepted | 2026-11-24 |
| [0125](0125-no-address-randomisation-in-the-guest.md) | No address randomisation inside the guest, for now | Accepted | 2026-11-24 |
| [0126](0126-som-dynamic-dispatch.md) | SOM dynamic dispatch through apply stubs somidl writes | Accepted | 2026-11-25 |
| [0127](0127-the-workplace-shell-on-som.md) | The Workplace Shell is built on SOM | Accepted | 2026-11-25 |
| [0128](0128-som-typecodes.md) | SOM TypeCodes in Warpine's own layout | Accepted | 2026-11-25 |
| [0129](0129-wps-classes-in-the-sdk.md) | The Workplace Shell classes are guest code in the SDK, built with somidl | Accepted | 2026-11-25 |
| [0130](0130-workplace-objects-created-through-the-profile.md) | Workplace objects are created through the user profile until a shell holds them | Accepted | 2026-11-26 |
| [0131](0131-no-execute-guest-memory.md) | No-execute guest memory: PAE paging with EFER.NXE, strict with an opt-out | Accepted | 2026-11-26 |
| [0132](0132-inf-hlp-reader.md) | Reading INF / HLP help files: Open Watcom's wipfc as specification and oracle | Accepted | 2026-11-27 |
| [0133](0133-shared-suballocation-pools.md) | Shared suballocation pools: the session's table beside the shared-memory table | Accepted | 2026-12-01 |
| [0134](0134-ldt-tiling-for-16-bit-selectors.md) | A per-process LDT with OS/2's tiling for 16-bit selectors | Accepted | 2026-12-01 |
| [0135](0135-logical-video-buffer.md) | The logical video buffer | Accepted | 2026-12-01 |
| [0136](0136-16-bit-dlls-of-a-programs-own.md) | 16-bit DLLs of a program's own | Superseded by ADR-0220 | 2026-12-01 |
| [0137](0137-registered-vio-kbd-mou-subsystems.md) | Registered VIO, KBD and MOU subsystems of 16-bit programs | Superseded by ADR-0220 | 2026-12-01 |
| [0138](0138-16-bit-code-calling-32-bit-dlls.md) | 16-bit code calling 32-bit DLLs | Superseded by ADR-0220 | 2026-12-01 |
| [0139](0139-keyboard-layouts.md) | Keyboard layouts | Accepted | 2026-12-02 |
| [0140](0140-os2-warp-4-style-frame-controls.md) | OS/2 Warp 4-style frame controls | Accepted | 2026-12-02 |
| [0141](0141-default-assets-pack.md) | A default assets pack (icons, pointers, sounds) | Accepted | 2026-12-02 |
| [0142](0142-frame-controls-as-windows.md) | Frame controls as `FID_*` windows | Accepted | 2026-12-02 |
| [0143](0143-help-for-objects-and-a-first-help-window.md) | Help for objects and a first help window | Accepted | 2026-12-02 |
| [0144](0144-settings-notebooks.md) | Settings notebooks | Accepted | 2026-12-02 |
| [0145](0145-som-interface-repository.md) | The SOM Interface Repository | Accepted | 2026-12-02 |
| [0146](0146-formatted-help-panels.md) | Formatted help panels | Accepted | 2026-12-03 |
| [0147](0147-breeze-icons-and-pointers.md) | Breeze icons and pointers | Accepted | 2026-12-03 |
| [0148](0148-own-applications-and-a-text-editor.md) | Warpine's own applications, starting with a text editor | Accepted | 2026-12-03 |
| [0149](0149-warp-3-default-colours.md) | OS/2 Warp 3's colours as the default system colours | Accepted | 2026-12-03 |
| [0150](0150-applications-on-drive-c.md) | Warpine's applications on drive C: | Accepted | 2026-12-03 |
| [0151](0151-crash-box.md) | A crash box for programs that end on an error | Accepted | 2026-12-03 |
| [0152](0152-icmp-and-ping.md) | ICMP raw sockets without privileges, and PING.EXE | Accepted | 2026-12-03 |
| [0153](0153-rexx-sockets.md) | REXX sockets (rxSock) | Accepted | 2026-12-03 |
| [0154](0154-session-system-colours.md) | One system colour table for the session, in the desktop server | Accepted | 2026-12-03 |
| [0155](0155-pulldown-handles.md) | Pull-down menus have handles of their own | Accepted | 2026-12-03 |
| [0156](0156-desktop-server-client-limits.md) | The desktop server never waits on a client | Accepted | 2026-12-03 |
| [0157](0157-one-look-no-modern-theme.md) | One look; the modern theme is dropped | Accepted | 2026-12-04 |
| [0158](0158-horizontal-stem-snapping.md) | Horizontal stem snapping and hinted advances for upright Latin text at small sizes | Accepted | 2026-12-04 |
| [0159](0159-hidpi-dp-and-sp.md) | HiDPI with density-independent pels (dp) and a text scale (sp) | Accepted | 2026-12-04 |
| [0160](0160-input-sent-ahead.md) | Input sent ahead to a program, held back only behind events that move the input | Accepted | 2026-12-04 |
| [0161](0161-desktop-server-gpu-composition.md) | The desktop server composites on the GPU, one texture per pixmap | Accepted | 2026-12-04 |
| [0162](0162-workplace-shell-process.md) | A Workplace Shell process holds the session's Workplace objects | Accepted | 2026-12-04 |
| [0163](0163-one-session-per-login.md) | One Warpine session per login, so independent programs share the desktop and the Workplace Shell | Accepted | 2026-12-05 |
| [0164](0164-breeze-icon-library.md) | Breeze Icons as Warpine's icon library | Accepted | 2026-12-05 |
| [0165](0165-warpine-application-packages.md) | Warpine Application Packages (`.WAP`) | Accepted | 2026-12-05 |
| [0166](0166-system-message-bus.md) | A system message bus on SOM | Accepted | 2026-12-06 |
| [0167](0167-session-launcher-and-peer-grants.md) | A session launcher, and a package's grants for the services it calls | Accepted | 2026-12-06; addendum 2026-12-16: `ChooseOpener`, the user's own choice of program in a window of the Shell |
| [0168](0168-file-io-outside-the-drive-lock.md) | File I/O outside the drive manager's lock | Accepted | 2026-12-06 |
| [0169](0169-namespaces-for-packages.md) | Namespaces for packages | Accepted | 2026-12-06 |
| [0170](0170-shell-object-calls-for-packages.md) | The Workplace Shell's object calls for packages | Accepted | 2026-12-07 |
| [0171](0171-host-notifications.md) | Notifications on the host's desktop | Accepted | 2026-12-07; addendum 2026-12-16: packages' `NotifyEx` with actions, its events to the caller alone through directed bus signals (`WrpBusEmitTo`) |
| [0172](0172-queues-between-processes.md) | Queues between processes | Accepted | 2026-12-08 |
| [0173](0173-public-socket-ordinals.md) | SO32DLL and TCP32DLL at TCP/IP 4.0's public ordinals; `os2_select` | Accepted | 2026-12-09 |
| [0174](0174-mle-undo-history.md) | An undo history for the MLE, as Warpine's own messages | Accepted | 2026-12-09 |
| [0175](0175-licence-compatible-references.md) | Ported software as a reference only under a licence compatible with Warpine's | Accepted | 2026-12-09 |
| [0176](0176-exepack-pages.md) | Packed pages (EXEPACK) expanded on load, and written by lx-link | Accepted | 2026-12-09 |
| [0177](0177-icons-rendered-on-demand.md) | The icon library's icons rendered on demand from their SVG sources at display scales | Accepted | 2026-12-09 |
| [0178](0178-vio-text-in-plex-mono-at-scales.md) | VIO text in IBM Plex Mono at fractional display scales | Accepted | 2026-12-09 |
| [0179](0179-we-container.md) | WE's container: the LX layout carried to 64-bit, as PE32+ carries PE | Accepted | 2026-12-10 |
| [0180](0180-we-execution-and-memory.md) | WE's execution and memory: long mode at ring 3, memory below 4 GB first, System V calls into Warpine | Accepted | 2026-12-10 |
| [0181](0181-tcpip-ipv6-and-tcpip64.md) | TCP/IP with IPv6: TCP/IP 4.0 extended for 32-bit programs, and TCPIP64 for WE programs | Accepted | 2026-12-10 |
| [0182](0182-tcpip32-module.md) | TCPIP32.DLL, TCP/IP 4.21's socket module, served from SO32DLL / TCP32DLL's code | Accepted | 2026-12-10 |
| [0183](0183-small-socket-numbers.md) | Socket numbers from 1, the lowest free first, so BSD bit masks can hold them; `bsdselect` | Accepted | 2026-12-10 |
| [0184](0184-utf8-process-codepage.md) | UTF-8 (codepage 1208) as a process codepage for new programs, by opt-in | Accepted | 2026-12-10 |
| [0185](0185-async-io-completion-queues.md) | Asynchronous I/O for programs: completion queues in WARPINE.DLL | Accepted | 2026-12-10 |
| [0186](0186-service-manager.md) | A service manager in place of CONFIG.SYS's RUN= lines | Accepted | 2026-12-10 |
| [0187](0187-we-high-memory.md) | Memory above 4 GB for WE programs | Accepted | 2026-12-11 |
| [0188](0188-pm-for-we.md) | PM for WE programs, stage 1 | Accepted | 2026-12-11 |
| [0189](0189-som-for-we.md) | SOM's 64-bit binary interface for WE programs | Accepted | 2026-12-11 |
| [0190](0190-the-shells-desktop.md) | The Workplace Shell's desktop as the session's background | Accepted | 2026-12-11 |
| [0191](0191-pm-and-som-soundness-rules.md) | Soundness rules for Presentation Manager and SOM / Workplace Shell | Accepted | 2026-12-11 |
| [0192](0192-trash-bin-launchpad-task-bar.md) | The Workplace Shell's Trash Bin, LaunchPad and Task Bar | Accepted | 2026-12-11 |
| [0193](0193-control-program-soundness-rules.md) | Soundness rules for the Control Program (kernel and processes) | Accepted | 2026-12-12 |
| [0194](0194-named-icon-packs.md) | Tango and Oxygen as named icon packs | Accepted | 2026-12-12 |
| [0195](0195-window-shadows.md) | Soft shadows under windows | Accepted | 2026-12-12 |
| [0196](0196-host-menu-entries.md) | Menu entries on the host's desktop | Accepted | 2026-12-13 |
| [0197](0197-inline-preedit.md) | Inline preedit for input methods | Accepted | 2026-12-13 |
| [0198](0198-we-dlls.md) | WE DLLs | Accepted | 2026-12-13; addendum 2026-12-16: `WinLoadLibrary` & co., C++ across a WE DLL and its GDB companion tested |
| [0199](0199-session-restore.md) | Session restore | Accepted | 2026-12-13 |
| [0200](0200-package-starter.md) | The package starter | Accepted | 2026-12-16 |
| [0201](0201-gpi-segments-retained-drawing.md) | GPI segments as kept drawing operations | Accepted; decisions 1, 2, 3 and 5 superseded by 0250 | 2026-12-16 |
| [0202](0202-pdf-printer.md) | The PDF printer | Accepted | 2026-12-16 |
| [0203](0203-guest-physical-addresses-at-64-bits.md) | Guest-physical addresses at 64 bits in the host, in stages | Accepted | 2026-12-16 |
| [0204](0204-host-settings-and-configuration-program.md) | Where the session's settings live, and the configuration program | Accepted | 2026-12-16 |
| [0205](0205-host-fonts.md) | The host's fonts offered to PM programs | Accepted | 2026-12-16 |
| [0206](0206-login-session-level-one.md) | A Warpine login session, level 1 | Accepted | 2026-12-16 |
| [0207](0207-cxx-exceptions-through-callbacks.md) | C++ exceptions through Warpine's calls into a program | Accepted | 2026-12-17 |
| [0208](0208-control-backgrounds-and-wallpapers.md) | Control backgrounds: a colour or a wallpaper, readable text over them | Accepted | 2026-12-17 |
| [0209](0209-window-text-through-the-window-procedure.md) | A window's text goes through its window procedure | Accepted | 2026-12-18 |
| [0210](0210-reserved-address-space-with-frames-on-demand.md) | WE address space reserved apart from its frames, page tables on demand | Accepted | 2026-12-18 |
| [0211](0211-application-permissions.md) | Application permissions, after Flatpak's model | Accepted | 2026-12-18 |
| [0212](0212-metafiles-as-recorded-pictures.md) | Metafiles, first as recorded pictures | Accepted | 2026-12-18 |
| [0213](0213-handlers-take-64-bit-guest-pointers.md) | Handlers take 64-bit guest pointers | Accepted | 2026-12-19 |
| [0214](0214-types-wide-enough-for-a-pointer.md) | Types wide enough for a pointer in a WE program | Accepted | 2026-12-21 |
| [0215](0215-input-method-framework.md) | An input method framework and service of Warpine's own | Accepted | 2026-12-22 |
| [0216](0216-window-effects.md) | Window effects | Accepted | 2026-12-21 |
| [0217](0217-opengl-and-vulkan.md) | OpenGL and Vulkan through a GPU process | Accepted | 2026-12-21 |
| [0218](0218-blockers-closed-by-decision.md) | Blockers closed by decision | Accepted | 2026-12-21 |
| [0219](0219-loading-modules-from-any-thread.md) | Loading modules from any thread | Accepted | 2026-12-22 |
| [0220](0220-dropping-16-bit-programs.md) | Dropping 16-bit programs, keeping the 16-bit calls of 32-bit programs | Accepted | 2026-12-22 |
| [0221](0221-text-programs-in-pm-windows-only.md) | Text programs in PM windows only | Accepted | 2026-12-23 |
| [0222](0222-elapsed-time-and-the-host-s-clock.md) | Time that passes and the host's clock | Accepted | 2026-12-22 |
| [0223](0223-session-services-that-die.md) | Session services that die | Accepted | 2026-12-23 |
| [0224](0224-a-desktop-server-that-comes-back.md) | A desktop server that comes back | Accepted | 2026-12-23 |
| [0225](0225-one-table-of-settings.md) | One table of settings, for the file, the command line and the environment | Accepted | 2026-12-23 |
| [0226](0226-openpgp-signatures-for-packages.md) | OpenPGP signatures for packages, and whom the user trusts | Accepted | 2026-12-24 |
| [0227](0227-a-private-place-for-an-engines-words.md) | A private place for what an input method engine learns | Accepted | 2026-12-24 |
| [0228](0228-input-methods-by-a-table-of-codes.md) | Input methods by a table of codes, Cangjie and Array first | Accepted | 2026-12-24 |
| [0229](0229-bopomofo-with-libchewing.md) | Bopomofo with libchewing | Accepted | 2026-12-24 |
| [0230](0230-pinyin-by-androids-word-list.md) | Pinyin by the word list of Android's PinyinIME | Accepted | 2026-12-25 |
| [0231](0231-process-manager.md) | A process manager in the desktop server | Accepted | 2026-12-25 |
| [0232](0232-package-updates.md) | A newer package replaces the installed one | Accepted | 2026-12-26 |
| [0233](0233-language-and-region-apart.md) | Language and region are separate settings | Accepted | 2026-12-26 |
| [0234](0234-libuni-on-icu4x-and-cldr.md) | LIBUNI on ICU4X, with CLDR's texts | Accepted; decision 7 changed by 0235 | 2026-12-26 |
| [0235](0235-dates-money-sorting-and-locale-h.md) | Dates, money and sorting in LIBUNI, and `<locale.h>` | Accepted | 2026-12-26 |
| [0236](0236-programs-in-the-users-languages.md) | Programs in the user's languages | Accepted | 2026-12-26 |
| [0237](0237-warpines-own-texts.md) | Warpine's own texts in the user's languages | Accepted | 2026-12-27 |
| [0238](0238-the-pdf-printers-queue-and-job-properties.md) | The PDF printer's queue and job properties | Accepted | 2026-12-27 |
| [0239](0239-text-and-lines-in-the-pdf.md) | Text and lines in the printed PDF | Accepted | 2026-12-27 |
| [0240](0240-touch-input.md) | Touch input | Accepted | 2026-12-27 |
| [0241](0241-japanese-with-mozcs-dictionary.md) | Japanese with Mozc's dictionary and an engine of our own | Accepted | 2026-12-27 |
| [0242](0242-physical-address-width-of-a-programs-cpu.md) | The physical address width a program's CPU names | Accepted | 2026-12-27 |
| [0243](0243-what-version-1-promises.md) | What version 1.0 promises to programs | Accepted | 2026-12-27 |
| [0244](0244-calls-under-abuse.md) | The calls under abuse | Accepted | 2026-12-28 |
| [0245](0245-missing-calls-and-versions.md) | Missing calls, and Warpine's version | Accepted | 2026-12-28 |
| [0246](0246-warpines-own-calls-before-1-0.md) | Warpine's own calls before 1.0 | Accepted | 2026-12-28 |
| [0247](0247-the-kernel-calls-errors-and-limits.md) | The kernel calls: their errors, limits and promises | Accepted | 2026-12-28 |
| [0248](0248-servo-on-warpine.md) | Porting Servo, and what WE needs for it | Accepted | 2026-12-29 |
| [0249](0249-windows-messages-and-controls.md) | Windows, messages and controls: their errors, order and promises | Accepted | 2026-12-30 |
| [0250](0250-segments-keep-calls.md) | Segments keep what was asked for, not what was drawn | Accepted | 2026-12-31 |
| [0251](0251-the-text-console-and-sockets.md) | The text console and sockets: their errors, waits and promises | Accepted | 2027-01-01 |
| [0252](0252-files-outlive-a-version.md) | Files outlive a version | Accepted | 2027-01-01 |
| [0253](0253-modules-that-import-each-other.md) | Modules that import each other | Accepted | 2027-01-02 |
| [0254](0254-help-text-a-program-makes.md) | Help text a program makes | Accepted | 2027-01-02 |
