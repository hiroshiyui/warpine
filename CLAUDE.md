# CLAUDE.md

Guidance for AI agents working in this repository.

## Project

Warpine is an OS/2 compatibility layer for Linux, like WINE for OS/2: 32-bit (LX) programs run natively under KVM. 16-bit OS/2 1.x (NE) programs and DLLs are refused; the 16-bit calls 32-bit programs make stay (`loader/far16*.rs`, ADR-0220; a further one is added on evidence). GPL-3.0-or-later (ADR-0074).
- **Goal:** an OS/2-alike API and runtime as the foundation of a Free Software platform — API-compatible, not a clone. Legacy applications are handled case by case; anything needing proprietary IP is skipped, not worked around.
- **Ordinals** (ADR-0123): public ones always (Open Watcom's import libraries, osFree's SOM list, bitwiseworks libc's TCP/IP 4.0 lists). Where no public source gives them (SOM above 47; SO32DLL / TCP32DLL from 100, ADR-0173), Warpine assigns its own (`# NOTE: Warpine's own ordinal` in the def): programs built with Warpine's tools link by name.
- **Near-clean-room, blackbox policy:**
  - behaviour from public documentation only (IBM's *Control Program* and *PM* references, the Warp 4 Toolkit headers, IBM Developer Connection, osFree / ReactOS); every source used is in [`doc/sources.md`](doc/sources.md);
  - no IBM binaries, ROM dumps or disassembly of OS/2 system libraries;
  - Warpine's own choices are marked unverified, in their ADR and [`doc/unverified.md`](doc/unverified.md);
  - **ported software** (ADR-0175): a reference only when its licence fits GPL-3.0-or-later, judged file by file (GCC, LIBCx: yes; LIBCn: yes but for its BSD files with an advertising clause);
  - **spec-equivalent implementations** (ADR-0004 addendum): an API is implemented from its public specification, for source-level compatibility; what only a binary could tell is never reverse-engineered — it stays blocked or gets an own design via an ADR;
  - the test oracle is the observable behaviour of Open Watcom-built programs.
- **Docs:** [`doc/developer_guide.md`](doc/developer_guide.md) (how it is built), [`doc/reference_manual.md`](doc/reference_manual.md) (what the APIs do; architecture diagram; chapter *The WE Platform*), [`doc/adr/`](doc/adr/README.md) (why), [`doc/TODOs.md`](doc/TODOs.md), [`doc/glossary.md`](doc/glossary.md), [`CHANGELOG.md`](CHANGELOG.md), [`samples/README.md`](samples/README.md).

## Build & test

```bash
cargo build
cargo run -- samples/hello/hello.exe       # run an OS/2 program
cargo test                                 # 4140 unit tests (3935 warpine + 41 gen_api + 56 lx_link + 16 os2rc + 32 somidl + 6 os2msg + 29 wap + 6 gen_arch + 15 gen_compat + 4 guest_text) + 512 integration tests
cargo clippy --all-targets -- -D warnings  # the pre-commit hook runs it, with cargo deny
ci/run.sh push                             # the suite as the pre-push hook runs it, once per push, in CI's pinned image (WARPINE_TEST_ON_HOST=1: the host's compilers); then `pgrep -c -x warpine` must be 0
WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_   # regenerate golden pictures after an intended rendering change
cargo run -- --install-desktop-entries     # host menu entries (ADR-0196; --remove-desktop-entries)
dist/session/install.sh [PREFIX]           # a Warpine login session (ADR-0206)
```

- **Helper scripts** (developer guide, *Helper scripts*): `samples/build_we.sh` (every WE sample and the WE apps, failures only), `tools/quiet.sh CMD` (a build's errors and warnings only), `tools/run_sample.sh PROGRAM` (ok / FAIL / skip summary, exit code, processes left), `ci/measure_processes.py` (start, memory and idle use of a process, ADR-0222), `tools/layout.sh TYPE` (a structure's offsets at both widths), `ci/gen.sh [check|write]` (the generators below in one go), `tools/test_counts.sh --check`, `tools/patch.py SPEC.py` (replacements, all or none).
- **Prerequisites:** Linux with `/dev/kvm` on x86_64; Rust 1.100.1 (`rust-toolchain.toml`); `libsdl3-dev`.
- **Integration tests** skip when KVM or a sample is missing: guard with `can_run(sample)`; name samples via `sample_path` / `sample_exists`. GUI tests run on SDL's `dummy` driver under scripts (`WARPINE_GUI_SCRIPT`, `src/gui/gui_script.rs`) and compare dumps with `tests/golden/*.sig`.
- **Open Watcom samples:** `./vendor/setup_watcom.sh` (pinned snapshot, SHA-256, ADR-0066), then `make -C samples/<name>` or `make -C samples`. VIO / KBD / MOU samples generate a 32-bit `bsesub.h` (`samples/bsesub32.mk`).
- **Every C sample from GCC / clang** (ADR-0101): `samples/build_sdk.sh gcc|clang [sample...]` → `samples/build/<cc>/`; `WARPINE_SAMPLES=gcc cargo test --test integration` tests them.
- **Rust guests:** `crates/` (`warpine-os2-sys` / `-rt` / `warpine-os2`) are outside the workspace and pin `nightly-2026-11-15` for the build only; edition 2024 everywhere. Linker: `cargo build --bin lx_link && cp target/debug/lx_link ~/.cargo/bin/lx-link`. Build in `samples/rust_hello`: `cargo build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec --target ../../targets/i686-warpine-os2.json` (WE: `x86_64-warpine-we.json`, `samples/rust_we_hello`). `warpine-os2-sys`'s bindings are generated for both widths (`gen_api gen-rust-sys`).
- **C from GCC / clang** (ADR-0095): freestanding i386 ELF (`-m32 -ffreestanding -fno-pic`) linked by `lx-link`; it refuses PIC and undefined symbols.
- **The C SDK** (ADR-0096–0101; developer guide): `sdk/include/os2.h` declares everything (`INCL_*` select nothing), plus `rexxsaa.h`, `os2me.h`, the TCP/IP headers and a small C runtime. `make -C sdk`; a Makefile includes `sdk/os2.mk` (`samples/c_sdk_test`).
  - Every declared call is in `targets/os2api.def`; VIO / KBD / MOU use `OS2_PASCAL_API`; every integer `#define` equals Warpine's constant of that name. Structure layouts match Open Watcom's (`tests/sdk_layout`): a new shared structure goes into `fields.inc`.
  - Tools: `os2rc` (resources, byte-identical to `wrc -zm`, ADR-0099), `somidl` (SOM bindings, `-s h,ih | xh,xih | bus | ir`, ADR-0122; shares the preprocessor `src/cpp.rs` with `os2rc`), `os2msg` (Warpine's own `.msg` format, ADR-0105), `wap` (packages, ADR-0165; `src/wap/` shared with the fuzz targets via `#[path]`).
  - The Workplace Shell classes (ADR-0129) are guest code built by `somidl` into `$(OS2_LIBWPS)` (`sdk/wps/`; as a DLL `WPSCLS.DLL`, ADR-0162; `$(OS2_LIBWPS_CHECKED)` checks their invariants, for tests); the Interface Repository classes are `sdk/somir/` (ADR-0145).
  - DLLs: `lx-link --dll --export A,B.2 [--initinstance --terminstance] $(OS2_DLL0) objs libos2c.a -o x.dll`. Other flags: `--utf8` (codepage 1208, ADR-0184), `--exepack 1|2` / `--repack` (ADR-0176), `--stack SIZE`.
- **Packages** (ADR-0165, 0211): `warpine NAME.WAP` mounts the package read-only at `C:\WARPINE\PACKAGES\<ID>` and runs it in `C:\WARPINE\DATA\<ID>`, confined to its manifest's grants (Landlock paths, a second seccomp filter for `network`, its own user profile, no other program's windows, the Shell only through the bus). A new rule for packages goes where the others are, and gets a test with a package that tries it.
- **C++** (ADR-0103): `$(OS2_CXX) $(OS2_CXXFLAGS)`, `$(OS2_LIBCXX)` before `$(OS2_LIBC)` (WE: the `OS2_WE_` variables); `samples/cxx_test`. Exceptions pass between a program and its DLLs (ADR-0107) and through Warpine's calls into a program (ADR-0207, `samples/cxx_callback_test`): `callback_leave.rs`'s `leave_of` decides each kind of call, and a new chain ending does not compile until it is decided there. libc++ 19.1.7: `./vendor/setup_libcxx.sh`, `$(OS2_STDCXXFLAGS)`, `$(OS2_LIBSTDCXX)` before `$(OS2_LIBCXX)` (`samples/libcxx_test`).
- **Debugging** (ADR-0102, 0104): `-g` objects make `lx-link` write `<output>.dbg`; `warpine --gdb unix:PATH prog.exe`, then GDB's `symbol-file prog.dbg` and `target remote PATH` (a TCP port only with `WARPINE_GDB_TCP=1`); `samples/c_gdb_test`. Works for WE too.
- **Warpine's own applications** (ADR-0148, 0150): `apps/` — `textedit`, `wpshell` (`WPSHELL.EXE`, serving `\PIPE\WARPINE\WPS`, installed in `C:\WARPINE\SHELL`; only the program there may create its pipe, and no guest may change that folder), `config` (System Setup, ADR-0204), command-line tools in Rust (ADR-0152). `make -C apps` (after `cargo build --bin lx_link --bin os2rc`), `make -C apps we | install | package`. The host's settings (`src/settings/`, ADR-0225): a new user setting is a row of `table.rs` (option, variable, `settings.toml` key, the manual's table: `WARPINE_UPDATE_SETTINGS=1 cargo test --bin warpine settings::table`), any other `WARPINE_*` variable goes into its `NOT_SETTINGS`; code reads the variable, which the options and the file fill at the start; what starts Warpine for a guest puts `--` (`END_OF_OPTIONS`) before the program, and what starts a process serving the session calls `without_run_only`. `settings.toml` is written only by `warpine --settings`. The Workplace Shell is the file manager.
- **CI** (ADR-0106): `ci/run.sh [watcom|own-builds|push|lint|fuzz-1|fuzz-2|fuzz-3|gcc|clang]` runs the workflow's matrix locally in the pinned image of `vendor/setup_ci_image.sh` (a package-list change bumps `IMAGE_REVISION`; after a pin change, add the digest line to `ci/image.digest`). After pushing, check the Actions run; never release on a red CI. CI sets `WARPINE_REQUIRE_NAMESPACES=1`, `WARPINE_REQUIRE_IPV6=1` and `WARPINE_REQUIRE_HIGH_MEMORY=1`, so those tests cannot skip there.
  - Other pinned inputs: `./vendor/setup_ported.sh` (bitwiseworks' packages for `ported_libcn_tools_load`), `./vendor/setup_compilers.sh` (pinned GCC / clang: `CC_CMD=vendor/pinned/gcc OUT_TAG=gcc-pinned samples/build_sdk.sh gcc`).
- **Generators** (each has a test that fails when stale):
  - `cargo run --bin gen_api -- check | validate-doc | check-headers`: `targets/os2api.def` is the single source of ordinals, and the SDK's headers are held to it. After a header changes: `gen-we-calls` (`src/loader/we_calls.rs`; `check-we-calls`, `we-calls-report`) and `gen-rust-sys` (the Rust crate's `api.rs`, `sockets.rs`, `rexx.rs`, `som.rs`, with clang; `check-rust-sys`).
  - `cargo run --bin gen_arch -- check | render` (ADR-0021): a new, renamed or removed module needs `doc/architecture/layers.toml` and a render.
  - `cargo run --bin gen_compat -- render` (ADR-0033): after an API is added, removed or stubbed (16-bit calls too).

## WE (Warpine Executable)

Warpine's 64-bit format and platform (ADR-0179, 0180; never "64-bit OS/2"). The contract is the reference manual's chapter *The WE Platform*; ADR-0213's addenda list what each stage left open.

- **Build:** `lx-link --we [--dll] [--cpu-level 1-4]` links x86-64 objects (`-m64 -fno-pic -mcmodel=small`): `$(CC) $(OS2_WE_CFLAGS)`, then `lx-link --we --gc-sections $(OS2_WE_CRT0) objs $(OS2_WE_LIBC) -o x.exe` (`make -C sdk we`; `samples/we_hello`). `ULONG` stays 32-bit, the `_PTR` types are pointer-sized (ADR-0214: `ULONG_PTR` is `ULONG`'s own type in i386 code; a thread's parameter and an item's handle are `ULONG_PTR`s). WE DLLs: `$(OS2_WE_DLL0)` (ADR-0198). No 32-bit DLLs in a WE process, no SO32DLL / TCP32DLL (TCPIP64 instead, ADR-0181).
- **The call boundary** is `loader/we_exec.rs`: System V arguments through the same thunks, in long mode (thread set-up, 64-bit TIB / PIB, exception frames: `we_thread.rs`), only the calls of the generated `WE_CALLS` (1003 rows). `route` gives each call its one route, `reach` how far it reaches past 4 GB (`REACH_COUNTS`, pinned by a test; `PARTLY` is empty; both change only by decision). Argument shaping is `we_args.rs`, structure layouts and conversion `we_structs.rs` (both fuzzed), which call converts what `we_convert.rs` (`STRUCT_CALLS`, `POINTEES`).
- **Memory past 4 GB:** `DosAllocMem(OBJ_ANY)` gives the pool's window (2.75 GB at `WE_HIGH_BASE`, ADR-0187; `we_lower` / `we_raise`), and the reservation area when the pool has no room (`alloc_any`, ADR-0213 addendum 2026-12-22); `DosAllocMem(WRP_OBJ_AREA)`, Warpine's own flag, the area alone, at 512 GB (`we_ext.rs`, ADR-0210; frames on first touch, 3 GB of them or what the host's `[high-memory] frames` allows, to 48 GB, in 4 GB regions `frames_for` adds at a commit; a run of frames ends where a region starts, `starts_region`). One object of 4 GB or more: `WrpAllocMem` / `WrpSetMem` / `WrpQueryMem` (WARPINE.48–50, `samples/we_big_test`), in the area only.
- **Handlers take pointers at the program's width** (ADR-0213): one handler for both widths takes `guest_ptr::GuestPtr`s, made only at the call boundary, and reaches memory through `read_at` / `write_bytes_at` / `string_cp_at` … or `through_low`. A pointer that is no memory is `guest_ptr::NO_MEMORY`, failed by the handler as one below 4 GB.
  - By module: DOSCALLS, QUECALLS, NLS, MSG, UCONV natively (`we_native.rs`'s `WE_NATIVE`); TCPIP64; VIO / KBD / MOU through copies (`we_sub.rs`); PMWIN's calls (`we_pm.rs`'s `PM_WHOLE`, `we_exec::pointer`) and messages (`with_builtin_mparams` / `message_pointer`; structures read where the program has them); PMGPI, the registry's PM modules and WARPINE through copies by `we_sized.rs`'s lengths (a new call there needs its pointers' lengths); SOM and the bus calls through stand-ins (`we_exec::aliased`, `som_at` / `bus_at`).
  - Values a control keeps for the program (a list box or menu item's handle, a notebook page's data; ADR-0214) are never followed: `with_builtin_message` asks `value_mparams` which parameter is one, the handler takes it with `we_exec::message_value` and gives it back with `note_whole_result`. A new such message joins `value_mparams`.
  - Kept pointers are stand-ins (`we_alias.rs`; a window pointer is kept whole), released when their keeper goes (`Keeper`: the window a message went to, `with_builtin_message`; `we_exec::CALL_KEEPERS`; a freed SOM object; a SOM or bus call's own, `CallStandIns`, but what `SomRuntime::keeps` finds: a new SOM table keeping a program's pointer joins it and `forget_words`) or the area memory they name is freed; a pointer only followed takes none (`ptr_at`). Limits left on area memory (the manual's *Where a call's memory may lie*): 65536 stand-ins, those with no keeper known (the standard dialogs' structures) kept until their memory is freed; copies of at most 1 MB a buffer, which data and rooms for answers no longer meet (round forty-two; `we_native::room`, `we_sized.rs`'s `Room`), PMGPI's arrays do; two answers into one place refused.
- **Its tests:** `samples/we_places` makes each converted call at three places (below 4 GB, the window, the area) and compares; its `calls.inc` is written by `loader/we_places.rs` (`WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places`). `we_samples_with_memory_from_the_area_first` runs the WE samples with `WARPINE_HIGH_MEMORY=area` and holds failing checks to `tests/we_area_gaps.txt` (empty: a line there is a regression). A new call with pointers joins the tables and the three-place list (SOM's calls are made by `c_som_test`).
- **Calls into the program** (window procedures, hooks, `DosCreateThread`, exit lists) are built by `vcpu.rs`'s `set_up_guest_call`, System V for WE (ADR-0188): `MPARAM`s whole, structures at the program's width (`pm_structs.rs`), SOM in 8-byte words (ADR-0189). Every kind is a row of `loader/we_calls_in.rs`; a new hook kind, owner call or module that builds a call step fails its tests until it is decided there (`samples/we_callin_test`).

## Architecture in brief

1. **Execution:** `main.rs` parses the executable (`src/lx/`); `Loader::load` maps it and applies fixups (`lx_fixup.rs`, `lx_image.rs`, `module_table.rs`; fuzzed as `lx_fixup`, `loader_image`, `loader_runtime`); `Loader::run` sets up TIB / PIB and runs a vCPU (`vcpu.rs`). API calls are INT 3 thunks at `MAGIC_API_BASE` + ordinal; the VMEXIT goes to `api_dispatch.rs`: the registry (`api_registry.rs`, 721 entries) or a sub-dispatcher (VIOCALLS / KBDCALLS / MOUCALLS / PMWIN / PMGPI, 507 ordinals) — 1228 entry points (`--compat`).
2. **Threads:** one OS/2 thread = one host thread with its own vCPU.
   - All threads run paged at ring 3 (`ring.rs`, ADR-0113). 32-bit threads have their own page tables, identity-mapped except the thread-local page (`paging.rs`, ADR-0088), PAE with NX (ADR-0131; mandatory; `WARPINE_NX=off`). GDT, IDT, ring-0 window, process tables and the paging arena (≤ 4096 threads, ADR-0115) are supervisor-only, thunks read-only, CR0.WP set. No guest ring 0.
   - Warpine never writes its protected memory through a guest-given address: `guest_write` / `guest_write_bytes` / `guest_slice_mut` refuse it (`guest_mem::protected`); only Warpine's setup uses `system_write` / `system_write_bytes`, as must any new structure there. Guest-named reads (`guest_read*`, guest strings) never read it either; Warpine's own reads use `system_read`. Before an API runs, the stack must take the largest frame the host builds (`frame_fits`, `MAX_HOST_FRAME_BYTES`), else the process ends as by a fault.
   - The host never walks guest page tables. After an MMIO exit `finish_mmio` completes the access before registers change.
   - OS/2 page states (`vmem.rs`, the states themselves in `page_map.rs`, fuzzed; ADR-0114): reserve, commit, decommit, read-only and guard pages in shared process tables; stacks committed as touched (`allocate_stack`, `grow_stack`); lost access flushes every vCPU's TLB (`flush_tlbs`); free memory is not present (`sync_allocations`).
   - Managers live in `SharedState` behind mutexes; `handle_mgr`, `profiles`, `drive_mgr`, `queue_mgr`, `sem_mgr`, `pointers` and `window_mgr` are `mutex_ext::Ordered` at `loader/mod.rs`'s `LOCK_LEVEL_*` levels, checked in debug builds (ADR-0191 / 0193), as are the window manager's invariants after every PMWIN / PMGPI call (`check_invariants`). Orders: `module_loads` (a module load's host part, ADR-0219) before every other; `handle_mgr` before `profiles` before `drive_mgr`; pointers before `window_mgr`; window manager before a surface. Never call the desktop link under the window manager's lock.
3. **Guest calls from the host** (window procedures, hooks, owner drawing, cross-program sends) run as call chains on the guest's thread (`pm_hook.rs`: `ApiResult::CallChain`, `ChainThen`, ADR-0026).
4. **PM:** API threads rasterise into per-frame surfaces (`src/gui/surface.rs`); the GUI thread composites them (`sdl_renderer.rs`; shadows ADR-0195; windows opening, closing, minimized, restored and maximized animated on every path: `gui/effects.rs` how, `gui/window_effects.rs` which, ADR-0216, tests pin `WARPINE_ANIMATIONS=off`). Text: the embedded IBM Plex faces and the host's fonts (ADR-0205); icons and pointers: the embedded packs (Breeze, Tango, Oxygen; `assets.rs`, `icon_library.rs`). Built-in controls fill backgrounds through `Loader::fill_background` (ADR-0208), text held to WCAG's contrast (`gui/contrast.rs`). Input waits in one system queue, routed when read (`pm_input.rs`, ADR-0051 / 0058). One desktop server process per session (`src/desktop/`, `gui/desktop_server.rs`; a protocol change bumps its version); `WARPINE_DESKTOP=local` keeps it in-process.
5. **Processes:** each OS/2 process is a host process (ADR-0020). The login's session is shared by the user's Warpine programs (ADR-0163; `WARPINE_SESSION=private`): shared memory in a sealed memfd arena (ADR-0049), shared semaphores (ADR-0050), the thread directory (`segment_share.rs`), named queues (`queue_remote.rs`), named pipes as `AF_UNIX` sockets in the session directory (ADR-0022). The bus's and the desktop server's sockets are in a services directory beside it (`npipe::services_dir`), which a package's Landlock rules leave out. A desktop server that dies is followed by another, restored from its record (`desktop/state.rs`, ADR-0224): session state it alone holds joins the record, or `SdlRenderer::send_again`.
6. **Files:** drives map to host directories via the VFS (`vfs.rs`, `vfs_hostdir.rs`); C: is `$XDG_DATA_HOME/warpine/drive_c`. Everything walks from the drive's root descriptor with `openat2(RESOLVE_BENEATH)` (`vfs_beneath.rs`, ADR-0009 addendum). The drive manager's lock guards its tables only: a file's I/O runs after it, through `DriveManager::io_target`, `copy_plan` / `read_plan` (ADR-0168; a backend never takes a `SharedState` lock).
7. **Built-in modules:** DOSCALLS, PMWIN, PMGPI, VIOCALLS, KBDCALLS, MOUCALLS, NLS, MSG, MDM, UCONV, SO32DLL / TCP32DLL, TCPIP32, TCPIP64, PMSHAPI, HELPMGR, PMSPL, PMCTLS, PMDRAG, SOM, REXX / REXXAPI, PMWP, WARPINE. Each has an ordinal base (`constants.rs`, `module_base`); PM sub-dispatcher arms must match `doc/os2_ordinals.md` (`test_pm*_dispatch_ordinals_match_ordinal_table`).
8. **Message bus** (ADR-0166): one broker per session (`warpine --bus-server`, `src/bus/`), started by the first `WrpBusOpen`, ending 10 s after its last client; arguments are SOM `any` values in CDR. `WrpBus*` are WARPINE.15–28 and 41 (`loader/bus_api.rs`). A package's process gets its manifest's `[bus]` policy (ADR-0167). Services: `sdk/include/wrpsvc.idl`; a call to an unowned name is held while `warpine --bus-launcher` starts its provider.

**Guest memory layout** (`constants.rs`):

| Constant | Value | What it is |
|---|---|---|
| `EXE_AREA_START` – `_END` | `0x10000` – `0x01000000` | Program area (ADR-0094) |
| `MAGIC_API_BASE` / `EXIT_TRAP_ADDR` | `0x01000000` / `0x010003FF` | API thunks / exit trap |
| `PROCESS_TABLES` | `0x01200000` (2 MB) | Supervisor-only: the process's page tables (ADR-0114, 0131) |
| `PAGING_EXTRA_BASE` – `_END` | `0x01400000` – `0x01800000` | Supervisor-only: 256 more paging blocks (ADR-0115) |
| `SYSTEM_AREA_BASE` | `0x01800000` (256 KB) | GDT, LDT (16-bit tiles `((addr >> 16) << 3) \| 7`, ADR-0134), IDT, TIB, PIB, environment, info segments |
| `TIB_BASE` / `PIB_BASE` | `0x01810000` / `0x01811000` | Thread 1's TIB, the PIB |
| `TLM_PAGE` | `0x0181F000` | Thread-local page, mapped per 32-bit thread (ADR-0088) |
| `FS_WINDOW` | `0x01840000` | Each thread's TIB; selector `0x18`'s base (ADR-0110) |
| `RING0_WINDOW` | `0x01841000` | Each thread's TSS and ring-0 stack (ADR-0113) |
| `PAGING_ARENA_BASE` – `_END` | `0x01842000` – `0x02000000` | Supervisor-only: 495 threads' paging blocks |
| `DYNAMIC_ALLOC_BASE` | `0x02000000` | Allocations, up to `DYNAMIC_ALLOC_END` (`0x09800000`, 120 MB); `WARPINE_ASLR=1` (ADR-0125) |
| `PAGING_HIGH_BASE` | `0x09800000` (56 MB) | Supervisor-only: 3584 more paging blocks |
| `PDPT_AREA_BASE` | `0x0D000000` (16 MB) | Supervisor-only: each thread's PDPT in its own page |
| `SHARED_ARENA_BASE` | `0x0E000000` | The session's shared arena (32 MB) |
| `GUEST_MEM_SIZE` | 256 MB | Guest memory |
| `WE_POOL_BASE` / `WE_HIGH_BASE` | `0x40000000` (2.75 GB of pool) / `0x1_00000000` | A WE process's pool (KVM slot 1), mapped only at `WE_HIGH_BASE` (ADR-0187) |
| `WE_EXT_BASE` / `WE_EXT_AREA` | `0x1_00000000` guest-physical (the first 3 GB of frames) / `0x80_00000000` (default 64 GB, max 512 GB) | A WE process's reservation area (its own KVM slot, ADR-0210) |
| `WE_EXT_MORE_BASE` | `0x4_00000000` guest-physical (12 regions of 4 GB) | More frames for it, a KVM slot each; guest-physical memory ends at 64 GB (36 address bits) |

The low 64 KB are not present (NULL traps). PIB: `pib_ulpid` `+0x00`, `ulppid` `+0x04`, `hmte` `+0x08`, `pchcmd` `+0x0C`, `pchenv` `+0x10`.

## Conventions

- **Priorities:** (1) safety and security — hypervisor-escape prevention, memory safety, guest isolation; (2) long-term readability; (3) validation that checks behaviour, not just that tests run.
- **Code:** API emulation, loader logic and format parsing in their own modules; named constants, no magic numbers; clear stubs for unimplemented APIs; OS/2 error codes return in EAX.
- **Overflow:** release builds check it too (ADR-0191); an intended wrap is `wrapping_*`, arithmetic on guest values `checked_*` / `saturating_*`, failing the call.
- **Unsafe:** avoid `unsafe` as far as possible: reach for a safe construct or a safe crate API first, and keep what is left small and behind a safe function. It is only for KVM and guest memory, with a safety comment; guest addresses and lengths bounded before use; `src/gui` and `mmpm.rs` are `#![forbid(unsafe_code)]`; `clippy.toml` forbids `std::env::set_var` / `remove_var`.
- **Tests and samples:** every feature or fix comes with tests, and an Open Watcom sample in `samples/` (ok/FAIL lines, scripted where it needs input) with an integration test in `tests/integration.rs`; a test that builds its program itself (make, GCC, clang, Rust) goes into `tests/integration/own_builds.rs`, which CI runs once, in its own entry.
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

- **cgroup** (`src/cgroup.rs`, ADR-0116): a session's first process puts it in a systemd scope (8 GB, 8192 tasks), never leaving a tighter cgroup; `WARPINE_CGROUP=off`.
- **Landlock** (`src/sandbox.rs`, ADR-0111): every process confines itself; a new host path goes into `sandbox::policy`; `WARPINE_SANDBOX=off` disables it and the seccomp filter. Crash dumps go to `$XDG_STATE_HOME/warpine` (`WARPINE_CRASH_DIALOG=off`). `ci/check_desktop.sh` compares confined and open runs on a real desktop (`CHECK_SHOTS=1` also compares screenshots).
- **seccomp** (`src/syscall_filter.rs`, ADR-0124): a deny list per role (`Guest`, `DesktopServer`, `BusServer`); a newly used system call that is denied there needs the ADR revisited; a new role gets its own list.
- **Packages** run in namespaces of their own (ADR-0169, `src/namespace.rs`); where they cannot be made the package is refused, but a confined process hands the start to the session's package starter (ADR-0200). `WARPINE_NAMESPACES=off` runs them without.
- **Session services:** the service manager `warpine --services` (ADR-0186, `WARPINE_SERVICES=off`); one that dies (ADR-0223: callers get an error, nothing is sent again, a new manager takes the services on by its record); asynchronous I/O `WrpIo*` (ADR-0185, `loader/wrp_io.rs`, bounds-checked as any call's); the host's session bus only through Warpine's own client (`src/hostbus/`, ADR-0171; `WARPINE_NOTIFICATIONS=auto|host|desktop`, tests pin `desktop`).
- **Profile and Shell:** the user profile's writes hold a cross-process lock (`profile::lock`, `ProfileTable::with_lock`, `Workplace::with_store`); `libwps` takes object handles from `WrpWpsReserveHandle` (ADR-0130 addendum). The Shell's desktop is `WPSHELL /DESKTOP` (ADR-0190, 0192, 0199; `session_restore.rs`).
- **Parsers of untrusted input are fuzzed** (`fuzz/`, ADR-0112: `fuzz/seed.sh`, `fuzz/run.sh <target> [seconds]`); a new parser of guest- or file-supplied data gets a target.
- **Guests never reach** the host environment, host Unix sockets or host paths outside their drives (ADR-0066).
- **Third-party inputs are pinned and verified:** dated downloads with SHA-256, full commit SHAs, `deny.toml` for crates.
