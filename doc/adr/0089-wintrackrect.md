# ADR-0089: WinTrackRect: a tracking loop on the calling thread

- **Status:** Accepted
- **Date:** 2026-11-20
- **Sources:**
  - IBM's *PM Programming Reference*: `WinTrackRect`, `WinShowTrackRect`, `TRACKINFO`, `WM_TRACKFRAME`, `WM_QUERYTRACKINFO`.
  - Open Watcom's `h/os2/pmwin.h`: the prototypes, `TRACKINFO` and the `TF_*` flags.
  - `doc/os2_ordinals.md`: PMWIN 890 `WinTrackRect`, 882 `WinShowTrackRect`.
  - The code:
    - `src/gui/frame_track.rs`: `KeyTrack`, keyboard moves and sizes of frames on the GUI thread;
    - `src/loader/pm_drag.rs`: `DrgDrag`'s loop on the calling thread (ADR-0045, ADR-0057);
    - `pm_remote.rs`: `run_sent` / `AfterSent`;
    - `pm_input.rs`: pointer capture;
    - `pm_win.rs`: `next_message`.
  - ADR-0086, which deferred these calls.

## Context

`WinTrackRect(hwnd, hps, pti)` lets the user move or size a rectangle with the pointer or the keyboard, and returns when the user accepts (`TRUE`) or cancels (`FALSE`).

`TRACKINFO` gives:
- the outline's border widths (`cxBorder` / `cyBorder`);
- a grid (`cxGrid` / `cyGrid`, with `TF_GRID`);
- the keyboard step (`cxKeyboard` / `cyKeyboard`);
- the rectangle, which is also the result (`rclTrack`);
- a boundary (`rclBoundary`, with `TF_ALLINBOUNDARY` / `TF_PARTINBOUNDARY`);
- a minimum and a maximum size;
- which edges move (`TF_LEFT` / `TF_TOP` / `TF_RIGHT` / `TF_BOTTOM`; `TF_MOVE` moves all four).

The call draws the outline on `hps`. `WinShowTrackRect(hwnd, fShow)` hides and shows the outline, so that a program can paint while tracking. Programs use it for:
- rubber-band selection in drawing programs;
- splitter bars;
- their own frame-like windows;
- PM's frame, which tracks with it when it answers `WM_TRACKFRAME`, after asking itself `WM_QUERYTRACKINFO` for the limits.

Warpine has none of this. Frames move and size live on the GUI thread (`frame_track.rs` for the keyboard, the renderer's drags for the pointer), with no `WM_TRACKFRAME` or `WM_QUERYTRACKINFO`.

The call blocks the calling thread, which is a PM thread with a message queue, until the tracking ends. Meanwhile:
- other programs may send that thread messages, which run its window procedures;
- pointer input may wait for a `WM_HITTEST` answer;
- the tracking needs the pointer even outside the window, and the keyboard.

## Options

1. **A loop on the calling thread fed by the thread's own queue (recommended).**
   - `WinTrackRect` captures the pointer for `hwnd` (as `WinSetCapture`), so moves and button releases anywhere reach the thread's queue through the routing that exists today (`pm_input.rs`), on the local desktop and the session's desktop server alike.
   - It loops on `next_message` and takes only pointer and keyboard input:
     - `WM_MOUSEMOVE` moves the edges;
     - releasing the button that is down accepts, and so does Enter;
     - Esc cancels;
     - the arrows step by `cxKeyboard` / `cyKeyboard`.
   - Other queued messages stay in the queue until the tracking ends.
   - Sent messages and `WM_HITTEST` asks run through `run_sent` / `hit_test` with a new `AfterSent::Track`, then the loop goes on, as `DrgDrag` does.
   - **The outline** is drawn on `hps` (on `hwnd` when `hps` is NULLHANDLE) with `Mix::Invert`, as `WinInvertRect` draws it now; drawing it twice removes it. `WinShowTrackRect` keeps a hide count per thread.
   - **The arithmetic** is one pure state machine shared with the frames' keyboard tracking, in a new `src/loader/track.rs`, to which `frame_track.rs`'s `KeyTrack` moves:
     it applies pointer moves to the moving edges, keyboard steps, the grid, the minimum and maximum size, and the boundary.
   - No change to the GUI thread or the desktop protocol.
2. **A GUI-thread feed, as `DrgDrag` takes its input.**
   - The GUI thread diverts pointer and key input into a tracking feed while a tracking runs (`DragFeed`'s pattern), and the API thread waits on it.
   - It works without capture, but it needs the feed in both desktop modes and changes to the renderer's input path, for no gain over capture, which the routing already honours.
3. **Track on the GUI thread, as frames do now, and block the API thread until it is done.**
   - The renderer draws the outline as an overlay above every surface. That is clean, with no XOR, and it can cross windows.
   - But the program's `hps` is never drawn on, `WinShowTrackRect` means nothing, and under the session's desktop server the overlay needs a protocol message.
   - It also differs most from what programs see on OS/2.

## Scope

**Phase 1**
- `WinTrackRect` and `WinShowTrackRect` for programs, as in option 1.
- `KeyTrack` moves to `track.rs`; the frames' own keyboard tracking keeps working through it.

**Phase 2: frames**
- `WM_TRACKFRAME` and `WM_QUERYTRACKINFO` for frames a program subclasses:
  Warpine sends them, and a frame procedure that handles `WM_TRACKFRAME` or changes the limits in `WM_QUERYTRACKINFO` takes over.
  Standard, unsubclassed frames keep their live drags on the GUI thread.
- The pointer taking over a keyboard tracking (TODOs).

## Decision

Option 1, phase 1 now; phase 2 later. With `hwnd` = `HWND_DESKTOP` and no `hps`, the tracking runs without an outline.

1. **`src/loader/track.rs`** (pure):
   - `KeyTrack`, moved from `gui/frame_track.rs`, which re-exports it;
   - `Tracker`: pointer moves and arrow steps change one offset from the start, which is applied to the moving edges, snapped to the grid, held to the size limits and kept in the boundary;
   - `TrackInfo`: the `TRACKINFO` as read.
2. **`src/loader/pm_track.rs`**: `WinTrackRect` (PMWIN 890) and `WinShowTrackRect` (882), from `pm_winutil.rs`'s dispatcher.
   - **Session.** `WindowManager::tracks` holds one session per vCPU.
     It is resumed when the call is made again after a message the thread ran (`AfterSent::Rerun`), and known by the call's return address and `TRACKINFO` pointer; a second, nested tracking fails.
   - **Input.** `Loader::take_message`, the part of `next_message` that returns the message itself, gives the input `WM_MOUSEMOVE` .. `WM_CHAR`. Other messages wait.
   - **Capture.** It goes to `hwnd`, or for the desktop to the thread's focus window, and back at the end.
   - **The outline** is four border strips that do not overlap, inverted on the PS.
   - **Cleanup.** A thread that ends while tracking gives the capture back (`end_thread`).

## Warpine's choices (unverified)

- **Messages:** other queued messages wait, not dispatched; `WM_QUIT` cancels and stays queued.
- **A nested tracking** fails with `PMERR_INVALID_PARAMETERS`; so does an unreadable `TRACKINFO`. A tracking in the desktop with no focus window of the thread fails with `PMERR_INVALID_HWND`.
- **Results:** `rclTrack` holds the starting rectangle after a cancel.
- **Ending a pointer tracking:** the release of the button down when the call began; with none, the release after the next press (any release first).
- **`TF_SETPOINTERPOS`** puts the pointer in the middle of a moving rectangle, else on the middle of the moving edges.
- **The arithmetic:**
  - the grid snaps the offset, towards 0;
  - a maximum size of 0 sets no limit;
  - a border of 0 is drawn 1 pel wide;
  - a keyboard step of 0 is 1;
  - `TF_PARTINBOUNDARY` keeps one pel of a moving rectangle inside;
  - `TF_STANDARD` and `TF_VALIDATETRACKRECT` are ignored.
- **`WinShowTrackRect`:** counted hides; FALSE (`PMERR_INVALID_HWND`) when no tracking runs in `hwnd`.
- **No outline** on the desktop without a PS.

## Consequences

- **Programs** that track rubber bands, splitters or their own frames run.
- **Frames' keyboard tracking** shares `KeyTrack` from `track.rs`, unchanged.
- **Coverage:** two more PMWIN entry points, 881 in all.
- **Left for later (TODOs):**
  - phase 2: `WM_TRACKFRAME` / `WM_QUERYTRACKINFO` for subclassed frames, and the pointer taking over a keyboard tracking;
  - an outline on the desktop.
- **Tests:**
  - `track.rs`: `TRACKINFO` parsing; moves, single edges, size limits, the grid, boundaries, the pointer start; extreme values; the moved `KeyTrack` tests.
  - `pm_track.rs`:
    - the outline strips;
    - the loop: the pointer and a release; keys and Enter, with other messages staying queued; Esc; `WM_QUIT`;
    - a nested call refused and the same call resumed;
    - `WinShowTrackRect`'s count;
    - an unreadable `TRACKINFO`.
  - `tests/integration.rs` `gui_pm_track_test_tracks_with_the_pointer_and_the_keyboard`: `pm_track_test`, 9 checks under a GUI script.

## Addendum (2026-12-13): phase 2, frames a program subclasses (accepted, implemented)

- **Sources:** IBM's *PM Programming Reference*:
  `WM_TRACKFRAME` (mp1 the `TF_*` flags), `WM_QUERYTRACKINFO` (mp1 the flags, mp2 the `TRACKINFO` the frame fills; FALSE:
  no tracking), `TRACKINFO`, `TF_*`; Open Watcom's `h/os2/pmwin.h` for their values (`WM_TRACKFRAME` 0x0045, `WM_QUERYTRACKINFO` 0x004C, now in the SDK's `os2/pm.h`).
- **Who gets it.** A press on the chrome of a frame whose procedure the program subclassed is asked of the frame first (`WM_HITTEST`, ADR-0058 addendum).
  When it answers `HT_NORMAL` and the press starts a move (the title bar of a frame neither maximized nor immovable) or a size (a sizing border, its edges as `TF_LEFT` / `TF_TOP` / `TF_RIGHT` / `TF_BOTTOM`), the GUI thread posts the frame `WM_TRACKFRAME(fs)`, stamped with the press, instead of dragging it itself (`WindowManager::post_track_frame`).
  Unsubclassed frames keep the GUI thread's live drags.
- **`WinDefWindowProc(WM_TRACKFRAME)`** for a frame (`pm_track.rs`, `frame_track`):
  the frame is sent `WM_QUERYTRACKINFO` through its own procedure (a call chain, `ChainThen::TrackFrameInfo`), with a block Warpine owns for the `TRACKINFO`;
  the call is then made again (as PMWIN `WinDefWindowProc`, whose arguments a subclass's `WrpBuiltinWindowProc` call shares) and the tracking runs on the frame's thread as `WinTrackRect`'s does, in the desktop, from the press, with the frame's answer as the limits:
  the pointer captured for the frame, moves and keys taken from the thread's queue, the frame moved and sized live (`set_window_pos`), the release or Enter accepting, Esc putting it back.
  TRUE when accepted; FALSE when cancelled, refused by the frame's answer, or nested in another tracking.
- **`WinDefWindowProc(WM_QUERYTRACKINFO)`** for a frame fills its default limits (`frame_query_track_info`):
  the frame's border width, an 8-pel keyboard step (`FRAME_TRACK_STEP`), the frame's rectangle, the desktop as the boundary (`TF_PARTINBOUNDARY` added for a move), the smallest frame (`FRAME_MIN_TRACK_SIZE`, 32 pels, shared with the GUI thread's own resizing) and the desktop's size as the largest.
- **Left:** the keyboard's moves and sizes (`SC_MOVE` / `SC_SIZE`) still run on the GUI thread without `WM_TRACKFRAME`, and the pointer does not take a keyboard tracking over; no outline is drawn (the frame itself follows).
- **Warpine's own (unverified):** `doc/unverified.md`.
- **Tests:**
  `pm_track.rs`'s `a_frame_tracks_itself_within_the_limits_it_answers` (the frame asked, its answer's minimum holding a drag far in, its top-left corner kept, a second tracking refused while the first is asked);
  `track.rs`'s `trackinfo_bytes_round_trip`;
  `pm_subclass_test`, whose frame lets its sizing border through, raises its minimum to 300 × 250 in `WM_QUERYTRACKINFO`, and is dragged far in by its bottom-right corner (`gui_pm_subclass_test_paints_subclasses_and_formats`, 33 checks).

## Addendum (2026-12-13): keyboard moves and sizes of subclassed frames (round six)

- **The gap:** a subclassed frame's keyboard move or size (`SC_MOVE` / `SC_SIZE`, from its system menu or Alt+F7 / Alt+F8) still ran on the GUI thread, without `WM_TRACKFRAME` / `WM_QUERYTRACKINFO`, so the program could not limit it.
- **The decision:**
  `WinDefWindowProc`'s `WM_SYSCOMMAND(SC_MOVE / SC_SIZE)` (`frame_syscommand`, `pm_sysmenu.rs`) posts a subclassed frame (`asks_chrome_hit_test`:
  its procedure the program's, not a VIO window) `WM_TRACKFRAME` with `TF_SETPOINTERPOS` and `TF_MOVE`, or for a size its bottom-right corner (`TF_RIGHT | TF_BOTTOM`), instead of the GUI thread's `GUIMessage::TrackFrame`.
  Its default processing is phase 2's (`frame_track`):
  the frame is asked `WM_QUERYTRACKINFO` through its own procedure, then the track loop on its thread takes the keys:
  the arrows step by the answer's `cxKeyboard` / `cyKeyboard` within its limits, Enter accepts, Esc puts the frame back.
  Frames with the built-in procedure, dialogs and VIO windows keep the GUI thread's keyboard tracking (edges picked by the first arrow).
- **Warpine's own (unverified):**
  a keyboard size through `WM_TRACKFRAME` moves the bottom-right corner (the GUI thread's own picks the edges by the first arrow; the PM Reference does not say which edges `SC_SIZE` asks for).
  Superseded by the 2026-12-16 addendum: no edges, picked by the first arrow.
- **Tests:**
  `pm_track.rs`'s `a_subclassed_frames_keyboard_size_tracks_on_its_thread` (`WM_TRACKFRAME` posted, the arrows held to the answered minimum, Esc putting it back); `pm_subclass_test` sizes its frame with Alt+F8 and the arrows after the pointer drag and finds a second `WM_TRACKFRAME` and `WM_QUERYTRACKINFO` (35 checks, `gui_pm_subclass_test_paints_subclasses_and_formats`).


## Addendum (2026-12-16): the pointer taking a keyboard tracking over, and edges picked by the first arrow (round seven P4)

- **The gap:**
  the pointer did not take a keyboard move or size over (a click ended it), and a subclassed frame's keyboard size (`WM_TRACKFRAME`) always moved its bottom-right corner, where the built-in frame's picks its edges by the first arrow.
- **Sources:** IBM's *PM Programming Reference*, `WinTrackRect`:
  Enter accepts, Esc cancels, the arrows step by `cxKeyboard` / `cyKeyboard`, and on an edge Left / Right or Up / Down make it a corner.
  It describes the pointer as the other way to track; how the two mix is not described.
- **The decision:**
  - `WinDefWindowProc(WM_SYSCOMMAND(SC_SIZE))` posts a subclassed frame `WM_TRACKFRAME(TF_SETPOINTERPOS)` with no edge flags.
    A `WinTrackRect` size begun without edges (`Tracker::pick_edges`, `track.rs`) takes its first arrow along an axis to pick that axis's edge (Left the left edge, Up the top …) without moving it, and the pointer's first motion along an axis to pick and move it.
    A tracking begun with edges keeps them. This supersedes the round-six addendum's bottom-right corner.
  - During the GUI thread's keyboard move or size (built-in frames, dialogs), pointer motion moves the frame by as much as the pointer moved, from its second position on (`KeyTrack::pointer`, `SdlRenderer::frame_track_pointer`); a size's motion picks the edges an arrow would.
    The arrows go on working after it, Enter and Esc still end it, and a click still ends it where the frame is.
- **Alt+F11** (round seven P4, beside it): the system accelerator table maps it to `SC_HIDE`, as the system menu's Hide item shows.
  `WinDefWindowProc` hides a frame by the accelerator only when it has a hide button, as the item is greyed otherwise.
  The Window list item has been enabled since 463f9c83; the TODO naming it greyed was stale.
- **Warpine's own (unverified):** the motion's mix with the keys; a size's edges picked by the pointer's direction; Alt+F11 as Hide's key; `doc/unverified.md`.
- **Tests:**
  `track.rs`'s `the_pointer_takes_a_keyboard_track_over` and `a_tracker_without_edges_picks_them`;
  `pm_track.rs`'s `a_subclassed_frames_keyboard_size_tracks_on_its_thread` (Left and Down pick the left and bottom edges, which the arrows then move in to the answered minimum);
  `pm_dialog.rs`'s `system_accelerators_close_restore_minimize_maximize` (Alt+F11); `pm_win.rs`'s `test_win_def_window_proc_sc_hide_hides_the_frame` (by the accelerator only with a hide button);
  `tests/integration.rs` `gui_the_pointer_takes_a_keyboard_move_over` (pm_controls_test's frame moved by the pointer after Alt+F7, found shifted by the pointer's motion).

## Addendum (2026-12-17): the outline of a tracking on the desktop (round nine P5)

- **The gap:** `WinTrackRect(HWND_DESKTOP, NULLHANDLE, …)` drew no outline: the desktop is no surface Warpine draws into, so the user tracked an invisible rectangle.
- **The decision:** the outline is the compositor's, drawn over every frame.
  - The window manager keeps the outline's strips (`desktop_outline`, `pm_track.rs`), shown and taken away where the other outlines are inverted.
  - The renderer makes them an overlay (`outline_overlay`, `sdl_renderer.rs`): the strips clipped to the desktop, in a halftone of black and white pels.
    The pop-up menu's overlay already carries a rectangle, its visible parts and its pels to the local compositor and, as `Update::overlay`, to the desktop server, so the desktop protocol is unchanged (the plan's `Update` field and protocol 31 were not needed).
    A pop-up menu comes first, then the outline, then an input method's composition.
  - A thread that ends while tracking takes its outline with it (`finish_track`).
- **Warpine's own (unverified):**
  the halftone, as an overlay cannot invert the pels below it as OS/2 does; one outline at a time on the desktop; while it shows, the desktop server gives the tracking program the input, as for a pop-up menu (its capture has it anyway).
  `doc/unverified.md`.
- **Tests:**
  `sdl_renderer.rs`'s `a_tracking_outline_is_an_overlay_of_its_strips` (top-left coordinates, the desktop's clip, no more pels than the desktop for any rectangle); `pm_track_test`'s `d` (a move on the desktop, two steps right, Enter) with `gui_pm_track_test_draws_its_desktop_outline`, which finds the halftone in a dump mid-track and nothing of it afterwards.

