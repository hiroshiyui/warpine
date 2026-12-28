# ADR-0102: A debug companion for GDB: lx-link keeps the DWARF beside the LX program

- **Status:** Accepted; builds on ADR-0095
- **Date:** 2026-11-21
- **Sources:**
  - The ELF and System V i386 ABI specifications: sections, symbols and program headers.
  - The DWARF 4 and 5 standards: which sections a debugger reads, and that their cross-references are section offsets.
  - GDB's manual: `symbol-file`, `add-symbol-file -o`, the remote protocol's initial stop, `tcp auto-retry`.

## Context

M4's first part: source-level debugging of programs from GCC and clang. Warpine has a GDB stub (`--gdb <port>`) with registers, memory, breakpoints and stepping, but GDB knew nothing of the program: no symbols, no lines, no types.

The LX format has no place for DWARF, and `lx-link` dropped every section that is not loaded.

## Decision

1. **The debug companion.**
   - When an input object has `.debug_*` sections, `lx-link` writes `<output>.dbg` beside the program. `--debug-file PATH` names it; `--no-debug-file` turns it off.
   - It is an ELF32 i386 executable holding:
     - `.text` and `.data` at the addresses they have in the program, with their linked bytes (relocations applied), and `.bss`, plus two `PT_LOAD` program headers;
     - the inputs' debug sections, joined by name in input order;
     - the global symbols, as functions or objects by the section they are in.
2. **Debug relocations** are applied against the final layout:
   - a place in another debug section is its offset in the joined section;
   - a place in the program is its address;
   - a section the link dropped (`--gc-sections`), or an undefined symbol, is 0.

   Relocation types a debug section has but the program could not (thread-local variables) are left as they are.
3. **Using it:**

   ```bash
   warpine --gdb 1234 prog.exe
   gdb -ex 'symbol-file prog.dbg' -ex 'target remote :1234'
   ```

   A DLL, which the loader moves, takes `add-symbol-file mod.dbg -o <load address − link address>`.
4. **The stub's first stop.**
   - The vCPU reports its stop at the entry point before a client attaches.
     The stub now takes that stop when the client connects, so the first registers GDB reads are the entry point's (they were zeros), and the first `continue` waits for a real stop.

## Warpine's choices (unverified)

- **The file:** a separate ELF file rather than DWARF inside the LX file. Nothing defines where the latter would live, and GDB reads the former as it is.
- **Local symbols** are not in the companion's symbol table; the DWARF describes static functions and variables.

## Consequences

- **GDB debugs C programs at the source level:** breakpoints by function and line, arguments and locals, structures through pointers, `finish` with the return value, backtraces, globals. This holds for GCC's and clang's DWARF 5 alike.
- **`samples/c_gdb_test`** (built with `-g -O0`) is debugged by GDB in the integration test `gdb_debugs_a_c_program_at_the_source_level`, for both compilers.
- **Tests:**
  - `lx_link.rs`: joining and relocating debug sections, the companion as an ELF file (`object` reads it back), the flags;
  - `tests/integration.rs`: the GDB session.

## Addendum (2026-12-09): a Unix socket for the client

The stub listens on 127.0.0.1 and takes a client only of Warpine's own user (the kernel's TCP table names the peer socket's owner; review finding 17).
A package's process of the same user whose manifest grants `network = "client"` or `"server"` shares the host's network and could still connect (code review 2026-12-08).
Telling it apart needs the client's process:
the TCP table gives its socket's inode, but finding the process that holds it, and its mount namespace, means reading `/proc/<pid>/fd` and `/proc/<pid>/ns/mnt` of another process, which Landlock refuses to a confined process for any process outside its domain (tried:
every client was refused). GDB's attach sequence leaves no place for a token before it reads registers.

- **`--gdb unix:PATH`**:
  the stub listens on a Unix socket at the host path `PATH`, bound before the process confines itself (Landlock would not let it make the file) and before a package's network filter.
  GDB connects with `target remote PATH` (GDB's manual, "Connecting to a Remote Target":
  a local Unix-domain socket by its path; GDB 18 tried, `unix::PATH` is not taken).
- **Who reaches it:**
  its file has mode 0600 (connecting needs write permission); the client's user is taken from `SO_PEERCRED` and must be Warpine's; a package's process in its mount namespace (ADR-0169) does not see the path at all.
  Packages run without namespaces (`WARPINE_NAMESPACES=off`, or where they cannot be made) still could, if they can name it.
- **One client:** the socket's file is removed once the client is in; a file already at `PATH` is left alone and the program runs without a debugger.
  - **Later (2026-12-10, code review):**
    confined to its sandbox, the process can remove the file only where its Landlock policy lets it (its runtime and data directories); elsewhere, or when the program ended before a client came, the file stayed, and the next run at that path had no debugger.
    A socket file nobody listens on (connecting is refused) is now replaced when the stub binds, before the sandbox; a live socket and any other file are still left alone (`stale_socket`).
- `--gdb <port>` stays as it was.

**Warpine's own (unverified):** the `unix:` prefix, the mode, refusing an existing file but a stale socket, removing it at the first client.

**Tests:**
`gdb_stub.rs`'s `gdb_addresses_are_ports_or_unix_sockets`, `a_unix_socket_listens_for_this_user_alone` and `a_stale_unix_socket_is_replaced`; `gdb_listens_on_a_unix_socket` (a client answered, the file gone once it is in); a GDB 18 session over the socket read registers by hand.

## Addendum (2026-12-13): a TCP port only on request

- **The gap left (2026-12-09):**
  a package's process of the same user with `network = "client"` or `"server"` can reach `--gdb <port>` on 127.0.0.1, and attach to the program being debugged:
  the stub's check is the peer's user, which is the same.
  A confined Warpine cannot look into another process to tell a package's client (Landlock keeps `/proc/<pid>` of processes outside its domain from it), and GDB's remote protocol has no authentication (its attach sequence reads registers before any `monitor` command could carry a token).
- **The decision:**
  `--gdb <port>` is refused unless the user sets `WARPINE_GDB_TCP=1` (`gdb_stub::GDB_TCP_ENV`, `GdbAddress::allowed`), the refusal naming `--gdb unix:PATH` as the way:
  a Unix socket of mode 0600, whose path a package's mount namespace does not hold.
  With the variable set, the port listens as before, the user having accepted that any local process of theirs can reach it.
  The documentation shows `unix:PATH` first.
- **Not done:** looking up a TCP peer's process (`/proc/net/tcp` inode, then `/proc/*/fd`) to tell a package's: racy, and closed to a confined Warpine anyway.
- **Tests:** `gdb_stub.rs`'s `a_tcp_port_needs_the_users_opt_in`; the integration tests that use a port set the variable.

