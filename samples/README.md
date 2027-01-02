# Sample OS/2 Applications

These are small OS/2 programs compiled with Open Watcom v2, used to test and verify Warpine's API emulation.

## Prerequisites

```bash
./vendor/setup_watcom.sh    # Download Open Watcom compiler (once)
```

Snapshots built before 2026-08-11 have a broken OS/2 start-up (Open Watcom #1649): programs get an empty `argv` and no environment.
`./vendor/setup_watcom.sh` warns about such a snapshot; `./vendor/setup_watcom.sh --refresh` replaces it, then rebuild the samples.

## Building

```bash
make -C samples              # Build every Open Watcom sample (rust_hello has its own steps)
make -C samples/<name>      # Build a single sample
```

The C samples also build with GCC or clang and the SDK (ADR-0101), into `samples/build/<cc>/<name>/` under the same file names; `WARPINE_SAMPLES=gcc` (or `clang`) makes the integration tests run those builds.
Samples that need Open Watcom's own syntax (`#pragma aux`, `_asm`, 16-bit `_Pascal` declarations) carry an equivalent for the other compilers behind `#ifdef __WATCOMC__`.

```bash
samples/build_sdk.sh gcc                     # every sample; or clang; or name samples after it
CC_CMD=vendor/pinned/gcc OUT_TAG=gcc-pinned samples/build_sdk.sh gcc   # the pinned compiler (vendor/setup_compilers.sh)
```

## Sample Applications

- **hello** — "Hello, OS/2!" smoke test *Calls:* DosWrite, DosExit
- **c_lang_test** — A program in English with translations into Taiwanese Mandarin and Japanese beside it (ADR-0236), built by GCC or clang (`make CC=clang`), as a WE program in UTF-8 (`make we`) and as a package (`make package`).
  The Mandarin translation is unfinished on purpose:
  run it with `--language zh_TW:ja:en_US`, and what is missing there is Japanese, and what is missing in both English.
  It prints its strings, menu, accelerator, dialog and messages, and a greeting that stands in its code; with the arguments `start ja_JP` it starts itself again in Japanese.
  8 ok/FAIL lines *Calls:* WrpQueryLanguages, WinLoadString, WinLoadMenu, WinLoadAccelTable, WinLoadDlg, DosSetProcessCp, DosGetMessage, WinStartApp
- **c_locale_test** — `<locale.h>` of the C library (ADR-0235), built by GCC or clang (`make CC=clang`), and as a WE program (`make we`):
  the C locale and C99's `strftime`, the user's six locales (run it with `--language zh_TW --country JP --codepage 1208`), and German:
  dates, a decimal comma in `printf`, `scanf` and `strtod`, sorting, `localeconv`, one category back in C, texts with broken characters.
  27 ok/FAIL lines; `--codepage 932` with the argument `932`: 4 for currencies that code page cannot write *Calls:*
  setlocale, localeconv, strftime, strcoll, strxfrm
- **c_sdk_test** — A program built with the C SDK (ADR-0096) by GCC or clang (`make CC=clang`):
  structure layouts, `argv` / `envp` / `getenv`, strings and `printf` (`%a` / `%A` too), conversions and 64-bit division, the heap, streams on a file, threads and a mutex, a continued exception,
  and the VIO calls in Pascal order (a hand-made Pascal call checks the callee removes its arguments), `printf` of doubles against correctly rounded results, `strtod` bit for bit and `<math.h>` within an ulp,
  its `float` functions within an ulp and `long double` ones to about 19 digits, C99's other math functions and classification macros, a per-thread `errno`, `DosProtect*`, `DosQuerySysState` / `DosDebug` / `DosFSCtl` as declared,
  `strtof` / `strtold` correctly rounded, `PRId64` and `<wchar.h>`'s functions, `fma` rounded once, the neighbours, `remquo`, `erf` and the gamma functions, `<fenv.h>`'s rounding modes and flags, the extended-attribute layouts;
  round nine T3:
  `sscanf`'s `%[` sets and step-back, `fscanf` from a file, `freopen` of a stream and of `stderr` (handle 2 kept), `tmpnam` and `tmpfile` (removed at its close), `strcoll` / `strxfrm`, `atoll`, `mblen`, `aligned_alloc`, `timespec_get`, `asctime` / `ctime`, `at_quick_exit`, `system`, `freopen` of stdin and failed `freopen`s giving their slots back; 114 ok/FAIL checks.
  Run it as `c_sdk_test alpha "beta gamma"`; `c_sdk_test tmp` runs only the temporary-file checks in TMP's folder (a package's own, `a_package_has_a_temporary_folder_of_its_own`) *Calls:*
  DosCreateThread, DosRequestMutexSem, DosRaiseException, DosOpen, VioSetCurPos, VioReadCellStr …
- **wap_hello** — A Warpine Application Package (ADR-0165, steps 1–6), built by GCC or clang:
  `wap_hello.exe` and `WAPGREET.DLL` (two exports the program imports); `make package` packs them with `pkg/WAP.TOML` into `wap_hello.wap` (the DLL in `LIB/`) with `wap build` and checks it with `wap verify`.
  Run on its own with the DLL beside it: 2 checks; run from the package (`warpine wap_hello.wap package`):
  the program and its DLL named by their paths in `C:\WARPINE\PACKAGES\org.warpine.samples.hello`, `argv[0]`, the manifest read there, a new file and a delete refused with `ERROR_WRITE_PROTECT`, and its data folder `C:\WARPINE\DATA\org.warpine.samples.hello` as the current directory, keeping `NOTE.TXT`;
  it starts `BIN\OTHER.EXE` (a copy of itself) and itself by their paths in the package, each checking its module name;
  Warpine's `C:\OS2` lists but refuses a new file and folder, CMD.EXE's redirection and `C:\TOOLS\WAP_HELLO.EXE` (outside the package, put there by the test,
  run as `write PATH`) write in the data folder but not in `C:\OS2` (also refused a new file in `C:\WARPINE`, another package's data, Warpine's system profile, `PrfReset` and the Workplace Shell's pipe,
  its user profile written in its data folder;
  and it starts `C:\TOOLS\WAP_HELLO.EXE listen`, a frame it finds in the switch list, whose `WM_USER` post is refused and `WM_DDE_TERMINATE` post arrives:
  31 checks); with `package enforced` (Landlock), 34: drive C readable, `C:\OUTSIDE.TXT` not writable, no Internet socket *Calls:*
  Started with `default` from a package whose manifest grants nothing, it probes the default sandbox as one set (ADR-0211 step 1:
  10 checks); packed with `pkg4/WAP.TOML`, a format-4 manifest, and started with `format4`, its named folders and loopback network (9 checks). `overrides`:
  the same package under the user's overrides from the host settings (ADR-0211 step 4: a denied named folder and network, an allowed folder; 5 checks).
  `wap_hello program` (6 checks) runs the plain program with a permissions file beside it (`WAP_HELLO.PERMISSIONS`, ADR-0211 step 6: one folder, no network):
  the grant, the drive outside it, `C:\OS2`, no socket, the user's profile.
- **bus_test** — The system message bus (ADR-0166, steps 1–2), built by GCC or clang:
  it starts a copy of itself as a service (`bus_test serve`, owning `org.example.calc` and `org.example.other`), then calls `Twice(21)` (42), `Describe` with a struct holding a long, a string and a sequence, `Fail` (its error by name), `Slow` (a timeout), and `Quit`, after which the service's `Bye` signal arrives:
  17 checks. `bus_test package`, run from a format-2 package whose `[bus]` talks to `org.example.calc` only, with the service running:
  names under its ID only, the listed name called but not `org.example.other`, and `C:\TOOLS\BUS_TEST.EXE probe`, which it starts, kept to the same policy:
  8 checks. `bus_test settings`, a PM program with the desktop server, hears `org.warpine.Settings`' `ColorsChanged` after `WinSetSysColors` (step 4): 4 checks.
  `bus_test activate`, with a package that `provides` `org.example.calc` in `C:\WARPINE\APPS` (this program as `CALCSVC.EXE`), has the call start it (step 5), and a name nothing provides not found:
  4 checks; `make we` builds it as a WE program (ADR-0189:
  its `any` values at x86-64's width, 17 checks) `bus_test broken` (ADR-0223) has the broker, then its launcher, killed under it:
  errors at once, a new link by `WrpBusOpen`, providers still started: 13 checks. *Calls:*
  `bus_test pkgcall` (ADR-0167 step 2), from a package, calls `org.example.calc` while nothing serves it, and the broker's launcher starts the package that provides it;
  `bus_test relaunch` calls `org.example.late`, whose provider (`LATE.WAP`, this program as `LATESVC.EXE`) ends at its first start, and is answered by the second, which the broker had the launcher make;
  `bus_test nsprobe`, run in a mount namespace of its own (`unshare`), is refused the bus (ADR-0169 step 2)
- **host_notify_test** — `WrpNotifyHost` (ADR-0171, ADR-0246), built by GCC or clang, a PM program, 32-bit and WE (`make we`):
  the summary required, a notification with and without a body, one with an icon and a handle that is no icon refused, one with actions whose choice and closing arrive as `WM_WRPHOSTNOTE` with the program's pointer, and bad action lists, a flag and a record too short refused, `ERROR_BUSY` past the session's 20 in 10 s; `none`:
  `ERROR_NOT_SUPPORTED` without a session bus or with `WARPINE_NOTIFICATIONS=desktop`; `nowhere`: `ERROR_GEN_FAILURE` with `host` and no bus; `one`:
  one notification, for `ci/check_desktop.sh host-notify`; `notifications_reach_the_hosts_desktop` runs it through the desktop server and with `WARPINE_DESKTOP=local` against a fake host bus
- **file_thread_test** — A thread's file I/O beside its others (ADR-0168), built by GCC or clang:
  a second thread waits in `DosRead` on `C:\SLOW.FIF`, a host FIFO the test feeds a byte 3 s later, while the main thread creates, writes, reads back, queries and deletes another file, all before the byte comes; then threads waiting on FIFOs whose other end never comes (`C:\IDLE.FIF` in `DosRead`, `C:\DEAF.FIF` in a write-only `DosOpen`) end when killed (ADR-0035, 12 checks) *Calls:*
  DosCreateThread, DosOpen, DosRead, DosWrite, DosSetFilePtr, DosQueryPathInfo, DosDelete, DosWaitThread, DosKillThread
- **som_bus_test** — An IDL interface over the bus (ADR-0166, step 3), built by GCC or clang from the bindings `somidl -s bus` writes for `calc.idl` (`example::Calc`, bus name `example.Calc`):
  a copy of the program serves an `example::Calc` object through the skeleton;
  the proxies call `Twice`, `Describe` (a struct with a string and a sequence, a string back), `Make` (a string and an enum, a struct back), `Fail` (an exception, an error back);
  a `nobus` method is unknown on the bus, arguments of another type are refused, and the service's `Bye` signal is carried out on an object of the caller's:
  13 checks *Calls:* `som_bus_cxx.exe` runs the same checks in C++ through `somidl -s xbus` (`calc_bus.xh`:
  member functions, the proxy class `example_Calc_BusProxy`)
- **c_msg_test** — `DosGetMessage` with Warpine's message files (ADR-0105), built by GCC or clang:
  `app.txt` compiled by `os2msg` and bound into the program by `lx-link`, `dsk.txt` read from `C:\MSGS` along CONFIG.SYS's `DPATH`; ids, insertions, two-line and prompt messages, a missing number and file, a foreign file, a short buffer, too many strings, a file by its path; the lines `DosPutMessage` makes; 14 checks *Calls:*
  DosGetMessage, DosPutMessage
- **we_cnr_test** — A container in a WE PM program (ADR-0188), GCC or clang:
  records and field infos allocated (`cb` `sizeof(RECORDCORE)` / `sizeof(FIELDINFO)`, chained), inserted with a `RECORDINSERT` / `FIELDINFOINSERT`, queried; `CNRINFO` set and queried, its title above 4 GB back whole;
  a record's text and a `SEARCHSTRING` above 4 GB; `CM_QUERYRECORDRECT`;
  the owner's `CN_EMPHASIS` (`NOTIFYRECORDEMPHASIS`), `CN_BEGINEDIT` / `CN_ENDEDIT` (`CNREDITDATA`, `ppszText` the record's `pszText`) and `WM_DRAWITEM` (`CNRDRAWITEMINFO`);
  `CM_SORTRECORD` calling the program's comparison with its records and `pStorage`, and `CM_FILTER` the filter, a `pStorage` above 4 GB given back whole;
  a second container given its `CNRINFO`, `RECORDINSERT`, `SEARCHSTRING`, `QUERYRECORDRECT`, `QUERYRECFROMRECT` and an array of record pointers from the reservation area; 27 checks (23 without the area) *Calls:*
  WinCreateWindow (WC_CONTAINER), WinSendMsg (CM_*), DosAllocMem (OBJ_ANY), WinInvalidateRect, WinUpdateWindow
- **we_xproc_test** — Two WE PM programs on the session's desktop server (ADR-0188), GCC or clang:
  the parent starts itself as a child, then `WinSendMsg`, `WinPostMsg` and `WinBroadcastMsg(HWND_DESKTOP)` give the child's window procedure two 64-bit parameters whole (desktop protocol 30), and the child's `MRESULT` past 32 bits comes back whole (protocol 31); 7 checks *Calls:*
  WinSendMsg, WinPostMsg, WinBroadcastMsg, DosExecPgm, DosAllocSharedMem, DosGetNamedSharedMem
- **we_pm_controls** — Dialogs, menus and controls in a WE PM program (ADR-0188), GCC or clang with os2rc:
  the frame's menu from the program's resources (`MM_QUERYITEM`), `WinQueryClassInfo`'s 64-bit window procedure, a pointer above 4 GB through `WinSetWindowPtr`, a menu command, `WinDlgBox` from a window procedure with a 64-bit dialog procedure (`WM_INITDLG`'s parameters, `LN_SELECT`, an owner-drawn list box's `WM_MEASUREITEM` / `WM_DRAWITEM`, a timer, `BM_CLICK`, `WinDismissDlg`'s result);
  message parameters of 64 bits (ADR-0188 addendum 2:
  sent and posted whole, an `MRESULT` above 4 GB, list box text above 4 GB, creation parameters above 4 GB, a broadcast refusing them to other programs; addendum 5:
  whole through a broadcast within the program and a send to a second thread's object window, whose `MRESULT` above 4 GB comes back whole); 27 checks, a handle posted to a list box, one broadcast to it and one set through a combination box among them; its icon 7 (pm_hidpi_test's `sizes.ico`) is read by `WrpLoadModuleIcon`'s unit test.
  Item handles are pointer-sized (ADR-0214):
  three list box handles (a pointer into the pool's window, one into the reservation area, a value that is no address) set, asked back and compared with `WM_DRAWITEM`'s `OWNERITEM.hItem`; a menu item's handle of 64 bits through `MM_SETITEMHANDLE` and `MM_QUERYITEM`'s 20-byte `MENUITEM`; a subclassed list keeps handles whole, and one of 32 bits that reads as a pool address as set.
  *Calls:*
  WinRegisterClass, WinQueryClassInfo, WinCreateStdWindow, WinWindowFromID, WinSendMsg, WinSetWindowPtr, WinQueryWindowPtr, WinDlgBox, WinSendDlgItemMsg, WinStartTimer, WinDismissDlg, WinDefDlgProc
- **we_tls_test** — Thread-local variables of a WE program (ADR-0248), from GCC or clang:
  first values, zeros and alignment in five threads; `errno` each thread's own; a DLL loaded while the threads run, freed and loaded again; one with more than there is room for, and one of the format's first version, refused; the stack protector ending a child *Calls:*
  DosLoadModule, DosFreeModule, DosCreateThread, DosGetInfoBlocks, DosExecPgm
- **cxx_tls_test** — C++'s `thread_local` objects in a WE program and its DLL (ADR-0248), by g++ and clang++: made at first use, destroyed newest first when the thread ends by itself, by `DosFreeModule` and by `exit` *Calls:*
  WrpAtThreadEnd (through the C++ runtime), DosKillThread, DosFreeModule
- **thread_end_test** — `WrpAtThreadEnd` (ADR-0248) at both widths (Open Watcom; GCC or clang with `we.mk`): which ends of a thread run its routines, their order, routines that add others or end the thread, the limit *Calls:*
  WrpAtThreadEnd, DosExit, DosKillThread, DosWaitThread, DosExitList
- **we_big_test** — A memory object of 4 GB and more in a WE program (ADR-0210), from GCC or clang:
  6 GB reserved as one block in the reservation area with Warpine's memory calls with 64-bit sizes, its run told whole by `WrpQueryMem` and bounded by `DosQueryMem`'s `ULONG`, pages committed at both ends and across its 4 GB mark, written, read and handed to other calls;
  committing all of it, sizes no area holds and 4 GB below 4 GB refused, 4 GB with `OBJ_ANY` given in the area; a second block of 8 GB; the calls at the places `DosAllocMem` has;
  in 32 ok/FAIL checks (skipped without the host's memory past 4 GB).
  Run with `commit` it tells how many gigabytes the host lets it commit, with `touch` it uses 3 GB and 64 MB at once (6 checks, needs `WARPINE_HIGH_MEMORY_FRAMES=5G`).
  Run with `buffers` it gives calls data and rooms of more than 1 MB in the area:
  named pipes, `DosListIO`, `DosPutMessage`, `DosMapCase`, searches, a profile, a title (20 checks) *Calls:*
  WrpAllocMem, WrpSetMem, WrpQueryMem, DosSetMem, DosQueryMem, DosFreeMem, DosQuerySysInfo, DosWrite
- **we_places** — The three-place test (ADR-0213), a WE program from GCC or clang:
  each call of `calls.inc` (generated from Warpine's table of WE calls by `src/loader/we_places.rs`:
  the calls that take their memory anywhere; `WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places` rewrites it) made three times, its pointers below 4 GB, in the pool's window (`OBJ_ANY`) and in the reservation area (`WRP_OBJ_AREA`), the three answers compared:
  the result, every byte the pointers name, and nothing written past them (each argument has a slot twice its data's size). `we_places`:
  the base modules' 196 calls (DOSCALLS, QUECALLS, NLS, MSG, UCONV) over a file, pipes, semaphores and timers of its set-up; `we_places pm`:
  PMWIN's, PMGPI's, the other PM modules' and WARPINE's 226 with a message queue, a window and a link to the bus.
  An ok / FAIL line a call, then `we_places: done, N calls, M succeeded, F failed`. `we_calls_answer_alike_at_three_places`
- **we_callin_test** — The calls Warpine makes into a WE program that no other WE sample checked (all of them are listed in `src/loader/we_calls_in.rs`):
  `WM_MINMAXFRAME`'s `SWP` from `WinSetWindowPos` and `WinSetMultWindowPos`, a subclassed frame's `WM_QUERYFRAMECTLCOUNT` / `WM_FORMATFRAME`, `WM_PRESPARAMCHANGED`, `WinSendDlgItemMsg`, the help hook,
  the message-control hook's seven arguments (the seventh on the stack), a message dispatched by interest, the journal-playback hook's `QMSG`, the check-message-filter, message-input and device-context hooks,
  the seven hook kinds Warpine calls for no program refused, `WM_DDE_INITIATE` / `WM_DDE_INITIATEACK` with a 64-bit `DDEINIT`, a notebook's `BKN_PAGESELECTED`, a user button's `BN_PAINT`,
  `WM_CREATE` for a notebook page's item from a template past 4 GB;
  29 checks.
  A notebook's `BKN_PAGEDELETED` with its `DELETENOTIFY` (20 bytes): the page's data, a pointer into the reservation area, whole (ADR-0214).
- **we_test_engine** — An input method engine for the tests (ADR-0215), not one to use:
  a WE DLL built on the SDK's `<wrpime.h>`, it converts four fixed words (one with twelve candidates), and hangs, crashes, ends, sends nonsense, or tries to start a program or to tell somebody what was typed (a file, a socket, the bus, a pipe, a queue, shared memory) when told to.
  `we_test_engine.exe`, of the same source, tries the interface itself (19 checks). Try it with `warpine --try-engine` *Calls:* GCC / clang (`lx-link --we`)
- **we_input_test** — The calls Warpine makes into a WE program that need the pointer's or the keyboard's input, or a control painted (`src/loader/we_calls_in.rs`), from a GUI script:
  `WM_CONTROLPOINTER`, `WM_INITMENU` / `WM_MENUSELECT` / `WM_MENUEND`, an owner-drawn menu item (its handle of 64 bits), slider and value set, the drag notifications of a container and a value set, both subclassed, `CN_ENTER`, `CN_CONTEXTMENU`, `WM_QUERYTRACKINFO`, `MLN_OVERFLOW`, `CM_PAINTBACKGROUND`, `WM_ERASEBACKGROUND`, and `WM_CREATE` for a dialog item of the program's own class;
  the drags' images, three controls' creation data and a menu's template in the reservation area *Calls:*
  GCC / clang (`lx-link --we`, `os2rc`)
- **dde_width_test** — One source built at both widths with the SDK:
  a 32-bit program initiates DDE with a WE one and the other way, each checking the `DDEINIT` it gets (16 bytes or 24, rewritten for its receiver); 4 checks each way.
- **we_pm_test** — A WE PM program (ADR-0188), built by GCC or clang with the SDK:
  a 64-bit window procedure called back for `WM_CREATE`, `WinSendMsg`'s `MPARAM`s and `MRESULT`, a posted message, `WM_PAINT` with GPI, the message loop with the 64-bit `QMSG`, `WM_DESTROY`;
  the standard dialogs and help with their 64-bit structures; refused calls failing as their module's do (0 with `PMERR_INVALID_PARAMETERS` for PM, 87 for DOS, ADR-0188);
  `DevOpenDC` and `SplQmOpen` with a 64-bit `DEVOPENSTRUC`, `GpiPolygons` with a 64-bit `POLYGON`; a code page changed and a destroy-window hook called System V (W2);
  the input, message-filter, send-message and journal-record hooks given their `QMSG` / `SMHSTRUCT` at 64 bits:
  a posted message seen whole and changed, one swallowed, `WinCallMsgFilter`, a send's `MPARAM`s whole, a posted `WM_CHAR` recorded (ADR-0188);
  `DrgAllocDragtransfer`'s 32-byte records, one posted by `DrgPostTransferMsg` with its `fsReply` cleared, `WinEnumObjectClasses`' chain of 24-byte `OBJCLASS` in `OBJ_ANY` memory;
  the C++ unwinder's two calls answering `ERROR_NOT_SUPPORTED` (ADR-0207);
  `WM_CREATE`'s 68-byte `CREATESTRUCT`, a procedure keeping its own text through a 40-byte `WNDPARAMS`, a subclassed entry field passing the message on through `WrpBuiltinWindowProc`; 51 checks;
  strings past 4 GB (a class's name, a window's text, an atom's name, ADR-0210), and records written there (rectangles, a window's position, `WinCreateStdWindow`'s client handle after `WM_CREATE` ran).
  A notebook page's data is pointer-sized (ADR-0214):
  the `BOOKPAGEINFO` is 108 bytes, and a pointer into the block and a value that is no address come back whole by the structure and by `BKM_SETPAGEDATA` / `BKM_QUERYPAGEDATA`.
  *Calls:*
  WinSetHook, WinReleaseHook, WinSetCp, DevOpenDC, SplQmOpen, GpiPolygons, WinInitialize, WinCreateMsgQueue, WinRegisterClass, WinCreateStdWindow, WinSendMsg, WinPostMsg, WinGetMsg, WinDispatchMsg, WinBeginPaint, GpiCharStringAt, WinEndPaint, WinDefWindowProc, WinDestroyWindow Round twenty-four:
  `WinCalcFrameRect` through a subclass that passes the message on and `WinQueryWindowText` on a subclassed control, their memory past 4 GB (ADR-0213 stage 5b).
  Round twenty-five:
  `GpiMove` / `GpiQueryCurrentPosition`, `GpiQueryTextBox`, `PrfQueryProfileString` and `DrgAddStrHandle` / `DrgQueryStrName` with their memory past 4 GB (stage 5c).
  Round twenty-seven:
  `WinPeekMsg`, `WinDispatchMsg` and `WinQueryClassInfo` with their `QMSG` / `CLASSINFO` past 4 GB, and `DevOpenDC`, `SplQmOpen`, `PrfQueryProfile`, `GpiPolygons` and `WinCreateHelpInstance` with their structures and what those name there (stage 6).
  Round twenty-nine:
  `WinSetFileIcon` with its `ICONINFO` and file name past 4 GB, `WinCreateWindow` with its control data and presentation parameters there (whole in `WM_CREATE`; a scroll bar's `SBCDATA`), `WinFileDlg` and `WinFontDlg` with their structures, a title and the family name's buffer there.
  Round thirty-four:
  a notebook page's `BOOKPAGEINFO`, a spin button's array, an MLE's transfer buffer with `MLE_SEARCHDATA`, a slider's scale text with a circular slider's SHORTs and `CSBITMAPDATA`, and `WinBroadcastMsg(BMSG_SEND)` to a built-in window, each below 4 GB and with all its memory in the area; 94 checks.
- **we_socket_test** — A WE program's sockets through TCPIP64 (ADR-0181), built by GCC or clang with the SDK's headers and C runtime as x86-64 code:
  LP64 record sizes, `inet_pton` / `inet_ntop`, `getaddrinfo`'s 48-byte records, a TCP exchange over 127.0.0.1 and (where the host has it) `::1` waited for with `poll`, `getnameinfo`, `SO_RCVTIMEO` and `select` with a 16-byte `timeval`,
  `sock_errno`'s `EWOULDBLOCK` / `EBADF`, `if_nametoindex` / `if_indextoname`, `gethostname`, the interface list with 64-bit `ifreq` / `ifconf` (`SIOCGIFCONF`, `SIOCGIFFLAGS`, `SIOCGIFMTU`);
  27 checks; with memory past 4 GB, datagrams sent from and received into buffers there, and addresses, options, `poll` records and names there (ADR-0210) *Calls:*
  socket, bind, getsockname, listen, connect, accept, send, recv, poll, select, setsockopt, getsockopt, close, getaddrinfo, freeaddrinfo, getnameinfo, gai_strerror, inet_pton, inet_ntop, if_nametoindex, if_indextoname, gethostname, sock_errno
- **c_socket6_test** — IPv6 for 32-bit programs, Warpine's extension of TCP/IP 4.0 (ADR-0181), built by GCC or clang with the SDK's headers:
  `inet_pton` / `inet_ntop` (RFC 5952's form), `in6addr_loopback`, `getaddrinfo` / `getnameinfo` / `freeaddrinfo` / `gai_strerror` and their errors, then (where the host has `::1`) `AF_INET6` TCP with `sockaddr_in6` and `IPV6_V6ONLY`, and an IPv4 datagram arriving at a dual-stack socket as a v4-mapped address; 21 checks *Calls:*
  inet_pton, inet_ntop, getaddrinfo, freeaddrinfo, getnameinfo, gai_strerror, socket, setsockopt (IPV6_V6ONLY), bind, getsockname, listen, connect, accept, send, recv, sendto, recvfrom, soclose
- **c_socket_test** — The TCP/IP calls through the SDK's socket headers, built by GCC or clang and linked by name (ADR-0123, ADR-0173):
  utilities, then a loopback TCP connection with `select` and `os2_select`, the interface list (`SIOCGIFCONF`, `SIOCGIFFLAGS`, `SIOCGIFMTU`), and TCPIP32's own calls; 35 checks *Calls:*
  inet_aton, inet_neta, inet_net_ntop, inet_net_pton, inet_nsap_addr, inet_nsap_ntoa, gethostbyname2, herror, hstrerror, tcp_h_errno1, sock_strerror, socketpair, send_file, accept_and_recv, os2_ioctl, __TCPFDIsSet,
  sock_init, socket, setsockopt, bind, getsockname, listen, connect, accept, writev, select (`FD_SET` / `FD_ISSET`), ioctl (FIONREAD, FIONBIO), readv, send, recv, sock_errno (SOCEWOULDBLOCK), soclose, inet_addr, inet_ntoa, inet_makeaddr, inet_netof / inet_lnaof, htons / ntohs, getprotobyname, dn_comp / dn_expand
- **pm_icon_library_test** — Warpine's icon library (ADR-0164):
  Breeze icons by name through `WrpLoadIcon` (WARPINE.11, by `DosQueryProcAddr`) at 32 and 16 pels (read back as the hot spot), an alias name, an unknown name failing with `PMERR_RESOURCE_NOT_FOUND`, `WinDestroyPointer`;
  the named packs by prefix, `tango:` and `oxygen:` (ADR-0194), at both sizes, an unknown pack failing; then a window of Breeze icons at both sizes and Tango's and Oxygen's at 32 for a golden picture (8 checks;
  `icon_library_gives_breeze_icons_by_name`, `gui_icon_library_matches_golden`) *Calls:*
  WrpLoadIcon, WinQueryPointerInfo, WinDrawPointer, WinDestroyPointer
- **wps_object_test** — The SDK's Workplace Shell root class (ADR-0129):
  `Note`, a class of the program's own in IDL over `WPObject` with its metaclass `M_Note`, built by `somidl` and GCC or clang with `libwps` — `wpclsNew` with a setup string (its own `TEXT` key, `^;`, `NODELETE`, `OBJECTID`, `DEFAULTVIEW`),
  the class's title and style, `wpInitData` / `wpclsInitData` once each, `wpScanSetupString`'s sizes, title and object-ID limits, save / restore through `wpSaveState` and `wpSaveString` / `Long` / `Data`, `wpAllocMem`,
  `wpDelete` refused then done, an object made by `somNew`;
  `Card`, a `WPAbstract`:
  stored with a handle, found by `WinQueryObject`, its ID not taken twice, changes saved, made dormant and awakened by `wpclsQueryObject`, removed by `wpFree`;
  `WinCreateObject` (made when asked for, the `CO_` flags), `WinSetObjectData` (also to an awake object), `WinDestroyObject`;
  the class registry (`WinRegisterObjectClass`, `WinEnumObjectClasses`, `WinDeregisterObjectClass`), a class loaded from its registered DLL (`WPSPLAIN.DLL`); the Drives folder (`WPDrives`, a `WPDisk` per drive, `WPRootFolder`);
  the File pages (subject, sizes, comments, flags) and the General page's Template box; the folder menu bar (`MENUBAR=YES`, Edit's Select all, Selected's Settings);
  a file's `WPDataFile` object (names, size, dates, `.TYPE`, renamed by its title, `.LONGNAME`, awakened from its EAs, deleted by `wpFree`), `WPTransient`;
  `WPFolder` (new folders and files by `wpclsNew`, `wpPopulate`, `wpQueryContent`, `wpContainsFolders`, `wpQueryFolder`, `wpclsQueryFolder`, a tree deleted, a taken name numbered `Name (2)`); `save` / `load` arguments:
  one process stores a card and has another created without making it, the next finds and makes them; views:
  a Note view opened by wpViewObject, switched to when asked again, a second with concurrent views on, all closed by wpClose, its record's in-use emphasis, icons;
  wpCopyObject (a Note with its state, a file into another folder) and wpMoveObject (a file, a folder with its objects), with the refusing styles;
  a file object's handle (wpQueryHandle, WinQueryObject of its name, WinQueryObjectPath back, wpclsQueryObject);
  the object pop-up menu (wpDisplayMenu with wpFilterPopupMenu and Note's items from note.rc through wpModifyPopupMenu / wpInsertPopupMenuItems, wpMenuItemSelected);
  folder views (icon, tree, details) of a directory, the objects behind the records (OBJECT_FROM_PREC, wpQueryCoreRecord), Enter opening a subfolder, wpClose;
  WPProgram (setup keys, details, stored and awakened, running this program twice, wpClose ending both, the end of a run noticed);
  WPShadow (titles, icon, stored and awakened, SHADOWID, shadows of shadows, refusals, Delete) and WPDesktop (<WP_DESKTOP> made on first request, a folder's shadow on it opening the folder);
  a file handle following moves and a directory rename, a folder copied with its tree; copies onto a taken name numbered (`list (2).txt`, `list (3).txt`, `A (2)`);
  a program's own `DosMove` of a file and of a directory, the file handles following (`WinQueryObjectPath`, `WinQueryObject` of the new name);
  the pop-up menu's Copy, Move and Create shadow through the folder picker (found by its class, a folder chosen in its tree, OK or Cancel); the open-view and title-bar menus, Select all / Deselect all and Refresh;
  the details view's class columns, a file's size read from its record; views sorted by title, a tree filling in as it is expanded, the system folders (`<WP_START>` made with `<WP_OS2SYS>`, `<WP_NOWHERE>`, `<LOCATION_DESKTOP>`);
  `wpIdentify`, icon positions stored in `.ICONPOS` when the icon view closes and put back when it opens, `ICONPOS=x,y`, the next icon position;
  help (`wpclsQueryDefaultHelp`, `wpSetDefaultHelp`, `HELPPANEL=` / `HELPLIBRARY=`, kept with the state, `wpDisplayHelp` and the Help item showing a panel of `WPHELP.HLP` in a help window, `HM_DISPLAY_HELP` by number and name, `HM_DISMISS_WINDOW`, `HMERR_*`);
  Settings notebooks (the page size; a Card's Window and General pages:
  `HIDEBUTTON=` / `MINWIN=` / `CCVIEW=`, the hide button, a hidden minimized view, Undo, Default, a title typed, kept with the state; Note's own dialog page with no Window page, `BKA_LAST`, Help and Undo on it, `OBJSTYLE_NOSETTINGS`;
  a program's Program page; a folder's Sort page, `wpQuery/SetFldrSort`, `DEFAULTSORT=` / `ALWAYSSORT=`;
  a sort for each view, `wpQuery/SetFldrSortClass` with `Note`'s own Text column sorted backwards by its `pfnSort`, the class and the details view's field restored from a state EA;
  `WinSetFileIcon` writing, refusing and clearing a file's `.ICON` EA, `WinSaveObject`) drag and drop:
  `wpFormatDragItem`, a folder's `wpDragOver` / `wpDrop` moving and copying a file, a view's `CN_DRAGOVER` / `CN_DROP` showing it where it was dropped, a file of another program copied in, a selection dragged;
  a file dropped on a program object and on its shadow starting the program with the file's quoted name in place of `%*` (`dropped` mode writes into it);
  a menu resource's submenu carried as a cascade, the Help item a conditional cascade of Help index and General help;
  data files opened with their associated program, matched by a name filter or by type (`wpQueryAssociatedProgram`), and through the Open as submenu;
  a folder's View, Include and Background pages (`wpSetFldrAttr`, `ICONVIEW=`, name filters, `wpSetFldrBackground`, `BACKGROUND=`, a tiled `.BMP` and a PNG filling the view (`,F`) behind the icon view, drawn by Warpine from the container's `WRP_PP_BACKGROUNDIMAGE` and `PP_BACKGROUNDCOLOR`, ADR-0208, junk state refused;
  the session's desktop showing `wallpaper-07.png` until its background is set, the page's Default giving it back);
  a data file's Menu page (its own associations, `*pulHowMatched` 0, first in Open as, kept in its EA, Remove, Default, malformed handles skipped); a disk's Check disk item and report;
  icons from Warpine's icon library (folders, the desktop, the Drives folder, disks, data files by `.TYPE` and by extension, ADR-0164); packages (ADR-0165):
  a `.WAP`'s manifest icon or its own icon file, and a signed package's Settings Package page (ID, program, the signer's fingerprint); `dragview` mode:
  two folder views for a scripted button-2 drag; details columns while two threads opening details views at once, of files and of two of the program's classes with a common parent; a drag item refused once its object went;
  a printed line ended between characters; objects added to a folder's content (`wpAddToContent`, a data file and a folder made there) showing in its open icon and tree views;
  a folder's details class (`DETAILSCLASS=`, `wpSetFldrDetailsClass`:
  its columns, Note's Text drawn by its `pfnOwnerDraw`, other objects without its data) and Include criteria (`Text > abcd` by Note's `pfnCompare`, `and` / `or`, sizes, name patterns, dates, junk refused); the tree and details View pages, `TREEVIEW=` / `DETAILSVIEW=` / `ICONVIEW=INVISIBLE` and the views' fonts (`viewpage [N]` mode:
  a tree view beside a folder's Settings notebook turned to page N, for a screenshot); key phrases (`.KEYPHRASES`) and the history (`.HISTORY`) on File page 3, page numbers, an icon file typed on the General page;
  RLE8 / RLE4 backgrounds behind the icon, tree and details views, a stream said to run past its file read within it, a colour table shorter than 2^bits (`cclrUsed`) taken;
  the Desktop's Archive page, archives made (three kept) and one put back; an abstract object dragged from another process copied and shadowed by its handle, not moved nor put in the Trash Bin;
  a folder's Menu page and the system-wide menu bar setting (archives that cannot be made costing no other, a read-only `CONFIG.SYS` archived and put back; key phrases the page cannot hold whole kept; Find...
  taking the file picked); a recorded and saved metafile printed on one page by `wpPrintMetaFile`, another `.MET` file printing nothing (ADR-0212 step 4)); a drag's source making a file in a folder, discarding and printing its objects itself (`WPPrinter`) (691 checks, also run as `wps_object_test_checked.exe` over the checked libwps, `$(OS2_LIBWPS_CHECKED)`, whose `brokencheck` mode must stop at an object listed as holding a lock it was never given:
  libwps's invariants (`wrp_wps_check_invariants`:
  live objects in every list and view, lists linked both ways, lock counts covering listings) after each group of checks, junk `.ICONPOS` EAs and `WrpWPS:Locations` records refused or read up to the junk;
  the LaunchPad's buttons set up, added and removed, its bar an open view that `wpClose` closes, drawn again only when a button shows something else;
  the Trash Bin, a file and an abstract object trashed, restored and emptied, a trashed file's spoiled origin EA refused; an open view's title following `wpSetTitle`;
  an abstract object leaving its folder's content when freed, two threads asking for one file's object, or awakening one abstract object, at once getting the same one, and broken object records, state EAs and `.TYPE` EAs refused or ignored, ADR-0191);
  `make we` builds it as a WE program with `$(OS2_WE_LIBWPS)` (ADR-0189; its `save` / `load` modes are tested), and over the checked WE classes as `wps_object_test_we_checked.exe` *Calls:*
  wpclsNew, wpSetup, wpScanSetupString, wpSaveString, wpRestoreString, wpDelete, wpFree, wpclsQueryObject (libwps), WinQueryObject, WinCreateObject, WinSetObjectData, WinDestroyObject, WinRegisterObjectClass, WinEnumObjectClasses,
  WinDeregisterObjectClass, wpclsQueryObjectFromPath, wpPopulate, wpQueryContent, DosSetPathInfo (EAs), DosQueryPathInfo (level 5), DosMove, wpDisplayHelp, HM_DISPLAY_HELP, wpInsertSettingsPage, wpSetFldrSort;
  the General page names a package that made an object (ADR-0170 step 4)
- **wps_dll_test** — A Workplace class in a DLL of its own (ADR-0162):
  the program and `WPSMEMO.DLL` (`Memo`, derived from `WPAbstract`, its `wpSetup` setting the title from a `TEXT` key) both link `WPSCLS.DLL`, the SDK's Workplace classes as a DLL, so the process has one `WPObject`;
  the program registers `Memo`, creates one and asks for it, and `libwps` loads the class from its DLL (8 checks; GCC / clang); `make we` builds all three as WE modules into `build/we`, over the WE `WPSCLS.DLL` (ADR-0189) *Calls:*
  WinRegisterObjectClass, WinCreateObject, wpclsQueryObject, somFindClsInFile, WinSetObjectData, WinDestroyObject, WinDeregisterObjectClass
- **wps_shell_test** — The Workplace Shell process (ADR-0162):
  a program linking no Workplace classes creates, changes, opens (Settings) and destroys a `Memo` (`WPSMEMO.DLL`, registered) through `WPSHELL.EXE` over `\PIPE\WARPINE\WPS`, moves, copies and shadows a file into folders there, has it save an object (`WinSaveObject`, now and deferred;
  a destroyed one not), and finds the installed Text Editor's and a dropped-in package's (ADR-0165) program objects in Productivity; `early` records one before any shell runs, which the shell makes at its start;
  `ondemand` has `WinOpenObject` start the shell; `junk` sends the shell's pipe malformed requests (too short, a string past the end, an unknown operation, past the buffer, empty), each answered 0, and the shell serves on (ADR-0191 rule 7);
  `bus` calls the shell's bus services (ADR-0166, step 4) through the proxies of `sdk/include/wrpsvc.idl`:
  a notification, the desktop opened, no object, no file, `RecordSession` refused to a program outside packages (ADR-0199); `buspkg`, run as the test's package (ADR-0170 steps 1–3:
  its own shadows and a program object of its own program, nothing else, also through its own `WinCreateObject` …;
  no rename of a granted file through its shadow's title, and its shadow of a file opened only as `OpenFile` would), has its notification marked with its ID, its `NotifyEx` with two actions answered with an id whose `ActionInvoked` and `Closed` reach it alone (a copy of it, `buslisten`, subscribed too, hears neither;
  ADR-0171 addendum) and malformed lists answered 0 (`busaction` / `busclose`:
  in the Shell's own window, its first button pressed or its close box clicked by the test's script), `buschoose` its file's "Open with" window (the script choosing, ADR-0167), `busfile` / `busfilekept` the file portal (ADR-0211 step 3:
  its `WinFileDlg` shown by the Shell, the script keeping and picking a file outside its grants, which it reads and writes, and opens again in a later run),
  the test packing it once more with `network = "server"` for the dangerous-grants question (ADR-0211 step 5), its `RecordSession` FALSE with no Shut down recording and refused for a program not its own,
  OS/2 1.x's program list read back through the Shell (`PrfAddProgram`, `PrfQueryDefinition`, `PrfQueryProgramTitles`, ADR-0170), and is refused any object (`org.warpine.Shell.Denied`),
  files outside its data folder and its read grant `C:\DOCS` (`..` and a host link out of it too), a script, and a file no program in `C:\WARPINE\APPS` opens,
  but opens a file of its type in its data folder and in `C:\DOCS` with its own program (ADR-0167 step 3:
  started as `wps_shell_test X.SHTEST`, it notes the file in its data folder); `mark` then `busrecord`:
  while the profile is marked as at Shut down, the package's programs share four session records; `bus` again with no shell running starts one (activation, step 5) (16 + 3 + 4 + 5 + 11 checks; GCC; the test reads the shell's log) `dies` (ADR-0223) has the shell killed while it carries out calls, then the bus's broker:
  errors at once, a new shell for the next call, the same shell on the new bus: 9 checks. *Calls:*
  WinRegisterObjectClass, WinCreateObject, WinSetObjectData, WinOpenObject, WinMoveObject, WinCopyObject, WinCreateShadow, WinDestroyObject, WinQueryObject
- **som_ir_test** — The SOM Interface Repository (ADR-0145), built by GCC or clang:
  `zoo.idl` written into `zoo.ir` by `somidl -s ir`, read beside the SDK's `som.ir` through `SET SOMIR=` by the SDK's `libsomir` — `somInterfaceRepository` (NULL, then a new `Repository`), `lookup_id`, an `InterfaceDef`'s id, base interfaces,
  instance data and modifiers, `lookup_modifier`, contents by kind (operations with the accessors, attributes), inherited contents from `som.ir`, an operation's description (result, mode, context, parameter modes and types, exceptions),
  `within`, oneway, `describe_interface`, `release_cache`, `lookup_name` at one and all levels, a definition both files hold found once, constants, `describe_contents` with a limit,
  `somLocateClassFile` giving a class's `dllname` or else its name (38 checks);
  `som_ir_dyn`, linking no `libsomir`:
  `somInterfaceRepository` loading `Repository` from `SOMIR.DLL` on the `LIBPATH`, `lookup_id` called by name, `somFindClass` loading `AttributeDef` through its `dllname` (5 checks);
  `som_ir_test loops` writes repository files whose modules contain each other or themselves, one cut short and one whose record count runs past its end, and looks names up through them (6 checks);
  `make we` builds it as a WE program with `$(OS2_WE_LIBSOMIR)` (ADR-0189, 38 checks), and `som_ir_dyn_we.exe` over the WE `SOMIR.DLL` (5 checks, ADR-0189) *Calls:*
  RepositoryNew, Repository_lookup_id, Repository_lookup_modifier, Container_contents, Container_lookup_name, Container_describe_contents, Contained_describe, Contained_within, InterfaceDef_describe_interface, _get_somInterfaceRepository
- **c_som_test** — SOM from GCC or clang with the SDK's `som.h` (ADR-0122):
  the data exports through `WrpSomDataExport`, and Warpine's initializer protocol — a diamond whose classes each initialize once, ancestors first, and are destroyed in the reverse order;
  a class that inherits its initializer, which hands the walk to `SOMObject`'s; a multiple-inheritance merge;
  then `somRenew`, method data and member tokens, `somCastObj` / `somResetObj`, `somGetInitFunction`, `somMainProgram` and the `SOM_Test` macros; then TypeCodes (ADR-0128):
  sizes and alignments against the compiler's own `sizeof` / `__alignof__`, parameters as an `any`, the Bounds exception, copies, constants and `TypeCode_print`; `somCheckArgs` and `somConstructClass`;
  an object `somRenew` puts in `DosAllocMem(OBJ_ANY)` memory, above 4 GB in a WE program, given back there and seen there by its class's initializer;
  and SOM calls with their memory anywhere, in the reservation area in a WE program:
  a class named and derived from there, an object of more than a kilobyte placed there, `somDataResolve` in it, an id from a string there, a `somVaBuf` and a `va_list`'s target there, a string there printed (round twenty-nine:
  `somSetException`, `somDispatch` / `somApply` of a root method with their result's place, the TypeCode calls and `somBuildClass` from static class information, their memory anywhere (a WE program's in the reservation area); 66 checks);
  `make we` builds it as a WE program, SOM's structures in 8-byte words and TypeCodes at LP64's sizes (ADR-0189) The routines a program replaces (both widths):
  `SOMOutCharRoutine`, `SOMError`, `SOMMalloc` / `SOMFree`, `SOMClassInitFuncName`, `SOMLoadModule` / `SOMDeleteModule` with a handle of the token's whole width, a class's own `somDumpSelfInt` and a class manager's own `somLocateClassFile`; sizes no heap has, those that read as an address among them, calling `SOMError`, and values whose low half would pass for another; 80 checks.
  *Calls:*
  somNew, somFree, somInitMIClass, somOverrideSMethod, WrpSomDataExport, WrpSomInitCtrlNew, WrpSomInitCtrlFree, TypeCodeNew, TypeCode_*, WrpTypeCode_parameter, WrpTypeCodeConstant
- **som_idl_test** — Classes declared in SOM IDL (`counter.idl`), bound by `somidl`'s C emitters at build time and built by GCC or clang (ADR-0122):
  instance data, a class derived from another, an override calling its parent's, out arguments, the class's version, and initializers / destructors in Warpine's protocol; stage S3's two parents, `directinitclasses`, an `init` method and copy / assign; stage S4's exceptions through the `Environment`, a union and an `any`; dynamic dispatch (ADR-0126):
  `_somDispatch` varargs and va_list, `somDispatchL`, `somApply` through a generated apply stub and on a root method, `somClassDispatch`, `somVaBuf_*` and `somvalist*Target`, a short / float / double method with a double result; the class manager:
  the registered classes, `SOM_SubstituteClass(Counter, Doubler)` (lookups and `CounterNew` then give Doublers) and `somMergeInto` to a second class manager (59 checks);
  with Open Watcom's tree present, also its `hello`, `animals` and `hellocpp` samples, their C and C++ sources unchanged, from generated bindings;
  `somDispatchD` (SDK guest code) giving a dispatched method's `double`, from a `va_list` and from varargs, and 0.0 for an unknown method;
  a dynamic method (`somAddDynamicMethod` with the Reference's apply stub) found by `somFindMethod` (FALSE:
  not static), answered by `somRespondsTo`, dispatched on the class and on a subclass made earlier, and a subclass's static method of the same name winning;
  `make we` builds the classes and program as a WE program, the apply stubs reading a System V `va_list` (ADR-0189); `somGetClassData` giving the class's `CounterClassData`, then the structure `somSetClassData` set;
  `somDispatch` and `somApply` through an apply stub with the result's place, method data and arguments anywhere (73 checks) *Calls:*
  somBuildClass, somDataResolve, somParentNumResolve, somNew, somFree, somCheckVersion, somDispatch, somClassDispatch, somDispatchL, somApply, somGetMethodData, somVaBuf_create / _add / _get_valist / _destroy, somvalistGetTarget / SetTarget, somSubstituteClass, somMergeInto, _get_somRegisteredClasses, _get_somInterfaceRepository, somGetClassData, somSetClassData
- **c_pm_test** — A PM program built with the SDK's `pm.h` (ADR-0097) by GCC or clang:
  structure layouts, a frame and client, the message loop, window procedures called back on an aligned stack, sent and posted messages, a timer, window words and text, rectangles, atoms, GPI drawing read back with GpiQueryPel, regions, transforms, text alignment, window enumeration, accelerator tables; and its resources from `c_pm_test.rc`, compiled by `os2rc` (ADR-0099):
  the frame's menu and accelerators, a dialog run by WinDlgBox, a string, RCDATA; the other PM modules' structures and calls (profiles, the switch list, drag string handles and DRAGINFO, help); ends itself; 54 checks *Calls:*
  WinCreateStdWindow, WinGetMsg, WinSendMsg, WinPeekMsg, WinStartTimer, WinAddAtom, GpiBox, GpiQueryPel, GpiQueryFontMetrics …
- **c_gdb_test** — A C program and two DLLs built with `-g -O0` by GCC or clang (ADR-0102, ADR-0104); `lx-link` writes a `.dbg` for each, and the integration test debugs them with GDB through `warpine --gdb`:
  a breakpoint on a function, its source line and arguments, a structure through a pointer, `finish`, a global; breakpoints in `gdbdll.dll` (imported) and `gdbdyn.dll` (`DosLoadModule`), whose companions come from the stub's library list; run as `c_gdb_test spin` it loops in its own code until a debugger releases it, for the test that interrupts it (ADR-0104) *Calls:*
  (GDB stub)
- **cxx_test** — C++ built by g++ or clang++ with the SDK's C++ runtime (ADR-0103, `make we` builds it again as `cxx_test_we.exe`, a WE program, with the runtime as x86-64 code and the same checks, the DLL as `CXXWE.DLL`, a WE DLL, ADR-0109, ADR-0198):
  static constructors and destructors, new / delete, virtual calls, typeid and dynamic_cast, exceptions through three frames with destructors, rethrow, catch by base and by pointer, std::bad_alloc and std::bad_cast, a static local, an exception on a second thread, an exception passing a DosSetExceptionHandler registration (whose handler is called with EH_UNWINDING, then leaves the chain);
  an access violation an OS/2 handler throws as a C++ exception, caught above the frames that trapped after their destructors ran, three times over (ADR-0110);
  exceptions between the program and `cxxdll.dll`, a C++ DLL with its own runtime (ADR-0107):
  thrown and caught both ways, through a DLL frame's destructor, rethrown, 200 in a row, both uncaught counts, `getenv` in the DLL; 47 checks.
  `cxx_test uncaught` ends through std::terminate with exit code 3 *Calls:* DosSetExceptionHandler, DosCreateThread, DosWaitThread, DosAllocMem …
- **cxx_callback_test** — C++ exceptions through Warpine's calls into a program (ADR-0207), built by g++ or clang++:
  thrown in a window procedure (`WinSendMsg`, `WinDispatchMsg`, a send inside another procedure) or a message-filter hook (`WinCallMsgFilter`) and caught by the API's caller, destructors run, later sends answered;
  thrown in a DLL's `_DLL_InitTerm` (`cbinit.dll`, `cbinitwe.dll`, its `__dll_initialize`) and caught around `DosLoadModule`, which leaves no handle;
  thrown in a DLL's termination (`cbterm.dll`, `cbtermwe.dll`, its `__dll_terminate`) and caught around `DosFreeModule`, the module freed all the same; the unwinder's calls outside a callback refused;
  thrown in `WM_DESTROY` and caught around `WinDestroyWindow`, the frame and its client gone; the calls with work left, finished by Warpine:
  thrown in a message box's loop (`WinMessageBox`), a dialog procedure (`WinProcessDlg`, `WinDlgBox`, `WM_INITDLG` in `WinLoadDlg`;
  the dialog from `cxx_callback_test.rc`), the hooks of `WinSetMsgInterest`, `WinSendMsg`, `WinGetMsg` and `WinDrawText`, and an owner's `BN_PAINT`, each with what follows (the owner enabled, the next dialog made, the hook called again);
  in `more_calls.cc` a container's sort and filter functions, a dialog within a dialog, a system-modal box, an owner's `WM_MEASUREITEM` and `WM_DRAWITEM`, and a thread that ends in a dialog's procedure;
  `make we` builds it as a WE program too.
  55 checks. `pair` (`two_programs.cc`, 22 checks, under a script that drags):
  with a second program, a throw in the source's and in the target's `DM_DRAGOVER`, in messages that arrive during `DrgDrag`, `WinMessageBox` and a send of the program's own, in a message filter of `WinTrackRect`, and a program ended in its drag.
  `refused` (32-bit): thrown in a REXX program's external function, ending through `std::terminate`
- **pm_longjmp_test** — Calls into a program that it leaves by `longjmp` (ADR-0110, 12 checks, `we.mk` builds it as a WE program):
  a window procedure and an exception handler left 600 times are still called, a dialog left that way is gone and its owner enabled, and a procedure that returns after a `longjmp` returns to its caller *Calls:*
  WinSendMsg, WinDlgBox, DosSetExceptionHandler, DosRaiseException
- **api_abuse** — Every stable call and every message to a window made with wrong pointers, sizes, handles and flags (ADR-0244), built by GCC at both widths as `api_abuse*.exe` and, for PM's calls, `api_abuse_pm*.exe`:
  one by one, in a random order, from four threads, with the tables full, and killed at any moment; its witness runs beside it and must notice nothing.
  How to run it: developer guide, *The calls under abuse* *Calls:* all stable calls
- **libcxx_test** — LLVM's libc++ as the standard library (ADR-0103), built by clang++ with `$(OS2_STDCXXFLAGS)` and `$(OS2_LIBSTDCXX)` after `./vendor/setup_libcxx.sh` and `make -C sdk stdcxx CC=clang`:
  `std::vector` and `std::sort`, `std::string`, `std::to_string`, `std::map`, `std::unique_ptr` in a vector, `std::optional`, `std::variant`, `std::function`, and `std::out_of_range`,
  `std::bad_function_call` and an exception through `std::function` caught, `std::runtime_error` from a `std::string`, `std::unordered_map`, `std::bad_cast` from a `dynamic_cast` caught, `std::shared_ptr`,
  `std::optional::value()` and `std::any`;
  round nine T3:
  built by g++ 14 too (`make CC=gcc`; g++ 16 is refused with a message), `std::exception_ptr` kept past its handler, rethrown, copied and destroyed with its last copy, a rethrow inside its own handler, `std::make_exception_ptr`, nested exceptions, `std::tmpfile` and `std::fscanf`; `make we` builds it as a WE program.
  27 checks
- **alloc_test** — Memory allocation round-trip *Calls:* DosAllocMem, DosFreeMem
- **file_test** — File I/O: create, write, read, close *Calls:* DosOpen, DosRead, DosWrite, DosClose
- **device_test** — DosOpen of device names and non-ASCII file names (17 checks):
  NUL takes writes and reads as the end of data (also as `C:\NUL.TXT`) and is a character device to DosQueryHType; CON and KBD$ are the console; a name whose seventh byte lies inside a codepage character opens *Calls:*
  DosOpen, DosRead, DosWrite, DosQueryHType, DosDelete
- **dir_test** — Directory creation and enumeration *Calls:* DosCreateDir, DosDeleteDir, DosFindFirst/Next
- **find_test** — Wildcard file search *Calls:* DosFindFirst, DosFindNext
- **search_test** — Searches, directory removal and locked ranges (21 checks):
  entries that do not fit the buffer come in later calls; `*phdir` honoured (HDIR_SYSTEM reused, closed numbers reused, no handle kept by a failed search); DosDeleteDir refuses the root and the current directory; another handle's locked range refuses DosRead / DosWrite *Calls:*
  DosFindFirst, DosFindNext, DosFindClose, DosDeleteDir, DosSetCurrentDir, DosSetFileLocks, DosRead, DosWrite
- **findbuf_test** — Multi-entry FILEFINDBUF3/4/4L packing *Calls:* DosFindFirst buffer layout verification
- **fs_ops_test** — Filesystem operations:
  move, delete, attribs; DosMove refusing an existing target, a directory below itself and the current directory's ancestors, and renaming by a change of case; the drives and devices by name and by their places in the lists (21 checks) *Calls:*
  DosCopy, DosMove, DosDelete, DosQueryPathInfo, DosFindFirst, DosQueryFSAttach; `DosSetFSInfo`'s volume label set and read back, too long, a refused character, level 1
- **vfs_test** — Comprehensive VFS test: seeks, truncate, metadata *Calls:* DosSetFilePtr, DosSetFileSize, DosQueryFileInfo
- **thread_test** — Basic threading *Calls:* DosCreateThread, DosWaitThread, DosExitList
- **thread_exit_test** — Ending a thread ends only that thread (ok/FAIL lines, exit code 3); `thread_last_test.exe` from the same source:
  the last thread's `DosExit(EXIT_THREAD, 5)` ends the process *Calls:* DosExit, DosCreateThread, DosWaitThread, DosGetInfoBlocks
- **xcpt_thread_test** — Every thread has its own exception-handler chain:
  a created thread starts with an empty one, DosRaiseException on each thread reaches only that thread's handler, XCPT_CONTINUE_EXECUTION returns with the caller's registers intact, and the handler's CONTEXTRECORD holds the thread's CS, SS and ESP at `<bsexcpt.h>`'s offsets (ADR-0101); ok/FAIL lines *Calls:*
  DosSetExceptionHandler, DosUnsetExceptionHandler, DosRaiseException, DosCreateThread, DosWaitThread, event semaphores
- **ring_test** — The processor state a 32-bit thread sees (ADR-0113), on two threads:
  the task register names a GDT TSS, and code, data, stack and FS are the flat selectors 0x08 / 0x10 / 0x18 with RPL 3, FS reaching the thread's TIB; that the API thunks' 4 MB cannot be written;
  that `CLI` raises XCPT_PRIVILEGED_INSTRUCTION, a handler cannot raise IOPL through the context record, and the GDT, the ring-0 window, the paging arena, the process tables and the PDPTs raise XCPT_ACCESS_VIOLATION (probes left by `longjmp` from the handler);
  that DosQueryMem refuses output pointers into the thunks, the process tables and the PDPTs, writing nothing there; prints the ring; ok/FAIL lines *Calls:*
  DosGetInfoBlocks, DosCreateThread, DosWaitThread, DosQueryMem, DosSetExceptionHandler, `setjmp` / `longjmp`; `STR`, `CLI`, `PUSHFD` and segment-register reads
- **xcpt_unwind_test** — DosUnwindException (ADR-0110), from Open Watcom, GCC and clang:
  handlers above the target called with EH_UNWINDING, newest first, and unlinked; a given report record flagged; longjmp unwinding the handlers registered since setjmp; a NULL-pointer access violation left by longjmp three times over (FS still reaching the TIB); DosRaiseException's ExceptionAddress; END_OF_CHAIN and UNWIND_ALL on a second thread; a stray target refused *Calls:*
  DosUnwindException, DosRaiseException, DosSetExceptionHandler, setjmp / longjmp
- **xcpt_breakpoint_test** — A program's own breakpoint instruction, from Open Watcom, GCC and clang:
  `INT3` and `INT 3` (CD 03) raise XCPT_BREAKPOINT, continuable, with the context's EIP and ExceptionAddress past the instruction and the program's registers kept; with no handler the process ends, its exit list run with TC_EXCEPTION; ok/FAIL lines *Calls:*
  DosSetExceptionHandler, DosUnsetExceptionHandler, DosExitList
- **exepack_test** — Packed pages (ADR-0176):
  a program and its DLL (`exepkdll.dll`, Open Watcom) whose pages hold runs, repeated text, pseudo-random words and code; the integration test runs them as linked and packed by `lx-link --repack` both ways (iterated, compressed).
  8 checks.
- **xcpt16_test** — An exception in 16-bit code reaches a 32-bit handler in flat mode (ADR-0110):
  16-bit code in the program's code object (through its tiled code selector) runs UD2; the handler runs with the flat code selector, sees the 16-bit one in its context record, skips the instruction and continues, and the code returns with RETFD; then 16-bit code writes into a guard page, the handler passes it on, and the default action goes on there with the 16-bit segments.
  Open Watcom only (inline assembly). 6 checks.
- **mem_protect_test** — Page states of allocated memory (ADR-0114), from Open Watcom, GCC and clang:
  reserved, read-only and decommitted pages raise XCPT_ACCESS_VIOLATION, committed pages start zeroed, DosQueryMem's flags and sizes (PAG_BASE), DosQueryMemState's page states and DosDumpProcess's switch (found by ordinal),
  guard pages raising XCPT_GUARD_PAGE_VIOLATION once with the access and address (and going on with no handler), DosSetMem's and DosAllocMem's errors (a WE program's `WRP_OBJ_AREA` refused),
  a page made read-only faulting on another thread that wrote it, and on one writing it all the time, none of whose writes lands once DosSetMem returns (a TLB shootdown), the program's code readable but not writable,
  and DosQueryMem's PAG_EXECUTE on code, not data;
  probes left by `longjmp`; ok/FAIL lines *Calls:*
  DosAllocMem, DosSetMem, DosQueryMem, DosFreeMem, DosSetExceptionHandler, DosCreateThread, event semaphores, `setjmp` / `longjmp`
- **stack_grow_test** — Sparse thread stacks (ADR-0114), from Open Watcom (`-s`), GCC and clang:
  a thread's stack bottom is reserved and its top committed, recursion and a four-page frame grow it, STACK_COMMITTED commits it whole, and recursion without end raises XCPT_UNABLE_TO_GROW_STACK, left by `longjmp`; the main thread's stack the same way, with its bounds in the TIB; ok/FAIL lines *Calls:*
  DosCreateThread, DosWaitThread, DosQueryMem, DosGetInfoBlocks, DosSetExceptionHandler, `setjmp` / `longjmp`
- **wcxx_throw_test** — Open Watcom C++ exceptions (ADR-0110), whose runtime unwinds through DosUnwindException:
  destructors through three frames, a rethrow, an inner catch, an OS/2 handler between thrower and catcher, a throw after an access violation under a try (Open Watcom only) *Calls:*
  DosRaiseException, DosUnwindException
- **missing_call_test** — A program that needs calls and a DLL Warpine does not have (ADR-0245):
  it starts, `DosQueryProcAddr` finds what is there and nothing else, by ordinal and by name in five modules, and at the missing call (`module` and `name` choose another, `thread` and `exit` make it on a second thread and in an exit-list routine) it ends, its exit list running with TC_EXCEPTION; under `WARPINE_MISSING_CALLS=fail` it goes on; ok/FAIL lines.
  `make -f we.mk` builds WE programs and DLLs that are refused before they run, and `we_missing_test`, which tries to start them *Calls:*
  DosQueryProcAddr, DosLoadModule, DosExecPgm, DosExitList, WrpQueryVersion
- **exitlist_test** — DosExitList:
  routine order, adding and removing routines while the list runs, TC_EXIT (TC_EXCEPTION after HLT, a privileged instruction at ring 3), the routines running on thread 1, the error codes; built five times for the five ways a process ends (exit codes 3 / 4 / 6 / 5, and 1 after HLT); ok/FAIL lines *Calls:*
  DosExitList, DosExit, DosCreateThread, DosWaitThread, DosExitList
- **semquery_test** — Event post counts, DosQueryMutexSem, muxwait open / add / delete / query and their error codes, a named list of shared events refusing a private one, the 64K private semaphores of a process (84 checks); ok/FAIL lines *Calls:*
  DosResetEventSem, DosQueryEventSem, DosQueryMutexSem, DosOpenMuxWaitSem, DosAddMuxWaitSem, DosQueryMuxWaitSem, DosDeleteMuxWaitSem, DosWaitMuxWaitSem
- **kernel2_test** — Critical sections, DosAsyncTimer / DosStartTimer / DosStopTimer, DosSearchPath, DosQueryModuleName and DosSub* suballocation; one ok/FAIL line per check (96 checks) *Calls:*
  DosEnterCritSec, DosExitCritSec, DosAsyncTimer, DosStartTimer, DosStopTimer, DosSearchPath, DosQueryModuleName, DosSubSetMem, DosSubAllocMem, DosSubFreeMem, DosSubUnsetMem
- **kill_test** — How processes end:
  DosKillProcess (DKP_PROCESS / DKP_PROCESSTREE) running the child's exit list with TC_KILLPROCESS, a child that handles or ignores XCPT_SIGNAL_KILLPROC, DosSleep / DosWaitEventSem / DosRead of a pipe interrupted by a signal;
  child modes (from `pib_pchcmd`) for Ctrl+C and Ctrl+\ (Ctrl+Break, ADR-0093) from piped keyboard input, a handler waiting for the host's `SIGQUIT`, the end of piped input, and Ctrl+C / closing a VIO window under a GUI script; ok/FAIL lines;
  Ctrl+C at the terminal goes to the screen group's signal focus (a `focus` parent without it survives a SIGINT to its process group, its `focuschild` takes XCPT_SIGNAL_INTR, ADR-0093) *Calls:*
  DosKillProcess, DosWaitChild, DosExitList, DosSleep, DosWaitEventSem, DosRead, KbdCharIn
- **datetime_test** — Dates after 2038:
  DosGetDateTime against QSV_TIME_LOW / QSV_TIME_HIGH (time zone minutes west of UTC), a session started at 2040 with `WARPINE_CLOCK`, the C runtime's time() / localtime() past 2038, DosSetDateTime to 2110 and its error codes,
  a child inheriting the clock and one already running seeing the new date (the session's clock), DosSetFileInfo / DosSetPathInfo times up to 2107 read back by DosQueryFileInfo / DosQueryPathInfo / DosFindFirst,
  WARPINE.DLL `WrpTime64` / `WrpGetDateTime64` / `WrpLocalTime64` / `WrpMakeTime64` by name (49 checks) *Calls:*
  DosGetDateTime, DosSetDateTime, DosQuerySysInfo, DosSetFileInfo, DosSetPathInfo, DosQueryFileInfo, DosFindFirst, DosExecPgm, DosLoadModule, DosQueryProcAddr
- **clock_change_test** — The host's clock and time zone changing while a program runs (ADR-0222):
  `DosSleep`, `DosWaitEventSem`'s timeout, `DosStartTimer`, `WinStartTimer`, `QSV_MS_COUNT` and `DosTmrQueryTime` keep counting the time that passes while the date jumps two hours on and four back; with `zone`, the local time follows a new time zone.
  The integration tests make the changes; OK / FAIL lines *Calls:*
  DosSleep, DosWaitEventSem, DosStartTimer, DosStopTimer, WinStartTimer, WinStopTimer, DosGetDateTime, DosQuerySysInfo, DosTmrQueryFreq, DosTmrQueryTime
- **idle_test** — A program that only waits (ADR-0222):
  a thread each in DosSleep, a private and a shared event semaphore, a mutex, a muxwait list, a queue, a pipe, a named pipe's connection and another thread's end and a child's end, thread 1 in WinGetMsg.
  The integration test holds its CPU time and wake-ups to a budget and ends it; a FAIL line only when a wait ends *Calls:*
  DosSleep, DosWaitEventSem, DosRequestMutexSem, DosWaitMuxWaitSem, DosReadQueue, DosRead, DosConnectNPipe, DosWaitThread, DosExecPgm, DosWaitChild, WinGetMsg
- **infoseg_test** — DosGetInfoSeg:
  both selectors address a segment at offset 0; GINFOSEG year, month, time zone, version and time agree with DosGetDateTime / DosQuerySysInfo, its milliseconds move on without another call; LINFOSEG pid, parent pid, thread id and process type agree with the PIB / TIB (17 checks) *Calls:*
  DosGetInfoSeg (DOS16GETINFOSEG called directly), DosSelToFlat, DosGetDateTime, DosQuerySysInfo, DosGetInfoBlocks
- **fileattr_test** — FILE_READONLY set and cleared by DosSetPathInfo and DosSetFileMode, FILE_HIDDEN by DosSetFileInfo, which needs a handle that writes; a read-only file cannot be opened for writing or deleted (ERROR_ACCESS_DENIED); a read-only directory still takes new files (21 checks) *Calls:*
  DosSetPathInfo, DosSetFileInfo, DosSetFileMode (DOS16SETFILEMODE), DosQueryPathInfo, DosOpen, DosDelete, DosCreateDir
- **semfollow_test** — Semaphore follow-ups:
  `DCE_POSTONE` / `DCE_AUTORESET`, `ERROR_SEM_BUSY`, `ERROR_SEM_OWNER_DIED` (requests, queries, muxwait lists), `DosWaitMuxWaitSem` woken by changes, pipe semaphores (`DosSetNPipeSem` / `DosQueryNPipeSemState`), a suballocation pool freed with `DosFreeMem`; 64 ok/FAIL lines *Calls:*
  DosCreateEventSem, DosRequestMutexSem, DosWaitMuxWaitSem, DosSetNPipeSem, DosQueryNPipeSemState, DosSubSetMem
- **thread_control_test** — DosSuspendThread / DosResumeThread (counted), CREATE_SUSPENDED, a thread spinning in its own code stopped by DosKillThread and a critical section, signal exceptions sent to itself and to a child process, DosSetSignalExceptionFocus / DosAcknowledgeSignalException; ok/FAIL lines *Calls:*
  DosSuspendThread, DosResumeThread, DosSendSignalException, DosSetSignalExceptionFocus, DosAcknowledgeSignalException
- **pipe_block_test** — A thread blocked in DosWrite on a full anonymous pipe is ended by DosKillThread (DosWaitThread returns), and one whose reader closes gets ERROR_BROKEN_PIPE; a DosRead whose handle is closed gets ERROR_INVALID_HANDLE; DosDisConnectNPipe ends the server's DosWrite to a client that does not read (ADR-0035, 17 checks) *Calls:*
  DosCreatePipe, DosWrite, DosCreateThread, DosKillThread, DosWaitThread, DosClose, DosCreateNPipe, DosConnectNPipe, DosSetNPHState, DosDisConnectNPipe
- **pipe_test** — Inter-process pipe data transfer *Calls:* DosCreatePipe, DosWrite, DosRead
- **npipe_cut_test** — A named-pipe write blocked in the middle of a 512 KB message (ADR-0093) in 15 ok/FAIL checks:
  DosKillThread ends the writer and a signal interrupts thread 1, and either way the reader gets the message whole, with later messages after it *Calls:*
  DosCreateNPipe, DosWrite, DosRead, DosKillThread, DosSendSignalException, DosSetExceptionHandler
- **npipe_test** — Named pipes (byte and message, instances, blocking and non-blocking, DosTransactNPipe / DosCallNPipe / DosPeekNPipe, raw records with DosRawReadNPipe / DosRawWriteNPipe) within a process and with a child process, inherited anonymous pipes, the child's arguments and environment, DosResetBuffer that waits for the child's read, DosGiveSharedMem and `\SHAREMEM\` names; ok/FAIL lines.
  Run as `FIND.EXE` it is a minimal FIND filter for the shell pipeline test *Calls:*
  DosCreateNPipe, DosConnectNPipe, DosOpen("\PIPE\…"), DosTransactNPipe, DosCallNPipe, DosWaitNPipe, DosQueryNPHState, DosExecPgm
- **start_session_test** — CMD's `START` sessions on the session's desktop, run as `C:\SST.EXE` by a CMD.EXE in a window:
  `hold` keeps a session open, `list FILE` waits for the sessions titled `First` and `Second` in the session's switch list and checks each is a windowed VIO session of its own process (6 ok/FAIL lines), `wait` keeps CMD.EXE until the end semaphore is posted *Calls:*
  WinQuerySwitchList, DosCreateEventSem / DosOpenEventSem / DosWaitEventSem / DosPostEventSem
- **cmd_tool** — A probe for the built-in CMD.EXE's integration tests, run as `C:\TOOL.EXE`:
  `exit N` ends with code N, `cat` copies standard input to standard output (`caterr` to standard error), `err` writes a line to standard output and one to standard error, `count` prints how many bytes standard input holds,
  `cwd` prints the current drive and directory, `open DIR` opens a folder on the desktop (so the Workplace Shell is started when none runs), `touch NAME` creates a file (it can run detached), `yes` writes lines until a write fails,
  `exec DIR` sets the directory with DosSetCurrentDir and runs itself in `cwd` mode with DosExecPgm *Calls:*
  DosRead / DosWrite on handles 0, 1 and 2, DosQueryCurrentDisk, DosQueryCurrentDir, DosSetCurrentDir, DosExecPgm, DosQueryModuleName
- **mutex_test** — Mutex semaphore recursive locking *Calls:* DosCreateMutexSem, DosRequestMutexSem
- **muxwait_test** — Multiplexed wait on event semaphores *Calls:* DosCreateMuxWaitSem, DosWaitMuxWaitSem
- **link_copy_test** — Host links in a drive (ADR-0009), run by `test_links_in_a_drive_are_copied_and_links_out_refused`, which puts a relative link, a link out of the drive and `.vol_label` as a link out in drive C:
  DosCopy copies from and onto a link inside the drive (its target, the link kept); a link out of the drive is neither copied nor changed (DosSetPathInfo), and the volume label is not written through a link (9 checks) *Calls:*
  DosCopy, DosSetPathInfo, DosSetFSInfo, DosOpen
- **xqueue_test** — A queue between two processes (ADR-0172):
  the child opens the parent's queue (its owner's pid), cannot create one of the same name, writes an element pointing at shared memory it gave the parent, which posts the semaphore of the parent's DosReadQueue, counts it, and may not read, peek at or purge it;
  the parent reads the element with the child's pid, the event code and the data at the given address, and closes the queue:
  the child's next write and count are ERROR_QUE_INVALID_HANDLE, although the parent made a new queue of the same name, which the child reaches through a new handle; one process holds 64 named queues, the next is ERROR_QUE_NO_MEMORY, and room comes back once they are closed (ADR-0172 addendum;
  33 checks) *Calls:*
  DosCreateQueue, DosOpenQueue, DosWriteQueue, DosQueryQueue, DosReadQueue, DosPeekQueue, DosPurgeQueue, DosCloseQueue, DosAllocSharedMem, DosGiveSharedMem, DosExecPgm
- **queue_test** — Inter-thread message queue: the reader gets the writer's own pointer and process id, and a value passed with a count of 0 unchanged *Calls:* DosCreateQueue, DosWriteQueue, DosReadQueue
- **dos_misc_test** — Tier 1's DOSCALLS / QUECALLS calls (ADR-0086) in 39 ok/FAIL checks:
  the high-resolution timer, DosQueryModFromEIP, DosErrClass, DosQueryProcType, DosVerifyPidTid, the DosProtect* file calls, DosCancelLockRequest, DosQueryProcAddr on PMWIN / PMGPI by name and ordinal, DosPeekQueue element codes and DCWW_NOWAIT *Calls:*
  DosTmrQueryFreq, DosTmrQueryTime, DosQueryModFromEIP, DosErrClass, DosQueryProcType, DosVerifyPidTid, DosProtectOpen … DosProtectClose, DosCancelLockRequest, DosPeekQueue, DosReadQueue
- **libpath_test** — CONFIG.SYS `LIBPATH`, `SET` and `MAXWAIT` (ADR-0092; `QSV_MAX_WAIT` 9 from `MAXWAIT=9`) in 19 ok/FAIL checks (and 4 in a child), run with a prepared drive C:
  `SET` adds, replaces and removes variables of the starting environment; DLLs found along LIBPATH (`.` the current directory), ENDLIBPATH and BEGINLIBPATH in order; `%BeginLIBPATH%` expanded; a child started with DosExecPgm inheriting both and finding its DLLs along them *Calls:*
  DosScanEnv, DosLoadModule, DosQueryModuleName, DosQueryProcAddr, DosSetExtLIBPATH, DosQueryExtLIBPATH, DosExecPgm
- **bigdata_test** — A program with 1.5 MB of static data owns all of it (ADR-0094) in 13 ok/FAIL checks:
  its own writes, the TIB and PIB outside it, a thread, thread-local memory and DosGetInfoSeg leaving it alone, a file written from and read into it *Calls:*
  DosGetInfoBlocks, DosCreateThread, DosAllocThreadLocalMemory, DosGetInfoSeg, DosWrite, DosRead
- **we_dll_test** — WE DLLs (ADR-0198) from GCC or clang (`make CC=clang`):
  `lx-link --we --dll` links `WE_DEP.DLL`, `WE_DLL.DLL` (importing `WE_DEP`; both with the SDK's `$(OS2_WE_DLL0)`), `WE_DYN.DLL` (its own `_DLL_InitTerm`) and `WE_SOM.DLL` (a `SOMInitModule`); the program imports `WE_DLL` at load time:
  calls into it, a string pointer in its data (an 8-byte fixup), its initialization once before the program and after `WE_DEP`'s, a call through to `WE_DEP`;
  `DosLoadModule` of `WE_DYN`, `DosQueryProcAddr` by name and ordinal, its routine given its module handle in RDI, an entry point it lacks, `DosFreeModule` (its termination prints a line); `SOMLoadModule` / `SOMDeleteModule` of `WE_SOM`;
  `WinLoadLibrary` / `WinLoadProcedure` / `WinDeleteLibrary` of `WE_DYN`; `LX32.DLL` refused with `ERROR_BAD_EXE_FORMAT`, in 21 checks.
  Beside it, `we_dll_lx.c`, a 32-bit program, is refused `WE_DYN` and loads `LX32` (2 checks).
  `test_we_dlls_from_gcc` (and `_clang`) builds it with both compilers *Calls:*
  DosLoadModule, DosQueryProcAddr, DosFreeModule, SOMLoadModule, SOMDeleteModule, WinLoadLibrary, WinLoadProcedure, WinDeleteLibrary, DosWrite
- **we_hello** — A WE program (Warpine's 64-bit format, ADR-0179 / ADR-0180) from GCC or clang (`make CC=clang`) with the SDK's headers and its C runtime built as x86-64 code (`$(OS2_WE_CRT0)`, `$(OS2_WE_LIBC)`), linked by `lx-link --we` (and again as `we_deep.exe` with `--stack 1M --stack-commit 64K`, run with `deep`:
  its stack's size, committed top and deep recursion; with `high`:
  memory above 4 GB from `DosAllocMem(OBJ_ANY)` (the pool;
  what it has no room for goes on in the reservation area, a tiled block does not) and past it from `DosAllocMem(WRP_OBJ_AREA)` (ADR-0213) passed to calls, a guard page there, ADR-0187, and 2.25 GB of it reserved,
  its last page written, then 1 GB more past 4 GB of guest memory, in the reservation area at 512 GB, used, queried, with a guard page, 1.5 MB written from it to a file and read back into it, `DosQuerySysInfo` writing there,
  refused by a call not converted and freed, ADR-0203 addenda;
  32 GB reserved in eight blocks with a page of each touched, a commit past the frames refused, ADR-0210, and a name and a buffer past 4 GB taken by `DosOpen`, `DosQueryPathInfo` and `DosDelete` through the generated marks' copies,
  a `DATETIME`, `DosOpen`'s handle and action and `DosQueryCurrentDisk`'s values written there by their types' sizes, and `DosQueryFSInfo`, `DosSearchPath` and `DosSetPathInfo` with their buffers there, and `WrpIoStart` on buffers there with a pointer past 4 GB as its tag,
  and arrays there:
  `DosQueryCp`'s, a mux-wait semaphore's `SEMRECORD`s given and queried with the count there, `DosSetFileLocks`' `FILELOCK`s with the lock held against another handle, `DosExecPgm`'s argument block and environment,
  checked by the child (`listed`), `DosWrite` / `DosRead` with their counts there, and `DosFindFirst` / `DosFindNext`, `DosQueryModuleName`, `DosQueryExtLIBPATH`, `DosQueryFSAttach`, `DosPeekNPipe`,
  `DosTransactNPipe` and `DosCallNPipe` (server threads replying) with their memory there, native calls (ADR-0213);
  64 checks (a pointer that is no memory failing as below 4 GB, ADR-0213); `area` counts the 4 GB blocks the reservation area holds, for the host's size setting;
  skip lines where the host gives no high memory, or with `WARPINE_HIGH_MEMORY=pool *Calls:* off`); run with `one two`:
  the types (ULONG 32-bit, pointers and `ULONG_PTR` 64-bit), calls through a table of pointers (8-byte fixups), pointers in data, 64-bit arithmetic, argv, a file written, read back and deleted, `DosQuerySysInfo`, `DosGetDateTime`, `DosSleep`,
  `DosGetInfoBlocks` (the 64-bit TIB and PIB), `DosCreateThread` / `DosWaitThread` (a second WE thread), `DosExitList` (a routine printing its termination code at the end), `DosAllocMem` filling an 8-byte place,
  `snprintf` with 64-bit values and doubles (`%a`), `malloc` / `free`, `printf`, `setjmp` / `longjmp`, `DosInsertMessage` and `DosGetMessage` (its bound `we_hello.msg`) with tables of strings, a 32 KB stack array (the stack growing),
  in 22 ok/FAIL checks;
  ends with 7.
  Beside it, `we_exec_lx.c`, a 32-bit program:
  `DosQueryAppType` shows `WRP_FAPPTYP_WE`, `DosExecPgm` runs an LX → WE → LX chain (we_hello's `child` mode), and `WinStartApp` starts we_hello in its `startapp` mode, which leaves `C:\WESTART.TXT` (6 checks, from drive C).
  Open Watcom builds no 64-bit code, so `test_we_hello_from_gcc` (and `_clang`) builds it with both compilers.
  A thread's parameter is pointer-sized (ADR-0214):
  with `high`, a thread is handed a pointer into the pool's window and one into the reservation area, and doubles the word each names. | DosWrite, DosExit, DosOpen, DosRead, DosClose, DosDelete, DosQuerySysInfo, DosGetDateTime, DosSleep,
  DosGetInfoBlocks, DosAllocMem, DosFreeMem, DosQueryModuleName, DosExecPgm, DosQueryAppType, DosInsertMessage, DosGetMessage, DosCreateThread, DosWaitThread, DosExitList, WinStartApp
- **c_hello** — A C program from GCC or clang (`make CC=clang`), linked by lx-link (ADR-0095):
  string sections, pointer tables, .bss, a common symbol, a constructor and a destructor, two objects with same-named sections, in 7 ok/FAIL checks; its own `crt0.c` and `os2min.h` *Calls:*
  DosWrite, DosExit
- **largefile_test** — Large files past 4 GB (49 checks):
  a sparse 5 GB file, data written and read back past 4 GB, 64-bit sizes at levels 11 / 12 and in FILEFINDBUF3L, the 32-bit level saturated, FILELOCKL ranges, the DosProtect*L forms, DosListIOL / DosListIO *Calls:*
  DosOpenL, DosSetFilePtrL, DosSetFileSizeL, DosSetFileLocksL, DosCancelLockRequestL, DosProtectOpenL, DosProtectSetFilePtrL, DosProtectSetFileSizeL, DosProtectSetFileLocksL, DosQueryFileInfo, DosQueryPathInfo, DosFindFirst
- **file_rules_test** — What the file calls answer (ADR-0247), the program starting itself as another one that asks for the same file:
  the sharing modes between two programs, an open file neither deleted, moved nor changed by name;
  then what DosOpen refuses and gives a new file, the pointer and the size, locks and a wait for one cancelled, handle states, protected handles, the limit of handles; a child with its parent's files; copies with each option, of folders and to devices; names, wildcards, folders, searches and extended attributes *Calls:*
  DosCopy, DosEditName, DosCreateDir, DosDeleteDir, DosFindFirst, DosFindNext, DosEnumAttribute, DosFSCtl, DosOpen, DosClose, DosDelete, DosMove, DosQueryPathInfo, DosSetPathInfo, DosExecPgm, DosSetFilePtr(L), DosSetFileSize(L),
  DosSetFileLocks, DosCancelLockRequest, DosQueryFHState, DosSetFHState, DosDupHandle, DosListIO, DosProtectOpen, DosProtectRead, DosProtectClose, DosResetBuffer, DosDevIOCtl, DosCreatePipe
- **kernel_errors** — Each error of the kernel's calls, Warpine's own, UCONV's and LIBUNI's provoked (ADR-0247), a line each: `ok   CALL ERROR: when`; built by GCC at both widths (`kernel_errors.exe`, `kernel_errors_we.exe`).
  Its test holds the lines against `targets/call_errors.toml` *Calls:*
  those on files, folders, extended attributes and drives, memory, modules, programs, threads and sessions
- **pm_errors** — The same for PM's calls (ADR-0249, 0250), the errors `WinGetLastError` gives:
  wrong handles, flags, names and memory, a region that clips a space, a thread without a queue; built by GCC at both widths (`pm_errors.exe`, `pm_errors_we.exe`) *Calls:*
  every stable call of PMWIN, PMGPI, PMSHAPI, PMSPL, PMDRAG, PMCTLS and HELPMGR that has an error
- **libc_errors** — The same for the C library (ADR-0248), what a function leaves in `errno`, against `targets/libc_errors.toml`; built by GCC and clang at both widths (`libc_errors.exe`, `libc_errors_we.exe`).
  With `behaviour`: a stream after an error, sizes and positions past 4 GB, threads that share a stream; with `ending`: the program's end while threads are in streams *Calls:*
  every function of the library that can fail
- **console_errors** — The same for the text console's calls (ADR-0251), in a window, the lines in `C:\CONSOLE_ERRORS.OUT`:
  wrong handles, records, places and memory; the program starting itself detached; threads that wait to redraw the screen or hold its lock; the keyboard's focus; GCC, both widths (`console_errors.exe`, `console_errors_we.exe`) *Calls:*
  every stable call of VIOCALLS, KBDCALLS and MOUCALLS that has an error
- **socket_errors** — The same for the socket calls (ADR-0251), what `sock_errno`, `h_errno` or the call itself gives:
  streams, datagrams, options and modes, names, a name server nobody answers at (32-bit: the program starting itself with an `ETC` of its own); loopback only; GCC, both widths (`socket_errors.exe`, `socket_errors_we.exe`) *Calls:*
  every call of SO32DLL, TCP32DLL, TCPIP32 and TCPIP64 that has an error
- **process_control_test** — Priorities of threads, a child and its child; programs ended by one that is not their parent, by a fault and by thread 1's end, and the code each leaves; the tree of a program that waits for its child; the same of a command interpreter; a dump asked for.
  With `package FILE.WAP PROGRAM`: the same for a program in a package (21 checks). GCC, both widths (47 checks) *Calls:*
  DosSetPriority, DosGetInfoBlocks, DosExecPgm, DosWaitChild, DosKillProcess, DosKillThread, DosVerifyPidTid, DosDumpProcess
- **session_test** — Sessions on one desktop:
  independent and related, in front, behind, hidden, minimized, at a place, with title, files and environment; a text window that stays; selected, bonded, not selectable, stopped; the ends told by a queue.
  A PM program built by GCC, both widths (59 checks) *Calls:*
  DosStartSession, DosSelectSession, DosSetSession, DosStopSession, DosReadQueue, WinQuerySwitchList
- **ea_test** — Extended attributes by handle and by path (47 checks; `DosFindFirst` at `FIL_QUERYEASFROMLIST` and `ERROR_EAS_DIDNT_FIT` too):
  DosSetFileInfo level 2 sets and deletes them, level 2 sizes, level 3 queries by handle and by path that never write past the FEA2LIST's cbList (ERROR_BUFFER_OVERFLOW, ERROR_EA_LIST_INCONSISTENT with oError), DosEnumAttribute by handle and by path, DosOpen's EAOP2 on a new file, DosFindFirst's cbList, a moved file's EAs *Calls:*
  DosSetFileInfo, DosQueryFileInfo, DosQueryPathInfo, DosEnumAttribute, DosOpen, DosClose, DosDelete
- **attr_test** — File attributes (ADR-0091) in 15 ok/FAIL checks:
  hidden and system kept and reported, DosFindFirst's filter, writing archives a file again, DosCopy and DosMove carry the attributes, read-only together with hidden *Calls:*
  DosQueryPathInfo, DosSetPathInfo, DosFindFirst, DosCopy, DosMove, DosOpen, DosWrite
- **proc_test** — Processes (ADR-0090) in 43 ok/FAIL checks (`DCWA_PROCESSTREE` waits for a child whose own child naps, `DCWA_PROCESS` does not, ADR-0090); starts copies of itself (modes from pib_pchcmd):
  whole exit codes through EXEC_SYNC and DosWaitChild (one child, any child), DosSendSignalException from a child to its parent and to a sibling, ERROR_INVALID_PROCID for an unknown pid;
  `child pkgparent <wap>` starts itself as a package, whose signal to it, outside the package, answers ERROR_INVALID_PROCID with Landlock's signal scope (ADR-0169 decision 5) while a sleeper the package started still gets one;
  `child runwap <wap>` starts another package (`child exit 7`) and prints its result, for the user's allowances of one package to start another;
  DosWaitChild by pid with DCWA_PROCESSTREE waits for the child named, not the one that ended first, a wait for any child skips an EXEC_ASYNC child (ERROR_WAIT_NO_CHILDREN), a bad action or option is ERROR_INVALID_DATA (13);
  CMD.EXE run with EXEC_SYNC sees the environment given, with EXEC_ASYNCRESULT has a process id of its own and its exit code (ADR-0090 / ADR-0014 addenda) *Calls:*
  DosExecPgm, DosWaitChild, DosExit, DosSendSignalException, DosSetSignalExceptionFocus, DosCreateEventSem
- **tlm_test** — DosAllocThreadLocalMemory / DosFreeThreadLocalMemory (ADR-0088) in 16 ok/FAIL checks:
  one pointer, each thread's own words behind it (also what an API call writes there), 32 words in all, the error codes *Calls:*
  DosAllocThreadLocalMemory, DosFreeThreadLocalMemory, DosCreateThread, DosQuerySysInfo
- **paging_abuse_test** — A hostile guest against Warpine's paging (ADR-0088, ADR-0113), built five times:
  four variants try to zero the page directory, load CR3 past guest memory, remap the thread-local page or turn paging off, and each faults at its first privileged instruction (reading CR3), ending by the exception (exit code 1, a crash dump with a #GP and the thread's own tables);
  the fifth reads past its memory in a loop and ends as a trap (its exit list with TC_TRAP, exit code 1), never hanging *Calls:*
  DosExitList, DosAllocThreadLocalMemory, `mov cr3` / `mov cr0`
- **ipc_test** — Event semaphore IPC with threads *Calls:* DosCreateEventSem, DosPostEventSem, DosWaitEventSem
- **thunk_test** — TIB/PIB layout, address conversion *Calls:* DosGetInfoBlocks, DosQuerySysInfo
- **locale_test** — A language and a region apart (ADR-0233):
  run with `--language zh_TW --country JP --codepage 1208`, its texts are Taiwanese Mandarin, its dates and money Japanese; it reads `LANG` and `LC_…` in its environment, asks for each aspect, previews another locale and changes the session's, a bad text refused whole.
  `we.mk` builds it as a WE program. 21 ok/FAIL lines *Calls:* WrpSetSessionLocale, WrpQueryLocale, WrpQueryLocaleInfo, DosQueryCtryInfo, DosScanEnv
- **uni_test** — LIBUNI (ADR-0234, 0235), for a reader of Taiwanese Mandarin in Japan (`--language zh_TW --country JP --codepage 1208`):
  the environment's six locales and their name, items, `UniLconv`, tokens, the list of locales, names of languages and countries, what characters are, case with Turkish's i, transforms, the string calls, and dates, money, numbers and sorting in Chinese, Japanese and German; UCONV's names, whole strings and attributes.
  `we.mk` builds it as a WE program. 72 ok/FAIL lines *Calls:*
  UniMapCpToUcsCp, UniStrToUcs, UniStrFromUcs, UniQueryUconvObject, UniSetUconvObject,
  UniStrftime, UniStrfmon, UniStrcoll, UniCreateLocaleObject, UniQueryLocaleItem, UniQueryLocaleInfo, UniQueryCharType, UniScanForAttr, UniTransformStr, UniStrupr
- **nls_test** — National Language Support, the currency by code page *Calls:* DosQueryCtryInfo, DosQueryCp, DosMapCase, DosQueryDBCSEnv, DosQueryCollate
- **screen_test** — VIO screen buffer and cursor *Calls:* VioGetMode, VioSetCurPos, VioWrtTTY
- **pm_demo** — PM GUI window with graphics and timers *Calls:* WinCreateStdWindow, GpiBox, GpiLine, WinStartTimer
- **pm_hello** — Minimal PM message box *Calls:* WinInitialize, WinMessageBox
- **shapes** — PM graphics: geometric shape drawing *Calls:* WinCreateStdWindow, GpiSetColor, GpiBox, GpiLine
- **far16_test** — A 32-bit program calls 16-bit APIs through Open Watcom's Far16 thunks (`APIENTRY16`, ADR-0134, ADR-0220):
  what LIBCn's start-up and `kill()` call (the information segments, the version, the process id, 1.x signal handlers and flags), VIO, KBD and MOU (cells written and read back, the logical video buffer by its 16:16 address, the refusals of the full-screen protocol and of replacing the subsystems (`VioRegister`), the 8 × 16 font, a key piped in;
  the mouse where there is one), and shared memory with `OBJ_TILE` found at a tile's start by a second run of the program (64 ok/FAIL checks, a process flag raised in a child among them);
  `wait`, `thread` and `caught` end or interrupt a wait in a 16-bit call; with `removed` it makes a call only 16-bit programs made (DOS16GETMACHINEMODE), which ends it by name *Calls:*
  DOS16GETINFOSEG, DOS16GETVERSION, DOS16GETPID, DOS16SETSIGHANDLER, DOS16FLAGPROCESS, Vio*, Kbd*, Mou*, DosAllocSharedMem, DosGetNamedSharedMem, DosSelToFlat
- **svc_test** — A service for the service manager's test (ADR-0186): `svc_test NAME CODE [MS]` appends `NAME` to `C:\SVCLOG.TXT`, stays `MS` milliseconds and ends with exit code `CODE` *Calls:* DosOpen, DosSetFilePtr, DosWrite, DosSleep
- **we_struct_test** — Structures a WE program passes laid out for 64-bit code (ADR-0180, part 11), built by GCC or clang with the SDK:
  an `EAOP2` to `DosOpen`, `DosCreateDir`, `DosQueryPathInfo` and `DosSetPathInfo`, `FILELOCKL`, `LISTIO` / `LISTIOL` arrays, `PRFPROFILE`; an `EAOP2` pointer above 4 GB refused;
  `WinStartApp` with a 64-bit `PROGDETAILS` starting itself again, `PrfAddProgram` making a program object of it and `PrfRemoveProgram` removing it;
  `DosFindFirst` at `FIL_QUERYEASFROMLIST` with a 64-bit `EAOP2`, its list of names past 4 GB too *Calls:*
  DosOpen, DosCreateDir, DosQueryPathInfo, DosSetPathInfo, DosSetFileLocksL, DosListIO, DosListIOL, PrfQueryProfile
- **we_vio_test** — A WE program's VIO, KBD and MOU calls (ADR-0180, part 17), built by GCC or clang with the SDK:
  `VioGetMode` with the 64-bit `VIOMODEINFO`, `VioWrtCharStrAtt` and `VioReadCellStr`, the cursor, `VioWrtTTY` from memory above 4 GB, every pointer of these calls in the reservation area (a count below 4 GB with its buffer there and the other way round, no memory, a read-only page, ADR-0213), `KbdGetStatus`, `KbdCharIn`, the mouse; 20 checks *Calls:*
  VioGetMode, VioWrtCharStrAtt, VioReadCellStr, VioSetCurPos, VioGetCurPos, VioWrtTTY, VioReadCharStr, VioGetState, KbdGetStatus, KbdCharIn, MouOpen, MouGetNumButtons, MouClose
- **we_vulkan_test** — Vulkan in a WE program (ADR-0217), built by GCC or clang after `./vendor/setup_vulkan_headers.sh`:
  extensions and functions by name, instance, devices and their properties, queues, fences waited for, command buffers submitted, a chain with a structure Warpine does not know.
  `we_vulkan_test lost` waits for the graphics process to be ended, sees its device lost and starts anew; `we_vulkan_test crash` makes the driver crash.
  Without a driver it says `skip`.
- **we_vulkan_memory** — Vulkan's memory in a WE program (ADR-0217):
  buffers copied there and back through mapped memory, bytes the device and the program write side by side, a part mapped, what is written while nothing is mapped, whether a device's writes are seen without a call, 64 MB mapped at once, images copied, blitted, cleared, resolved and filled by the program, memory that cannot be had.
  Without a driver it says `skip`.
- **we_vulkan_sync** — Who waits for whom in Vulkan (ADR-0217):
  events, queries and what they leave alone, a timeline semaphore the program signals while one thread waits for the queue and another for the semaphore, Vulkan 1.3's barriers, copies and submission, private data.
  Without a driver it says `skip`.
- **we_vulkan_window** — Vulkan in a PM window (ADR-0217, `<wrpvk.h>`):
  a surface by `VK_WRP_pm_surface`, a swapchain cleared from red to green in the display's rhythm, a window that changes its size and a new swapchain for it, the images taken and their limits, a picture presented behind work that waits for the program; stays orange until closed.
- **we_vulkan_compute** — Shaders in a WE program (ADR-0217):
  compute pipelines with constants of their own, descriptors written one by one and by a template, push constants, pictures and texels, buffers by their address, a dispatch from a buffer and one from a secondary command buffer, a pipeline cache's data.
  Without a driver it says `skip`.
- **we_vulkan_draw** — What Vulkan draws, read back pel by pel (ADR-0217):
  two subpasses with a depth buffer, by Vulkan 1.0's calls and by 1.2's, a framebuffer without images; rendering without a render pass, multisampled, with all of Vulkan 1.3's dynamic state and a draw whose numbers are in a buffer.
  Without a driver it says `skip`.
- **we_vulkan_triangle** — A triangle that turns in a PM window, drawn with Vulkan 1.0 and a swapchain (ADR-0217): the shortest whole example. It turns once and stays until closed; `we_vulkan_triangle on` keeps turning.
- **we_gl_test** — `gl_test`, the same source, as a WE program (ADR-0217).
- **we_gl_glu_test, we_gl_pgl_test** — `gl_glu_test` and `gl_pgl_test`, the same sources, as WE programs (ADR-0217).
- **we_gles_test** — OpenGL ES with EGL in a PM window (ADR-0217):
  configurations, contexts and surfaces, shaders, arrays in memory and in buffers, mapped buffers, textures and framebuffers read back pel by pel, syncs, two threads, a window that grows, swaps that wait for the screen and swaps that do not; at the end a turned triangle that stays until the window is closed.
  `we_gles_test lost` waits until its graphics process is gone and starts anew. Without a driver it says `skip`.
- **we_teapot** — The Utah teapot, lit and turning in a PM window, drawn by OpenGL, OpenGL ES or Vulkan (ADR-0217):
  one mesh and one light for all three, to compare them.
  The Renderer menu, or `we_teapot gl`, `gles` or `vulkan`, chooses one; the mouse turns the pot, and Turn stops it.
  `we_teapot test` draws 30 frames with each and rests. Its table of patches is freeglut's (X11 licence, `teapot_data.h`).
- **we_vulkan_cts** — 54 chosen cases of Khronos' Vulkan Conformance Tests, in C (ADR-0217, Apache-2.0; [what was taken and changed](we_vulkan_cts/README.md)). Not a claim of conformance. Without a driver it says `skip`.
- **we_xcpt_test** — A WE program's exception handlers (ADR-0180), built by GCC or clang with the SDK:
  a handler fixing a NULL write and continuing (SSE state kept), a breakpoint passed between handlers, `DosRaiseException`, `DosUnwindException`, `longjmp` out of a handler, signals to a handler, a guard page and a privileged instruction to a handler, records off the stack in the reservation area, `DosGetInfoBlocks` leaving the chain alone, then a fault ending it as a trap; `raise`:
  an unhandled raise running the exit list *Calls:*
  DosSetExceptionHandler, DosUnsetExceptionHandler, DosRaiseException, DosUnwindException, DosSendSignalException, DosSetSignalExceptionFocus
- **wrp_aio_test** — Asynchronous I/O through a completion queue (ADR-0185), built by GCC or clang with the SDK:
  two file reads at offsets, a pipe read completed by a later write, a loopback receive and send, a receive kept on its socket when the program closes it and the number goes to another, `DosWaitMuxWaitSem` woken by the queue's event semaphore, a waiting read cancelled by closing the queue;
  a file's end past 4 GB, records too short, longer and with something new in them, and `WrpIoSubmit`, which has ended (ADR-0246) *Calls:*
  WrpIoOpenQueue, WrpIoStart, WrpIoCollect, WrpIoCloseQueue, DosCreateMuxWaitSem, DosWaitMuxWaitSem, DosCreatePipe
- **kbd_relay_test** — A child's keyboard input from its parent's window (ADR-0014, a pipeline's first program too, `C:\KRT.EXE line *Calls:* C:\KRT.EXE copy`):
  a VIO program starts CMD.EXE with `EXEC_SYNC`, then with `EXEC_ASYNCRESULT` and `DosWaitChild`; the scripted keys reach each child (a command writing a file, then `exit`), the next key the program itself;
  last a child with `C:\DATA.TXT` on its handle 0 (`DosDupHandle`) reads a line of it and a key beside it; the bottom row green when all held (golden-colour test) | DosExecPgm, KbdCharIn, VioWrtNAttr, DosOpen
- **pm_utf8_test** — A PM program in codepage 1208 (UTF-8), run with `WARPINE_CODEPAGE=1208` (ADR-0184 step 5):
  its queue starts in 1208, `WinQueryCpList` lists it, window text is UTF-8 both ways, and 日é typed into an entry field comes as a `WM_CHAR` a byte and reads back whole (scripted) *Calls:*
  WinQueryCp, WinQueryCpList, WinSetCp, WinSetWindowText, WinQueryWindowText, WinSubclassWindow
- **vio_utf8_test** — VIO in codepage 1208 (UTF-8) for a program run with `WARPINE_CODEPAGE=1208` (ADR-0184):
  characters one a cell, a wide one over two, read back in UTF-8; a UTF-8 screen (漢字 by a cell write, → é by split TTY writes) for the stream and golden-picture tests; with `keys`, typed UTF-8 as key packets and `KbdStringIn` editing by character; `build_sdk.sh` also links `vio_utf8_test_u8.exe` with `lx-link --utf8`, which opts in by itself *Calls:*
  DosQueryCp, DosSetProcessCp, VioWrtCharStrAtt, VioCheckCharType, VioReadCharStr, VioWrtCellStr, VioReadCellStr, VioWrtTTY, KbdCharIn, KbdStringIn
- **dbcs_test** — DBCS VIO cell classification and lead-byte query (932, and IBM's 943 / 1381); a DBCS screen (漢○ by a cell write, あ→ by split TTY writes) for the stream and golden-picture tests *Calls:*
  DosSetProcessCp, DosQueryDBCSEnv, VioWrtCellStr, VioCheckCharType, VioWrtCharStrAtt, VioWrtTTY
- **ansi_test** — ANSI escape sequences in VIO TTY output:
  cursor position / movement (clamped), save / restore, `ESC[2J`, `ESC[K`, SGR colours, the text display modes `ESC[=1h` / `ESC[=3h`, a high byte reaching a host pipe in the process codepage, wrap off, TAB, a sequence split across writes, `DosWrite` to the screen, the cursor position report `ESC[6n` read with KbdCharIn / KbdPeek (and dropped by KbdFlushBuffer), ANSI off;
  read back with VioReadCellStr / VioGetCurPos; ok/FAIL lines to stdout and `ANSI_TEST.OUT`; the integration tests run it headless and in a VIO window *Calls:*
  VioWrtTTY, DosWrite, VioGetAnsi, VioSetAnsi, VioReadCellStr, VioGetCurPos, VioGetMode, KbdCharIn, KbdPeek, KbdFlushBuffer
- **vio_rows_test** — A text mode of 50 rows:
  `VioGetMode`'s vertical resolution of 400 and the current font's 8 × 8 cells; 4 checks, and the window's picture against its golden *Calls:*
  VioSetMode, VioGetMode, VioGetFont, VioWrtCharStrAtt
- **vio_palette_test** — What VioSetState and VioSetCp do to the screen:
  palette register 1 bright red, blink mode, a CP437 byte shown again in CP850; 6 checks, and the window's colours *Calls:*
  VioSetState, VioGetState, VioSetCp, VioWrtCharStrAtt, VioReadCellStr
- **vio_box_test** — Code page 437's box-drawing characters on the screen (ADR-0178 and its addendum):
  four frames (double lines with their crossing, single lines, double across and single down, single across and double down) and the blocks and shades, written with `VioWrtCharStr` and read back with `VioReadCharStr`; the integration test compares the window with goldens at 1× (GNU Unifont) and at 1.5× (IBM Plex Mono, the frames drawn as shapes).
  Then it waits for its session to close; 6 checks *Calls:* VioWrtCharStr, VioReadCharStr, VioSetCurPos, VioScrollUp
- **vio_kbd_test** — VIO text calls, the logical video buffer (through the tiling formula), the full-screen protocol (waiting threads undone, taken over, ended), the 8 × 16 font (VioGetFont / VioSetFont) and the ROM fonts of 8 × 8 and 8 × 14 cells and the logical keyboard, KbdStringIn's template recall and editing (F1 / F3 / Del / Ins), an ANSI key reassignment (`ESC["k";"OK"p`);
  109 checks, keys given by the test as a parent's window gives them (KbdStringIn in ASCII mode with editing and echo, and in binary mode) *Calls:*
  VioWrtCharStr, VioWrtNChar, VioReadCharStr, VioScrollUp / Lf / Rt (rectangles, limits beyond the screen), VioGetCp / VioSetCp, VioPopUp / VioEndPopUp, VioScrLock / VioScrUnLock, VioGetState / VioSetState, VioPrtSc / VioPrtScToggle,
  VioGetBuf / VioShowBuf, VioSavRedrawWait / Undo, VioModeWait / Undo, KbdGet/SetStatus, KbdGet/SetCp, KbdGet/SetHWID, KbdSetCustXt, KbdSetFgnd, KbdOpen / KbdClose, KbdGet/FreeFocus, KbdSynch, KbdXlate, KbdPeek, KbdCharIn, KbdStringIn,
  KbdFlushBuffer
- **vio_ps_test** — Advanced VIO:
  a PM program's VIO presentation spaces (VioCreatePS / VioDestroyPS), the VIO calls on a space by its handle, VioAssociate with the client's window DC and the cells drawn there in their colours from the VioSetOrg origin (read back with GpiQueryPel), VioShowPS, VioGetDeviceCellSize, and their errors *Calls:*
  VioCreatePS, VioDestroyPS, VioAssociate, VioShowPS, VioGetOrg / VioSetOrg, VioGetDeviceCellSize / VioSetDeviceCellSize, VioWrtCharStrAtt, VioReadCellStr, VioWrtTTY, VioWrtNCell, VioWrtNAttr, WinOpenWindowDC, GpiQueryPel
- **kbd_layout_test** — KbdXlate under the keyboard layout (ADR-0139):
  the argument names the expected layout (US, GR, FR, SG, DK, BR); run through CMD with CONFIG.SYS `DEVINFO=KBD,GR,…`, then after `KEYB FR`, `KEYB SG`, `KEYB DK`, `KEYB BR`, `KEYB CZ` and `KEYB PL457` (the Latin-2 ones in code page 852); German dead keys over several calls with one record (`^` then `e`, Space, `n`, ADR-0139); ok/FAILED per check *Calls:*
  KbdXlate
- **uconv_test** — UCONV.DLL Unicode conversion round-trip, its calls at the ordinals of Open Watcom's `libconv.lib`; UniUconvToUcs / UniUconvFromUcs stopping at a full buffer with ULS_BUFFERFULL, the pointers and counts advanced past what they converted, and going on from there (Test 5b) *Calls:*
  DosLoadModule, DosQueryProcAddr, UniCreateUconvObject, UniUconvToUcs, UniUconvFromUcs, UniMapCpToUcsCp, UniStrToUcs, UniStrFromUcs, UniQueryUconvObject, UniSetUconvObject, UniFreeUconvObject
- **audio_record_test** — Recording:
  with `WARPINE_AUDIO_SOURCE` a waveaudio device records 200 ms waiting, 100 ms over its start, saves a WAV of the source's samples and opens it again, then records through the string commands until `stop` and saves that; `none`:
  with no source, `can record` is FALSE and `MCI_RECORD` unsupported (18 + 3 checks) *Calls:*
  mciSendCommand (MCI_RECORD, MCI_SAVE, MCI_STATUS), mciSendString (record, stop, status, save, capability)
- **audio_capture_test** — Sound in a headless run:
  with `WARPINE_AUDIO_CAPTURE` each voice is captured into a WAV file in real time; a 1 s stereo file played without waiting, its left level halved while it plays (the test reads the captured samples), and a DosBeep *Calls:*
  mciSendCommand (MCI_OPEN, MCI_PLAY, MCI_SET_AUDIO_LEFT, MCI_STATUS_MODE, MCI_CLOSE), DosBeep
- **audio_test** — MMPM/2 audio from a CLI program: beep tones and MCI command strings (silent when headless) *Calls:*
  DosBeep, DosLoadModule/DosQueryProcAddr into MDM.DLL, mciSendString open waveaudio (device by name) / capability / close; `capability` answers (records nothing, plays, device type waveaudio)
- **pm_controls_test** — PM built-in controls creation and API verification *Calls:*
  WinCreateWindow (WC_STATIC/WC_BUTTON/WC_ENTRYFIELD/WC_SCROLLBAR/WC_LISTBOX/WC_MLE), WinSetWindowText, WinQueryWindowText, WinEnableWindow, WinIsWindowEnabled, LM_INSERTITEM/LM_QUERYITEMCOUNT
- **pm_menu_dlg_test** — PM menu bar and modal About dialog loaded from MENU / DLGTEMPLATE resources; replaces the menu bar (destroy the FID_MENU window, WinLoadMenu, WM_UPDATEFRAME) with OK/FAILED checks *Calls:*
  WinCreateStdWindow (FCF_MENU), WinWindowFromID (FID_MENU), WinLoadMenu, WM_UPDATEFRAME, WinDestroyWindow, WM_COMMAND, WinDlgBox, WinDefDlgProc, WinDismissDlg
- **pm_codepage_test** — Message-queue and presentation-space codepages:
  WinQueryCpList, WinSetCp(1004) vs DosSetProcessCp, window text converted through the queue codepage, GpiSetCp / GpiQueryCp, WinSetCp refusing an unknown codepage, 0 and an unknown queue with their PMERR_* codes; ok/FAIL lines on stdout *Calls:*
  WinQueryCpList, WinSetCp, WinQueryCp, DosSetProcessCp, WinSetWindowText, WinQueryWindowText, GpiSetCp, GpiQueryCp
- **pm_dialog_test** — Modal dialog driven from the keyboard:
  Ctrl+D (accelerator table) opens it, typing fills the entry field, Tab / Down pick a list item, Enter presses the default button, Esc cancels, Right moves within the OK / Cancel group, Alt+N / Alt+C use the `~` mnemonics, Shift+Left / Shift+Home select, Ctrl+Insert / Shift+Insert copy and paste, Alt+F4 closes;
  also WinPeekMsg filters, the disabled owner, the destroyed dialog, `EN_`/`LN_` focus notifications, `LM_DELETEITEM` / `LM_DELETEALL` and a read-only entry field; ok/FAIL lines on stdout *Calls:*
  WinCreateStdWindow (FCF_ACCELTABLE), WinLoadAccelTable, WinDlgBox, WinDefDlgProc, WM_INITDLG, WinPeekMsg, WinIsWindow, WinIsWindowEnabled, WinQueryFocus, WinQueryWindow, WinQuerySysValue, WM_SYSCOMMAND, WM_CONTROL, EM_SETREADONLY
- **pm_list_test** — List box selection modes and MLE word wrap:
  `LM_SELECTITEM` / `LM_QUERYSELECTION` on a multiple selection, `LIT_CURSOR`, `MLM_SETWRAP` / `MLM_QUERYWRAP`; then the integration test clicks, Shift+clicks, Ctrl+clicks, double-clicks and presses Down / Space / Enter, and F3 reports; then the message queue lifecycle (one queue per thread, WinDestroyMsgQueue, a new queue); ok/FAIL line per check *Calls:*
  WinCreateWindow (WC_LISTBOX LS_MULTIPLESEL / LS_EXTENDEDSEL, WC_MLE MLS_WORDWRAP), LM_SELECTITEM, LM_QUERYSELECTION, LN_ENTER, WM_BUTTON1DBLCLK, MLM_SETWRAP / MLM_QUERYWRAP
- **pm_msgbox_test** — WinMessageBox as a modal PM dialog:
  five boxes with the question, warning, information and error icons, answered by the integration test (Enter on the MB_DEFBUTTON2 default, Esc, a click on Yes, Enter, then a click on Help, which keeps the box open, and the close button of an MB_MOVEABLE box, which returns MBID_CANCEL without a Cancel button), while the owner's timer keeps running and its frame is disabled;
  then WinMessageBox2 with its own buttons and a custom icon, a refused flag, and a non-modal box that returns at once and reports WM_MSGBOXINIT / WM_MSGBOXDISMISS; ok/FAIL line per check *Calls:*
  WinMessageBox (MB_YESNOCANCEL / MB_OKCANCEL / MB_YESNO / MB_OK, MB_DEFBUTTON2, MB_ICON*, MB_HELP, MB_MOVEABLE), WinMessageBox2 (MB2INFO, MB_CUSTOMICON, MB_NONMODAL), WinStartTimer, WinIsWindowEnabled
- **pm_button_test** — Check boxes, three-state buttons and radio buttons in a dialog, driven by Space, Tab, the arrow keys, a mnemonic and a click:
  BM_SETCHECK / BM_QUERYCHECK / BM_QUERYCHECKINDEX, auto styles, BS_NOCURSORSELECT, Tab onto the checked radio button, BN_CLICKED, BM_CLICK, BM_SETHILITE / BM_QUERYHILITE, BM_SETDEFAULT, a check box disabled in the template (`WS_DISABLED`), drawn greyed; ok/FAIL lines *Calls:*
  WinDlgBox, WinIsWindowEnabled, BM_SETCHECK, BM_QUERYCHECK, BM_QUERYCHECKINDEX, BM_CLICK, BM_SETHILITE, BM_QUERYHILITE, BM_SETDEFAULT, WinCheckButton, WinQueryButtonCheckstate, WM_CONTROL (BN_CLICKED)
- **pm_minmax_test** — Frame minimize / maximize / restore:
  WinSetWindowPos SWP_MINIMIZE / SWP_MAXIMIZE / SWP_RESTORE, WM_MINMAXFRAME (including a TRUE veto), the QWS_*RESTORE / QWS_*MINIMIZE window words, WM_SYSCOMMAND with and without min/max buttons, WM_SIZE;
  then title-bar double clicks, Alt+F5 / F9 / F10, the min/max/restore buttons, a click on the icon opening its system menu (Restore chosen there), an icon double click, and a system-menu double click to close;
  WinQueryWindowPos state flags, WM_SIZE for SWP_SIZE, activation after minimize / hide, SC_HIDE and the hide button (FCF_HIDEMAX); ok/FAIL lines *Calls:*
  WinSetWindowPos, WinQueryWindowPos, WinQueryWindowUShort, WinSetWindowUShort, WinQueryWindowULong (QWL_STYLE), WinShowWindow, WM_MINMAXFRAME, WM_SYSCOMMAND, WM_SIZE, WM_ACTIVATE; destroying the active frame activates the next; `WinEnableWindowUpdate` suppressing and restoring drawing
- **pm_sysmenu_test** — A frame's system menu and pop-up menus:
  the menu opened by a click on the icon, Shift+Esc and Alt+Space; items chosen by mnemonic and by a click arrive as WM_SYSCOMMAND with CMDSRC_MENU and fPointer (Maximize intercepted by the client); Alt+F7 / Alt+F8 and the menu's Move / Size with the arrow keys, Enter and Esc; WinPopupMenu with PU_POSITIONONITEM and WM_COMMAND from it; ok/FAIL lines *Calls:*
  WM_SYSCOMMAND (SC_SYSMENU / SC_MOVE / SC_SIZE / SC_MAXIMIZE / SC_CLOSE), WinDefWindowProc, WinQueryWindowPos, WinQueryWindowRect, WM_SIZE, WinLoadMenu, WinPopupMenu, WM_COMMAND
- **pm_dlg_signal_test** — Signal exceptions reach thread 1 waiting in WinDlgBox (ADR-0093) in 8 ok/FAIL checks:
  DosSetSignalExceptionFocus refused to a PM program (ERROR_INVALID_PROCID), INTR then BREAK from another thread, messages between them, the dialog's result afterwards *Calls:*
  WinDlgBox, WinDismissDlg, WinPostMsg, DosSendSignalException, DosSetSignalExceptionFocus
- **pm_destroy_test** — WinDestroyWindow and WM_DESTROY:
  the order (window before its children), children alive during the parent's WM_DESTROY, owned windows destroyed with their frame, nested destroys from WM_DESTROY, WinGetPS release, WinDlgBox destroying its dialog,
  WM_INITDLG sent before WinLoadDlg returns (also to a dialog destroyed at once, with its creation parameters), a focus the dialog procedure moves in WM_INITDLG kept, with the last EN_SETFOCUS the new field's;
  ok/FAIL lines; `WinCreateWindow`'s `WM_CREATE` (control data in `mp1`, a TRUE result discarding the window) *Calls:*
  WinDestroyWindow, WM_DESTROY, WinIsWindow, WinQueryWindow, WinGetPS, WinReleasePS, WinLoadDlg, WinDlgBox
- **pm_error_test** — WinGetLastError:
  PMERR_* codes from failing PM calls (a second queue, another thread's queue, bad window handles in the window, window-word, message and dialog-item calls, out-of-range window words and codes, bad flags and accelerator tables,
  a frame's window word index far out of range, no queue, WinInvalidateRect's flag, WinBeginPaint's HPS, a missing dialog item, WinCreateWindow without a queue), the severity word, reset on read, kept after a success, per thread;
  also WinEnableWindow / WinSetFocus(HWND_DESKTOP) results and SV_CURSORRATE, SV_MENUROLLDOWNDELAY, SV_DBLCLKTIME, SV_ALARM (and refused SV_SWAPBUTTON / SV_CXICON values) through WinSetSysValue; 146 ok/FAIL checks *Calls:*
  WinGetLastError, WinSetSysValue, WinQuerySysValue, WinAlarm (the three alarms; an unknown one PMERR_INVALID_FLAG), WinCreateMsgQueue, WinDestroyMsgQueue, WinDestroyWindow, WinSetWindowPos, WinSetWindowText, WinQueryWindowText, WinWindowFromID, WinPostMsg, WinSendMsg, WinPeekMsg
- **pm_hidpi_test** — Pictures at a display scale (ADR-0159 step 5):
  an icon of a bitmap array (16, 32 and 64 pels, written by `make_icons.py`) shows its 32-pel picture and, with `WinDrawPointer`'s `DP_MINI`, its mini icon; a memory bitmap's text blitted as it is, stretched, and stretched from beyond the bitmap's edge; goldens at scales 1 and 2 (the 64-pel entry, the bitmap's host pixels); ok/FAIL lines *Calls:*
  WinLoadPointer, WinDrawPointer (DP_NORMAL, DP_MINI), GpiCreateBitmap, GpiCharStringAt, GpiBitBlt (stretched), GpiQueryPel
- **pm_pointer_test** — Mouse pointers:
  system pointers (stable handles, copies), WinSetPointer / WinQueryPointer, WinShowPointer's display level, WinLoadPointer of a black-and-white and an array POINTER resource (written by `make_ptr.py` from the documented format), WinDestroyPointer, error codes;
  sizing arrows over a frame's sizing border; the I-beam over an entry field, the arrow over a button and the owner's answer to WM_CONTROLPOINTER; a frame's icon from `FCF_ICON`, `WM_SETICON` / `WM_QUERYICON`; ok/FAIL lines *Calls:*
  WinQuerySysPointer, WinSetPointer, WinQueryPointer, WinShowPointer, WinLoadPointer, WinDestroyPointer, WinQuerySysValue (SV_CXPOINTER, SV_POINTERLEVEL), WM_CONTROLPOINTER
- **pm_window_test** — Window tree and window pointers:
  WinIsWindowVisible through the parents, WinQueryWindowTextLength, WinSetParent to another client, the desktop and back (a descendant refused), WinSetOwner and disowning, WinQueryWindowPtr / WinSetWindowPtr (window words shared with WinQueryWindowULong, QWP_PFNWP, the cbWindowData bound); ok/FAIL lines *Calls:*
  WinIsWindowVisible, WinQueryWindowTextLength, WinSetParent, WinSetOwner, WinQueryWindowPtr, WinSetWindowPtr, WinQueryWindow, WinCreateStdWindow (flClientStyle)
- **mou_test** — MOUCALLS from a VIO program:
  MouOpen, the device and queue calls, the hot key, thresholds, MouRegister / MouDeRegister and MouInitReal, event mask, scale factors, pointer position and shape, MouDrawPtr / MouRemovePtr, then events from scripted clicks, a right click and a drag read with MouReadEventQue; writes ok/FAIL lines to `C:\MOU_TEST.OUT` (its screen is the VIO window); the integration tests run it in its window *Calls:*
  MouOpen, MouClose, MouReadEventQue, MouFlushQue, MouGetNumQueEl, MouGetPtrPos, MouSetPtrPos, MouGetNumButtons, MouGetNumMickeys, MouGetDevStatus, MouSetDevStatus, MouGetEventMask, MouSetEventMask, MouGetScaleFact, MouSetScaleFact, MouDrawPtr, MouRemovePtr, MouGetPtrShape, MouSetPtrShape
- **pm_typeahead_test** — Type-ahead:
  the client is busy for 600 ms after the character `n`, then gives the focus to an entry field; the integration test types `ab` meanwhile, clicks a second entry field and types `cd`, and the sample checks that each field got its keys and the client only `n`; also that a posted message comes before WM_PAINT and WM_PAINT before WM_TIMER; ok/FAIL line per check *Calls:*
  WinCreateWindow (WC_ENTRYFIELD), WM_CHAR, DosSleep, WinSetFocus, WinQueryFocus, WinQueryWindowText, WinStartTimer, WinPostMsg, WinInvalidateRect
- **pm_inputorder_test** — Pointer input routed when read (ADR-0051):
  two frames, A active; while the program sleeps the integration test types `a`, clicks frame B and types `b` — the sample checks that `a` reached A, then WM_ACTIVATE (A off, B on), the click and `b` reached B —; then a click on B and `c` wait while the program swaps the frames, and the click goes to A, now under the pointer, activating it; ok/FAIL line per check *Calls:*
  WinSetWindowPos, WinQueryActiveWindow, WM_ACTIVATE, WM_BUTTON1DOWN, WM_CHAR, DosSleep, WinStartTimer
- **pm_twoproc_test** — Two PM programs on one desktop (ADR-0052, with `sysmodal`, a system-modal box holding the other program's input):
  the program starts itself again as a child (`child` in `pib_pchcmd`); parent frame A and child frame B share a log in named shared memory.
  The integration test clicks A and types `w` (A then stays busy for 2 s), `x`, clicks B and types `y`, then clicks A and types `z` and `q`;
  the log must read A1 Aw Ax B1 By A1 Az Aq — B gets its input only after A has read `x` —, the two programs' window handles must differ in their desktop slot, B must be active when it gets `y` and lose activation when A is clicked;
  ok/FAIL line per check *Calls:*
  DosExecPgm, DosAllocSharedMem, DosGetNamedSharedMem, WinSetWindowPos, WinQueryActiveWindow, WM_ACTIVATE, WM_BUTTON1DOWN, WM_CHAR
- **pm_ends_test** — What one part of a program holds goes when that part ends (ADR-0249):
  the mouse capture of a window destroyed and of a thread that ended, messages for no window to a thread that captured the pointer, an update lock of a thread that ended,
  dialogs without a template (`DID_ERROR`, the owner enabled), and `WM_QUIT` ending a message box and `WinGetDlgMsg` and there again for the program's loop, with its parameter;
  ok/FAIL line per check *Calls:*
  WinSetCapture, WinQueryCapture, WinLockWindowUpdate, WinDlgBox, WinLoadDlg, WinCreateDlg, WinGetDlgMsg, WinMessageBox, WinPostQueueMsg
- **pm_send_test** — Messages between the threads of a program (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  a window's procedure and a list box's handling run on the window's thread, two threads that send to each other both go on,
  `WinWaitEventSem`, `WinRequestMutexSem` and `WinWaitMuxWaitSem` run sent messages and wait on by the time that is left (private and shared semaphores),
  a thread that ends or a sender that is killed leaves nobody waiting, and the default procedure's `WM_CHAR` reaches the owner with a send hook set;
  ok/FAIL line per check *Calls:*
  WinSendMsg, WinSendDlgItemMsg, WinBroadcastMsg, WinInSendMsg, WinSetFocus, WinWaitEventSem, WinRequestMutexSem, WinWaitMuxWaitSem, WinSetHook, DosKillThread
- **pm_queue_test** — What a message queue does with what is in it (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  `WM_SEM1` to `WM_SEM4` merged and in their places, the time a message was posted at, stopped timers;
  `WM_TRANSLATEACCEL` to a window and its subclassed frame, a queue's accelerator table, a disabled item's key;
  `WinCheckInput` for a thread that waits, a hook PM would never call, the main windows by `WinQueryWindow`, the default for `WM_DDE_INITIATE`;
  ok/FAIL line per check *Calls:*
  WinPostMsg, WinGetMsg, WinPeekMsg, WinStopTimer, WinSetAccelTable, WinTranslateAccel, WinCheckInput, WinSetHook, WinQueryWindow, WinBroadcastMsg
- **pm_sysmodal_test** — Who gets the user's input (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  clicks and keys while one frame is system-modal, a frame made active then, the end of the window; `WinEnablePhysInput`;
  the keyboard's state table, a queue's `MQINFO`, `WinCancelShutdown`, the message-control hook's modes;
  ok/FAIL line per check *Calls:*
  WinSetSysModalWindow, WinQuerySysModalWindow, WinEnablePhysInput, WinIsPhysInputEnabled, WinSetKeyboardStateTable, WinQueryQueueInfo, WinCancelShutdown, WinQueryObjectWindow, WinSetMsgMode, WinSetSynchroMode, WinSetErrorInfo
- **pm_input_test** — What a window is told of the pointing device and the keyboard (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  clicks, motions and chords, what is asked for with them (`WM_SINGLESELECT`, `WM_OPEN`, `WM_BEGINDRAG`, `WM_CONTEXTMENU` …) by the mouse and by keys, and the system values that say which asks for what;
  one `WM_CHAR` for a key and its character;
  what a window leaves to `WinDefWindowProc` going to its owner.
  the test plays the input, F5 ends a group; ok/FAIL line per check *Calls:*
  WinQuerySysValue, WinSetSysValue, WinDefWindowProc, WM_CHAR, WM_BUTTON1CLICK, WM_CHORD, WM_BUTTON1MOTIONSTART
- **pm_over_test** — Which windows paint over which (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  a hidden or destroyed child is painted over, `WS_CLIPCHILDREN`, `WS_CLIPSIBLINGS` and `WinGetClipPS` keep drawing out, empty rectangles, a presentation space given to `WinBeginPaint`, `WinScrollWindow` and `WinDrawBitmap`'s flags, all read back with `GpiQueryPel`.
- **pm_place_test** — What windows are asked and told when they are placed (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  every message about places goes into one log, compared with what the messages' pages say: `WM_ADJUSTWINDOWPOS` and `WM_CALCVALIDRECTS` before, `WM_WINDOWPOSCHANGED`, `WM_SIZE`, `WM_SHOW` and `WM_MOVE` before the call returns;
  what each `CVR_` answer keeps of the picture, a subclassed frame maximized and restored, and owned frames that move with their owner;
  the visible region of a window, and `WM_VRNDISABLED` and `WM_VRNENABLED` when it changes.
- **pm_asked_test** — What PM's windows answer about themselves (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  `WM_QUERYCTLTYPE`, `WM_QUERYCONVERTPOS`, a frame's help instance by message, and `WM_NEXTMENU` from the menu bar to the system menu and back.
- **pm_fields_test** — What controls of text and lists tell and take (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  a list box that scrolls sideways, overtyping, `ES_SBCS` and `ES_DBCS`, `MLN_MARGIN`, `MLN_SEARCHPAUSE`, what `MLM_QUERYUNDO` names, the sizes in `SBCDATA`, and the styles of spin buttons.
- **pm_menulook_test** — What menus show (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  bitmaps, columns, rows of the bar, a button at the end, a framed item, a group of single choices, and items the program draws in the bar, a pull-down and a pop-up menu;
  a container's selected icons put in a line where the user points (`CMA_ARRANGESELECTED`), and a notebook's list of pages by button 2.
- **pm_journal_test** — What a journal holds besides the input (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  `WM_JOURNALNOTIFY` recorded and played for `WinGetPhysKeyState` and `WinQueryQueueStatus`, and `WM_MOUSEMAP`.
- **pm_class_test** — Classes, styles and system commands (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  a class and a dialog without a procedure and the `WM_P…` messages they post, `CS_PUBLIC`, `CS_FRAME`, frames made with `WS_MAXIMIZED` or `WS_MINIMIZED`;
  `SC_NEXT`, `SC_NEXTFRAME`, `SC_NEXTWINDOW` and the three help commands, and the messages only programs send.
- **pm_ctlcolor_test** — The colours of controls (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  `WinSetControlColors` for the application, globally and for one field, what `WinQueryControlColors` tells and the fields are drawn in, and `WM_CTLCOLORCHANGE`.
- **pm_clipshare_test** — The clipboard belongs to the session (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  the program starts itself a second time; a text of 100000 characters, a bitmap and a format of its own reach the other program;
  data promised for later (`WM_RENDERFMT`, `WM_RENDERALLFMTS`), `WinOpenClipbrd` waiting for the other, `WM_DESTROYCLIPBOARD` to the owner and `WM_DRAWCLIPBOARD` to the viewer before the call returns.
- **pm_sysbitmap_test** — The system's own pictures and what belongs to them (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  every bitmap of `WinGetSysBitmap` drawn in the window, `WinWindowFromDC`, `WinCreatePointerIndirect` with the bitmaps `WinQueryPointerInfo` gives back;
  `WinLockVisRegions` against another thread that would hide its window, and still answers what is sent to it.
- **pm_newwin_test** — How windows are made and go, and what a frame does with its messages (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  `WM_ADJUSTWINDOWPOS` after `WM_CREATE`, the place among the siblings, classes nobody registered, frames without a client, of no size or made invisible, `FRAMECDATA`;
  what a frame passes to its client, `WM_UPDATEFRAME`, `WM_FLASHWINDOW`, `WM_QUERYFRAMEINFO` and `WM_QUERYBORDERSIZE`, `WM_ENABLE`, owned windows, `QW_NEXTTOP`, `QW_FRAMEOWNER` and the desktop's place.
- **pm_focus_test** — What the windows are told when the focus or the active window changes (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  the same messages in the order of WinFocusChange's page for `WinFocusChange`, `WinSetFocus`, `WinSetActiveWindow`, `SWP_ACTIVATE`, a new and a destroyed frame, a click and a dialog;
  each `FC_` flag, a frame that gives the focus back, a focus moved on while its messages are sent, and a dialog that goes activating its owner;
  ok/FAIL line per check *Calls:*
  WinFocusChange, WinSetFocus, WinSetActiveWindow, WinSetWindowPos, WM_FOCUSCHANGE, WM_SETFOCUS, WM_SETSELECTION, WM_ACTIVATE
- **pm_notice_test** — What controls tell their owner (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  `WM_CONTROL` heard before the call that caused it returns, also by an owner in another thread; an owner that changes another control or destroys the one that tells it.
- **pm_dlgloop_test** — The life of a dialog (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  a dialog hidden until its loop runs, its owner found and disabled, dismissed and run again, the program's own loop with `WinGetDlgMsg`;
  `WM_SUBSTITUTESTRING` for `WinSubstituteStrings` and for the items' texts, `WinCreateDlg` from a template in memory; what fails.
- **pm_menus_test** — Menus a program builds and works itself (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  submenus put in, filled at `WM_INITMENU`, taken out and deleted; commands on the menu bar by mouse and by Alt with a letter; who selected what; the test clicks and types.
- **pm_boxes_test** — What message boxes and the standard dialogs tell the program (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  titles, default buttons, help hooks, non-modal boxes that give the activation back, `WM_COMMAND` of modeless file and font dialogs, a font dialog's procedure that corrects the choice.
- **pm_ctls_test** — What the messages of the simple controls answer (ADR-0249), as a 32-bit and as a WE program (`we.mk`):
  buttons, static controls, entry fields, list and combination boxes, multiple-line entry fields, spin buttons and scroll bars, right and wrong input alike.
- **pm_xproc_test** — Calls on another program's windows (ADR-0053, ADR-0054, ADR-0055):
  the program starts itself again as a child, whose frame B ("Program B", client class `XProcTest`, `QWL_USER` = 'WARK') publishes its handles and process id in named shared memory.
  The parent takes activation back from B, then queries B (`WinIsWindow`, `WinQueryWindowProcess`, text and its length, position, client rectangle, visibility, enabled state, class name, `QWL_USER`, `QWS_ID`, `QW_PARENT`),
  lists the desktop's windows (A's frame above B's) and B's client with `WinBeginEnumWindows`, sends to it (B's send hook sees `fInterTask` TRUE, B's thread runs the procedure with `WinInSendMsg` TRUE;
  a message B sends back while A waits runs in A), sets its title with `WinSetWindowText`, checks that `WinDestroyWindow` of it fails, posts it a message, broadcasts posted and sent messages to the desktop (both programs' clients get them),
  moves and sizes it (B's client gets `WM_SIZE`), activates it (B gets `WM_ACTIVATE`, A loses it, `WinQueryActiveWindow` names B), maximizes it (B's client refuses through `WM_MINMAXFRAME`), minimizes it (allowed) and hides it;
  once the child ended B's handle is no window and posting and sending to it fail; ok/FAIL line per check *Calls:*
  DosExecPgm, DosAllocSharedMem, WinBeginEnumWindows, WinGetNextWindow, WinEndEnumWindows, WinBroadcastMsg, WinSetHook, WinSendMsg, WinInSendMsg, WinSetWindowText, WinIsWindow, WinQueryWindowProcess, WinQueryWindowText, WinQueryWindowPos,
  WinQueryWindowRect, WinQueryClassName, WinQueryWindowULong, WinQueryWindowUShort, WinQueryWindow, WinPostMsg, WinSetWindowPos, WinSetActiveWindow, WinQueryActiveWindow, WinShowWindow
- **pm_ime_test** — Keys through Warpine's own input methods (ADR-0215 stage 1), typed by a GUI script with `we_test_engine` in use:
  an entry field, a password, a read-only field, an MLE, a window of the program's own with a text cursor and a list box; closed, it writes what each holds (`pm_ime_test: entry [...]`), which the tests compare:
  converted text in the three that take text, the keys as typed in the others, and as typed too when the engine or the service hangs or ends or the program is busy; golden pictures of the compositions and of the candidate list, taken from by a digit and a click; and tapped with fingers, on the keyboard on the screen (stage 7) *Calls:*
  WinCreateWindow (WC_ENTRYFIELD, WC_MLE, WC_LISTBOX), WinCreateCursor, WinDestroyCursor, WinSetCp, WM_CHAR, WinQueryWindowText
- **im_test** — The input method calls of programs (ADR-0215 stage 4, `<os2im.h>`), one source built at both widths by GCC or clang:
  the calls themselves (38 checks; 35 with `/NONE`, where there is no input method), then three windows typed into with `we_test_engine`:
  one says where and in which font the text is composed, one shows the text and the candidates itself and asks for a candidate or the end of a composition, one has no input method.
  With `/TYPE` the windows only say what they take (`WrpSetWindowInputType`) *Calls:*
  ImAssociateInstance, ImGetConversionString, ImGetResultString, ImQueryCandidateList, ImRequestIME, ImSetIMMode, ImSetConversionWindowPos, WM_IMEREQUEST, WM_IMENOTIFY, WM_IMECONTROL …
- **vio_ime_test** — Warpine's input methods in a text window (ADR-0215 stage 2), typed into with `we_test_engine` in use:
  a line read by `KbdStringIn`, one with echo off, single keys (the engine switched on by Ctrl+Space) and a line read by `DosRead`; what each got goes to `C:\IME.TXT`.
  With an argument it runs itself as a child, which reads its parent's window *Calls:* KbdStringIn, KbdCharIn, KbdSetStatus, DosRead, VioWrtTTY, DosExecPgm
- **pm_password_test** — A password field and the host's input method (ADR-0197):
  a plain entry field, an `ES_UNREADABLE` one and a list box, clicked in turn by the GUI script, which types into the fields and presses Down twice in the list box;
  each dump's `.input` record says what the input method was told (text, password, text);
  the password field shows asterisks (golden), `WinQueryWindowText` gives its characters, its `EM_COPY` leaves the clipboard, the list box selects its second item; ok/FAIL line per check *Calls:*
  WinCreateWindow (WC_ENTRYFIELD with ES_UNREADABLE, WC_LISTBOX), WinQueryWindowText, EM_SETSEL, EM_COPY, LM_INSERTITEM, LM_QUERYSELECTION, LM_QUERYITEMTEXT, WinOpenClipbrd, WinSetClipbrdData, WinQueryClipbrdData
- **pm_xclip_test** — The clipboard between programs (ADR-0108): the program starts itself again as a child, each with an entry field.
  A puts text on the clipboard with `WinSetClipbrdData(CF_TEXT)` in giveable shared memory (its own `WinQueryClipbrdData` gives the handle back) and says so in named shared memory; B's `EM_PASTE` right after gives the text.
  B copies its entry field's text (`EM_COPY`); A's `EM_PASTE` gives it, and `WinQueryClipbrdData` no longer gives A's old handle but one holding B's text.
  Of two texts A sets one after the other, B pastes the second. ok/FAIL line per check *Calls:*
  DosExecPgm, DosAllocSharedMem, DosGetNamedSharedMem, WinOpenClipbrd, WinEmptyClipbrd, WinSetClipbrdData, WinQueryClipbrdData, WinCloseClipbrd, WinCreateWindow (WC_ENTRYFIELD), EM_SETSEL, EM_COPY, EM_PASTE
- **pm_xcountry_test** — The session's country for its running programs:
  the program starts itself again as a child; the parent calls `WrpSetSessionLocale("COUNTRY=049")` (0 and 1000 refused) and its own `DosQueryCtryInfo` gives Germany's country, day-month-year dates and '.' at once;
  the running child's follows within a few messages, through the desktop server, and a program started afterwards gets it when it connects; then the whole locale by `WrpSetSessionLocale`, which the child sees too, its code page unchanged;
  a program started by `WinStartApp` has it in its environment.
  ok/FAIL line per check *Calls:*
  DosExecPgm, DosAllocSharedMem, DosGetNamedSharedMem, DosLoadModule, DosQueryProcAddr, DosQueryCtryInfo, WrpSetSessionLocale, WrpQueryLocale, WinStartTimer
- **pm_xshell_test** — The session's shell services (ADR-0056):
  the program starts itself again as a child; both show `FCF_TASKLIST` frames ("Shell A", "Shell B") and the child adds a system atom.
  The parent finds both entries in `WinQuerySwitchList`, the child's with `WinQuerySwitchHandle` / `WinQuerySwitchEntry` (title, process, frame), cannot change it, adds an entry the child sees;
  finds the child's atom (case ignored), its name and usage; opens a DDE conversation (`WinDdeInitiate` answered by the child's `WinDdeRespond` before it returns, `WM_DDE_REQUEST` → `WM_DDE_DATA` in shared memory);
  switches to the child with `WinSwitchToProgram` and, once active again, through the window list (the script types Ctrl+Esc, Down, Enter); once the child ended its entries are gone; ok/FAIL line per check *Calls:*
  DosExecPgm, DosAllocSharedMem, WinQuerySwitchList, WinQuerySwitchHandle, WinQuerySwitchEntry, WinChangeSwitchEntry, WinAddSwitchEntry, WinSwitchToProgram, WinQuerySystemAtomTable, WinAddAtom, WinFindAtom, WinQueryAtomName, WinQueryAtomUsage, WinDeleteAtom, WinDdeInitiate, WinDdeRespond, WinDdePostMsg
- **pm_xdrag_test** — Drag and drop between programs (ADR-0057):
  the program starts itself again as a child; the parent shows "Drag A" at the left, the child "Drag B" at the right.
  The GUI script drags with button 2 from A's client to B's.
  A's `WM_BEGINDRAG` builds one item ("Plain Text", `<DRM_OS2FILE,DRF_TEXT>`, "hello.txt") and calls `DrgDrag`:
  A's own client gets `DM_DRAGOVER` (answering `DOR_NODROP`) and `DM_DRAGLEAVE`;
  B gets `DM_DRAGOVER` from another program (`WinInSendMsg`), reads the `DRAGINFO` (`DrgAccessDraginfo`, the item count, `DrgVerifyType`, `DrgVerifyRMF`, the source name through the session's string handles, `hwndSource` another process's window) and answers `DOR_DROP`;
  on the release B gets `DM_DROP` (`xDrop` / `yDrop` in its frame), asks A to render with `DrgSendTransferMsg(DM_RENDER)` — run by A's dragging thread while it waits — then frees the `DRAGTRANSFER`, deletes the item's handles (gone for A too) and frees its access to the `DRAGINFO`;
  `DrgDrag` returns B's client, `DrgQueryDragStatus` is 0, A frees the `DRAGINFO`.
  A second drag, F1 pressed over B, asks for drop help: `DrgDrag` returns `NULLHANDLE` and B is posted `DM_DROPHELP` with A's `DRAGINFO`, still readable there.
  With a file name as its argument the parent starts that program of its directory as the child:
  `make we` builds `pm_xdrag_test_we.exe` (`we.mk`), so the two widths drag to each other.
  32 ok/FAIL lines from the parent (`DM_RENDERPREPARE` first, what the source writes in it coming back) *Calls:*
  DosExecPgm, DosAllocSharedMem, DrgAllocDraginfo, DrgAddStrHandle, DrgSetDragitem, DrgDrag, DrgAccessDraginfo, DrgQueryDragitemCount, DrgQueryDragitemPtr, DrgVerifyType, DrgVerifyRMF, DrgQueryStrName, DrgQueryStrNameLen,
  DrgAllocDragtransfer, DrgSendTransferMsg, DrgFreeDragtransfer, DrgDeleteStrHandle, DrgDeleteDraginfoStrHandles, DrgFreeDraginfo, DrgQueryDragStatus, WinQueryWindowProcess, WinInSendMsg
- **pm_paint_input_test** — Painting and input fundamentals (ADR-0058):
  a frame whose client holds a child of the program's own class (a static over its left half, a grandchild, and a grandchild sticking out of it), a window under a `CS_HITTEST` window answering `HT_TRANSPARENT`, and a `CS_HITTEST` window answering `HT_DISCARD`.
  Without input it checks update regions (two invalidated rectangles and a hole:
  `WinQueryUpdateRegion` complex, `GpiPtInRegion`, `WinBeginPaint` painting exactly the region), a grandchild's PS clipped to its parent, `WinQueryQueueStatus` (high and low words) and must-complete sections (nesting, `ERROR_ALREADY_RESET`, a signal sent to itself held until the section ends).
  The GUI script then clicks the child's static, the grandchild, the transparent window, the discarding one, the client, the child with button 2 and the grandchild once disabled:
  each goes to the window expected, `WM_HITTEST` carries the point and 0. 40 ok/FAIL lines *Calls:*
  WinInvalidateRect, WinValidateRect, WinQueryUpdateRegion, WinQueryUpdateRect, WinBeginPaint, WinEndPaint, GpiCreateRegion, GpiQueryRegionBox, GpiPtInRegion, GpiQueryPel, WinGetPS, WinFillRect, WinQueryQueueStatus, WinPostMsg, WinPeekMsg,
  WinRegisterClass (CS_HITTEST), WM_HITTEST, WinEnableWindow, DosEnterMustComplete, DosExitMustComplete, DosSetExceptionHandler, DosSetSignalExceptionFocus, DosSendSignalException
- **som_build_test** — Classes built by `somBuildClass` from static class information (ADR-0073), written as the SOM compiler's generated code would (`sci.h`, our own declarations):
  `Animal` (methods and their tokens, an override by descriptor, a public data token, a procedure entry, a class init function, `CClassData`), `Dog` (parent `Animal` by name, a parent call through `somParentNumResolve`), and `Bird` in `bird.dll`, loaded by `somFindClass` through its `SOMInitModule`;
  `Cat` from a general method table (layout 3) with a nonstatic `purr` and a dynamic `hiss` (no token, found by name), `Kitten` unable to override `purr`, `Lion` reintroducing it with a token of its own (28 checks) *Calls:*
  somBuildClass, somParentNumResolve, somDataResolve, somFindClass, SOMInitModule
- **som_layout_test** — IBM's SOM layouts (ADR-0072), read as a program built with IBM's SOM headers reads them:
  `ClassData` tokens at their release-order places, the class manager's `somMethodTab` header, `CClassData.parentMtab` (own table, then SOMObject's) and `somParentNumResolve`,
  `somCheckVersion` / `somGetVersionNumbers` / `somFindSMethod` / `somLookupMethod`, a lacking method raising `SOMERROR_NotImplementedYet` through the program's own `SOMError`, `somTestCls` and `somCheckArgs` (25 checks) *Calls:*
  somResolve, somParentNumResolve, somTestCls, somCheckArgs, SOMError, SOMClass methods
- **som_ordinal_test** — SOM.DLL imported by number (ADR-0070), as a program linked against IBM's `som.lib` does (`somord.lnk`: ordinals 1–47 from osFree's list):
  the root classes' `ClassData` and `CClassData`, `SOMClassMgrObject`, the `<Class>NewClass` procedures, `somResolve` and `somParentResolve`, `SOMClassInitFuncName`, `SOMMalloc` / `SOMFree`, the id registry,
  `somIdFromString` ids the caller owns and frees, `somGetNumStaticMethods` counting inherited methods, `somFree` calling a class's own `somDestruct`, `somDataResolveChk` and `somFindClass`'s version check,
  and `somPrintf` / `somPrefixLevel` / `somLPrintf` / `somVprintf` through its own `SOMOutCharRoutine` (38 checks) *Calls:*
  SOM ordinals 1–47, somParentResolve, somRegisterId, somUniqueKey, somTotalRegIds, somLPrintf, somVprintf, somClassResolve, somIsObj, somDataResolveChk
- **som_test** — The SOM runtime kernel (ADR-0059):
  Open Watcom's SOM samples (hello's, animals' and hellocpp's bindings generated by `somidl`, ADR-0122), their C sources compiled unchanged from `vendor/watcom/samples/os2/som`, against bindings written by hand for Warpine (`include/som.h`, `hello/*.h *Calls:* ih`, `classes/*.h | ih`, standing in for the SOM compiler's output; SOM.DLL imported by name, `som.lnk`).
  `hello.exe` (helloc) creates a `Hello` and calls `sayHello`; `classes.exe` uses four classes in four DLLs — `Student`, `GraduateStudent` and `UnderGraduateStudent` (overrides, parent calls) and `Course` (overridden `somInit`) — and prints a course listing.
  `animals.exe` (ADR-0060; bindings `animals/animals.h | ih`) makes animals through metaclass constructors (`M_Animal::newAnimal`, `Kennel::newDog` on a metaclass derived from `Kennel` and `M_Animal`), keeps them in a sequence in the `Animal` class object, displays them through three levels of overrides and frees them.
  `hellocpp.exe` (ADR-0061; C++ bindings `include/som.xh`, `hellocpp/hello.xh | xih`) is the C++ version of helloc, built with `wpp386`; `sompp.exe` (Warpine's own, `cpp/`) derives `Loud` from its `Hello` and checks `new` / `delete`, one initialization per object, overrides through a base pointer and parent calls.
  `findcls.exe` (ADR-0062, Warpine's own, `findcls/`) finds classes by name in two DLLs it does not import — `greeter.dll` through its `SOMInitModule`,
  `echoes.dll` through the program's own `SOMLoadModule` and `EchoNewClass` — uses them through `somResolveByName`, unregisters a class, unloads `echoes.dll` through its own `SOMDeleteModule` and loads it again (`EchoNewClass` runs afresh),
  and replaces `SOMOutCharRoutine` and `SOMError`;
  it ends with a fatal `SOMError` (exit code 49).
  Checked by comparing their output | somEnvironmentNew, somFindClass, somFindClsInFile, SOMLoadModule, SOMError, somSetOutChar, somDefaultInit, somDestruct, somPrintf, SOMMalloc / SOMFree, WrpSomMetaclassFor, somResolve, somClassResolve, somDataResolve, somIdFromString, somGetGlobalEnvironment, SOMObject / SOMClass methods, implicit DLL loading and _DLL_InitTerm
- **dll_noinit** — A DLL with three exports (two by ordinal in the non-resident names table, one resident) and no initialization routine, built without the C runtime; used by the loader's unit tests (`lx_loader.rs`, `lx.rs`) *Calls:*
  the LX entry table, both names tables, `DosLoadModule` / `DosFreeModule` without `_DLL_InitTerm`
- **dllload_test** — Loading from any thread (ADR-0219): seven DLLs from one source, `loaddll.c`, whose initializations take a while, fail or load one another.
  Two threads load one DLL (initialized once, ready for both), two DLLs, a DLL and its import, a failing one (neither gets it), and two that load each other (neither blocks); a failing import leaves nothing loaded; imports go with their last importer, terminated after it (13 checks) *Calls:*
  DosLoadModule, DosFreeModule, DosQueryModuleHandle, DosCreateThread
- **dll_circle_test** — DLLs that import from each other (ADR-0253): two pairs from one source, `pair.c`, each DLL saying when it is initialized and terminated and what its partner answers then.
  `dll_circle_test.exe` loads either of a pair, frees it, and loads one whose initialization fails (11 checks); with `threads`, two threads load the two of a pair at the same time, 40 times; `dll_circle_start.exe` imports one itself.
  `make -f we.mk` builds them as WE *Calls:*
  DosLoadModule, DosFreeModule, DosQueryProcAddr, DosQueryModuleHandle
- **dllinit_test** — Module lifecycle (ADR-0063, Warpine's own):
  `goodinit.dll` and `badinit.dll` report their initialization through Open Watcom's `__dll_initialize`.
  `dllinit.exe` imports `goodinit.dll` (initialized before `main`), fails to load `badinit.dll` (`ERROR_INIT_ROUTINE_FAILED`), loads `C:\LIBS\GOODINIT.DLL` by its OS/2 path (the test copies it to drive C) and gets the loaded module, finds `GoodValue` by name, and is refused names leading out of drive C; `badstart.exe` imports `badinit.dll` and must not start *Calls:*
  DosLoadModule, DosQueryProcAddr, DosFreeModule, _DLL_InitTerm
- **host_font_test** — The host's fonts (ADR-0205):
  `GpiQueryFonts`' counts (none asked for, all, one, the rest counted), IBM Plex's families first with `lMatch`, pitch and outline flags, `Helv` choosing IBM Plex Sans, `QF_PRIVATE` and an unknown name giving none;
  with `host`, the test's own font directory's `WRP Test Mono` listed as fixed pitch, its regular and bold faces each listed (the bold one as `WRP Test Mono Bold`, chosen by that name;
  round nine D1), and drawn by `GpiCreateLogFont` with "Bold"; the test also finds the directory through a fontconfig configuration of its own (`FONTCONFIG_FILE`) (15 checks, an installed IBM Plex listed once among them;
  11 without host fonts) *Calls:*
  GpiQueryFonts, GpiCreateLogFont, GpiQueryFontMetrics
- **login_session_test** — A program of a Warpine login session (ADR-0206):
  run as `warpine --login-session login_session_test.exe W H`, the screen (`SV_CXSCREEN` / `SV_CYSCREEN`) must be W × H, the display's size at the session's scale, and a maximized frame must cover it (2 checks; the test also runs it through `dist/session/warpine-session` with a stand-in cage) *Calls:*
  WinQuerySysValue, WinSetWindowPos
- **pm_font_test** — GPI font selection and CJK text:
  Plex Sans/Mono/Serif, bold/italic, sizes, and Japanese/Korean/Chinese lines with measured-width rules *Calls:*
  GpiCreateLogFont, GpiSetCharSet, GpiSetCharBox, GpiDeleteSetId, GpiQueryTextBox, GpiCharStringAt, GpiSetCp
- **pm_bench** — PM self-benchmark:
  measures GPI drawing, paths made regions (`GpiPathToRegion`), `WinSendMsg` / `WinPostMsg` round trips, paint cycles and the `WM_TIMER` rate for about 0.3 s each, prints `pm_bench: <name>: <ops> ops in <ms> ms = …` lines plus `pm_bench: done` to stdout and shows them in the window; R runs it again *Calls:*
  DosQuerySysInfo (QSV_MS_COUNT), GpiBox, GpiLine, GpiCharStringAt, WinSendMsg, WinPostMsg, WinInvalidateRect, WinStartTimer
- **pm_pel_test** — GPI read-back and mix modes; one ok/FAIL line per check on stdout and in the window *Calls:* GpiSetPel, GpiQueryPel, GpiBox, GpiLine, GpiSetMix (FM_XOR / FM_INVERT / FM_LEAVEALONE), GpiQueryMix
- **pm_textpos_test** — GPI text layout:
  character positions with and without increments, width tables, text boxes under angle / alignment / shear, opaque and clipped strings and rotated text read back with GpiQueryPel;
  ok/FAIL lines and a golden picture of rotated, sheared, vertical, right-to-left, spaced, centred and decorated text; a char box twice as wide as high doubles the text box and width table, and draws "Wide" stretched *Calls:*
  GpiQueryCharStringPos(At), GpiQueryWidthTable, GpiQueryTextBox, GpiCharStringPos(At) (CHS_*), GpiSet/QueryCharAngle, CharShear, CharDirection, CharExtra, TextAlignment
- **pm_xform_test** — GPI state and coordinate spaces:
  `GpiSavePS` / `GpiRestorePS` / `GpiResetPS`, attribute bundles, model / viewing / default-view transforms, `GpiTranslate` / `GpiScale` / `GpiRotate`, page units and viewport, `GpiConvert`, checked with `GpiQueryPel`; 39 ok/FAIL lines and a golden picture (rosette, ellipse, sheared box, star, a 2 cm grid in `PU_LOMETRIC`) *Calls:*
  GpiSavePS, GpiSetModelTransformMatrix, GpiSetPageViewport, GpiConvert, GpiSetAttrs
- **pm_print_test** — Warpine's PDF printer (ADR-0202):
  `DevOpenDC(OD_QUEUED)` refusing another queue and opening `PDF`, `DevQueryCaps`' A4 page at 96 dpi, `DEVESC_QUERYESCSUPPORT`, a presentation space drawing a document of two pages between `DEVESC_STARTDOC`, `DEVESC_NEWFRAME` and `DEVESC_ENDDOC` (the job's number), then the PDF file in `C:\SPOOL` read back:
  its header, two pages, fonts for the text and one picture (of what was drawn with `FM_XOR`), the title and its end (21 checks); the integration test reads the text and lines back from the file (ADR-0239)
- **pm_printer_test** — The PDF printer's queue and job properties (ADR-0238):
  `DevPostDeviceModes` (the size, the defaults, the dialog with the next paper on its side, a second one cancelled), `DevQueryHardcopyCaps`, `DevOpenDC(OD_INFO)`, a page of the paper chosen, read back from the PDF file; `SplEnum*` and `SplQuery*` telling of the queue, printer, port and driver, `PM_SPOOLER`'s default queue; raw data through `SplQm*` and `DEVESC_RAWDATA`, their files read back.
  68 checks, with scripted keys and `WARPINE_PAPER=a4`; `make we` builds the WE program.
- **pm_touch_test** — Fingers as the mouse (ADR-0240):
  under a GUI script's `tap`, `dbltap`, `hold`, `swipe`, `swipe2` and `holdswipe`, a client gets clicks, a double click, `WM_CONTEXTMENU` and both buttons' drags, a list box and an MLE scroll, text is selected along a line, the frame is sized, and a tap beside a dialog's button presses it
- **pm_metafile_test** — Metafiles as recorded pictures (ADR-0212), 57 checks:
  a metafile device context (`DevOpenDC(OD_METAFILE)`) with a presentation space, `DevCloseDC` giving the metafile's handle, `GpiCopyMetaFile`, `GpiDeleteMetaFile`, a deleted handle refused with `PMERR_INV_HMF`, a recording with a description;
  `GpiPlayMetaFile` into a memory bitmap (the picture pel for pel without its page, the description whole and cut, `PMF_SUPPRESS`, `PMF_RESET`, an option and a handle that are none), then in a window for three seconds, as recorded and doubled by a model transform (golden picture `pm_metafile_test`);
  the stored bits (`GpiQueryMetaFileLength`, `GpiQueryMetaFileBits`, their bounds) set into an empty metafile in two parts (`GpiSetMetaFileBits`), `GpiSaveMetaFile` refusing bits half set, deleting its handle and replacing no file, `GpiLoadMetaFile` with the picture and description back, a missing file and a file of another format.
- **pm_metaclip_test** — A metafile on the clipboard between programs (ADR-0212 step 4), 20 checks:
  the program records one, sets it with `WinSetClipbrdData(CF_METAFILE)` (a handle that is none refused;
  the handle then the clipboard's, not deleted by the program) and waits for itself as a child, which finds a metafile of its own on the clipboard playing the same picture with its description (`pm_metaclip_child:` lines, its failures the parent's check);
  the parent's handle kept while nobody changes the clipboard, freed by `WinEmptyClipbrd`, after which a second child finds none;
  a third child empties the clipboard, and the parent, which had set a metafile and text, finds neither, its metafile freed.
- **pm_psdefault_test** — A presentation space's defaults on a memory PS (the PM Reference's `GpiSetDef*`):
  `GpiSetDefArcParams` / `GpiQueryDefArcParams` (`GpiQueryArcParams` by ordinal, as Open Watcom lacks it), `GpiSetDefAttrs` / `GpiQueryDefAttrs` (the line colour's default, `GpiSetAttrs`' default mask, an invalid line type refusing all),
  `GpiSetDefViewingLimits` / `GpiQueryDefViewingLimits`, a current value at the default following a new one, a set one staying, `GpiResetPS` restoring the defaults and keeping them
- **pm_box_test** — `GpiBox`'s rounded corners on a memory presentation space's bitmap, read back by `GpiQueryPel`: corners rounded off, sides and inside drawn, square corners when one axis is 0, a negative rounding refused
- **pm_stddlg_test** — The standard file dialog subclassed by a dialog procedure (a file name typed in a scripted session) and the font dialog (a font picked, its `FATTRS` given to `GpiCreateLogFont`), structure sizes, the spooler and `DevEscape` / `DevPostDeviceModes`; a modeless Save As dialog (`FDM_ERROR` answered 0:
  the dialog's own message; replacing an existing file:
  No keeps the dialog, Yes ends it); a font dialog with `FNTS_OWNERDRAWPREVIEW` whose owner paints the preview, three-state emphasis boxes, `flStyleMask`; 56 ok/FAIL lines and a golden picture of the Open dialog *Calls:*
  WinFileDlg, WinDefFileDlgProc, WinFontDlg, SplEnumQueue, SplQmOpen, DevEscape
- **pm_switch_dde_test** — Switch-list entries, atom tables (string and integer atoms, usage counts), a DDE conversation between two windows (a request, a command, an item kept up to date, data sent unasked),
  `WinQuerySessionTitle` / `WinQueryTaskTitle` / `WinQueryTaskSizePos`, `WinStartApp` of a copy of itself (its first frame taking `swpInitial` and `pszTitle`, `SAF_BACKGROUND`) and `WM_APPTERMINATENOTIFY`,
  `DosInsertMessage` / `DosQueryMessageCP`;
  90 ok/FAIL lines.
  The child copy finds its mode in `pib_pchcmd` *Calls:* WinStartApp, WinAddSwitchEntry, WinQuerySwitchList, WinAddAtom, WinDdeInitiate, DosInsertMessage
- **nest_test** — Starts itself through `DosExecPgm` without end; Warpine stops it at the process nesting limit (8 copies, one `refused rc=89` line, exit code 8) *Calls:* DosExecPgm, DosGetInfoBlocks
- **argv_test** — Run with arguments (`argv_test alpha beta gamma`):
  its `argc` / `argv` and environment, and those of an asynchronous child (own environment), a synchronous child and its grandchild; every process's id and parent id (`pib_ulpid` / `pib_ulppid`) against what `DosExecPgm` / `DosWaitChild` returned; `DosKillProcess` by that id; ok/FAIL lines.
  Children recognise their mode from `pib_pchcmd`. Needs an Open Watcom snapshot from 2026-08-11 or later *Calls:*
  DosExecPgm, DosWaitChild, DosKillProcess, DosGetInfoBlocks, DosQueryModuleName
- **nx_test** — Execute protection (ADR-0131), 24 checks:
  code copied into read-write memory, onto the stack or into a data object traps with XCPT_ACCESS_VIOLATION / XCPT_EXECUTE_ACCESS at its address; PAG_EXECUTE (DosAllocMem, DosSetMem) lets it run, and losing it traps again; with the argument `off` and `WARPINE_NX=off`, 16 checks:
  every copy runs *Calls:* DosAllocMem, DosSetMem, DosQueryMem, DosSetExceptionHandler The test runs a copy with `nx_test.permissions` beside it too:
  `execute-protection = false` as `WARPINE_NX=off`, `true` as none (ADR-0211 step 6).
- **threads_limit_test** — The session-wide `THREADS=` limit (run with `THREADS=70` in `C:\CONFIG.SYS` or `WARPINE_THREADS=70`):
  `DosCreateThread` fails with 164 at the limit, a child shares it, `DosExecPgm` fails with 89 without a slot, slots come back; children read their mode from `pib_pchcmd`; with the argument `cap` and `WARPINE_THREADS=1200`, one process past the old caps of 751 and 1024:
  1199 threads beside thread 1, twice, then 164 at the session's limit (ADR-0115 2026-12-08 addendum); ok/FAIL lines *Calls:*
  DosCreateThread, DosExecPgm, DosWaitThread, DosWaitChild, DosGetInfoBlocks
- **pm_winutil_test** — Tier 1's PMWIN and PMWP calls (ADR-0086) in 102 ok/FAIL checks:
  codepage string helpers, WinGetCurrentTime, WinCreateDlg from a template in memory and WinGetDlgMsg, dialog units, WinGetClipPS / WinGetScreenPS / WinInvertRect, WinIsWindowShowing, the clipboard's owner, viewer and formats,
  WinWaitMuxWaitSem, pointers made from a bitmap and drawn, system icons drawn by their handles, error information, libraries, user message types, min / max positions, WinStoreWindowPos / WinRestoreWindowPos *Calls:*
  WinUpper, WinCompareStrings, WinCpTranslateString, WinCreateDlg, WinGetDlgMsg, WinMapDlgPoints, WinGetClipPS, WinInvertRect, WinIsWindowShowing, WinSetClipbrdViewer, WinEnumClipbrdFmts, WinCreatePointer, WinDrawPointer, WinGetErrorInfo, WinLoadLibrary, WinGetMaxPosition, WinStoreWindowPos …
- **pm_track_test** — WinTrackRect / WinShowTrackRect (ADR-0089) in 11 ok/FAIL checks under a GUI script:
  a drag moves a rectangle and the release accepts; arrows size the right and top edges and Enter accepts; Esc cancels with the starting rectangle; TF_GRID and TF_ALLINBOUNDARY; the outline gone afterwards; a move on the desktop (`HWND_DESKTOP`, no PS), its outline the compositor's *Calls:*
  WinTrackRect, WinShowTrackRect, GpiQueryPel
- **pm_rect_text_test** — Rectangle helpers, WinDrawText (counts, line ends, DT_QUERYEXTENT, DT_WORDBREAK, DT_ERASERECT, invalid flags) and GpiPolyLine read back with GpiQueryPel; the results are drawn with WinDrawText; ok/FAIL lines *Calls:*
  WinSetRect, WinSetRectEmpty, WinCopyRect, WinOffsetRect, WinInflateRect, WinPtInRect, WinIntersectRect, WinUnionRect, WinSubtractRect, WinIsRectEmpty, WinEqualRect, WinDrawText, GpiPolyLine, GpiQueryPel
- **pm_menukey_test** — The menu bar from the keyboard:
  F10, the arrows (skipping a separator and a disabled item), Enter, a mnemonic, Esc; a cascade (View / Zoom) from the keyboard and with clicks; F1 → WM_HELP; no key reaches the client in menu mode; MM_STARTMENUMODE / MM_ENDMENUMODE;
  WM_INITMENU, WM_MENUSELECT and WM_MENUEND to the client;
  the MM_* item messages and their macros (MM_SETITEM, MM_SETITEMHANDLE, MM_SELECTITEM / MM_QUERYSELITEMID, MM_QUERYITEMRECT (a cascade's rows too), the default-item messages too), and a disabled Close in the FID_SYSMENU window; scripted;
  ok/FAIL lines; File / New made `MIA_NODISMISS` with `MM_SETITEMATTR` and chosen with Enter, menu mode going on until Esc (no `WM_MENUEND` before its command);
  the pointer over View's owner-drawn item and off it again, which redraws it highlighted, then plain ; `c` makes View / Zoom a conditional cascade (its golden picture shows the default's check mark);
  items inserted into and deleted from the Edit pull-down through its `hwndSubMenu` handle (ADR-0155) *Calls:*
  WM_SYSCOMMAND (SC_APPMENU), MM_STARTMENUMODE, MM_ENDMENUMODE, WM_COMMAND (CMDSRC_MENU), WM_HELP, WM_INITMENU, WM_MENUSELECT, WM_MENUEND, MM_SETITEMATTR / QUERYITEMATTR / QUERYITEMTEXT / SETITEMTEXT / ITEMPOSITIONFROMID / ITEMIDFROMPOSITION / QUERYITEM / INSERTITEM / DELETEITEM, WinWindowFromID(FID_SYSMENU)
- **pm_framectl_test** — Frame controls as windows (ADR-0142):
  a standard frame's `FID_TITLEBAR`, `FID_SYSMENU` and `FID_MINMAX`; the title bar's text is the frame's (`WinSetWindowText` on it titles the frame), `TBM_SETHILITE` / `TBM_QUERYHILITE`; the title bar and min / max control destroyed and `WM_UPDATEFRAME` sent:
  gone, the client taller; `WinCreateFrameControls(FCF_TITLEBAR)` brings the title bar back; `TBM_SETHILITE(FALSE)` holding; `WM_QUERYFRAMECTLCOUNT` / `WM_FORMATFRAME` with the title-bar controls, the title bar's place; `FS_SIZEBORDER` and the scroll bar removed with `WM_UPDATEFRAME`; a frame's messages are its frame control's:
  `WM_USER + 1` sent or posted to the frame does not reach the client, `WM_COMMAND` does, with the client's handle (28 checks)
- **pm_swapbutton_test** — `SV_SWAPBUTTON`: set TRUE, a scripted left click arrives as `WM_BUTTON2DOWN` / `UP`; set FALSE again, the next as `WM_BUTTON1DOWN`; `SV_CXDBLCLK` / `SV_CYDBLCLK` positive (the system font's, by default)
- **pm_popupcascade_test** — Cascades in a pop-up menu (WinPopupMenu):
  by keyboard two levels deep, a conditional cascade choosing its default (MS_CONDITIONALCASCADE, MM_SETDEFAULTITEMID) or opened with Right, Esc closing one level then the menu; by the pointer, resting on a row opens its cascade;
  the owner's `WM_INITMENU` before each opening (checking an item, which shows), `WM_MENUSELECT` (TRUE for each choice) and `WM_MENUEND`, `WM_INITMENU` as each cascade opens; a menu worked with mouse button 2 (`PU_MOUSEBUTTON2`);
  17 checks *Calls:*
  WinPopupMenu, WinLoadMenu, MM_QUERYITEM, MM_SETDEFAULTITEMID, WM_INITMENU, WM_MENUSELECT, WM_MENUEND
- **pm_cascade_test** — Menu cascades three levels deep:
  by keyboard (Right opens the next level, Left closes one, Enter chooses), and by the pointer (resting on a row opens its cascade, a click chooses); WM_INITMENU before each level opens; ok/FAIL lines *Calls:*
  WinCreateStdWindow (FCF_MENU), WM_COMMAND, WM_INITMENU
- **pm_dlgmenu_test** — A menu bar in a dialog:
  `WinLoadMenu` with the dialog as frame, `WinSetOwner`, `WM_UPDATEFRAME(FCF_MENU)` in `WM_INITDLG`; the menu bar's place in the dialog; File / Choose clicked, then chosen again with F10 Enter Enter, and File / Close clicked (scripted), Close ending the dialog; the menu destroyed with it; ok/FAIL lines *Calls:*
  WinDlgBox, WinLoadMenu, WinSetOwner, WinSendMsg, WinQueryWindowPos, WinDefDlgProc, WinDismissDlg
- **pm_scroll_test** — Scroll bars (arrows, shaft, slider drag, keys sent to the bars, SBM_* clamping, SBCDATA, SV_FIRSTSCROLLRATE / SV_SCROLLRATE) and the PM text cursor; ok/FAIL lines *Calls:*
  WC_SCROLLBAR, SBM_SETSCROLLBAR / SETPOS / QUERYPOS / QUERYRANGE / SETTHUMBSIZE, WM_VSCROLL, WM_HSCROLL, WM_CHAR, WinSetSysValue, WinCreateCursor, WinShowCursor, WinQueryCursorInfo, WinDestroyCursor
- **pm_mle_test** — The MLE's text messages (ADR-0148):
  the changed flag, MLM_INSERT / MLM_DELETE, MLM_QUERYTEXTLENGTH, the text limit, MLM_SEARCH (find, select the match, change all), one level of undo and redo, MLN_CHANGE;
  import and export through a transfer buffer in CR LF and LF formats, the formatted lengths, MLM_QUERYSELTEXT, the tab stop, refresh off and on, the format rectangle (word wrap at its width); typed text undone in one step;
  ok/FAIL lines (57 checks) *Calls:*
  MLM_QUERYCHANGED, MLM_SETCHANGED, MLM_INSERT, MLM_DELETE, MLM_SEARCH, MLM_UNDO, MLM_SETTEXTLIMIT, MLM_IMPORT, MLM_EXPORT, MLM_FORMAT, MLM_SETFORMATRECT
- **pm_mle_scroll_test** — An MLE with scroll bars holding a long text, the Universal Declaration of Human Rights (bound as a resource, ADR-0148):
  the line messages without and with word wrap, `MLM_SETFIRSTCHAR` / `MLM_QUERYFIRSTCHAR`, `WM_VSCROLL` to the MLE (a line, a page, the slider) and `MLN_VSCROLL` to the owner; a click on the scroll bar's down arrow and the wheel move the view, not the caret (scripted, 23 checks; golden picture `pm_mle_scroll_bars`) *Calls:*
  MLM_QUERYLINECOUNT, MLM_CHARFROMLINE, MLM_LINEFROMCHAR, MLM_QUERYLINELENGTH, MLM_SETFIRSTCHAR, MLM_QUERYFIRSTCHAR, WM_VSCROLL, DosGetResource
- **pm_helpview_test** — The help window's viewer (ADR-0146 phase 2):
  WPHELP.HLP's Objects panel; Tab and Enter follow its first link (Folders), Esc goes back, Tab Tab Enter follows the second (Data files), and a click follows that panel's link back to Objects; a second library (a resource written to C:)
  whose launch link starts this program again, with a `:font.` line and a link into WPHELP.HLP; a timer reads the help window's title (13 checks); the integration test chooses Services → Search, Options → Previous and Help → Using help from the window's menu bar *Calls:*
  WinCreateHelpInstance, HM_DISPLAY_HELP, WinQueryFocus, WinQueryWindowText
- **pm_help_test** — Context-sensitive help through help tables (ADR-0143):
  an `RT_HELPTABLE` / `RT_HELPSUBTABLE` resource (`HELPITEM`, `SUBITEMSIZE`) read for `WM_HELP` reaching the frame — the focus window's item, a menu item's (`CMDSRC_MENU`) — the client made active by `HM_SET_ACTIVE_WINDOW` with its own entry, `HM_HELPSUBITEM_NOT_FOUND` (TRUE:
  handled; FALSE:
  extended help, `HM_EXT_HELP_UNDEFINED`), `HM_EXT_HELP`, `HM_KEYS_HELP` / `HM_QUERY_KEYS_HELP`, `HM_HELP_CONTENTS`, `HM_HELP_INDEX` (`WPHELP.HLP`'s index); a non-modal message box's Help (the `HK_HELP` hook with `HLPM_WINDOW` and its id, then its subtable item); panels of `WPHELP.HLP` read back as the help window's title;
  a help instance set up while it runs: title, panel numbers, libraries, tables, the panel for *Using help*, size, and `HM_QUERY` (60 checks) *Calls:*
  WinCreateHelpInstance, WinAssociateHelpInstance, HM_SET_ACTIVE_WINDOW, HM_EXT_HELP, HM_KEYS_HELP, HM_HELP_CONTENTS, HM_HELP_INDEX
- **pm_ddf_test** — Help text a program makes, and what the help window tells it (ADR-0254), as a 32-bit and as a WE program (`we.mk`):
  two places of a panel (`:ddf.`) filled by the program with text, fonts, colours, lists, links, a bitmap and a metafile; asked for again, and by another window (`HM_SET_OBJCOM_WINDOW`);
  push buttons added, kept out and pressed; a menu bar and keys of the program's own, and a tutorial. With `look` it shows the page and waits.
  *Calls:* DdfInitialize … DdfBitmap, HM_QUERY_DDF_DATA, HM_INVALIDATE_DDF_DATA, HM_NOTIFY, HM_CONTROL, HM_ACTIONBAR_COMMAND, HM_TUTORIAL, HM_SET_USERDATA
- **kept_data_test** — what a user has on drive C, left by one Warpine and checked by another (ADR-0252):
  values in the user profile and a private one, a window's place, a folder and a program object, a file's extended attribute and attributes, a metafile, a message file; with `package`, a package's profile and folder.
  `tools/old_data.sh` runs `make` with an older release, the integration tests `check` what it left
- **pm_profile_test** — PMSHAPI profiles (write, query, enumerate, delete, private INI files, PMERR_* codes, PrfQueryProfile, PrfReset to a new user profile and back with PL_ALTERED, the 1.x program list over `WPProgram` objects:
  PrfAddProgram, PrfChangeProgram, PrfRemoveProgram, PrfDestroyGroup refusing `SGH_ROOT`, PrfQueryDefinition and PrfQueryProgramTitles reading them back, sizes and too-small buffers) and the HELPMGR help-instance calls; `make we` builds it as a WE program (`we.mk`); ok/FAIL lines *Calls:*
  PrfOpenProfile, PrfCloseProfile, PrfQueryProfile, PrfReset, PrfQueryProfileInt / String / Size / Data, PrfWriteProfileString / Data, WinCreateHelpInstance, WinAssociateHelpInstance, WinQueryHelpInstance, WinDestroyHelpInstance
- **pm_paint_test** — Update rectangles (WinInvalidateRect / WinValidateRect / WinQueryUpdateRect / WinBeginPaint, one WM_PAINT per window), WinScrollWindow, WinDrawBorder; ok/FAIL lines and a picture *Calls:*
  WinInvalidateRect, WinValidateRect, WinQueryUpdateRect, WinBeginPaint, WinScrollWindow, WinDrawBorder, GpiQueryPel
- **pm_extras_test** — The calls Warpine designed itself (ADR-0218), as a 32-bit and as a WE program (`we.mk`):
  regions of a shape against the pels the shape paints, raised and sunken borders, `DosSysCtl`, a font dialog whose sample is given palette colours, an Open dialog with the read-only check box (alone with the argument `dialog`; `font`:
  the font dialog alone, for a colour dragged from the Color Palette); 45 ok/FAIL checks and two golden pictures *Calls:*
  GpiCreateEllipticRegion, GpiCreateRoundRectRegion, GpiCreatePolygonRegion, WinDrawBorder (DB_RAISED, DB_DEPRESSED), DosSysCtl, WinFontDlg (FNTM_COLORCHANGED), WinFileDlg (WRP_FDS_READONLYBOX)
- **pm_processes_test** — What the process manager (ADR-0231) lists and ends, Ctrl+Shift+Esc opening it:
  programs with a child each, one without a window, one that hangs and one that will not close, which also tries to open the manager by messages.
  Ended by the user (or a script), each says how it ended; with the argument `family`, a program with a child for a package; with `starter`, one that starts that package
- **pm_region_test** — Regions (combine, query, rectangles in four orders), clip regions and clip paths, areas with both fill rules, paths filled / stroked / outlined / turned into regions, polygons and curves, window update regions; ok/FAIL lines and a picture compared with a golden signature *Calls:*
  GpiCreateRegion, GpiCombineRegion, GpiSetClipRegion, GpiBeginArea, GpiBeginPath, GpiFillPath, GpiStrokePath, GpiPolygons, GpiPolySpline, WinQueryUpdateRegion; line ends and joins (`GpiSetLineEnd` / `GpiSetLineJoin`, a square end past the line's start)
- **pm_combo_spin_test** — A client window with drop-down, drop-down-list and simple combination boxes, a numeric and a read-only string spin button, an owner-drawn list box (`WM_MEASUREITEM`, one item left to the list box) and a user button, driven by a scripted session; ok/FAIL lines and a golden picture *Calls:*
  WC_COMBOBOX, CBM_*, CBN_*, WC_SPINBUTTON, SPBM_*, SPBN_*, WM_MEASUREITEM, WM_DRAWITEM, BN_PAINT
- **pm_presparam_test** — Presentation parameters (set, query with inheritance and colour indices, remove, `PRESPARAMS` of `WinCreateWindow` and a dialog template, `WM_PRESPARAMCHANGED`) and the built-in controls drawn in them,
  the `SS_*` static styles (text alignment, group box, rectangles, frames, icons, bitmap, autosize), class styles (`CS_SIZEREDRAW`, `CS_SYNCPAINT`, `CS_CLIPCHILDREN`), `WM_ERASEBACKGROUND` and `WinLockWindowUpdate`;
  ok/FAIL lines and a golden picture; WM_PRESPARAMCHANGED sent before WinSetPresParam returns;
  a static text wrapped onto lines (DT_WORDBREAK) and a list box with a bigger face's rows and its selection in its PP_HILITE* colours (in the golden picture) *Calls:*
  WinSetPresParam, WinQueryPresParam, WinRemovePresParam, WinLockWindowUpdate, WM_ERASEBACKGROUND, WC_STATIC, GpiQueryPel
- **pm_mlefont_test** — An MLE's font (`MLM_SETFONT` / `MLM_QUERYFONT` with a `FATTRS`), colours (`MLM_SETTEXTCOLOR` / `MLM_SETBACKCOLOR` and queries, `MLE_INDEX` / `MLE_RGB`), a typed Tab, and `MLFFMTRECT_LIMITVERT` with `MLN_PIXVERTOVERFLOW` (the owner makes room once and answers TRUE;
  scripted) and a refused rectangle; then a font whose rows do not fit (`MLN_OVERFLOW`, `MLFEFR_FONT`), a key and `MLM_IMPORT` past the text limit (`MLN_TEXTOVERFLOW`, `MLFETL_TEXTBYTES`); ok/FAIL lines (33 checks) *Calls:*
  MLM_SETFONT, MLM_QUERYFONT, MLM_SETTEXTCOLOR, MLM_SETBACKCOLOR, MLM_SETFORMATRECT, WinQueryPresParam
- **pm_wcmenu_test** — A menu made by `WinCreateWindow(WC_MENU)` from an inline menu template (its `pCtlData`) and an empty one (NULL); as `FID_MENU` it becomes the menu bar on `WM_UPDATEFRAME(FCF_MENU)`, and F10 Enter (scripted) chooses its first item; ok/FAIL lines (10 checks) *Calls:*
  WinCreateWindow, WinQueryClassName, MM_QUERYITEMCOUNT, MM_QUERYITEMTEXT, MM_INSERTITEM, WM_UPDATEFRAME
- **pm_helpart_test** — A help panel (its own library, a resource written to C:)
  with a fitted picture (`:artwork fit.`), a hypergraphic one (`:artlink.`) and a run-in one; Tab and Enter (scripted) follow the picture's link; ok/FAIL lines (6 checks) *Calls:*
  WinCreateHelpInstance, WinAssociateHelpInstance, HM_DISPLAY_HELP, DosGetResource
- **pm_ctlpp_test** — A slider's ribbon strip (`PP_HILITEBACKGROUNDCOLOR`), button arrows (`PP_ARROWCOLOR`) and shaft and arm edges (`PP_BORDERLIGHTCOLOR` / `PP_BORDERDARKCOLOR`), a value set's borders (`PP_BORDERCOLOR`) and selection box (`PP_HILITEBACKGROUNDCOLOR`), a circular slider's ticks and knob (`PP_ARROWCOLOR`) and buttons (`PP_BUTTONBACKGROUNDCOLOR`);
  ok/FAIL lines (9 checks), the colours counted in a screen dump *Calls:*
  WinSetPresParam, WinQueryPresParam, SLM_SETSLIDERINFO, VM_SETITEM, VM_SELECTITEM
- **pm_background_test** — Backgrounds of the built-in controls (ADR-0208):
  a frame whose client has a dark navy `PP_BACKGROUNDCOLOR`, its labels of the default colour turning white (WCAG 2.2's 4.5:1) and one of the program's own navy kept and outlined;
  a frame with Warpine's `WRP_PP_BACKGROUNDIMAGE`, a tiled checkerboard `.BMP` the sample writes, its labels outlined, its entry field holding a scaled picture of its own and its list box none;
  the attribute read back whole, inherited (not with `QPF_NOINHERIT`) and removed.
  A golden picture (`gui_pm_background_test`); with `/STAY` it waits for its session's end, as the Shell's palette test drops on it and applies to it by keyboard (`gui_the_color_palette_colours_another_programs_window_and_keeps_it`) *Calls:*
  WinSetPresParam, WinQueryPresParam, WinRemovePresParam (`WRP_PP_BACKGROUNDIMAGE`)
- **pm_chrome_font_test** — A frame's title bar and menu bar in `PP_FONTNAMESIZE` faces (the menu's items laid out in its font, `MM_QUERYITEMRECT`) and a `WinPopupMenu` menu in its own `PP_MENUBACKGROUNDCOLOR` and `PP_FONTNAMESIZE`, the title and menu bars growing with a 24-point font and the client laid out below them; ok/FAIL lines (15 checks), the pop-up's colour counted in a screen dump *Calls:*
  WinSetPresParam, WinQueryPresParam, WinCreateMenu, MM_QUERYITEMRECT, WinPopupMenu
- **pm_chrome_pp_test** — A frame's title bar and menu bar in presentation parameters:
  `PP_ACTIVETEXTBGNDCOLOR` / `PP_ACTIVETEXTFGNDCOLOR` on the frame (inherited by its title bar), `PP_MENUBACKGROUNDCOLOR` / `PP_MENUFOREGROUNDCOLOR` on a `WinCreateMenu` menu bar; ok/FAIL lines (6 checks), the colours counted in a screen dump *Calls:*
  WinSetPresParam, WinQueryPresParam, WinCreateMenu, MM_INSERTITEM
- **pm_msg_hook_test** — Input, send, message-filter and help hooks (`WinSetHook` / `WinReleaseHook`, swallowing and changing messages), the destroy-window hook after `WM_DESTROY` while the window exists,
  the code-page changed hook after `WinSetCp`, the find-word hook breaking `WinDrawText(DT_WORDBREAK)`'s line, the check-message-filter, message-input and device-context hooks, `WinPostQueueMsg`,
  `WinBroadcastMsg` in all its modes (`BMSG_FRAMEONLY` reaching the client through its frame), `WinInSendMsg`, `WinWaitMsg`, `WinWaitEventSem`, `WinRequestMutexSem`;
  ok/FAIL lines *Calls:*
  WinSetHook, WinReleaseHook, WinCallMsgFilter, WinBroadcastMsg, WinPostQueueMsg, WinInSendMsg, WinWaitMsg
- **pm_frame_accel_test** — Frame controls and layout (`WinCreateFrameControls`, `WinCalcFrameRect`, `WM_FORMATFRAME`, frame scroll bars), accelerator tables made, copied and destroyed in memory, `WinLoadMessage` / `WinLoadString` from `wrc` tables, `WinQueryVersion`, `WinSetWindowBits`, `WinSetMultWindowPos`, `WinFlashWindow`, dialog-item shorts; ok/FAIL lines *Calls:*
  WinCreateFrameControls, WinCalcFrameRect, WinCreateAccelTable, WinCopyAccelTable, WinLoadMessage, WinSetMultWindowPos, WinSetDlgItemShort
- **pm_circslider_test** — The circular slider:
  `WinRegisterCircularSlider`, the `CSM_*` messages (defaults, refused ranges / steps / values, the radius, bitmap data), then keys, the − / + buttons and a press and drag on a `CSS_360 | CSS_POINTSELECT` dial in a scripted session; `CSN_CHANGED`, `CSN_TRACKING`, `CSN_SETFOCUS`; 30 ok/FAIL lines *Calls:*
  WinRegisterCircularSlider, WC_CIRCULARSLIDER, CSM_SETRANGE / QUERYRANGE / SETVALUE / QUERYVALUE / QUERYRADIUS / SETINCREMENT / QUERYINCREMENT / SETBITMAPDATA, CSN_CHANGED, CSN_TRACKING, CSN_SETFOCUS
- **pm_slider_valueset_test** — Sliders (scales, buttons, detents, ribbon strip, read-only, owner-drawn arm, vertical) and value sets (colour, colour-index, text items, right-to-left, owner-drawn item, surrounding and item background) driven by a scripted session of drags, clicks and keys; ok/FAIL lines and a golden picture *Calls:*
  WC_SLIDER, SLM_*, SLN_*, WC_VALUESET, VM_*, VN_*, WM_DRAWITEM
- **pm_create_test** — WM_CREATE's CREATESTRUCT (every field from WinCreateWindow, a standard window's client named FID_CLIENT under its frame), a client answering TRUE failing WinCreateStdWindow,
  and a wrc dialog's items of the program's classes getting WM_CREATE before WM_INITDLG, in template order, each before the next item is made (control data in mp1, pointers into the template checked against DosGetResource's),
  the refusing item left out, and the same for a notebook page's dialog, whole when the notebook's owner hears of the page;
  ok/FAIL lines *Calls:*
  WinCreateWindow, WinCreateStdWindow, WM_CREATE, CREATESTRUCT, WinDlgBox, WinWindowFromID, DosGetResource
- **pm_ctldata_test** — A wrc dialog (pm_ctldata_test.rc) whose slider and value set take SLDCDATA / VSCDATA from CTLDATA (cbSize written as two words:
  wrc stores every CTLDATA number in two bytes), VN_HELP from a value set given WM_HELP, and a circular slider asking its owner for its background (CSN_QUERYBACKGROUNDCOLOR); closes itself after a second; ok/FAIL lines *Calls:*
  WinDlgBox, WC_SLIDER, WC_VALUESET, WC_CIRCULARSLIDER, SLM_QUERYTICKPOS, VM_QUERYITEMATTR, VM_SELECTITEM, WM_HELP, VN_HELP, CSN_QUERYBACKGROUNDCOLOR
- **pm_playback_test** — Message interest and journal playback:
  `WinSetMsgInterest` without a message-control hook doing nothing; with one, `WinSetMsgInterest(SMI_NOINTEREST)` and `WinSetClassMsgInterest(SMI_AUTODISPATCH)` asking it (`MCHK_MSGINTEREST`, `MCHK_CLASSMSGINTEREST` with the class name);
  the loop never seeing the message of no interest nor the auto-dispatched one, which the window procedure gets; a journal-playback hook on the system queue playing "abc" to the focus window, one key after a 30 ms wait it asks for;
  `WinPeekMsg` playing a key due now and returning FALSE at once for one due later; ok/FAIL line per check *Calls:*
  WinSetMsgInterest, WinSetClassMsgInterest, WinSetHook (HK_MSGCONTROL, HK_JOURNALPLAYBACK), WinReleaseHook, WinGetMsg, WinSetFocus
- **pm_frame_state_test** — Frame states:
  a modeless dialog minimized, maximized and restored by `WinSetWindowPos` (its procedure asked with `WM_MINMAXFRAME`, told of its sizes); `QWS_FLAGS` (`FF_ACTIVE`, `FF_SELECTED`, `FF_DIALOGBOX`, `FF_OWNERDISABLED`);
  `WinSetActiveWindow` refusing a disabled frame and activating a minimized one, which takes the focus; `WinSetMultWindowPos(SWP_MAXIMIZE)` asking the client (TRUE keeps the frame);
  `SWP_ZORDER` of a child, and from a subclassed `WM_FORMATFRAME` placing one more control on top and then at the bottom; ok/FAIL line per check *Calls:*
  WinLoadDlg, WinSetWindowPos, WinSetMultWindowPos, WinSetActiveWindow, WinQueryActiveWindow, WinQueryFocus, WinQueryWindowUShort (QWS_FLAGS, QWS_XRESTORE), WinEnableWindow, WinSubclassWindow, WinQueryWindow (QW_TOP, QW_BOTTOM)
- **pm_frame_scroll_test** — Frame scroll bars (`FCF_VERTSCROLL` / `FCF_HORZSCROLL`) clicked and dragged in a scripted session, `WM_VSCROLL` / `WM_HSCROLL` to the client, client drawing and `GpiQueryPel` at the client's place in the frame; 68 ok/FAIL lines and a golden picture *Calls:*
  WinCreateStdWindow, SBM_*, WM_VSCROLL, GpiQueryPel
- **pm_charbundle_test** — `GpiSetAttrs` / `GpiQueryAttrs` with the CHARBUNDLE angle, shear, direction, alignment, extra, break extra and mode, defaults and validation; 37 ok/FAIL lines *Calls:* GpiSetAttrs, GpiQueryAttrs, GpiQueryCharAngle
- **pm_modal_filter_test** — Message-filter hooks in the modal loops of dialogs and message boxes, and `FDM_FILTER` / `FDM_VALIDATE` / `FDM_ERROR` / `FNTM_*` answered by subclassing dialog procedures of the standard dialogs (self-driving:
  families and styles filtered by their `FNTI_*` field, `FNTM_UPDATEPREVIEW` with the sample's window); 33 ok/FAIL lines *Calls:*
  WinSetHook(HK_MSGFILTER), WinDlgBox, WinMessageBox, WinFileDlg, WinFontDlg
- **pm_child_dialog_test** — A dialog loaded with the client as parent is embedded in it:
  its parent and position, no activation, a click on its button and on its own area reach the dialog procedure, typing into its entry field, destroyed with the frame (15 checks, golden picture) *Calls:*
  WinLoadDlg, WinSetWindowPos, WinQueryWindowPos, WinMapWindowPoints, WinQueryActiveWindow, WinQueryFocus, WinDestroyWindow
- **pm_embdlg_test** — A dialog embedded in a client draws the title bar and dialog border its template asks for (ADR-0069), and its title bar drags it within the client, `SC_MOVE` and the arrows move it with the keyboard;
  its title bar's system-menu icon opens its system menu (Move chosen by its mnemonic, posted as `WM_SYSCOMMAND(SC_MOVE, CMDSRC_MENU)`) and its Close button posts `WM_SYSCOMMAND(SC_CLOSE)`, which `WinDefDlgProc` makes `WM_CLOSE`;
  WinWindowFromPoint finds a window of the program's own class inside it, and a click on that window and on the title bar reach them in their coordinates;
  Tab goes from the client's entry field through its button into the dialog and back out to the client, Shift+Tab back in, Space presses the dialog's button (23 checks on both desktops, golden picture) *Calls:*
  WinLoadDlg, WinCreateWindow, WinWindowFromPoint, WinMapWindowPoints, WinDefDlgProc, WinDefWindowProc, WinQueryFocus
- **pm_lazydrag_test** — The lazy drag (ADR-0045):
  Alt+button 2 posts WM_PICKUP and the client picks objects up (DrgAllocDraginfo, then DrgReallocDraginfo for the second, DrgLazyDrag each time, DrgQueryDragStatus `DGS_LAZYDRAGINPROGRESS`);
  the pointer moves freely over a target window, which gets DM_DRAGOVER with the two-item set and WM_MOUSEMOVE;
  Ctrl+button 2 drops there (DM_DROP with DO_COPY, its xDrop / yDrop) and the source gets DM_DROPNOTIFY naming the target and frees the DRAGINFO; a third pick-up is cancelled (DrgCancelLazyDrag:
  DM_DROPNOTIFY with no target), a fourth dropped by DrgLazyDrop with DO_MOVE; before it ends, a lazy drag from a window it then destroys and one whose DRAGINFO it then frees each end (DrgQueryDragStatus 0, ADR-0045) (29 checks on both desktops) *Calls:*
  WM_PICKUP, DrgLazyDrag, DrgLazyDrop, DrgCancelLazyDrag, DrgReallocDraginfo, DrgQueryDragStatus, DM_DRAGOVER, DM_DROP, DM_DROPNOTIFY
- **pm_widemenu_test** — Pull-downs as wide as their items:
  a menu bar made with MM_INSERTITEM whose pull-down holds a long item with key text and an MIS_OWNERDRAW item its owner measures 260 pels wide (WM_MEASUREITEM's rclItem.xRight) and draws; a click far past 120 pels chooses the long item; 4 checks, scripted, on both desktops, with a golden picture *Calls:*
  MM_INSERTITEM, WM_MEASUREITEM, WM_DRAWITEM (OWNERITEM), WM_COMMAND
- **pm_mleundo_test** — An MLE's undo history (ADR-0174):
  OS/2's single undo by default (a second MLM_UNDO redoes), and with MLM_WRPSETUNDOLEVELS three changes stepped back with MLM_UNDO and forward with MLM_WRPREDO, a new change ending redo, MLM_RESETUNDO forgetting it; 16 checks, no input *Calls:*
  MLM_WRPSETUNDOLEVELS, MLM_WRPQUERYUNDOLEVELS, MLM_WRPREDO, MLM_WRPQUERYREDO, MLM_UNDO, MLM_QUERYUNDO, MLM_RESETUNDO, MLM_INSERT
- **pm_picbutton_test** — Push buttons with pictures:
  BS_ICON, BS_MINIICON with BS_TEXT, BS_BITMAP (a bit map made in memory), BS_NOBORDER with BS_NOPOINTERFOCUS, and a disabled one, each given BTNCDATA.hImage; clicks give WM_COMMAND (not the disabled one); 7 checks, scripted, with a golden picture *Calls:*
  WinCreateWindow (BTNCDATA), WinQuerySysPointer, GpiCreateBitmap, WinEnableWindow, WM_COMMAND
- **pm_cnrlazy_test** — The container's lazy drag (ADR-0045):
  Alt+button 2 over a container gives its owner CN_PICKUP (the record, or NULL over white space), the owner marks it CRA_PICKED and calls DrgLazyDrag; Shift+button 2 over another container's record gives CN_DROPNOTIFY with a CNRLAZYDRAGINFO, not CN_DROP; 15 checks, scripted *Calls:*
  WM_PICKUP, CN_PICKUP, CN_DRAGOVER, CN_DROPNOTIFY, CM_SETRECORDEMPHASIS / CM_QUERYRECORDEMPHASIS (CRA_PICKED), DrgLazyDrag, DM_DROPNOTIFY
- **pm_sendnest_test** — A window procedure that sends itself messages without end (ADR-0026):
  the sends nest a few hundred deep and stop at Warpine's limit (512, `MAX_FRAME_NESTING`), the send past it returning 0; every level returns, the outermost with the depth reached;
  a send is made again once they have unwound, and a second runaway nesting stops the same way;
  a modal dialog (`WinProcessDlg`) started at the deepest send ends with DID_ERROR, and one at the top level is still dismissed by its procedure, left to the caller hidden and destroyed by it (13 checks;
  `gui_pm_sendnest_test_stops_runaway_nesting`, `gui_a_modal_dialog_at_the_nesting_limit_ends_with_did_error`) *Calls:*
  WinSendMsg, WinCreateWindow (HWND_OBJECT), WinCreateDlg, WinProcessDlg
- **pm_drag_test** — Drag and drop within a process (its drag picture an outline icon, `DRG_TRANSPARENT`, in a closed polygon frame, `DRG_POLYGON`):
  string handles, DRAGINFO items, DrgVerify* and DrgQueryNativeRMF;
  a button-2 drag from the client onto an ordered container (WM_BEGINDRAG, DrgDrag, CN_DRAGAFTER with CMA_FIRST, DrgSetDragImage, CN_DROP inserting a record, DrgFreeDraginfo refused during the drop),
  from that record onto a refusing window (CN_INITDRAG, DOR_NEVERDROP, DM_DRAGLEAVE) and inside a value set from a draggable item onto a droponable one (VN_INITDRAG, VN_DRAGOVER, VN_DROP),
  then two drags ended with F1 (DM_DROPHELP posted to the client;
  VN_DROPHELP from the value set to its owner, naming the item) (50 checks, golden picture) *Calls:*
  Drg*, WM_BEGINDRAG, DM_DRAGOVER / DM_DRAGLEAVE / DM_DROP / DM_DROPHELP, CN_INITDRAG / CN_DRAGAFTER / CN_DROP, VN_INITDRAG / VN_DRAGOVER / VN_DROP / VN_DROPHELP
- **pm_dropfiles_test** — Files dragged and dropped (ADR-0068):
  `DrgAcceptDroppedFiles` on an object window (DM_DRAGOVER / DM_DROP left to WinDefWindowProc copying C:\DROPME.TXT into C:\INBOX, DM_DRAGFILECOMPLETE, a refused type, DM_DRAGERROR);
  DrgQueryDraginfoPtr / DrgQueryDraginfoPtrFromHwnd / DrgReallocDraginfo, then a scripted session drops a host file inside drive C on the client (DM_DRAGOVER, DM_DROP, the file read by its container and source names), a host directory outside the drives (nothing arrives) and the file on a refusing half (DM_DRAGLEAVE);
  drags with Ctrl held (DrgDragFiles, DO_COPY, TRUE), its files made by the sample, later or not at all, by the system, and refused, with DM_DRAGFILECOMPLETE for each; clicks and drags with button 2 on a child that leaves them to WinDefWindowProc (WM_CONTEXTMENU, WM_BEGINDRAG, WM_ENDDRAG reach its owner);
  `DM_DRAGERROR` answered `DME_REPLACE` and with a new name; Alt+F8 set as `SV_BEGINDRAGKB` (WM_BEGINDRAG with fPointer FALSE); ok/FAIL lines, a golden picture *Calls:*
  DrgDragFiles, DM_RENDERFILE / DM_FILERENDERED / DM_RENDER / DM_RENDERCOMPLETE, WinSetSysValue (SV_BEGINDRAGKB), DrgQueryDraginfoPtr, DrgQueryDraginfoPtrFromHwnd, DrgReallocDraginfo, DM_DRAGOVER / DM_DROP / DM_DRAGLEAVE, WM_ENDDRAG, WinDefWindowProc
- **pm_cnrtree_test** — WC_CONTAINER, stage 2a:
  CM_SORTRECORD calling the guest comparison function with pStorage, sorting each tree level, a CNRINFO pSortRecord placing an insertion, CM_EXPANDTREE / CM_COLLAPSETREE with CN_EXPANDTREE / CN_COLLAPSETREE, a click on the expander, the scroll bar's down arrow with CN_SCROLL (golden picture) *Calls:*
  CM_SORTRECORD, CM_EXPANDTREE, CM_COLLAPSETREE, CN_SCROLL, WinWindowFromID(CID_VSCROLL)
- **pm_cnrgrid_test** — WC_CONTAINER, third stage:
  a tree view with tree lines, a TREEITEMDESC folder expander and CM_MOVETREE (and one refused under its own child);
  an icon view with a record stacked at the bottom, CM_SETGRIDINFO / CM_QUERYGRIDINFO / CM_ARRANGE on the grid, a square marked unavailable through GRIDINFO.pGrid and CM_ARRANGE(CMA_USER) skipping it, CM_ERASERECORD, CM_QUERYVIEWPORTRECT(CMA_WORKSPACE), CN_HELP;
  the patterns of CM_ARRANGE, CM_SNAPTOGRID, CM_SETTEXTVISIBILITY, CM_QUERYDRAGIMAGE, more records asked for (CN_QUERYDELTA), refused messages with their errors;
  a scripted session with a button-2 click and Shift+F10 (CN_CONTEXTMENU) and the wheel (CN_SCROLL) (76 checks, golden picture);
  the icon container subclassed with CA_OWNERPAINTBACKGROUND painting its own background (CM_PAINTBACKGROUND), and a CM_OPENEDIT edit kept when the focus moves to the tree *Calls:*
  CM_MOVETREE, CM_SETGRIDINFO, CM_QUERYGRIDINFO, CM_ARRANGE, CM_ERASERECORD, WM_CONTEXTMENU, CN_CONTEXTMENU, CN_HELP, CM_PAINTBACKGROUND, CM_OPENEDIT, CN_REALLOCPSZ, CN_ENDEDIT, WinSubclassWindow
- **pm_cnrdetail_test** — WC_CONTAINER details view, second stage:
  four columns wider than the container split after the first at pFieldInfoLast / xVertSplitbar, CM_QUERYVIEWPORTRECT of both panes, CM_SCROLLWINDOW across with CN_SCROLL (CMA_HORIZONTAL), an owner-drawn CFA_OWNER column (WM_DRAWITEM with a CNRDRAWITEMINFO, one cell left to the container with FALSE), title edits by message;
  a scripted session dragging the split bar, scrolling the right pane and editing the title and a heading; a record's state in this container (CM_QUERYRECORDINFO), a search for a whole text (38 checks, golden picture) *Calls:*
  CM_SETCNRINFO (CMA_PFIELDINFOLAST, CMA_XVERTSPLITBAR), CM_QUERYVIEWPORTRECT, CM_SCROLLWINDOW, WM_DRAWITEM, CM_OPENEDIT (CID_CNRTITLEWND), CN_REALLOCPSZ
- **pm_cnricon_test** — WC_CONTAINER, stage 2b:
  the icon view with system icons, CM_FILTER calling the guest filter function with pStorage, CMA_FILTER, CM_ARRANGE writing ptlIcon, CM_QUERYRECORDRECT (CMA_ICON) / CM_QUERYRECORDFROMRECT, CM_OPENEDIT / CM_CLOSEEDIT with a refused CN_REALLOCPSZ;
  scripted Alt+click edits kept by a click (the text copied into the owner's buffer) and discarded with Esc; a pel of the folder icon read back (34 checks, golden picture) *Calls:*
  CM_FILTER, CM_ARRANGE, CM_QUERYRECORDFROMRECT, CM_OPENEDIT, CM_CLOSEEDIT, CN_BEGINEDIT, CN_REALLOCPSZ, CN_ENDEDIT, WinQuerySysPointer
- **login_share_test** — Two programs started on their own (no Warpine parent) share a named block, shared event semaphores and a named queue through the login session; a program of a private session finds none of them (`owner`, `visitor` and `stranger` modes; 8 + 8 + 3 checks) *Calls:*
  DosAllocSharedMem, DosGetNamedSharedMem, DosCreateEventSem, DosOpenEventSem, DosPostEventSem, DosWaitEventSem, DosCreateQueue, DosOpenQueue, DosWriteQueue, DosReadQueue
- **shmem_test** — Shared memory between a parent and a child process (two Warpine processes):
  a named block found by name at the same address, a gettable block, a giveable block given to the child as it starts and outliving the parent's DosFreeMem, a child's named block gone when it ends, a block it gives the parent kept after it ends, error codes;
  a block not held, written read-only or let go faults, `DosQueryMem` in the arena;
  a suballocation pool shared by both, ending with its block and its last attach (47 checks + 28 in the child, with `DosWrite` / `DosRead` on held, read-only and unheld blocks) *Calls:*
  DosSubSetMem, DosSubAllocMem, DosSubFreeMem, DosSubUnsetMem, DosAllocSharedMem, DosGetNamedSharedMem, DosGetSharedMem, DosGiveSharedMem, DosFreeMem, DosQueryMem, DosSetExceptionHandler, DosExecPgm, DosWaitChild
- **shsem_test** — Shared semaphores between a parent and a child process:
  named and DC_SEM_SHARED events and a named mutex opened by name and by handle, waits woken from the other process, a muxwait list of shared events, a mutex left owned by the ended child (ERROR_SEM_OWNER_DIED), a semaphore only the child had open gone with it, a named muxwait list the child opens, reads and adds to (33 checks + 24 in the child) *Calls:*
  DosCreateEventSem, DosOpenEventSem, DosCreateMutexSem, DosOpenMutexSem, DosRequestMutexSem, DosQueryMutexSem, DosCreateMuxWaitSem, DosOpenMuxWaitSem, DosAddMuxWaitSem, DosQueryMuxWaitSem, DosWaitMuxWaitSem
- **pm_subclass_test** — WinUpdateWindow and the WinBeginPaint clip, its subclassed frame refusing a title-bar drag through `WM_HITTEST` (ADR-0058) and tracking its own size,
  `WM_TRACKFRAME` with its `WM_QUERYTRACKINFO` limits held (ADR-0089 phase 2), a child window's presentation space, WinShowWindow invalidating, subclassing an entry field and a standard frame (a tool bar placed by WM_FORMATFRAME),
  a subclassed static label and entry field repainted through their subclasses once when the client paints, WM_QUERYDLGCODE / WM_MATCHMNEMONIC, window text through procedures (ADR-0209:
  an entry field's subclass seeing `WinSetWindowText` / `WinQueryWindowText` / `WinQueryWindowTextLength` as `WM_SETWINDOWPARAMS` / `WM_QUERYWINDOWPARAMS`, a label's subclass answering and refusing them,
  a built-in label answering the message itself, a program-class window keeping no text), a thread's windows going with it, an auto radio group's check states changed through a subclassed button's procedure;
  a scripted dialog where the program's own control takes a mnemonic and passes Tab and Alt+O on to the dialog ; the dialog's OK button subclassed, pressed by Alt+O through its subclass as `BM_CLICK`;
  a spin button's value and a combination box's selection reaching their subclassed fields as `WM_SETWINDOWPARAMS` (one refusing it), and another thread's `WinSetWindowText` / `WinQueryWindowText` reaching the field's subclass as sends across threads;
  the same changes made by messages posted to a modal dialog's controls (90 checks, golden picture) *Calls:*
  WinSubclassWindow, WinQueryClassInfo, WM_FORMATFRAME, WM_QUERYFRAMECTLCOUNT, WinUpdateWindow, WM_MATCHMNEMONIC, WM_QUERYDLGCODE
- **pm_container_test** — WC_CONTAINER, first stage:
  records allocated in one call and singly, insertion orders, CM_QUERYRECORD, field infos for a detail view (name, size, date) with titles, CNRINFO, CM_SEARCHSTRING, CN_EMPHASIS sent before CM_SETRECORDEMPHASIS returns,
  PMERR_RECORD_CURRENTLY_INSERTED, rows following a 20-point `PP_FONTNAMESIZE`, CM_QUERYRECORDRECT, click / shift+click / double click / Down / Enter with CN_ENTER, CM_REMOVERECORD with CMA_FREE (49 checks, golden picture) *Calls:*
  WinCreateWindow(WC_CONTAINER), CM_*, WM_CONTROL(CN_*), WinGetLastError
- **pm_notebook_test** — WC_NOTEBOOK with three pages (embedded dialogs), and two small styled notebooks (polygon tabs with back pages at the bottom left; rounded tabs, spiral binding, back pages at the top right):
  BKM_INSERTPAGE / QUERYPAGEID / QUERYPAGECOUNT / tab and status texts / page data / page windows / CALCPAGERECT, BKN_PAGESELECTED sent before BKM_TURNTOPAGE returns, clicks on major and minor tabs, typing on a page, BKN_PAGEDELETED (42 checks, golden picture) *Calls:*
  WinCreateWindow(WC_NOTEBOOK), BKM_*, WinLoadDlg, WM_CONTROL(BKN_*)
- **pm_notebook_dlg_test** — A BKS_TABBEDDIALOG notebook in a dialog (its Undo notebook button with a picture):
  page dialogs loaded by BKM_SETPAGEINFO at once, on the first turn and from a template in memory (DosGetResource), BKN_PAGESELECTEDPENDING refusing a turn, notebook buttons whose WM_COMMAND reaches the top page, a tab colour and a tab bitmap, scroll arrows, Tab into the page and out to Close (38 checks, golden picture) *Calls:*
  BKM_SETPAGEINFO, BKM_SETNOTEBOOKBUTTONS, BKM_SETTABCOLOR, BKM_SETTABBITMAP, WM_CONTROL(BKN_PAGESELECTEDPENDING), DosGetResource, WinDlgBox
- **pm_session_colors_test** — The system colours are the session's (ADR-0154):
  the program starts itself again as a second program that sets `SYSCLR_BACKGROUND` and `SYSCLR_WINDOW`; the first gets `WM_SYSCOLORCHANGE` and reads both new colours, and the desktop is drawn in the new background; ok/FAIL lines *Calls:*
  WinSetSysColors, WinQuerySysColor, WM_SYSCOLORCHANGE, DosExecPgm (EXEC_ASYNC)
- **pm_recover_test** — Programs whose desktop server died are on the next one with what they had (ADR-0224):
  the program starts itself again as a second program and asks for the server to be killed (the integration test does);
  after that the other program's window handles, a system atom with its count, the switch list, the active window, a system colour and the clipboard's text are as before, for a program started afterwards too, and keys arrive;
  with `empty`, an emptied clipboard stays empty; ok/FAIL lines
- **pm_crash_test** — A PM program that writes through NULL a second after it starts, for the crash box (ADR-0151):
  "about to trap" on stdout, then Warpine's "Program ended" box (Show details, Close) holds the process until it is closed; `pm_crash_test handler` first registers a handler that answers `XCPT_CONTINUE_SEARCH` ("handler passed it on"), and the box shows all the same (ADR-0151) *Calls:*
  WinCreateStdWindow, WinStartTimer, DosSetExceptionHandler, DosGetInfoBlocks
- **pm_syscolor_test** — The built-in controls and menus in the system colours (ADR-0149):
  `WinQuerySysColor`'s Warp 3 defaults, then `WinSetSysColors` of five colours; a push button's face, an entry field, a list box's selection and a scroll bar's shaft read back with `GpiQueryPel` in their new colours, `WM_SYSCOLORCHANGE` to the client (9 checks; golden picture with the menu bar in `SYSCLR_MENU`) *Calls:*
  WinQuerySysColor, WinSetSysColors, GpiQueryPel, WM_SYSCOLORCHANGE
- **pm_query_test** — Window lookups, WinEnumDlgItem, class names and info, system colours (title bar and SYSCLR_WINDOW change), pointer position, and under a GUI script (Shift+click with Caps Lock on, Shift+F5) WinGetKeyState / WinQueryMsgPos / WinGetPhysKeyState; ok/FAIL lines *Calls:*
  WinMapWindowPoints, WinWindowFromPoint, WinQueryDesktopWindow, WinQueryAnchorBlock, WinIsChild, WinQueryWindowProcess, WinMultWindowFromIDs, WinEnumDlgItem, WinQueryClassName, WinQueryClassInfo, WinGetKeyState, WinGetPhysKeyState, WinQueryMsgPos, WinQueryMsgTime, WinQueryPointerPos, WinSetPointerPos, WinQuerySysColor, WinSetSysColors
- **pm_bitmap_test** — Memory presentation spaces, bitmaps and bit-block transfers, and the palette manager (a palette selected, changed and deleted); ok/FAIL lines *Calls:*
  DevOpenDC (OD_MEMORY), GpiCreatePS (GPIA_ASSOC), GpiCreateBitmap, GpiSetBitmap, GpiBitBlt (1:1, stretched, ROP_DSTINVERT), GpiQueryBitmapBits, GpiLoadBitmap (RT_BITMAP resource) + WinDrawBitmap, the same-id RLE8 bitmap of BMPRES.DLL (DosLoadModule + GpiLoadBitmap with its hmod; built by the Makefile from bmpres.c / bmpres.rc), GpiCreateLogColorTable, GpiSetLineType, DevQueryCaps
- **pm_dlgres_test** — A dialog's `SS_BITMAP` control takes its picture from the dialog's module; ok/FAIL lines *Calls:*
  WinLoadDlg from the program and from DLGRES.DLL (DosLoadModule; built by the Makefile from dlgres.c / dlgres.rc), the same dialog in both with a sizeless `SS_BITMAP` control naming bitmap 2, 8 × 8 in the program and 16 × 4 in the DLL, WinQueryWindowPos
- **pm_startchild_test** — `WinStartApp`'s `pszIcon` and `SAF_STARTCHILDAPP`, running itself again in five modes read from `pib_pchcmd` (the fifth, `killhost`, run and killed by `gui_a_killed_starter_takes_its_child_applications_with_it`); ok/FAIL lines *Calls:*
  WinStartApp with `pszIcon` (an `.ICO` file it writes; the copy's first frame answers `WM_QUERYICON`), WM_APPTERMINATENOTIFY, DosCreateNPipe / DosConnectNPipe / DosPeekNPipe (`NP_STATE_CLOSING`):
  of two copies a host starts, the `SAF_STARTCHILDAPP` one ends with it and the other runs on; a killed starter's child application and that one's own end too
- **pm_figures_test** — Areas, paths and mixes, the same at any display scale:
  a pie through an area, an arch filled and outlined through paths with an arc, a dashed circle, XOR rubber bands (one drawn twice), text inverted with ROP_DSTINVERT and copied within the window with ROP_SRCCOPY, rotated and sheared text, a half circle stroked 6 pels wide, checked with GpiQueryPel; goldens at 1× and 2×; ok/FAIL lines *Calls:*
  GpiBeginArea / GpiEndArea, GpiBeginPath / GpiEndPath, GpiPartialArc, GpiCloseFigure, GpiFillPath, GpiOutlinePath, GpiSetLineType (LINETYPE_LONGDASH), GpiSetMix (FM_XOR), GpiBox, GpiBitBlt (ROP_DSTINVERT, ROP_SRCCOPY), GpiSetCharAngle, GpiSetCharShear, GpiStrokePath, GpiSetLineWidthGeom, GpiSetLineEnd, GpiQueryPel
- **gl_test** — OpenGL 1.1 in a PM window (ADR-0217):
  PGL's configurations and contexts, triangles, arrays, lists, evaluators, bitmaps and textures read back pel by pel, `glPixelStore`'s layouts, feedback and selection, GLU, two buffers, contexts that share, a window that grows; at the end a lit scene that stays until closed (`gui_opengl_in_a_window`, a golden picture).
  `gl_test lost` goes on after its graphics process ended. Without OpenGL it says `skip`.
- **gl_glu_test** — GLU's calls into the program, and NURBS (ADR-0217):
  an L, a star and a square with a hole cut into triangles and drawn by callbacks, one of which begins another polygon and one leaves by `longjmp`; curves, a trimmed surface; errors.
- **gl_pgl_test** — The rest of PGL (ADR-0217): GPI and OpenGL drawing by turns into one window, a logical font as display lists, state copied between contexts, pictures blended in an accumulation buffer.
- **pm_drawing_test** — The GPI's drawing model on a memory bitmap, read back with GpiQueryPel (ADR-0250):
  colours and mixes of each kind of primitive, kept segments and what changes them, calls between segments, preserved attributes, the chain's order, dynamic segments, draw controls, boundary data, a drawing stopped by another thread, markers, identifiers, colour tables, images, flood fills, visibility; also built as a WE program *Calls:*
  GpiSetAttrs, GpiOpenSegment, GpiDrawChain, GpiDrawFrom, GpiDrawSegment, GpiCallSegmentMatrix, GpiSetSegmentPriority, GpiSetAttrMode, GpiPop, GpiDrawDynamics, GpiRemoveDynamics, GpiSetDrawControl, GpiQueryBoundaryData, GpiSetStopDraw, GpiMarker, GpiPolyMarker, GpiImage, GpiFloodFill, GpiPtVisible, GpiRectVisible, DevQueryDeviceNames
- **pm_shapes_test** — GPI arcs, area patterns and line widths, checked with GpiQueryPel, plus a picture of them; ok/FAIL lines *Calls:*
  GpiFullArc (DRO_OUTLINE / DRO_FILL / DRO_OUTLINEFILL), GpiPartialArc, GpiPointArc, GpiSetArcParams / GpiQueryArcParams, GpiSetPattern / GpiQueryPattern, GpiSetPatternRefPoint, GpiBitBlt (ROP_PATCOPY), GpiSetLineWidth / GpiQueryLineWidth, GpiSetLineWidthGeom / GpiQueryLineWidthGeom
- **pm_audio_test** — DosBeep timing and MMPM/2 waveaudio playback of a WAV file it writes (`MM_MCINOTIFY` with the user parameter and `MCI_PLAY`); ok/FAIL lines *Calls:*
  DosBeep, mciSendString (open … alias, status, play wait / notify, set volume, close), MM_MCINOTIFY, mciSendCommand (MCI_OPEN by device type ID, MCI_PLAY with MCI_WAIT), mciGetErrorString (a text, a short buffer, an unknown code and device), mciGetDeviceID, mciQuerySysValue / mciSetSysValue, linked with mmpm2.lib; `MCI_SET` of the left and right levels and `MCI_STATUS_VOLUME`
- **rust_hello** — Rust no_std guest binary: "Hello from Rust on Warpine!" *Calls:* DosWrite, DosExit (via warpine-os2 crate)
- **rust_pm_controls** — PM controls, menus, dialogs and GPI from Rust, one source built for 32-bit and WE:
  a push button, an entry field and a static text made with `WinCreateWindow`, the field's text set and read back, the button clicked by message (its `WM_COMMAND` checked), lines and boxes drawn; its menu bar and a dialog from its resources (`controls.rc`, compiled by `os2rc` in its `build.rs` and linked by `lx-link`):
  menu items' texts, a check mark and a disabled item, the dialog loaded modelessly and its items read and set; scripted, the File menu's Dialog item picked from the keyboard runs the dialog (`WinDlgBox`), a name typed there read back when Enter (OK) ends it; 24 ok/FAIL checks Since round eight T2 the controls' own messages through `pm`'s wrappers too:
  a list box's items, text and selection, an MLE's insertion, length, selection, deletion and read-only state, an entry field's limit, selection and read-only state, a font set and read back (`PP_FONTNAMESIZE`), and the user profile's strings and data written, read and deleted.
  Round nine T1:
  a combination box's list and text, a spin button's limits and value (one past them refused), a slider's arm, a notebook's pages, tabs, page window and top page, a container's text records added, read and removed, and after the dialog the standard Save as and font dialogs, each ended by Enter (55 checks).
  *Calls:*
  WinCreateWindow, WinWindowFromID, WinSetWindowText, WinQueryWindowText, WinSendMsg (BM_CLICK, MM_QUERYITEMCOUNT, MM_QUERYITEMTEXT, MM_SETITEMATTR, MM_QUERYITEMATTR), WinCreateStdWindow (FCF_MENU), WinLoadDlg, WinDlgBox, WinDefDlgProc, WinSetDlgItemText, WinQueryDlgItemText, WinSendDlgItemMsg, GpiSetColor, GpiMove, GpiLine, GpiBox, WinStartTimer
- **rust_pm_more** — More of PM from Rust, one source built for 32-bit and WE over `warpine-os2`'s `pm`:
  menu items added, renamed and removed, the accelerator table of its resources (`more.rc`) loaded, set for the frame and destroyed, a value set made with its `VSCDATA`, a container's records by index and its selection, a notebook's page removed, the clipboard's text set and read back, a help instance, and a `DRAGINFO` of two items read back;
  then, by script, Enter picks the pop-up menu's highlighted item, Ctrl+O and F5 are the accelerator keys, and a drag with button 2 inside the client is offered, accepted and dropped there, in 75 ok/FAIL checks, four of them of `memory::Region`.
  Handles are pointer-sized (ADR-0214):
  `Menu::set_item_handle` / `item_handle`, `Notebook::set_page_data` / `page_data` and `ListBox::set_item_handle` / `item_handle` keep a pointer and a value with every high bit of the program's width.
  *Calls:*
  WinLoadMenu, WinPopupMenu, MM_INSERTITEM, MM_SETITEMTEXT, MM_DELETEITEM, WinLoadAccelTable, WinSetAccelTable, WinQueryAccelTable, WinDestroyAccelTable, VM_SETITEM, VM_QUERYITEM, VM_SELECTITEM, VM_QUERYSELECTEDITEM, CM_QUERYRECORD,
  CM_SETRECORDEMPHASIS, CM_QUERYRECORDEMPHASIS, CM_REMOVERECORD, BKM_SETTABTEXT, BKM_QUERYTABTEXT, BKM_SETPAGEINFO, BKM_QUERYPAGEINFO, BKM_DELETEPAGE, WinOpenClipbrd, WinSetClipbrdData, WinQueryClipbrdData, WinEmptyClipbrd, WinCloseClipbrd,
  DosAllocSharedMem, WinCreateHelpInstance, WinAssociateHelpInstance, WinQueryHelpInstance, WinDestroyHelpInstance, DrgAllocDraginfo, DrgAddStrHandle, DrgSetDragitem, DrgQueryStrName, DrgVerifyType, DrgVerifyRMF, DrgQueryDragitemCount,
  DrgQueryDragitemPtr, DrgAccessDraginfo, DrgDrag (WM_BEGINDRAG, DM_DRAGOVER, DM_DROP), DrgDeleteStrHandle, DrgFreeDraginfo (via warpine-os2 crate)
- **rust_pm_data** — What a Rust program shows and hands on, one source built for 32-bit and WE over `warpine-os2`'s `pm`:
  a container with a column of each kind (icon, text, number, date, time), its cells read back and changed; one that is a tree, walked, expanded and collapsed, and one of icons; fonts by name, size and style, one within another;
  a bitmap made of pels, drawn into and read back; three forms of one thing on the clipboard at once (a text, a picture, bytes in a format of the program's own);
  then, by script, a drag of two items, first inside the client and then to the program started a second time, of which the source renders one (`DM_RENDER`, `DM_RENDERCOMPLETE`) and leaves the other to the target (`DMFL_NATIVERENDER`), in 59 ok/FAIL checks and a golden picture that is the same at both widths.
  *Calls:*
  CM_INSERTDETAILFIELDINFO, CM_ALLOCDETAILFIELDINFO, CM_ALLOCRECORD, CM_INSERTRECORD, CM_QUERYRECORD, CM_INVALIDATERECORD, CM_SETCNRINFO, CM_EXPANDTREE, CM_COLLAPSETREE, CM_ARRANGE, CM_REMOVERECORD, WinAddAtom, WinSetClipbrdData,
  WinQueryClipbrdData, GpiCreateLogFont, GpiSetCharSet, GpiQueryAttrs, GpiQueryTextBox, DevOpenDC, GpiCreatePS, GpiCreateBitmap, GpiSetBitmap, GpiQueryBitmapBits, WinDrawBitmap, DrgAllocDragtransfer, DrgSendTransferMsg, DrgPostTransferMsg,
  DrgFreeDragtransfer
- **rust_pm_hello** — A PM window from Rust, one source built for 32-bit (`i686-warpine-os2.json`) and WE (`x86_64-warpine-we.json`) over the bindings generated from `os2.h` (ADR-0015) and `warpine-os2`'s `pm` module:
  registers a class, opens a standard window, paints a line of text, reads its title back and ends itself with a timer, in 11 ok/FAIL checks *Calls:*
  WinInitialize, WinCreateMsgQueue, WinRegisterClass, WinCreateStdWindow, WinQueryWindowText, WinBeginPaint, WinFillRect, GpiCharStringAt, WinStartTimer, WinPostMsg, WinGetMsg, WinDispatchMsg, WinDestroyWindow
- **rust_we_socket** — Sockets from a WE program in Rust (ADR-0181):
  `warpine_os2::net` over TCPIP64, TCP over 127.0.0.1 and `::1` (where the host has it:
  connect, accept, both ways, the addresses, `shutdown`), UDP `send_to` / `recv_from` with the sender's address, a read timeout ending with `WouldBlock`, `lookup_host` of `localhost`, a numeric address and an unknown name, a refused connection, `hostname`; ok/FAIL lines, ends with 0 *Calls:*
  tcpip64_socket … tcpip64_sock_errno (via warpine-os2's `net`)
- **rust_we_hello** — A WE program in Rust (Warpine's 64-bit format, ADR-0179 / ADR-0180) for `targets/x86_64-warpine-we.json`:
  64-bit pointers, calls through a table of function pointers, 64-bit arithmetic, a `Vec` on the heap (the runtime crate's `DosAllocMem` allocator), the VIO cursor, `VioWrtTTY` and `KbdGetStatus` through the crates' System V declarations, in 16 ok/FAIL checks; ends with 7.
  `memory::Region` reserves 5 GB, commits, writes, reads and decommits pages past the first 4 GB, and is freed when dropped.
  `thread::create` hands a thread a pointer to memory asked for with `OBJ_ANY` (ADR-0214); a `#[thread_local]` variable is each thread's own. *Calls:*
  DosWrite, DosExit, VioSetCurPos, VioGetCurPos, VioWrtTTY, VioReadCharStr, VioGetState, KbdGetStatus (via warpine-os2 crate)
- **etc_files_test** — TCP/IP's database files in `%ETC%` (CONFIG.SYS's `SET ETC=`, written by the integration test):
  `gethostbyname` by name and alias, `gethostbyaddr` and `gethostent` from `HOSTS`, `getnetbyname` / `getnetent` from `NETWORKS`, `getservbyname` / `getservbyport` / `getservent` from `SERVICES`, `getprotobyname` / `getprotobynumber` / `getprotoent` from `PROTOCOL`, `localhost` still from the host's resolver, a full `hostent` with every address and the aliases (21 checks); PASS/FAIL lines *Calls:*
  gethostbyname, gethostbyaddr, sethostent / gethostent, getnetbyname, setnetent / getnetent, getservbyname, getservbyport, setservent / getservent, getprotobyname, getprotobynumber, setprotoent / getprotoent, htons
- **netutil_test** — The TCP/IP utility routines, the host and network databases (`gethostent` finds 127.0.0.1, `getnetbyname` / `getnetbyaddr` agree with `getnetent`) and the resolver's `res_init` / `res_mkquery` / `res_send`,
  and `recvmsg` / `sendmsg` over UDP (45 checks, no query leaves the machine), and SO32DLL's ioctl / readv / writev, every call found by name (Warpine's own ordinals, ADR-0123);
  PASS/FAIL lines *Calls:*
  inet_addr, inet_network, inet_ntoa, inet_makeaddr, inet_lnaof, inet_netof, htonl / htons / ntohl / ntohs, bswap / lswap, dn_comp, dn_expand, dn_skipname, _getshort / _getlong, putshort / putlong, getprotobyname / getprotobynumber, setprotoent / getprotoent / endprotoent, setservent / getservent / endservent, tcp_h_errno, ioctl (FIONBIO, FIONREAD), readv, writev
- **socket44_test** — Sockets from a program built with Open Watcom's own OS/2 TCP/IP headers (`h/os2/sys/socket.h`, `netinet/in.h`:
  BSD 4.4's `sin_len` and 8-bit `sin_family`), linked with Open Watcom's `tcpip32.lib`, so its calls go through TCPIP32 (ADR-0182):
  bind, connect and accept over loopback, `select` and `FD_ISSET` on the headers' count-and-array `fd_set`, `inet_aton`, addresses given back in that layout, an `AF_UNIX` address refused, `IP_TTL` and `SO_RCVTIMEO` by the headers' numbers (a `recv` timing out), `SIOCGIFCONF` listing the loopback, `AF_INET6` = 24 (ADR-0181);
  TCPIP32's own calls (step 3), `os2_ioctl`'s tables in the headers' packed records (`ifmib`, `rtentries`, `oarptab`; `SIOSTATSO` refused) `inet_net_*` of `AF_INET6`, and `h_errno` as the headers read and set it; ok/FAIL lines *Calls:*
  socket, bind, getsockname, listen, connect, accept, select, __TCPFDIsSet, send, recv, inet_aton, setsockopt, getsockopt, ioctl (SIOCGIFCONF), os2_ioctl, inet_net_pton, inet_net_ntop, soclose, sock_errno (TCPIP32)
- **socket_test** — TCP/IP smoke test over loopback through SO32DLL and TCP32DLL loaded with DosLoadModule, their calls found by TCP/IP 4.0's public ordinals (ADR-0173):
  socket, options, bind, listen, select, os2_select, bsdselect on BSD bit masks, socket numbers from 1 with a closed one given again (ADR-0183), connect, accept, send / recv, so_cancel (a thread woken from recv), the socket list, name lookup *Calls:*
  DosLoadModule, DosQueryProcAddr, DosCreateThread, sock_init, socket, setsockopt / getsockopt, bind, listen, select, os2_select, bsdselect, connect, accept, send, recv, so_cancel, addsockettolist / removesocketfromlist, soclose, gethostbyname, getservbyname, sock_errno
- **cmd_test** — `test.cmd`:
  a CMD.EXE script for the built-in shell (not a compiled program) exercising built-in commands, redirection (`>`, `>>`, `<`) and pipes; run with `cargo run -- CMD.EXE /C samples/cmd_test/test.cmd` *Calls:*
  built-in CMD.EXE

## REXX API

| Sample | What it checks |
|--------|----------------|
| rexx_api_test | The REXX API from an OS/2 program, in 17 ok/FAIL checks: RexxStart in storage and from a file, a subcommand handler and an external function, RXINI / RXSIO / RXHLT exits using RexxVariablePool, the session queue and named queues, an error's return code (ADR-0085; `test_rexx_api_from_a_program`) |

## REXX scripts

`samples/rexx_scripts` holds REXX `.CMD` scripts (their first line is a `/* … */` comment) for the built-in CMD.EXE's interpreter, run by integration tests with `samples/cmd_tool` as `C:\TOOL.EXE`.

| Script | What it exercises |
|--------|-------------------|
| rexxtest.cmd, rexxhelp.cmd | R1's language core in 16 ok/FAIL checks: arguments, PARSE SOURCE, arithmetic and NUMERIC DIGITS, strings and words, DO, stems, PROCEDURE, templates, SELECT, INTERPRET, the queue, a command's RC, an external routine (`rexxhelp.cmd`), SIGNAL; ends with EXIT (ADR-0083; `test_rexx_script_language_core`) |
| rexxask.cmd | PULL and PARSE PULL reading the shell's piped input, and the report of a REXX error (`test_rexx_pull_and_error_report`) |
| rexxr2.cmd | R2 in 14 ok/FAIL checks: SIGNAL ON SYNTAX and NOVALUE, CALL ON ERROR for an OS/2 program's return code, streams on drive C (LINEOUT, LINES, LINEIN, CHARIN, STREAM queries, NOTREADY), REXXUTIL (SysFileTree, SysFileSearch, SysMkDir, SysRmDir, SysFileDelete, SysOS2Ver), NUMERIC FORM ENGINEERING, TRACE R (ADR-0084; `test_rexx_conditions_streams_and_rexxutil`) |
| rexxwps.cmd | REXXUTIL's Workplace Shell functions in 14 ok/FAIL checks: SysCreateObject (fail and update), SysSetObjectData, SysRegisterObjectClass, SysQueryClassList, SysDeregisterObjectClass on the records; then SysOpenObject starting the installed shell from CMD.EXE, SysMoveObject, SysCopyObject, SysCreateShadow and SysDestroyObject through it (ADR-0084, in `workplace_shell_process_carries_out_object_calls`) |

## CMD.EXE scripts

`samples/cmd_scripts` holds `.CMD` scripts for the built-in CMD.EXE. They need no build: an integration test copies them to a temporary drive C, with `samples/cmd_tool` as `C:\TOOL.EXE`, and runs them with `CMD.EXE /C`.

| Script | What it exercises |
|--------|-------------------|
| basics.cmd | `%name%` and `%%`, `&` / `&&` / `\|\|` on return codes, a pipe into a program, a program starting in the shell's directory, `^&`, and a script's return code ending `/C` (ADR-0077; `test_cmd_script_basics`) |
| session.cmd | `PATH` (cleared, then set to the directory the program moved to), `DETACH` of `cmd_tool touch` (its file appears after the shell went on) and `PROMPT $p$g` in the echoed lines (ADR-0080; `test_cmd_script_path_detach_and_prompt`) |
| files.cmd | COPY (into a directory, joining with `+`, by wildcards, never onto itself), REN and MOVE; a copied OS/2 program runs from its new directory and counts a joined file (ADR-0079; `test_cmd_script_file_commands`) |
| batch.cmd, batchsub.cmd | Batch control: `%0`–`%9` and SHIFT, IF ERRORLEVEL (after `TOOL exit 4`) / EXIST / `==`, FOR, CALL of `batchsub.cmd`, GOTO, SETLOCAL / ENDLOCAL, PAUSE and EXIT ending the shell with its code (ADR-0078; `test_cmd_script_batch_control`) |

## Rust Guest Binaries

`rust_hello` is built with the Warpine Rust guest toolchain (nightly Rust + `lx-link` linker):

```bash
# Install once:
rustup toolchain install nightly-2026-11-15 --component rust-src  # the dated nightly the guest crates pin
cargo build --bin lx_link && cp target/debug/lx_link ~/.cargo/bin/lx-link

# Build:
cd samples/rust_hello
cargo build \
  -Z build-std=core,alloc \
  -Z build-std-features=compiler-builtins-mem \
  -Z json-target-spec \
  --target ../../targets/i686-warpine-os2.json
```

`rust_we_hello`, a WE program (ADR-0179 / ADR-0180), builds the same way in `samples/rust_we_hello` with `--target ../../targets/x86_64-warpine-we.json` (lx-link is called with `--we`).
The crates' VIO and KBD calls serve WE programs too:
declared in the same reversed order, stdcall for 32-bit programs and System V for WE ones (x86-64 has no stdcall).
`rust_we_socket` builds the same way and networks through `warpine_os2::net` (TCPIP64).
