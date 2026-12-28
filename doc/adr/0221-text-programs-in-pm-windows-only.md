# ADR-0221: Text programs in PM windows only

- **Status:** Accepted (2026-12-23); built (round forty-eight b)
- **Date:** 2026-12-23
- **Deciders:** the maintainer, with Claude.
- **Supersedes:** ADR-0013's full-screen display and Alt+Home, and its terminal session without a display
- **Keeps:** ADR-0013's VIO window; ADR-0014 (children's output and keys relayed to the window); ADR-0135 (the logical video buffer); ADR-0178 (Plex Mono in the window)
- **Sources:** Warpine's own code and tests, read and run 2026-12-23. The session types are those of `DosStartSession` and `PROGDETAILS` in the *Control Program* and *PM* references.

## Context

A text program (`CMD.EXE`, or any program that uses VIO, KBD and MOU or only standard output) can be shown in three ways:

| Screen | When | Code |
|---|---|---|
| A window on the PM desktop | the default, when standard output is a terminal | `gui/vio_window.rs`, `loader/vio_frame.rs` |
| A full-screen text window of its own | `WARPINE_VIO=fullscreen`, `START /FS`, `PROG_FULLSCREEN`, a program marked "incompatible with PM windowing", Alt+Home | most of `gui/text_renderer.rs` (2,462 lines, its cell drawing and key handling shared with the window), `gui/vio_switch.rs` |
| The Linux terminal | `WARPINE_HEADLESS=1`, or standard output that is no terminal | the terminal half of `loader/console.rs`, `loader/term_keys.rs`, branches in `kbdcalls.rs`, `doscalls.rs` and `cmd/input.rs` |

The maintainer wants Warpine to be a platform with its own desktop, where text programs run under PM and the Workplace Shell only.

- **Every keyboard feature is made more than once.** Signals, key relays, line editing and UTF-8 input each have a window path and a terminal path. Input methods (ADR-0215) would need another.
- **The terminal path has had its own bugs.** The latest, fixed 2026-12-23: a read of an open but empty pipe blocked with the console locked.
- **What decides is wrong.** A window opens only when standard output is a terminal. A program started from the host's menu has none:
  the "OS/2 Command Prompt" entry of `--install-desktop-entries` opens no window and ends at once (tried 2026-12-23).

The third row holds two different things. One is a **screen**: cursor movement and colours as ANSI sequences, raw keys.
The other is plain **standard input and output**, which CMD's pipes and redirections, `DosExecPgm`'s children, scripts, CI and most integration tests use.

## Decision

### 1. One screen: the VIO window on the PM desktop

The VIO, KBD and MOU calls stay as they are. Their screen is the window, on the session's desktop or, with `WARPINE_DESKTOP=local`, on the process's own.

### 2. What goes

- **The full-screen text window**, `WARPINE_VIO=fullscreen` and Alt+Home, which goes to the program as any other key.
- **The Linux terminal as a screen:** cursor and colour output Warpine makes for it, raw mode, the decoding of terminal keys (`term_keys.rs`), the mode of a terminal set and restored.

### 3. What asks for full screen gets a window

`START /FS`, `PROG_FULLSCREEN`, a program object's full-screen session and a program marked "incompatible with PM windowing" all open the VIO window.
None is refused: Warpine's window shows every text mode it supports, so the mark has nothing left to protect.
The values stay in the API and the profile, and are given back as set. `VioSavRedrawWait` and `VioModeWait` already never report a switch.

### 4. Plain streams stay, as streams

A text program runs without a screen, on its standard input and output, when it is:

- a child whose parent gave it streams (`DosExecPgm`, CMD's pipes and redirections);
- started with standard output a pipe or a regular file (`warpine prog.exe > out.txt`, `| less`);
- started with `WARPINE_HEADLESS` set.

Then:

- **Output:** what `DosWrite` and `VioWrtTTY` write goes to standard output, the program's own escape sequences included. The other VIO calls change only the screen in memory, which the program can read back.
- **Input:** `DosRead`, `KbdCharIn` and `KbdStringIn` take standard input as data. Its end is handled as today. On a terminal the host's own line editing applies: a program sees a line when Enter is pressed.
- Ctrl+C on the terminal still reaches the program as a signal.

### 5. Otherwise a window opens

The default is turned round: a window, unless section 4 says streams. Standard output that is a terminal, `/dev/null`, a socket (the journal of a desktop session) or closed gives a window.

A launcher whose standard output is a regular file (`~/.xsession-errors`) must say what it wants.
Warpine's menu entries, `START`, `WinStartApp` and the Shell set `WARPINE_VIO=window`, which always opens one. It stays the variable's only value.

Where no display can be opened, the program ends with a message that names `WARPINE_HEADLESS`. It does not fall back to streams by itself: a program waiting for keys nobody can see is worse than an error.

### 6. When

In a round of its own, after round forty-eight and before the input methods (rounds fifty-four to fifty-eight). Its steps:

1. A window by default, with the three cases for streams; the menu entry's window tested without a terminal. This fixes the bug above and stands alone.
2. Full screen goes; `/FS`, `PROG_FULLSCREEN` and marked programs open the window. What `text_renderer.rs` shares with the window moves to a module of its own.
3. The terminal as a screen goes; streams as in section 4.
4. Documents, screenshots (the README's first picture is a full-screen one) and the ADRs' status lines.

## Consequences

- **One path** for keys, the mouse, signals and drawing, the one input methods need.
- **Lost:**
  interactive text programs over SSH or on a machine without a display; keys one at a time from a Linux terminal, and typing there without echo (a password); a text screen that fills the display (a maximized window comes close, and larger cells can be chosen with Font Size).
- **Tests:** nine integration tests start the full-screen window; each moves to the VIO window or goes with what it tested. Those that run on pipes stay.
  Any that relies on positioned VIO output reaching standard output has to read the screen back or dump the window: how many is found in step 3.
- **Not measured:** how much code goes. `text_renderer.rs` holds shared drawing and `console.rs` the screen buffer, so neither goes whole.
- **Programs that measure the screen** see no change: the window has the same modes and cells.

## Alternatives

- **Drop the full-screen window only.** Cheaper, but the second keyboard path and its bugs stay.
- **Drop plain streams too.** CMD's pipes, redirections and children need them, and tests would have to read every result from a picture.
- **A terminal program that shows the VIO window's cells over SSH.** It could be built later on the desktop server's protocol, outside the kernel. No one has asked for it.
- **Keep a full-screen mode of the VIO window itself** (a maximized frame without its title bar). A window feature, open to a later decision.

## Decided by the maintainer (2026-12-23)

1. **Full screen goes for good.** A borderless maximized VIO window can be added later, as a feature of the window.
2. **Without a display** the program ends with an error that names `WARPINE_HEADLESS`.

## Addendum (2026-12-23): as built

- `src/text_screen.rs` holds the choice between window and streams. `WARPINE_HEADLESS` wins over `WARPINE_VIO=window`: the user's word before a launcher's.
- A Warpine parent marks the child it gives streams (`WARPINE_STREAMS`). A detached program's standard output is `/dev/null`, which would open a window otherwise.
- **A child's output stays in its codepage.**
  It was turned into UTF-8 as if for the host, and its parent, or the program reading the file, took it as codepage text: `é` came out as two wrong characters.
  Only the host's own files, pipes and terminals get UTF-8.
- **The overscan colour** and the text-mode mouse pointer were drawn full screen only. `VioSetState` still keeps the one, `MouDrawPtr` still checks its arguments; nothing shows them.
- **Session services** (`.SVC` files, `RUN=`) have no screen, as those of the bus.
- **At a terminal** Ctrl+C no longer reaches the built-in CMD.EXE as a key, so the shell takes the signal: it drops the line or ends the script, and goes on.
  Ctrl+D ends the input, a line reaches `DosRead` with CR LF, and what is typed is echoed by the host only.
- The window drew its cells two pels to the right of where the pointer was taken to be, with a white strip at the left; the pictures of the full-screen window, moved to the window, showed it.
