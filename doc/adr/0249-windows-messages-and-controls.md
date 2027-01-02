# 0249. Windows, messages and controls: their errors, order and promises

- **Status:** Accepted
- **Date:** 2026-12-30

## Context

ADR-0243 promises that a stable call keeps its behaviour. For the kernel, ADR-0247 settled what that is.
This record does the same for PMWIN and PMCTLS, against IBM's *Presentation Manager Guide and Reference* ([source](../sources.md)). It describes 220 of Warpine's 221 PMWIN calls, and the messages of every control.

| Warpine today | Call and error | Messages, notifications and styles of the controls |
|---|---|---|
| as the page says | 177 | 235 |
| something else | 71 | 218 |
| cannot occur here | 21 | – |
| the page names no case | 21 | – |
| missing | – | 44 |

About 40 of the 218 differ only by an error that is not set, and as many by a notification that is posted, not sent.
The code was read as well. Of the behaviour that differs, 28 cases are grave and 166 middling:

- **Memory and crashes.**
  - `MLM_QUERYFORMATRECT` writes 16 bytes where the page has 8.
  - Extreme numbers in `MLM_SETFORMATRECT`, `BKM_CALCPAGERECT` or a container record's place end the program.
  - `CM_QUERYGRIDINFO` can write past the program's array, and an edit in a container can end in memory the program freed.
  - A 64-bit program's pointer in a message to another program's control loses its upper half there, and the control writes to what is left.
- **Hangs.**
  - A thread in `WinWaitEventSem`, `WinRequestMutexSem` or `WinWaitMuxWaitSem` runs no sent message, which is the one thing that sets them apart from the kernel's waits.
  - A program can keep the mouse from the whole session: with `HWND_THREADCAPTURE`, or by destroying the window that has the capture.
  - `WM_QUIT` is lost in every dialog's loop, so the program does not end.
  - A dialog whose template is missing is an empty one that nobody can dismiss.
- **The wrong thread.** A message to another thread's window runs on the sender's thread, beside the window's own.
- **Data lost.**
  - `WinOpenClipbrd` keeps nobody out, data promised for later is never asked for, and `WM_DESTROYCLIPBOARD` comes after the new data is there.
  - A spin button's arrows forget the number just typed.
- **Programs that cannot work.**
  - `WM_BUTTON1CLICK`, `WM_SINGLESELECT`, `WM_OPEN` and their like are never made.
  - A frame drops the messages it does not know, instead of passing them to its client.
  - `WinSetFocus` to a window of another frame does not activate it, and what is typed goes to the old one.
  - A menu bar item without a pull-down does nothing when clicked, and a submenu that was emptied cannot be filled again.
  - A read-only MLE refuses the program's own text.
  - `LM_QUERYSELECTION` says that nothing is selected when the first item is.

## Decision

### 1. The list of errors goes on, and messages get one

- **`targets/call_errors.toml`** gets the calls of PMWIN and PMCTLS, with ADR-0247's entries. A PM call's error is the one it leaves for `WinGetLastError`.
  The sample `pm_errors` shows them at both widths, and a debug build ends at an error the list does not have.
- **`targets/pm_messages.toml`** has each documented message, notification and style, marked as calls are: stable, or provisional with the reason. A message the book has and Warpine lacks is in it too.
  A stable one names the test that holds it. The manual's tables are made from it.
- **Which source wins:** as in ADR-0247, decision 2. Samples, tests and golden pictures that have fixed another answer change.

### 2. Who runs a window's procedure

- **The window's thread, always.** `WinSendMsg` to another thread's window waits until that thread runs it: when it asks for a message, waits for one, waits in one of the three calls above, or itself waits for a sent message to be answered.
  This is how a send to another program works already.
- **The sender goes on answering** what is sent to it meanwhile, so two threads that send to each other do not hang.
- **A thread or program that ends** answers its waiting senders with 0. There is no time limit, as in PM: a thread that never looks makes its sender wait.
- **The three waits** run sent messages and then wait on, by the time that is left.

### 3. Focus, activation and input

- **`WinFocusChange` is built, and is the only way** the focus and the active frame change: `WinSetFocus`, `WinSetActiveWindow`, `SWP_ACTIVATE`, a click and the Window List go through it.
  Its messages are sent in the page's order, and `WM_ACTIVATE` names the window itself.
- **Another program is told, not waited for:** the desktop server says that it lost the focus. A hung program does not hold up the next one.
- **Capture** belongs to the thread that took it: another cannot take or end it. It ends with its window, queue or thread, at the desktop server too.
- **The mouse's higher messages** are made as the page says (clicks, chords, motion start and end, selecting, opening, editing), from system values that can be read and set.
- **`WM_CHAR`** carries the key and its character in one message.
- **System-modal windows:** `WinSetSysModalWindow` narrows input to a window and what belongs to it, without disabling the others. Message boxes use it too.
  The desktop server grants it, a package does not get it, and Ctrl+Alt+Esc ends it.
- **`WinEnablePhysInput`** and **`WinSetKeyboardStateTable`** hold for the calling program only. A program that ends must not leave the desktop dead.
- **`WM_SEM1` to `WM_SEM4`** are merged and come in their order. A stopped timer sends nothing more.

### 4. Windows

- **Placing a window** sends `WM_ADJUSTWINDOWPOS`, `WM_CALCVALIDRECTS`, `WM_SIZE`, `WM_MOVE`, `WM_SHOW` and `WM_WINDOWPOSCHANGED` before the call returns, at the times their pages give. Owned windows move with their owner.
- **A frame** passes every message it does not process to its client.
- **`WinCreateStdWindow`** without `FCF_SHELLPOSITION` makes a frame of no size, as the page says, and without a client class no client. A class nobody registered is an error.
  Of the 88 programs in this repository that do not ask for a place, 87 set one themselves (wrong: see the addendum of round 7b).
- **Window words** are bytes of one area, whichever call reads them.
- **What is hidden or destroyed** is painted over, and `WS_CLIPCHILDREN` keeps a parent's drawing out of its children.

### 5. The clipboard belongs to the session

- **The desktop server** holds who has it open, its owner, its viewer and which formats there are. All of that goes when their program ends.
- **`WinOpenClipbrd` waits** until it is closed, and runs sent messages meanwhile.
- **Every format reaches every program:** text of any length, bitmaps, metafiles and a program's own formats, by shared memory instead of protocol messages.
- **Data promised for later** is asked for with `WM_RENDERFMT`, and with `WM_RENDERALLFMTS` before its owner ends. An owner that does not answer within 10 seconds counts as having nothing.
- **Packages** keep their rule: the clipboard is there for the active program.

### 6. Dialogs and menus

- **`WM_QUIT`** ends a dialog's loop and is posted again for the program's.
- **A template that is not there** is `PMERR_RESOURCE_NOT_FOUND`, and no dialog.
- **A dialog's owner** is searched for as the page says; ADR-0042 is amended.
- **A menu item** without a submenu is a command, wherever it is. A submenu stays while its item does, also empty; ADR-0155 is amended.
- **`WinSubstituteStrings`** is built, with `WM_SUBSTITUTESTRING`, and **`WinCreateDlg`** for WE programs.

### 7. Controls

- **Notifications are sent,** not posted: the owner hears `WM_CONTROL` before the call that caused it returns, and none is lost. Its answer counts where the page gives it a meaning.
- **Each message** answers what its page says, wrong input included. Its error is left for `WinGetLastError`.
- **Read-only** binds the user, not the program.
- **Pointers from another program** count only when they lie in shared memory, and arrive whole. Any other is refused, a procedure's address too.
- **Memory the program owns** (records, columns, texts) is looked up again after each message to it, before it is used.

### 8. What stays provisional

| What | Why |
|---|---|
| hooks for all programs (`WinSetHook` without a queue) | code of one program in another breaks what keeps them apart; they hold for the own program |
| `WinRegisterUserMsg`, `WinRegisterUserDatatype`, `WinSetMsgInterest`, `WinSetClassMsgInterest`, `WinSetMsgMode`, `WinSetSynchroMode` | their pages do not say what follows from them |
| `WinGetScreenPS`, `WinLockVisRegions`, `WinRealizePalette` | a program does not get to see the pictures of others |
| list boxes that scroll sideways, a line break as one character in an MLE, overtyping | features of their own, in `doc/TODOs.md` |

A hook that is never called is refused, instead of being accepted without a word. The rest of the 15 missing calls are built, `WinGetSysBitmap` with Warpine's own pictures.

### 9. Four rounds instead of one

| Round | Content |
|---|---|
| **7** | what can crash, spoil memory or hang, first; then the two lists with their tests, and messages, focus and input (1 to 3) |
| **7b** | windows, painting and the clipboard (4, 5) |
| **7c** | dialogs, menus, the standard dialogs and the simple controls (6, 7) |
| **7d** | container, notebook, sliders and value set (7), and both lists complete |

By the twelve factors (https://12factor.net/): what programs share is in a service that outlives them (factor VI), here the desktop server; it leaves nothing behind when one dies (factor IX).

## Considered

- **Leaving a send between threads on the sender's thread:** it is faster and cannot hang. But 1.0 would promise that two threads can be in one window procedure at once, which programs written for PM do not expect.
- **A time limit for sent messages:** the sender would go on with an answer nobody gave.
- **Keeping the frame's size of 640 × 480:** kinder to a program that forgot to place its window, but on OS/2 that program shows nothing either, and one that relies on the size of 0 gets a flicker.
- **Posting `WM_CONTROL` as today:** it needs no work, but an owner's veto is lost, and a full queue loses notifications.
- **The clipboard within each program, as today:** then the lock and the owner would mean nothing.
- **Marking all messages provisional:** a program is made of messages more than of calls. The promise of ADR-0243 would then cover little of PM.

## Consequences

- **The order of messages changes** in many programs. Warpine's own apps, the Workplace Shell and the golden pictures are checked with each round.
- **A program with a thread that never reads its messages** makes others wait that send to it, as on OS/2.
- **The desktop protocol gets a new version** (rounds 7 and 7b). Desktop and programs come from one Warpine, so no old one has to be served.
- Rounds 8 and 8b use both lists for their calls and messages.

**Warpine's choices (unverified):**
that another program is told of a lost focus instead of waited for, the 10 seconds for promised data, the scope of the two input calls, who gets a system-modal window, the pictures of `WinGetSysBitmap`, and every `unsaid` and `own` entry of the lists.

## Addendum 2026-12-30: messages, focus and input (round 7)

**Done:** decisions 1 to 3.

- **Safety first:** what a program could do to a window while Warpine worked on it, wide parameters lost between WE programs, captures left behind, pointers of other programs.
- **`src/loader/pm_send.rs`:** a send between threads waits at the window's queue. Every place where a thread waits for messages serves them.
- **`src/loader/pm_focus.rs`** is the only place that changes the focus and the active frame. What the windows are owed is told at the end of the call.
- **`src/gui/gestures.rs`, `src/gui/typing.rs`:** clicks, motions and chords; a key and its character in one message.
- **`src/loader/pm_sysmodal.rs`:** the system-modal window, which message boxes use too.
- **The lists:** `targets/call_errors.toml` has all PMWIN and PMCTLS calls, shown by `samples/pm_errors`. `targets/pm_messages.toml` has the general messages and the class and window styles; the other chapters follow with their rounds.
- **The eleven missing calls** of this part are built, `WinSetMsgMode` and `WinSetSynchroMode` provisionally.

**Other than decided:**

- **A change of the focus made by any other call than `WinSetFocus` and `WinFocusChange`** is posted to another thread's windows, not sent. That thread may be waiting for this one, as at the end of a program.
- **`WinSetFocus` to a window outside the system-modal one fails.** Making it active passes the state on, as the page has it.
- **A program whose hold on the session the user ended gets none again,** nor of a new desktop server. It could take it back at once otherwise.

**Left open** (`doc/unverified.md`, `targets/pm_messages.toml`):
`WM_TRANSLATEMNEMONIC`, `WM_JOURNALNOTIFY`, `WM_MOUSEMAP`; `WM_TRANSLATEACCEL` in modal dialogs and menus; an error for a full queue; the messages of placing and showing a window, which are round 7b's.

## Addendum 2026-12-30: windows, painting and the clipboard (round 7b)

**Correction.** Decision 4 was accepted with a wrong number in it.
Counted again, 46 of this repository's 142 programs that make a standard window without `FCF_SHELLPOSITION` never placed it, not 1 of 88; a few more placed only one of several.
The rule stays, because IBM's page says so and programs written for OS/2 follow it. Those programs ask for the shell's place now.
For programs already built, `place_unplaced` (`pm_place.rs`) gives the shell's place to a visible frame that was never sized, when its program first looks for messages: without it such a program would show nothing any more (ADR-0243).

**Done:** decisions 4 and 5, and what decision 8 has for this part.

- **Bounds first:** window words as bytes, an end to presentation spaces and enumerations, owners in no circle.
- **Painting:** what goes is painted over; clipping by the window styles; `WinScrollWindow` and `WinDrawBitmap` as their pages say.
- **Placing:** asked and told before the call returns, by call chains on the window's thread (`pm_place.rs`).
- **Making windows:** `WinCreateStdWindow`, `WinCreateWindow` and `WC_FRAME` as their pages say; a frame hands on what it does not process.
- **The clipboard** (`src/desktop/clipboard.rs`): one state in the desktop server, the data in sealed shared memory. It replaces the counted copies of ADR-0108, whose addenda on the clipboard no longer hold.
- **Three missing calls:** `WinGetSysBitmap`, `WinWindowFromDC`, and `WinLockVisRegions` (provisional).

**Other than decided:**

- **A change the user makes** (dragging, the title bar's buttons) is told, not asked: `WM_ADJUSTWINDOWPOS` and `WM_CALCVALIDRECTS` come from calls only.
- **An owner that does not answer for its promised data** has nothing after 10 s, but an owner of the reader's own thread is called at once.
- **`WinGetScreenPS`** gives a presentation space whose drawing is not shown. It stays provisional.

**Left open:** the calls and messages in `doc/TODOs.md`, *Windows, left by round 7b*; Warpine's own choices: `doc/unverified.md`.

## Addendum 2026-12-30: dialogs, menus and simple controls (round 7c)

**Done:** decisions 6 and 7 for the message boxes, the standard dialogs, buttons, static controls, entry fields, list and combination boxes, MLEs, spin buttons and scroll bars.

- **`src/loader/pm_notice.rs`:** what a control tells its owner is noted while Warpine works on it, and sent at the end of the call, on the owner's thread.
- **Dialogs:** `pm_dlgbuild.rs` asks for the markers in the texts (`pm_subst.rs`) while it makes a dialog; the loop shows a hidden dialog, ends for `WM_QUIT`, and posts it again.
- **Menus:** the menu a program gives is the submenu itself (ADR-0155, addendum). The selection is one, whoever made it.
- **Controls:** their messages answer as their pages say, wrong input included.
- **The list of messages** has these chapters too. `gen_compat check` now wants every test it names to use the message itself.

**Other than decided:**

- **A notification comes when the control has handled the message,** not in its middle. `CBN_SHOWLIST`, "about to", is told just after.
- **`EN_OVERFLOW`, `MLN_OVERFLOW` and their like** are asked before the change is given up: a TRUE has it tried again.
- **`LM_SELECTITEM` to a combination box** does not drop its list, though its page says so: programs choose the first item that way before the box is seen.

**Provisional besides decision 8:** the messages and styles marked so in `targets/pm_messages.toml`.

**Left open:** `doc/TODOs.md`, *Dialogs, menus and controls, left by round 7c*; Warpine's own choices: `doc/unverified.md`.

## Addendum 2026-12-31: containers, notebooks, sliders and value sets (round 7d)

**Done:** decision 7 for the five controls that were left, and with them both lists: every message, notification and style of the chapters gone through has a line in `targets/pm_messages.toml` and, unless it is missing, a test that uses it.

- **Safety first.** Containers held up neither to records that go away while the owner is told, nor to a hundred thousand of them: an index of the tree, bounds that warn, and one change under one lock.
- **What a record is in a container is the container's.**
  `CnrState::views` keeps `flRecordAttr` and `ptlIcon` as they were when the record was inserted or invalidated, as the PM Programming Guide has it.
  The record's own fields follow the last change, for programs that read them there.
  This supersedes ADR-0043's "the same attributes in each".
- **The workspace** (`CMA_WORKSPACE`) is the work area in the workspace's coordinates. This supersedes ADR-0067's rectangle of what the records cover.
- **Records on demand:** `CN_QUERYDELTA` near an end, the view kept where it is when records come or go above it.
- **Keyboards:** a notebook has a cursor of its own; a circular slider leaves the dialog's keys to the dialog.

**Other than decided:**

- **The sort function's sign** stays as in C: a negative answer puts the first record first. The Reference's table says the opposite, and is taken as a misprint.
- **`CCS_VERIFYPOINTERS`** changes nothing: records are always looked for.

**Provisional besides decision 8:** `CM_ARRANGE` (its selection with the pointer is missing), `BKS_TABBEDDIALOG` (the list of its pages is), `CRA_DROPONABLE`.

**Left open:** `doc/TODOs.md`, *Containers and notebooks, left by round 7d*; Warpine's own choices: `doc/unverified.md`.

## Addendum 2026-12-31: profiles, programs, printing, drag and drop, help (round 8b)

**Done:** what round 8 did for drawing, for the rest of PM:
every stable call of PMSHAPI, PMSPL, PMDRAG and HELPMGR, and PMGPI's three on printers, has its errors in `targets/call_errors.toml`; the lists of messages have the chapters *Drag and drop* and *Help*.
`table_checks.rs` compares what a debug build answers for these modules too, calls that give an error code included.

- **A drop's strings are the target's** (PM Reference, *Drag and drop*). Source and target both deleted them.
- **A target's own pointer and picture** last while the pointer is over it: the desktop's protocol has a request for it (version 51).
- **Help:** `src/loader/help_instance.rs` has what a program sets on a help instance. Before, such a message answered 0, for done, and nothing was.

**Provisional:** `DrgDragFiles`, which makes no files on demand and tells its caller nothing about them.

**Left open:** `doc/TODOs.md`, *Drag and drop* and *Help viewer*; Warpine's own choices: `doc/unverified.md`.

## Addendum 2027-01-02: the general messages and styles that were left

**Done:** decision 7 for the chapter *General window messages* and for the styles of windows and classes; every line of them in `targets/pm_messages.toml` is settled.

- **What a window is told of itself follows from a comparison** at the end of each call, whatever the call was: its place (`pm_place.rs`) and now its visible region (`pm_visregion.rs`).
- **Control colours have three layers** (`pm_ctlcolor.rs`): a presentation parameter, the application's colour, the global one. The global ones are the session's, kept by the desktop server (protocol 53).
- **Two calls are of PMMERGE,** Warp 4's PM: `WinQueryControlColors` and `WinSetControlColors` have a public ordinal only there.
- **A class or a dialog without a procedure** gets the one of Warpine's own windows, which posts the `WM_P…` messages (`pm_language.rs`). The program can query and subclass it like any other.
- **A new kind of entry, `never`:** a message that Warpine does not send or act on, and will not.
  Programs send it and not PM (`WM_SYSVALUECHANGED`, a clipboard viewer's four messages);
  its page describes nothing that could be built (`WM_ERROR`), or no public header has its number (`WM_TRANSLATEMNEMONIC`);
  there is nothing to tell (`WM_REALIZEPALETTE`). `missing` is left for what is still to come.

**Other than decided:** `WM_SETBORDERSIZE` is refused and stays provisional. A frame's border has the size of its kind, which the desktop's title bar, its hit areas and the saved places of windows rely on.

**Breaks:** `WinRegisterClass` refuses `CS_PUBLIC` with `PMERR_INVALID_FLAG`, as its page reserves it for the shell process.

Warpine's own choices: `doc/unverified.md`.

## Addendum 2027-01-02: fields, lists, MLEs, scroll bars and spin buttons

**Done:** decision 7 for what round 7c left of these controls; no line of their sections in `targets/pm_messages.toml` is `missing` or `provisional`.

- **A line break in an MLE is one character** (`pm_mle.rs`): it is joined when the text comes in and CR LF again when it goes out, so insertion points, lengths and lines agree with the pages.
- **Limits count bytes** of the queue's codepage, as the pages say (`pm_fieldtext.rs`).
- **The questions of an MLE** (`MLN_MARGIN`, `MLN_SEARCHPAUSE`) are chains of calls that go on with the answer (`pm_mlenotice.rs`).
  A search is asked about by the characters done, not by the clock, so that a program sees the same each time.
- **The undo of an MLE keeps fonts and colours too,** as `MLM_QUERYUNDO` has names for them.

**Entries of the kind `never`:** `EN_MEMERROR` and `CBN_MEMERROR` (a text limit needs no memory here), and `ES_COMMAND` (its page leaves command help to the Help Manager, and no page describes that).

**Breaks:** what a program counted in an MLE with two characters a line break; an entry field's border without `ES_MARGIN`; the slider size in `SBCDATA` without its style.

Warpine's own choices: `doc/unverified.md`.

## Addendum 2027-01-02: menus, containers and notebooks

**Done:** decision 7 for what rounds 7c and 7d left of these.

- **One layout for a menu** (`menu_layout.rs`): renderer, hit tests, messages and the owner's drawing all ask it where an item is, so that columns could not come to lie in one place for the eye and in another for the pointer.
- **A picture is a property of an item** (`MenuItem::picture`), whoever made it: a bitmap or the owner. The desktop's protocol is as it was.
- **An owner is asked where it draws:** for the bar when it is attached or changed, for a pop-up menu before it shows, since the menu's size follows from the answer.
- **The list of a notebook's pages** is an ordinary pop-up menu (`pm_pagelist.rs`).

**Provisional:** `MIS_GROUP`, `MIS_SINGLE` and `MIS_MULTMENU`. Public sources have their names and comments in the header, and no page. A group of single choices is built from that; a multiple-choice submenu is not.

**`CRA_DROPONABLE` stays with the owner:** a container asks about every record, with the attribute or without, as programs hardly ever set it.

Warpine's own choices: `doc/unverified.md`.

## Addendum 2027-01-02: direct manipulation

**Done:** decision 7 for the chapter *Direct manipulation*; none of its lines in `targets/pm_messages.toml` is `missing`, and `DrgDragFiles` is stable.

- **A conversation about files has a window of its own** (`pm_dragfiles.rs`), on the source's side, as `DrgDragFiles`' page says, and on the target's, which has to wait for what the source makes.
- **With `fSourceRender` the items name no source files.** The PM Guide names this as the way a source keeps a target from making the file itself. Else whether the program is asked would depend on the target.
- **A printer is an object** (`WPPrinter`), since `DM_PRINTOBJECT` comes from one. It stands for the one printer there is (ADR-0202).

**An entry of the kind `never`:** `DM_PRINT`, which the header has and no page.

**Breaks:** a target that reads the files of a `DrgDragFiles` drag with `fSourceRender` by name.

Warpine's own choices: `doc/unverified.md`.
