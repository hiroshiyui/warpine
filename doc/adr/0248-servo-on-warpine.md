# ADR-0248: Porting Servo, and what WE needs for it

## Status

Accepted (2026-12-29)

## Context

Warpine is to become a practical platform, and a platform without a browser is not one.
[Servo](https://servo.org/) is a browser engine made to be embedded, in Rust, with a new release each month.
It is also far larger than anything that runs on WE today: a port finds what samples do not, and what it needs (threads, a POSIX layer, Rust's `std`) serves every other program.

**What Servo is,** by its version 0.9.0 (sources below):

| | |
|---|---|
| Licence | MPL-2.0, as SpiderMonkey's Rust wrapper `mozjs`. Section 3.3 allows it in a larger work under the GPL, unless a file says otherwise: judged file by file (ADR-0175) |
| Releases | monthly, breaking changes expected; one every six months gets security fixes for about nine |
| Drawing | OpenGL 3.2 or OpenGL ES 3.0, also for its software context, which wants a software OpenGL |
| Processes | one by default (`Opts::multiprocess` is false). Its sandbox knows a few systems and ends the program on others |
| JavaScript | SpiderMonkey, C++. Without the feature `js_jit` it is built with `--disable-jit` |
| Can be left out | WebGPU, WebXR, WebGL, developer tools; GStreamer (a stand-in without media is always there) |

**What WE has already:** OpenGL ES 3.2 with EGL (ADR-0217), sockets, 64 GB of address space, executable memory by `DosSetMem` (ADR-0131), input methods, packages with grants.

**What stops it, before Servo's own code matters:**

1. **A program must fit below 16 MB.** `lx-link` and the loader place its code, data and stack under `0x01000000`, where the API thunks begin. Servo will not fit. A WE DLL has no such limit: the allocator places it.
2. **No thread-local storage.** `lx-link` refuses a file with a TLS section. Rust's `std`, C++ and SpiderMonkey use it.
3. **No GOT relocations** (`R_X86_64_GOTPCREL` and its relaxed forms). Rust's and other people's objects have them.
4. **A small C++ library.** It is built without threads, streams, localization, a file system and a steady clock; Mozc failed on that (ADR-0241). SpiderMonkey is larger and needs more of it.
5. **No POSIX layer and no `std`:** WE's Rust programs are `no_std`.

**The second one is a promise, not only a gap.**
In the psABI, thread-local variables lie just below the address in FS, and the word at `%fs:0` holds that address itself. Compilers know no other register for it.
In a WE program FS points to the 64-bit TIB, whose first word is the head of the thread's handler chain (`tib_pexchain`).
The SDK's `setjmp` and C++ unwinder read it there, and they are linked into programs and DLLs. What is built for 1.0 runs unchanged on every 1.x (ADR-0243).
So a DLL built for 1.0 as things are could never be used by a program with thread-local storage.
The other gaps only add something, and can be closed at any time.

## Decision

### 1. Servo is ported, as a proof first

- **The aim** is a browser as a WE program in a package. Until stage 6 it is called an experiment, in its window and in the documents, and advises against logging in to accounts that matter.
- **It comes after 1.0** and does not hold it up, but for point 2.
- **Each stage is worth having without the next,** ends with its proof, and starts only on the maintainer's word.

### 2. Before 1.0: FS belongs to thread-local storage

In the round of the WE contract (round 9 of the plan):

- **The contract says:** FS and what lies at it are for the compiler's thread-local storage. The TIB is found by `DosGetInfoBlocks` alone.
- **The handler chain's head moves.** `%fs:0` holds its own address; the SDK's `setjmp` and unwinder find the chain through the TIB's address, kept beside it.
- **A bit in the WE header** says that a module follows this rule. `lx-link` sets it from then on.
- **Older programs keep running** (`tests/old_programs` holds some of v0.7.0): in a process whose program lacks the bit, `%fs:0` is the chain's head as before.
  A process has one rule: a DLL of the other kind is not loaded, with an error of its own and a line that says to build it again.
- 32-bit programs keep FS as OS/2 has it.

If this is not wanted, the other way is **emulated TLS** (`-femulated-tls`; Rust's `std` with keys): no change of the contract, a call at each access, and every C, C++ and Rust library of others built specially. It stays the fallback.

### 3. The stages

| Stage | What is built | Its proof |
|---|---|---|
| **0** | Programs past 16 MB, placed as DLLs are, below 2 GB (`-mcmodel=small`); TLS sections in `lx-link`, the loader and each thread's start, for DLLs loaded later too; GOT relocations, relaxed or through a table | a program of 100 MB; thread-local variables of C, C++ and Rust in many threads and in a DLL |
| **1** | `libwposix`: numbers for files, sockets and pipes alike, `poll`, `mmap` and `mprotect` over the memory calls, pthreads over threads and semaphores; libc++ with threads, streams and clocks | SQLite's tests with threads; the C++ library's own tests, a chosen part |
| **2** | Rust's `std` for WE | `std`'s tests, a chosen part; `tokio` and `hayro` (a PDF renderer) run |
| **3** | SpiderMonkey without JIT | its shell passes a chosen part of test262 |
| **4** | Servo in one process, drawing with OpenGL ES in a PM window | static pages; then a chosen part of the web platform tests |
| **5** | Input methods, clipboard, downloads, file dialogs, the `.WAP` package | daily reading |
| **6** | JIT, several processes in a sandbox, a security review | speed measured; the review's findings closed |

Parts that a chosen test set leaves out are written down, so that "passes" says what it means.

### 4. The POSIX layer is a library

- `libwposix` is linked into the program that wants it, over calls that are public already. There is no POSIX module, and OS/2's API stays the platform's.
- `fork` fails with `ENOSYS`; `posix_spawn` starts programs. A call that cannot be kept fails, and never says that it was done.
- Where a public call is missing for it, that call is added for all programs, with its own decision.

### 5. Rust's target is of the `unix` family

`target_os = "warpine"`, `target_family = "unix"`. Most crates ask for the family only; without it nearly each of Servo's several hundred would need a patch.

- **The price:** a `warpine` part of the `libc` crate, and crates that take `unix` for Linux, found one by one.
- **`std` and `libc` are kept as patches** against pinned versions and built with `build-std`. Offering the target to Rust (tier 3) is a later question.
- The `no_std` crates (`warpine-os2`) stay as they are.

### 6. One pinned version, patches of our own

- One release of Servo is fetched by a script (`vendor/setup_servo.sh`) with its digest, and changed by patches kept here. It is followed to a newer one only when a stage is done, preferably to one with long support.
- **No code, text or issue made here is sent to Servo.** The project has a strict "No AI" policy, and Warpine is written with an AI tool.
  A person may report a bug in their own words, with a smallest test for it. Its rule is read again before anybody proposes otherwise.
- It is no part of `cargo build`, the push hook or the regular CI; a job of its own, started by hand, builds it.

### 7. Security

A browser runs code from strangers.

- Its package gets the network, the graphics card, its own folder and a downloads folder, and nothing else (ADR-0165, 0169).
- A page that breaks the engine has what the package has, and all of the browser's own data: in one process, no page is kept from another. Hence the experiment's warning until stage 6.
- Without the JIT no memory of the program needs to be both written and run. The JIT must keep to that as well.
- A release that has known holes fixed in a newer one is not offered for daily use.

**Twelve factors:**
the engine, its patches and its toolchain are declared and pinned ([dependencies](https://12factor.net/dependencies)); fetching and building it is a stage apart from running it ([build, release, run](https://12factor.net/build-release-run)).

## Addendum 2026-12-29: what decision 2 lacked

Found by holding the decision against the code. It corrects decision 2, and moves a part of stage 0.

- **A version instead of a bit.** v0.8.0 does not look at the reserved byte of the WE extension (`src/lx/we.rs`), so it would load a module with a new bit and read FS wrongly.
  The extension gets version 2, which every earlier Warpine refuses with "a later version (needs a newer Warpine)". From version 2 on, unknown bits are refused as well.
- **There are more readers of FS than the handler chain's.** The SDK's C++ unwinder reads the stack's limits at `%fs:8` and `%fs:16` (`sdk/libcxx/unwind.c`). Chain and limits both come from the TIB then.
- **A fixed area at FS is written down,** or the same change comes back in 1.x:

  | At | What |
  |---|---|
  | `%fs:0` | its own address (the psABI) |
  | `%fs:8` | the TIB's address |
  | `%fs:0x28` | the stack protector's value, where GCC and clang look for it |
  | the other words below `%fs:0x40` | reserved, 0 |

- **Thread-local storage is built before 1.0,** in the same round: TLS sections in `lx-link`, the loader and each thread's start, for programs and DLLs. A promise that nobody has used is no basis for 1.0.
  Programs past 16 MB and GOT relocations stay after 1.0. The round is one of its own (9b of the plan).

The words after `%fs:0`, their size included, are Warpine's own (unverified).

## Alternatives not taken

- **The host's browser in a window:** quick, but no program of the platform's, and not there where the host has none (the reason of ADR-0215).
- **A small browser in C:** less to port, but most pages need more than it shows, and it would prove little of threads, `std` and graphics.
- **Its own target family for Rust:** cleaner, and right for a platform that is no Unix; but every crate would have to learn it.
- **All of stage 0 before 1.0:** the meaning of FS is a promise, and thread-local storage proves it (addendum). The rest would hold up 1.0 for nothing.
- **Stages 0 to 2 without naming Servo:** the same work, without anything to say when it is enough.

## Consequences

- Before 1.0 there is one more change of the WE contract. Programs built before it run on; DLLs built before it are built again for new programs.
- Two rules for FS stay in the loader for as long as programs of 0.x are to run.
- Ports of other large programs in C, C++ and Rust need the same first three stages.
- The work is large and its later stages cannot be estimated yet; stage 3 is where it may fail, and what is behind it stays useful.
- Disk and build time: Servo and SpiderMonkey are built from source, by those who want them.

## What is not verified

- That Servo's OpenGL ES 3.0 fits Warpine's: extensions it asks for were not looked at.
- That SpiderMonkey without JIT needs no signals from the system.
- How large Servo is as a WE program; "will not fit" below 16 MB is an estimate, from an engine of this size elsewhere.
- That SQLite's, `std`'s and the other test sets can be built as their stage supposes.

## Sources

- Servo 0.9.0:
  [`rendering_context.rs`](https://github.com/servo/servo/blob/v0.9.0/components/shared/paint/rendering_context.rs), [`opts.rs`](https://github.com/servo/servo/blob/v0.9.0/components/config/opts.rs), [`sandboxing.rs`](https://github.com/servo/servo/blob/v0.9.0/components/constellation/sandboxing.rs), [its features](https://github.com/servo/servo/blob/v0.9.0/components/servo/Cargo.toml)
- `mozjs`: [`makefile.cargo`](https://github.com/servo/mozjs/blob/main/mozjs-sys/makefile.cargo), [`Cargo.toml`](https://github.com/servo/mozjs/blob/main/Cargo.toml)
- The Servo book:
  [releases with long support](https://book.servo.org/embedding/lts-release.html), [AI usage](https://book.servo.org/policy/ai-usage.html); [the first release on crates.io](https://servo.org/blog/2026/04/13/servo-0.1.0-release/)
- [Rust's target tier policy](https://doc.rust-lang.org/rustc/target-tier-policy.html)
- [System V psABI for AMD64](https://gitlab.com/x86-psABIs/x86-64-ABI), and Ulrich Drepper's [ELF Handling For Thread-Local Storage](https://www.akkadia.org/drepper/tls.pdf)
- [Mozilla Public License 2.0](https://www.mozilla.org/en-US/MPL/2.0/)
