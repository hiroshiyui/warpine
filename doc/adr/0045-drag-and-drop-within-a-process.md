# ADR-0045: Drag and drop within a process: a GUI-fed drag channel and DM_* messages as call chains

- **Status:** Accepted; extended to other programs' windows by ADR-0057
- **Date:** 2026-11-18
- **Sources:**
  `src/loader/pm_drag.rs` (`DragTable`, `DragChannel`, `DragFeed`, `drg_drag`, `drag_continue`, `drag_chain_done`, `window_under`), `src/gui/sdl_renderer.rs` (`DragPress`, `WM_BEGINDRAG`, feeding the drag), `src/loader/pm_container.rs` (`CN_INITDRAG`, `CN_DRAGOVER` / `CN_DRAGLEAVE` / `CN_DROP`), `src/loader/pm_hook.rs` (`ChainThen::Drag`);
  `samples/pm_drag_test`;
  IBM *PM Programming Reference* (`DrgDrag`, `DM_DRAGOVER`, `DM_DRAGLEAVE`, `DM_DROP`, `WM_BEGINDRAG`, `DrgFreeDraginfo`, `CN_INITDRAG`, `CNRDRAGINIT`, `CNRDRAGINFO`) and *PM Programming Guide* ("Direct Manipulation"), as on EDM/2;
  ADR-0026, ADR-0044, ADR-0020

## Context

PM drag and drop is a conversation between windows that runs inside one call.
- Pressing the drag button (button 2) and moving the pointer posts `WM_BEGINDRAG` to the window under the press.
- The source builds a `DRAGINFO` and calls `DrgDrag`, which does not return until the drop. Meanwhile the system:
  - sends `DM_DRAGOVER` to the window under the pointer whenever the pointer moves.
    The reply (`DOR_DROP`, `DOR_NODROP`, `DOR_NEVERDROP` …) sets the pointer, and after `DOR_NEVERDROP` that window gets no more `DM_DRAGOVER` until the pointer re-enters it;
  - sends `DM_DRAGLEAVE` when the pointer leaves a window or the drag is abandoned;
  - on the release, sends `DM_DROP` if the last reply was `DOR_DROP`, and `DrgDrag` returns the target, else NULLHANDLE.
- Within the dragging process, `DrgFreeDraginfo` fails with `PMERR_SOURCE_SAME_AS_TARGET` until `DrgDrag` returns. The target frees nothing, and the source frees the block afterwards.

In Warpine, pointer input arrives on the GUI thread, while `DrgDrag` runs on the guest thread's vCPU, and only that thread can call the target's window procedure.

## Decision

- **A drag channel between the GUI thread and `DrgDrag`.**
  - `SharedState::drag_channel` holds a `DragFeed`: the pointer position in desktop coordinates, whether it moved, a released button, and Esc, under its own lock with a condition variable.
  - The renderer arms the feed when it posts `WM_BEGINDRAG`: button 2 held and moved by `DRAG_THRESHOLD` pels, sent to the window under the press. A release that comes before `DrgDrag` starts is still recorded.
  - While a drag runs (`active`), the renderer routes no pointer input and gives the moves, releases and Esc to the feed.
- **`DrgDrag` is a loop on the calling thread.**
  - It records a `DragSession` (source, `DRAGINFO`, terminating button, window under the pointer, last reply) and waits on the feed. The wait wakes every 100 ms to see whether the thread was killed or signalled.
  - Each move finds the window under the pointer (`WindowManager::window_under`: a built-in control, an embedded dialog or the client). It makes the `DM_DRAGLEAVE` / `DM_DRAGOVER` sends as a call chain (ADR-0026) with `ChainThen::Drag`.
  - When the chain returns, `drag_chain_done` records the reply, shows the pointer (the system's illegal sign unless `DOR_DROP`), waits again, and continues with the next chain through `ChainEnd::Next` (ADR-0044).
  - The release sends `DM_DROP` (after `DOR_DROP`) or `DM_DRAGLEAVE`, then ends the session and returns.
- **Who answers.**
  - A window with a guest procedure gets the messages itself.
  - A container asks its owner: `WM_CONTROL` `CN_DRAGOVER` / `CN_DRAGLEAVE` / `CN_DROP` with a `CNRDRAGINFO` (the `DRAGINFO` and the record under the pointer).
    The owner's reply is the container's reply; the reference is ambiguous on this point.
  - Other built-in controls and frame chrome answer `DOR_NEVERDROP` without a call, and `WinDefWindowProc` returns `DOR_NEVERDROP` for `DM_DRAGOVER`.
  - A container that gets `WM_BEGINDRAG` sends `CN_INITDRAG` with a `CNRDRAGINIT` (the record under the pointer, desktop position, offset to the record's origin).
- **Data in guest memory, by address.** `DrgAllocDraginfo` / `DrgAllocDragtransfer` blocks come from the memory manager and are registered in `DragTable`.
  Only registered blocks and items are accepted. String handles are host-side, reference counted and shared by equal strings (unverified).
- **One process.** Only this process's windows take part, and messages for another thread's window are made on the dragging thread.
  Warpine runs one OS/2 program per host process (ADR-0020), and a drag between programs needs the session desktop server.
  `DrgPushDraginfo`, `DrgSendTransferMsg` and `DrgPostTransferMsg` therefore have nothing to give away; the latter two reset `fsReply` and send or post.

## Consequences

- Programs can drag between their own windows and to and from containers; the rendering conversation (`DM_RENDER` …) is ordinary messages between their windows.
- Drags between OS/2 programs, and host files dropped on a window, are not supported yet.
  Neither are `DrgDragFiles`, `DrgAcceptDroppedFiles`, lazy drag, the drag image (`DrgSetDragImage` is accepted, not drawn), `DM_DRAGOVER` on key presses, target emphasis drawn by the container, or `CN_DRAGAFTER`.
- Unverified:
  the drag button and threshold (button 2, 4 pels; `SV_BEGINDRAG` is not documented); `xDrop` / `yDrop` updated at each `DM_DRAGOVER` and at the drop; a container passing its owner's reply on; `WM_BEGINDRAG` not passed to the owner by `WinDefWindowProc` (it returns FALSE here; PM sends it to the owner).

## Addendum (2026-11-23): drag images, container target emphasis, value sets

- **Drag images** (`pm_dragimage.rs`). `DrgDrag`'s `DRAGIMAGE`s are composed into one picture shown as the host pointer:
  icons (`DRG_ICON`) and bit maps (`DRG_BITMAP`), stretched with `DRG_STRETCH`, each with its lower-left corner at `cxOffset` / `cyOffset` from the hot spot, the first at the bottom.
  Over a window that refuses, a red "no" sign covers the hot spot; a `DrgSetDragPointer` pointer shows instead over one that accepts.
  `DrgSetDragImage` replaces the picture during the drag. Drawing it as the pointer keeps the compositors unchanged and follows the pointer at host speed.
- **Container target emphasis.** The container keeps the emphasis its owner's last `DOR_DROP` reply allows (`CnrState::target`):
  an outline round the record under the pointer or round the container, or an insertion line after a record.
  With `CA_ORDEREDTARGETEMPH` / `CA_MIXEDTARGETEMPH` in the name, text and details views it sends `CN_DRAGAFTER` (the record the drop goes after, `CMA_FIRST` before the first).
- **Value sets** start drags with `VN_INITDRAG` on `VIA_DRAGGABLE` items and ask their owner as targets with `VN_DRAGOVER` / `VN_DRAGLEAVE` / `VN_DROP`.
- Unverified (Warpine's choices):
  the picture's 256-pel bound, the "no" sign's look, polygons and `DRG_TRANSPARENT` not drawn, `DrgSetDragImage` outside a drag only checking the `DRAGINFO`; the outline and line as the emphasis; the bands of ordered drops (a row's upper half before it, lower half after; mixed:
  the middle half on the row); `CN_DROP` naming the record under the pointer also with ordered emphasis; `VSDRAGINIT`'s `cx` / `cy` as the offset to the item's origin; `VSDRAGINFO` naming row and column 0 off a `VIA_DROPONABLE` item.

## Addendum (2026-12-08): lazy drag

**Context.**
The PM Reference describes a second, non-modal kind of drag, the *lazy drag* ([`DrgLazyDrag`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/268_L2H_DrgLazyDragRemarks.html),
[`DrgLazyDrop`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/273_L2H_DrgLazyDropSyntax.html),
[`DrgCancelLazyDrag`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/174_L2H_DrgCancelLazyDragRem.html),
[`WM_PICKUP`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/972_L3H_WM_PICKUPRemarks.html),
[`DM_DROPNOTIFY`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1192_L3H_DM_DROPNOTIFYRemarks.html)).
Button 2 with Alt posts `WM_PICKUP` to the window under the pointer; its program builds a `DRAGINFO` and calls `DrgLazyDrag`, which returns at once.
The pointer then stays usable as if no drag ran, while `DM_DRAGOVER` / `DM_DRAGLEAVE` follow it; button 2 with Ctrl, Shift or Ctrl+Shift over a target drops (`DM_DROP`), `DrgLazyDrop` drops from a program (a menu's Drop), `DrgCancelLazyDrag` cancels, and the source is posted `DM_DROPNOTIFY(pdinfo, hwndTarget or 0)`.
`DrgDrag`'s loop cannot serve it: the dragging thread waits in `DrgDrag` and the GUI thread feeds it all pointer input.

**Decision.** A lazy drag is state, not a loop:

- **State.** `DragTable::lazy` holds the source, its `DRAGINFO`, the current target with its last reply, and the pointer position.
  `DrgLazyDrag` sets it (again after `DrgReallocDraginfo`, with the new `DRAGINFO`) and returns TRUE; `DrgQueryDragStatus` says `DGS_LAZYDRAGINPROGRESS`.
  A modal drag and a lazy drag never run at once: each refuses to start while the other runs (`PMERR_ALREADY_DRAGGING`).
- **The conversation runs on the target's thread**, as host file drops do (ADR-0068):
  the GUI thread routes pointer input as usual and, for each move, queues `DM_DRAGLEAVE` for the window left and `DM_DRAGOVER` for the window under the pointer as sent messages (`SentKind::LazyDrag`) of that window's thread, which runs them when it reads its queue, through `drag_step` (containers and value sets ask their owners, as in a modal drag).
  One `DM_DRAGOVER` waits at a time per drag; moves meanwhile only update the position, and the latest is asked when the reply comes.
  No thread blocks, so the source keeps its message loop.
- **The drop.**
  Button 2 with Ctrl / Shift / Ctrl+Shift while the window under the pointer last answered `DOR_DROP` writes the position and `usOperation` (`DO_COPY` / `DO_MOVE` / `DO_LINK`) into the `DRAGINFO` and queues `DM_DROP` for it; `DrgLazyDrop(hwndTarget, ulOperation, pptlDrop)` does the same for the window it names, whatever its reply (`DO_DEFAULT` leaves `usOperation`).
  Either ends the lazy drag; once `DM_DROP` has run, the source is posted `DM_DROPNOTIFY(pdinfo, hwndTarget)`.
  `DrgCancelLazyDrag` sends the target `DM_DRAGLEAVE` and posts `DM_DROPNOTIFY(pdinfo, 0)`. Freeing the `DRAGINFO` is the programs' part, as the references say.
- **The pointer** is an arrow with a case at its lower right while a lazy drag runs, whatever the windows set; the `DRAGIMAGE`s are not shown ("added for compatibility with `DrgDrag` only").

**Warpine's choices (unverified):**
`WM_PICKUP`'s `mp1` as the pointer's window coordinates in two `SHORT`s (as the button messages carry it), the button press and release that make it or a drop delivered to no window,
`WM_PICKUP` and the drop keys acting only on button 2 (the direct-manipulation button), the first `DM_DRAGOVER` sent at once from where the pointer is when `DrgLazyDrag` returns,
a drop over a window whose last reply was not `DOR_DROP` ignored (the lazy drag goes on), `DrgLazyDrop` dropping without asking, the two kinds of drag refusing each other, the pointer's picture.

**Not yet (`doc/TODOs.md`):** a lazy drag over another program's windows (only this program's windows are targets: the GUI thread sees only their pointer input). The container's part was added on 2026-12-09 (addendum below).

## Addendum (2026-12-08): a lazy drag cut short (code review)

A lazy drag outlived its source: a destroyed source window, a freed `DRAGINFO` or an ended thread left the case pointer on, `DrgDrag` refused and Ctrl+button 2 swallowed.
- `WindowManager::destroy_window` calls `lazy_drag_windows_gone`:
  a destroyed source ends the drag, `DM_DRAGLEAVE` going to a target that survives and no `DM_DROPNOTIFY` (the source is gone); a destroyed target is only forgotten.
  A thread's end destroys its queue's windows, and the drag with them; the drag is per process, so it ends with the process.
- `DrgFreeDraginfo` and `discard_draginfo` go through `forget_draginfo`, which ends a lazy drag of that `DRAGINFO` (without `DM_DRAGLEAVE`); `DrgReallocDraginfo` moves the drag to the new one (`lazy_drag_info_moved`).
- The pointer the windows set comes back: `DragTable::lazy_restore`, kept current by `update_host_pointer`, lets the window manager restore it without the pointers' lock.

Warpine's choices (unverified): the messages left out above. Tests:
`pm_drag.rs` `a_lazy_drag_ends_with_its_source_window_draginfo_or_thread`; `samples/pm_lazydrag_test` (29 checks:
a drag from a destroyed window, a drag whose `DRAGINFO` is freed).

## Addendum (2026-12-09): the container's lazy drag

The PM Reference gives a container two notifications for the lazy drag.
[`CN_PICKUP`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/569_L3H_CN_PICKUPSyntax.html) is sent to its owner "when a pickup and drop operation is initiated over a container" (the container receives `WM_PICKUP`), with a `CNRDRAGINIT` "the same as the one used for standard drag notifications".
[`CN_DROPNOTIFY`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/472_L3H_CN_DROPNOTIFYSyntax.html) is sent "when a pickup set is dropped over the container" (the container receives `DM_DROP`),
with a [`CNRLAZYDRAGINFO`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/207_L2_CNRLAZYDRAGINFO.html):
the `DRAGINFO`, the record dropped on or NULL for white space, and the target window.
Per [its remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/570_L3H_CN_PICKUPRemarks.html), the owner (the shell) builds the drag set and sets `CRA_PICKED` on the picked records.
The values (`CN_PICKUP` 135, `CN_DROPNOTIFY` 136, `CRA_PICKED` 0x200) are in Open Watcom's `pmstddlg.h`.

- **`WM_PICKUP` to a container** tells its owner `CN_PICKUP` with a `CNRDRAGINIT` built as for `CN_INITDRAG`:
  the container, the record under the pointer or NULL, the pointer in desktop coordinates, and its offset to the record. The container answers TRUE.
- **A lazy drag's drop on a container** (its `DM_DROP`, from the drop keys or `DrgLazyDrop`) tells its owner `CN_DROPNOTIFY` with a `CNRLAZYDRAGINFO`:
  the `DRAGINFO`, the record at the drop point or NULL, and the container as `hwndTarget`.
  `drag_step` takes a `lazy` flag for this; `DM_DRAGOVER` / `DM_DRAGLEAVE` still go to the owner as `CN_DRAGOVER` / `CN_DRAGLEAVE`.
- **`CRA_PICKED`** is an emphasis like the others: `CM_SETRECORDEMPHASIS` sets it and `CM_QUERYRECORDEMPHASIS` finds it.

**Warpine's choices (unverified):**
- `CN_DROPNOTIFY` comes in place of `CN_DROP`, not after it, so an owner does not act on one drop twice;
- `hwndTarget` is the container itself;
- `CRA_PICKED` is not drawn, as no public page shows how a picked record looks;
- the source container is not told anything more: `DM_DROPNOTIFY` goes to the `DRAGINFO`'s `hwndSource` as before.

Tests: `pm_container.rs` `a_pickup_tells_the_owner_cn_pickup`, `pm_drag.rs` `a_lazy_drop_on_a_container_is_cn_dropnotify`, `samples/pm_cnrlazy_test` (15 checks, on both desktops).

