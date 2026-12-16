# ADR-0015: Build Rust guest programs with Warpine's own ELF-to-LX linker

- **Status:** Accepted; `lx-link`'s layout and input handling amended by ADR-0095; the guest crates' bindings generated from the C SDK's headers (addendum 2026-12-11)
- **Date:** 2026-04-01
- **Sources:** commits 0cf6252 (plan), f55deeb (lx-link); `src/bin/lx_link.rs`; `targets/i686-warpine-os2.json`; `crates/warpine-os2*`; `CLAUDE.md` (Rust Guest Toolchain)

## Context

New OS/2 programs, tests and samples are easier to write in Rust than in C, but no Rust toolchain produces LX executables.

## Decision

Rust guest programs are compiled for a custom `i686-warpine-os2` target (`no_std`, `panic=abort`, only `R_386_32` relocations) and linked by `lx-link` (`src/bin/lx_link.rs`), which reads ELF objects and archives, resolves OS/2 imports through `targets/os2api.def` (ADR-0006) and writes an MZ + LX executable. The guest crates `warpine-os2-sys`, `warpine-os2-rt` and `warpine-os2` provide raw bindings, the runtime and safe wrappers; they build with `cargo +nightly` and are not part of the host workspace.

## Consequences

- Guest programs can be written in Rust; `samples/rust_hello` runs end to end.
- `lx-link` and the target spec are maintained by Warpine.
- C guests built with GCC or clang through `lx-link` are planned (`doc/TODOs.md`).

## Addendum 2026-12-11: the bindings generated from the C SDK's headers

**Context.** `warpine-os2-sys` declared about 30 calls by hand, all `Dos*`, `Vio*` and `Kbd*`, against the 963 the C SDK's headers declare and `check-headers` holds to `targets/os2api.def`. Rust programs had no PM, and a second hand-written list would drift from the first.

**Decision.**
1. **Generated, not written.** `cargo run --bin gen_api -- gen-rust-sys` writes `crates/warpine-os2-sys/src/api.rs` from `os2.h`, everything it declares:
   - the calls (801: 714, plus VIO, KBD and MOU's 87 Pascal calls);
   - the types (495 aliases), structures and unions (174), and constants (2,417).

   `check-rust-sys` and a test fail when it is stale.
2. **clang reads the headers**, for each width: `-m32` for LX programs and `-m64` for WE ones.
   - **Declarations** come from its JSON syntax tree (`-ast-dump=json`).
   - **Each structure's layout** comes from `-fdump-record-layouts-complete`. Packing (`#pragma pack`) and alignment are read back from it, and the generated file asserts every size, alignment and field offset at compile time for its width.
   - **The macros' values and types** come from clang evaluating each one as an enumerator, so expressions and casts are exact.

   No new tool or crate: clang already builds the samples, and `serde_json` is already in the tree.
3. **One file for both widths.** An item whose Rust form differs between them is written twice, under `cfg(target_arch)`. C's `long` is spelled as each width's fixed size (32 bits for LX, 64 for WE).
4. **The Pascal calls** (`os2/sub.h`) keep their import as `_os2p_<Name>`, declared reversed: `stdcall` for LX, System V for WE. A wrapper `<Name>` takes the arguments in the documented order, as the C SDK's inline functions do.
5. **What the headers don't give stays by hand.** The sockets of WE programs (TCPIP64) are not in `os2.h`. The safe crate `warpine-os2` gains a `pm` module: anchor block, queue, class, standard window, painting, message loop.
6. **Checks.**
   - `gen_api`'s tests compile the generated file for the host, which lays structures out as WE programs do.
   - `samples/rust_pm_hello`, one source, opens a PM window built for 32-bit and for WE (`rust_pm_hello_runs_as_lx_and_we`). Building it compiles the 32-bit assertions.

**Consequences.**
- Rust programs reach the whole API of `os2.h`, PM included, on both widths. A header change reaches Rust by running the generator.
- The hand-written crate's shapes changed:
  - VIO and KBD calls take the documented order and return `APIRET16`;
  - `PVOID` is `*mut c_void`;
  - `DosExit` returns, as the header declares it.

  `warpine-os2`'s wrappers keep their signatures.
- **Generation needs clang.** The freshness test runs only with the clang major version the file records, since another version may print types otherwise.
- **Warpine's own choices (unverified):**
  - integer constants are `ULONG`, negative ones `LONG`, but `INT_MIN` (a flag word's top bit, as `WS_VISIBLE` is written) is `0x80000000`; a macro that casts to a header type keeps that type;
  - a structure of bitfields is its bits in units of its alignment, with an accessor and a setter per field;
  - a structure with an alignment of its own is `align(N)`, not `packed`, as Rust takes no `packed` beside it; the assertions hold its offsets to C's;
  - `NULL` is left out.

## Addendum (2026-12-17, round eight T3): the headers outside `os2.h`

`gen-rust-sys` writes one file per header unit (`rust_sys::UNITS`): `api.rs` from `os2.h` as before, and `sockets.rs`, `rexx.rs` and `som.rs`, modules of `warpine-os2-sys` that use `api`'s types. A unit is the C that includes its headers and the header files whose declarations and macros it takes; `os2.h`'s names are known to every unit, so its types are spelled, not repeated. `check-rust-sys` and the generator's test check all four. The hand-written TCPIP64 declarations of the crate's root are gone: `warpine_os2::net` calls the generated `sockets` module (TCPIP64's calls under `x86_64`, TCP/IP 4.0's under `x86`). The generator learned two things on the way: unnamed structures and unions inside a record, and `typedef struct { … } X` records, which clang names by the typedef. Safe wrappers over `rexx`, `som` and the 32-bit `sockets` remain open (`doc/TODOs.md`).

## Addendum (2026-12-16, round seven D2): resources, menus and dialogs from Rust

A Rust program's resources are an `os2rc` script compiled by its `build.rs`, which hands the `.res` to `lx-link` as a link argument (`cargo:rustc-link-arg`): `lx-link` binds a positional `.res` as it does for C, and the target specs need no change. `os2rc` is found on PATH (beside `lx-link`) or named by `OS2RC`. The `pm` module gains a standard window with its resources (`create_std_window_from`), a `Menu` (the frame's bar or a loaded menu: item count, texts, check marks, enabling), and dialogs from resources (`dialog_box`, `load_dialog`, `process_dialog`, `dismiss`, `default_dialog`, the items' texts and messages), the same at both widths. `samples/rust_pm_controls` uses them all, its dialog run from its menu by a scripted user.

