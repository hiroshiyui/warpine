# CLAUDE.md

Guidance for AI agents working in this repository. It holds the rules and where to look; the detail is in the documents named here. Keep it short.

## Project

Warpine is an OS/2 compatibility layer for Linux, like WINE for OS/2: 32-bit (LX) programs run natively under KVM.
16-bit programs and DLLs (NE) are refused; the 16-bit calls 32-bit programs make stay (`loader/far16*.rs`, ADR-0220; a further one is added on evidence).
GPL-3.0-or-later (ADR-0074).
- **Goal:** an OS/2-alike API and runtime as the foundation of a Free Software platform — API-compatible, not a clone. Anything needing proprietary IP is skipped, not worked around.
- **Near-clean-room, blackbox policy:**
  - behaviour from public documentation only (IBM's references, the Warp 4 Toolkit headers, osFree / ReactOS); every source used is in [`doc/sources.md`](doc/sources.md);
  - no IBM binaries, ROM dumps or disassembly of OS/2 system libraries; what only a binary could tell stays blocked or gets an own design via an ADR (ADR-0004 addendum);
  - Warpine's own choices are marked unverified, in their ADR and [`doc/unverified.md`](doc/unverified.md);
  - ported software is a reference only when its licence fits GPL-3.0-or-later, judged file by file (ADR-0175);
  - the test oracle is the observable behaviour of Open Watcom-built programs.
- **Ordinals** (ADR-0123): the public ones always; only where no public source gives them, Warpine's own (`# NOTE: Warpine's own ordinal` in the def).
- **Docs:** [`doc/developer_guide.md`](doc/developer_guide.md) (how it is built:
  modules, SDK, tools), [`doc/reference_manual.md`](doc/reference_manual.md) (what the APIs do; architecture diagram; chapter *The WE Platform*), [`doc/adr/`](doc/adr/README.md) (why), [`doc/TODOs.md`](doc/TODOs.md), [`doc/glossary.md`](doc/glossary.md), [`CHANGELOG.md`](CHANGELOG.md), [`samples/README.md`](samples/README.md).
  Search them before the code; read sections, never whole files (several are over 200 KB).
  A sentence has a line of its own, so that a search shows little; the manuals say what is, not which round or review made it so.
  Releases before 0.4 are in `doc/changelog/`.

## Build & test

```bash
cargo build
cargo run -- samples/hello/hello.exe       # run an OS/2 program
cargo test                                 # 5403 unit tests + 765 integration tests
cargo clippy --all-targets -- -D warnings  # the pre-commit hook runs it, with cargo deny
ci/run.sh push                             # the suite as the pre-push hook runs it, once per push, in CI's pinned image (WARPINE_TEST_ON_HOST=1: the host's compilers); then `pgrep -c -x warpine` must be 0
WARPINE_UPDATE_GOLDEN=1 cargo test --test integration gui_   # regenerate golden pictures after an intended rendering change
```

- **Helper scripts** (developer guide):
  `samples/build_we.sh` (every WE sample and app), `tools/quiet.sh CMD` (errors and warnings only), `tools/run_sample.sh PROGRAM` (summary, processes left), `tools/layout.sh TYPE` (offsets at both widths), `ci/gen.sh [check|write]`, `tools/test_counts.sh --check|--write`, `tools/patch.py SPEC.py` (replacements, all or none), `tools/doc_lines.py FILE.md…` (breaks long lines).
- **Prerequisites:** Linux with `/dev/kvm` on x86_64; Rust 1.100.1 (`rust-toolchain.toml`); `libsdl3-dev`.
- **Integration tests** skip when KVM or a sample is missing: guard with `can_run(sample)`; name samples via `sample_path` / `sample_exists`.
  GUI tests run on SDL's `dummy` driver under scripts (`WARPINE_GUI_SCRIPT`, `src/gui/gui_script.rs`) and compare dumps with `tests/golden/*.sig`.
  A test that builds its program itself (make, GCC, clang, Rust) goes into `tests/integration/own_builds.rs`, with the SDK of `shared_sdk.rs`.
- **Samples:** Open Watcom: `./vendor/setup_watcom.sh` once, then `make -C samples/<name>`. GCC / clang (ADR-0101): `samples/build_sdk.sh gcc|clang [sample...]`, tested by `WARPINE_SAMPLES=gcc cargo test --test integration`.
- **Packages** (ADR-0165, 0211): `warpine NAME.WAP`, confined to its manifest's grants. A new rule for packages goes where the others are, and gets a test with a package that tries it.
- **Debugging** (ADR-0102): `warpine --gdb unix:PATH prog.exe`, symbols from `lx-link`'s `.dbg`; WE too.
- **Host settings** (`src/settings/`, ADR-0225):
  a new user setting is a row of `table.rs` (then `WARPINE_UPDATE_SETTINGS=1 cargo test --bin warpine settings::table`), any other `WARPINE_*` variable goes into its `NOT_SETTINGS`; code reads the variable.
  What starts Warpine for a guest puts `--` (`END_OF_OPTIONS`) before the program; what starts a process serving the session calls `without_run_only`.
- **CI** (ADR-0106): `ci/run.sh [watcom|own-builds|push|sdk-samples|lint|fuzz-1|fuzz-2|fuzz-3|gcc|clang|abuse]` runs the workflow's matrix locally.
  A package-list change bumps `IMAGE_REVISION`; after a pin change, add the digest line to `ci/image.digest`.
  After pushing, check the Actions run; never release on a red CI.

## Rules for a part

Before changing one of these, read its file in `.claude/rules/` (Claude Code loads it when a file it names is read, not for a search or a shell command):

- `we.md`: WE, Warpine's 64-bit format and platform (never "64-bit OS/2"), its call boundary, pointers in shared handlers: **every handler that takes a pointer**.
- `generators.md`: ordinals, headers, marks and the record, the module diagram, fuzz targets. After any change of an API, a header or a module: `ci/gen.sh write`.
- `sdk.md`: the C SDK, C++, Rust guests, `apps/`.
- `desktop.md`: PM's drawing and input, the desktop server and its protocol, the process manager.
- `graphics.md`: Vulkan, OpenGL, OpenGL ES. `input.md`: input methods, the on-screen keyboard.
- `locales.md`: locales, LIBUNI, and **every text Warpine shows** (it needs its translations).

## Architecture in brief

1. **Execution:** `Loader::load` maps the executable, `Loader::run` runs a vCPU (`vcpu.rs`).
   API calls are INT 3 thunks at `MAGIC_API_BASE` + ordinal; the VMEXIT goes to `api_dispatch.rs`:
   the registry (`api_registry.rs`, 1880 entries) or a sub-dispatcher (VIO / KBD / MOU, PMWIN, PMGPI) — 2456 entry points (`--compat`).
2. **Threads and memory:** one OS/2 thread = one host thread with its own vCPU, paged at ring 3 (ADR-0113, 0088; NX mandatory, ADR-0131).
   - Warpine never reads or writes its protected memory through a guest-given address:
     `guest_read*` / `guest_write*` refuse it (`guest_mem::protected`); only Warpine's own set-up uses `system_read` / `system_write*`, as must any new structure there.
     The host never walks guest page tables.
   - The stack must take the largest frame the host builds (`frame_fits`, `MAX_HOST_FRAME_BYTES`). Page states: `vmem.rs`, `page_map.rs`; the memory map: `constants.rs`.
   - **Lock order** (`mutex_ext::Ordered`, `loader/mod.rs`'s `LOCK_LEVEL_*`, checked in debug builds, ADR-0191 / 0193):
     `module_loads` before every other; `handle_mgr` → `profiles` → `drive_mgr`; pointers → `window_mgr` → a surface.
     Never call the desktop link under the window manager's lock.
3. **Guest calls from the host** run as call chains on the guest's thread (`pm_hook.rs`: `ApiResult::CallChain`, `ChainThen`, ADR-0026).
4. **Processes:** each OS/2 process is a host process (ADR-0020) in the login's session (ADR-0163; `WARPINE_SESSION=private`), which shares memory, semaphores, queues and pipes (ADR-0049, 0050, 0022).
5. **Files:** drives map to host directories via the VFS (`vfs*.rs`), always from the drive's root descriptor with `openat2(RESOLVE_BENEATH)` (ADR-0009).
   A file's I/O runs outside the drive manager's lock (`DriveManager::io_target`, ADR-0168; a backend never takes a `SharedState` lock).
6. **Built-in modules** each have an ordinal base (`constants.rs`, `module_base`); PM sub-dispatcher arms must match `doc/os2_ordinals.md`.
7. **Message bus** (ADR-0166, 0167): one broker per session (`src/bus/`, `loader/bus_api.rs`); services in `sdk/include/wrpsvc.idl`.

## Conventions

- **Priorities:** (1) safety and security — hypervisor-escape prevention, memory safety, guest isolation; (2) long-term readability; (3) validation that checks behaviour, not just that tests run.
- **Technical decisions** follow the twelve factors (https://12factor.net/); the ADR names the factor.
- **Code:** API emulation, loader logic and format parsing in their own modules; named constants, no magic numbers; clear stubs for unimplemented APIs.
- **Overflow:** release builds check it too (ADR-0191); an intended wrap is `wrapping_*`, arithmetic on guest or client values `checked_*` / `saturating_*`, failing the call.
- **Unsafe:** avoid `unsafe` as far as possible:
  a safe construct or crate API first; what is left is for KVM and guest memory, small, behind a safe function, with a safety comment; guest addresses and lengths bounded before use.
  `src/gui` and `mmpm.rs` are `#![forbid(unsafe_code)]`; `clippy.toml` forbids `std::env::set_var` / `remove_var`.
- **Tests and samples:**
  every feature or fix comes with tests, and an Open Watcom sample in `samples/` (ok/FAIL lines, scripted where it needs input) with an integration test in `tests/integration.rs`.
  A fix's test is shown to fail on the old code.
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
