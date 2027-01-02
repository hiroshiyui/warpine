# ADR-0165: Warpine Application Packages (`.WAP`)

- **Status:** Accepted (2026-12-05; all eight steps implemented 2026-12-05, see the addenda)
- **Date:** 2026-12-05
- **Amends:** ADR-0150 (applications on drive C), ADR-0092 (`CONFIG.SYS` `LIBPATH`), ADR-0111 / ADR-0124 (the sandbox, now narrowed per application)
- **Sources:**
  own design, modelled on Android's `.apk`, macOS's `.app` and Linux's AppImage; the [ZIP file format](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT) (PKWARE's APPNOTE); [TOML 1.0](https://toml.io/en/v1.0.0); Ed25519 ([RFC 8032](https://www.rfc-editor.org/rfc/rfc8032)); `doc/TODOs.md` ("Self-contained application bundles"; "Per-application permissions")

## Context

An OS/2 application is installed by copying files and editing `CONFIG.SYS`: its DLLs go on the `LIBPATH`, its objects are made by an install script.
Warpine's own applications live in `C:\WARPINE\APPS\<NAME>\<NAME>.EXE` (ADR-0150), and the Workplace Shell gives each a program object at its start.
Nothing ties an application's files together, nothing says what it may touch, and removing one leaves its DLLs and settings behind.

The user chose, on 2026-12-05, a self-contained package format named `.WAP`, the Warpine Application Package, behaving like Android's `.apk`, macOS's `.app` or an AppImage.
They then made eight decisions, each as recommended, from options laid out with their trade-offs; they are below.

## Decision

1. **One file, run in place.** A `.WAP` is a single file in a subset of the ZIP format. Warpine runs it without unpacking:
   its contents are mounted read-only while it runs. Copying, downloading, verifying or deleting an application is one file.
   - **The ZIP subset:**
     - entries stored or deflated;
     - names relative, in `/` form, UTF-8, with no `..`, drive or absolute part;
     - names unique when compared case-insensitively, as OS/2 compares them;
     - no encryption, no multi-disk, no ZIP64.
   - **Bounds:** at most 65,536 entries, 1 GB uncompressed in all, and a compression ratio of at most 1:100 per entry, so a package cannot expand without bound; a name has at most 32 parts, and the folders are at most as many as the entries (addendum 2027-01-02).
   - The reader is a parser of untrusted input, so it gets a fuzz target (ADR-0112).
2. **Where it appears.**
   While a package's program runs, its contents are a read-only folder, `C:\WARPINE\PACKAGES\<ID>\`, through a VFS backend that reads the archive.
   The program sees an ordinary path (`DosQueryModuleName`, its own directory) and no drive letter is taken from the user's mappings.
   Only the processes of that package see the folder.
3. **DLLs: the package first.**
   A DLL the program or its DLLs load is looked for in the package, then among Warpine's built-in modules, then on the system `LIBPATH`.
   A package carries its own DLL versions without editing `CONFIG.SYS`, and two packages' DLLs cannot clash.
4. **The manifest, `WAP.TOML`,** at the package's root, read by a small strict TOML parser (also fuzzed). Unknown keys are refused.
   - **The package's identity:** a unique ID (reverse-DNS, ASCII, at most 64 characters, for example `org.example.notes`), a name, a version, and the program to start.
   - **Its icon:** a Breeze icon name (ADR-0164) or an icon file in the package.
   - **The file types it opens:** by extension and by `.TYPE`.
   - **Its permissions:**
     - the drives and folders it may read or write;
     - whether it may use the network, as a client or also as a server;
     - which devices it may use (sound, serial ports, …).
5. **Permissions are enforced.**
   When a package's program starts, Warpine narrows its Landlock rules (ADR-0111) and its seccomp filter (ADR-0124) to what the manifest grants, on top of the package's folder (read-only) and its data folder (read-write).
   Asking the user when a program reaches for more is a later step (the TODO "Per-application permissions").
6. **Data: a private folder per package,** `C:\WARPINE\DATA\<ID>\`, made at the first start and the program's current directory when it starts.
   Its settings stay apart from other applications'; documents go wherever the user saves them, within its permissions.
7. **Installing.**
   - **Run from anywhere:** a `.WAP` runs when opened from any folder (the Workplace Shell's file type "Warpine Application", or `warpine NAME.WAP` from a host shell), showing its own title and icon.
   - **Install by dropping it in `C:\WARPINE\APPS`:** the Workplace Shell then gives it a program object in Productivity at its start (ADR-0150), with the object ID `<WARPINE_WAP_<ID>>`.
   - **Uninstall by deleting the file:** its program object goes at the next start, as for an uninstalled application today. Its data folder stays until the user removes it.
   - The directory layout of ADR-0150 keeps working beside packages.
8. **Optional signatures.** A package may carry `WAP.SIG`: an Ed25519 public key and a signature over a digest of the package, the sorted list of every other entry's name and SHA-256.
   - **Checked when present:** Warpine checks the signature and shows the key's fingerprint as the signer.
   - **Unsigned packages still run,** marked as unsigned.
   - **Updates keep their key:** once a package of an ID is installed signed, a package of the same ID with another key is refused as its update, as on Android.
9. **The packaging utility, `wap`.** A host program of Warpine's toolchain, beside `lx-link`, `os2rc` and `os2msg` (`cargo build --bin wap`).
   It shares the reader, the manifest parser and the signature code with Warpine itself (through `#[path]`, as `os2msg` shares `msgfile.rs`), so a package it accepts is one Warpine accepts.
   Its commands:
   - **`wap new DIR --id ID --program NAME.EXE`** writes a starting `WAP.TOML` into a directory.
   - **`wap build DIR -o NAME.WAP`** checks the manifest and writes the package.
     It checks that the program and the icon exist, that every DLL the program imports is either in the package or a module Warpine has, and that the bounds hold.
     Entries are written in a fixed order with fixed timestamps, so the same directory always gives the same bytes (reproducible builds).
   - **`wap keygen KEYFILE`** makes an Ed25519 key pair; the private key file is written mode 0600.
   - **`wap sign NAME.WAP --key KEYFILE`** adds or replaces `WAP.SIG`.
   - **`wap verify NAME.WAP`** checks the format, the manifest and the signature, and prints the ID, the version, the permissions asked for and the signer's fingerprint.
   - **`wap list NAME.WAP`** lists the contents.
   - **The SDK** gets `$(OS2_WAP)` in `sdk/os2.mk`, so a program's Makefile can end with a package target; `make -C apps package` builds Warpine's own applications as packages.

## Consequences

- An application is one file to install, copy, verify and remove, with no `CONFIG.SYS` editing, and a program that cannot change its own installed files.
- **Per-application permissions arrive with packages.** Programs outside packages keep today's session-wide sandbox.
- **New parsers:** a ZIP subset reader and a TOML subset parser, each fuzzed.
- **New dependencies, each admitted through `deny.toml`:** a pure-Rust inflater (`miniz_oxide`) and an Ed25519 implementation (`ed25519-dalek`); the ADR's implementation records their versions.
- **Running in place costs** a read through the archive for each file opened; the package is mapped, and small entries can be cached.
- **Steps, in order** (the packaging utility first, so every later step is tested with real packages):
  1. the ZIP reader and the manifest parser, each with its fuzz target, and `wap new`, `wap build`, `wap list` and `wap verify` over them, with `$(OS2_WAP)` in the SDK;
  2. the read-only VFS mount, and `warpine NAME.WAP`;
  3. the DLL search;
  4. the data folder;
  5. the Workplace Shell's file type and its program objects;
  6. permissions enforced;
  7. signatures: `wap keygen` and `wap sign`, and Warpine's check;
  8. Warpine's own applications (the Text Editor, the command-line tools) built as packages by `make -C apps package`.

  Each step comes with its tests and a sample package.
- **Warpine's own (unverified):** everything here. Among the details:
  - the ZIP subset and its bounds;
  - the paths `C:\WARPINE\PACKAGES` and `C:\WARPINE\DATA`;
  - the manifest's keys;
  - the signature's digest;
  - the object ID `<WARPINE_WAP_<ID>>`;
  - the key rule for updates;
  - the `wap` utility's commands and its checks.

## Addendum (2026-12-05): step 1, the reader, the manifest and `wap`

Step 1 is built:
the ZIP subset's reader and writer (`src/wap/zip.rs`), the manifest's parser (`src/wap/manifest.rs`), the imports check (`src/wap/imports.rs`, `check_contents` in `src/wap/mod.rs`), the utility `wap` with `new`, `build`, `list` and `verify` (`src/bin/wap.rs`), `$(OS2_WAP)` in `sdk/os2.mk`, and the sample package `samples/wap_hello`.
Warpine does not run packages yet: that is step 2.

**The details the decision left open:**
- **The ZIP subset in practice:**
  - The end record is the last one whose comment reaches the file's end.
  - The local header of each entry must name it as the central directory does.
  - No entry's local header or data may overlap another's or the central directory. This refuses the overlapping-entry bombs as well as the bounds do.
  - A directory entry (a name ending with `/`) holds nothing.
  - Names may not hold `\`, `:` or a control character, besides the rules of item 1.
  - A ZIP written by streaming (Info-ZIP's `zip -` writes ZIP64 fields) is refused, as ZIP64 is. Archives written from files by Info-ZIP's `zip` are read.
- **Writing:** deterministic. `WAP.TOML` comes first, then the files by their case-folded names. Each is deflated at level 9 when that is smaller, else stored.
  Every entry has the DOS date 1980-01-01 00:00, the UTF-8 flag, and no extra fields or comments.
  Directories get no entries of their own; links and special files are refused.
- **The manifest's schema:**
  - `[package]`: `format` (addendum 2026-12-06), `id`, `name`, `version`, `program`, `description`, and `icon` (a Breeze name) or `icon-file` (a file in the package).
  - `[file-types]`: `extensions`, `types`.
  - `[permissions]`: `read`, `write` (OS/2 drives and folders), `network` (`"none"`, `"client"`, `"server"`), `devices` (`"sound"`, `"serial"`, `"printer"`).
  - **IDs** are lower case: two or more parts, each a letter and then letters, digits, `-` or `_`.
  - **A version** is one to four numbers.
  - **Limits:** a manifest is at most 64 KB, a string at most 1,024 bytes, an array at most 256 strings.
  - **The TOML subset:** tables with bare names, bare keys, basic and literal strings, `true` / `false`, and arrays of strings that may span lines.
    Dotted keys, inline tables, arrays of tables, numbers, dates and multi-line strings are refused, each with its line.
- **The imports check (item 9):**
  - A module an executable imports must be built into Warpine (`BUILTIN_MODULES`, which a test holds to the loader's `module_base`) or be a DLL in the package.
  - A package's DLL is found by its file name **anywhere in the package**, and two DLLs of one module name are refused. Step 3's DLL search follows the same rule.
  - `wap` checks a Breeze icon name against the icon library it embeds (ADR-0164).
- **Signatures:** `wap keygen` and `wap sign` say they come with step 7. `wap build` refuses a `WAP.SIG` in the directory, and `wap verify` reports a package as unsigned, or its signature as present but not checked.
- **Dependencies:**
  - `miniz_oxide` `=0.9.1` (MIT OR Zlib OR Apache-2.0), already in the tree through `png`, does the deflating and inflating. Inflating is bounded by the entry's declared size.
  - CRC-32 is Warpine's own (APPNOTE 4.4.7), so no CRC crate is added.
- **Tests:**
  - 17 unit tests:
    a written package reads back and builds again to the same bytes; the CRC check value; names, duplicates, damaged and cut packages, features outside the subset, bombs and overlapping entries refused; a full manifest read, the template parsed, each mistake refused with its line, limits; LX and NE imports, damaged files; the contents check; icon names; the built-in module list.
  - The integration test `wap_packages_built_by_gcc_and_clang_verify`:
    `samples/wap_hello` built by GCC and clang, run on its own, packed by `make package`, listed, built again to the same bytes, refused without its DLL, and refused with an unknown manifest key.
  - The fuzz targets `wap_zip` (parse, read, write back, read again) and `wap_manifest`, each run for 60 s without a finding.
- **Warpine's own (unverified):** everything in this addendum, besides what APPNOTE and TOML 1.0 define.

## Addendum (2026-12-05): step 2a, a package as a folder

Step 2 is in two parts. Running a package needs Warpine's loader to read modules without a host path:
- the loader reads a program's and each DLL's pages from host files;
- resources are read back from the module's host file;
- help and message files are found by host path;
- `DosExecPgm` starts a child from a host path.

Unpacking a package into a host folder would avoid all of that, but item 1 decided to run packages in place. So step 2a builds the folder, and step 2b, still open, the loading.

- **`PackageBackend`** (`src/loader/vfs_package.rs`) serves a package as a VFS volume:
  - It keeps the package's bytes and the entries the reader checked, and derives the folders from the names.
  - A file is inflated when it is opened, with its size and CRC-32 checked.
  - Listings follow the host backend's wildcard and attribute rules, with `.` and `..` in subfolders. Names compare case-insensitively.
  - Files and folders are read-only and carry `wap`'s date, 1980-01-01. They have no extended attributes.
  - **Changes are refused:**
    creating, writing, replacing, deleting, renaming, copying, setting information or EAs, and the volume label all give `ERROR_WRITE_PROTECT`, as on read-only media.
    Writing through a handle open for reading gives `ERROR_ACCESS_DENIED`, and opening a folder too.
- **`MountedBackend`** wraps a drive's backend and sends paths under a mount point to the package:
  - File and search handles carry their backend's number above bit 48, so the two never mix.
  - A rename or copy into the package is refused, and the mount point itself cannot be removed.
  - Paths inside the package have no host path.
- **`DriveManager::mount_folder(drive, point, backend)`** makes the mount point on the drive first, so the folder above it lists it, and wraps the drive's backend.
- **Tests:** four unit tests: reads, listings, refusals; seeking and handles; a mount beside the drive's own files; the drive manager mounting on drive C.
- **Step 2b, open:**
  reading modules through the VFS (programs, DLLs, resources, help and message files), a child started from a package mounting it too, and `warpine NAME.WAP` mounting the package at `C:\WARPINE\PACKAGES\<ID>` and starting its program.
- **Warpine's own (unverified):** the error codes of the refusals, the read-only attribute and date, and the mount point made on the drive.

## Addendum (2026-12-05): step 2b, running a package, and step 3, the DLL search

`warpine NAME.WAP [arguments]` runs a package in place (item 1):
- **Mounting:**
  Warpine reads the package (at most 1 GB, the reader's bound), checks its manifest and that its program is in it, and mounts it read-only at `C:\WARPINE\PACKAGES\<ID>` (`vfs_package::mount_package`, step 2a's folder).
  A file that is not a package, or one without its manifest or program, ends Warpine before anything runs.
- **Modules without a host path:** the loader names a module's file as a host file or as an OS/2 path that only a drive serves (`lx_loader::ModuleFile`).
  The second is read whole through the drive's backend into memory (at most 64 MB, `DriveManager::read_whole_file`) and parsed and loaded from there:
  the program, its DLLs, DLLs a 16-bit process loads, and `DosLoadModule` by path.
  `DosQueryModuleName` names them by their paths in the package, and the program's command line (`argv[0]`) too.
- **Step 3, the DLL search (item 3):**
  a package's program finds its DLLs in the package first, by file name anywhere in it (step 1's rule), then on BEGINLIBPATH, LIBPATH and ENDLIBPATH.
  Built-in modules are never searched for: the loader takes them before any search, so a package cannot replace one.
- **Help libraries and message files** are read through the drives, so a package carries its own.
- **The process** keeps the package's host file as its name, so a program starting its own name (as a shell does to run a copy of itself) starts the package again. It is confined without a host folder of its own: the package is in memory.
- **Not yet:** a 16-bit (NE) program as a package's program; a child started from inside a package by its path there (`DosExecPgm`, `WinStartApp`:
  the child has to mount the package too); REXX scripts, CMD batch files and other files Warpine reads by host path; package DLLs for the GDB stub, which takes host files.
- **Tests:** two unit tests:
  `mount_package` (manifest, program, DLLs anywhere, whole-file reads with their limit, folders and missing files, packages without a manifest or program refused); a packaged DLL found before LIBPATH's, loaded from the package, named there, with no host file for a debugger.
  `samples/wap_hello` checks, run from its package, its and its DLL's names, `argv[0]`, its manifest read through drive C, and a new file and a delete refused (`ERROR_WRITE_PROTECT`); `wap_packages_built_by_gcc_and_clang_verify` runs it from the package built by GCC and by clang, checks the mount point stays empty on the host, and that a file that is not a package is refused.
- **Warpine's own (unverified):**
  the mount point and its folder made on the host drive; the 64 MB limit for a module read from a package; the package searched before BEGINLIBPATH, built-in modules still first; the process named by the package's file; help and message files now opened through the drive with its sharing rules.

## Addendum (2026-12-05): step 4, the data folder

- **Item 6 built:**
  before a package's program runs, Warpine makes `C:\WARPINE\DATA\<ID>` on drive C with the folders above it, where missing (`vfs_package::enter_data_folder`), and makes it the current drive and directory.
  It replaces what a parent process passed down: the program always starts in its own folder, as item 6 says.
- The folder is an ordinary folder of drive C, read and written as any other. It is kept between starts, and when the package is deleted (item 7).
- A file in the folder's way ends the start with a message, before anything runs.
- Until permissions are enforced (step 6), the program can still reach the rest of the drives as any program can.
- **Tests:** a unit test (the folder made with its parents, the current drive and directory, made again keeping its files, a file in the way refused).
  `samples/wap_hello` checks, run from its package, the current drive and directory and a file written there by a relative name and read back by its full path (11 checks); `wap_packages_built_by_gcc_and_clang_verify` finds the file on the host and starts the package a second time.
- **Warpine's own (unverified):** the folder's path, made at every start where missing, and the current directory set over a parent's.

## Addendum (2026-12-05): a package's programs start one another

Step 2b left a program unable to start another program of its package by its path there, since that path has no host file.
- **The child runs the package again.**
  `DosExecPgm`, `WinStartApp` and `DosQueryAppType` find a program under the process's package folder in the package (`process::ProgramFile::Packaged`).
  The child is started as `warpine <the .WAP>`, and `WARPINE_PACKAGE_PROGRAM` names the program's path in the package.
  The child mounts the package and runs that program instead of the manifest's, after checking that the program is a file in the package; it reports it with the package's spelling.
  Every other child has the variable removed. The program's own name works the same way.
- **Current directory:** a child started this way keeps the current drive and directories it was given, as any `DosExecPgm` child does. Only the package's own start, with no program named, enters the data folder (step 4).
- **Fixed:** since step 2b, a package's process was confined without a host program, so a copy of its program it started could not read the `.WAP`:
  the copy inherits the parent's Landlock rules, and the start failed with "Permission denied".
  The process may now read its package's file, and not the folder around it (`sandbox::Program::Package`).
- **Tests:**
  unit tests for the sandbox rule; for `resolve_program` (a program in the package by full and relative path, its own name, a missing file, the folder, a file outside the package); and for `mount_package` given a program (spelling taken from the package; paths outside or missing refused).
  `samples/wap_hello` gains `BIN/OTHER.EXE`, a copy of itself, and checks its type and starts it and itself by their paths in the package, each child checking its module name and its DLL (14 checks).
- **Warpine's own (unverified):** the environment variable and the child keeping its parent's directories.

## Addendum (2026-12-05): step 5, the Workplace Shell

- **A host call for the guest's shell.**
  The Workplace Shell is guest code and has no ZIP reader, so `WrpQueryPackageInfo(PCSZ pszPackage, PWRPPACKAGEINFO pInfo)` (WARPINE.12, `os2/warpine.h`) gives a package's identity from its manifest.
  It returns the ID, the name in the process codepage, the version, the icon library name and the program's path in the package, each a NUL-terminated string cut to its field.
  It reads the package through its drive, at most 256 MB.
- **The file type "Warpine Application" (item 7):**
  - A data file named `*.WAP` shows the library icon its manifest names. A file without one, or one that is no package, shows the extension's icon, `application-x-executable`.
  - Opening it (its default view, `OPEN_RUNNING`) starts it with `WinStartApp`, which now takes a `.WAP` file with a ZIP signature:
    the child `warpine` runs the package.
    Its program's first argument (`argv[0]`) is then what the caller named, the `.WAP` path, as for any program `WinStartApp` starts (the caller chooses the first string, CP Reference, `DosExecPgm`); a program that must know it runs from its package asks for its module's name (`DosQueryModuleName` of `pib_hmte`, in the package's folder), as `wps_object_test` does (checked 2026-12-06).
  - A `WPProgram` whose program is a package shows the package's icon (a new `wpQueryIcon` override).
- **Installing by dropping it into `C:\WARPINE\APPS`:** at its start `WPSHELL` reads every `*.WAP` there (at most 256).
  It removes the objects `<WARPINE_WAP_<ID>>` of packages no longer there, then makes or updates a program object in Productivity (`<WP_TOOLS>`) for each, titled by the manifest's name and running the package.
  The directory layout of ADR-0150 keeps working beside packages.
- **Not yet:** an icon file in the package (`icon-file`) as the icon; the shell's file types for extensions packages claim (`[file-types]`).
- **Tests:**
  a unit test of `WrpQueryPackageInfo` (each field, the name's codepage and cut, a missing file, a file that is no package, bad pointers); `is_executable` takes a `.WAP` but not another ZIP file.
  `wps_object_test` (339 checks):
  a package's data file and a program object running it show its manifest's 32-pel icon, and a file named like a package that is not one shows the extension's.
  `workplace_shell_process_carries_out_object_calls`:
  a package built by `wap` and dropped into `C:\WARPINE\APPS` gets its program object (`wps_shell_test` checks it and its folder, 16 checks), a file that is no package is skipped, and the object goes once the package is deleted.
  Opening a `.WAP` from a folder is tested only through `WinStartApp`'s check.
- **Warpine's own (unverified):** the call and its structure; the extension and signature tests; the icon cache per package path; the fallback icon; the bound of 256 packages; program objects without a start-up folder.

## Addendum (2026-12-05): step 8, Warpine's applications as packages

- **The Text Editor** has a manifest, `apps/textedit/WAP.TOML`:
  - ID `org.warpine.textedit`, its Breeze icon `accessories-text-editor`;
  - the `TXT` extension and the Plain Text type;
  - read and write on drive C, no network.

  `make -C apps/textedit package` (or `make -C apps package`) puts the program, its help library `TEXTEDIT.HLP` and the manifest into `textedit.wap` with `wap build`, then runs `wap verify`.
  `make install-package` drops it into `C:\WARPINE\APPS\TEXTEDIT.WAP`, where the Workplace Shell gives it a program object (step 5).
  The directory layout of ADR-0150 (`make install`) stays.
- **Its help from inside the package:** the editor names its help library by its own module name (`DosQueryModuleName`), which is now the package's folder, and help libraries are read through the drives.
- **The command-line tools stay plain programs** in `C:\WARPINE\BIN`. CMD.EXE finds programs on the `PATH` by `.EXE` and `.CMD`, and does not start a package by name, so packing them would lose `ping` at the prompt (TODOs).
- **Tests:** `text_editor_built_by_gcc_and_clang_edits_and_saves` packs the editor built by GCC and by clang, lists the package, and runs it: F1 shows the same help panel as the installed program (the `textedit_help` golden picture).
- **Warpine's own (unverified):** the manifest's values, and the tools left out.

## Addendum (2026-12-05): step 6, permissions enforced

- **Files (item 5):** a package's process is confined by Landlock to what its manifest grants, in place of its drives' host directories (`vfs_package::granted_host_paths`):
  - the `write` folders, read and write;
  - the `read` folders, read only (a drive, `D:`, is its root);
  - its data folder, read and write;
  - and what Warpine's own process needs on drive C: `C:\OS2`, read and write (the user and system profiles are saved there by a file renamed into place, and the system DLLs lie there), and `CONFIG.SYS`, read only.

  Grants that name no existing folder are left out. The rest of the session's policy stays: the system's files, the session's runtime and state directories, and the package's own file.
- **Network:** a second seccomp filter on top of the guest role's (`syscall_filter::network_program`).
  With `network = "none"`, `socket` for `AF_INET` and `AF_INET6` fails with `EPERM`, while local `AF_UNIX` sockets (pipes, the desktop) work.
  With `"client"`, `listen` fails. With `"server"`, nothing is added.
  Under `--gdb` the filter is left out, since the debugger's stub binds later, on its own thread.
- **Children keep the limits:** Landlock and seccomp are inherited, so the programs a package starts, its own or others, reach no more than it does.
- **Not yet:**
  - `C:\OS2` is writable to the guest as well, as Landlock cannot tell Warpine's profile writes from the guest's; closing it needs a guest-facing check in the VFS (done: the next addendum).
  - Devices (`sound`, `serial`, `printer`) are not enforced.
  - A package's process cannot start the Workplace Shell on demand: the shell would keep its limits.
  - Asking the user for more stays the TODO "Per-application permissions".
- **Tests:**
  - Unit tests: grants as host paths (write, read, a drive, the data folder, Warpine's own, missing ones left out); the network filters (none:
    Internet sockets refused, local ones and `listen` kept; client: `listen` refused; another ABI killed).
  - `samples/wap_hello` with `package enforced` reads drive C (granted), cannot write `C:\OUTSIDE.TXT` and cannot open an Internet socket (17 checks). The two refusals fail with `WARPINE_SANDBOX=off`, so they test the enforcement.
  - `wap_packages_built_by_gcc_and_clang_verify` runs it so when `--sandbox-check` shows Landlock confining, with the runtime and state directories apart from drive C.
- **Warpine's own (unverified):** everything in this addendum.

## Addendum (2026-12-05): a 16-bit program as a package's program

Step 2b ran only 32-bit programs from a package.
`warpine NAME.WAP` now tells the program's format from its first bytes (the signature at the MZ header's `e_lfanew`) and runs an NE program as well.
`Loader::load_ne` reads it through its `ModuleFile`, like the LX loader; its NE DLLs come from the package by the same search (step 3).
A 16-bit program in a package has no debugger (`--gdb` takes 32-bit programs) and no execute protection, as outside packages.

- **Tests:**
  a unit test of the format check (NE, LX, LE, other signatures, a header past the file's end); `a_16_bit_program_loads_its_own_dlls` packs `ne_dll_test` with its three NE DLLs in a folder `DLL` and runs it from the package (43 checks).
- **Changed:** a host program's format is now read from its first megabyte; a new header beyond that is refused.

## Addendum (2026-12-05): step 7, signatures

Item 8 built, with Warpine's own format (`src/wap/sig.rs`, shared by `wap` and Warpine):
- **The digest:** the entries other than `WAP.SIG`, folders left out, sorted by name bytewise.
  For each entry it takes the name's length (`u32`, little-endian), the name, and the SHA-256 of its contents ([FIPS 180-4](https://csrc.nist.gov/pubs/fips/180-4/upd1/final)); the SHA-256 of all that is the digest.
  A changed, added, removed or renamed entry changes it, and the entries' order does not.
- **The signature:**
  Ed25519 ([RFC 8032](https://www.rfc-editor.org/rfc/rfc8032), `ed25519-dalek` 3.0.0) over the domain string `Warpine Application Package, signature 1\0` followed by the digest.
  `WAP.SIG` is 104 bytes: `WAPSIG1\0`, the public key, the signature.
- **Keys:**
  `wap keygen KEYFILE` writes a seed from `/dev/urandom` as text (`WARPINE WAP KEY 1` and 64 hexadecimal digits), mode 0600, never over an existing file.
  A key's fingerprint is the first 8 bytes of its SHA-256, as four groups of four hexadecimal digits.
- **`wap sign NAME.WAP --key KEYFILE`** checks the package as `verify` does, then writes it again with `WAP.SIG` last (replacing one it had), through a temporary file renamed into place.
  **`wap verify`** checks the signature and prints `valid, signed by <fingerprint>`, or `unsigned`, and fails on a signature that does not hold.
- **Warpine:**
  - It checks a package's signature before mounting it and refuses one that does not hold. Unsigned packages run.
  - It logs the signer.
  - **Updates keep their key:**
    Warpine records the key each ID was first signed with, in a file per ID in `$XDG_STATE_HOME/warpine/package-keys`, outside every drive (moved to `$XDG_STATE_HOME/warpine-package-keys` by the addendum of 2026-12-06, outside the crash directory).
    A later package of that ID signed by another key, or unsigned, is refused, as on Android.
- **New dependencies,** pinned exactly and admitted by `cargo deny`:
  `ed25519-dalek` 3.0.0 (BSD-3-Clause; without its default `fast` tables; 3.0, as 2.2's `curve25519-dalek` 4.1.3 has RUSTSEC-2026-0620) and `sha2` 0.11.3 (MIT or Apache-2.0).
  `WAP.SIG` is a fixed 104-byte record checked by length and magic, so it gets no fuzz target of its own; the archive around it is fuzzed (`wap_zip`).
- **Not yet:** the signer's fingerprint shown to the user (the Workplace Shell, a start dialog); keys revoked or rotated.
- **Tests:**
  - Unit tests:
    signatures hold over every entry (changed, added, renamed and removed entries, another key, a flipped bit and a short `WAP.SIG` refused; order and `WAP.SIG` itself outside the digest); key files and fingerprints; the key rule;
    a signed package mounting with its key and a tampered one refused; the record per ID (first key kept, another key or no signature refused, another ID free, IDs only as file names, a damaged record).
  - `wap_packages_built_by_gcc_and_clang_verify`: keygen (mode 0600, never over a key), sign and verify a copy of the sample package, which runs; the same package signed by another key, and the unsigned one, are then refused.
- **Warpine's own (unverified):** everything here except Ed25519 and SHA-256 themselves.

## Addendum (2026-12-06): `C:\OS2` kept from a package's guest

Step 6 left `C:\OS2` writable to a package's program: Landlock must allow it, because Warpine saves the user and system profiles there.
A program could therefore plant a DLL in `C:\OS2\DLL` or replace a profile, and a later process outside the package would use it.
The check now sits in the VFS, where Warpine can tell the guest's calls from its own.
- **`DriveManager::protect_from_guest(path)`** keeps a folder from the guest.
  It makes the folder where missing, so the guest cannot make it first under another case.
  From then on, the guest-facing calls refuse every change in or under the folder with `ERROR_ACCESS_DENIED`, whatever drive, case or `..` reaches it.
  The folder and the target are compared as canonical host paths, without regard to ASCII case. The calls held are:
  - `open_file` for writing, replacing, or creating a new file;
  - `create_dir`, `delete_dir`, `delete_file`;
  - `rename_file` at either end, and `copy_file` into it;
  - `set_path_info` and `set_file_info`;
  - the EAs that `DosSetPathInfo` / `DosSetFileInfo` and REXX's `SysPutEA` set;
  - CMD.EXE's redirections and `COPY a+b` joins, which write through host paths.
- **Reading is unchanged:** the system DLLs and profiles still read.
- **Warpine's own writes go on:** they call the drive's backend directly (`profile::save`), not the guest-facing calls.
  A profile the program names itself (`PrfOpenProfile`, `PrfReset`'s user profile) is the program's file, so it may not be made or written there.
  Writes through the user and system profiles stay Warpine's.
- **Children:** `warpine NAME.WAP` keeps `C:\OS2` from its guest (`vfs_package::SYSTEM_FOLDER`).
  Every process it starts, inside the package or not, gets the folders in `WARPINE_GUEST_READ_ONLY` (`inherit::GUEST_READ_ONLY_ENV`, `;`-separated OS/2 paths) and keeps them before any guest code runs, as it keeps the Landlock rules.
  A process that cannot keep them ends.
- **Tests:**
  - Unit tests:
    every kind of change refused, reads and Warpine's own writes kept, another drive on the same folder, another case and `..`, a sibling with a longer name free, a missing folder made; profiles (a new one refused in `C:\OS2`, an old one there read but not written, the user and system profiles written, one elsewhere written).
  - `samples/wap_hello` in package mode, in `wap_packages_built_by_gcc_and_clang_verify` (21 checks; 24 where Landlock confines):
    `C:\OS2` lists but refuses a new file and a new folder; CMD.EXE's redirection writes in the data folder but not in `C:\OS2`; `C:\TOOLS\WAP_HELLO.EXE`, a program outside the package that the test puts on drive C, run as `write PATH`, writes in the data folder but gets `ERROR_ACCESS_DENIED` in `C:\OS2`.
    That last check fails when the variable is not passed on, so it tests the inheritance. The test also checks that nothing was made there on the host.
- **Warpine's own (unverified):** the error code; the calls held; profiles named by the program held, Warpine's own not; the variable and its format.

## Addendum (2026-12-06): CMD.EXE starts a package by name

Step 8 left the command-line tools as plain programs, because CMD.EXE found only `.EXE` and `.CMD` files.
Its search now tries `NAME.WAP` after `NAME.EXE` and `NAME.CMD`, in each directory it searches: the current directory, then each directory of `PATH`.
It starts the package as it starts a program, as `warpine NAME.WAP args`, in a child process.
The package enters its data folder there, and its own limits apply. `DETACH` and `START` use the same search.
A tool can now ship as a package and be installed on `PATH` (`C:\WARPINE\BIN`). Warpine's own tools stay plain programs for now.
- **Tests:**
  `programs_are_found_in_the_current_directory_then_along_path` also checks a package along `PATH`, a program and a script before a package of the same name, and a package named with its extension; `wap_packages_built_by_gcc_and_clang_verify` puts `wap_hello.wap` into `C:\WARPINE\BIN` and runs `CMD.EXE /C "wap_hello package"`, which passes all its checks.
- **Warpine's own (unverified):** `.WAP` after `.EXE` and `.CMD`.

## Addendum (2026-12-06): a package's file types in the Workplace Shell

`WRPPACKAGEINFO` (WARPINE.12, not yet released, so its layout could still grow) gains `szAssocType` and `szAssocFilter` (256 bytes each):
the manifest's `[file-types]` `types`, and a `*.EXT` filter for each of its `extensions`, joined by commas in the process codepage.
`WPSHELL` puts them into the setup string of the package's program object as `ASSOCTYPE` / `ASSOCFILTER`, the keys `WPProgram` already keeps and that `WPDataFile` already searches, so a package's data files open with its program and list it in their Open menu.
Unverified (Warpine's own):
only whole items that fit are kept, and an item holding `,` or `;` (the list and setup-string separators) is left out rather than escaped.
Tested by `wrp_query_package_info_reads_the_manifest`, `association_lists_keep_whole_items` and `workplace_shell_process_carries_out_object_calls` (the object's associations in `OS2.INI`); opening a data file through them is tested only for ordinary program objects.

## Addendum (2026-12-06): the format's number, and a whitelist per format

Until now nothing in a package said which version of this format it follows, so a Warpine could not tell a package written for a later format from a broken one, and the format could not grow without every older Warpine misreporting the new packages.

- **`format`** in `[package]`: a decimal number as a string (the TOML subset has no numbers), `"1"` for the format this record describes.
  It numbers the manifest's schema, its limits and the ZIP subset together; `WAP.SIG` keeps its own magic (`WAPSIG1`).
  Packages built before the key existed (Warpine 0.0.28) have none and are format 1. `wap new` writes `format = "1"`, and `wap verify` / `wap list` show it.
- **Read first:**
  `format` is checked before any other table or key, so a later format is refused as "needs a newer Warpine (this one reads formats up to 1)", with its line.
  A later format may add tables, keys and values, but keeps the TOML subset and `format`'s place in `[package]`, so every Warpine can read the number.
- **A whitelist per format** (for security):
  each format has its own list of tables and keys (`SCHEMAS` in `src/wap/manifest.rs`), and a manifest may use only what its own format names.
  A key that a later format brings is refused in a manifest that claims an earlier format ("unknown key … in format 1"), and the package does not mount, so its program never runs (`mount_package`, `WrpQueryPackageInfo`'s `ERROR_BAD_FORMAT`, `wap build` / `verify`).
  A package therefore cannot slip a newer permission past a reader that would apply an older format's rules, and a reader never guesses what an unknown key means.
  A new format adds its own list, naming every table and key it allows.
- **Unverified (Warpine's own):** the key's name and place, the string form, a missing key meaning format 1, and refusing rather than ignoring what a format does not name.
- **Tests:**
  `the_format_is_read_first` (absent, `"1"`, a later format refused before its unknown keys, malformed values with their line, format 1's whitelist), `the_template_is_a_manifest` (the template writes the format) and `a_package_mounts_for_its_program` (a later format and a key outside format 1 refuse to mount);
  `wps_object_test` opens `PKG.WAP` from the Workplace Shell (`wpOpen`, as a folder view does) and its program runs in its data folder, while `NEWER.WAP`, of format 2 and written by hand as `wap build` refuses it, runs nothing (`wps_object_classes_built_by_gcc_and_clang_run`).

## Addendum (2026-12-06): Warpine's own pipes closed to a package

The code review before 0.0.29 found that a package could leave its confinement through the Workplace Shell:
`WPSHELL` serves `\PIPE\WARPINE\WPS` to every process of the session, runs outside any package's limits, and carries out what it is asked (create and open a `WPProgram`, starting any program; destroy, move or copy file objects).
A package's process reached it, because the session's pipes are sockets in the runtime directory, which stays writable, and `network = "none"` only refuses Internet sockets.

- **Closed:**
  a package's process, and every process it starts (told by `WARPINE_GUEST_READ_ONLY`, `inherit::guest_read_only`), refuses every pipe named `\PIPE\WARPINE\…`, to be served (`DosCreateNPipe`) or opened (`DosOpen`, `DosCallNPipe`, `DosWaitNPipe`, Warpine's own shell calls) with `ERROR_ACCESS_DENIED` (`NamedPipes::close_warpine_pipes`).
  Its object calls (`WinCreateObject`, `WinOpenObject` …) are then carried out in its own process, as when no shell runs (ADR-0130), within its own limits, and it never starts the shell on demand.
- **Also from the review:**
  a path with `..` or `.` is resolved before it is routed to a mount, so `C:\WARPINE\PACKAGES\X\..\<ID>` reaches the package, never the host folder behind its mount point;
  mounts are matched part by part, so a folding that changes a part's length cannot shift the rest; `read_whole_file` refuses a file larger than its limit by its stated size before opening it (a package's entry is inflated whole when opened);
  `WPSHELL` leaves out a `.WAP` whose name holds `;`, `,` or `>`, which would add setup-string keys of its own; a key file's line that is not ASCII is refused, not a panic.
- **Then closed too (same day):**
  - **`C:\WARPINE` kept from a package's guest** whatever its grants, as `C:\OS2` is (`vfs_package::kept_from_package`), but for its own data folder (`DriveManager::allow_guest`; `+` marks such a folder in `WARPINE_GUEST_READ_ONLY`):
    a write grant of `C:\` (the Text Editor's) no longer reaches the shell's and the tools' programs or other packages' data.
    Reading another package's data folder under a read grant of `C:\` is still possible (`doc/TODOs.md`).
  - **Profiles:**
    a package's user profile is its own, `C:\WARPINE\DATA\<ID>\OS2.INI` (`ProfileTable::confine`), so its settings and the objects it makes stay there;
    Warpine's profiles in `C:\OS2` are read only to it and to every process it starts (the session's objects, and the classes the unconfined shell loads, are in them);
    `PrfReset` is refused (`PMERR_OPENING_INI_FILE`), so it cannot choose the session's user profile, and it does not follow the session's choice.
  - **The pinned keys** moved out of the crash directory to `$XDG_STATE_HOME/warpine-package-keys`:
    read only to a package's process and what it starts, read and write to other processes, which record the key of a package they start for the first time.
  - **`WrpQueryPackageInfo`** refuses a program path that `szProgram` cannot hold whole with `ERROR_FILENAME_EXCED_RANGE`, instead of cutting it.
- **Unverified (Warpine's own):** each of these choices: the folders kept, the package's own user profile and its place, `PrfReset`'s error, the keys' directory, the error for a long program path.
- **Unverified (Warpine's own):** the reserved prefix `\PIPE\WARPINE\` and `ERROR_ACCESS_DENIED` for it.
- **Tests:**
  `warpine_pipes_close_to_packages`, `a_folder_left_to_the_guest_inside_a_kept_one_changes`, `a_package_keeps_its_own_user_profile`, `query_profile_and_reset_name_the_user_profile` (`PrfReset` refused),
  `a_package_reads_only_its_file` (the keys' access), `wrp_query_package_info_reads_the_manifest` (a long program path), `a_mounted_package_sits_in_the_drive` (`..` paths), `key_files_and_fingerprints` (a non-ASCII line),
  `workplace_shell_process_carries_out_object_calls` (a package whose name holds `;` left out).

## Addendum (2026-12-06): a package's messages kept from other programs

The second review of the confinement fixes found that a package could still drive the unconfined Workplace Shell without its pipe:
`WPSHELL` read the request to carry out from `WM_WPS_REQUEST`'s `mp1`, and any program may post to another program's windows (a request built in shared memory given to the shell would do); a folder view's drop or command would do as much.

- **Messages:**
  a package's process, and every process it starts, sends, posts and broadcasts to no window of another program (`DesktopLink::confine`, `call_allowed_when_confined`:
  `WinSendMsg` / `WinPostMsg` / `WinBroadcastMsg` there fail as for a window that is gone). Queries, positions, the switch list and atoms stay open.
  So drag and drop and DDE with other programs do not work from a package; within its own windows everything does.
- **`WPSHELL`** never reads `WM_WPS_REQUEST`'s parameters: it carries out only the request its pipe thread left, once, so a message another program posts carries out nothing of its own.
- **A package started by another package** keeps its own data folder writable, not its starter's:
  the folders kept from the guest are merged, and a writable folder named by the new package replaces the inherited one (`inherit::merge_guest_folders`, `DriveManager::forget_guest_writable`).
- **The pinned keys:**
  a package whose write grants reach Warpine's state directory (a drive of `$HOME`, writable) is not run (`grants_reach_keys`), and no package runs without a state directory (`XDG_STATE_HOME` or `HOME`), where the keys would otherwise land in the current directory.
- **Left as is:** a program a package starts that is not one of its own gets no user profile of its own (it reads the session's, writes none); a path with no host folder is let through by the guard, as its backend refuses the change anyway.
- **Unverified (Warpine's own):** which calls count as messages, and failing them silently as for a window that is gone.
- **Tests:** `a_confined_link_sends_no_messages_to_other_programs`, `kept_folders_merge_and_a_package_brings_its_own_data_folder`, `grants_reaching_the_keys_are_found`.

## Addendum (2026-12-06): other packages' data hidden from a package

A read grant of `C:\` let a package read other packages' data folders.
Now `C:\WARPINE\DATA` is hidden from a package's guest but for its own folder (`DriveManager::hide_from_guest`; `!` marks such a folder in `WARPINE_GUEST_READ_ONLY`, so the processes it starts keep it too):
every path below it is refused with `ERROR_ACCESS_DENIED` when resolved (`resolve_path`), to read, list or change, whatever the spelling (another case, `..`, a relative path); `C:\WARPINE\DATA` itself still resolves.
Warpine's own set-up of the folders resolves without the check (`resolve_path_unchecked`). Unverified (Warpine's own):
hiding by refusing, not by leaving the folders out of listings. Tests:
`a_hidden_folder_reads_only_what_is_left_to_the_guest`; `wap_hello` in its package checks (another package's file refused).

## Addendum (2026-12-06): DDE from a package, and its drags kept from other programs

Blocking every message left DDE between a package and other programs broken, and missed drags:
`DM_DRAGOVER` / `DM_DROP` to another program's window travel as their own call (`WinCall::Drag`, ADR-0057), not as a send, so a package's drag still reached the unconfined Workplace Shell.
A folder view takes a dropped `DRM_OS2FILE` item by the container and file names in its `DRAGITEM`, which the source writes, and copies or moves that file with its own rights:
a package could have moved a file it cannot reach (another package's data, `C:\WARPINE`) into a folder it reads.

- **DDE passes:**
  `WM_DDE_FIRST`..`WM_DDE_LAST` (0x00A0–0x00AF) sent, posted or broadcast from a package's processes reach other programs' windows again (`call_allowed_when_confined`).
  A program takes part in a DDE conversation only by choice, answering `WM_DDE_INITIATE`, as it would open a pipe a package may also reach, and its data travels in shared memory given to it.
- **Drags do not:**
  a `Drag` call from a package's processes to another program fails, so that program counts as `DOR_NEVERDROP` and the pointer shows no drop there.
  Checking the dropped names in the source would not hold: the `DRAGINFO` and its string handles stay writable to the package while the target reads them.
  Drags within the package's own windows, and drags from other programs onto the package's windows, still work (the package's `DM_RENDER` back to an unconfined source is a send, and refused:
  such a source must offer the data some other way).
- **Window text:** `WinSetWindowText` on another program's window is refused too (it would put text of the package's choosing into an unconfined program's fields).
- **Every call:** the check covers notifications as well as waited calls (`DesktopLink::notify`).
- **Unverified (Warpine's own):** which messages pass (the DDE range) and that a refused drag counts as `DOR_NEVERDROP`.
- **Still open:** drags from a package to other programs, which need the target to read a copy the package can no longer change.
- **Tests:**
  `a_confined_link_sends_no_messages_to_other_programs`; `wap_hello` in its package starts `C:\TOOLS\WAP_HELLO.EXE listen` (a frame on the task list, subclassed), finds it in the switch list, and checks that a `WM_USER` post is refused, a `WM_DDE_TERMINATE` post arrives, and the listener saw only that.

## Addendum (2026-12-06): a package's own icon file, and its signer shown

A manifest could name an icon file (`icon-file`), but the Workplace Shell showed only library icons; and a package's signer was shown only in the log and by `wap verify`.

- **`WrpLoadPackageIcon(pszPackage, cx)`** (WARPINE.13):
  a new pointer holding the package's icon, the library icon its manifest names or its icon file read from the package (an OS/2 icon or pointer file, decoded as an `RT_POINTER` resource:
  the entry of the display's pointer size; at most 1 MB).
  `wrp_wps_package_icon` uses it, so a `.WAP` data file and a program object running it show the package's own icon.
- **`WrpQueryPackageSigner(pszPackage, pszFingerprint, cb)`** (WARPINE.14):
  the signing key's fingerprint as `wap verify` shows it, empty for an unsigned package, `ERROR_BAD_FORMAT` for a signature that does not hold.
  A new call, not a field of `WRPPACKAGEINFO`, so programs built with the earlier structure keep working.
- **The Package page:** a `.WAP`'s Settings notebook gets a Package page above the File pages (`WRP_PAGE_PACKAGE`, `wpfs_wpAddSettingsPages`):
  its ID, version and program, and "Signed by:" with the fingerprint, "nobody (not signed)", or that the signature does not hold.
  Read only; its help panel is `WPHELP.HLP`'s 260.
- **Unverified (Warpine's own):** both calls, their errors and the 1 MB bound; an icon file's entry chosen at the pointer size whatever `cx` asks; the page, its place and wording.
- **Tests:** `package_icons_and_signers_are_read_from_the_package`; `wps_object_test` (a package with an icon file shows it; a signed `PKG.WAP`'s Package page shows its ID, program and a fingerprint).

## Addendum (2026-12-06): a package's devices

A manifest's `devices` (`sound`, `serial`, `printer`) were accepted but not enforced.

- **`sound`:** a package without it, and every process it starts (`WARPINE_NO_SOUND`, passed on as `WARPINE_GUEST_READ_ONLY` is), plays nothing:
  its audio service is refused (`AudioService::refuse`), as if no backend were attached.
  `DosBeep` and `WinAlarm` return at once without a tone, and `mciPlay` fails with `MCIERR_CANNOT_LOAD_DRIVER`, as they do without audio.
  The check is in Warpine, not the sandbox: the SDL audio backend still opens.
- **`serial`, `printer`:**
  Warpine has no serial ports (`DosOpen` of `COMx` is refused) and no printers (the spooler lists none), so these grants unlock nothing yet; when either arrives, it is to be given only to a package that holds the grant.
- **Unverified (Warpine's own):** sound refused as no audio rather than with an error of its own; `DosBeep` and `WinAlarm` counted as sound.
- **Tests:** `a_refused_service_plays_nothing`; `a_package_without_the_sound_grant_plays_nothing` packs `pm_audio_test` with and without the grant.

## Addendum (2026-12-06): scripts and input in a package

A package's folder has no host path, so what CMD.EXE and REXX read by host path failed there: a `.CMD` script or REXX routine shipped in a package was not found, and `< file` from it not read.

- **Read through the drives** (`DriveManager::is_file_path`, `read_whole_file`, with the limits as before):
  CMD.EXE's scripts (`run_script` takes the script's OS/2 path; `find_program_with_name` finds a `.CMD` its drive alone reaches, with an empty host path), its REXX scripts' external routines, `RexxStart` of a script by file name and REXX's external routines, and `<` input.
  A missing `<` file now reads "File not found" whatever is missing.
- **Still by host path:** `TYPE` and `COPY` (they read in pieces or copy host files), programs CMD.EXE starts from a package's folder by path (`DosExecPgm` starts them, CMD.EXE does not yet), and the GDB stub's DLL symbol files.
- **Tests:** `scripts_and_input_in_a_package_read_through_the_drive` (a batch file, a REXX script with a routine of its own and `<` input in a mounted package, with no host path).

## Addendum (2026-12-06): a package's network under a debugger

`warpine --gdb PORT NAME.WAP` skipped the package's network filter, because the GDB stub bound its socket later on its own thread, which the filter would refuse.
Now the stub's socket is bound first (`gdb_stub::bind_gdb_port`, before `sandbox::filter_network`) and handed to the stub's thread (`launch_gdb_stub` takes the listener), so the filter applies while debugging too:
accepting the debugger's connection needs neither `socket` nor `listen`.
A port that cannot be bound now runs the program without a debugger, with a warning, instead of a stub that never listens. Test:
`wap_packages_built_by_gcc_and_clang_verify` runs `wap_hello` from its package under `--gdb`, speaking raw RSP, and its "no network" check holds (seen to fail with the filter skipped).

## Addendum (2026-12-06): code review of the whole tree

A review of the whole tree found ways around the package's limits that the earlier addenda left, and limits missing elsewhere.

- **A package started by another** (`vfs_package::may_start_from`):
  a package's process could write an unsigned `.WAP` carrying another package's ID and start it; the new process replaced its starter's writable data folder with that package's and so read and changed its data and profile.
  Now a package started from a confined process (the starter's data folder in the inherited `WARPINE_GUEST_READ_ONLY`, `starter_package`) runs only as the starter's own ID, or signed by the key Warpine already holds for its ID (recorded before this start; `keep_package_key` returns whether it was, and checks and records under a lock on the keys folder).
  An unsigned package, or one whose key is new, is started by the user, not by another package.
- **DDE's shared memory:**
  `WinDefWindowProc` let go of any shared block at `WM_DDE_INITIATE`'s `mp2`, so a forged message from a package made a program drop its own shared memory and end on its next access.
  Only a `DDEINIT` Warpine gave is let go now, marked in the arena table (`shared_arena::GIVEN_DDEINIT`, no guest flag).
- **The clipboard:** a package's processes read the session's clipboard and set it only while one of their frames is active (`clipboard_reachable`):
  before, a package read every text the user copied in any program, and could replace it unseen.
- **Other programs' windows:**
  besides messages, drags and window text, a package may not show, hide, activate, minimize, maximize or restore another program's windows (`Show`, `Activate`, `SetPos` with those flags), only move and size them; it deletes only the system atoms and drag string handles it added itself (counted in `DesktopLink`); it does not change the session's system colours (only its own windows').
- **The switch list** (every program): an entry names one of its program's own windows or none (`PMERR_INVALID_SWITCH_HANDLE` otherwise), and `WinQuerySwitchHandle` by process finds an entry with a window first.
- **`network = "client"`:** no socket bound to a port of its choosing (`bind` with a port other than 0, `SOCEACCES`), UDP included, for the package and what it starts (`WARPINE_CLIENT_NETWORK`); the network filter still refuses `listen`.
- **The clock:** `DosSetDateTime` (`ERROR_ACCESS_DENIED`) and CMD.EXE's `DATE` / `TIME` do not move the session's clock from a package's processes.
- **Landlock:** a write grant holding `C:\WARPINE` (the Text Editor's `C:\`) no longer lets Landlock write there:
  it becomes a read grant of each folder on the way and write grants of their other entries (`keep_writes_from`).
  Files and folders made later directly in such a folder (`C:\` itself) cannot be written; the package's data folder keeps its own grant.
- **Packages:**
  a folder entry named as a file (`X/` beside `X`), or a file that is another entry's folder (`A` beside `A/C`), is refused (`zip::Archive::parse`, and `zip::write`):
  the package's volume kept one and dropped the other, so a signed file could be hidden without breaking the signature.
  The digest is unchanged (a format change), and each entry is hashed as it is read, not all held at once.
- **Unverified (Warpine's own):** the start rule and its wording; `ERROR_ACCESS_DENIED` and `SOCEACCES`; the window calls refused; the clipboard while active; the switch-list rule; files beside the way to `C:\WARPINE` not writable.
- **Tests:**
  `a_package_cannot_start_another_under_a_borrowed_id`, `an_unanswered_ddeinit_is_let_go`, `a_confined_link_sends_no_messages_to_other_programs`, `an_entry_names_only_its_programs_own_windows`, `write_grants_keep_out_of_warpines_folder`, `a_name_that_is_a_file_and_a_folder_is_refused`, the key test in `vfs_package`.

## Addendum (2026-12-08): no grants in `C:\WARPINE`; what a signature covers (code review)

- **Grants.**
  A manifest's `read` or `write` grant of `C:\WARPINE` or a folder in it, in any case or spelling, is refused (`check_os2_path`), by `wap build` and when Warpine loads the package; a package's data folder there is its own without a grant.
  A write grant that still reaches into the folder (another drive whose root lies there, a host link) is read-only to Landlock, except the package's data folder (`keep_writes_from`'s `own`); a grant that holds the folder is split around it, as before.
  A write grant of `C:\WARPINE\SHELL` had let a package change programs the unconfined Workplace Shell runs.
- **What a signature covers.** `WAP.SIG` covers the names and contents of a package's files only. Folder entries (`X/`) are not signed:
  one can be added or removed without breaking the signature, showing or hiding an empty folder in the mounted package.
  They cannot hide or replace a signed file, because `Archive::parse` refuses a name that is both a file and a folder, and a file used as a folder.
  Nor are an entry's times, modes, comments and extra fields, the archive's comment or the entries' order signed; Warpine reads none of them.
- **Tests:** `wap::manifest` `grants_inside_warpines_folder_are_refused`, `vfs_package` `write_grants_inside_warpines_folder_become_read_only`.

## Addendum (2026-12-08): a package's devices, `/run`, home files and sockets (code review, step 6)

- **Files.** A package's process no longer gets all of `/dev` and `/run`:
  its devices are `/dev/kvm`, `null`, `zero`, `full`, `random`, `urandom` and `tty` (`PACKAGE_DEVICES`); `/dev/snd` and `/dev/shm` with the `sound` grant; `/dev/dri` and `/dev/shm` for a display of its own (`WARPINE_DESKTOP=local`); of `/run` only the file `/etc/resolv.conf` resolves to (`resolver_file`).
  The X authority files and cursor themes are read only with a display of its own, PulseAudio's cookie (`.config/pulse`) only with sound.
  In its namespaces (ADR-0169) only these are mounted.
- **Sockets.** `network = "none"` allows `socket` only for `AF_UNIX` (ADR-0124 addendum); `client` refuses `AF_VSOCK` too (netlink stays: the resolver asks for the interfaces).
- **Not yet (`doc/TODOs.md`):**
  checked on SDL's dummy drivers only, not yet by `ci/check_desktop.sh pkg-audio pkg-local` on a real desktop; without namespaces a package can still `connect` to any Unix socket it can name, which Landlock does not mediate.
- **Tests:** `sandbox.rs` `a_package_gets_few_devices_and_no_cookies_without_a_grant`, `syscall_filter.rs` `a_packages_network_is_narrowed`; `a_package_in_its_namespaces_sees_only_its_grants`.

## Addendum (2026-12-16): the user allows a package to start another (round eight K3)

A package started by another runs only as the starter's own ID or signed by a key already held (addendum 2026-12-06), so the user had no way to let a package start an unsigned package of another ID.
Now `warpine --allow-package-start STARTER TARGET` records that allowance, and `--forbid-package-start` takes it back.
Allowances are lines `STARTER TARGET` (both checked as IDs, lower-cased, at most 1024) in `.allowed-starts` in the keys directory, written under its lock by a file renamed into place.
That directory is read only to packages' processes, so only the user's own Warpine changes it. The refusal names the command.
Asking on the desktop at the start is left open (`doc/TODOs.md`).
The allowance is per pair and one way, and it covers every signature of the target, signed or not; this is Warpine's own choice, recorded in `doc/unverified.md`.

## Addendum (2026-12-17): hardware addresses by network grant (round nine K3)

TCPIP32's `os2_ioctl` gives the interfaces' statistics (`SIOSTATIF` / `SIOSTATIF42`) and the ARP table (`SIOSTATARP`). Both hold Ethernet addresses: the host's own, and its neighbours'. Those identify the machine and the network it is on.

The maintainer's choice is by grant:
- A package with `network = "none"`, and every process it starts, sees all-zero hardware addresses. Its counters, names, indexes and IP addresses stay as they are.
- `client` and `server` packages, which reach the network anyway, see the real ones, as programs outside packages do.

The marker is `WARPINE_NO_NETWORK`. It is set by the package's process for its children, as `WARPINE_CLIENT_NETWORK` is, and the package starter keeps it from the requester's own start (ADR-0200 addendum).

**Warpine's choice (unverified):** zeros in place of the addresses, rather than the entries left out.

## Addendum (2026-12-18): a package's temporary folder (round nine follow-ups)

Warpine's base environment names `C:\TMP` as `TMP`. A package's grants leave that folder out, so the C runtime's `tmpfile` and `tmpnam` failed in a package's process (code review 2026-12-17).

A package's process now starts with `TMP` and `TEMP` naming `C:\WARPINE\DATA\<ID>\TMP`, a folder in its data folder, made at its start (`vfs_package::make_temp_folder`, `with_temp_folder`).
Its data folder is in its grants already, so nothing new is granted.
A program the package itself starts keeps the environment its parent gave it, as it keeps its directories.

**Warpine's choice (unverified):** the folder's name and place, and `TEMP` set beside `TMP`, replacing whatever the starter's environment named.
