# ADR-0145: The SOM Interface Repository

- **Status:** Accepted (addenda 2026-12-02: `somLocateClassFile` reads `dllname`; `SOMIR.DLL`)
- **Date:** 2026-12-02
- **Sources:**
  - IBM's *SOM Programming Guide* and *SOM Programming Reference* (Warp 4 Toolkit, `doc/references/os2toolkit/`, cited only): the Interface Repository Framework, the `SOMIR` environment variable, the `-u` option, `somInterfaceRepository`.
  - IBM's *SOMobjects Programmer's Guide, Volume I*, chapter 9, "The Interface Repository Framework", and *Programmer's Reference, Volume I*, chapter 3, "Interface Repository Framework Classes" (SOMobjects 3.0, `doc/references/somobjects30/`, cited only):
    the eleven classes, their methods, attributes and description structures, and the memory rules.
  - The CORBA 1.1 Interface Repository the Guide names (OMG 91.12.1, chapter 7).
  - The SOM kernel (ADR-0059–0063, 0070–0073), TypeCodes (ADR-0128), `somidl` (ADR-0122), and guest SOM classes in the SDK (ADR-0129).

## Context

`SOMClassMgr`'s `somInterfaceRepository` is always NULL. Programs cannot ask at run time what a class's methods, attributes, parameters and types are. `somidl` has no `ir` emitter.

The Guide and the Reference document:
- the classes, with their methods, attributes and description structures;
- how a program obtains the repository, the `SOMIR` list and which file is updated;
- the memory rules.

They do not document the format of an IR file.

## Decision

1. **The framework classes are guest code**, like the Workplace Shell (ADR-0129).
   - The eleven classes (`Contained`, `Container`, `ModuleDef`, `InterfaceDef`, `AttributeDef`, `OperationDef`, `ParameterDef`, `TypeDef`, `ConstantDef`, `ExceptionDef`, `Repository`) are described in IDL files in `sdk/include/`, bound by `somidl`, and implemented in C in `sdk/somir/`, built into `$(OS2_LIBSOMIR)` (`libsomir.a`).
   - The files keep the Reference's file stems (`containd`, `containr`, `moduledf`, `intfacdf`, `attribdf`, `operatdf`, `paramdef`, `typedef`, `constdef`, `excptdef`, `repostry`) and its parents (`ModuleDef`, `InterfaceDef` and `OperationDef` are both `Contained` and `Container`).
   - The description structures, `Identifier`, `RepositoryId`, `ContextIdentifier`, `somModifier` and `InterfaceName` are declared at file level, so C uses their plain names as the Reference's examples do.
     A description's `mode` field is an `unsigned long` holding the interface's enum value, because the enum is declared inside the interface, after the structure.
   - The `_set_` methods copy what they are given, as the Reference says. Each object frees its own copies when it is freed.
   - A program gets the repository from `RepositoryNew()`, or from `_get_somInterfaceRepository` on `SOMClassMgrObject`.
2. **The IR file is Warpine's own format.**
   - It is a little-endian binary file: a magic, a version, a string table and one record per object.
     A record holds the object's kind, name, RepositoryId, the id of the object that defines it, its modifiers, and its kind's own data:
     TypeCodes in a serialized form, modes, values and lists of ids.
   - `somidl -s ir` writes it, with `-u` as the option the Guide names:
     - The file is the last one in `SOMIR`'s list (`;`-separated), or `som.ir` in the current directory when `SOMIR` is not set.
     - The file is created when it does not exist. Otherwise the records of the definitions just compiled replace those with the same RepositoryIds, and the others stay.
     - The other files in the list are only read.
   - `somidl` reads the format back to update a file, so that reader is fuzzed (ADR-0112).
   - The SDK builds `$(OS2_BUILD)/som.ir` from its own IDL files (the SOM root classes and the framework classes).
3. **The repository at run time.**
   - `Repository` reads the files of `SOMIR` (`DosScanEnv`), left to right, as one logical repository. When two files define the same RepositoryId, the one further right wins.
   - At most 16 files are read, each of at most 16 MB; a file that is not well formed is left out as a whole.
   - The host never parses an IR file. Reading one is guest code in the calling process.
   - Every IR object that a lookup returns (`contents`, `describe_contents`, `lookup_id`, `lookup_name`, `within`) is a new object, which the caller frees with `somFree`. Attributes return pointers into the object.
   - `describe` and the other description methods build their structures as the Reference shows.
     - `Description.name` is the structure's name, for example "AttributeDescription".
     - `value._type` is a `tk_foreign` TypeCode named after the structure, which the repository keeps.
     - TypeCodes are rebuilt through `WrpTypeCodeNewV` (SOM 3121, Warpine's own), which is `TypeCodeNew` with its arguments in an array, so that structs of any number of members can be built at run time.
   - `describe_interface` and an operation's description take their parts from objects that the repository makes and keeps until `release_cache`.
   - `lookup_modifier` reads the stored modifiers. `release_cache` frees what the repository keeps besides the objects it handed out.
   - Errors raise the documented exceptions, or return NULL or an empty sequence where the Reference says so.
4. **`somInterfaceRepository`** returns the value set by `_set_somInterfaceRepository`.
   - If none was set, it returns a new `Repository` (through the class's own `somNew`) once the program has made the class, for example by `RepositoryNew()`.
   - Otherwise it returns NULL, which the Reference documents as "not available".
5. **`somidl`'s C bindings**, two fixes this needed:
   - A sequence of a structure declared later in the same file names the structure by its tag.
   - The usage bindings include the headers of every included file whose interfaces name a `filestem`, not only those of parents, so that file-level types declared there are known.
6. **`somidl`'s IR content** comes from what it already parses:
   modules, interfaces, attributes, operations with their parameters, contexts and `raises`, typedefs, structs, unions, enums, constants, exceptions, and the implementation section's modifiers.
   - RepositoryIds take the form `::Module::Name`. A parameter's id is its operation's id followed by `::name`.
   - Each attribute also gets its `_get_` operation, and its `_set_` operation unless it is read-only, as the Guide describes.
   - The definitions of included files are written too, so a file describes the types it refers to. Redefining an interface drops the members it no longer has.
   - Names that no IDL declares become `tk_foreign` TypeCodes of size 0.
   - Private sections (`__PRIVATE__`) are left out unless `-p` is given, as the Guide says.

## Consequences

- Programs can explore classes at run time, as CORBA's Interface Repository allows. This also prepares later work:
  - `somLocateClassFile` reading the `dllname` modifier;
  - dynamic invocation built from descriptions;
  - the system message bus.
- Unverified (`doc/unverified.md`):
  - the IR file format and its extension;
  - the right-most file winning;
  - fresh objects on every lookup;
  - `somInterfaceRepository` creating a `Repository` only once the class is made;
  - the descriptions' `any` types (`tk_foreign`) and the `unsigned long` modes;
  - the attributes' `_get_` / `_set_` operations and the parameters' ids;
  - included files' definitions written, and `tk_foreign` for undeclared names;
  - the RepositoryId form;
  - which modifiers are stored;
  - what `release_cache` frees;
  - the limits of 16 files and 16 MB per file.
- Programs that only load classes dynamically, without linking `libsomir.a`, get NULL from `somInterfaceRepository`. A `SOMIR.DLL` loaded on demand is left for later.
- IBM's `.ir` files are not read.

## Addendum (2026-12-02): `somLocateClassFile` and the `dllname` modifier

The Reference says that `somLocateClassFile` first looks in the Interface Repository for the class's `dllname` modifier and uses its value as the file name, and otherwise uses the class's name.
`somFindClass` gets the file through `somLocateClassFile`. The kernel now does the same.

- **Which repository.** It uses the one set with `_set_somInterfaceRepository`.
  If none is set and the program has made the `Repository` class, the kernel makes a `Repository` of its own once (through the class's `somNew`), keeps it and never hands it out.
  With neither, nothing changes.
- **The call.** The kernel calls the repository's own `lookup_modifier` method, found by name, as a guest call, with the RepositoryId `::` + the class name and `"dllname"`. A NULL or empty value means none.
- **`somFindClass`** does this when it loads a class that is not registered and no file was given. The value goes to `SOMLoadModule` as the file.

Unverified (`doc/unverified.md`):
- the RepositoryId form for a class;
- the kernel's own repository;
- an empty value taken as none;
- the lookup made only with the default `SOMClassInitFuncName`.

Tests: `locate_class_file_reads_dllname_from_the_repository`; `som_ir_test` (38 checks).

## Addendum (2026-12-02): `SOMIR.DLL`

A program that loads classes dynamically, without linking `libsomir.a`, can now reach the repository too:

- **The DLL.** The SDK links the same objects into `SOMIR.DLL` (`$(OS2_SOMIR_DLL)`, `lx-link --dll`).
  It exports the eleven classes' `NewClass` procedures, so `somFindClass` makes a class through its `<Class>NewClass`. The program puts the DLL on the `LIBPATH`.
- **`somInterfaceRepository`.** When the program has not made the `Repository` class, the kernel loads it with `somFindClsInFile("Repository", "SOMIR")` and makes one. If the load fails, the result is NULL.
- **`dllname`.** Each class's IDL names `dllname = "somir.dll"`, and `som.ir` records it, so `somFindClass` of any of these classes loads it from the DLL.
- **No libsomir.** Such a program calls the classes' methods by name (`somResolveByName`), because the C bindings refer to the classes' data, which a DLL does not export to C programs.

Unverified (`doc/unverified.md`):
- the library's name and exports;
- the `dllname` value;
- loading only when the class is not made.

Tests: `som_ir_dyn` (5 checks) in `som_ir_test`'s integration test.
