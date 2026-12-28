---
paths:
  - "src/input/**"
  - "src/loader/im32.rs"
  - "src/gui/desktop_server/screen_keyboard.rs"
  - "sdk/libc/wrpime.c"
  - "crates/warpine-os2/src/ime*"
  - "apps/codeinput/**"
  - "apps/tableinput/**"
  - "apps/pinyin/**"
  - "apps/bopomofo/**"
  - "apps/japanese/**"
---

# Input methods

- **Input methods** (ADR-0215, `src/input/`; programs' calls, OS2IM, `loader/im32.rs`): what is typed is never logged, and an engine's package may tell nobody.
  The user's list of them is in the user profile, read by the launcher (`input/choice.rs`).
  The on-screen keyboard is the desktop server's (`desktop_server/screen_keyboard.rs`):
  it moves the desktop's picture, so the server has the screen's coordinates and the desktop's (`Panel::pan`, developer guide).
  A change of the messages goes into `input/proto.rs`, `warpine-os2`'s `ime_wire.rs` and `sdk/libc/wrpime.c`.
