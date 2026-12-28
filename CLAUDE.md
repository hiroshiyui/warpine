# CLAUDE.md

Guidance for AI agents working in this repository. It holds the rules and where to look; the detail is in the documents named here. Keep it short.

## Project

Warpine is an OS/2 compatibility layer for Linux, like WINE for OS/2: 32-bit (LX) programs run natively under KVM. 16-bit programs and DLLs (NE) are refused; the 16-bit calls 32-bit programs make stay (`loader/far16*.rs`, ADR-0220; a further one is added on evidence). GPL-3.0-or-later (ADR-0074).
- **Goal:** an OS/2-alike API and runtime as the foundation of a Free Software platform — API-compatible, not a clone. Anything needing proprietary IP is skipped, not worked around.
- **Near-clean-room, blackbox policy:**
  - behaviour from public documentation only (IBM's references, the Warp 4 Toolkit headers, osFree / ReactOS); every source used is in [`doc/sources.md`](doc/sources.md);
  - no IBM binaries, ROM dumps or disassembly of OS/2 system libraries; what only a binary could tell stays blocked or gets an own design via an ADR (ADR-0004 addendum);
  - Warpine's own choices are marked unverified, in their ADR and [`doc/unverified.md`](doc/unverified.md);
  - ported software is a reference only when its licence fits GPL-3.0-or-later, judged file by file (ADR-0175);
  - the test oracle is the observable behaviour of Open Watcom-built programs.
- **Ordinals** (ADR-0123): the public ones always; only where no public source gives them, Warpine's own (`# NOTE: Warpine's own ordinal` in the def).
- **Docs:** [`doc/developer_guide.md`](doc/developer_guide.md) (how it is built: modules, SDK, tools), [`doc/reference_manual.md`](doc/reference_manual.md) (what the APIs do; architecture diagram; chapter *The WE Platform*), [`doc/adr/`](doc/adr/README.md) (why), [`doc/TODOs.md`](doc/TODOs.md), [`doc/glossary.md`](doc/glossary.md), [`CHANGELOG.md`](CHANGELOG.md), [`samples/README.md`](samples/README.md). Search them before the code; read sections, never whole files (several are over 200 KB).

## Build & test

```bash
cargo build
cargo run -- samples/hello/hello.exe       # run an OS/2 program
cargo test                                 # 4872 unit tests (4593 warpine + 59 gen_api + 56 lx_link + 21 os2rc + 32 somidl + 6 os2msg + 58 wap + 6 gen_arch + 15 gen_compat + 4 guest_text + 3 gen_vulkan + 3 gen_gl + 16 gen_locales) + 676 integration tests
cargo clippy --all-targets -- -D warnings  # the pre-commit hook runs it, with cargo deny
ci/run.sh push                             # the suite as the pre-push hook runs it, once per push, in CI's pinned image (WARPINE_TEST_ON_HOST=1: the host's compilers); then `pgrep -c -x warpine` must be 0
WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_   # regenerate golden pictures after an intended rendering change
```

- **Helper scripts** (developer guide): `samples/build_we.sh` (every WE sample and app), `tools/quiet.sh CMD` (errors and warnings only), `tools/run_sample.sh PROGRAM` (summary, processes left), `tools/layout.sh TYPE` (offsets at both widths), `ci/gen.sh [check|write]`, `tools/test_counts.sh --check|--write`, `tools/patch.py SPEC.py` (replacements, all or none).
- **Prerequisites:** Linux with `/dev/kvm` on x86_64; Rust 1.100.1 (`rust-toolchain.toml`); `libsdl3-dev`.
- **Integration tests** skip when KVM or a sample is missing: guard with `can_run(sample)`; name samples via `sample_path` / `sample_exists`. GUI tests run on SDL's `dummy` driver under scripts (`WARPINE_GUI_SCRIPT`, `src/gui/gui_script.rs`) and compare dumps with `tests/golden/*.sig`. A test that builds its program itself (make, GCC, clang, Rust) goes into `tests/integration/own_builds.rs`, with the SDK of `shared_sdk.rs`.
- **Samples:** Open Watcom: `./vendor/setup_watcom.sh` once, then `make -C samples/<name>`. GCC / clang (ADR-0101): `samples/build_sdk.sh gcc|clang [sample...]`, tested by `WARPINE_SAMPLES=gcc cargo test --test integration`.
- **Rust guests:** `crates/` and `samples/rust_*`, outside the workspace, on `nightly-2026-11-15`; edition 2024 everywhere. Build command and linker: developer guide.
- **The C SDK** (ADR-0096–0101): `make -C sdk`; a Makefile includes `sdk/os2.mk`. Every declared call is in `targets/os2api.def`; every integer `#define` equals Warpine's constant of that name; structure layouts match Open Watcom's (`tests/sdk_layout`: a new shared structure goes into `fields.inc`). Tools: `lx-link`, `os2rc`, `somidl`, `os2msg`, `wap`; the Workplace Shell classes are `sdk/wps/`.
- **C++** (ADR-0103, 0107, 0207): `$(OS2_CXX)`; libc++ by `./vendor/setup_libcxx.sh`. `callback_leave.rs`'s `leave_of` decides how an exception leaves each kind of call; a new chain ending does not compile until it is decided there.
- **Packages** (ADR-0165, 0211): `warpine NAME.WAP`, confined to its manifest's grants. A new rule for packages goes where the others are, and gets a test with a package that tries it.
- **Debugging** (ADR-0102): `warpine --gdb unix:PATH prog.exe`, symbols from `lx-link`'s `.dbg`; WE too.
- **Warpine's own applications** (ADR-0148, 0150): `apps/` — `textedit`, `wpshell` (the Workplace Shell), `config` (System Setup), `codeinput`, `tableinput`, `pinyin`, `bopomofo` and `japanese` (input method engines, WE DLLs in packages; the last two after `./vendor/setup_chewing.sh`, ADR-0229, and `./vendor/setup_mozc.sh`, ADR-0241), command-line tools. `make -C apps [we|install|package]` after `cargo build --bin lx_link --bin os2rc`.
- **Host settings** (`src/settings/`, ADR-0225): a new user setting is a row of `table.rs` (then `WARPINE_UPDATE_SETTINGS=1 cargo test --bin warpine settings::table`), any other `WARPINE_*` variable goes into its `NOT_SETTINGS`; code reads the variable. What starts Warpine for a guest puts `--` (`END_OF_OPTIONS`) before the program; what starts a process serving the session calls `without_run_only`.
- **CI** (ADR-0106): `ci/run.sh [watcom|own-builds|push|lint|fuzz-1|fuzz-2|fuzz-3|gcc|clang|abuse]` runs the workflow's matrix locally. A package-list change bumps `IMAGE_REVISION`; after a pin change, add the digest line to `ci/image.digest`. After pushing, check the Actions run; never release on a red CI.
- **Generators** (`ci/gen.sh write` runs them; each has a test that fails when stale):
  - `gen_api`: `targets/os2api.def` is the single source of ordinals. After a header changes: `gen-we-calls` and `gen-rust-sys`. What a call or header promises is its line in `targets/api_marks.toml` (ADR-0243: stable, provisional, private), then `gen-marks`; `gen-abuse` puts a stable call among those `samples/api_abuse` makes wrongly (ADR-0244; what it needs to succeed, or why it is not made: `hints.inc`); then `gen-record` writes it down (`targets/api_record.txt`), and refuses when a stable thing changed: delete its line only if that is meant. An ordinal is never used twice. Programs of older releases (`tests/old_programs`) are never built again.
  - `gen_arch` (ADR-0021): a new, renamed or removed module needs `doc/architecture/layers.toml` and `-- render`.
  - `gen_compat -- render` (ADR-0033): after an API is added, removed or stubbed.
  - `gen_locales` (ADR-0234, after `./vendor/setup_cldr.sh`): `src/uls/texts.rs`, after a language or territory joins `settings/locale_names.rs`.
  - A file a fuzz target includes by `#[path]` (`fuzz/fuzz_targets/`) must not name modules the target lacks: `cargo check --bins` in `fuzz/` shows it.

## WE (Warpine Executable)

Warpine's 64-bit format and platform (ADR-0179, 0180; never "64-bit OS/2"). The contract is the reference manual's chapter *The WE Platform*; the call boundary: ADR-0213 and its addenda.

- **Build:** `lx-link --we` links x86-64 objects (`$(OS2_WE_CFLAGS)`, `$(OS2_WE_CRT0)`, `$(OS2_WE_LIBC)`; `samples/we_hello`). `ULONG` stays 32-bit, the `_PTR` types are pointer-sized (ADR-0214). No 32-bit DLLs in a WE process.
- **The call boundary** is `loader/we_exec.rs`: the generated `WE_CALLS`, each with one route (`route`) and reach (`reach`; `REACH_COUNTS`, `PARTLY` change only by decision). Arguments `we_args.rs`, structures `we_structs.rs` / `we_convert.rs`, threads `we_thread.rs`.
- **Memory past 4 GB:** the pool's window (`OBJ_ANY`, ADR-0187) and the reservation area (`WRP_OBJ_AREA`, `WrpAllocMem`; `we_ext.rs`, ADR-0210).
- **Handlers take pointers at the program's width:** one handler for both widths takes `guest_ptr::GuestPtr`s, made only at the call boundary, and reaches memory through `read_at` / `write_bytes_at` / `string_cp_at` … or `through_low`; a pointer that is no memory is `guest_ptr::NO_MEMORY`.
  - **A new call with pointers** joins its module's table — `we_native.rs`'s `WE_NATIVE`, `we_pm.rs`'s `PM_WHOLE`, `we_sized.rs` (its pointers' lengths), `we_sub.rs`, `som_at` / `bus_at` — and the three-place list (`loader/we_places.rs`, `WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places`).
  - **A message whose parameter is a value kept for the program** joins `value_mparams` (ADR-0214). **A pointer Warpine keeps** is a stand-in (`we_alias.rs`) with a `Keeper` that releases it; a new SOM table keeping one joins `SomRuntime::keeps` and `forget_words`.
- **Tests:** `samples/we_places`; the WE samples run with `WARPINE_HIGH_MEMORY=area` too (a line in `tests/we_area_gaps.txt` is a regression).
- **Calls into the program** are built by `vcpu.rs`'s `set_up_guest_call`; every kind is a row of `loader/we_calls_in.rs`, and a new one fails its tests until it is decided there.

## Architecture in brief

1. **Execution:** `Loader::load` maps the executable, `Loader::run` runs a vCPU (`vcpu.rs`). API calls are INT 3 thunks at `MAGIC_API_BASE` + ordinal; the VMEXIT goes to `api_dispatch.rs`: the registry (`api_registry.rs`, 1875 entries) or a sub-dispatcher (VIO / KBD / MOU, PMWIN, PMGPI) — 2386 entry points (`--compat`).
2. **Threads and memory:** one OS/2 thread = one host thread with its own vCPU, paged at ring 3 (ADR-0113, 0088; NX mandatory, ADR-0131).
   - Warpine never reads or writes its protected memory through a guest-given address: `guest_read*` / `guest_write*` refuse it (`guest_mem::protected`); only Warpine's own set-up uses `system_read` / `system_write*`, as must any new structure there. The host never walks guest page tables.
   - The stack must take the largest frame the host builds (`frame_fits`, `MAX_HOST_FRAME_BYTES`). Page states: `vmem.rs`, `page_map.rs`; the memory map: `constants.rs`.
   - **Lock order** (`mutex_ext::Ordered`, `loader/mod.rs`'s `LOCK_LEVEL_*`, checked in debug builds, ADR-0191 / 0193): `module_loads` before every other; `handle_mgr` → `profiles` → `drive_mgr`; pointers → `window_mgr` → a surface. Never call the desktop link under the window manager's lock.
3. **Guest calls from the host** run as call chains on the guest's thread (`pm_hook.rs`: `ApiResult::CallChain`, `ChainThen`, ADR-0026).
4. **PM:** API threads rasterise into per-frame surfaces (`src/gui/surface.rs`); the GUI thread composites them (`sdl_renderer.rs`), alike on every compositor path (shadows ADR-0195; motion: `gui/effects.rs` how, `gui/window_effects.rs` which, ADR-0216; tests pin `WARPINE_ANIMATIONS=off`). Controls fill backgrounds through `Loader::fill_background` (ADR-0208). Input waits in one system queue (`pm_input.rs`, ADR-0051 / 0058); fingers become the mouse before it (`gui/touch.rs`, `loader/pm_touch.rs`, ADR-0240). One desktop server process per session (`src/desktop/`, `gui/desktop_server.rs`; a protocol change bumps its version; `WARPINE_DESKTOP=local` keeps it in-process); its clients are not trusted, and session state it alone holds joins its record (`desktop/state.rs`, ADR-0224) or `SdlRenderer::send_again`. The process manager is part of it (`desktop_server/processes*`, `src/keeper/`, ADR-0231): no program may reach it.
5. **Processes:** each OS/2 process is a host process (ADR-0020) in the login's session (ADR-0163; `WARPINE_SESSION=private`), which shares memory, semaphores, queues and pipes (ADR-0049, 0050, 0022).
6. **Files:** drives map to host directories via the VFS (`vfs*.rs`), always from the drive's root descriptor with `openat2(RESOLVE_BENEATH)` (ADR-0009). A file's I/O runs outside the drive manager's lock (`DriveManager::io_target`, ADR-0168; a backend never takes a `SharedState` lock).
7. **Built-in modules** each have an ordinal base (`constants.rs`, `module_base`); PM sub-dispatcher arms must match `doc/os2_ordinals.md`.
8. **Input methods** (ADR-0215, `src/input/`; programs' calls, OS2IM, `loader/im32.rs`): what is typed is never logged, and an engine's package may tell nobody. The user's list of them is in the user profile, read by the launcher (`input/choice.rs`). The on-screen keyboard is the desktop server's (`desktop_server/screen_keyboard.rs`): it moves the desktop's picture, so the server has the screen's coordinates and the desktop's (`Panel::pan`, developer guide). A change of the messages goes into `input/proto.rs`, `warpine-os2`'s `ime_wire.rs` and `sdk/libc/wrpime.c`.
9. **Locales** (ADR-0233 – 0237): each POSIX category is chosen alone, and the language never follows from the region; the languages are an ordered list, and a program's translations lie in `LANG` beside it (`loader/translations.rs`; new WE programs link with `--utf8`). `loader/locale.rs` decides, `loader/locale_formats.rs` has the formats; LIBUNI is `loader/libuni*` over `src/uls/` (one handler for both widths, calls known by name, no place in the WE tables). The C library's `<locale.h>` (`sdk/libc/locale.c`) is on LIBUNI; what follows a locale looks at `__libc_locale` alone.
   - **Warpine's own texts:** a new one is English in the code's list (`src/texts.rs`, an application's `texts.def` with `T( NAME )`, the Shell classes' `sdk/wps/wptexts.def` with `TR( "…" )`) and needs both translations in `texts/<locale>/*.po`, or a test fails.
10. **Message bus** (ADR-0166, 0167): one broker per session (`src/bus/`, `loader/bus_api.rs`); services in `sdk/include/wrpsvc.idl`.
11. **Vulkan** (ADR-0217, `src/gpu/`, `loader/vulkan*.rs`): WE programs' calls run in a graphics process of the program's own, the only kind that loads a driver. A call is a `VULKAN` line in `os2api.def`, then `gen_vulkan write` (after `./vendor/setup_vulkan_headers.sh`). A sample's shaders become its committed `shaders.h` by `tools/shaders.sh SAMPLE`.
    - **OpenGL 1.1** (`src/gpu/gl/`, `loader/opengl*.rs`), for both widths, in the same process: tables and `sdk/include/GL/gl.h` by `gen_gl write` (after `./vendor/setup_opengl_registry.sh`); a pointer's length is a rule in `gpu/gl/sizes.rs`, used on both sides.
    - **OpenGL ES with EGL** (`src/gpu/gles/`, `loader/egl*.rs`, `loader/gles*.rs`), WE only: the same generator and process, rules in `gpu/gles/sizes.rs`. `lx-link` tells names OpenGL has too apart by the module (`GLESV2.glClear`, `GL_LINK_NAME`).

## Conventions

- **Priorities:** (1) safety and security — hypervisor-escape prevention, memory safety, guest isolation; (2) long-term readability; (3) validation that checks behaviour, not just that tests run.
- **Technical decisions** follow the twelve factors (https://12factor.net/); the ADR names the factor.
- **Code:** API emulation, loader logic and format parsing in their own modules; named constants, no magic numbers; clear stubs for unimplemented APIs.
- **Overflow:** release builds check it too (ADR-0191); an intended wrap is `wrapping_*`, arithmetic on guest or client values `checked_*` / `saturating_*`, failing the call.
- **Unsafe:** avoid `unsafe` as far as possible: a safe construct or crate API first; what is left is for KVM and guest memory, small, behind a safe function, with a safety comment; guest addresses and lengths bounded before use. `src/gui` and `mmpm.rs` are `#![forbid(unsafe_code)]`; `clippy.toml` forbids `std::env::set_var` / `remove_var`.
- **Tests and samples:** every feature or fix comes with tests, and an Open Watcom sample in `samples/` (ok/FAIL lines, scripted where it needs input) with an integration test in `tests/integration.rs`. A fix's test is shown to fail on the old code.
- **When in doubt** about scope or meaning, ask.

### After every change

1. Update `README.md`, `CHANGELOG.md`, `doc/*.md`, `samples/README.md` and this file when its facts change; remove finished items from `doc/TODOs.md`; record unverified choices.
2. An architectural decision (module slot, storage format, threading or rendering model, dependency, policy) gets an ADR in `doc/adr/` (next number, Nygard format, listed in its README); a changed decision supersedes the old record.
3. Add the missing tests, run clippy and the generator checks.
4. After fixing a bug, look for the same bug elsewhere.

### Commits and releases

- Commit by topic, as Conventional Commits (skill `commit-and-push`); never skip the hook (`--no-verify`). Release: skill `release-engineering`.

### Security rules

- **Landlock** (`src/sandbox.rs`, ADR-0111): every process confines itself; a new host path goes into `sandbox::policy`.
- **seccomp** (`src/syscall_filter.rs`, ADR-0124): a deny list per role; a newly used system call that is denied there needs the ADR revisited; a new role gets its own list.
- **cgroup** (`src/cgroup.rs`, ADR-0116): 8 GB and 8192 tasks a session. **Packages** run in namespaces of their own (`src/namespace.rs`, ADR-0169, 0200).
- `WARPINE_SANDBOX=off`, `WARPINE_CGROUP=off` and `WARPINE_NAMESPACES=off` switch these off for one run.
- **Session services** (`warpine --services`, ADR-0186, 0223); the host's session bus only through Warpine's own client (`src/hostbus/`, ADR-0171; tests pin `WARPINE_NOTIFICATIONS=desktop`).
- **Profile:** the user profile's writes hold a cross-process lock (`profile::lock`, `ProfileTable::with_lock`, `Workplace::with_store`).
- **Parsers of untrusted input are fuzzed** (`fuzz/`, ADR-0112: `fuzz/seed.sh`, `fuzz/run.sh <target> [seconds]`); a new parser of guest- or file-supplied data gets a target.
- **Guests never reach** the host environment, host Unix sockets or host paths outside their drives (ADR-0066).
- **Third-party inputs are pinned and verified:** dated downloads with SHA-256, full commit SHAs, `deny.toml` for crates.
