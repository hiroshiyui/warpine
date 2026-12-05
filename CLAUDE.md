# CLAUDE.md

Guidance for AI agents working in this repository.

## Project

Warpine is an OS/2 compatibility layer for Linux, like WINE for OS/2: 32-bit (LX) and 16-bit OS/2 1.x (NE) programs run natively under KVM. GPL-3.0-or-later (ADR-0074).
- **Goal:** an OS/2-alike API and runtime as the foundation of a Free Software platform — API-compatible, not a clone. Running every OS/2 application is not a goal; legacy applications that matter are handled case by case. Anything needing proprietary IP is skipped, not worked around.
- **Ordinals** (ADR-0123): public ones always (Open Watcom's import libraries, osFree's SOM list); where no public source gives a module's ordinals (SO32DLL, TCP32DLL, SOM above 47), Warpine assigns its own (`# NOTE: Warpine's own ordinal` in the def) — source-level compatibility, as programs built with Warpine's tools link by name.
- **Near-clean-room, blackbox policy:**
  - behaviour from public documentation only (IBM's *Control Program* and *PM* references, the Warp 4 Toolkit headers, IBM Developer Connection, osFree / ReactOS);
  - no IBM binaries, ROM dumps or disassembly of OS/2 system libraries;
  - Warpine's own choices are marked unverified, in their ADR and [`doc/unverified.md`](doc/unverified.md);
  - **spec-equivalent implementations** (ADR-0004 addendum): without IBM's binaries (`SOM.DLL` …), an API is still implemented as a functionally equivalent implementation of its public specification, for source-level compatibility; what only a binary could tell (undocumented ordinals, private protocols) is never reverse-engineered — it stays blocked or gets an own design via an ADR; a gap needing only engineering is built;
  - the test oracle is the observable behaviour of Open Watcom-built programs.
- **Docs:** [`doc/developer_guide.md`](doc/developer_guide.md) (how it is built), [`doc/reference_manual.md`](doc/reference_manual.md) (what the APIs do; architecture diagram at its head), [`doc/adr/`](doc/adr/README.md) (why), [`doc/TODOs.md`](doc/TODOs.md) (open work), [`doc/glossary.md`](doc/glossary.md) (terms), [`CHANGELOG.md`](CHANGELOG.md), [`samples/README.md`](samples/README.md).

## Build & test

```bash
cargo build
cargo run -- samples/hello/hello.exe       # run an OS/2 program
cargo test                                 # 2960 unit tests (2809 warpine + 23 gen_api + 41 lx_link + 15 os2rc + 28 somidl + 6 os2msg + 17 wap + 6 gen_arch + 15 gen_compat) + 320 integration tests
cargo clippy --all-targets -- -D warnings  # must be clean before every commit (the pre-commit hook runs it)
systemd-run --user --scope -p MemoryMax=24G -p MemorySwapMax=0 -p TasksMax=4096 -- cargo test   # as the hook runs it (ADR-0031); then `pgrep -c -x warpine` must be 0
WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_   # regenerate golden pictures after an intended rendering change
```

- **Prerequisites:** Linux with `/dev/kvm` on x86_64; Rust 1.100.0 (`rust-toolchain.toml`, with clippy and rustfmt); `libsdl3-dev` via pkg-config.
- **Integration tests** skip when KVM or a sample is missing: guard with `can_run(sample)` (`run_sample` fails on a missing sample). GUI tests run on SDL's `dummy` driver under scripts (`WARPINE_GUI_SCRIPT`, `src/gui/gui_script.rs`) and compare dumps with `tests/golden/*.sig`.
- **Open Watcom samples:** `./vendor/setup_watcom.sh` fetches a pinned, dated snapshot checked by SHA-256 (ADR-0066; `--refresh` replaces one older than 2026-08-11, ADR-0036); then `make -C samples/<name>` or `make -C samples`. VIO / KBD / MOU samples generate a 32-bit `bsesub.h` (`samples/bsesub32.mk`).
- **Rust guests:** `crates/` (`warpine-os2-sys` / `-rt` / `warpine-os2`) are outside the workspace and pin `nightly-2026-11-15`. Every crate uses Rust edition 2024. Linker: `cargo build --bin lx_link && cp target/debug/lx_link ~/.cargo/bin/lx-link`. In `samples/rust_hello`: `cargo build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec --target ../../targets/i686-warpine-os2.json`.
- **C from GCC / clang** (ADR-0095): freestanding i386 ELF (`-m32 -ffreestanding -fno-pic`) linked by `lx-link` (`cargo build --bin lx_link`, then `make -C samples/c_hello`, or `CC=clang`); it refuses PIC and undefined symbols.
- **The C SDK** (ADR-0096–0101): `sdk/include/os2.h` declares everything (Dos*, Que*, NLS, MSG, Vio*, Kbd*, Mou*, UCONV's Uni* conversions; PM in `os2/pm.h` and its module headers; `INCL_*` select nothing), plus `rexxsaa.h`, `os2me.h`, the TCP/IP headers (`types.h`, `sys/socket.h`, `netinet/in.h`, `arpa/inet.h`, `netdb.h`, `sys/ioctl.h`, `sys/uio.h`, `resolv.h`, `nerrno.h`, `netinet/ip.h`, `netinet/ip_icmp.h`, `netinet/in_systm.h`; TCP/IP 4.0 layouts, `samples/c_socket_test`; raw ICMP sockets work unprivileged through Linux ping sockets, ADR-0152) and a small C runtime. `make -C sdk`; a Makefile includes `sdk/os2.mk` (`samples/c_sdk_test`).
  - Resources (ADR-0099): `os2rc -I sdk/include x.rc -o x.res`, `.res` to `lx-link` (`samples/c_pm_test`); output byte-identical to `wrc -zm` (`os2rc_matches_open_watcom_wrc`).
  - SOM (ADR-0122): `som.h` / `somapi.h` / `somcdev.h` (data exports are macros over `WrpSomDataExport`: lx-link imports are call thunks) and Warpine's initializer protocol (`SOM_InitBegin` …, `samples/c_som_test`), TypeCodes (ADR-0128: `TypeCode_parameter` inline, `TC_*` over `WrpTypeCodeConstant`); the Workplace Shell classes (ADR-0129) are guest code built by `somidl` into `$(OS2_LIBWPS)` (`sdk/include/wp*.idl`, `sdk/wps/`; `WPObject`, `WPAbstract` in the user profile, `WPTransient`, `WPFileSystem` / `WPDataFile` / `WPFolder` with their state in the file's EAs, the folder's icon / tree / details views; `WPProgram` starting its program; `WPShadow` links; `WPDesktop`, `<WP_DESKTOP>` and the other system folder IDs; the Drives folder `<WP_DRIVES>` (`WPDrives`) with a `WPDisk` per drive opening its `WPRootFolder` (`wpQueryDisk` back); sorted views, a tree filling in as it opens, icon positions in `.ICONPOS`; help panels from Warpine's own `WPHELP.HLP`, `assets/help/`, ADR-0143; Settings notebooks with the General (with Template) / Window / Program / Sort / File pages and a disk's Details page, `wpsettings.c`, ADR-0144; drag and drop between folder views, `wpDragOver` / `wpDrop`; bindings generated into `$(OS2_BUILD)/include`; `$(OS2_WPS_DLL)`, `WPSCLS.DLL`, the same classes as a DLL for programs that load Workplace class DLLs and for those DLLs, ADR-0162, `samples/wps_dll_test`; `samples/wps_object_test`); the Interface Repository classes (ADR-0145: `Repository`, `InterfaceDef` …, `sdk/somir/`, `$(OS2_LIBSOMIR)`, reading the `SOMIR` files; `$(OS2_SOM_IR)` describes the SDK's classes; `$(OS2_SOMIR_DLL)`, `SOMIR.DLL`, for programs without the library; `samples/som_ir_test`); `somidl -I sdk/include -s h,ih -o dir x.idl` writes C bindings (`-s xh,xih` C++ ones over `som.xh`; `<Class>NewClass` through `somBuildClass`; attributes, metaclasses, sequences, multiple inheritance, `init` methods, `directinitclasses`, exceptions, unions, `any`; `-u` / `-s ir` update the last `SOMIR` file, Warpine's own format, `src/somidl/ir.rs`; `samples/som_idl_test`, and `som_test`'s hello, animals and hellocpp), through the C preprocessor `src/cpp.rs` it shares with `os2rc`.
  - Messages (ADR-0105): `os2msg x.txt -o x.msg`, Warpine's own format (`src/loader/msgfile.rs`, shared with `lx-link` via `#[path]`), bound by `lx-link` (`samples/c_msg_test`). IBM `MKMSGF` files are not read.
  - Packages (ADR-0165, steps 1–4 of 8): `wap new DIR --id ID --program X.EXE`, `wap build DIR -o X.WAP` (checks the manifest, the program, the icon and every import: built into Warpine or a DLL in the package), `wap list` / `wap verify`; `$(OS2_WAP)` in `sdk/os2.mk`, `samples/wap_hello` (`make package`). `src/wap/` (the ZIP subset, the `WAP.TOML` parser, imports) is shared with `src/bin/wap.rs` and the fuzz targets `wap_zip` / `wap_manifest` via `#[path]`. Step 2a: `src/loader/vfs_package.rs` serves a package as a read-only folder (`PackageBackend`), mounted into a drive by `DriveManager::mount_folder` (`MountedBackend` routes the mount point's paths, tags handles per backend, refuses changes with `ERROR_WRITE_PROTECT`). Step 2b: `warpine NAME.WAP [args]` mounts it at `C:\WARPINE\PACKAGES\<ID>` (`vfs_package::mount_package`) and runs its 32-bit program in place: modules are `lx_loader::ModuleFile`s (a host file, or an OS/2 path read whole through the drive, `DriveManager::read_whole_file`); a package's DLLs are found first, by file name anywhere in it (step 3, `SharedState::package_dlls`); help libraries and message files are read through the drives too. Step 4: the program starts in its data folder `C:\WARPINE\DATA\<ID>` (`vfs_package::enter_data_folder`), made at the first start and kept. A program of the package that `DosExecPgm` / `WinStartApp` starts by its path there (`process::ProgramFile::Packaged`) runs as `warpine <the .WAP>` with `WARPINE_PACKAGE_PROGRAM` naming it; the package's process may read only its `.WAP`, not the folder (`sandbox::Program::Package`).
  - Every declared call is in `targets/os2api.def` (PMWIN / PMGPI sub-dispatcher calls too); VIO / KBD / MOU use `OS2_PASCAL_API`; every integer `#define` equals Warpine's constant of that name. Structure layouts match Open Watcom's (`tests/sdk_layout`, ADR-0101): a new shared structure goes into `fields.inc`.
  - DLLs: `lx-link --dll --export A,B.2 [--initinstance --terminstance] $(OS2_DLL0) objs libos2c.a -o x.dll`; a `.dll` input links its exports as imports.
- **Warpine's own applications** (ADR-0148, 0150): `apps/` (`apps/textedit`, the Text Editor; `apps/wpshell`, `WPSHELL.EXE`, the Workplace Shell process serving `\PIPE\WARPINE\WPS`, ADR-0162, installed in `C:\WARPINE\SHELL` with `WPSCLS.DLL`, started on demand by `WinOpenObject`), guest code on the C SDK; `make -C apps` (after `cargo build --bin lx_link --bin os2rc`); `make -C apps install` puts each in `C:\WARPINE\APPS\<NAME>\` on drive C with its help library, command-line tools (`apps/ping`, `apps/hostname`, `apps/host`, `apps/find`, `apps/sort`, `apps/more`: `PING.EXE`, `HOSTNAME.EXE`, `HOST.EXE`, `FIND.EXE`, `SORT.EXE`, `MORE.EXE`, ADR-0152; `apps/common/lines.h` reads lines) in `C:\WARPINE\BIN` on the default `PATH` (`textedit.hlp`, committed, rebuilt from `textedit.ipf` by `make -C apps/textedit help`); `text_editor_built_by_gcc_and_clang_edits_and_saves` builds, drives and installs it. The Workplace Shell is the file manager.
- **Every C sample from GCC / clang** (ADR-0101): `samples/build_sdk.sh gcc|clang [sample...]` → `samples/build/<cc>/`; `WARPINE_SAMPLES=gcc cargo test --test integration` tests them (Open Watcom's are the default); tests name samples via `sample_path` / `sample_exists`.
  - CI (ADR-0106): `ci/run.sh [watcom|gcc|clang]` runs `.github/workflows/ci.yml`'s matrix locally in the pinned image of `vendor/setup_ci_image.sh` (cargo into `target/ci`, samples into `samples/build/ci-<cc>`; a package-list change bumps `IMAGE_REVISION`; older images are removed). GitHub's jobs pull the image `ci-image.yml` publishes, by the digest in `ci/image.digest` (addendum): after a pin change, add the line its summary prints. After pushing, check the Actions run; never release on a red CI.
  - Pinned compilers: `./vendor/setup_compilers.sh` (Podman, Debian base by digest, dated snapshot), then `CC_CMD=vendor/pinned/gcc OUT_TAG=gcc-pinned samples/build_sdk.sh gcc`; the container sees only the repository.
- **C++** (ADR-0103): `$(OS2_CXX) $(OS2_CXXFLAGS)`, linked with `$(OS2_LIBCXX)` before `$(OS2_LIBC)`: exceptions, RTTI, `new` / `delete`, `__cxa_atexit` (`samples/cxx_test`). Exceptions pass between a program and its DLLs (shared per-thread runtime block `WARPINE.7`–`10`, `os2/warpine.h`, ADR-0107) but must not cross a call into Warpine. An OS/2 exception handler may `throw` (unwinding from `XCPT_RET_TRAP` into the trapping frames, ADR-0110; all SDK code has `-fasynchronous-unwind-tables`). `longjmp` unwinds the OS/2 handlers registered since `setjmp`.
- **Debugging** (ADR-0102, 0104): `-g` objects make `lx-link` write `<output>.dbg`; `warpine --gdb 1234 prog.exe`, then `gdb -ex 'symbol-file prog.dbg' -ex 'target remote :1234'` (`samples/c_gdb_test`); DLL companions follow, also after `DosLoadModule`.
- **Generators** (each has a test that fails when stale):
  - `cargo run --bin gen_api -- check | validate-doc | check-headers`: `targets/os2api.def` is the single source of ordinals; `check-headers` holds the SDK to it (ADR-0096);
  - `cargo run --bin gen_arch -- check | render` (ADR-0021): a new, renamed or removed module needs `doc/architecture/layers.toml` and a render;
  - `cargo run --bin gen_compat -- render` (ADR-0033): after an API is added, removed or stubbed (16-bit calls too: the chart reads `ne_api_arg_bytes`).

## Architecture in brief

1. **Execution:** `main.rs` parses the executable (`src/lx/`, `src/ne/`); `Loader::load` maps it and applies fixups; `Loader::run` sets up TIB / PIB and runs a vCPU (`vcpu.rs`). API calls are INT 3 thunks at `MAGIC_API_BASE` + ordinal; the VMEXIT goes to `api_dispatch.rs`: the registry (`api_registry.rs`, 632 entries) or a sub-dispatcher (VIOCALLS / KBDCALLS / MOUCALLS / PMWIN / PMGPI, 455 ordinals) — 1087 entry points (`--compat`).
2. **Threads:** one OS/2 thread = one host thread with its own vCPU.
   - All threads run paged at ring 3 (`ring.rs`, ADR-0113: DPL-3 descriptors, a TSS and ring-0 stack per thread). 32-bit threads have their own page tables, identity-mapped except the thread-local page (`paging.rs`, ADR-0088; host accesses there go to the running thread's page, `guest_mem.rs`), PAE with `EFER.NXE` (ADR-0131: only code objects, `PAG_EXECUTE` memory, the thunks and the IDT stubs are executable; `WARPINE_NX=off` turns it off; 16-bit processes run without it). GDT, IDT, ring-0 window, process tables and the paging arena (≤ 751 threads, ADR-0115) are supervisor-only, thunks read-only, CR0.WP set. No guest ring 0, no paging watch.
   - Warpine never writes its protected memory (GDT, IDT, stubs, thunks, process tables, paging arena, PDPTs) through a guest-given address: `guest_write` / `guest_write_bytes` / `guest_slice_mut` refuse it (`guest_mem::protected`); only Warpine's setup uses `system_write` / `system_write_bytes`, as must any new structure there. Reads of guest-named memory never read it either (`guest_read`, `guest_read_bytes` / `guest_read_buffer`, guest strings); Warpine's own reads of its structures use `system_read`. Before an API runs, the stack must take the largest frame the host builds below it (`frame_fits`, `MAX_HOST_FRAME_BYTES`), else the process ends as by a fault.
   - The host never walks guest page tables; spinning past RAM ends as a trap. After an MMIO exit `finish_mmio` completes the access before registers change.
   - OS/2 page states (`vmem.rs`, ADR-0114): `DosAllocMem` / `DosSetMem` reserve, commit, decommit, read-only and guard pages (`XCPT_GUARD_PAGE_VIOLATION`) in shared process tables. Thread stacks (main too: `STACKSIZE` below the entry ESP, `MainStack`) are committed as touched, `XCPT_UNABLE_TO_GROW_STACK` near the bottom (`allocate_stack`, `grow_stack`). `DosQueryMem` reports `PAG_EXECUTE` for executable objects. Lost access flushes every vCPU's TLB (`flush_tlbs`). Objects without the LX write flag are read-only (`protect_objects`). Free memory is not present (`sync_allocations` before each vCPU runs guest code).
   - Managers live in `SharedState` behind mutexes (lock levels in `src/loader/mod.rs`). Orders: pointers before `window_mgr`; profiles before `drive_mgr`; window manager before a surface, never the reverse. Never call the desktop link under the window manager's lock.
3. **Guest calls from the host** (window procedures, hooks, owner drawing, cross-program sends) run as call chains on the guest's thread (`pm_hook.rs`: `ApiResult::CallChain`, `ChainThen`, ADR-0026).
4. **PM:** API threads rasterise into per-frame surfaces (`src/gui/surface.rs`; system icons and pointers from the embedded assets pack — KDE's Breeze, `assets/src/breeze.sh` — `assets/`, `src/gui/assets.rs`, ADR-0141 / 0147; every Breeze icon by name at 16 / 32 pels in the icon library, `src/gui/icon_library.rs`, `assets/icons/breeze.pack`, ADR-0164, `WrpLoadIcon` (WARPINE.11) for Warpine's apps; `HM_DISPLAY_HELP` shows a help panel in a viewer that draws its styles and follows its links, `helpmgr.rs`, `pm_helpview.rs`, ADR-0143 / 0146); the GUI thread composites them (`src/gui/sdl_renderer.rs`). Input waits in one system queue, routed when read (`pm_input.rs`, ADR-0051 / 0058). One desktop server process per session (`src/desktop/`, `src/gui/desktop_server.rs`; protocol 15; the session's system colours, ADR-0154; ADR-0052–0057, 0067, 0068, 0108); `WARPINE_DESKTOP=local` keeps it in-process.
5. **Processes:** each OS/2 process is a host process (ADR-0020). Shared memory: a sealed memfd arena (ADR-0049), mapped per process through page tables so code reaches only the blocks it holds (addendum); shared semaphores: a memfd of slots (ADR-0050); named pipes: `AF_UNIX` sockets in a session directory (ADR-0022): the login's, `warpine-pipes-<uid>`, shared by every Warpine program of the user with the desktop server and the Workplace Shell, unless `WARPINE_PIPE_DIR` names one or `WARPINE_SESSION=private` (ADR-0163).
6. **Files:** drives map to host directories via the VFS (`vfs.rs`, `vfs_hostdir.rs`); C: is `$XDG_DATA_HOME/warpine/drive_c`. Guests never reach host paths outside their drives.
7. **Built-in modules:** DOSCALLS, PMWIN, PMGPI, VIOCALLS, KBDCALLS, MOUCALLS, NLS, MSG, MDM, UCONV, SO32DLL / TCP32DLL, PMSHAPI, HELPMGR, PMSPL, PMCTLS, PMDRAG, SOM, REXX / REXXAPI, PMWP (window positions; Workplace objects by handle, `pmwp_objects.rs`, ADR-0130), WARPINE. Each has an ordinal base (`constants.rs`, `module_base`); PM sub-dispatcher arms must match `doc/os2_ordinals.md` (`test_pm*_dispatch_ordinals_match_ordinal_table`).

**Guest memory layout** (`constants.rs`):

| Constant | Value | What it is |
|---|---|---|
| `EXE_AREA_START` – `EXE_AREA_END` | `0x10000` – `0x01000000` | Program area; an EXE's objects must fit without overlap (ADR-0094) |
| `MAGIC_API_BASE` / `EXIT_TRAP_ADDR` | `0x01000000` / `0x010003FF` | API thunks / exit trap |
| `PROCESS_TABLES` | `0x01200000` (2 MB) | Supervisor-only: the process's page tables (8 + 96 + 16: program area, allocator, shared arena) the three directories of 1–4 GB (ADR-0114, ADR-0131) |
| `PAGING_EXTRA_BASE` – `_END` | `0x01400000` – `0x01800000` | Supervisor-only large pages: 256 more paging blocks (751 threads, ADR-0115) |
| `SYSTEM_AREA_BASE` | `0x01800000` (256 KB) | GDT, LDT (16-bit tiles `((addr >> 16) << 3) \| 7`, ADR-0134), IDT, TIB, PIB, environment, `TLM_PAGE`, info segments (ADR-0094) |
| `TIB_BASE` / `PIB_BASE` | `0x01810000` / `0x01811000` | Thread 1's TIB, the PIB |
| `TLM_PAGE` | `0x0181F000` | Thread-local page, mapped per 32-bit thread (ADR-0088) |
| `FS_WINDOW` | `0x01840000` | Each thread's TIB; selector `0x18`'s base (ADR-0110); low 64 KB not present (NULL traps) |
| `RING0_WINDOW` | `0x01841000` | Each thread's TSS (`TSS_SEL`) and ring-0 stack (ADR-0113) |
| `PAGING_ARENA_BASE` – `_END` | `0x01842000` – `0x02000000` | Supervisor-only: 495 threads' paging blocks (4 pages each: directory, TLM table, thread-local page, ring-0 page with the TSS; ADR-0131); the last 6 MB large pages |
| `DYNAMIC_ALLOC_BASE` | `0x02000000` | Allocations, up to `DYNAMIC_ALLOC_END` (`0x0DC00000`) |
| `PDPT_AREA_BASE` | `0x0DC00000` (4 MB) | Supervisor-only: each thread's PDPT in a page of its own (ADR-0131 addendum) |
| `SHARED_ARENA_BASE` | `0x0E000000` | The session's shared arena (32 MB); pages present only for blocks the process holds |
| `GUEST_MEM_SIZE` | 256 MB | Guest memory |

PIB: `pib_ulpid` `+0x00`, `ulppid` `+0x04`, `hmte` `+0x08`, `pchcmd` `+0x0C`, `pchenv` `+0x10`.

## Conventions

- **Priorities:** (1) safety and security — hypervisor-escape prevention, memory safety, guest isolation; (2) long-term readability; (3) validation that checks behaviour, not just that tests run.
- **Code:** API emulation, loader logic and format parsing in their own modules; named constants, no magic numbers; clear stubs for unimplemented APIs; OS/2 error codes return in EAX.
- **Unsafe:** only for KVM and guest memory, with a safety comment; guest addresses and lengths bounded before use; `src/gui` and `mmpm.rs` are `#![forbid(unsafe_code)]`; `clippy.toml` forbids `std::env::set_var` / `remove_var`.
- **Tests and samples:** every feature or fix comes with tests, and an Open Watcom sample in `samples/` (ok/FAIL lines, scripted where it needs input) with an integration test in `tests/integration.rs`.
- **When in doubt** about scope or meaning, ask.

### After every change

1. Update `README.md`, `CHANGELOG.md`, `doc/*.md`, `samples/README.md` and this file when its facts change; remove finished items from `doc/TODOs.md`; record unverified choices.
2. An architectural decision (module slot, storage format, threading or rendering model, dependency, policy) gets an ADR in `doc/adr/` (next number, Nygard format, listed in its README); a changed decision supersedes the old record.
3. Add the missing tests, run clippy and the generator checks.
4. After fixing a bug, look for the same bug elsewhere.

### Commits and releases

- Commit by topic, as Conventional Commits; never skip the hook (`--no-verify`).
- Release: `CHANGELOG.md` entry (Keep a Changelog) → bump `Cargo.toml` `version` → commit → tag `vX.Y.Z` and push it → `gh release create`.

### Security rules

- A session's first process puts it in a systemd scope (8 GB, 8192 tasks; `src/cgroup.rs`, ADR-0116), never leaving a tighter cgroup, so tests stay in the hook's scope; `WARPINE_CGROUP=off` disables it.
- Every process confines itself with Landlock (`src/sandbox.rs`, ADR-0111): a new host path goes into `sandbox::policy`; `WARPINE_SANDBOX=off` disables it (and the seccomp filter); crash dumps go to `$XDG_STATE_HOME/warpine` (with a PM desktop, a "Program ended" box first, ADR-0151; `WARPINE_CRASH_DIALOG=off`). `ci/check_desktop.sh` compares confined and open runs on a real desktop (CI has only SDL's dummy drivers).
- Then a seccomp deny list per role (`src/syscall_filter.rs`, ADR-0124: `Guest`, `DesktopServer`): a new system call nothing used before, if denied there, needs the ADR revisited; a new role gets its own list.
- Parsers of untrusted input are fuzzed (`fuzz/`, ADR-0112: `fuzz/seed.sh`, `fuzz/run.sh <target> [seconds]`); a new parser of guest- or file-supplied data gets a target.
- Guests never reach the host environment, host Unix sockets or host paths outside their drives (ADR-0066).
- Third-party inputs are pinned and verified: dated downloads with SHA-256, full commit SHAs, `deny.toml` for crates (`cargo deny check sources bans licenses` in the hook).
