# ADR-0156: The desktop server never waits on a client

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

The desktop server (ADR-0052) runs one main thread for the whole session: it composites, routes input and forwards calls between programs.
ADR-0052 treats every client packet as hostile, so a malformed one ends only that client's connection.
The code review of 2026-12-03 found that a client could still stall or exhaust the server without sending anything malformed:

- **Sends blocked.** The main thread sent with blocking writes. A client that stopped reading filled its socket queue, and the next send froze the desktop for every program.
- **Handshakes blocked.** The one acceptor thread read `Hello` with no timeout. A connection that never spoke stopped every later program from connecting, and those programs waited holding the desktop lock.
- **`accept` errors ended accepting.** One `EMFILE` ended the acceptor thread for good.
- **Unbounded queues.** The channel from the readers to the main thread had no limit, and `Report` could add frames to the stack without end.
- **Slots were reused too early.** A slot was freed before its old reader ended, so that reader's `Gone` could remove the new client holding the slot.
- **Compositing had no culling.** The compositor drew every part of every item, so 512 items of 8 full-screen parts stalled the main thread.
- **Captures outlived their client.** A host mouse capture stayed after the client that held it left.

## Decision

The server never blocks on one client, and every per-client queue has a bound.

1. **Sends never wait.** The server sends with `MSG_DONTWAIT` (`Conn::try_send`).
   What the client's queue cannot take waits, in order, in the client's outbox, and the main loop retries it every `OUTBOX_RETRY` (5 ms).
   A client that leaves more than `MAX_OUTBOX_BYTES` (8 MB) unread is disconnected.
   A well-behaved client always reads, because its `desktop-link` thread drains the socket whatever the program does.
2. **Handshakes run on the connection's own thread.** The acceptor only accepts and checks the peer's user.
   Each connection gets a thread that waits at most `HANDSHAKE_TIMEOUT` (5 s, `SO_RCVTIMEO`) for `Hello`, then reads the client's messages.
   At most `MAX_HANDSHAKES` (16) connections can be in their handshake at once; further ones are closed.
3. **`accept` failures are retried.** On `EMFILE`, `ENFILE`, `ENOBUFS`, `ENOMEM` or `ECONNABORTED` the acceptor pauses for `ACCEPT_BACKOFF` (100 ms) and tries again. Only the listener's shutdown ends it.
4. **Incoming messages have credit.** A reader stops reading while `MAX_QUEUED_MESSAGES` (256) of its client's messages wait for the main thread. A flood then backs up in that client's own socket, not in the server's memory.
5. **Slots are freed by their reader.** A slot is freed only after its reader has ended and reported `Gone`. The channel is FIFO, so a client that takes the slot again is always announced after the old one's `Gone`.
6. **The frame stack has a bound.** A client's frames hold at most `MAX_CLIENT_FRAMES` (1024) places in the stack.
7. **Compositing culls.** For each damaged rectangle the pixmap compositor starts at the topmost part that covers the rectangle, drawing no background below it, and skips any part a later part covers entirely.
8. **Leaving ends a capture.** A client that leaves while holding the pointer capture releases the host capture.
9. **Only a visible overlay takes input.** An overlay (a pop-up menu) takes the session's pointer and keys only while one of its parts shows on the desktop (`DesktopModel::set_screen`). An empty or off-screen overlay is ignored.
10. **Pointer hot spots lie in their image.** The server refuses a `Pointer` image whose hot spot is outside it, and clients clamp the hot spot before they send.

## Consequences

- One program can no longer freeze the session's desktop or keep other programs from connecting. A program that stops reading loses its connection, as it would by sending a bad packet.
- Memory per client is bounded: the outbox, 256 queued messages (with their descriptors), 1024 pixmaps (ADR-0052) and 1024 frame places.
- Every connection costs one thread. Handshakes cap only the connections not yet admitted; admitted ones are limited by the handle slots (`MAX_HANDLE_SLOTS`).
- Tests:
  a silent connection timing out, the lowest free slot, a client that stops reading being disconnected without the server waiting, a slow reader getting its messages in order, a reader waiting for credit (`gui::desktop_server`),
  `try_send` and receive timeouts (`desktop::transport`), the frame bound and invisible overlays (`desktop::model`), hot spots (`desktop::proto`), and culling (`compositor::culling_tests`).
- **Warpine's own (unverified):** all the limits above, and disconnecting a client that leaves its messages unread.

## Addendum (2026-12-04, code review)

A second review found ways round the decision; these points complete it.

- **Point 5:** the main thread no longer frees a slot when it handles `Gone`. Freeing it there as well took the slot from a client that had got it from the reader meanwhile, so two programs shared one slot (`client_thread`).
- **Messages per pass:**
  the main loop handles at most `MAX_MESSAGES_PER_PASS` (512) client messages, then runs input, outboxes and compositing; with messages left over, the next pass comes without sleeping.
  Each client's credit (point 4) bounds its share of the channel.
- **Damage:** an update's damaged areas are placed with one walk of the stacking order; past `MAX_PENDING_DAMAGE` (256) areas the whole desktop is redrawn instead.
- **Point 7, culling:**
  a part is checked against the `MAX_COVERS` (16) largest parts in front of it, not against every later part, so the cost is linear in the parts (a client's 4096 thin parts cost 16 million checks per rectangle).
  A part left in is only drawn over.
- **Pixmaps:** the server closes a pixmap's memfd once it is mapped, so a client's pixmaps cost it no descriptors, and maps at most `MAX_CLIENT_PIXMAP_BYTES` (4 GB) of one client's pixmaps.
- **Point 8, capture:** a client releasing a capture it does not hold leaves the host capture as it is.
- Tests: a slot freed once after `Gone` (`gui::desktop_server`), linear culling (`compositor::culling_tests`), a reader keeping no descriptor (`desktop::pixmap`).
