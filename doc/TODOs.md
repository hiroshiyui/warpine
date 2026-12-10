# Warpine TODO List

Open work only, highest priority first. Finished work is in the [CHANGELOG](../CHANGELOG.md), the [Developer Guide](developer_guide.md), the [Reference Manual](reference_manual.md) and the [ADRs](adr/README.md); unconfirmed behaviour in [Unverified behaviour](unverified.md). Everything follows the near-clean-room policy (CLAUDE.md). Items marked 🚧 wait on a source: see [Blockers](#blockers).

## Security

- [ ] **Namespaces for packages** (ADR-0169; steps 1, 2 and 4 done and on by default, `WARPINE_NAMESPACES=off` turns them off)
  - [ ] `ci/check_desktop.sh` on X11 and other GPUs (passed on Wayland with PipeWire and NVIDIA, 2026-12-07).
  - [ ] Step 3: the desktop server and the Workplace Shell on the same check.
  - [ ] `ci/check_desktop.sh pkg-audio pkg-local` again since a package's devices, `/run` and home files were narrowed (code review 2026-12-08, ADR-0165 addendum): checked on SDL's dummy drivers only; a sound server needing `/dev/shm` or a GPU driver reading under `/run` (`/run/udev`) would show there.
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

- [ ] **Kernel calls missing**: applying IBM-built classes (their apply-stub protocol is not public).
- [ ] 🚧 **IBM's SOM.DLL ordinals 48+ and control blocks**: Warpine's own ordinals (3072+, ADR-0123) serve programs built from source; IBM-built binaries need IBM's.
  - [ ] IBM's ordinals and the initializer / destructor / assignment control blocks.
  - [ ] Unused by `somBuildClass` (ADR-0073): DirectToSOM classes, migrated methods, `somDynamicSCI` (not in the public documentation), `inheritVars` (the Reference gives no meaning to its bits).
  - [ ] The Interface Repository (ADR-0145): IBM's `.ir` files are not read.
- [ ] **`somidl`**, if needed: OIDL `.csc` input, `TC_<Name>` TypeCode constants for declared types (the kernel has TypeCodes, ADR-0128), DSOM.
- [ ] **Smaller**: C++ SOM objects on the stack and in static storage; `SOMU` classes, IDL metadata.
- [ ] **WPS classes** (ADR-0129: guest code in the SDK's `libwps.a`)
  - [ ] `WPObject`: in-use emphasis drawn, view titles following `wpSetTitle`.
  - [ ] Pop-up menus: the Print item, the Help submenu's Using help and Keys help, every drive in the folder picker.
  - [ ] The folder menu bar: fuller pull-downs (Find, Copy / Move / Delete on the selection, Arrange's choices) and a system-wide menu bar setting.
  - [ ] `WPDataFile`'s own methods.
  - [ ] `WPFolder`'s views: the details columns' owner drawing, comparison and sorting functions, abstract objects between processes (only files cross by their path), one sort per view and `wpQuery/SetFldrSortClass`.
  - [ ] `WinReplaceObjectClass`.
  - [ ] Several threads at once, and a cross-process lock on the profile's handle counter.
  - [ ] A removable drive's disk on the desktop, with `WPDisk`'s Lock and Eject items, once Warpine has removable drives.
  - [ ] `WPDesktop`'s lockup, archive and shut-down settings and menu items.
  - [ ] `WPProgram`'s Session and Association pages; the Associations menu page (`*pulHowMatched` 0; the Open as submenu lists matches by type and filter only); `WPProgramFile` associations, its DOS / WIN-OS/2 types.
  - [ ] The other settings pages (Menu, Include, Background, View; the File pages' key phrases and history, `.KEYPHRASES` / `.HISTORY`), the General page's icon editing, page numbers ("Page 1 of 3").
  - [ ] The Workplace Shell process (ADR-0162, `WPSHELL.EXE`): shared memory and semaphores across the independent programs of the login session (process ids are unique across it, ADR-0163 addendum).
- [ ] **The system message bus's follow-ups** (ADR-0166 and its follow-ups ADR-0167, 0170 and 0171: the steps done are in their addenda)
  - [ ] A package's own `ICONFILE` / `ICONRESOURCE` (ADR-0170 step 2): the Workplace classes read icons through the drives (`WinLoadFileIcon`, `DosOpen`), so the drives must read a file inside a `.WAP`; today only the program-starting calls do (ADR-0170 addendum).
  - [ ] `org.warpine.Settings` signals only colour changes: country and fonts do not change at run time yet; with `WARPINE_DESKTOP=local` each program keeps colours of its own (ADR-0154), so there is no session-wide change to signal.
  - [ ] The user's own choice, in a dialog as "Open as" offers it, of the program that opens a package's file (the package can choose with `QueryOpeners` / `OpenFileWith`, ADR-0167 addendum).
  - [ ] Notifications on the host (ADR-0171): the XDG portal when Warpine runs in a Flatpak.
  - [ ] Notifications' actions and closing for packages: `org.warpine.Shell`'s `Notify` has no actions and returns nothing; it needs a `Notify` with actions returning an id, and `ActionInvoked` / `Closed` signals to the caller only (`wrpsvc.idl`, an addendum first). Programs have them through `WrpShowHostNotificationEx`.
- [ ] **`.WAP` packages, what is left** (ADR-0165, all eight steps built; the addenda say what each step left)
  - [ ] The `serial` and `printer` grants, once Warpine has serial ports and printers (`sound` is enforced).
  - [ ] Drags from a package to other programs: the target must read a copy the package can no longer change (today a package's drags count as no drop over other programs' windows, and its messages reach none of them but DDE's).
  - [ ] CMD.EXE's `TYPE` and `COPY`, and the programs it starts by path, inside a package (scripts, REXX routines and `<` input are read through the drives).
  - [ ] Package DLLs for the GDB stub (it takes host files).
  - [ ] A way for the user to allow an unsigned package started by another package (today the started one must be the starter's own ID or signed by a key Warpine already holds, code review 2026-12-06).

## Kernel and processes

- [ ] **Host paths handed out of the drive backend** (ADR-0009 addendum): `VfsBackend::to_host_path` / `to_host_path_for_create` give checked host paths to other modules (DLL loading, `read_whole_file` users, help and message files, the profiles), which then open them by name; a link swapped in between could still lead those reads out of the drive. Give them a descriptor (or a `RootDir` read) instead (code review 2026-12-08).
- [ ] **Processes** (ADR-0090)
  - [ ] `DosWaitChild` with `DCWA_PROCESSTREE`: wait for the child's descendants too. Warpine waits for the named child only, because a child's own children are not tracked across host processes. Needs an ADR-0090 addendum first (looked at 2026-12-09):
    - the session records (`p-<host pid>`) would need each process's ancestry (its parent's chain, bounded), as an ended middle process takes its record with it; but every Warpine process writes its own record, a package's too, so a forged ancestry could keep another program's wait going for ever;
    - `PR_SET_CHILD_SUBREAPER` in every Warpine process makes the kernel hand a dead process's descendants to the nearest living Warpine ancestor, which cannot be forged; the parent would then reap processes it did not start (`waitpid` on adopted pids, or they stay zombies), and tell its children's trees apart (only the record's claim says which child an orphan came from).
  - [ ] A `DosExecPgm` child of a program in an SDL window gets none of its keyboard input (only output is relayed); that is why `EXEC_SYNC` CMD.EXE stays in the parent's process (ADR-0014 addendum).
- [ ] **Queues between processes** (ADR-0172 addendum)
  - [ ] An owner inside a package cannot tell a writer outside packages (allowed) from another package's (refused); both are in another mount namespace. It relies on the writer's own `may_reach`. Without namespaces (`WARPINE_NAMESPACES=off`), and where `/proc/<pid>/ns/mnt` cannot be opened (Landlock ptrace scoping between sibling domains), only the writer checks. A trusted record of each process's package (written by its anchor into the guarded directory, for example) would close both.
  - [ ] A package can still record a name first (`ERROR_QUE_DUPLICATE` for the real server, within its 128 names), and unconfined clients would then write to it.
  - [ ] A package with 8 or more processes that keep sending within the idle time can still fill an owner's 64 places; the per-process cap and the idle timeout only raise the cost.
- [ ] **Signals** (ADR-0035, 0093)
  - [ ] `WinStartApp`'s children share the starter's host process group and so its signal-focus screen group; a session of their own would need a key (or a process group) of their own.
  - [ ] Interrupting host I/O on FIFOs and devices the host put in a drive: their open, reads and writes run in the drive backend, which cannot look for a signal (anonymous-pipe and console writes are done, ADR-0035 addendum; `file_thread_test` reads such a FIFO on purpose, ADR-0168).
- [ ] **Pipes**: muxwait semaphores as pipe semaphores and a real `NPSS_WAIT` (on hold: the reference names muxwait pipe semaphores without saying what posting one means, and `NPSS_WAIT` needs to know of a thread waiting at the other end, maybe in another process; no public description found).
- [ ] **Asynchronous I/O**: a completion-based interface (like io_uring or completion ports) as `Wrp*` calls in `WARPINE.DLL`, over threads and event semaphores.
- [ ] **UTF-8 for new programs**: an opt-in per program making codepage 1208 its process codepage, so text passes through as UTF-8 (ADR-0008); old programs keep theirs.
- [ ] **Services**: a service manager (start on demand, restart on failure, ordered dependencies) in place of `CONFIG.SYS`'s `RUN=` lines; needs an ADR.
- [ ] **Profiles**
  - [ ] 🚧 Binary OS/2 INI files.
  - [ ] The 1.x program-list calls are stubs (an empty list: 🚧 no public description of the list). Now that `WPProgram` objects exist (stored in the user profile, ADR-0129 addendum), the calls could become a layer over them (needs the profile's records read on the host side).
- [ ] **CONFIG.SYS** (ADR-0032, 0092): 🚧 `THREADS=`'s lower bound and the parsing details (clamping, case, spaces, `REM`): `CMDREF.INF` confirms the maximum 4095 and the default 64, nothing more.
- [ ] **Compatibility chart** (ADR-0033)
  - [ ] Date the `unknown` exports (22 of os2386.lib, 7 elsewhere).
  - [ ] Check the Warp 3 data and dates (SOM 2.0, the VIO / MOU threshold, `VioGlobalReg`).
  - [ ] Chart Open32 (PMWINX), OpenGL, DIVE, MMIO, MCIAPI, LIBUNI, TCPIP32.

## Presentation Manager

**Controls**
- [ ] **Containers** (ADR-0043–0046, 0065, 0067): records shared between containers.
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
  - [ ] `WM_HITTEST` for frame-chrome clicks. This needs an ADR first: the GUI thread handles clicks on a frame's chrome at once and never queues them (ADR-0058), so asking the frame's procedure would route those clicks through the input queue and wait for its answer.
- [ ] **PM errors**
  - [ ] 🚧 `PMERR_INVALID_FLAG` from `WinQueryWindowPos` and `WinCreateWindow`'s parameter errors: the PM Reference lists the error for both but names no parameter.
  - [ ] `PMERR_CANNOT_SET_FOCUS`.
- [ ] **Hooks**
  - [ ] `MSGF_TRACK` and `HK_INPUT` in modal loops.
  - [ ] Journal and other hook types (stored, never called); hooks across processes.
  - [ ] `WinSetMsgInterest` and `WinSetClassMsgInterest`: the PM Reference makes them work only while a message-control hook (`HK_MSGCONTROL`) is set, which Warpine stores and never calls, so they come with that hook type.
  - [ ] `BMSG_FRAMEONLY` reaching the client with the frame's handle.
- [ ] **Windows and colours**
  - [ ] The session's system colours saved between sessions (with the configuration program; ADR-0154).
  - [ ] Direct messages to subclassed controls passing their subclass.
  - [ ] `WM_SETFOCUS` sent, not posted.
  - [ ] Dialogs under a client placed frame-relative.
- [ ] **Presentation parameters**
  - [ ] Title and menu bars, and pop-up menus' rows, growing with a larger `PP_FONTNAMESIZE` (their fonts are fitted to the bars' and rows' heights).
  - [ ] A circular slider's `PP_BORDERLIGHTCOLOR` / `PP_BORDERDARKCOLOR` and disabled light / dark borders: the PM Guide's table names them but not which part of the dial they edge.
  - [ ] `WM_PRESPARAMCHANGED` sent (not posted) to other threads' windows.
  - [ ] `SS_ICON` / `SS_BITMAP` from the dialog's module; locking one window.
  - [ ] `WS_CLIPSIBLINGS` / `WS_PARENTCLIP`, `CS_MOVENOTIFY` / `WM_MOVE`.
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
  - [ ] `GpiSetPatternSet`; palettes (`GpiCreatePalette`, `LCOLF_PALETTE`).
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
  - [ ] The Workplace Shell as the session's shell.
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
  - [ ] `bsdselect` (SO32DLL 32, ADR-0173): a BSD bit mask of `nfds` bits (`stack16/sys/select.h`: 2048), which cannot hold Warpine's socket numbers from `0xA000`; it needs sockets numbered from a small number (as OS/2's are) first, an ADR (ADR-0041 chose `0xA000`).
  - [ ] TCPIP32.DLL (TCP/IP 4.21, BSD 4.4): Open Watcom's `tcpip32.lib` imports from it (its ordinals: the socket calls at SO32DLL's numbers, the utility routines at TCP32DLL's plus 100), so an Open Watcom program linked the usual way needs it; a module of its own (an ADR: a base, BSD 4.4 layouts such as `sockaddr`'s length byte, `select` 32 on the count-and-array `fd_set`).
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
  - [ ] `.eh_frame` in an object of its own, named by the extension (ADR-0179 addendum: in the data object for now).
  - [ ] A WE program's exit list after a fault (`end_by_fault` has no 64-bit state to restart from); the 64-bit layouts of the structures that hold pointers, so their calls take more than NULL (ADR-0180 addendum); WE programs in a VIO window and in packages; `--gdb`.
  - [ ] WE programs in a VIO window (they run on the console they were started from).
  - [ ] PM for WE: `MPARAM` / `MRESULT` pointer-sized, PM's, VIO's and KBD's direct stack reads (842) through the argument array, a layout table per structure and message.
  - [ ] C++ for WE (the Itanium ABI, libc++) and exceptions on `.eh_frame` with an OS/2-style handler API (ADR-0109 addendum).
  - [ ] GDB for WE programs (ADR-0180 addendum "GDB for WE programs, the plan"): a stub target for `X86_64_SSE` (generic over the register sets and address widths, or a second target type), the session loop's address width, `i386:x86-64` as the target description, `we_program` set before the stub starts; `lx-link`'s debug companion as ELF64 (`EM_X86_64`) with `R_X86_64_64` / `32` applied in the DWARF sections. `--gdb` says it is not available meanwhile.
  - [ ] Memory beyond 4 GB (its own ADR: `u64` guest addresses in the host).
  - [ ] SOM's 64-bit binary interface.
- [ ] **TCP/IP with IPv6** (ADR-0181, accepted 2026-12-10; to build, in this order):
  - [ ] The shared core: both sockaddr layouts (BSD 4.3 and Open Watcom's 4.4; a program built with Open Watcom's own TCP/IP headers is refused today), `AF_INET6` = 24 translated, `sockaddr.rs`; the resolver over IPv6 (IPv6 nameservers, `T_AAAA`, IPv6 hosts entries, every address).
  - [ ] A full `hostent` (every IPv4 address, the aliases).
  - [ ] Socket options: `IPPROTO_IP`, `IPPROTO_IPV6`, `SO_SNDTIMEO` / `SO_RCVTIMEO` with `timeval` converted.
  - [ ] The interface list: `SIOCGIFCONF` and the other `SIOCGIF*` from `getifaddrs`.
  - [ ] `AF_INET6` and `getaddrinfo` / `getnameinfo` / `inet_pton` / `inet_ntop` for 32-bit programs (own TCP32DLL ordinals), `samples/c_socket6_test`.
  - [ ] TCPIP64 for WE programs (`tcpip64.rs`, the SDK's `__x86_64__` declarations, SO32DLL / TCP32DLL out of `WE_CALLS`), `samples/we_socket_test`.
  - [ ] `HOST.EXE` with IPv6 addresses, `PING.EXE -6` (ICMPv6 ping socket); rxSock stays IPv4.

## Development toolchain

Open Watcom stays the ABI baseline; a modern toolchain enters only through stable formats (i386 ELF in, LX out, `lx-link` the bridge).

- [ ] **C SDK** (ADR-0095–0100)
  - [ ] `os2rc`: ASSOCTABLE, FONTDIR, string resource names.
  - [ ] Undeclared entries (`gen_api -- check-headers`).
  - [ ] Float and long double math.
- [ ] **CI and C++** (ADR-0101–0110)
  - [ ] C++ exceptions through Warpine's callbacks (ADR-0103: the unwinder ends at a window procedure's return; looked into 2026-12-09, needs an ADR first). What it takes:
    - the SDK's unwinder (`sdk/libcxx/unwind.c`) stepping from a frame returning to `CALLBACK_RET_TRAP` into the frame that called the API, as it steps through `XCPT_RET_TRAP` into a trapping context: Warpine would keep, for each callback it starts, the calling frame's ESP, EIP and callee-saved registers where the unwinder can read them (in the thread's TIB area, a chain like the exception handlers');
    - Warpine dropping the call chain the exception leaves, and undoing what that API had half done (a `WinDispatchMsg` or `WinSendMsg` in progress, a hook's state), the way `longjmp` out of a callback is handled now (ADR-0110), checked API by API;
    - a sample throwing from a window procedure, a hook and a `WinSendMsg` reply, caught by the caller of `WinDispatchMsg`.
  - [ ] clang ignores `-fnon-call-exceptions` (ADR-0110), so its code has no cleanups for an instruction that traps; nothing Warpine can change: the SDK documents the workaround (the trapping call through a pointer, as `cxx_test` does).
  - [ ] A C++ standard library.
- [ ] **Rust as a first-class SDK language**: complete the guest crates (`warpine-os2-sys` / `-rt` / `warpine-os2`) to the C SDK's coverage, PM included, for memory safety inside the guest.
- [ ] **A declarative UI layer** (guest-side library code over PM, like `libwps`, ADR-0129; Warpine's own names and API; needs an ADR)
  - [ ] A view tree diffed into real PM windows (`WinCreateWindow`, `WinSetWindowText`, `LM_*`, `WinDestroyWindow`), notifications turned into callbacks that update the state.
  - [ ] A layout engine (stacks, grids, fill) applied with `WinSetMultWindowPos`.
  - [ ] Rust first (macro syntax over `warpine-os2`), then a markup language compiled to C by a Warpine tool, with state from SOM attributes.
- [ ] **Ported software** (licences checked, ADR-0175: GCC and LIBCx adopted, LIBCn but its BSD files with an advertising clause). Pinned as regression inputs (2026-12-09: `vendor/setup_ported.sh`, LIBCn 0.1.14's tools and DLLs, LIBCx 0.7.5, GCC 9.2.0's `GCC1.DLL`; `ported_libcn_tools_load`): all 18 tools run to their end (`emxexp` does its work). What is left:
  - [ ] **TCPIP32.DLL**: LIBCX0.DLL imports it (see the TCP/IP entry). Its 13 imports (2026-12-09, named by Open Watcom's `tcpip32.lib`) need no BSD 4.4 layout: `getsockopt` (7), `socket` (16), `soclose` (17), `sock_errno` (20), `set_errno` (35), `inet_ntoa` (110), `gethostbyname` (111), `gethostbyaddr` (112), `getservbyport` (123), `getservbyname` (124), `gethostname` (144), `tcp_h_errno1` (151), `inet_aton` (246). A first step could serve those through SO32DLL / TCP32DLL's code, the calls with `sockaddr` or `fd_set` later; still a module of its own with an ADR (a base, `gen_api` entries).
  - [ ] **Their debug format for `--gdb`** (looked into 2026-12-09): bitwiseworks' GCC writes IBM's HLL format (emxomf's `stabshll.c`, GPL-2.0-or-later, converts GCC's stabs to "HLL 3"), and their `*-debuginfo` packages ship it as separate `.dbg` files with `NB04` at both ends (LIBCx 0.7.2's `libcx0.dbg`; none for the pinned LIBCn 0.1.14 or LIBCx 0.7.5). `--gdb` reads only Warpine's own ELF/DWARF companions (ADR-0102): serving them means an HLL reader that writes a DWARF companion, an own design (ADR first) after emxomf's writer.
  - [ ] LIBCn's signals between processes use the 16-bit `DosFlagProcess` and `DosSetSigHandler` (the 1.x Programming Reference) through its Far16 thunk, which reaches them now (2026-12-09); `DosFlagProcess` to another process is not served yet (`ne_signal16.rs`: this process only). What it takes (looked into 2026-12-09): the host-signal path (`host_signal.rs`) carries only which request came (bits set by a plain handler), not a value; a flag needs its number and 16-bit argument, so a new `HostRequest::Flag`, an `SA_SIGINFO` handler keeping each flag's argument, `pidfd_send_signal` with an `SI_QUEUE` value (the seccomp lists checked for its `info` argument), and a 16-bit sample whose child sets its handler before the parent flags it. Its `fork` reads pages with `DosQueryMemState` (done).
  - [ ] 🚧 `DosSysCtl` (DOSCALLS 876; LIBCn asks it whether it is being debugged): no public description.

## Blockers

Each waits on a permissive public source; where none turns up and the original cannot be rebuilt, a design of Warpine's own may close it, agreed first and recorded in an ADR naming the compatibility given up. Most valuable: the SOM ordinals, then the DIVE / PGL export lists (the IPF format has a route now, ADR-0132).

- **Unpublished formats**: binary OS/2 INI, `ERRINFO`.
- **Missing export lists**: DIVE, OpenGL / PGL, dates of `unknown` exports, SOM.DLL 48+ (and with them IBM-built SOM classes, Stage B2/B3, and WPS compatibility).
- **Undocumented behaviour**: `DB_RAISED` / `DB_DEPRESSED` (only an unofficial source); `THREADS=`'s lower bound and clamping (IBM's Command Reference gives neither; a GitHub search, 2026-12-08, found nothing more); `WinQueryWindowPos` / `WinCreateWindow` errors.

## Long-term: Warpine as a Wayland compositor

- [ ] **Linux applications in a Warpine session** (after level 2 of the login session): the desktop server as a Wayland compositor (Smithay), Linux windows as surfaces in Warpine's own compositor (ADR-0011) beside OS/2 programs; its own seccomp role and Landlock policy for the larger surface; needs an ADR.
