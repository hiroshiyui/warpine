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

In a 32-bit program a `ULONG` holds a pointer. In a WE program `ULONG` stays 32 bits (ADR-0109 addendum), so a pointer does not fit, wherever its memory lies.
Warpine already passed a WE thread its parameter's 64 bits whole (`we_thread.rs`), and message parameters are whole (ADR-0188), but the headers declared 32 bits and the controls kept 32.

## Decision

The user decided both on 2026-12-21, as recommended.

1. **`ULONG_PTR` and `LONG_PTR` are `unsigned long` and `long` in both models.**
   In i386 code they were `unsigned int` and `int` (the compiler's `__UINTPTR_TYPE__`), the same size as `ULONG` but another type to C.
   They are now `ULONG`'s and `LONG`'s own types there, as on 32-bit Windows, whose types the `_PTR` names follow.
   A declaration changed from `ULONG` to `ULONG_PTR` is therefore unchanged for a 32-bit program: its sources, function types and C++ names stay as they were.
   `UINT_PTR` and `INT_PTR` stay the compiler's types.
2. **`PFNTHREAD` takes a `ULONG_PTR`,** and `DosCreateThread`'s `param` is one. A WE program's thread function is `void fn(ULONG_PTR)`; a 32-bit program's is unchanged.
3. **Item handles are pointer-sized for a WE program.**
   `OWNERITEM.hItem`, `MENUITEM.hItem`, `BOOKPAGEINFO.ulPageData` and `DELETENOTIFY.ulAppPageData` are `ULONG_PTR`.
   The messages that set and ask them take and give the whole value.
   In a WE program these four structures are 4 bytes longer than a plain widening of their pointers would make them; in a 32-bit program they are as the Toolkit's.
4. **A handle is a value, not a pointer Warpine follows.** The controls keep its 64 bits as given:
   a pointer into the pool's window is not lowered, one into the reservation area gets no stand-in, and a value that is no address at all is kept too.
   The value comes back whole from the call that asks for it and in the structures above.

## Consequences

- A WE program's C sources that declared a thread function with a `ULONG` parameter no longer compile; the parameter is a `ULONG_PTR`. The same holds for Rust (`warpine_os2::thread::create` takes `fn(sys::ULONG_PTR)` and a `usize`).
- In a WE program `sizeof(OWNERITEM)` is 52, `sizeof(MENUITEM)` 20, `sizeof(BOOKPAGEINFO)` 108 and `sizeof(DELETENOTIFY)` 20 (2-byte packed, as all of PM's).
- A handle set or asked by `WinBroadcastMsg` goes as any broadcast value does, not whole (the reference manual's chapter *The WE Platform*).
- Other integers a program may keep a pointer in were surveyed and left as they are, each for its reason:
  - `DRAGITEM.ulItemID` and `REQUESTDATA.ulData` lie in memory or records that programs of both widths share, so their layout cannot differ by width;
  - `FILEDLG.ulUser` and `FONTDLG.ulUser` pass through a converted copy (`we_structs.rs`); widening them is possible and is listed in `doc/TODOs.md`;
  - `SEMRECORD.ulUser` is returned through a `PULONG`;
  - `RECORDITEM.ulUser` belongs to the Workplace classes' own code;
  - `WrpNotify`'s `ulUser` returns as a message parameter and is listed in `doc/TODOs.md`.
  A WE program keeps an index or a token of 32 bits in these.

## Unverified

All of this is Warpine's own: no public source describes a 64-bit form of these types. The 32-bit forms are the Toolkit's. Listed in `doc/unverified.md`.

## As built (round thirty-five, 2026-12-21)

- **The call boundary** (`we_exec.rs`): `with_builtin_message` runs a built-in window's handling of a message.
  When a parameter is past 32 bits it asks `value_mparams` whether the window's class keeps that parameter as a value (`LM_SETITEMHANDLE` for a list or combination box, `MM_SETITEMHANDLE` for a menu, `BKM_SETPAGEDATA` for a notebook); if so the handler gets the low half and takes the whole with `message_value`.
  A 32-bit program's parameters never ask.
- **Results:**
  a handler that returns such a value notes it (`note_whole_result`); the call boundary (`WinSendMsg`, `WinSendDlgItemMsg`) and a chain's step for a built-in window (`take_whole_result`) hand it back whole.
  `WinPostMsg` and an auto-dispatched message (`SMI_AUTODISPATCH`) carry the value whole to the window; a send from another thread to a built-in window is handled on the sender's thread, as any send to one.
- **Structures:**
  `owner_item` builds every `OWNERITEM` at the program's width; `MENUITEM` is read and written at `menuitem_size`; `BOOKPAGEINFO`'s `ulPageData` is one of its pointer-sized words; `DELETENOTIFY` has the data's two words in a WE program.
- **Also changed:** an owner-drawn menu item's `OWNERITEM.hItem` is now the item's handle (it was 0), at both widths, in `WM_MEASUREITEM` and `WM_DRAWITEM`.
- **The round's review (2026-12-21):**
  - the built-in classes' procedure (`WrpBuiltinWindowProc`, which a WE subclass passes messages on to) takes and returns a value as `WinSendMsg` does: before, a subclassed control lowered or refused it;
  - every such result is noted, one of 32 bits too: unnoted, a handle that reads as a pool address or a stand-in was raised as a pointer result is;
  - a note is dropped before a chain's step for a built-in window and after a posted message, so none outlives its message.
- **Left open:**
  - `WinBroadcastMsg` narrows a value as before (a broadcast of a set-handle message is no use);
  - `FILEDLG.ulUser`, `FONTDLG.ulUser` and `WrpNotify`'s `ulUser` (`doc/TODOs.md`);
  - an owner-drawn menu item's `OWNERITEM` in a WE program is checked by a unit test only: the sample that draws one needs scripted input (round thirty-seven).
