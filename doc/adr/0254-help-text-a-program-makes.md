# 0254. Help text a program makes

- **Status:** Accepted
- **Date:** 2027-01-02
- **Relates to:** ADR-0132 (reading INF and HLP files), ADR-0143 (the help manager), ADR-0249 (PM's messages), ADR-0112 (fuzzing), ADR-0207 (calls left by an exception)
- **Sources:** *Presentation Manager Programming Reference*, the `Ddf…` calls, their example
  [`DdfInitialize`](https://www.os2.kr/komh/os2books/os2tk45/pm1/622_L2H_DdfInitializeExample.html) and the `HM_…` messages;
  *IPF Programming Guide*, [The Control Area](https://www.os2.kr/komh/os2books/os2tk45/ipfref/182_L2_ctrlControlArea.html),
  [Dynamic Data Formatting](https://www.os2.kr/komh/os2books/os2tk45/ipfref/260_L2_DDFandOnlineHelp.html) and
  [Communication Objects](https://www.os2.kr/komh/os2books/os2tk45/ipfref/248_L2_UnderstandingCommuni.html);
  the ordinals of Free Pascal's [`pmhelp.pas`](https://github.com/fpc/FPCSource/blob/main/rtl/os2/pmhelp.pas);
  the constants of the Toolkit's [`pmhelp.h` and `hmtailor.h`](https://github.com/bitwiseworks/os2tk45/tree/master/h);
  the file format of Open Watcom's [`wipfc`](https://github.com/open-watcom/open-watcom-v2/tree/master/bld/wipfc/cpp).

## Context

A help panel may have a place, `:ddf res=N.`, whose text the program makes when the panel is shown. The help manager asks for it by `HM_QUERY_DDF_DATA`, and the program builds it with fifteen calls, `DdfInitialize` to `DdfBitmap`.
Warpine had none of them. They were the last public calls that had to come before 1.0, with the messages around them: what a help window tells its program (`HM_NOTIFY`, `HM_CONTROL`, `HM_ACTIONBAR_COMMAND`, `HM_TUTORIAL`) and the communication object.

The pages describe each call, and leave open how a page is put together, when it asks, and what stops a program that makes too much.
The text comes from the program, but it is drawn by the same code as a help file's, which trusts what the reader of help files has checked.

## Decision

1. **The builder is a module of its own** (`ddf_text.rs`), without guest memory or windows, and a fuzz target drives it with calls in any order.
   It makes the lines the reader of help files makes (`ipf_file::Line`), so one viewer draws both.
2. **The limits are a help panel's:** its text, its lines, its pictures. A call past them fails with `HMERR_DDF_MEMORY` and adds nothing.
   A page as a whole has them too: a text that no longer fits it is left out.
3. **An `HDDF` is a number, not an address.** It belongs to its help instance, and ends when the program gives it as its answer, or with the instance.
   A program may have a bounded number at a time. One it began while it was asked for a text and did not give as its answer ends with the question, as no call frees one.
   Any other is `HMERR_DDF_INVALID_DDF`.
4. **Pictures are copied when the call is made,** so the program may delete its bitmap or metafile after it, as the example does.
5. **A page is shown first, then the program is asked,** one question after another (`help_ask.rs`): that the page was opened, each push button, each place. Each answer changes the page at once.
   No lock is held while the program answers. When it shows another page meanwhile, the questions about the first end, and its late answer is thrown away.
6. **A page gone back to keeps its texts.** Only `HM_INVALIDATE_DDF_DATA` makes the help window ask again.
7. **A frame passes the help manager's messages on to its client.** The example names the frame to the help manager and answers in its client procedure.
   It also finds its instance by sending `HM_QUERY` to its parent's parent, which for a client is the desktop window: that one answers while a text is asked for.
8. **The push buttons are a strip below the help window,** and only where the help file defines a control area or the instance names a tutorial. The menu bar has the same commands.
   Each is added by `HM_CONTROL`'s own handling, so a subclass of the page can keep one out.
9. **A program's own menu bar** (`HELPINIT.idActionBar`) replaces Warpine's. The numbers of `hmtailor.h` do what Warpine's do, or are disabled where Warpine has nothing for them; any other is `HM_ACTIONBAR_COMMAND`.

The factor followed is [*Backing services*](https://12factor.net/backing-services), as far as it goes for a library: the text is a resource the program hands over by a handle, and it may come from the file or from the program without the viewer knowing.

## Alternatives considered

- **Ask first, show after:** the page would appear whole. But a program that takes long to answer would seem to ignore the user's click, and one that never does would show nothing.
- **The builder in the C library of the SDK,** sending finished text to Warpine: a format for programs to write, where now there are only calls; and IBM's programs would miss the exports of `HELPMGR.DLL`.
- **No limits of its own for a text,** only the process's memory: the drawing would then need limits it has not got.

## Consequences

- No public call that is missing is left for 1.0 (`targets/missing_calls.toml`).
- Messages to the application now reach the client of a standard frame, as all of a frame's other messages that Warpine passes on. A program that answered them by subclassing the frame still gets them first.
- Left out, in `doc/TODOs.md`: windows of a program's own in a panel (`:acviewport.`) and the communication DLL a file names (`:docprof dll=`), which are another interface; and a heading's own `tutorial=`.
- Warpine's own choices (2, 3, 5, 6, 8) go into `doc/unverified.md`.
