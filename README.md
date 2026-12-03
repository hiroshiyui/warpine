# Warpine: OS/2 Compatibility Layer

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="doc/compat/api_coverage_dark.svg">
  <img alt="Bar chart: the share of the API of OS/2 2.0, Warp 3 and Warp 4 that Warpine implements, overall, for the 32-bit os2386.lib calls, and for the Control Program, video / keyboard / mouse, window manager, graphics, standard dialogs, shell / profiles / help, spooler, drag and drop, Workplace Shell, SOM kernel, REXX, Unicode, multimedia and TCP/IP sockets, and the 16-bit (NE) Control Program, video / keyboard / mouse and shell entry points (numbers in the image and from gen_compat table)" src="doc/compat/api_coverage.svg">
</picture>

*API coverage, generated from Warpine's source and a public dating of the OS/2 API by `gen_compat` (`cargo run --bin gen_compat -- table` prints it as text; data and sources in [doc/compat](doc/compat/SOURCES.md)).*

> ⚠️ **Experimental — not for production use.** Warpine is a research and hobby project, worked on in spare time at an irregular pace. APIs are incomplete, behaviour may be incorrect, and security has not been hardened. Use at your own risk.

Warpine runs 32-bit OS/2 (LX format) and 16-bit OS/2 1.x (NE format) programs natively on Linux, using KVM hardware virtualization. It works much as WINE does for Windows, but its goal is different.

**The goal: an OS/2-alike API and its runtime environment.**
- **A foundation for Free Software.** Warpine provides a familiar, robust set of OS/2-style APIs (the Control Program, Presentation Manager, VIO, SOM and more) for new Free Software to build on.
- **API-compatible, not a clone.** Programs written to the documented OS/2 APIs run on it, but Warpine doesn't recreate OS/2 itself, and running every existing OS/2 application is not a goal.
- **Source-level compatible where binaries cannot be.** Where no public source gives a DLL's ordinals (the TCP/IP socket DLLs, SOM beyond its first 47 exports), Warpine numbers the documented calls itself: programs rebuilt with Warpine's tools link them by name ([ADR-0123](doc/adr/0123-own-ordinals-where-none-are-public.md)).
- **Legacy applications case by case.** When an existing application matters to people, the work to make it run is done for that application.
- **Free of proprietary material.** Behaviour comes from public documentation and from what test programs observe (near-clean-room). Anything that would need proprietary intellectual property is left out, not worked around.

![Warpine's built-in CMD.EXE in its 80×25 text window: the ver command (Warpine OS/2 Compatibility Layer [Builtin CMD.EXE] version 0.0.6) and a dir listing of the empty drive C:, ending at the [C:\\] prompt](doc/screenshots/cmd.png)

<!-- screenshots:begin -->
## Screenshots

### Working today

| | |
|---|---|
| ![PM Menu Key Test window: View highlighted in the menu bar, its pull-down dropped with an owner-drawn blue swatch and a highlighted Zoom row with an arrow, and Zoom's cascade open to the right of it with Zoom in and, highlighted, Zoom out](doc/screenshots/pm_menukey.png) | ![PM Message Box Test window with an inactive title bar and, at its lower right, a "Message Box Test" box: Breeze's blue round information icon, two lines of text and an OK button; the box has a close button but no system menu](doc/screenshots/pm_msgbox.png) |
| **Menus from the keyboard, with a cascade.** F10 started menu mode, Left went to *View*, Down dropped its pull-down (an owner-drawn swatch sized with `WM_MEASUREITEM`), Down and Right opened *Zoom*'s cascade beside its row and Down moved to *Zoom out*. The program hears `WM_INITMENU` for each pull-down and cascade, `WM_MENUSELECT` and `WM_MENUEND`. | **Message boxes.** `WinMessageBox` with the information icon (KDE's Breeze icons, ADR-0147) over its disabled owner. Without `MB_MOVEABLE` a box has no system menu and stays put; `WinMessageBox2` adds the program's own buttons and icon, and non-modal boxes. |
| ![PM Built-in Controls Test window: a static label, a Click Me push button, an entry field reading ">>initial textHello, Wörld!", a vertical scroll bar, an empty list box and a multi-line field showing "Line one" and "three" with a caret after "three"](doc/screenshots/pm_controls_typing.png) | ![PM Circular Slider Test window with two round dials: Volume showing 45, its knob at the right, a heavier edge because it has the focus, tick marks, a red square in place of its minus button and a plus button at its lower corners, and its caption under it; Heading showing 180, its knob at the bottom, tick marks all around and a caption, without buttons](doc/screenshots/pm_circslider.png) |
| **Built-in controls and typing.** The entry field was clicked and typed into (`Hello, Wörld!` at the end, then *Home* and `>>` at the start); in the multi-line field, Enter after "Line one" and `three` started a new line. | **Circular sliders.** `WC_CIRCULARSLIDER` dials turned in a scripted session: Volume (range 0–50, steps of 5) with Right, Page Up, End and its − / + buttons, the − button drawn with the program's own red bitmap (`CSM_SETBITMAPDATA`); Heading (`CSS_360`, `CSS_POINTSELECT`) with a press and a drag. The owner hears `CSN_TRACKING`, `CSN_CHANGED` and `CSN_SETFOCUS`. |
| ![The "Container trees and grids" window: on the left a tree view with dotted tree lines, a folder "Alpha" with Gamma, A1 and A2 (expanded, holding A21), an expanded "Beta" with items b01 to b11 and a vertical scroll bar; on the right an icon view with six Breeze text-document icons, One, Renamed, Three, Four, Five and Under, laid out on a grid; Alpha has Breeze's blue folder icon](doc/screenshots/pm_cnrgrid.png) | ![PM Font Test window: lines in IBM Plex Sans, Sans Bold, Mono, Serif Italic 24 and Serif Bold Italic 32, then Japanese, simplified and traditional Chinese and Korean lines and a 24-px mixed line, each underlined in red](doc/screenshots/pm_font_test.png) |
| **Container trees and grids.** `WC_CONTAINER` in the tree view with tree lines and expanders (`CA_TREELINE`), and in the icon view arranged on a grid (`CM_SETGRIDINFO`, `CMA_ARRANGEGRID`). Context menus (`WM_CONTEXTMENU`) and the mouse wheel reach containers too; the system icons are KDE's Breeze. | **Typography.** Presentation Manager text is drawn in the embedded IBM Plex families: fonts chosen with `GpiCreateLogFont` (face, bold, italic, size) and CJK text in four DBCS codepages. The red rules are the widths reported by `GpiQueryTextBox`. |
| ![Animation: two Workplace Shell folder views side by side; the pointer rests on moveme.txt in "A - Icon View", becomes the file's icon while it is dragged across, and the file appears in "B - Icon View" where it was dropped](doc/screenshots/wps_folder_drag.webp) | ![The built-in CMD.EXE in a "Warpine — CMD.EXE" frame on the PM desktop: ver naming version 0.0.22, mkdir PROJECTS, echo … > HELLO.TXT, a dir listing showing PROJECTS and the 33-byte HELLO.TXT on drive C:, and type HELLO.TXT printing "Hello from the built-in CMD.EXE"](doc/screenshots/cmd_window.png) |
| **Workplace Shell drag and drop** (animated). A button-2 drag moves `moveme.txt` from folder A's icon view into folder B's, the pointer showing the dragged object's icon: the folder views drag their records (`CN_INITDRAG`, `wpFormatDragItem`), and `wpDragOver` / `wpDrop` move the file and place its icon where it was dropped. | **Text-mode programs in a PM window.** Warpine's built-in `CMD.EXE` runs in a frame on the PM desktop, as in an OS/2 window session: `ver`, `mkdir`, an `echo` redirected into a file on drive C:, `dir` and `type`. `WARPINE_VIO=fullscreen` runs it full screen instead (the text window at the top of this page). |
| ![Animation: the pointer rests on the "Warpine GPI shapes test" window's lower-right corner and becomes Breeze's diagonal sizing pointer, then the corner is dragged up and to the left and the window shrinks, its GPI drawing kept at the top left](doc/screenshots/pm_resize.webp) | ![The help window titled "Objects" showing Warpine's own help panel: three wrapped paragraphs about objects, then "See also Folders and Data files", the two links underlined in navy and Folders boxed as the selected link, a vertical scroll bar at the right](doc/screenshots/pm_helpview.png) |
| **Resizing a frame** (animated). Resting on the frame's corner shows the diagonal sizing pointer; dragging it resizes the frame live, the program getting `WM_SIZE` and repainting. | **The help viewer** (`pm_helpview_test`). Warpine's own help panel with its paragraphs wrapped and its "See also" links underlined; Tab selects a link, Enter or a click follows it, Esc goes back. |
| ![Text Editor, Warpine's own plain text editor, titled "NOTE.TXT - Text Editor" with its File, Edit, Options and Help menus; three lines of text, "Second" selected by Find](doc/screenshots/textedit.png) |   |
| **Text Editor** (`apps/textedit`, ADR-0148): Warpine's own plain text editor on an MLE, here after Find selected a word. |   |

### Work in progress

- **Containers and drag and drop** — drags work within a program, between programs and from the host's file manager; lazy drag and owner-painted container backgrounds are missing.
- **Menus** — keyboard menus, the pointer highlighting pull-down rows, menu notifications, item changes, `MIA_NODISMISS` items, owner-drawn items measured with `WM_MEASUREITEM`, cascading submenus three levels deep (opened by keyboard, click or hover), conditional cascades and menu bars in dialogs work; submenus in pop-up menus are missing.
- **Help** — F1 shows the panel from the program's help tables in a help window (ADR-0143) whose viewer draws the panel's styles and follows its links, with Back (ADR-0146); the contents and the index link to their panels. A panel's own colours, fonts and images are not shown yet, and Workplace objects' Help shows Warpine's own `WPHELP.HLP`; the INF / HLP reader is under way (headers, tables of contents, panel text and its formatting, panel numbers and the index, `warpine --inf-toc` / `--inf-panel`; ADR-0132).
- **More GPI** — rounded box corners, line ends and joins, scaled line widths, rotated glyphs and images under transforms, palettes, and drawing through a child window's presentation space are not implemented.
- **Games and video** — DIVE (direct framebuffer blitting) and OpenGL are not implemented yet; the spooler reports no printers.

_Screenshots captured from uncommitted changes on top of `cd3a05b` on 2026-12-02 (OS/2 Warp 4-style title bars and controls, ADR-0140) — the message box, containers and Workplace Shell folders recaptured from uncommitted changes on top of `8271777` on 2026-12-03 (Breeze icons and pointers with their soft edges, ADR-0147), the animations (folder drag, resize) from uncommitted changes on top of `bed4eee` on 2026-12-03; the help viewer from uncommitted changes on top of `ad14dd6` on 2026-12-03; the Text Editor from uncommitted changes on top of `0e753d6` on 2026-12-03; the text window at the top from uncommitted changes on top of `8f820e1` on 2026-11-20._
<!-- screenshots:end -->

## Key Features

- **LX Executable Parser:** Full support for LX headers, object tables, page maps, fixups, resource tables, import tables, entry tables, and non-resident names tables.
- **KVM Hypervisor:** Custom VMM executing 32-bit OS/2 code at native speed via hardware-accelerated virtualization.
- **API Thunking:** System call interception via `INT 3` traps bridging guest OS/2 calls to host Rust implementations. Covers DOSCALLS, QUECALLS, PMWIN, PMGPI, KBDCALLS, VIOCALLS, MOUCALLS, NLS, MSG, MDM (MMPM/2), UCONV, SO32DLL, TCP32DLL, PMSHAPI, HELPMGR, PMSPL, PMCTLS, PMDRAG, SOM, REXX / REXXAPI and PMWP's window positions, plus Warpine's own WARPINE.DLL — 1079 entry points in all (`--compat` lists them).
- **DLL Loader Chain:** Runtime dynamic loading via `DosLoadModule` / `DosQueryProcAddr` / `DosQueryModuleHandle`. User DLLs are loaded into guest memory with rebased objects and export maps. Exports are found by ordinal and by name in both names tables, and `_DLL_InitTerm` routines run at start and in `DosLoadModule`.
- **Multi-Threading:** OS/2 threads mapped 1:1 to host threads, each with its own KVM vCPU; ending a thread ends only that thread, `DosWaitThread` / `DosKillThread` / `DosSuspendThread` / `DosResumeThread` follow the Control Program Reference, a thread spinning in its own code can be stopped (each vCPU can be kicked out of the guest), signal exceptions reach thread 1, and vCPUs of ended threads are reused.
- **Presentation Manager (GUI):** Window management, message loop, graphics primitives (drawn on the calling thread, so `GpiQueryPel` reads pixels back and `GpiSetMix` raster operations such as XOR combine with what is there), memory presentation spaces, bitmaps (`GpiCreateBitmap`, `GpiLoadBitmap`) and `GpiBitBlt` with raster operations and stretching, logical colour tables, polylines, regions and clipping, areas, paths, polygons and curves, presentation-space state with save / restore, coordinate transforms and page units, text layout with character angle, shear and direction, `WinDrawText`, update rectangles with `WinScrollWindow` and `WinDrawBorder`, the rectangle helpers, interactive scroll bars, the standard file and font dialogs, the switch list, atom tables and DDE within a program, combination boxes, spin buttons, sliders, value sets, owner-drawn list boxes, menu items and buttons, static icons and bitmaps, presentation parameters (colours and fonts), hooks and message broadcasts, frame controls, accelerator tables made at run time, the text cursor, window lookups (`WinMapWindowPoints`, `WinWindowFromPoint`, `WinEnumDlgItem` …), key state, system colours, timers, clipboard, dialogs, menus, and resource loading via SDL. Each window is kept as its own texture and drawn by the platform's accelerated SDL renderer with vsync, so moving windows costs no redrawing (`WARPINE_COMPOSITOR=software` composites on the CPU instead).
- **One desktop per session:** the PM programs of a session — each its own Warpine process — share one desktop owned by a desktop server process: their windows stack and activate across programs, input reaches them in the order it was typed, and a program can list every window on the desktop, query, send, post and broadcast to, move, minimize, hide and activate another program's windows (`WinBeginEnumWindows`, `WinSendMsg`, `WinBroadcastMsg`, `WinQueryWindowProcess`, `WinSetWindowPos`, …). The programs share the window list (Ctrl+Esc), the switch list and the system atom table, and talk DDE with each other.
- **Frame system menu:** PM frames open their system menu by a click on the icon (or on a minimized frame), Alt+Space or Shift+Esc; choices reach the program as `WM_SYSCOMMAND`, and Move / Size (Alt+F7 / Alt+F8) work from the keyboard. `WinPopupMenu` shows pop-up menus, with cascades and conditional cascades.
- **IBM Plex Typography:** All PM text (title bars, menus, dialogs, controls, and GPI text) is rendered anti-aliased in the embedded IBM Plex Sans / Mono / Serif families, with IBM Plex Sans JP / KR / TC / SC for CJK and GNU Unifont as the last-resort fallback. `GpiCreateLogFont` maps OS/2 face names, bold/italic and size onto these faces; font metrics APIs report their real proportional widths.
- **Text-mode programs in a PM window:** a VIO program runs in a window on the PM desktop, as in an OS/2 window session — GNU Unifont's 8×16 glyphs (DBCS characters over two cells, a program's own font through `VioSetFont`), the palette registers and blink mode of `VioSetState`, a blinking cursor. The window can be resized (scroll bars over the screen), minimized, maximized and hidden (the window list, Ctrl+Esc, brings it back); its system menu changes the font size, scrolls and marks with the keyboard, copies text and pastes the clipboard as keystrokes, and the mouse reaches programs through MOUCALLS. `WARPINE_VIO=fullscreen` runs it full screen instead (the only choice for programs marked incompatible with PM windowing), Alt+Home switches between the two while it runs, and `WARPINE_HEADLESS=1` uses the host terminal.
- **Text-Mode Console:** Full VIO and KBD subsystem emulation with screen buffer, cursor management, scroll, and keyboard input; the logical video buffer (`VioGetBuf` / `VioShowBuf`) and the full-screen protocol; `KbdStringIn` line editing with the previous line as a template (F1 / F3); ANSI escape sequences in `VioWrtTTY` / `DosWrite` output (cursor, `cls`, colours, key reassignment), and output redirected to files with `DosDupHandle` (`echo text > file` from a shell).
- **Filesystem:** HPFS-compatible VFS (`VfsBackend` trait) with `HostDirBackend`: case-insensitive lookup, extended attributes (xattrs + sidecar), file locking, OS/2 wildcard matching, sandbox isolation. C: drive auto-mounted at `~/.local/share/warpine/drive_c/`.
- **Memory Management:** `DosAllocMem`/`DosFreeMem`, shared memory between the processes of a session (a program reaches only the blocks it holds, in its code and through API calls), `DosSub*` suballocation (bookkeeping kept by Warpine), guest physical memory manager.
- **IPC and threads:** Event / mutex / muxwait semaphores with their queries, critical sections, DOS timers posting semaphores, exit lists (`DosExitList`), per-thread exception handlers (`DosUnwindException` calling them with `EH_UNWINDING`; NULL pointers trap as on OS/2), anonymous and named pipes (also between Warpine processes), and named message queues.
- **Process Management:** `DosExecPgm` and `WinStartApp` (the child gets its arguments, environment and inheritable pipe handles; a program cannot start Warpine processes more than 8 levels deep or keep more than 16 children, and `THREADS=` in `C:\CONFIG.SYS` bounds the threads of the whole session), DLLs found along `LIBPATH=` and BEGINLIBPATH / ENDLIBPATH, a starting environment from CONFIG.SYS's `SET` statements, `DosWaitChild`, `DosSearchPath`, `DosQueryModuleName`, directory tracking, system information queries.
- **Profiles and help:** `Prf*` profile calls with OS2.INI / OS2SYS.INI on drive C: (in Warpine's own text format), and Help Manager instances so programs with online help start; a panel asked for by number or name is shown in a help window that draws its styles and follows its links.
- **NLS:** `DosQueryCtryInfo`, `DosQueryCp`, `DosMapCase`, `DosGetDateTime` — verified correct.
- **Dates after 2038:** a session clock that `DosSetDateTime` moves (the host clock is never touched) and `WARPINE_CLOCK=2040-03-01` starts anywhere; file times in local time up to the `FDATE` limit 2107, set by `DosSetFileInfo` / `DosSetPathInfo`; `WARPINE.DLL` offers 64-bit time calls (`WrpTime64` …) to programs that can be recompiled.
- **SOM runtime kernel:** `SOM.DLL` is built in: `SOMObject`, `SOMClass` and `SOMClassMgr` with metaclasses, multiple inheritance and the C and C++ bindings; classes loaded from DLLs by name (`somFindClass`); IBM's SOM 1.0 ordinals (from osFree's export list), IBM's `ClassData`, method-table and `CClassData` layouts for the root classes, and `somBuildClass` for classes built from IBM's static class information; dynamic dispatch (`somDispatch`, `somApply`, `somVaBuf_*`) through the apply stubs `somidl` writes ([ADR-0126](doc/adr/0126-som-dynamic-dispatch.md)); TypeCodes (`TypeCodeNew`, `TypeCode_*`, the `TC_*` constants) in Warpine's own layout ([ADR-0128](doc/adr/0128-som-typecodes.md)); the Interface Repository (`Repository`, `InterfaceDef`, `OperationDef` … in the SDK's `libsomir.a`, reading the `.ir` files `somidl -u` writes, `somInterfaceRepository`; [ADR-0145](doc/adr/0145-som-interface-repository.md)). IBM's ordinals above 47 and the initializer control blocks are still missing ([ADR-0059](doc/adr/0059-som-runtime-kernel.md) to 0063, 0070 to 0073).
- **Workplace Shell classes (started):** `WPObject` and `M_WPObject` as SOM classes in the SDK's `libwps.a`, built with `somidl`: setup strings, titles, styles, object IDs, save / restore, deletion; `WPAbstract` keeps objects in the user profile, found again by handle or by object ID (`WinQueryObject`); `WinCreateObject` / `WinSetObjectData` / `WinDestroyObject` from any program; `WPFileSystem` / `WPDataFile` / `WPFolder` objects for files and directories, their state in the files' extended attributes, folder contents and new files ([ADR-0130](doc/adr/0130-workplace-objects-created-through-the-profile.md)); programs subclass them in IDL ([ADR-0129](doc/adr/0129-wps-classes-in-the-sdk.md)). Folder views, pop-up menus, help and Settings notebooks with their General, Window, Program and Sort pages work ([ADR-0144](doc/adr/0144-settings-notebooks.md)); the other settings pages and a Workplace Shell process are still to come.
- **MMPM/2 Audio:** `DosBeep` plays real sine-wave tones; `mciSendCommand`/`mciSendString` play `waveaudio` WAV files (wait, notify, seek, volume, aliases) through SDL3 audio streams on the main thread.
- **NE Format Execution:** NE (New Executable) loader and 16-bit execution — OS/2 1.x 16-bit programs run at ring 3 with OS/2's tiled LDT selectors (ADR-0134), started as OS/2 1.x starts them, their 16-bit DOSCALLS / VIOCALLS / NLS calls dispatched through Pascal-convention thunks, with 16-bit segments (`DosAllocSeg`, `DosAllocHuge` …). C programs built with Open Watcom's 16-bit C runtime run in every memory model (`ne_crt_test`), with threads, 1.x semaphores and signals, files, queues, profiles, their own 16-bit DLLs (ADR-0136, `ne_dll_test`), registered VIO / KBD / MOU subsystems (ADR-0137) and 32-bit DLLs with 16-bit entry points (ADR-0138, `ne_lx_test`); the chart's 16-bit rows show how much of the 16-bit API is there.
- **GDB Remote Stub:** `--gdb <port>` enables GDB RSP over TCP — attach with `gdb`/`gef`/`pwndbg` for software breakpoints, single-step, and full register/memory access. Programs built with `-g` by GCC or clang get a debug companion from `lx-link`, so GDB debugs them at the source level, DLLs included (ADR-0102, ADR-0104).
- **Crash Dump Facility:** Structured crash reports on fatal VMEXITs — registers, stack, code bytes, and last 256 API calls written to `~/.local/state/warpine/warpine-crash-<pid>.txt` (`$XDG_STATE_HOME/warpine`).
- **Ring 3 (ADR-0113):** programs run at ring 3, as on OS/2, 32-bit and 16-bit alike: privileged instructions raise `XCPT_PRIVILEGED_INSTRUCTION`, and the processor keeps programs out of their page tables, their TSS and Warpine's descriptor tables (supervisor-only pages), and the API thunks are read-only. Each thread has its own TSS and ring-0 stack, and no API call writes Warpine's protected memory for a program.
- **A cgroup per session:** a session's processes share a systemd scope with a memory and a task limit (ADR-0116; 8 GB and 8192 tasks by default, `WARPINE_SESSION_MEMORY_MAX` / `WARPINE_SESSION_TASKS_MAX`, `WARPINE_CGROUP=off`), so one program cannot take the machine's memory or tasks.
- **No-execute memory:** a program's stack, heap and data cannot run as code (PAE paging with the execute-disable bit, ADR-0131); only its code objects and memory it allocates with `PAG_EXECUTE` can. `WARPINE_NX=off` turns it off for a legacy program that runs code from its data.
- **Landlock sandbox:** every Warpine process confines its own file access (ADR-0111): the drives and the session read-write, the system's files read-only, the rest of the home directory out of reach. `WARPINE_SANDBOX=off` turns it off; `warpine --sandbox-check <path>` shows whether a path is reachable.
- **System-call filter:** behind Landlock, a seccomp filter per process role (ADR-0124) refuses debugging other processes, new namespaces, `bpf` / `io_uring` / `userfaultfd` and similar kernel interfaces, administration calls and typing into the terminal; the desktop server cannot start programs or use KVM. `WARPINE_SANDBOX=off` turns it off too; `warpine --syscall-check guest|desktop-server` reports it.
- **Builtin CMD.EXE Shell:** Native Rust command shell. `cargo run -- CMD.EXE` opens it in a window on the PM desktop (same as any CLI app); `WARPINE_HEADLESS=1` falls back to the host terminal. Also intercepts `DosExecPgm("CMD.EXE")` from running OS/2 guests. No Open Watcom required. It follows OS/2's CMD syntax: `%name%` variables, `&` / `&&` / `||` on return codes, `^` escapes, pipes and `<` / `>` / `>>` (inside the drives) that OS/2 programs read and write too, and a `PATH` search; programs start in the shell's directory. Built-in commands: `DIR`, `CD`, `SET`, `PATH`, `PROMPT` (OS/2's `$` codes, ANSI colours), `ECHO`, `CLS`, `VER`, `TYPE`, `MD`, `RD`, `DEL`, `COPY`, `REN`, `MOVE`, `START`, `DETACH`, `HELP`, `EXIT`; commands group with `( … )`, and the programs of a pipeline run at the same time. Line editor with history (↑/↓). `.CMD` scripts in REXX (a first line starting with `/*`; Warpine's own interpreter: the language, conditions, streams on the drives, TRACE and common REXXUTIL functions; OS/2 programs embed it through `RexxStart` and the REXX API) or with OS/2's batch control: `ECHO ON` / `OFF` and `@`, `%0`–`%9` and `SHIFT`, `IF`, `FOR`, `GOTO`, `CALL`, `SETLOCAL` / `ENDLOCAL`, `PAUSE`.
- **Rust Guest Toolchain (Phase C):** Write OS/2 guest applications in Rust with `no_std`. Three standalone crates: `crates/warpine-os2-sys` (raw API bindings for DOSCALLS/VIOCALLS/KBDCALLS), `crates/warpine-os2-rt` (`_start` + panic handler + global allocator via `DosAllocMem`/`DosFreeMem`), `crates/warpine-os2` (ergonomic wrappers: `mod file`, `mod memory`, `mod thread`, `mod vio`, `mod process`). `samples/rust_hello` demonstrates a full Rust→LX binary with `cargo build` on the pinned nightly.
- **C and C++ from GCC and clang:** `os2.h` and the PM headers, a small C runtime, a C++ runtime with exceptions and RTTI, the `os2rc` resource compiler, the `os2msg` message compiler, `somidl`, a SOM IDL compiler writing C and C++ bindings (Open Watcom's SOM samples build from them), and `lx-link` making programs and DLLs from ELF objects, with resources and bound messages (ADR-0095–0105). Every C sample builds with either compiler, also pinned ones from a Podman image, and the integration tests pass with those builds as with Open Watcom's.
- **API Compatibility Report:** `warpine --compat` prints a module-grouped report of all implemented APIs with stub annotations.

## Architecture

[![Warpine architecture diagram](doc/architecture/warpine.svg)](doc/architecture/warpine.svg)

The diagram is generated from [`doc/architecture/layers.toml`](doc/architecture/layers.toml) and the module list of `src/` by `cargo run --bin gen_arch -- render`; a test keeps the two in step ([ADR-0021](doc/adr/0021-generated-architecture-diagram.md)).

| Directory | What it holds |
|---|---|
| `src/` | Warpine itself: the LX / NE parsers, the loader and vCPU threads under KVM, the API modules (`src/loader/`), the PM renderer (`src/gui/`), the desktop server (`src/desktop/`), and the tools `lx-link`, `os2rc`, `os2msg`, `somidl` and the generators (`src/bin/`) |
| `sdk/` | The SDK for GCC and clang: `os2.h` and the PM / SOM / TCP/IP headers, a C and a C++ runtime, the Workplace Shell and Interface Repository classes, `os2.mk` |
| `samples/` | OS/2 programs that test Warpine, built with Open Watcom (`make -C samples`) or GCC / clang (`samples/build_sdk.sh`); see [samples/README.md](samples/README.md) |
| `tests/` | Integration tests, golden pictures, the SDK layout check, resource and IPF test inputs |
| `crates/` | Rust guest crates (`warpine-os2-sys`, `-rt`, `warpine-os2`), outside the host workspace |
| `targets/` | `os2api.def` (every ordinal) and the Rust guest target |
| `doc/` | Developer guide, reference manual, ADRs, TODOs, the compatibility chart and the architecture diagram |
| `fuzz/`, `ci/`, `vendor/`, `githooks/` | Fuzz targets, the CI matrix and its runner, pinned third-party tools, the pre-commit hook |

The full module list is in the developer guide's [Module Structure](doc/developer_guide.md#module-structure).

See [doc/developer_guide.md](doc/developer_guide.md) for detailed internals documentation, [doc/reference_manual.md](doc/reference_manual.md) for the user reference manual, [doc/adr/](doc/adr/README.md) for the architecture decision records — why Warpine is built the way it is — and [doc/glossary.md](doc/glossary.md) for the OS/2 and Warpine terms they use.

## Prerequisites

- **CPU:** x86_64 with virtualization support (VT-x or AMD-V enabled).
- **OS:** Linux with KVM support (`/dev/kvm` must be accessible by the user).
- **Toolchain:** Rust 1.100.0 (Edition 2024), pinned in `rust-toolchain.toml`; `rustup` installs it automatically on the first `cargo` invocation.
- **Library:** `libsdl3-dev` — SDL 3, found through pkg-config (for the PM desktop, the VGA text window and audio).
- **Optional (for samples):** Open Watcom v2 — `./vendor/setup_watcom.sh` to vendor it (a pinned, dated snapshot whose SHA-256 the script checks before extracting). Snapshots built before 2026-08-11 lose `argv` and the environment of every OS/2 program (Open Watcom #1649); `./vendor/setup_watcom.sh --refresh` replaces such a snapshot, then rebuild the samples.

## Contributing

### Git Hooks

This repo ships a pre-commit hook that runs `cargo test`, `cargo clippy --all-targets -- -D warnings` (the test code is linted too) and, when `cargo-deny` is installed, the dependency policy of `deny.toml` (crates.io sources only, allowed licences, no banned crates) before every commit; releases also run `cargo audit` and `cargo deny check` (ADR-0066). Activate it once after cloning:

```bash
git config core.hooksPath githooks
```

The hook will abort the commit if any test fails or if there are clippy warnings. Where a user systemd instance is available it runs both inside a transient `systemd-run --user --scope` with hard caps (`MemoryMax` 24G, no swap, `TasksMax` 4096; override with `WARPINE_TEST_MEMORY_MAX` / `WARPINE_TEST_TASKS_MAX`), so a runaway test — for example a program that keeps starting Warpine processes — is stopped inside that scope instead of exhausting the machine. To run the tests by hand with the same caps:

```bash
systemd-run --user --scope -p MemoryMax=24G -p MemorySwapMax=0 -p TasksMax=4096 -- cargo test
```

## Getting Started

### 1. Build Warpine
```bash
cargo build
```

### 2. Build sample OS/2 applications
```bash
./vendor/setup_watcom.sh              # Download Open Watcom compiler (once; --refresh replaces an old snapshot)
make -C samples                       # All Open Watcom samples (what the integration tests run)
make -C samples/hello                 # Simple "Hello, OS/2!" CLI app
make -C samples/alloc_test            # Memory allocation test
make -C samples/pm_demo               # Presentation Manager GUI demo
```

### 3. Run an OS/2 binary
```bash
cargo run -- samples/hello/hello.exe        # CLI app (in a window on the PM desktop)
WARPINE_VIO=fullscreen cargo run -- samples/hello/hello.exe   # CLI app in the 640×400 text window
cargo run -- samples/pm_demo/pm_demo.exe    # GUI app

WARPINE_HEADLESS=1 cargo run -- samples/hello/hello.exe   # Terminal fallback
WARPINE_CODEPAGE=437 cargo run -- samples/hello/hello.exe  # Start in CP437 whatever the host locale
```

### 4. Run the builtin CMD.EXE shell
```bash
cargo run -- CMD.EXE                       # Interactive shell (in a window on the PM desktop)
WARPINE_HEADLESS=1 cargo run -- CMD.EXE   # Terminal/headless mode
cargo run -- CMD.EXE /C "ECHO Hello!"     # Run one command and exit
cargo run -- CMD.EXE /K "VER"             # Run one command then stay interactive
```

### 5. Run a VIO sample in a window
```bash
make -C samples/screen_test && cargo run -- samples/screen_test/screen_test.exe
```

### 6. Build and run a Rust guest binary
```bash
# Install nightly + rust-src (once):
rustup toolchain install nightly-2026-11-15 --component rust-src  # the dated nightly the guest crates pin

# Build and install the ELF-to-LX linker (once):
cargo build --bin lx_link && cp target/debug/lx_link ~/.cargo/bin/lx-link

# Build the sample Rust guest:
cd samples/rust_hello
cargo build \
  -Z build-std=core,alloc \
  -Z build-std-features=compiler-builtins-mem \
  -Z json-target-spec \
  --target ../../targets/i686-warpine-os2.json
cd ../..

# Run it:
cargo run -- samples/rust_hello/target/i686-warpine-os2/debug/rust_hello.exe
```

A C program builds the same way with an unmodified GCC or clang (ADR-0095): freestanding i386 ELF objects, linked by `lx-link`.
```bash
cargo build --bin lx_link
make -C samples/c_hello            # GCC; or: make -C samples/c_hello CC=clang
cargo run -- samples/c_hello/c_hello.exe
```

With the SDK (ADR-0096), a C program includes `<os2.h>` and the usual C headers, and links with the SDK's start-up code and runtime; `sdk/os2.mk` gives its Makefile the flags:
```bash
make -C samples/c_sdk_test         # builds sdk/build/gcc/ first; or CC=clang
cargo run -- samples/c_sdk_test/c_sdk_test.exe alpha '"beta gamma"'
cargo build --bin os2rc            # the resource compiler (ADR-0099)
cargo build --bin os2msg           # the message compiler (ADR-0105)
cargo build --bin somidl           # the SOM IDL compiler: C bindings (ADR-0122)
make -C samples/c_pm_test          # a PM program with a menu, a dialog and strings from c_pm_test.rc
cargo run -- samples/c_pm_test/c_pm_test.exe
```

Every C sample builds with either compiler (ADR-0101), and the integration tests can run those builds instead of Open Watcom's:
```bash
samples/build_sdk.sh gcc           # or clang: samples/build/<cc>/<sample>/
WARPINE_SAMPLES=gcc cargo test --test integration
./vendor/setup_compilers.sh        # pinned GCC and clang in a Podman image, by digest and snapshot date
CC_CMD=vendor/pinned/gcc OUT_TAG=gcc-pinned samples/build_sdk.sh gcc
ci/run.sh gcc                      # a CI matrix entry (watcom, gcc, clang) in the pinned image (ADR-0106)
CI_IMAGE_PULL=1 ci/run.sh gcc      # the same in the published image, pulled by the digest ci/image.digest pins
```

C++ works too, with exceptions and RTTI (ADR-0103): `os2.mk` gives `OS2_CXX` and `OS2_CXXFLAGS`, and a program links `libos2cxx.a` before `libos2c.a`. Exceptions pass between a program and its DLLs (ADR-0107), and an OS/2 exception handler may `throw`, so a trap unwinds the frames that trapped and runs their destructors (ADR-0110).
```bash
make -C samples/cxx_test           # g++; or CC=clang for clang++
cargo run -- samples/cxx_test/cxx_test.exe
```

### 7. API compatibility report
```bash
cargo run -- --compat
cargo run -- --licenses   # Warpine's licence and the built-in fonts' notices
```

### 8. Tracing

`RUST_LOG` controls log verbosity. `WARPINE_TRACE` controls output format:

```bash
RUST_LOG=debug cargo run -- samples/hello/hello.exe
WARPINE_TRACE=strace RUST_LOG=debug cargo run -- samples/hello/hello.exe  # strace-like
WARPINE_TRACE=json   RUST_LOG=debug cargo run -- samples/hello/hello.exe  # JSON lines
```

### 9. GDB debugging
```bash
cargo run -- --gdb 1234 samples/hello/hello.exe   # Start with GDB stub on port 1234
# In another terminal:
gdb -ex 'target remote :1234'                      # Attach with GDB
# A program built with -g by GCC or clang has a debug companion beside it
# (ADR-0102), which gives GDB its source lines, types and variables:
make -C samples/c_gdb_test && cargo run -- --gdb 1234 samples/c_gdb_test/c_gdb_test.exe
gdb -ex 'symbol-file samples/c_gdb_test/c_gdb_test.dbg' -ex 'target remote :1234' -ex 'break add_points'
# The DLLs' companions (gdbdll.dbg, gdbdyn.dbg) come from the stub (ADR-0104):
# `break scale_point` works too (with GDB 16, run `sharedlibrary` after connecting).
```

### 10. Run tests and lint
```bash
cargo test                        # 2732 unit tests (no KVM required)
cargo test --test integration     # 266 end-to-end tests (requires /dev/kvm)
cargo clippy --all-targets -- -D warnings  # Lint, test code included — must pass with zero warnings
```

## Status

| Phase | Description | Status |
|-------|-------------|--------|
| 1 | Foundation — LX parser, KVM loader, basic API thunks | ✅ Complete |
| 2 | Core Subsystem — memory, filesystem, threading, IPC, process management | ✅ Complete |
| 3 | Presentation Manager — window management, graphics, input, timers, SDL | ✅ Complete |
| 3.5 | Text-Mode Application Support — VIO/KBD console, command shell | ✅ Complete |
| 4 | HPFS-Compatible VFS — VfsBackend, HostDirBackend, EA, file locking | ✅ Complete |
| 4.5 | 16-bit Thunk Fix — VIO/KBD/MOU calls as direct 32-bit imports instead of 16-bit thunks | ✅ Complete |
| 5 | Multimedia & 16-bit — MMPM/2 audio baseline; NE parser + full 16-bit NE execution | ✅ Complete |
| 6 | SDL VGA Text Renderer — 640×400 CP437 window, CGA palette, blinking cursor | ✅ Complete |
| 7 | Application Compatibility — DLL loader chain (`DosLoadModule`, DLL initialization), case by case | 🔄 In progress |
| 8 | SOM / Workplace Shell — the SOM kernel runs Open Watcom's SOM samples and builds IBM-style classes; the WPS is not started | 🔄 In progress |
| 9 | WE (Warpine Executable) — a 64-bit platform with an OS/2-style API (new format + API set + Rust toolchain) | 🔮 Far future |

See [doc/TODOs.md](doc/TODOs.md) for the detailed roadmap and [doc/unverified.md](doc/unverified.md) for behaviour still to be checked against OS/2.

## License

This project is licensed under the GNU General Public License, version 3 or (at your option) any later version (GPL-3.0-or-later). See the [LICENSE](LICENSE) file for details. Third-party material under `vendor/` keeps its own licence: IBM Plex (SIL Open Font License 1.1) and GNU Unifont (GPL-2.0-or-later with the font embedding exception, or OFL 1.1). Warpine's own icons, pointers and sounds in [`assets/`](assets/README.md) are under [CC-BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) ([`LICENSES/CC-BY-SA-4.0.txt`](assets/LICENSES/CC-BY-SA-4.0.txt)).

Bundled third-party fonts keep their own licences: the IBM Plex families in [`vendor/ibm-plex`](vendor/ibm-plex) are © IBM Corp. under the SIL Open Font License 1.1 ([`LICENSE.txt`](vendor/ibm-plex/LICENSE.txt)), and GNU Unifont in `vendor/unifont` is dual-licensed under GPL-2.0-or-later with the GNU font embedding exception ([`LICENSE.txt`](vendor/unifont/LICENSE.txt)) and the SIL Open Font License 1.1 ([`OFL-1.1.txt`](vendor/unifont/OFL-1.1.txt)). Both are built into the `warpine` binary, and `warpine --licenses` prints their notices and licences.

The assets pack's icons and pointers are KDE's [Breeze Icons](https://github.com/KDE/breeze-icons) and [Breeze cursors](https://github.com/KDE/breeze/tree/master/cursors), © Uri Herrera, the KDE Visual Design Group and others, under the GNU LGPL, version 3 or later ([`assets/LICENSES/LGPL-3.0-or-later.txt`](assets/LICENSES/LGPL-3.0-or-later.txt); their SVG sources in [`assets/src/breeze`](assets/src/breeze), [ADR-0147](doc/adr/0147-breeze-icons-and-pointers.md)).

The guest crates in `crates/` are under the GPL too (version 3 or later), so OS/2 programs built with them are covered by the GPL ([ADR-0076](doc/adr/0076-guest-crates-stay-gpl-and-the-binary-carries-its-font-notices.md)).

## Trademarks

Warpine is an independent Free Software project. It is not affiliated with, endorsed by or sponsored by IBM, Microsoft, the Open Watcom project, the WINE project or any other company or project named here.

IBM, OS/2, Presentation Manager, Workplace Shell and IBM Plex are trademarks or registered trademarks of International Business Machines Corporation. Linux® is the registered trademark of Linus Torvalds. Windows is a trademark of the Microsoft group of companies. Other names are trademarks of their respective owners.

These names are used only to describe what Warpine is compatible with or built from. Warpine does not use IBM's logos or branding.


Warpine follows a near-clean-room policy: API behaviour is derived from public documentation and from the observable behaviour of applications built with Open Watcom, never from IBM binaries or their disassembly. Without IBM's binaries, each API is still implemented as a functionally equivalent implementation of its public specification, for source-level compatibility: programs written to the documented API and built with Warpine's tools work (ADR-0004 addendum). These are the sources the project draws on.

### Documentation

- [IBM OS/2 Toolkit Documentation](https://www.edm2.com/index.php/IBM_OS/2_Toolkit_Documentation) (EDM/2) — the *Control Program*, *Presentation Manager* and *Graphics Programming Interface* programming guides and references; the primary description of API semantics.
- KDE's [Breeze Icons](https://github.com/KDE/breeze-icons) and [Breeze cursors](https://github.com/KDE/breeze/tree/master/cursors), with their [SVG cursor format](https://github.com/KDE/breeze/blob/master/cursors/svg-cursor-format.md) — the assets pack's icons and pointers (ADR-0147).
- EDM/2's [DM_DRAGERROR](https://www.edm2.com/index.php/DM_DRAGERROR) — the answers a `DrgAcceptDroppedFiles` window gives a failed file.
- EDM/2's [FDM_ERROR](https://www.edm2.com/index.php/FDM_ERROR) — the file dialog presenting its own message when the reply is 0.
- The Warp 4.5 Toolkit's [`wpobject.h`](https://github.com/bitwiseworks/os2tk45/blob/master/h/wpobject.h) — the `RC_DROP_*` values `wpDrop` returns (ADR-0129 addendum); the WPS Programming Reference (`doc/references`, cited only) for `wpFormatDragItem`, `wpDragOver` and `wpDrop`.
- Open Watcom's IPF compiler, [`wipfc`'s `index.cpp` / `index.hpp` and `cell.hpp`](https://github.com/open-watcom/open-watcom-v2/tree/master/bld/wipfc/cpp) — the layout of an INF / HLP file's index (ADR-0132) and its escape sequences (ADR-0146).
- [OS/2 Site — INF collection](https://www.os2site.com/sw/info/inf/index.html) — IBM's *OS/2 Warp Command Reference* (`cmdref.inf`, 1996), read with Warpine's own INF reader for the CONFIG.SYS statements `THREADS=` and `MAXWAIT=` (ADR-0132 addendum), and the *Control Program Guide and Reference* (`cpgref.zip`) for `DosSetSignalExceptionFocus` refusing PM programs; kept locally, cited only.
- [IBM OS/2 Device Driver Development Kit](https://www.edm2.com/index.php/IBM_OS/2_Device_Driver_Development_Kit) (EDM/2) — lower-level system and driver documentation.
- [List of OS/2 Software Development Related Books](https://www.edm2.com/index.php/List_of_OS/2_Software_Development_Related_Books) (EDM/2) — index of further published material.
- [Open Watcom](https://github.com/open-watcom/open-watcom-v2) — the OS/2 headers and import libraries are the source of the ordinal table in [`doc/os2_ordinals.md`](doc/os2_ordinals.md), and its compiler builds the sample programs used as the test oracle.
- [IBM OS/2 Developer's Toolkit 4.5](https://github.com/bitwiseworks/os2tk45) (an unofficial copy of IBM's Toolkit) — its SOM headers (`somobj.idl`, `somcls.idl`, `somcm.idl`, `somapi.h`, `somcdev.h`) are the source of the SOM root classes' layouts ([ADR-0072](doc/adr/0072-som-root-class-layouts-from-the-toolkit.md)). They are only read, at a pinned commit; nothing from the Toolkit is copied, built or run.
- [IBM OS/2 Warp 4 Toolkit Documents 1](https://archive.org/details/ToolkitDocs1) (Internet Archive, reprinted with IBM's permission for OS2World and EDM/2) — the *System Object Model Programming Guide* and *Reference* and the *Workplace Shell Programming Guide* and *Reference*: the OS/2 descriptions of SOM and the Workplace Shell classes.
- [SOMobjects Developer's Toolkit Books, Version 3.0](https://archive.org/details/SOMobjectsDevelopersToolkitBooks/) (Internet Archive) — IBM's SOMobjects 3.0 *Programmer's Guide* and *Programmer's Reference* volumes (1996): SOM's concepts, initializers and the kernel at version 3.0, and the Interface Repository Framework (ADR-0145).
- [OS/390 V2R10 SOMobjects library](https://web.archive.org/web/20140106003410/http://www-03.ibm.com/systems/z/os/zos/library/bkserv/os390_r10pdf/#som) (Internet Archive's copy of IBM's page) — *SOMobjects Programmer's Reference, Volume 1* (SC28-1997) and *Messages, Codes and Diagnosis* (SC28-1996): the SOM kernel as IBM documented it for OS/390.
- [OS/2 manuals on bitsavers](https://bitsavers.org/pdf/ibm/pc/os2/) — IBM's OS/2 2.0 Technical Library (1992: *Control Program*, *Presentation Manager* and *Procedures Language 2/REXX* references), the Warp 3 *PM Programming Reference*, the *OS/2 Debugging Handbook* Redbooks, and the 1.1 / 1.2 *MS OS/2 Programmer's Reference*: the dates of the API compatibility chart ([`doc/compat/SOURCES.md`](doc/compat/SOURCES.md), [ADR-0033](doc/adr/0033-generated-compatibility-chart.md)).
- [IBM Toolkit 4.5 books on os2.kr](https://www.os2.kr/komh/os2books/os2tk45/) — the Toolkit 4.5 references as HTML (Control Program, PM, GPI, Workplace Shell, Unicode, Multimedia, TCP/IP, REXX, SOM): the Warp 4 dates of the chart.
- [OS/2 2.0 *System Object Model Guide and Reference*](https://archive.org/details/os2-2.0-som-1991) (Internet Archive, 1991) and the [*SOMobjects Base Toolkit Quick Reference*](https://archive.org/details/manualzz-id-40748) (Bull's AIX edition of IBM's SOM 2.0 reference) — the chart's SOM 1.0 and 2.0 kernel lists.
- [The Config.sys Documentation Project](https://www.edm2.com/index.php?title=CONFIG.SYS_-_Commands#THREADS) (EDM/2), IBM's Redbook [GG24-3730](https://www.os2.kr/komh/os2books/gg243730/249_L2_Exercise4MultipleThr.html) (os2.kr) and Arca Noae's [ArcaOS kernel errata](https://www.arcanoae.com/wiki/arcaos/kernel-errata/) — secondary sources for CONFIG.SYS's `THREADS=` (64 to 4095, 64 without the statement); IBM's *Command Reference* itself was not found online as text.
- [Keyboard Scan Codes](https://www.stanislavs.org/helppc/scan_codes.html) (HelpPC) — the PC BIOS's extended key codes (function, cursor and editing keys, with Shift, Ctrl and Alt) a terminal's keys become.
- [XTerm Control Sequences](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html) — the sequences a terminal sends for function, cursor and editing keys, and their modifier parameter.
- [GRIDINFO](https://www.edm2.com/index.php/GRIDINFO), [GRIDSQUARE](https://www.edm2.com/index.php/GRIDSQUARE), [CM_SETGRIDINFO](https://www.edm2.com/index.php/CM_SETGRIDINFO), [CM_QUERYGRIDINFO](https://www.edm2.com/index.php/CM_QUERYGRIDINFO), [CN_GRIDRESIZED](https://www.edm2.com/index.php/CN_GRIDRESIZED) (EDM/2) — the container's grid squares: their marks (`CMA_AVAIL` / `CMA_UNAVAIL`) for the `CMA_USER` arrangement, and the notification after the grid is resized.
- IBM's *IPF Programming Guide*, "Enabling Help for Applications" ([help tables in memory](https://www.os2.kr/komh/os2books/os2tk45/ipfref/228_L4_DefiningHelpTablesin.html), [as resources](https://www.os2.kr/komh/os2books/os2tk45/ipfref/229_L4_DefiningHelpTablesas.html), [help requests for a child window](https://www.os2.kr/komh/os2books/os2tk45/ipfref/237_L3_ProcessingHelpReques.html)), the PM Reference's [HELPTABLE](https://www.os2.kr/komh/os2books/os2tk45/pm4/571_L2_HELPTABLE.html), [HELPSUBTABLE](https://www.os2.kr/komh/os2books/os2tk45/pm4/568_L2_HELPSUBTABLE.html), [HK_HELP](https://www.os2.kr/komh/os2books/os2tk45/pm4/1554_L4_HK_HELPHelpHook.html) and [the Help item](https://www.os2.kr/komh/os2books/os2tk45/pm4/1608_L4_TheHelpItem.html) (os2.kr), and EDM/2's [HM_HELPSUBITEM_NOT_FOUND](https://www.edm2.com/index.php/HM_HELPSUBITEM_NOT_FOUND), [HM_EXT_HELP](https://www.edm2.com/index.php/HM_EXT_HELP), [HM_EXT_HELP_UNDEFINED](https://www.edm2.com/index.php/HM_EXT_HELP_UNDEFINED), [HM_KEYS_HELP](https://www.edm2.com/index.php/HM_KEYS_HELP), [HM_QUERY_KEYS_HELP](https://www.edm2.com/index.php/HM_QUERY_KEYS_HELP), [HM_HELP_INDEX](https://www.edm2.com/index.php/HM_HELP_INDEX), [HM_HELP_CONTENTS](https://www.edm2.com/index.php/HM_HELP_CONTENTS), [HM_SET_ACTIVE_WINDOW](https://www.edm2.com/index.php/HM_SET_ACTIVE_WINDOW), [HM_ERROR](https://www.edm2.com/index.php/HM_ERROR) and [WinCreateStdWindow](https://www.edm2.com/index.php/WinCreateStdWindow) — help tables and context-sensitive help (ADR-0143 addendum).
- EDM/2's [WinQuerySessionTitle](https://www.edm2.com/index.php/WinQuerySessionTitle), [WinQueryTaskTitle](https://www.edm2.com/index.php/WinQueryTaskTitle), [WinQueryTaskSizePos](https://www.edm2.com/index.php/WinQueryTaskSizePos), [WinStartApp](https://www.edm2.com/index.php/WinStartApp), [SAF](https://www.edm2.com/index.php/SAF) and [PROGDETAILS](https://www.edm2.com/index.php/PROGDETAILS), and the menu messages [MM_SETITEM](https://www.edm2.com/index.php/MM_SETITEM), [MM_SETITEMHANDLE](https://www.edm2.com/index.php/MM_SETITEMHANDLE), [MM_SELECTITEM](https://www.edm2.com/index.php/MM_SELECTITEM), [MM_QUERYITEMRECT](https://www.edm2.com/index.php/MM_QUERYITEMRECT), [MM_QUERYSELITEMID](https://www.edm2.com/index.php/MM_QUERYSELITEMID), [MM_QUERYDEFAULTITEMID](https://www.edm2.com/index.php/MM_QUERYDEFAULTITEMID) and [MM_SETDEFAULTITEMID](https://www.edm2.com/index.php/MM_SETDEFAULTITEMID) — session titles, start options and the menu item messages.
- EDM/2's [DrgAcceptDroppedFiles](https://www.edm2.com/index.php/DrgAcceptDroppedFiles), [DM_DRAGFILECOMPLETE](https://www.edm2.com/index.php/DM_DRAGFILECOMPLETE), [DM_DRAGERROR](https://www.edm2.com/index.php/DM_DRAGERROR), [DM_ENDCONVERSATION](https://www.edm2.com/index.php/DM_ENDCONVERSATION), [WinMessageBox](https://www.edm2.com/index.php/WinMessageBox) and [WinMessageBox2](https://www.edm2.com/index.php/WinMessageBox2) — accepting dropped files, and message boxes' help and modality.
- [WinQuerySysValue](https://www.edm2.com/index.php/WinQuerySysValue) (EDM/2) — the system values: `SV_SWAPBUTTON`, the double-click time and area (the system font's character width by half its height), and the menu roll-down / roll-up delays applying while the button is down.
- [KbdStringIn](http://www.edm2.com/index.php/KbdStringIn) (EDM/2) — the template a line's `cchIn` leaves for the next call's line-editing keys, and binary mode's two-byte extended keys.
- [VioPrtSc](https://www.edm2.com/index.php/VioPrtSc), [VioPrtScToggle](https://www.edm2.com/index.php/VioPrtScToggle), [VIOOVERSCAN](https://www.edm2.com/index.php/VIOOVERSCAN) (EDM/2) — print screen reserved for the session manager (`ERROR_VIO_SMG_ONLY`), the overscan (border) colour request.
- [QWERTZ](https://en.wikipedia.org/wiki/QWERTZ), [AZERTY](https://en.wikipedia.org/wiki/AZERTY), [QWERTY](https://en.wikipedia.org/wiki/QWERTY), [British and American keyboards](https://en.wikipedia.org/wiki/British_and_American_keyboards) (Wikipedia) — the German, Swiss German, French, Spanish, Italian, Swedish and UK key assignments of Warpine's own `KbdXlate` layout tables (ADR-0139).
- [KbdSetCustXt](https://www.edm2.com/index.php/KbdSetCustXt), [KbdSetFgnd](https://www.edm2.com/index.php/KbdSetFgnd), [KbdSetHWID](https://www.edm2.com/index.php/KbdSetHWID), [KBDHWID](https://www.edm2.com/index.php/KBDHWID) (EDM/2) — the per-handle translation table `KbdSetCp` takes back, the foreground keyboard's priority, the hardware ID's structure.
- [ICU's conversion tables](https://github.com/unicode-org/icu-data/tree/main/charset/data/ucm) (`ibm-942_P12A-1999`, `ibm-943_P15A-2003`, `ibm-1381_P110-1999`, `ibm-1386_P100-2001`; Unicode License) — the lead-byte ranges of IBM's DBCS code pages 942, 943, 1381 and 1386.
- [osFree](https://github.com/osfree-project/osfree) (BSD-3-Clause) — the `EXPORTS` of its `SOM/som/makefile` are the source of `SOM.DLL`'s ordinals 1–47, IBM's SOM 1.0 exports ([ADR-0070](doc/adr/0070-som-ordinals-from-osfree.md)). Only that list is used; osFree's SOM headers and kernel are not.

### Related projects

Other open-source efforts to run OS/2 software or reimplement its APIs, useful for comparison and as pointers to documentation:

- [osFree](https://github.com/osfree-project/osfree) — an open-source OS/2-compatible operating system; its SOM export list gives Warpine the SOM ordinals (see above).
- [2ine](https://github.com/icculus/2ine) — runs OS/2 LX binaries on Linux by loading them natively and reimplementing the APIs.
- [OS2Linux](https://github.com/OS2World/LINUX-SYSTEM-OS2Linux) — an earlier OS/2 API layer for Linux, preserved by OS2World.

Thanks to Martin Iturbide for collecting these references in [issue #1](https://github.com/hiroshiyui/warpine/issues/1).
