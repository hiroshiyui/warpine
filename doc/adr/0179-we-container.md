# ADR-0179: WE's container: the LX layout carried to 64-bit, as PE32+ carries PE

- **Status:** Accepted (2026-12-10); implemented for the first milestone (addendum 2026-12-10; the rest in `doc/TODOs.md`, "WE")
- **Date:** 2026-12-10
- **Amends:** ADR-0109 (its open question on the container)
- **Sources:**
  - Microsoft's [*PE Format*](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format) specification. It is used for the way PE was carried to 64-bit, as a precedent only; WE is not PE. The points used:
    - PE32+ is told from PE32 by the optional header's magic (`0x10B` / `0x20B`);
    - it "allow[s] for a 64-bit address space while limiting the image size to 2 gigabytes";
    - `ImageBase` and the stack and heap sizes are 8 bytes wide, and `BaseOfData` is dropped;
    - base relocations add `IMAGE_REL_BASED_DIR64` (10), which applies the difference to a 64-bit field;
    - import lookup entries are 64-bit with the ordinal flag in bit 63;
    - the MS-DOS stub prints a message on systems that cannot run the image, while the loader reads the header at the offset stored at `0x3C`.
  - IBM's LX format as Warpine reads it already (`src/lx.rs`, `src/lx/exepack.rs`; ADR-0176's sources) and `lx-link`'s output (ADR-0095).
  - The *System V AMD64 psABI* (ADR-0109): the relocations `R_X86_64_64`, `R_X86_64_32`, `R_X86_64_32S`, `R_X86_64_PC32` and `R_X86_64_PLT32`, and `.eh_frame`.

## Context

WE (Warpine Executable) is Warpine's own 64-bit platform with an OS/2-style API (ADR-0109); it is never called a 64-bit OS/2. Its programs need a container. The candidates were:

- **ELF64 with a Warpine note:** stock linkers produce it, but Warpine would need its own import mechanism inside ELF anyway (OS/2 modules are imported by ordinal).
- **WE's own format:** as `doc/TODOs.md` planned.

Microsoft faced the same question for 64-bit Windows and answered with PE32+:
the same container, told apart by one magic number, with only the fields that must hold a 64-bit value widened. Everything else carried over:
the loader, the linker, imports, resources and the tools around them. Warpine has the same assets for LX:
- a loader with fixups (fuzzed);
- exepack, resources and imports by ordinal and by name;
- `lx-link`, which already turns ELF objects from GCC, clang and Rust into LX files.

The user chose that route, and chose to keep the name WE. "LX64" was considered and declined: LX is IBM's OS/2 format, and the name would read as OS/2's 64-bit format.

## Decision

1. **The LX layout, a new signature.**
   - A WE file is an LX file in layout: its header, object table, object page table, resource, entry, module-name, import and fixup tables are read as LX's (`src/lx.rs`, one parser for both).
   - The signature at the offset stored at `0x3C` is `WE` instead of `LX`, so no OS/2 loader mistakes a WE file for an LX one.
   - The MZ stub's message says the program requires Warpine.
2. **The 32-bit fields stay 32-bit, as PE32+'s RVAs do.**
   - Offsets within objects, object sizes, the entry point (object and offset) and the table offsets keep their widths.
   - So an image is under 4 GB, and with WE's memory below 4 GB (ADR-0180) the objects' base addresses fit their 32-bit fields too.
3. **A WE extension header,** right after the LX header (its offset in the LX header's reserved space, its size in its first field). It carries:
   - the extension's version;
   - the CPU baseline, a psABI microarchitecture level (`x86-64-v1`–`v4`); the loader refuses a program the CPU cannot run (ADR-0109 point 5);
   - a 64-bit preferred image base, and 64-bit stack reserve and commit sizes (PE32+ widened them for later 64-bit spaces; WE does too, though ADR-0180 loads below 4 GB first);
   - the number of the object holding the unwind tables (`.eh_frame`), or 0.
4. **Fixups.**
   - LX's fixup records stay as they are, with one source type added: **a 64-bit offset** (PE32+'s `DIR64`), to an internal target or to an import. It is what `R_X86_64_64` and pointer tables need.
   - RIP-relative references (`R_X86_64_PC32`, `R_X86_64_PLT32`) are LX's 32-bit self-relative fixups, additive where the addend asks, as `lx-link` writes `R_386_PC32` today.
   - `R_X86_64_32` / `32S` are LX's 32-bit offsets, valid because images load below 4 GB.
   - Position-independent code stays refused, as for 32-bit (`-fno-pic -mcmodel=small`).
5. **Imports** stay by module and ordinal or by name. An import fixup to a 64-bit field holds the API thunk's address in 8 bytes; calls reach the thunks RIP-relative, as the thunks lie below 4 GB.
6. **Unwind tables:** `lx-link` puts `.eh_frame` in an object of its own, marked readable only, and names it in the extension header. It is PE32+'s `.pdata` / `.xdata` counterpart; WE's exception handling builds on it (ADR-0109 addendum).
7. **Unchanged from LX:** resources, exepack (ADR-0176), module names, entry tables for DLL exports, the debug companion (`.dbg`).

## Consequences

- One parser and one linker serve LX and WE: `lx-link --we` adds x86-64 relocations and writes the signature and the extension; the loader's fixup code gains one source type.
- A WE file is refused by OS/2 and by Warpine's LX path alike, and recognised at once.
- An image is limited to 4 GB (PE32+'s is 2 GB); programs needing more data allocate it.
- Stock toolchains build WE objects; only the final link is `lx-link`'s, as for 32-bit programs.

**Warpine's own (unverified):**
- the signature `WE`;
- the extension header's place, version and fields;
- the 64-bit source type's number (the next free one after LX's 32-bit self-relative, chosen when implemented);
- `.eh_frame` in an object of its own;
- the 4 GB image limit.

## Addendum (2026-12-10): built

`src/lx/we.rs` (shared with `lx-link` through `#[path]`), `LxFile::parse_we`, `lx_fixup.rs`'s source type 0x09, and `lx-link --we`. What the build settled:

- **The stub:** 0x80 bytes, a DOS program printing "This program requires Warpine." and ending with code 1; so the WE header is at 0x80, where LX's is at 0x40.
- **The extension** lies right after the 0xC4-byte header; the object table follows it.
- **The LX header's CPU and OS types are 0** in a WE file: its CPU level is in the extension, and it is no OS/2 module.
- **The unwind object:**
  `lx-link` still writes `.eh_frame` into the data object, between `__EH_FRAME_BEGIN__` and `__EH_FRAME_END__` as for 32-bit programs, and names no unwind object (0).
  The object of its own comes with WE's exceptions (ADR-0109 addendum). (Done since: the addendum of 2026-12-11 below.)
- **The CPU level** `lx-link` writes is 1 (`x86-64-v1`, GCC's and clang's default).
- **Images below 2 GB in practice:** `R_X86_64_32S` sign-extends, so the program area's 16 MB is well within it.

**Tests:**
- `we.rs`'s `an_extension_reads_back_as_written`, `a_damaged_extension_is_refused` and `only_the_64_bit_source_is_added`;
- `lx.rs`'s `a_we_file_is_read_only_as_one`;
- `lx_loader.rs`'s `a_64_bit_fixup_is_a_we_files`;
- `lx_link.rs`'s `a_we_program_has_its_signature_extension_and_64_bit_fixups` and `objects_must_be_of_the_kind_linked`;
- `main.rs`'s format test;
- the fuzz target `lx_parse` tries `parse_we` too.

**Tests (when implemented):**
- the WE header and extension parsed and refused when malformed (a fuzz target beside `lx_fixup`);
- `lx-link --we`'s relocations;
- `we_hello` built by GCC, clang and Rust.

## Addendum (2026-12-11): the unwind object

Decision 6's unwind object is built:

- **`lx-link --we`** puts the pruned `.eh_frame` (with its zero terminator) in an object of its own, object 4 after the stack (resources move to 5), read-only and not executable, placed between the data object and the stack; the extension's `unwind_object` names it, and `__EH_FRAME_BEGIN__` / `__EH_FRAME_END__` bound it, so the SDK's unwinder finds the tables as for 32-bit programs.
  Its references to the code (PC-relative) and to the LSDAs in the data are fixups, as any other object's.
  A program without unwind tables has no such object (`unwind_object` 0). 32-bit LX programs keep `.eh_frame` in their data object.
- **Warpine** refuses a WE file whose unwind object is writable or executable (`lx.rs`); the loader maps the object read-only and not executable as any object without those flags (ADR-0131), so the tables an unwinder trusts cannot be changed by the program.

Tests: `a_we_programs_unwind_tables_are_an_object_of_their_own` (lx_link), `a_we_unwind_object_is_read_only` (`lx.rs`); every WE sample now carries one.
