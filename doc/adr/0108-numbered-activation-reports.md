# ADR-0108: Numbered activation reports, taken before the program goes on

- **Status:** Accepted; amends ADR-0052 (the desktop protocol, version 9, then 10 with item 7) (addendum 2026-12-08: a package's processes do not declare activation)
- **Date:** 2026-11-21
- **Sources:**
  - IBM's *PM Programming Reference*: `WinSetActiveWindow`, `WinQueryActiveWindow`, `WM_ACTIVATE`.
  - The failure itself: `pm_xproc_test` failed its activation checks now and then under load (2 of 15 runs with every CPU busy).

## Context

Under ADR-0052 each program reported its active frame to the desktop server with every update and input acknowledgement.
When a report *changed* to a frame, the server made that frame the session's active one and sent the program that held activation before a `Deactivate`.
Reports that did not change were ignored, so that a program which had not yet read its `Deactivate` could not take activation back by repeating itself.

Logging the failing runs of `pm_xproc_test` showed the race:
1. Program B showed its frame and reported it. The server made it active and sent A a `Deactivate`.
2. Before A's GUI thread read that message, A called `WinSetActiveWindow` on its own frame, which A still took to be active. Locally the call changed nothing, and A's next report repeated the old one, which the server ignored.
3. A then read the `Deactivate` and gave activation up. B kept it, and every later activation check failed.

Two more orderings had the same effect:
- **A late first report:** B activates its new frame and tells A through shared memory; A's `WinSetActiveWindow` reaches the server first; then B's report, sent by B's GUI thread at its next composite, takes activation from A.
- **Server messages behind the answers:**
  `Deactivate` and `Active` waited in the inbox for the GUI thread, while the answers to calls were taken at once by the link's reader thread.
  So after A's `WinSetActiveWindow` on B's frame returned, A could still think itself active, and `WinQueryActiveWindow` could name the old frame.

## Decision

1. **Reports are numbered** (`proto::Activation { frame, seq }`, in `Update`, `Ack` and the new `WinCall::Report`):
   - A program numbers its reports in order (`WindowManager::activation_report`), and reports anew whenever its active frame changes.
   - Activating a frame on purpose is a *claim* (`claim_activation`): a new report even when the frame was already active locally.
     The claims are `WinSetActiveWindow`, a switch to a frame, a click on a frame, `SWP_ACTIVATE`, and the VIO window coming back.
   - The server takes only a report newer than the program's last (numbers wrap around). Repeated and overtaken reports change nothing.
2. **`Deactivate` names the report it answers** (`seq`): the number of the report that made the frame active. A program whose newest report has another number, or that has an unreported claim, ignores it as stale (`deactivate_frame`).
3. **A change made by an API call is reported before the call returns.**
   - After every API call, a program with a desktop link reports a changed active frame in a `Report` call to the server and waits for the answer (`Loader::report_activation`, from `handle_api_call_ex`).
   - The answer is the session's active frame, which the program keeps as `session_active`.
   - A change made in answer to another program's `WinSetActiveWindow` is reported with `notify`, ahead of the answer on the same link.
4. **The server raises a frame that becomes active,** over every other program's frames, keeping its program's own order. A report can arrive before the update that raises the frame.
5. **The link's reader thread takes `Deactivate` and `Active` at once** (`Responder::take_activation`), in order with the answers to the program's calls. Without a responder they wait in the inbox as before.
6. **`PROTOCOL_VERSION` is 9.**
7. **Stacking too (amended the same day; protocol version 10).** The frames an API call raises or lowers travel in the same `Report` call, not in the renderer's next update.
   - On a thread that makes the guest's API calls (`pm_types::set_api_thread`:
     vCPU threads, and the link's thread answering other programs), `z_push_top` / `z_push_bottom` record them in `reported_raised` / `reported_lowered`.
     `WindowManager::take_report` sends them with the activation report.
   - The GUI thread's own raises, such as a click on a frame's title, still go in its updates.
   - The server places a frame announced in a `Report` before any update has drawn it (`DesktopModel::reported`, `announced`). The frame's first update then leaves it where it is instead of putting it on top.
   - Found when `pm_xproc_test`'s "the active one first" check failed under load (4 of 20 runs): B's raise of its new frame, sent with B's first update, arrived after A had activated and raised its own frame.

## Warpine's choices (unverified)

- **Which activations are claims:** the five listed above. A new frame or dialog becoming active is a changed report anyway.
- **One round trip** to the server after an API call that changed the active frame, on the calling thread. Programs that activate frames in a tight loop pay for it.
- **A click on the frame that is already active is also a claim:** its acknowledgement carries a new report. That changes nothing unless the server had given activation to another program meanwhile.

## Consequences

- `pm_xproc_test` passed 30 of 30 runs under the load that failed 2 of 15 before; with item 7, 30 of 30 under the load where its stacking check had failed 4 of 20.
  `pm_xshell_test`, `pm_xdrag_test` and `pm_switch_dde_test` passed 10 of 10 runs each under the same load.
- **Tests:**
  - `model.rs`: newer reports only, a claim taking activation back, raising in the client's order, wrap-around;
  - `pm_minmax.rs`: report numbering and stale `Deactivate`s;
  - `client.rs`: activation taken before the answer that follows it;
  - `proto.rs`: the new fields round-trip.
- **Found, not fixed:** the clipboard between programs has the same kind of race.
  A program's text reaches the others through its GUI thread and the server's broadcast, so another program told by other means that the clipboard changed can still read the old text.
  It is in `doc/TODOs.md`.

## Addendum (2026-12-08): a package's processes do not declare activation (code review)

**Context.**
The second round of the code review of 2026-12-08 found that a confined client (a package's process, ADR-0169 addendum) could report any of its frames active, and so take the keyboard and the pointer capture from the program the user was working in.

**Decision.** Confined clients (a package's processes) do not declare activation. A report of an active frame from one (`Report`, `Update`) counts only:
- while it is active already;
- after the user's last press or key went to it (`input_owner`, set in `route_pointer` and `key_routed`);
- after another program's `WinSetActiveWindow` / `SWP_ACTIVATE` call (a forwarded `WinCall::Activate`, or `SetPos` with `SWP_ACTIVATE`:
  `asks_activation`, `activation_asked`) was forwarded to it, once: the grant is used up by the next activation and cleared by the user's next press or key;
- for its first report of an active frame within 5 s of its `Hello` (`STARTUP_ACTIVATION`, `DesktopModel::connected`), if no click or key went to another program since, so a package's first window is active as it starts.

Otherwise the server answers with `Deactivate` carrying the session's active frame and the report's number, and the client gives the frame up (`pm_minmax::deactivate_frame` accepts it, the number being its last).
Its capture and overlay go once it is neither active nor holding a button (ADR-0169 addendum). Unconfined clients are unchanged; no golden picture changed.

**Warpine's choices (unverified):** the rule itself, the 5-s start-up grant and its loss to input elsewhere, a forwarded activation good once.

**Tests:**
`desktop::model` `a_confined_client_takes_activation_only_from_the_user_or_when_asked`, `a_confined_client_may_activate_its_first_window_as_it_starts`, `a_confined_clients_overlay_and_capture_last_while_it_may_take_the_pointer`; `desktop_server.rs` `activating_calls_are_told_apart`.

## Addendum (2026-12-15): the clipboard between programs, taken before the call returns (round seven P7)

**Context.** The Consequences above found the clipboard racing in the same way:
a program's text reached the server through its GUI thread (`ClientMsg::Clipboard`), and the others through the server's broadcast (`ServerMsg::Clipboard`), read by their GUI threads.
A program told of the change by other means (shared memory, a message) could read the old text. A second race followed from the first:
a GUI thread's late send of an older text could undo another program's newer one.

**Decision** (protocol version 28):
1. **Taking:**
   an API call that puts text on the clipboard (`WinSetClipbrdData(CF_TEXT)`, an entry field's or MLE's Copy or Cut) makes a `ClipboardSet { text }` call to the server and waits for the answer (`Loader::clipboard_put`, `pm_remote.rs`).
   The server takes the text as it took `ClientMsg::Clipboard`: onto the host's clipboard, and sent to the other clients.
   The GUI thread then only remembers it and does not send it again.
2. **Reading:**
   a call that reads the clipboard (`WinOpenClipbrd`, a control's Paste) first asks the server for the session's text (`ClipboardGet`, answered with `WinReply::Clipboard`, up to `MAX_TEXT`; `clipboard_fetch`).
   The server reads the host's clipboard before answering, should it have changed since its last event.
   A text that changed leaves no guest `CF_TEXT` handle holding it.
3. **A package's process** gets `Failed` for both while it is not active, as for `ClientMsg::Clipboard` (ADR-0165 addendum). It keeps the text to itself, as before.
4. Both calls are made outside the window manager's lock.

**Warpine's choices (unverified):**
- One round trip to the server per clipboard call.
- The host's clipboard read again at every `ClipboardGet`.
- The GUI thread's own copies (the VIO window's Copy and Copy All, user actions) still go by `ClientMsg::Clipboard`, and its Paste reads the broadcast's text.

**Consequences.**
- `samples/pm_xclip_test`, with its test `gui_pm_xclip_test_reads_another_programs_clipboard_text_at_once`:
  two programs, each reading the other's text right after the call that put it there, and the second of two texts set one after the other.
  Unloaded runs passed before this change too: the race needs load. The test pins what the protocol now guarantees.
- `proto.rs`: the new calls and reply round-trip, and the reply holds a whole clipboard text (`the_clipboard_reply_holds_a_whole_clipboard_text`).
- **Found, not fixed:** `WinQueryClipbrdData(CF_TEXT)` gives no handle for another program's text, or for the host's (0, as before): it would have to be placed in memory the reading program holds. Recorded in `doc/TODOs.md`.

## Addendum (2026-12-16): the clipboard's text and handle, and the host's reads, round eight R4

- **Text and handle at once:**
  `Loader::clipboard_put(text, handle)` records the text and the guest's `CF_TEXT` handle (0 for a control's Copy or Cut) in one hold of the window manager's lock, after the server answered `ClipboardSet`.
  Recorded apart, a `WinOpenClipbrd` on another thread between the two could fetch the server's older text and leave the new handle beside it (round seven's first code review).
- **Fewer host reads:**
  the desktop server reads the host's clipboard on `ClipboardGet` only while the host has sent no clipboard event, or when its last read is over a second old (`CLIPBOARD_REREAD`); a `ClipboardUpdate` event and the window gaining the focus still read it at once.
  On X11 the read can wait on the selection owner, on the server's main loop. Unverified (`doc/unverified.md`).
- **Tests:** `a_clipboard_text_and_its_handle_are_recorded_together` (one thread putting, another reading: every text beside its own handle); `gui_pm_xclip_test_reads_another_programs_clipboard_text_at_once`.

## Addendum (2026-12-16): another program's text for `WinQueryClipbrdData`, round eight P4

**Context.** The 2026-12-15 addendum found `WinQueryClipbrdData(CF_TEXT)` answering 0 for text another program or the host put on the clipboard:
the session's text reached the process, but no memory of the reader held it, and the writer's handle means nothing in another process.

**Decision.**
1. A `CF_TEXT` entry of 0 beside a session text (what `clipboard_fetch` and the GUI thread record) is made into a handle when the program asks for it:
   a block Warpine allocates in the reader's process (`MemoryManager::alloc_kept`, so the program's `DosFreeMem` cannot take it), holding the text NUL-terminated in the calling thread's code page (`Loader::clipboard_text_handle`, `pm_remote.rs`).
   It stands for the `CFI_POINTER` object a reader is given on OS/2.
2. The block is recorded as the `CF_TEXT` handle, so the next query gives the same one, and in `WindowManager::clipboard_given`; it is freed when another block replaces it.
   A text that changed while the block was made is not recorded: the call answers 0.
3. The program's own handle (it set the text) and an emptied clipboard (no `CF_TEXT` entry) are answered as before.

**Warpine's choices (unverified):**
memory of the process rather than a shared, giveable object; one such block at a time, freed at the next one, not when the clipboard is emptied; the thread's code page, with no line-end conversion; the block made at the query, not at `WinOpenClipbrd`.

**Consequences.** `samples/pm_xclip_test` (9 checks): after B's Copy, A's `WinQueryClipbrdData(CF_TEXT)` gives a handle holding B's text. Unit test `another_programs_clipboard_text_is_given_in_a_block_of_the_readers`.

## Addendum (2026-12-19): the clipboard's changes counted (round ten K2)

The review of ADR-0212's steps found that a program could not tell another program's change of the clipboard from its own:
it compared what it knew with what the server held, byte for byte.
An emptied clipboard and a metafile too long for the server (which the server holds as none) both read as none, so the program kept a metafile another program had emptied away.
And `WinEmptyClipbrd` emptied the session's metafile but not its text.

- **The server counts changes:** a serial for the text and one for the metafile, each raised by a set of its format and by an empty, never 0 (`ClipboardSerials`, `WinReply::Serials`, protocol 34). A set's reply is its format's new serial.
- **The loader keeps the serials it last set or read** (`WindowManager::clipboard_serials`).
  `WinOpenClipbrd` asks for both (`ClipboardSerials`), and reads again only the format whose serial moved.
  A moved metafile serial replaces the program's metafile by the session's, or by none.
  A metafile not made for want of room keeps the old serial, so the next open tries again.
- **`WinEmptyClipbrd` empties the session's clipboard**, text and metafile (`ClipboardEmpty`); the text goes from the host's clipboard too.
- **A refused set leaves the serials as they were**, as it leaves the session's clipboard (a package's process that is not active).
- **The clipboard viewer** is posted `WM_DRAWCLIPBOARD` at `WinCloseClipbrd` when the open found another program's change.

Left: a viewer is told only when its program opens the clipboard, not when the server's pushed text (`ServerMsg::Clipboard`) arrives. With `WARPINE_DESKTOP=local` there is no session clipboard to count.

Unverified: that emptying the clipboard empties the host's too; the viewer told at the close after an open that found the change.

The code review of round ten found where a text reached a program outside the count:
a pushed text the GUI thread takes (`ServerMsg::Clipboard`, which can arrive after the program's own later set), and a control's Paste reading the text.
Each now forgets the text's serial, so the next open reads the text again. A read that failed (refused, timed out) keeps the old serial.
A metafile not made for want of room keeps it too, and is not reported to the viewer again at each open (`caught_up`, unit-tested).

Tested by `the_clipboard_serials_are_never_0`, `the_clipboard_is_caught_up_once_per_change`, the protocol's round trips, and `pm_metaclip_test`'s third child, which empties the clipboard:
its parent, which had set a metafile and text, finds neither, and its metafile is freed.
