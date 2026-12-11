# ADR-0189: SOM's 64-bit binary interface for WE programs

- **Status:** Proposed (2026-12-11); not built.
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0109's "Still open: SOM's 64-bit interface", ADR-0122 (the SDK's SOM headers), ADR-0072 (class data).

## Context

SOM's binary interface is a set of structures Warpine's kernel builds in a program's memory and the program reads directly:

- method tables (`somMethodTab`);
- class data (`<Class>ClassData`, `<Class>CClassData`);
- the static class information `somBuildClass` takes (`somStaticClassInfo`);
- `somId`s;
- the forms `somApply` / `somVaBuf` give arguments in.

`som.rs`, `som_dispatch.rs` and `som_typecode.rs` lay them all out in 4-byte words. That means about 180 32-bit reads and writes, with strides of `4 * i`:

- `MTAB_HEADER_SIZE` is nine words;
- `PARENT_MTAB_STRUCT_SIZE` is 22;
- the `SCI_*` word indices.

The method entries are the API thunks' addresses.

No public document defines a 64-bit SOM (IBM's SOMobjects 3.0 for AIX 64-bit left no layouts Warpine may use), so WE's is Warpine's own definition (ADR-0004 addendum: an own design where no public source exists). The bus calls' `any` values wait on it (ADR-0166): an `any` is {TypeCode, value pointer}, built from SOM's TypeCodes.

## Decision (proposed)

The 64-bit interface is the 32-bit one carried to LP64, as ADR-0109 carries OS/2's types:

1. **Every pointer, function pointer and pointer-sized field becomes 8 bytes.** That covers `somMethodTab`'s `classObject`, `classInfo` and `className`, its entries, `somParentMtabStruct`'s words that are pointers, `<Class>ClassData`'s `classObject` and its method tokens, `CClassData`'s `parentMtab`, the `somDispatch*` procedures, and `somStaticClassInfo`'s table pointers (`SCI_PARENTS`, `SCI_CDS` …). 32-bit integers (`instanceSize`, counts, `layoutVersion`) stay 4 bytes and are naturally aligned. Each structure's 64-bit offsets are tabulated beside the 32-bit ones, as `we_exec.rs`'s layouts are, and held to the SDK's headers under `__x86_64__` by a GCC layout test.
2. **The kernel takes the width from the calling process** (`is_we`). `som.rs`'s readers and writers of these structures go through a `SomLayout { word: 4 | 8, offsets }` instead of `4 * i`; the 32-bit layout stays byte for byte what it is.
3. **Calls:** method calls are System V calls, made through the same thunks.
   - `somApply` / `somVaBuf` take the psABI's `va_list`, a structure with `gp_offset`, `fp_offset`, `overflow_arg_area` and `reg_save_area`;
   - `somDispatchD` returns in XMM0;
   - `somDispatchL` returns a 64-bit integer in RAX.
4. **The SDK:** `som.h` / `somapi.h` declare the 64-bit structures under `__x86_64__`. `somidl -s h,ih` writes bindings that compile for both widths, because the structures come from the headers. `$(OS2_LIBWPS)` and `$(OS2_LIBSOMIR)` are also built as WE libraries where they need no 32-bit DLLs. The SOM calls join `WE_CALLS`, and `WrpSomDataExport` serves WE programs.
5. **The bus calls' `any`** (`bus_api.rs`) is then laid out at pointer width too: {TypeCode, value}, strings and sequences with 8-byte pointers.

## Consequences

- WE programs get SOM, and with it the Workplace Shell classes and the bus calls' `any` values.
- **Warpine's own (unverified):** the whole 64-bit layout.
- **The work** (`doc/TODOs.md`):
  - the layout table and its GCC test;
  - `som.rs`, `som_dispatch.rs` and `som_typecode.rs` taking the width;
  - the SDK's headers and `somidl`;
  - the `va_list` forms;
  - the bus's `any`;
  - `samples/c_som_test` and `som_idl_test` built with `--we`.
