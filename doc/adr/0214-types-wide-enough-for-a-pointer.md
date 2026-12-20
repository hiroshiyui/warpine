# ADR-0214: Types wide enough for a pointer in a WE program

- **Status:** Accepted (2026-12-21)
- **Date:** 2026-12-21
- **Relates to:** ADR-0109 addendum (LP64 and the `_PTR` types), ADR-0180 (WE threads in long mode), ADR-0188 (PM calls from WE programs, `MPARAM`s whole), ADR-0213 (memory anywhere)

## Context

OS/2's headers give several places where a program keeps a value of its own the type `ULONG`, and programs keep a pointer there:

- the parameter `DosCreateThread` hands the new thread (`PFNTHREAD`'s argument);
- a list box item's handle (`LM_SETITEMHANDLE` / `LM_QUERYITEMHANDLE`), which `WM_DRAWITEM`'s `OWNERITEM.hItem` gives the owner;
- a notebook page's data (`BKM_SETPAGEDATA` / `BKM_QUERYPAGEDATA`, `BOOKPAGEINFO.ulPageData`, `DELETENOTIFY.ulAppPageData`);
- a menu item's handle (`MENUITEM.hItem`, `MM_SETITEMHANDLE`).

In a 32-bit program a `ULONG` holds a pointer. In a WE program `ULONG` stays 32 bits (ADR-0109 addendum), so a pointer does not fit, wherever its memory lies. Warpine already passed a WE thread its parameter's 64 bits whole (`we_thread.rs`), and message parameters are whole (ADR-0188), but the headers declared 32 bits and the controls kept 32.

## Decision

The user decided both on 2026-12-21, as recommended.

1. **`ULONG_PTR` and `LONG_PTR` are `unsigned long` and `long` in both models.** In i386 code they were `unsigned int` and `int` (the compiler's `__UINTPTR_TYPE__`), the same size as `ULONG` but another type to C. They are now `ULONG`'s and `LONG`'s own types there, as on 32-bit Windows, whose types the `_PTR` names follow. A declaration changed from `ULONG` to `ULONG_PTR` is therefore unchanged for a 32-bit program: its sources, function types and C++ names stay as they were. `UINT_PTR` and `INT_PTR` stay the compiler's types.
2. **`PFNTHREAD` takes a `ULONG_PTR`,** and `DosCreateThread`'s `param` is one. A WE program's thread function is `void fn(ULONG_PTR)`; a 32-bit program's is unchanged.
3. **Item handles are pointer-sized for a WE program.** `OWNERITEM.hItem`, `MENUITEM.hItem`, `BOOKPAGEINFO.ulPageData` and `DELETENOTIFY.ulAppPageData` are `ULONG_PTR`. The messages that set and ask them take and give the whole value. In a WE program these four structures are 4 bytes longer than a plain widening of their pointers would make them; in a 32-bit program they are as the Toolkit's.
4. **A handle is a value, not a pointer Warpine follows.** The controls keep its 64 bits as given: a pointer into the pool's window is not lowered, one into the reservation area gets no stand-in, and a value that is no address at all is kept too. The value comes back whole from the call that asks for it and in the structures above.

## Consequences

- A WE program's C sources that declared a thread function with a `ULONG` parameter no longer compile; the parameter is a `ULONG_PTR`. The same holds for Rust (`warpine_os2::thread::create` takes `fn(sys::ULONG_PTR)` and a `usize`).
- In a WE program `sizeof(OWNERITEM)` is 52, `sizeof(MENUITEM)` 20, `sizeof(BOOKPAGEINFO)` 108 and `sizeof(DELETENOTIFY)` 20 (2-byte packed, as all of PM's).
- A handle asked through a message that reaches the control from another thread or through a hook's chain is given back whole only where the chain carries a whole result; where it does not, the low half comes back. The cases are listed in the reference manual's chapter *The WE Platform*.
- Other integers a program may keep a pointer in were surveyed and left as they are, each for its reason:
  - `DRAGITEM.ulItemID` and `REQUESTDATA.ulData` lie in memory or records that programs of both widths share, so their layout cannot differ by width;
  - `FILEDLG.ulUser` and `FONTDLG.ulUser` pass through a converted copy (`we_structs.rs`); widening them is possible and is listed in `doc/TODOs.md`;
  - `SEMRECORD.ulUser` is returned through a `PULONG`;
  - `RECORDITEM.ulUser` belongs to the Workplace classes' own code;
  - `WrpNotify`'s `ulUser` returns as a message parameter and is listed in `doc/TODOs.md`.
  A WE program keeps an index or a token of 32 bits in these.

## Unverified

All of this is Warpine's own: no public source describes a 64-bit form of these types. The 32-bit forms are the Toolkit's. Listed in `doc/unverified.md`.
