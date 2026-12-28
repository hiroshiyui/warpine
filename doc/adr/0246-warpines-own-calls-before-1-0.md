# 0246. Warpine's own calls before 1.0

- **Status:** Accepted
- **Date:** 2026-12-28

## Context

Nothing outside Warpine fixes the 60 calls of its module WARPINE. ADR-0243 marks 16 of them stable, 31 provisional and 13 private, and gives them one last round for corrections before 1.0.0. All 60 were read again, with their structures:

- **Asynchronous I/O** (ADR-0185) has two calls to submit with, for records with and without the upper half of an address; a program sets the address with a macro.
  - Its file offset is a `LONG`: a file past 2 GB can be opened and positioned in (`DosSetFilePtrL`), but not read there asynchronously.
  - Its tag is a `ULONG`. A program wants the address of its own record there, which a WE program's memory past 4 GB does not fit.
- **Host notifications** (ADR-0171) have three calls, each the one before with more arguments. `ulUser` is a `ULONG`, with the same trouble.
- **Three structures have no size:** `WRPPACKAGEINFO`, `WRPBUSMSG` and the I/O request. A field added to one of them would be written past the end of an old program's.
- **The time calls** are stable and in no header. A WE program cannot make them at all.
- **`WrpSetSessionCountry`** was replaced by `WrpSetSessionLocale` (ADR-0233). Nothing but a sample uses it.
- **The C library's stand-in for the runtime block** (`sdk/libc/stdlib.c`) has 8 bytes, of which a WE program's C++ runtime uses 16. It is used only when `WrpQueryRuntimeBlock` fails.

## Decision

### 1. Calls that are replaced

| New | Instead of | What is different |
|---|---|---|
| `WrpIoStart` (62) | `WrpIoSubmit`, `WrpIoSubmit2` | one record for both widths: a size, a pointer, a 64-bit offset, a tag that holds a pointer |
| `WrpIoCollect` (63) | `WrpIoWait` | its record's tag holds a pointer |
| `WrpNotifyHost` (64) | `WrpShowHostNotification`, `…Icon`, `…Ex` | one structure; `ulUser` holds a pointer, and comes back whole in `WM_WRPHOSTNOTE` |
| `WrpQueryPackage` (65) | `WrpQueryPackageInfo` | its structure begins with its size |
| `WrpBusGetMessage` (66) | `WrpBusReceive` | the same |
| — | `WrpSetSessionCountry` | `WrpSetSessionLocale` does it, given the whole locale: `COUNTRY=…` alone sets the language and the other aspects back |

```c
typedef struct _WRPIOREQUEST {      /* 32 bytes; 40 in a WE program */
    ULONG     cb;                   /* sizeof( WRPIOREQUEST ), in each record */
    ULONG     ulOp;                 /* WRPIO_READ, _WRITE, _RECV, _SEND */
    ULONG     hHandle;
    ULONG     cbBuffer;
    PVOID     pBuffer;
    ULONG_PTR ulTag;
    LONGLONG  llOffset;             /* or WRPIO_POSITION */
} WRPIOREQUEST, *PWRPIOREQUEST;

typedef struct _WRPIORESULT {       /* 12 bytes; 16 in a WE program */
    ULONG_PTR ulTag;
    ULONG     ulResult;
    ULONG     cbDone;
} WRPIORESULT, *PWRPIORESULT;

typedef struct _WRPHOSTNOTE {       /* 32 bytes; 48 in a WE program */
    ULONG     cb;
    ULONG     fl;                   /* 0 */
    PCSZ      pszSummary;
    PCSZ      pszBody;
    PCSZ      pszActions;
    HPOINTER  hptrIcon;
    HWND      hwndNotify;
    ULONG_PTR ulUser;
} WRPHOSTNOTE, *PWRPHOSTNOTE;

APIRET APIENTRY WrpIoStart( HIOQ hioq, PWRPIOREQUEST pReq, ULONG cReq, PULONG pcStarted );
APIRET APIENTRY WrpIoCollect( HIOQ hioq, PWRPIORESULT pRes, ULONG cMax, PULONG pcGot, ULONG msTimeout );
APIRET APIENTRY WrpNotifyHost( PWRPHOSTNOTE pNote );
APIRET APIENTRY WrpQueryPackage( PCSZ pszPackage, PWRPPACKAGE pPackage );
APIRET APIENTRY WrpBusGetMessage( HBUS hbus, PWRPBUSMESSAGE pMsg, struct any *pArgs, ULONG ulTimeout );
```

`WRPPACKAGE` and `WRPBUSMESSAGE` are the old structures with `ULONG cb` in front.

**New names, not only new ordinals.** A program that asks for a call by its name would otherwise get the new one and hand it the old structure.

### 2. One rule for structures that begin with their size

- **What a program gives:** a size Warpine knows is taken; what a shorter one leaves out counts as 0.
  A longer one, from a program built for a later Warpine, is taken when all it has beyond is 0, else the call fails with `ERROR_INVALID_PARAMETER`.
  So no program believes that something was done which this Warpine does not know.
- **What Warpine fills:** as much as the structure holds and Warpine knows, and `cb` becomes the bytes filled (as `WrpQueryVersion` does).
- **Too short** for the first version of the structure: `ERROR_INVALID_PARAMETER`.
- **In an array,** each record says its size, all the same one; it is also the step to the next.
- **Unknown flags** are `ERROR_INVALID_PARAMETER`.

### 3. The old calls end

They leave the header, and `DosQueryProcAddr` no longer finds them.
A program built with an SDK up to 0.8.0 still loads, and hears `ERROR_NOT_SUPPORTED` from them: ADR-0243 rule 5 (an old program hears "no").
Not a missing call as in ADR-0245, which would keep a WE program from starting at all because of a notification.

`api_marks.toml` gets a fourth mark for them, *retired*, with what replaces each. Their ordinals are never used again.

### 4. The time calls get a header

`WrpTime64`, `WrpGetDateTime64`, `WrpLocalTime64` and `WrpMakeTime64` are declared as they are, with `PLONGLONG`, and WE programs can make them.

### 5. Marks

- **Stable:** the four I/O calls (`WrpIoOpenQueue`, `WrpIoStart`, `WrpIoCollect`, `WrpIoCloseQueue`), `WrpNotifyHost` and `WrpSetWindowInputType`, with their constants, structures and `WM_WRPHOSTNOTE`.
  Asynchronous I/O is the only way for a WE program to wait for many things at once with one thread; whoever builds on it builds a whole program on it.
  They join the abuse test (ADR-0244). By rule 6 of ADR-0243 one that fails there is released as provisional.
- **Provisional:** the bus, packages, icons (their names are those of icon sets that change) and the two Workplace calls.
- **Private:** as before.

### 6. The runtime block

The stand-in gets 16 bytes. The header says that the C++ runtime's part is the first two words of a 32-bit program and the first four of a WE program.

By the twelve factors (https://12factor.net/): a program states what it depends on and what version of it (factor II), here by the size it was built with.

## Read and left as they are

- **The memory, locale, language and version calls:** they take 64-bit sizes and pointers, or a buffer with its size.
- **`WrpQueryCallbackCaller` and `WrpLeaveCallback`** take 32-bit addresses in a WE program too. Its code and stacks lie below 4 GB, which is part of the WE contract, and every program holds these calls.
- **`WrpBusCall`'s timeout** of 0 means 5 seconds, `WrpBusGetMessage`'s means "do not wait". Each is what its callers want most; the header says it.
- **`WRPBACKGROUND`** is a presentation parameter, whose size PM carries beside it.
- **`FILEDLG.ulUser` and `FONTDLG.ulUser`** are OS/2's structures and stay 32 bits (ADR-0214).
- **The private calls** can change at any time.

## As built

- **A call that has ended** is no entry of `api_registry::REGISTRY` but a line of `api_registry::RETIRED`.
  A program's import of it is still found, so the program loads; the 32-bit dispatch and the WE one (`Route::Retired`) answer it without a handler; `DosQueryProcAddr` leaves it out, by name and by ordinal.
  A test holds the list, the marks and the def together, and `gen_api` refuses a header that declares such a call. `--compat` shows it as gone.
- **`src/loader/sized_record.rs`** has decision 2 once for all: `sized_record` for what a program gives, `sized_room` and `fill_sized` for what Warpine fills. `WrpQueryVersion` uses it too.
- **`WrpNotifyHost`** reads its record and strings where the program has them. The desktop protocol is version 49.
- **`WrpSetWindowInputType` and `WrpNotifyHost`** are made under abuse in the program that has windows.
- **Tests:**
  `samples/wrp_aio_test`, `samples/host_notify_test` (at both widths now), `samples/bus_test`, `samples/som_bus_test`, `samples/c_sdk_test` (time past 2038), `samples/we_places` (each new call at three places, its pointers too), `tests/old_programs` (a WE program that makes the old calls is told that they have ended).

## Considered

- **Keeping the old calls working beside the new:**
  no program would have to be built again, but nine calls more would be carried through all of 1.x, two of them only to do less than their successors.
  They were provisional, and few programs can use them yet.
- **The old names with new ordinals:** see decision 1.
- **Reserved fields instead of a size:** they run out, and they say nothing about which program is newer.
- **A size in `WRPIORESULT`:** Warpine fills an array of these, up to 1024 at once. Everything a completion says fits; more would be a call of its own.
- **Cancelling one request, urgency and withdrawing of a notification:** nobody has asked. All of them can be added in 1.x without changing what is here.

## Consequences

- Programs that use the replaced calls need a small change and a new build. Warpine's Shell, System Setup, `libwps`, `somidl`'s bus code, the Rust crate and the samples are changed with the calls.
- The kept programs of v0.7.0 make some of the old calls. They must still run, and hear "no".
- WARPINE has 56 calls: 22 stable, 22 provisional and 12 private; nine more are retired.
- The desktop protocol gets a new version (`ulUser` with 64 bits).

**Warpine's choices (unverified):** all of it; no OS/2 has these calls.
