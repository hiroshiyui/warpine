# libchewing for Warpine's guests

`vendor/setup_chewing.sh` fetches [libchewing](https://codeberg.org/chewing/libchewing) and its dictionary and applies what is here (ADR-0229):

- `libchewing.patch`: no files; the root takes `std` from `crates/std-subset`; two faults mended.
- `Cargo.toml`: its manifest as a library alone.
- `scoped-error.patch`: the same root for the crate of its errors.

The patches are under the licences of what they change: libchewing LGPL-2.1-or-later (`src/editor/keybind.rs`: GPL-3.0-or-later), scoped-error Apache-2.0 WITH LLVM-exception.
