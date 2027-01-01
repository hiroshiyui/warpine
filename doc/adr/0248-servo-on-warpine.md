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

## Addendum 2027-01-01: thread-local storage and the C library (round 9b)

How decision 2 and its first addendum are built, and the last list of errors that 1.0 needs, the C library's.

### What was found first

- **The compilers only ask for a distance from FS.**
  GCC 16, clang 21 and Rust were asked for thread-local variables with the SDK's flags (`-fno-pic`, static).
  They emit `R_X86_64_TPOFF32` for a module's own variables and `R_X86_64_GOTTPOFF` for those another source file defines, never a call of `__tls_get_addr`.
  So a variable of a DLL too has to lie at one distance from FS in every thread.
- **The window FS points at today cannot be used.** It is one address for all threads, so the address of one thread's variable would mean another variable in another thread.
- **A clang object may also ask for an address through a table** (`R_X86_64_GOTPCREL`), for a C++ `extern thread_local` with a constructor.
- **GCC reads the stack protector's value at `%fs:0x28`, clang** (for the SDK's target) **in the variable `__stack_chk_guard`.**
- **The WE extension has just enough room:** a reserved byte and a reserved word. An earlier Warpine checks its size before its version, so the size must stay for the message "needs a newer Warpine" to come.

### 1. Version 2 of the WE extension

Same size, 0x28. `lx-link` writes only this version from now on.

| Field | In version 1 | In version 2 |
|---|---|---|
| the reserved byte | not looked at | the alignment of the module's thread-local block, as a power of two (0 to 12: up to a page) |
| the reserved word | not looked at | the object with the block's first contents, 0 for none |

- The object's pages hold the first contents, its virtual size is the whole block's; what is past the pages is zero. It is read-only, and pointers in it are fixed up as in any object.
- A wrong alignment, object or later version is refused.
- Two fixup sources of WE's own join `SOURCE_OFFSET64`: a distance from FS in 4 and in 8 bytes. Only DLLs need them, since a program's distances are known when it is linked.

### 2. A thread's memory at FS

Each thread of a version 2 process gets a block of its own, below 4 GB, at least 64 KB of address space:

| From low to high | |
|---|---|
| room for DLLs | at least 32 KB, given out downwards |
| the program's block | ends at FS, as the psABI has it |
| FS, at the start of a page | the fixed area of the first addendum |

- **FS holds a real address**, so a pointer to a thread-local variable is good in every thread.
- **`%fs:0x28`** is random, one value for the process.
  The C library gives clang's `__stack_chk_guard` the same value, and both compilers their `__stack_chk_fail`, which ends the process with a message.
  The SDK's flags stay without the protector; a program may turn it on.
- **Warpine reads nothing back from there:** the program can write it, as it can its TIB.
- A program does not load FS. `wrfsbase` stays an invalid instruction.

### 3. Modules and threads

- **A DLL gets its distance when it is loaded.** Before `DosLoadModule` returns, and before the DLL's initialization runs, its block is filled in every thread there is. Threads made later get the blocks of all loaded modules.
  One lock covers both, so no thread is missed.
- **No room left:** `ERROR_NOT_ENOUGH_MEMORY`. `DosFreeModule` gives a DLL's room back. A DLL whose initialization is left by an exception keeps its room, as it keeps its memory (ADR-0207).
- **A module's variables are its own.** `lx-link` refuses to import or export one; a function that returns its address does it.
- **`lx-link`** takes the TLS sections, the two relocations above, and builds the small table for them and for `R_X86_64_GOTPCREL`. No instruction is rewritten.
  The other TLS models (`-fPIC` code) are still refused by name, with the flag to use.
- **Rust:** the WE target says that it has thread-local variables (`#[thread_local]`, nightly). `std`'s come with stage 2.

### 4. The end of a thread

C++ runs the destructors of a thread's `thread_local` objects when the thread ends. Programs call `DosCreateThread` themselves, so the C++ runtime cannot do this alone.

**A new call, `WrpAtThreadEnd(pfn, arg)`** (WARPINE.67, stable, both widths): `pfn(arg)` runs on the calling thread when that thread ends. The runtime uses it for `__cxa_thread_atexit`.

| The thread ends by | Its routines |
|---|---|
| returning, or `DosExit(EXIT_THREAD)` | run, the newest first, while its message queue is still there, out of its critical section, and before the exit list if thread 1 ends as the last thread (with another as the last, no exit list runs) |
| `exit()`, or returning from `main` | its objects are destroyed first, then the static ones, as C++ has it |
| `DosKillThread`, or the process's end by another thread | do not run: the thread may hold the lock they would wait for |

When a DLL is freed, the objects it has in the calling thread are destroyed. Those in other threads are not: they are forgotten, since their destructors are gone.

### 5. One rule for a process

- The program's version decides; for an input method engine, the engine's.
- A DLL of the other version is refused with **`ERROR_BAD_DYNALINK` (213)**, and the log says which module to build again.
  The number is a public one that Warpine gives nowhere else; its use here is Warpine's own (unverified).
- Version 1 processes keep the window and `%fs:0` as the chain's head. `tests/old_programs` holds them to it.

### 6. The SDK follows

- **`setjmp`, `longjmp` and the unwinder** find the chain and the stack's limits through `%fs:8`. Assembler code of others that reads `%fs:0` as the chain must be changed; nothing can detect it.
- **`errno`** becomes a thread-local variable in WE programs, the first user of all this. 32-bit programs keep their word of `DosAllocThreadLocalMemory`.
- **The C++ runtime's count of exceptions** stays in the runtime block, which all modules share (ADR-0107).

### 7. The C library's errors

- **A list of its own,** `targets/libc_errors.toml`, in the form of ADR-0247's: for each function of the stable headers what it returns and what `errno` is when it fails, or that it cannot fail.
- **Which source wins:** C99 and C11; where they leave `errno` open, [POSIX.1-2024](https://pubs.opengroup.org/onlinepubs/9799919799/). What the standards leave undefined is not listed.
- **Held by** a sample, `libc_errors`, at both widths with GCC and clang, compared with the list; and by a unit test that finds a function without an entry, or an `errno` in the source that the list lacks.
- **Found by reading the library, and put right in the round** (each with a test that fails today):

| Today | Then |
|---|---|
| `malloc` of 4 GB or more in a WE program asks for the size's low 32 bits, and returns a block that is too small | a block of that size (`WrpAllocMem`), or `ENOMEM` |
| `fseek` and `ftell` cut positions to 32 bits; `fwrite` cuts a length of 4 GB or more | 64 bits in WE programs; `EOVERFLOW` where a `long` is too small |
| `fread` and `fwrite` multiply without a check | the product is checked |
| `fseek` takes any `whence` as `SEEK_END` | `EINVAL` |
| `fgets` returns a part of a line after a read error; `printf` fails for ever after one error | as C99 7.19.7.2 and 7.19.6.1 say |
| `strtol` and its family take any base | `EINVAL` for one that is none |
| `gmtime` of a year past an `int` gives a wrong one | NULL, `EOVERFLOW` (new in `<errno.h>`) |
| the 129th static object with a destructor is never destroyed | no limit but memory |
| two threads using one stream can spoil its buffer | a lock for each stream (C11 7.21.2); who waits for one in a critical section leaves the section meanwhile |

### 8. The steps

| | Step | Its proof |
|---|---|---|
| 1 | version 2, `lx-link`'s sections, relocations, table and fixups | unit tests; the extension and the fixups are in a fuzz target |
| 2 | the loader: each thread's memory, DLLs, the rule for a process | a sample in C: many threads; a DLL loaded while they run, freed and loaded again; its room used up; a DLL of the other version. `old_programs` unchanged |
| 3 | the SDK: `errno`, `setjmp`, the unwinder, the stack protector | the samples there are, at both widths |
| 4 | `WrpAtThreadEnd`, C++ `thread_local`, Rust's variables | samples in C++ and Rust, each way for a thread to end |
| 5 | the C library's corrections, its list and sample | the comparison with the list |

**Twelve factors:** each thread's state lies in its own memory and goes with the thread ([processes](https://12factor.net/processes), [concurrency](https://12factor.net/concurrency)).

### Not taken

- **Blocks made at a variable's first use, through `__tls_get_addr`:** no limit for DLLs, but all code would need `-fPIC`, and a variable's first use could fail where nothing can report it.
- **Rewriting `R_X86_64_GOTTPOFF` instructions** (the psABI allows it): one load less, for an editor of machine code in the linker.
- **A new size for the extension:** room for more, but older Warpines would call the file damaged.
- **Dropping version 1 now:** allowed before 1.0, and the two rules would become one. It costs little to keep, and the promise's test programs are of that kind.
- **Thread-local variables for 32-bit programs:** FS is the TIB there, as on OS/2.

### Left open

- GDB shows a thread-local variable's address only by hand, from `fs_base`.
- Images past 16 MB, `-fPIC` code and `std`'s thread-locals are after 1.0, as decided.
- `exit` does not destroy what its thread has in a DLL's `thread_local` objects, as it does not run a DLL's static destructors: Warpine ends DLLs only when they are freed.

**Warpine's own, unverified:** the sizes in part 2, the two fixup sources, version 2's fields, `WrpAtThreadEnd` and when it runs, the use of error 213.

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
