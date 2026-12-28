# ADR-0160: Input sent ahead to a program, held back only behind events that move the input

- **Status:** Accepted
- **Date:** 2026-12-04
- **Amends:** ADR-0052 ("Input across programs")
- **Sources:**
  `src/gui/desktop_server.rs` (`InFlight`, `moves_input`, `dispatch_input`, `MAX_IN_FLIGHT`, `INPUT_STALL`); `src/desktop/model.rs` (`pointer_target`); IBM's *PM Programming Reference* on the system message queue (input is read in the order it was entered); `~/.claude/plans/smoothness-2026-12-04.md`, move 5

## Context

The desktop server routes the session's input to the program under the pointer or holding the active frame (ADR-0052).
It sends one event, then waits until that program has *read* it (`Ack`) before routing the next. This keeps PM's strict input order across programs:
a key typed after a click goes to the program the click activated, because the click was read, and the activation reported, before the key was routed.

That one rule also holds up the whole session for every event:
- a program slow to read its input (busy painting, or a debug build) makes the next event for *any* program wait, even pointer moves over another program's window;
- a program that stops reading stalls everyone for `INPUT_STALL` (5 s) after merely being under the pointer;
- a program gets its events one round trip apart, never several to take before it paints.

Only some events can change where later input goes:
- a button press or release can activate a frame, start a capture or end a held button's hold;
- a key or typed text can move the focus or activate another window (Alt+Tab-like keys, dialogs);
- a drop can do either.

A pointer move or a wheel turn changes none of this. And a program reads its own queue in order, so events for one program never need to wait for each other.

## Decision

1. **Sent ahead to the same program.**
   An event for a program goes to it at once while earlier ones are unread, up to `MAX_IN_FLIGHT` (64) unread events per program.
   The program's own input queue keeps their order and resolves its own focus changes when it reads them (as `pin_pending_input` already does for the GUI thread).
2. **Held back only behind events that move the input.** An event for program B waits while another program A has an unread button, key, text or drop event (`moves_input`). Unread pointer moves and wheel turns at A hold up no one.
3. **In order.** The server's queue stays first-in, first-out: the first event that must wait holds back everything behind it, so input is never reordered across programs.
4. **Routed when sent.** The target is looked up without side effects first (`DesktopModel::pointer_target`, `key_target`); a button is routed for real (the held button's owner) only when it is sent.
5. **Read one by one.** An `Ack` marks only the event it names as read. A program's GUI thread acknowledges an event it used itself (a frame drag) at once, possibly before earlier events its program has not read.
6. **Stalls per program.** A program with an event unread for `INPUT_STALL` is marked unresponsive and its unread events stop counting, as before.
   With rule 2, a program that stops reading stalls the others only after a button, key, text or drop went to it, not after a pointer passed over it.

## Consequences

- A program slow to read pointer moves or wheel turns no longer delays input for the others, and a hung program's window under the pointer no longer freezes the session for 5 s.
- A slow program gets the events waiting for it together, so it can take several wheel notches or moves before it repaints.
- Measured on a 59.96-Hz desktop (`ci/measure_smoothness.sh scroll`, release build, wheel every 16 ms):
  16.7-ms frames with one missed refresh in 5.4 s, the same as before this change, as a single fast program was never held up.
  The 25-ms frames ADR-0052's addendum reported were the debug build's speed.
- The scripted `dump` waits until no event is unread by any program, as before.
- **Unverified (Warpine's choices):**
  the split of events into those that move the input and those that do not (a program could activate another program's window on a pointer move; such input is then routed as if it had not); `MAX_IN_FLIGHT` (64).

## Addendum (2026-12-13): a client found stalled holds the others up for a moment only

A click, key, text or drop another client has not read holds every other client's input until it reads it, or until it is marked unresponsive after `INPUT_STALL` (5 s).
A program that kept stopping to read stalled the whole desktop for 5 s at each of its clicks. Now a client once found stalled is remembered as slow:
from then on its unread events hold the others up for `ORDER_HOLD` (1 s, Warpine's choice, unverified) at most, until its slot is another client's.
A client never found stalled keeps the strict order PM requires however long it takes to read (a first try bounding every client's hold to 1 s broke that order under load, the `pm_twoproc_test` input-order check).
