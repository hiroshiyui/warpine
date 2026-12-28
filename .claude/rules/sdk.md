---
paths:
  - "sdk/**"
  - "apps/**"
  - "crates/**"
  - "samples/**"
  - "src/bin/**"
  - "src/loader/callback_leave.rs"
---

# The SDK, C++, Rust guests and applications

- **Rust guests:** `crates/` and `samples/rust_*`, outside the workspace, on `nightly-2026-11-15`; edition 2024 everywhere. Build command and linker: developer guide.
- **The C SDK** (ADR-0096–0101): `make -C sdk`; a Makefile includes `sdk/os2.mk`.
  Every declared call is in `targets/os2api.def`; every integer `#define` equals Warpine's constant of that name; structure layouts match Open Watcom's (`tests/sdk_layout`:
  a new shared structure goes into `fields.inc`). Tools: `lx-link`, `os2rc`, `somidl`, `os2msg`, `wap`; the Workplace Shell classes are `sdk/wps/`.
- **C++** (ADR-0103, 0107, 0207): `$(OS2_CXX)`; libc++ by `./vendor/setup_libcxx.sh`. `callback_leave.rs`'s `leave_of` decides how an exception leaves each kind of call; a new chain ending does not compile until it is decided there.
- **Warpine's own applications** (ADR-0148, 0150):
  `apps/` — `textedit`, `wpshell` (the Workplace Shell), `config` (System Setup), `codeinput`, `tableinput`, `pinyin`, `bopomofo` and `japanese` (input method engines, WE DLLs in packages; the last two after `./vendor/setup_chewing.sh`, ADR-0229, and `./vendor/setup_mozc.sh`, ADR-0241), command-line tools.
  `make -C apps [we|install|package]` after `cargo build --bin lx_link --bin os2rc`.
