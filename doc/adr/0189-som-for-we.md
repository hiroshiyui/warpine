# ADR-0189: SOM's 64-bit binary interface for WE programs

- **Status:** Accepted (2026-12-11, by the maintainer); implemented (2026-12-11).
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0109's "Still open: SOM's 64-bit interface", ADR-0122 (the SDK's SOM headers), ADR-0072 (class data), ADR-0126 (apply stubs), ADR-0128 (TypeCodes), ADR-0166 (the bus's `any`).

## Context

SOM's binary interface is a set of structures Warpine's kernel builds in a program's memory and the program reads directly:

- method tables (`somMethodTab`);
- class data (`<Class>ClassData`, `<Class>CClassData`);
- the static class information `somBuildClass` takes (`somStaticClassInfo`);
- `somId`s;
- the forms `somApply` / `somVaBuf` give arguments in.

`som.rs`, `som_dispatch.rs` and `som_typecode.rs` laid them all out in 4-byte words. That meant about 180 32-bit reads and writes, with strides of `4 * i`:

- `MTAB_HEADER_SIZE` was nine words;
- `PARENT_MTAB_STRUCT_SIZE` was 22;
- the `SCI_*` word indices.

The method entries are the API thunks' addresses.

No public document defines a 64-bit SOM (IBM's SOMobjects 3.0 for AIX 64-bit left no layouts Warpine may use), so WE's is Warpine's own definition (ADR-0004 addendum:
an own design where no public source exists). The bus calls' `any` values waited on it (ADR-0166):
an `any` is {TypeCode, value pointer}, built from SOM's TypeCodes.

## Decision

The 64-bit interface is the 32-bit one carried to LP64, as ADR-0109 carries OS/2's types, and it follows the SDK's headers as GCC and clang compile them under `__x86_64__`.

1. **Every field the headers declare a pointer, `long` or `unsigned long` is a word of the pointer's width**, 8 bytes in a WE program. The SDK declares almost every kernel structure that way, so each is an array of words:
   - `somMethodTab`'s nine header words and its entries;
   - `ClassData` (the class object, then the tokens) and `CClassData`;
   - `somParentMtabStruct` (22 words) and `somMethodTabList`;
   - `somStaticClassInfo` and its tables (`somStaticMethod_t` six words, `somOverrideMethod_t` two, layout 3's `somMethods_t` seven);
   - `somId` (the string's pointer, the string after it);
   - `Environment`, `somInitInfo` / `somInitCtrl`, `somMethodData`, sequences, `somOffsets`, `any`, `somApplyInfo`.

   An instance begins with its method table's word, and instance data is aligned to a word.
   The proposal had kept 32-bit integers at 4 bytes; the headers' `long`s, which IBM's documentation uses for these fields, made one stride the simpler rule.
2. **The kernel takes the width from the process** (`is_we`), through `Loader::som_word` / `set_som_word` and their `_at(base, i)` forms (`som.rs`).
   A WE program's word past 32 bits is a pointer into the high-memory window, lowered to the pool's address (ADR-0187), or else a sign-extended integer, whose low half is kept; a pool address written is raised back.
   The 32-bit layout stays byte for byte what it was.
3. **Calls:** method calls are System V calls through the same thunks.
   - **The calls in `WE_CALLS`:** `gen_api` classifies SOM's calls:
     the kernel's functions (`SOMEXTERN`) and the root classes' methods by their `somTP_<Class>_<method>` types, named as the registry names their thunks (`Wrp<Class>_<method>`).
     It follows `somTD_` aliases and maps the runtime variables' procedures to their thunks (`SOMMalloc`'s `WrpSomMalloc` …).
     Every data pointer is a pointer, since the kernel reads SOM's structures itself, and procedures are code below 4 GB.
     A row also gives its result's kind (`WeResult`): a data pointer is raised, and a signed `long` / `int` sign-extended, so `somGetMethodIndex`'s -1 stays -1.
   - **`somInitMIClass`'s parents' sequence** comes by value.
     In System V it lies on the stack while the integers after it still take registers, so `we_exec.rs` maps it apart (`som_special_args`), as it does the error procedures that take nothing.
   - **`somApply`, `somDispatch` and the `somDispatch*` forms:**
     a WE program passes the psABI's `va_list`, a pointer to `gp_offset`, `fp_offset`, `overflow_arg_area` and `reg_save_area`.
     A WE apply stub gets that `va_list` itself and reads it with `va_arg`; the SDK's `somApplyArgs` / `SOM_APPLY_ARG` make somidl's stubs compile for both widths.
     The kernel reads a root method's arguments from it (`som_dispatch::SysVArgs`).
   - **`somVaBuf`:** its `va_list` has every argument in the overflow area, in 8-byte slots (`widen64`).
   - **`somvalist*Target`** reach the first integer argument, wherever it lies.
   - **`somVprintf`** formats from it, a `long` 64 bits and a `double` from the vector part (`FormatArgs`).
   - **`somDispatchD`** stays the SDK's guest code, so its `double` comes back in XMM0.
4. **The SDK:**
   - `SOMLINK` is empty under `__x86_64__`.
   - `somPrintf`, `somLPrintf` and `TypeCodeNew` are guest code there, over `somVprintf`, `WrpSomVLPrintf` (SOM.3122, Warpine's own ordinal) and `WrpTypeCodeNewV`. A varargs call leaves its arguments in registers the kernel does not read.
   - **TypeCodes** are sized as LP64 lays the C types out: `long`, pointers and strings 8 bytes, an `any` 16, a sequence 24, `double` 8-aligned. A block's parameter words are a pointer's width, so `TypeCode_parameter`'s `any` reads them.
   - **somidl's bindings** compile for both widths unchanged, as their structures come from the headers.
   - **`$(OS2_WE_LIBWPS)` and `$(OS2_WE_LIBSOMIR)`** (`make -C sdk we-wps we-somir`) are the Workplace Shell and Interface Repository classes as x86-64 code. Their DLL forms stay 32-bit.
   - **The other root methods** the kernel implements got their types and macros in `som.h` (`somAllocate`, `somGetVersionNumbers`, `somSupportsMethod` …), for both widths.
5. **The bus calls' `any`** (`bus_api.rs`) is laid out at pointer width too: {TypeCode, value} words, strings and sequences with 8-byte pointers.
   A `long`, 8 bytes in LP64, must fit CDR's 32 bits, and comes back sign-extended (an `unsigned long`, zero-extended).

## Consequences

- WE programs get SOM, and with it the Workplace Shell classes, the Interface Repository and the bus calls' `any` values.
  `samples/c_som_test` (36 checks), `som_idl_test` (68:
  somidl's classes, apply stubs, `somDispatch` / `somApply` / `somVaBuf` / `somDispatchD`, dynamic methods, exceptions), `som_ir_test` (38) and `bus_test` (17) run as WE programs, as do `wps_object_test`'s `save` / `load` modes.
- **Fixed on the way:**
  - the SDK's Workplace Shell classes kept objects in `ULONG` window words and cast `MRESULT`s to integers; they now use `WinSetWindowPtr` / `WinQueryWindowPtr` and `LONGFROMMR`;
  - the Interface Repository read its files' 32-bit words as `unsigned long`; they are now `IrWord`;
  - `c_som_test`'s alignment check set 8, LP64's own alignment of its struct; it now sets 16.
- **Warpine's own (unverified):** the whole 64-bit layout; integers past 32 bits in SOM's words taken as window pointers or signed values; the apply stubs' `va_list` form; `WrpSomVLPrintf` and its ordinal.
- **Left (`doc/TODOs.md`):**
  - WE class libraries as DLLs (WE programs load no DLLs; `SOMLoadModule` finds none) — done, the addendum below;
  - the Workplace Shell's views in a WE program: their containers' records, drag (`DRAGINFO`) and help (`HELPINIT`), which wait on PM's structures with pointers (ADR-0188);
  - `somCheckArgs`, `somConstructClass` and the metrics calls, which the SDK never declared.

## Tests

- **Unit:**
  - `a_we_programs_som_structures_are_words_of_eight_bytes`;
  - `som_words_past_32_bits_are_window_pointers_or_signed`;
  - `a_system_v_va_list_is_read_register_area_first`;
  - `a_we_programs_va_buf_slots_are_eight_bytes`;
  - `sizes_and_alignments_follow_lp64_in_a_we_program`;
  - `som_init_mi_class_takes_its_sequence_from_the_stack`;
  - `a_we_programs_values_have_lp64_layouts` (the bus);
  - gen_api's `som_calls_are_classified_by_their_types`.
- **Integration:** `som_in_we_programs_from_gcc_and_clang` covers `c_som_test`, `som_idl_test`, `som_ir_test`, `wps_object_test save` / `load` and `bus_test`, built with `--we` by GCC and clang.
- **Unchanged for 32-bit programs:** every SOM, Workplace Shell, Interface Repository and bus test, somidl's tests with the stubs' new macro form.

## Addendum (2026-12-16): class DLLs for WE programs

- Since ADR-0198, WE programs load WE DLLs, and `SOMLoadModule`'s default path (`som_module_steps`) loads one like a 32-bit DLL:
  its `_DLL_InitTerm`s, then its `SOMInitModule(major, minor, className)` or `<Class>NewClass(major, minor)`, each called as a System V function by the call chains (ADR-0188).
  Nothing in the kernel needed changing: a `somidl`-built class in a WE DLL registers from its `SOMInitModule` as a 32-bit one does.
- **WE DLLs of the SDK's class libraries**:
  `$(OS2_WE_WPS_DLL)` (`WPSCLS.DLL`, `make -C sdk we-wps-dll`) and `$(OS2_WE_SOMIR_DLL)` (`SOMIR.DLL`, `we-somir-dll`), linked by `lx-link --we --dll --initinstance --terminstance` from the `$(OS2_WE_LIBWPS)` / `$(OS2_WE_LIBSOMIR)` objects with the 32-bit DLLs' export lists (`WPS_EXPORTS`, `SOMIR_EXPORTS`; their class data too, which WE code reaches RIP-relative through the import's fixup).
  The module names are the 32-bit DLLs', so a WE program finds its own beside it or on a LIBPATH directory of WE DLLs (a DLL of the other width is `ERROR_BAD_EXE_FORMAT`, ADR-0198).
- **Tests**:
  `wps_dll_test`'s `make we` builds the program, `WPSMEMO.DLL` (Memo, registered from its `SOMInitModule`) and the WE `WPSCLS.DLL` into `$(BUILD)/we` (8 checks); `som_ir_test`'s `make we` adds `som_ir_dyn_we.exe`, the Interface Repository's classes from the WE `SOMIR.DLL` on the LIBPATH (5 checks); both in `som_in_we_programs_from_gcc_and_clang`.
- **Warpine's own (unverified)**: WE DLLs keeping the 32-bit DLLs' module names (one name for both widths, told apart by format).

## Addendum (2026-12-16): somCheckArgs and somConstructClass (round eight W6)

The SDK declares `somCheckArgs` (`somcdev.h`) and `somConstructClass` with `somClassDataStructure` and `somTD_classInitRoutine` (`somapi.h`), after IBM's OS/2 2.0 Toolkit `SOMCDEV.H`, `SOM.H` and `SOMTYPES.H`, so `classify_som` serves them to WE programs as to 32-bit ones.
The kernel reads `argv`'s entries and `cds->classObject` at the caller's width (`som_word_at`, `som_word`).
`somConstructClass`'s init routine is narrowed as a procedure, and the two classes it gets are given back raised (a chain step's `raised` bits).
The generator's type parser took a function typedef whose parameters hold a `*` (`typedef void F(SOMClass *p)`) for a pointer; it now calls one a pointer only for `(*NAME)(…)`.

The metrics calls (`somSaveMetrics`, `somWriteMetrics`) have no prototype in any public header and stay undeclared (`doc/TODOs.md`).

Tests: `c_som_test` (39 checks at both widths):
`-somw` sets `SOM_WarnLevel`, an unknown flag nothing; the init routine called once with the parent class and the metaclass; a built class left alone.
`gen_api`'s `som_calls_are_classified_by_their_types`.

## Addendum (2026-12-17): the program's pointers in Warpine's calls, round nine W1

A WE program's pointers into its high-memory window (ADR-0187) reach Warpine lowered to the pool's addresses.
SOM handed them on lowered when it called the program's own code:
an object `somRenew` or `somNew` placed in `OBJ_ANY` memory reached its class's initializer, `somUninit`, `somDumpSelfInt` and the rest at its pool address, which is not mapped there, and the chains that end by returning it (`somNew`'s initialization, a class's readiness, `somPrintSelf`) gave the pool address back.

- **Raised arguments:** every SOM call into the program's code marks the arguments that are its pointers (`CallStep::hook_raised`):
  the object or class first; an apply stub's retVal and arguments; a dynamic method's stub's receiver, retVal and `va_list`; an object's `somDispatch`'s receiver, method ID and `va_list`; the class manager's IDs and file names; `SOMFree`'s block; `SOMError`'s file name.
  `we_raise` leaves an address outside the pool as it is, so a Warpine buffer below 4 GB stays as it was.
- **Raised results:** `ChainThen::ReturnRaised` ends a chain with the caller's own pointer, raised for a WE caller (`somNew`'s and `somRenew`'s object, a class made ready, `somPrintSelf`'s receiver).
- **Lowered step results:**
  a WE procedure's 64-bit result is taken as a value below 4 GB as it is, a pointer into the window lowered, anything else its low half (`Loader::we_narrow`), where it was cut to its low half:
  a pointer the program returns (a file name from `somLocateClassFile`, a class from its own `somNew`) is Warpine's to read.
- **Tests:** `calls_into_a_programs_methods_raise_its_object` (`som.rs`), `a_we_chain_gives_its_pointers_back_raised` (`vcpu.rs`); `c_som_test` (41 checks at both widths) puts an object in `OBJ_ANY` memory with `somRenew`.
