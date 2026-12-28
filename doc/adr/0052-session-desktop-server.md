# ADR-0052: One desktop per session: a desktop server process, with Warpine processes as its clients

- **Status:** Accepted (phases A and B implemented: ADR-0053, ADR-0054, ADR-0055; phase C: ADR-0056, ADR-0057); amends ADR-0020's "each Warpine process shows its own PM desktop window"; ADR-0030 stayed until phase C
- **Date:** 2026-11-19
- **Sources:**
  - Desktop link and server: `src/desktop/` (`pixmap.rs`, `proto.rs`, `transport.rs`, `model.rs`, `client.rs`), `src/gui/desktop_server.rs`, `src/gui/desktop_events.rs`, `src/gui/sdl_renderer/compositor/remote.rs`
  - Client side of the renderer: `src/gui/sdl_renderer.rs` (`Host`, `pump_remote`), `src/loader/pm_input.rs` (acknowledgements), `src/loader/pm_types.rs` (handle slots)
  - Sample `samples/pm_twoproc_test`
  - Earlier decisions: ADR-0020, ADR-0030, ADR-0032, ADR-0049, ADR-0051
  - IBM *PM Programming Guide*, "Mouse and Keyboard Input" ("System Message Queue", "Capturing Mouse Input")

## Context

Every OS/2 process is a Warpine host process of its own (ADR-0020), and each one that used PM opened its own SDL window with a private desktop.
A program started with `WinStartApp` or `DosExecPgm` appeared in a second desktop window.
Window handles, Z-order, activation and focus stopped at the process boundary, and so did the switch list, the system atom table and DDE (ADR-0030).
The Workplace Shell, which starts programs and must share a desktop with them, cannot be built that way.

## Decision

### Desktop server process

The desktop of a session belongs to a separate process: the same binary run as `warpine --desktop-server <session dir>`. It runs no guest code and uses no KVM.

- **Start-up.** The first PM process of a session starts it (`DesktopLink::open`). It does so under `desktop.lock` in the session directory (`WARPINE_THREAD_DIR`, mode 0700, ADR-0032).
  - The lock is an exclusive `flock`, valid only while the path still names the locked inode.
  - A client holds the lock through connect and handshake. A server about to stop takes it too, so a starting client cannot be left connecting to a server that is going away.
- **Clients.** Every PM process of the session connects as a client.
  - `WARPINE_DESKTOP=local` keeps the desktop in the process, as before. So does a session without a shared directory, or a server that cannot be reached.
  - Headless runs and unit tests have no server.
- **Server output.** The server's standard handles go to `/dev/null`. Its log goes to `WARPINE_DESKTOP_LOG` if set.

### Who draws what

- **Each program draws its own windows.** That includes the title bars, borders, buttons and menu bars: the renderer's existing chrome, so frame tracking, system menus and pop-up menus also stay in the program's GUI thread.
  - This is closer to PM than the server-side decoration of the draft: PM frame controls are windows of the program.
  - It also keeps the server small, which is its attack surface.
- **The server** owns the desktop window and its compositor, the host pointer, mouse capture and warps, the input-method area and the host clipboard.
- **The renderer's two hosts.** `SdlRenderer` shows its desktop through a `Host`:
  - `Local`: its own SDL window, as before;
  - `Remote`: a `RemoteDesktop`.
  - Everything that decides what to show — scenes, chrome, damage, input handling — is shared by both.

### Frame pictures in shared memory

- **Pixmaps.**
  `RemoteDesktop` renders each visible frame into a `SharedPixmap`, a memfd sealed against resizing, with the same `draw_placed_frame` and partial updates as the layered compositor.
  Each open pull-down and the pop-up menu get pixmaps of their own.
- **Passing them over.** A new pixmap's memfd goes to the server once (`NewPixmap` with `SCM_RIGHTS`).
- **What is sent.** An `Update` carries:
  - the pictures back to front, with their places and painted parts;
  - the damaged pixmap areas;
  - the client's active frame;
  - the frames it raised.
- **No pixel copies.** Pels never travel through the socket.
- **On the server.** It maps each pixmap read-only after checking the seals and the exact size.
  Its `PixmapCompositor` is the software compositor fed from pixmaps, so the server's desktop matches the in-process one pel for pel:
  the golden-image tests pass either way.
- **Where `unsafe` lives.** `desktop::pixmap` holds it, behind bounds-checked row copies. `src/gui` stays `#![forbid(unsafe_code)]`.

### Protocol and its security

- **Transport.** A `SOCK_SEQPACKET` Unix socket, `desktop.sock` in the session directory, mode 0600.
  - It is reached through `/proc/self/fd/<dir>/desktop.sock`, so a deep session directory does not hit the 108-byte socket-path limit.
  - The server accepts only peers of its own uid (`SO_PEERCRED`).
- **Messages.** One message per packet, at most 128 KB, little-endian, encoded by hand.
- **Strict decoding.** Every count, length, coordinate (±2^24) and enumerated value is checked. A short or extended packet, an unknown tag, invalid UTF-8 or an unexpected descriptor is an error.
- **Hostile clients.** The server treats every client as hostile:
  - a client may show and raise only frames of its own slot;
  - pixmaps are limited to 1024 per client;
  - a malformed message ends that client's connection only.
- **The other direction.** The client decodes the server's messages just as strictly. A bad message or a lost connection ends its PM program, as closing the desktop does.

### Input across programs

- **One event at a time.** The server holds the session's input queue and hands out one event at a time:
  - a pointer event goes to the client whose picture is topmost under the pointer, to a client holding a pressed button, or to one that asked for capture;
  - a key or typed text goes to the client of the active frame;
  - an open pop-up menu's client gets everything.
- **Acknowledgement when read.**
  The client handles the event as its own window's event, and the input events it queues carry the server's token (`WindowManager::input_tag`).
  The server hears `Ack` once the program has read the last of them (`pop_input`), or at once if the GUI thread used the event itself.
- **PM's strict order across programs.** Only after the `Ack` does the server route the next event. So a key typed after a click goes to the program the click activated (ADR-0051, now across processes).
- **Moves.** Pointer moves waiting in the server are merged.
- **Drags.** A drag (`DrgDrag`) takes over the pointer input still queued, as its loop is fed by the drag channel.
- **Stalled programs.** A client that does not read an event within `INPUT_STALL` (5 s, Warpine's choice) is marked unresponsive, and input goes past it until it answers again.
- **Amended by ADR-0224:** a lost connection no longer ends the PM program: a server that died is followed by another, and its programs go back to it.
- **Amended by ADR-0161:** on a real display the server composites on the GPU, one texture per pixmap drawn as quads (not yet implemented).
- **Amended by ADR-0160:** events for a program go to it while earlier ones are unread (up to 64), and an event for another program waits only behind an unread button, key, text or drop.

### Activation and stacking

- **Activation.** Each client reports its active frame with every `Update` and `Ack`. A report that changes to a frame makes it the session's active window.
  The client that held activation before gets `Deactivate`: it clears its active frame, posts `WM_ACTIVATE` FALSE and redraws the title bar.
  - Unchanged reports are ignored, so a client that has not seen its `Deactivate` yet cannot take activation back.
- **Stacking.** Frames of all clients are stacked in one order (`DesktopModel`).
  - A client's frames keep its own Z-order in the slots they hold.
  - A frame it raised (`WindowManager::raised_frames`) goes to the top of the desktop, and a new frame appears on top.

### Window handles

- **Slots.** The server gives each client the lowest free slot.
  - The client's window handles become `(slot + 1) << 20 | local`: up to 1023 slots, with local numbers reused within the slot's range once free.
  - The reserved handles (`HWND_DESKTOP` …) stay below `1 << 20`.
- **Uniqueness.** Handles are therefore unique in the session and name their process. Calls on another program's windows are phase B.

### Lifetime and failure

- **Ending.** The server ends:
  - when the desktop window is closed or a GUI script quits: clients are sent `Quit` and have 5 s to end;
  - when no client connected within 10 s of its start;
  - `DESKTOP_LINGER` (2 s) after its last client left, so a parent that ends right after starting a child does not take the desktop down.
- **Cleanup.** When it stops, the server removes its socket and lock file and tries to remove the session directory, which is empty once the session's last process left.
- **A crashed server** ends the session's PM programs, much as X clients end with their X server. Reconnecting is not attempted: every window and its state would have to be replayed.

### GUI scripts

- **Where they run.** A scripted session (`WARPINE_GUI_SCRIPT`) runs in the server, which inherits the environment.
- **Captures.** A `dump` waits until queued input has been read (at most 3 s), then asks every client to send what it shows (`Flush` / `FlushDone`) before capturing.
- **Clients.** A client of a scripted session blinks no caret, runs no drag-scroll timer and warps no pointer, as in-process scripted sessions do.

### Scope of phase A

- **What is shared.** PM programs share the desktop; `WinStartApp` and `DosExecPgm` children appear on the same desktop.
- **What stays local.** Text-mode programs keep their own window: the VIO window, and full screen with Alt+Home, which depends on owning the display.
- **Layered compositor.** It remains for in-process desktops; the server composites in software.

### Phases

| Phase | Scope |
|---|---|
| A (done) | The server and the split: frames of every PM process on one desktop, input in order across programs, activation and stacking across programs |
| B (done) | Calls on other programs' windows: `WinPostMsg`, `WinQueryWindowProcess`, `WinIsWindow`, queries on other programs' windows, Z-order across programs (ADR-0053), synchronous `WinSendMsg` (ADR-0054), window lists, broadcasts, `WM_MINMAXFRAME` and send hooks across programs (ADR-0055) |
| C (done but drag and drop) | Shared shell services: one switch list and Ctrl+Esc window list, the system atom table, DDE between programs (ADR-0056, superseding ADR-0030); drag and drop between programs still open |

## Consequences

- **What works.** PM programs of a session share one desktop:
  - keys and clicks reach them in the order typed;
  - activation and stacking work between them;
  - each program's window handles are unique in the session.
- **Proof.** `pm_twoproc_test` shows two programs with input in order across them. Every golden-image test passes through the server.
- **Costs:**
  - Every PM run gains a second host process.
  - Each input event costs a round trip, and a program reads it before the next is routed.
  - Each composite costs one update message, and changed pels are copied once into the pixmap.
- **New failure modes:**
  - a program that does not read its input delays everyone's input for up to 5 s;
  - a server crash ends the session's PM programs.
- **Not yet across programs:** drags, the clipboard as PM data (the host clipboard is shared), DDE, atoms, the switch list and cross-process window calls.

### Unverified

- **Input stalls on OS/2.** How OS/2 itself handled a program that stopped reading input: later fix packs are said to have added a timeout; no public source was found.
- **Handle format.** The format of PM window handles is not known from public sources; Warpine's slot scheme is its own.

## Addendum (2026-12-03): pop-up menu cascades in the overlay

`WinPopupMenu` now opens cascades (`MIS_SUBMENU`), up to three levels below the pop-up menu, as under a menu bar's pull-downs.

- **One overlay, several parts.** The renderer's pop-up menu (`gui/popup_menu.rs`) keeps the pop-up and each open cascade as levels.
  It draws them into one picture, the size of the rectangle holding them all, and names each level's rectangle as a part of that picture (`PopupMenu::parts`).
  The compositors draw only the parts:
  the software compositor blits each part, the layered one copies each part of the texture, and the desktop server gets the overlay `Item` with those parts.
- **No protocol change.** An `Item` already carried several parts for frames, and the server already drew and hit-tested an item by its parts (`item_extent`).
  So `PROTOCOL_VERSION` stays as it was. Earlier notes in `doc/TODOs.md` assumed that several overlays would need a protocol change.
- **Unverified** (Warpine's choices, in `doc/unverified.md`):
  - a cascade opens on the right of its row, or on the left when the desktop has no room;
  - resting the pointer on a row opens its cascade at once, as `SV_MENUROLLDOWNDELAY`'s default (0) does under a menu bar;
  - Esc and Left close one level, and Esc closes the pop-up menu once no cascade is open;
  - a conditional cascade's default (`MS_CONDITIONALCASCADE`, `MM_SETDEFAULTITEMID`) applies to any row of the pop-up whose cascade holds it, because a submenu is not a window of its own in Warpine (`pm_menuitems.rs`).

## Addendum (2026-12-04): smooth frames — display pacing, vsync, whole updates, live resize

- **Context.** The user asked for Warpine to feel as smooth as BeOS or Mac OS X (`~/.claude/plans/smoothness-2026-12-04.md`). Measured on a real Wayland desktop at 59.96 Hz (`ci/measure_smoothness.sh`, new):
  - frames came every 20 ms, about one refresh in six shown twice.
    Both the desktop server and each program's renderer composited "16 ms after the last composite finished", which drifts, and the server presented through SDL's software renderer, without vsync;
  - a live resize applied only the frame's rectangle and told the program its size at the release, so content lagged the frame;
  - a frame could be composited in the middle of a program's paint.
- **Decision:**
  1. **Display pacing** (`gui/pacing.rs`):
     the frame period comes from the display's refresh rate (the desktop server reads it, SDL's desktop display mode, and sends it in `Welcome::frame_ns`; protocol version 14; a local desktop reads its own).
     Composites are scheduled on fixed deadlines, one period apart, not on a delay after the last one; after an idle spell the next change is composed at once.
  2. **Vsync for the desktop server:**
     on a real display, `PixmapCompositor` presents its CPU-composited buffer through an accelerated renderer with vsync (the software renderer on the headless drivers, for the golden pictures, and with `WARPINE_COMPOSITOR=software`).
  3. **Whole updates:**
     a frame being painted (between `WinBeginPaint` and `WinEndPaint`, `PresentationSpace::painting`) is not composited; the screen keeps its last whole picture until the paint ends, at most `RESIZE_SYNC_TIMEOUT` (50 ms) once per paint (`PaintGate`):
     a paint that outlasts it, such as one that opens a message box, is not waited for again, so the program's other windows keep their pace.
  4. **Live resize in step:** a resize drag records the size the pointer asks for.
     Once per frame, the renderer applies it with its layout, surface and `WM_SIZE`, and shows the frame only when the program has repainted (`WindowManager::paint_pending`:
     no update region, no paint in progress) or after 50 ms.
     The next size is applied right after each composite, so the program repaints while the frame is on screen. VIO windows keep their immediate layout.
  5. **Measuring:** `FrameStats` records frame-interval percentiles, refreshes missed (intervals over 1.5 frames) and input-to-present latency.
     The desktop server logs them (`WARPINE_DESKTOP_LOG`, `RUST_LOG=warpine::gui=debug`).
     `ci/measure_smoothness.sh` runs drag, resize, scroll and typing scenarios on a real display; the GUI script's `step MS` makes scripted moves as frequent as a real mouse's.
- **Result** (59.96 Hz, the same scenarios with moves every 4 ms):

  | Scenario | Before p50 / p99 / max | After p50 / p99 / max | Refreshes missed |
  |---|---|---|---|
  | drag | 20.0 / 21.6 / 42 ms | 16.68 / 17.95 / 19.2 ms | 1 → 0 |
  | resize (content in step) | 20.0 / 22.0 / 52 ms (content at release) | 16.68 / 18.4 / 18.7 ms | 1 → 0 |
  | typing (latency) | — | p50 1.4 ms, p95 1.7 ms | — |

  | wheel scroll (release build) | — | 16.70 / 19.2 / 43 ms | 1 |

  These figures are from a debug build except where noted. A debug build scrolls an MLE by the wheel at about 25-ms frames (the program's own speed); a release build keeps every refresh but one in 5.4 s.
- **Unverified (Warpine's choices):** the 50-ms wait for a repaint; the 30–240 Hz bounds of the frame period; a session's period fixed by the display the server starts on.

## Addendum (2026-12-05): one desktop per login (ADR-0163)

The desktop server's socket lives in the session directory, which is now the login's by default, so independent Warpine programs share one desktop. `WARPINE_SESSION=private` gives a program a desktop of its own.

## Addendum (2026-12-05): composing on the GPU (ADR-0161)

On a real display the server now keeps one texture per pixmap and draws them as quads, so moving or restacking a window costs it no pixel copying.
The headless drivers keep the CPU compositor, whose pictures the golden tests check.
Measured the same day, a debug build kept every refresh while dragging (p50 16.66 ms, p99 17.65 ms) and resizing (16.56 / 19.30 ms), and scrolled an MLE by the wheel at 16.28 ms at the median (it was about 25 ms); the figures are in ADR-0161's addendum.

## Addendum (2026-12-05): ending on a signal

Seen 2026-12-04: desktop servers whose sessions hung in SDL's X11 video set-up while the screen was locked ignored SIGTERM and needed SIGKILL. SDL's own signal handlers only queue a quit event, which a blocked main thread never reads.

- **The signals are Warpine's.**
  Before any other thread starts, the server blocks SIGTERM, SIGINT and SIGHUP (every later thread, SDL's included, inherits the mask), turns SDL's handlers off (`SDL_NO_SIGNAL_HANDLERS`) and waits for the signals on a thread of its own (`src/desktop/shutdown.rs`), after the sandbox is in place so the thread is confined too.
- **The first signal** ends the server as closing its window does: every client is told to end (`Quit`), and the server leaves once they have gone or `QUIT_TIMEOUT` has passed.
- **A second signal, or `SIGNAL_GRACE` (7 s) without the server ending,** removes the socket the server bound (only if the file at its path is still that socket) and ends the process with `_exit`, exit status 128 + the signal, running no exit handlers that could block as well.
- **Tests:**
  a server alone ends within 3 s on each of the three signals, its socket removed; with a program connected, SIGTERM ends the program and then the server; with the program stopped, a second SIGTERM ends the server before its wait for the program is over.
  A server blocked in SDL is not reproduced in the tests.
- **Warpine's own (unverified):** the three signals, the grace period and the exit status.

## Addendum (2026-12-05): partial redraws in process

When the desktop runs in the program's own process with the software compositor, a frame redrawn in place no longer damages its whole extent.
If the frame did not move and its chrome did not change, the renderer takes the surface's changed rectangles (`Surface::take_changes`) and the text cursor's old and new cells, moves them to the frame's client area and damages only those.
Drawing done after they are taken marks the frame dirty for the next pass.
The layered compositor takes the changes itself for its textures, so its frames keep whole-extent damage, which costs it little on the GPU (`Compositor::takes_surface_changes`).

Measured headless the same day, moving the cursor with the arrow keys in the Text Editor redrew 15% of the desktop per composite instead of 28%, and an average composite took 2.82 ms instead of 3.24 ms.
A program that repaints its whole client, as an MLE does after each key, gains nothing.

Tests: `a_frame_in_place_damages_only_its_changes_and_cursor`; the 162 GUI golden tests, which run in process on the software compositor, would show a missed area as stale pixels.

## Addendum (2026-12-09): an idle VIO window's poll

A VIO program, and CMD.EXE (Warpine's own code), writes the screen without waking the GUI loop, so a VIO window looked at it every 30 ms (`VIO_POLL`):
an idle window woke 33 times a second and took 1.0% of a CPU in a debug build (headless, CMD.EXE at its prompt, 10 s).
The console is locked in 158 places, many in host code, so no single write wakes the loop.

- **The poll's pace** (`VioWindow::poll_wait`):
  every 30 ms while the screen changed (more than the cursor's blink) or input came within the last second (`VIO_ACTIVE_FOR`), else every 100 ms (`VIO_IDLE_POLL`); never past the cursor's next blink, so the blink keeps its beat.
- **Input** for the window (`handle_sdl_event`'s input events, the desktop server's too) brings the fast pace back at once, so typing echoes as before; a program's output after a quiet second shows within 100 ms rather than 30.
- **Measured:** the GUI thread wakes about 20 times a second instead of 33; the idle window takes 0.7–0.8% of a CPU in a debug build. The rest is each loop pass's own cost and another thread's 10 wake-ups a second (`doc/TODOs.md`).

**Later (2026-12-09):** traced per thread (`strace -f`), the idle CMD.EXE window had two more sources of wake-ups:
the shell's line editor waited for a key with a 50 ms timeout to look at the process's end, which notifies its condition variable anyway; it now waits up to a second (`cmd/input.rs`, `KEY_WAIT_SAFETY`), and an idle prompt wakes about once a second instead of 20 times (0.6–0.7% of a CPU).
A thread sleeping 50 ms at a time turned out to be the kill-grace watcher (`signals::exit_after`), which runs only while the process ends.
`KbdCharIn` and `DosRead` of the keyboard then kept their 50 ms waits; they look only at the process's end, a signal for thread 1 (both notify `kbd_cond`) and `DosKillThread`, which now notifies it too, so they wait up to a second as well (`kbdcalls::KEY_WAIT_SAFETY`, shared with the shell).


**Measured again (2026-12-10, release build):** headless, CMD.EXE idle at its prompt in a window, 10 s:
2 ms of CPU a second (0.2% of a CPU; 7 ms in a debug build).
The GUI loop makes 12 passes a second (the 100 ms poll and the cursor's blink) and 2 composites a second, the blink's, at 0.3 ms each, nearly all of it the present (`RUST_LOG=warpine::gui=debug`'s report).
No pass does work it could skip: the composites redraw only the cursor's cell, and the rest of a pass is about 0.1 ms.
Left open is the same measurement on a real display, where a present costs what the driver makes it cost.
**Warpine's own (unverified):** the 100 ms idle pace and the one second of fast pace.

**Measured on a real display (2026-12-10, release build, a 1920 × 1080 KDE Plasma desktop, 60 Hz, OpenGL renderer; X11 through Xwayland and native Wayland):**
CMD.EXE idle at its prompt in a window: 2–3 ms of CPU a second, 10 loop passes and 2 composites a second, a present 0.2–0.5 ms.
The GPU compositor redraws the whole frame from its layers (it takes the surface changes itself), so the report's "redrawn" is the frame's share of the desktop (35%), not the cursor's cell; the cost stays below a millisecond.
An idle PM program (`pm_shapes_test`) and its desktop server: under 1 ms a second together, no composites.
**The full-screen console** (`WARPINE_VIO=fullscreen`) drew and presented its whole screen on every pass of its loop, about 125 a second:
189 ms of CPU a second (19% of a CPU).
Its loop (`text_renderer::run_text_loop`) now looks at the screen on the VIO window's beat (`vio_window::screen_poll_wait`, shared), draws only when the screen, the cursor's blink or the window (shown, exposed, resized) asks for it, waits in SDL with sound to play waking it (a pushed `WakeEvent`, `wake_event_registered` shared with the PM window) and stops waiting for a GUI script's next step;
in IBM Plex Mono it draws only the rows that differ from the screen drawn (`rows_to_draw`) and uploads only their band.
Idle: 4 ms a second in Unifont, 6 ms in Plex Mono.

**Tests:**
`vio_window.rs`'s `the_poll_slows_down_when_the_screen_is_quiet`; `text_renderer.rs`'s `the_full_screen_loop_draws_only_what_changed` and `only_the_rows_that_differ_are_drawn_again`; the VIO window's integration tests (scripted text and dumps) as before.

## Addendum (2026-12-13): a system-modal message box across programs (round six)

- **Context.** `MB_SYSTEMMODAL` disabled only the box's own program's other frames: with every program a host process of its own and the desktop server routing input between them, other programs' windows still took clicks and keys.
- **Decision.**
  A program tells the server when a system-modal box shows and ends (`ClientMsg::SystemModal { frame }`, 0 for its end; protocol 27; sent by the GUI thread from `WindowManager::begin_system_modal` / `end_modal_dialog`, nothing in-process, where one program holds the desktop).
  While that box's frame is among its program's drawn items (`DesktopModel::system_modal`), `next_input` gives keys and typed text to that program and drops pointer input for any other program unrouted (no button held, no capture taken).
  It ends with the box's end, when the frame is no longer drawn (a program that stalled or destroyed it without a word holds nothing), and with the program's disconnection.
- **Security.** A package's process (confined, ADR-0169 addendum) is refused: it must not take the whole session's input; its box stays modal within its own program. A client confined after asking loses it.
- **Warpine's own (unverified):**
  the PM Reference says only "system modal"; dropping other programs' pointer input rather than beeping, keys going to the box's program, and the refusal for packages are Warpine's choices (`doc/unverified.md`).
- **Tests:**
  `desktop_server.rs`'s `a_system_modal_box_takes_the_sessions_input` (a click on another client dropped and unrouted, keys to the box's client, the end, the frame no longer drawn, the client gone, a confined client refused); `pm_msgbox.rs`'s `a_system_modal_box_is_told_to_the_desktop`; the protocol round trip; `gui_a_system_modal_box_holds_other_programs_input` (`pm_twoproc_test sysmodal`:
  a click on program B while A's box shows does not reach B; seen failing with the server's handling taken out).

