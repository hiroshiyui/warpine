# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/), and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Security
- **Code that broke out of its guest finds fewer ways on** (ADR-0111, ADR-0124 addenda):
  - with Linux's Landlock ABI 9, a Warpine process connects only to those Unix sockets in the file system that belong to its session and the services it needs. Before, it could ask the user's D-Bus to start a program outside the sandbox;
  - on every kernel with Landlock, it writes only its session's directories, not all of the runtime directory, and has the devices it needs, not all of `/dev`;
  - programs have neither the GPU nor, but for X11's abstract socket, the display, nor the key to an X server: the session's package starter starts the desktop server and the graphics processes, and the message bus;
  - the graphics process makes no sockets, and the message bus connects nowhere.

### Changed
- `warpine --sandbox-check` also tells of sockets (`connect:PATH`) and of writing (`write:PATH`).
- Ctrl+C in the terminal of a session's first program no longer ends the desktop that other programs are on.
- Sound threads are no longer real-time ones, as a program cannot ask for them over D-Bus: under heavy load sound may stutter sooner.
- Log out once after updating: a program does not use the desktop helper of an older Warpine that still runs.
- The login's services directory stays in the runtime directory until the logout, empty.

### Fixed
- A private session leaves no services directory behind.
- A named pipe's server that closes right after its client came is closed at once: `DosTransactNPipe` could still send and then say `ERROR_PIPE_NOT_CONNECTED`, and `DosCreateNPipe` with the name say `ERROR_PIPE_BUSY`.
- A program that the message bus starts (the Workplace Shell, a package with a service) no longer has the restrictions of the program that used the bus first.

## [0.10.0] - 2027-01-02

The second of two versions that prepare 1.0.0, and its trial: from here on, what is marked stable changes only for safety, for soundness, or where a public source shows that OS/2 does otherwise.
Windows, controls, menus, drag and drop and the help window now know every message their documentation describes, except a few that the reference manual names with the reason.
Most of Warpine's code was reviewed, and what was found is fixed but for a few items, which are in `doc/TODOs.md`.
Some calls answer differently than before; *Changed* names each. End every Warpine program before you update.

### Added
- **Every stable call is declared.**
  The SDK's headers have the rest of UCONV (`UniMapCpToUcsCp`, `UniStrToUcs`, `UniStrFromUcs`, `UniQueryUconvObject`, `UniSetUconvObject`) and TCPIP32's own calls (`inet_aton`, `socketpair`, `send_file`, `accept_and_recv`, `gethostbyname2`, `os2_ioctl` …).
- **WE programs have the whole of UCONV.**
- **DLLs that import from each other load** (ADR-0253), at either width. Until now a WE pair was refused, and a 32-bit program ended at the call.
- **Every kind of window gets every message with wrong parameters** in the tests, as every stable call is already made wrongly (ADR-0244).
- **Programs hear what of their window is to be seen:** `WinSetVisibleRegionNotify` with `WM_VRNDISABLED` and `WM_VRNENABLED`, and `WinQueryVisibleRegion`.
- **The colours of controls** can be set for a thread's windows or for every program: `WinSetControlColors`, `WinQueryControlColors` and `WM_CTLCOLORCHANGE`.
- **Windows without a window procedure:** `WinRegisterClass` and `WinDlgBox` take NULL, and what happens is posted to the program's queue (`WM_PPAINT`, `WM_PCONTROL` …).
- **The rest of PM's general messages:**
  the arrow keys go from the menu bar to the system menu and back (`WM_NEXTMENU`); PM's windows answer `WM_QUERYCTLTYPE`, `WM_QUERYCONVERTPOS`, `WM_QUERYHELPINFO` and `WM_SETHELPINFO`;
  journals record and play what `WinGetPhysKeyState` and `WinQueryQueueStatus` told (`WM_JOURNALNOTIFY`), and `WM_MOUSEMAP`;
  a frame does what every `SC_` value of `WM_SYSCOMMAND` says.
- **Frames can be made maximized or minimized** (`WS_MAXIMIZED`, `WS_MINIMIZED`), and windows of a class with `CS_FRAME` count as frames for broadcasts and DDE.
- **Text controls and lists do the rest of what their pages say:**
  list boxes scroll sideways (`LS_HORZSCROLL`, `LM_SETITEMWIDTH`, `LN_SCROLL`); the Insert key switches to overtyping in entry fields and MLEs; `ES_SBCS`, `ES_DBCS` and `ES_MIXED`;
  an MLE asks its owner (`MLN_MARGIN`, `MLN_SEARCHPAUSE`), tells what failed (`MLN_CLPBDFAIL`, `MLN_MEMERROR`, `MLN_UNDOOVERFLOW`), names what it can undo, and undoes fonts and colours.
- **Menus show all that their styles say:**
  bitmaps (`MIS_BITMAP`, from a resource too), several columns and rows (`MIS_BREAK`, `MIS_BREAKSEPARATOR`), a button at the end (`MIS_BUTTONSEPARATOR`), framed items, groups of single choices;
  a program draws its items in the menu bar and in pop-up menus too (`MIS_OWNERDRAW`), not only in pull-downs.
- **Containers and notebooks:** the user points at the place for the selected icons (`CMA_ARRANGESELECTED`), and mouse button 2 on a Warp 4 notebook's tabs lists its pages.
- **Files that a program makes when they are dropped:** `DrgDragFiles` does all its page says and is stable.
  With `fSourceRender` the program is asked for each file (`DM_RENDERFILE`, `DM_FILERENDERED`), and it hears what became of every one (`DM_DRAGFILECOMPLETE`, `DM_DRAGERROR`). Folders and `DrgAcceptDroppedFiles` ask for such files.
- **A printer on the desktop:** the System folder has a Printer, and what is dropped on it is printed as a PDF file.
  A program whose objects are dropped on it or on the Trash Bin can print or discard them itself (`DM_PRINTOBJECT`, `DM_DISCARDOBJECT`).
- **Help text that a program makes** (ADR-0254): the `Ddf…` calls fill the places a help panel leaves for it (`:ddf.`), with text, fonts, lists, links and pictures (`HM_QUERY_DDF_DATA`, `HM_INVALIDATE_DDF_DATA`, `HM_SET_OBJCOM_WINDOW`).
- **The help window tells its program what happens** (`HM_NOTIFY`), has the help file's push buttons (`HM_CONTROL`), takes a menu bar of the program's own (`HM_ACTIONBAR_COMMAND`) and offers its tutorial (`HM_TUTORIAL`).
  `HM_SET_USERDATA` keeps a value with it.
- **The errors of Warpine's own calls, of UCONV's and of LIBUNI's stable ones are listed** and shown by a sample, as those of all other stable calls.
- **The record of what is promised** holds the bodies of the headers' inline functions and the C++ headers too, so that a change of them is seen.

### Changed
- `bsdselect` (SO32DLL) and `tcpip32_set_errno` are provisional: no public page or header describes them.
- `UniStrToUcs` and `UniStrFromUcs` refuse a negative size, and `UniStrToUcs` no longer cuts a character of two UniChars in half.
- **UCONV's errors are those of its pages:** `UniUconvFromUcs` answers `ULS_INVALID` for what is no conversion object (`ULS_BADOBJECT` before), and `UniMapCpToUcsCp` for a codepage it has no name for.
  `UniStrToUcs` stops at bytes that are no character (`ULS_ILLEGALSEQUENCE`, `ULS_INVALID`); it replaced them. `UniCreateUconvObject` takes every codepage a program may have, 866 and `IBM-1208` too.
- `DosError` is no longer listed as a stub: it does what it says since 0.9.0.
- **A call that reads memory the program does not have fails** with its documented error at any length. It got zeros or old bytes, unless it read more than 64 KB.
  `DosSetExtLIBPATH`, the spooler's calls with a computer's name, `WinMessageBox`, `WinMessageBox2` and `WinCreateFrameControls` took such a text for one not given; they fail now.
- **`DosResetBuffer` on a named pipe waits** until the other end has read everything. It returned at once, so that a server could disconnect before its client had the answer.
- **A handle to another program's queue ends with that queue:** `ERROR_QUE_INVALID_HANDLE`, also when a new queue has the same name.
- **DLLs are terminated in the reverse order of their initialization** when `DosFreeModule` unloads several.
- **`WinRegisterClass` refuses `CS_PUBLIC`:** public classes are the shell's. It was taken, without effect.
- **Left at the beginning of a menu bar** opens the system menu, and Right at its end, too. They went round in the menu bar.
- **A line break in an MLE is one character,** in every insertion point, length and count. It was two. The text a program gets has CR LF, as before.
  The Text Editor therefore saves a file whose lines ended in several ways with CR LF throughout.
- **Text limits count bytes** of the queue's codepage in entry fields and MLEs, as documented. They counted characters.
- **An entry field without `ES_MARGIN` has no border,** and a spin button with `SPBS_NOBORDER` none either.
- **`SBCDATA` gives a scroll bar's slider its size only with `SBS_THUMBSIZE` or `SBS_AUTOSIZE`.** `SBM_SETTHUMBSIZE` needs neither.
- **Right and Left in a menu with columns** go to the next column before they leave the menu.
- **The menu inverts a highlighted item its program drew**, as the PM Reference says, unless the program makes `fsAttribute` and `fsAttributeOld` of `OWNERITEM` equal: that tells it that the highlight is drawn.
- **The files of `DrgDragFiles` with `fSourceRender` have no source name,** so that a target asks for them. A target that read them by name without asking gets none.
- **A dropped file no longer replaces one of its name without a word,** whether the target or `DrgDragFiles` makes it:
  the program is asked (`DM_DRAGERROR`), and `DME_REPLACE` does it. A file that a folder has its source make gets a name of its own there, `NAME (2).EXT`.
- **Programs of 0.9.0 and of this version do not run in one session.** End every Warpine program before you update.
- `MLM_QUERYUNDO` answers what can be undone or redone, not 1.
- `MM_INSERTITEM` and `MM_SETITEMTEXT` fail when the item's text is at a bad address. They made an item without a text.
- **A frame passes the help manager's messages (`HM_…`) on to its client.** They ended at the frame, unless the client was the window the program named.

### Fixed
- **The help window's Print** wrote the panel before, after a link was followed, and going back left the caption of the panel left.
- **A program that subclassed the help window's page** ended at address 0 when it called the old procedure.
- **`h_errno` in a program built with Open Watcom** read address 1 after a failed look-up: TCPIP32's `tcp_h_errno1` gave the number instead of its place.
- **A program built with Warpine's SDK that used one of TCPIP32's own calls** got its next socket addresses in another layout.
- **A negative number in a message of a WE program,** such as `LIT_END`, was refused by the built-in controls when C had widened it to 64 bits.
- **The source of a drag in another program never heard `DM_ENDCONVERSATION`** from a `DrgAcceptDroppedFiles` window, nor from a folder, the Trash Bin or the LaunchPad.
- **Several things dropped at once on the icon of the Trash Bin or the LaunchPad:** only the first was taken.
- **`DME_REPLACE` deleted the only copy of a file** that was dropped on the folder it is in.
- A control that another thread ended could still ask its owner for something.
- **A program whose first frame has no client** (`WinCreateStdWindow` without a class) ended, and so did one that tracked a rectangle or placed a window near the ends of the coordinates.
- **A call that waited for another program,** and ran a message meanwhile that changed the focus, could get the answer of a call made in between.
- **An exception that leaves a message during `WinTrackRect`** ends the tracking. It kept the pointer, and every later tracking of the thread failed.
- **After the desktop was resized,** `WinSetPointerPos`, `WinWindowFromPoint` and a frame's tracking went by the size it had at the start.
- `WinDdeInitiate` and `WinDdeRespond` no longer leave a block of shared memory behind for a program that could not be reached.
- **The standard font dialog** ended the program when it was asked for fixed and for proportional fonts only; it shows none then. So did an MLE lower than one line that was scrolled.
- **Setup strings with Japanese, Chinese or Korean text** are read by character: a character whose second byte is `^` swallowed what came after it, a `;` too.
- **A long text in an entry field or an MLE** no longer takes seconds to wrap after each change.
- **Files of the host dropped on a window** get as many tries to be taken as they should, each, and go to the window they were dropped on.
- **A read-only entry field** that is full no longer tells that there is no room (`EN_OVERFLOW`).
- **Pop-up menus of the desktop, folders, the LaunchPad and the Task Bar** are freed. Each one that was opened stayed until the shell ended.
- **Program objects keep long settings:** parameters, a directory or associations of 1024 characters or more were lost at the next start.
- **`scanf`** reads numbers of any length whole, and knows `%p`, `%a`, `%A`, `%F` and the sizes `j`, `z`, `t` and `L`.
- **`dynamic_cast` and `catch`** go by the C++ rules for private bases and for bases that an object has twice.
- **The Rust crate:** `thread::create`, `Anchor::register_class`, `dialog_box` and `load_dialog` are `unsafe`, as they call what they are given; a socket's time limit below a microsecond is no longer none at all.
- **`DosRead` of a pipe that two programs read** no longer blocks past the end of the program when the other one took the data.
- **A named pipe made again at once** after its last instance was closed has the type that was asked for. It got the old one's.
- **Two programs that open a new profile at the same moment** keep what the other wrote, and a profile that another program holds for long is waited for once, without stopping this program's file calls.
- **A failed write of the session's table of shared memory pools** no longer ends the program, and a pool is used only by programs that hold its memory.
- `C:NUL` and the other devices are found with a drive before them. They made a file.
- A session's folder is removed although a program was killed while it wrote there, and a busy host no longer makes a pipe's server use a whole processor.
- **A system DLL that a program loaded and freed** was lost: its next load gave another handle, and the old one was no longer known.
- **A text window of a PM program whose output set a smaller mode** (`ESC[=1h`) ended the program when its first cell lay outside that mode.
- **REXX:**
  `OVERLAY` at a position far past a string ended the program; a routine's compound variables counted after it had ended, until no more could be set; `SysFileTree` gave half of what it may; `LASTPOS` found a match that ends past its start position.
- **MCI:** `MCI_PLAY` goes as far as `MCI_TO`, and its position can be asked for while it plays; `play … from … to …`, `seek … to start` and `status … position` as strings.
  A sound that is stopped early no longer says it was successful, `MCI_WAIT` no longer stops what another thread started, and a full disk no longer costs the file that `MCI_SAVE` replaces.
- **A long wide line** (`GpiStrokePath`) is drawn to its end; `GpiStrokePath` and `GpiOutlinePath` of a modified path fail without losing it.
- **`KbdStringIn` edits double-byte characters whole** in the code pages that have them, as it does UTF-8's.
- **Text that begins with the bytes of a byte-order mark** is read in the program's code page.
- **More than eight threads may look up a host's name at once,** and `gethostbyaddr` follows a `CNAME` to the name.
- `XCOPY /S` into a folder of the source itself ends: it does not copy the target.
- **The resource compiler** takes negative coordinates in dialogs, and it and the IDL compiler refuse dialogs nested without end and macros that expand to nothing without end.
- **Text with a zero character in it, copied to the host's clipboard,** ended the desktop server. It is cut there.

### Security
- **A package shares the session's desktop and bus with others:**
  it has at most 128 connections to the desktop server (all packages 512), starts at most 4 services at once, and what waits for a client is bounded in bytes too; connections that only begin no longer keep everyone else out.
  It becomes active by itself once for each start, not once for each connection.
- **Ctrl+Alt+Esc also takes the input back** from a menu or other overlay that holds it.
- **A message from another program** to a built-in window names only shared memory in eleven more messages (`WM_QUERYCONVERTPOS`, `WM_WINDOWPOSCHANGED`, `HM_SET_HELP_WINDOW_TITLE` …). Their pointers were followed wherever they led.
- **A thread's first guest instruction runs with page tables loaded afresh.** Memory that another thread gave up while the thread was being made could still be reached by it.
- **A package cannot rename the user's files** through its own shadows: creating one again (`CO_UPDATEIFEXISTS`) let it change the title, and so the file's name.
  A shadow never leads to another shadow now, which could hide what is opened or end the shell.
- **A folder that holds one kept from programs** is not renamed by them, such as `C:\WARPINE` with the shell in it.
- **A package's folders are bounded:** a name has at most 32 parts and a package at most 65536 folders. A package of a few megabytes took all of the memory when it was opened.
- **A grant such as `C:\WARPINE.`** (with a dot or a space at the end) named Warpine's own folder and passed the check.
- **A drive cannot be mapped to the folder of the grants the user allowed,** and a write grant of something inside Warpine's state directory, or of a program's own permissions file, is refused.
- `gluScaleImage` bounds the picture it makes between two sizes, as it does the others.

## [0.9.0] - 2027-01-01

The calls that Warpine promises to keep do what their documentation says, and say what went wrong when they fail: files, processes, semaphores, windows, controls, drawing, printing, the text console, sockets and the C library.
A test makes each of them wrongly on purpose. What you have on your disk from older versions is read by every later one.
Some calls answer differently than before; *Changed* names each. It is the first of two versions that prepare 1.0.0.

### Added
- **Every stable call is made wrongly, on purpose** (round three of the stable APIs, ADR-0244).
  A test program makes the 1,036 calls Warpine promises to keep, all but a few that have a reason, with wrong pointers, sizes and handles, from four threads at once, with every table full, and killed at any moment.
  Afterwards Warpine must be alive, nothing may be left over, and another program running beside it must have noticed nothing.
  It runs with every change; once a week with new random numbers for longer.
- **What a program needs and Warpine lacks is told** (round four of the stable APIs, ADR-0245).
  A WE program or DLL that needs a missing call or DLL does not start, and one message names everything. A 32-bit program starts, and ends when it makes such a call: the crash box names it.
  Until now a missing call answered 0, or was a jump to anywhere.
- **A list of the missing calls,** each with its answer: 259 may come later, 124 are not planned. Those that ordinary programs use came with the rounds below (reference manual, *Calls That Are Missing*).
- **`WrpQueryVersion`** tells a program which Warpine it runs on.
- **Asynchronous I/O for large files and WE programs** (round five of the stable APIs, ADR-0246): `WrpIoStart` and `WrpIoCollect` take a 64-bit offset and give back a tag that can be a pointer. They are stable.
- **`WrpNotifyHost`:** one call for a notification on the host's desktop, with an icon and buttons or without. What it gives the program back can be a pointer. It is stable, as is `WrpSetWindowInputType`.
- **Time past 2038 for WE programs:** `os2/warpine.h` declares `WrpTime64`, `WrpGetDateTime64`, `WrpLocalTime64` and `WrpMakeTime64`, which only 32-bit programs could find by name.
- **Structures that can grow:** those that begin with their size say what program and Warpine each know, so a later version can add to them.
- **Files as OS/2 has them** (round six of the stable APIs, ADR-0247). What the calls on files do and answer now follows their public description:
  - **Sharing modes hold between programs.** A file that one program has open for itself alone cannot be written, deleted or moved by another.
  - **A program started by another has its open files,** not only its pipes.
  - **`DosCopy` copies folders,** appends (`DCPY_APPEND`), and leaves nothing half done when it fails.
  - **Every file on the host can be reached:** one whose name the program's codepage cannot write is shown under a stand-in name, `報告2026.TXT` as `__2026~Z17S.TXT`.
  - **Large files for WE programs:** `DosOpenL`, `DosSetFilePtrL`, `DosSetFileSizeL` and their `DosProtect` forms.
- **Sessions** (round 6b of the stable APIs, ADR-0247): `DosStartSession`, `DosSelectSession`, `DosSetSession` and `DosStopSession`.
  A program starts others in windows of their own, behind or in front, hidden, at a place, with its files or without. It brings them forward, ends them, and hears through a queue when they have ended.
- **Programs, threads, memory and modules as OS/2 has them** (round 6b, ADR-0247):
  - **`DosExecPgm` searches `PATH`,** and says why it starts nothing: no such file, a library, a damaged program, one the linker found errors in.
  - **`DosSetPriority` keeps the priorities** of threads and programs and shows them. The host runs the threads as before.
  - **`DosKillProcess` ends any program of the session,** not only a child.
  - **`DosError` can turn off the box** that a program's fault shows.
  - **`DosLoadModule` with a path loads that very file,** says why it fails, and names the module that is missing.
  - **Shared memory can be reserved** first and committed page by page, for all programs that have it. So can a `DOSSUB_SPARSE_OBJ` pool.
- **Semaphores, pipes, queues, languages and messages as OS/2 has them** (round 6c, ADR-0247):
  - **An event can release every thread that waits** (`DCE_AUTORESET`), or one of them (`DCE_POSTONE`), and is reset at once, between programs too.
  - **A queue posts the reader's semaphore** at each element, so a program can wait for a queue and other things together.
  - **A pipe takes a muxwait semaphore,** and a call on a pipe says why it cannot go on: the server went, the client left something unread, another thread closed it.
  - **A program can ask for another country's formats,** not only the user's.
  - **`DosPutMessage` breaks lines** between words.
- **`DosDumpProcess` for WE programs,** and crash reports of theirs with all sixteen registers and the last calls.
- **Messages, focus and input as PM has them** (round 7 of the stable APIs, ADR-0249):
  - **A window procedure runs on the thread that made its window,** also when another thread sends to it. Two threads are never in one window at once.
  - **`WinFocusChange`,** and one order of the messages when the focus or the active frame changes, whatever changed it.
  - **The mouse's higher messages:** `WM_BUTTON1CLICK`, `WM_CHORD`, `WM_BUTTON1MOTIONSTART`, `WM_SINGLESELECT`, `WM_OPEN`, `WM_TEXTEDIT` and the others, assigned to buttons and keys by system values that a program can set.
  - **`WM_SEM1` to `WM_SEM4`** are merged and come at their places in the queue. `WM_TRANSLATEACCEL` lets a window keep a key from its frame, and each queue has an accelerator table of its own.
  - **`WinSetSysModalWindow`** keeps the user's input to one window; `WinEnablePhysInput` turns it off for the program.
  - **Also new:**
    `WinQuerySysModalWindow`, `WinIsPhysInputEnabled`, `WinSetKeyboardStateTable`, `WinQueryQueueInfo`, `WinCancelShutdown`, `WinQueryObjectWindow`; `WinSetMsgMode` and `WinSetSynchroMode` (provisional); `WinSetErrorInfo` for WE programs.
- **Windows, painting and the clipboard as PM has them** (round 7b of the stable APIs, ADR-0249):
  - **The clipboard belongs to the session.** Every format reaches every program: bitmaps, long texts and a program's own formats.
    One program at a time has it open, and data promised for later is asked for (`WM_RENDERFMT`), also before its owner ends.
  - **A window is asked and told before the call returns:** `WM_ADJUSTWINDOWPOS` lets it change its new place, `WM_CALCVALIDRECTS` says which part of its picture stays. Owned windows move with their owner.
  - **What is hidden or destroyed is painted over,** and `WS_CLIPCHILDREN`, `WS_CLIPSIBLINGS` and `WinGetClipPS` keep drawing out of other windows.
  - **A frame hands on to its client** every message it does not process. `WC_FRAME` can be made with `WinCreateWindow` and `FRAMECDATA`.
  - **`WinGetSysBitmap`,** with Warpine's own pictures of scroll bars, title-bar buttons, check boxes and files; **`WinWindowFromDC`**; `WinLockVisRegions` (provisional).
  - **Pointers** are stretched to the system's size and can be asked for their bitmaps, the system's own too.
- **Dialogs, menus and controls as PM has them** (round 7c of the stable APIs, ADR-0249):
  - **A control's owner hears of a change before the call returns,** and no notification is lost.
  - **`WinSubstituteStrings` and `WinCreateDlg`;** a dialog's own texts can have the markers `%0` to `%9`.
    A dialog without `WS_VISIBLE` is shown once nothing typed waits for it.
  - **A menu given as a submenu is that submenu:** what the program changes in it later shows. `MM_REMOVEITEM` gives it back.
    Alt with a letter opens a pull-down of the menu bar, and a pull-down opened by the pointer takes the keys.
  - **Entry fields** tell of a full field (`EN_OVERFLOW`) and of scrolling, go on by themselves (`ES_AUTOTAB`), take their size from their text, and say whether they changed.
  - **Combination boxes** complete what is typed from their list. List boxes search, insert many items and take heights as documented.
  - **MLEs:** search round the end, a double click selects a word, Page Up and Page Down, Ctrl+Delete, exports and imports in parts.
  - **Buttons and static controls** size themselves to their contents; a static control's picture can be changed (`SM_SETHANDLE`).
  - **Spin buttons** take `SPBCDATA`, go on from what was typed, and fill up with zeros.
- **Containers, notebooks, sliders and value sets as PM has them** (round 7d of the stable APIs, ADR-0249):
  - **A container of a large database works:** the owner is asked for more records in time (`CN_QUERYDELTA`). Very many records are walked and selected quickly.
  - **A record in several containers** has a selection, a cursor and an icon place of its own in each.
  - **Also new:** `CM_HORZSCROLLSPLITWINDOW`, `CM_QUERYDRAGIMAGE`, `CM_SETTEXTVISIBILITY`; the grid view (`CV_GRID`, `CM_SNAPTOGRID`); five patterns for `CM_ARRANGE`; searches for a whole text (`CV_EXACTLENGTH`);
    data at the top, in the middle or at the bottom of their row, pictures as column headings, numbers in the locale's form.
  - **Notebooks work by keyboard:** Tab and the arrows move over tabs and buttons, a letter turns to its tab, Alt+Up leaves a page and Alt+Down enters it.
  - **Value sets** choose an item by the letter of its text. Sliders without a spacing keep their value when they are sized, also through a size of nothing.
  - **A refused message says why:** `WinGetLastError` has the reason its page names.
- **Drawing as PM has it** (round 8 of the stable APIs, ADR-0250):
  - **A segment keeps the calls, not what they drew.** Drawn again, it follows the transforms, the window or printer and the clip region of that moment: a kept picture can be zoomed, turned and moved.
  - **Segments call each other** (`GpiCallSegmentMatrix`), have an order, a transform and attributes, and can be drawn over a picture and taken away again (dynamic segments).
  - **`GpiSetStopDraw`** ends a long drawing from another thread; draw controls, boundary data, `GpiDrawFrom`.
  - **Lines, texts, markers, areas and images have their own colours and mixes.** `GpiSetAttrMode` and `GpiPop` bring values back.
  - **Markers, images, flood fills,** `GpiPolyLineDisjoint`, `GpiPtVisible`, `GpiRectVisible`, `GpiQueryRealColors`, `GpiQueryDevice`, `DevQueryDeviceNames` and the other queries that were missing: 48 calls in all.
- **Lists of the errors PM's and GPI's calls give, and of PM's messages and styles:** which are kept, which may still change, which are missing (reference manual, *PMWIN* and *PMGPI*).
- **A list of the errors each of the kernel's calls gives** (reference manual, *What the kernel's calls answer*), which a test program shows one by one.
- **The setting `calls.missing`** (`--missing-calls`, `WARPINE_MISSING_CALLS`): with `fail` a missing call answers with an error and the 32-bit program goes on, as before.
- **Profiles, printing, drag and drop and help as PM has them** (round 8b of the stable APIs, ADR-0249):
  - **Help follows its program:**
    the help window's title and size, its libraries and help tables, whether panels show their numbers and the panel *Using help* shows can be changed while the program runs (`HM_SET_HELP_WINDOW_TITLE`, `HM_LOAD_HELP_TABLE` and others), and asked for (`HM_QUERY`).
  - **A drag's source hears what each target answers** (`DM_DRAGOVERNOTIFY`), and a window that takes files is asked to show it (`DM_EMPHASIZETARGET`).
  - **`DevEscape` says why it failed,** and a printer's information context what the printer can do.
  - **The errors of these calls** are listed in the manual and tested, as those of drawing, windows and the kernel are.
- **The text console and sockets as OS/2 has them** (round 9 of the stable APIs, ADR-0251):
  - **`KbdGetFocus` binds the keyboard to one handle,** so that two threads no longer take each other's keys; a key's record has its time.
  - **`MSG_DONTWAIT` and `MSG_WAITALL`** work and are in the SDK's `<sys/socket.h>`.
  - **Every wait of a socket call can be ended:** by a signal, `so_cancel`, `soclose` or the program's end, also when two threads use one socket.
  - **A socket call's error belongs to its thread.** Another thread's call no longer changes it.
  - **A blocking `send` goes whole,** however long it is; `readv` and `writev` take 16 MB instead of 64 KB.
  - **The errors of these calls** are listed in the manual and tested one by one, as the kernel's are.
- **Thread-local variables in WE programs and DLLs** (round 9b of the stable APIs, ADR-0248), from C, C++ and Rust, with C++'s destructors at a thread's end; and the compilers' stack protector.
- **`WrpAtThreadEnd`:** a routine that runs when its thread ends. It is stable.
- **A list of how each function of the C library fails** (reference manual, *The C Library's Errors*), which a test program shows one by one.
- **Your files outlive a version** (round ten of the stable APIs, ADR-0252): every 1.x reads what v0.7.0 and every later release wrote, and the tests open what v0.7.0 really left on a disk.
  The reference manual says where your files are and which versions are read (*Your Files and Upgrades*).

### Changed
- **A file a newer Warpine wrote is refused by name, and never written over** (ADR-0252).
  With newer settings, or newer profiles on drive C, no program starts: until now settings were left out with a warning, a package's denials among them.
  The desktop's archives with such profiles, or damaged ones, are not put back.
- **Nine of Warpine's own calls have ended** (ADR-0246). They were provisional. A program that uses one still starts, and the call answers `ERROR_NOT_SUPPORTED`; built again, it uses:

  | Instead of | Now |
  |---|---|
  | `WrpIoSubmit`, `WrpIoSubmit2` | `WrpIoStart` |
  | `WrpIoWait` | `WrpIoCollect` |
  | `WrpShowHostNotification`, `…Icon`, `…Ex` | `WrpNotifyHost` |
  | `WrpQueryPackageInfo` | `WrpQueryPackage` |
  | `WrpBusReceive` | `WrpBusGetMessage` |
  | `WrpSetSessionCountry` | `WrpSetSessionLocale`, with the whole locale (`COUNTRY=JP;LANG=zh_TW`): what is left out is set back |

- **Answers that changed** (ADR-0247). A program that looked at the old ones will notice:

  | Call | Before | Now |
  |---|---|---|
  | `DosCopy` onto an existing file | replaced it always | 5, unless `DCPY_EXISTING` or `DCPY_APPEND` |
  | `DosDelete`, `DosMove`, `DosSetPathInfo` of a file in use | done | 32 |
  | `DosOpen`: the file is there, and the call is to fail then | 80 | 110 |
  | `DosOpen`: a reserved bit, no such mode or action | ignored | 87 or 12 |
  | A folder on the path, or the drive, is not there | 2 or 15 | 3 |
  | A name over 254 bytes, or a path over 259 | taken, or 2 | 206 |
  | A new name with a sign none may have, or a device's | taken | 123, or 5 |
  | `DosSetFileLocks` flags | the two bits exchanged | bit 0 shares, bit 1 is atomic |
  | `DosWrite` on a full disk | a part, and 0 | 112, and nothing written |
  | `DosSetFilePtr` before the start; of a pipe | 5; 1 | 131; 132 |
  | A protected handle without its lock | 6 | 5 |
  | `DosDeleteDir` of a folder with something in it | 145 | 5 |
  | `DosSetPathInfo`, `DosSetFileInfo`, `DosSetFSInfo` with a short buffer | 111 | 122 |
  | `DosFindFirst`, `DosFindNext` with no search's handle | a new search, or 18 | 6 |
  | `DosEnumAttribute` of a file that is not there | 0, no attributes | 2 |
  | `DosFSCtl`, `DosShutdown`, `DosDebug`, `DOS16REQUESTVDD` | 0, or 87 | 1; `DosFSCtl` answers `FSCTL_MAX_EASIZE` |
  | `DosSetMem` of memory that is nobody's; past the end of a block | 0 | 487; 32798 |
  | `DosAllocSharedMem` without `PAG_COMMIT` | committed memory | reserved memory |
  | `DosLoadModule` that fails | 126 or 193 | the reason: 2, 3, 5, 11, 32, 127, 190, 191, 192 … |
  | `DosLoadModule` with a path, another module of the name being loaded | that other one | the file itself |
  | `DosFreeModule` of a module the program did not load | 0, and it was gone | 12 |
  | `DosQueryAppType` | 1 for every OS/2 program | the type in its header |
  | `DosExecPgm` of a library or a damaged program | 0 | 190, 11, 191, 192 |
  | `DosKillProcess` of a program that is no child | 303 | 0, and it ends |
  | `codeTerminate` of a child that ended by a fault | `TC_EXIT` | `TC_EXCEPTION` |
  | The exit list of a WE program after a fault | `TC_TRAP` | `TC_EXCEPTION` |
  | `DosRaiseException` in a 32-bit program without a handler | an error, and the program went on | the program ends |
  | `DosUnwindException` to a handler that is not set | 87 | 1 |
  | One semaphore too many for the program or the session | 100 | 290 |
  | Opening a semaphore by its name into a handle that is not 0 (set it to 0 first) | the name counted | 87 |
  | `DosReadQueue`, `DosPeekQueue` with `DCWW_NOWAIT` and no event semaphore | done | 87 |
  | `DosPeekQueue` after the last element | 342 | 340 |
  | `DosWriteQueue` with a priority over 15 | an error | 0; it counts as 15 |
  | `DosTransactNPipe`, `DosCallNPipe` on the client's end of a one-way pipe | 11 | 5 |
  | A server that goes instead of answering | 0, and no data | 233 |
  | `DosWrite` to a pipe whose other end closed with data unread | 109 | 157 |
  | `DosCallNPipe`: every instance in use for too long | 231 | 95 |
  | The NLS calls: a country or codepage Warpine does not have | taken | 398, 476 |
  | `DosQueryCtryInfo` with an area under 40 bytes | 0 | 399 |
  | `DosGetMessage`, `DosQueryMessageCP`: the file is not there | 318 | 2 |
- **PM's messages and answers that changed** (ADR-0249):

  | | Before | Now |
  |---|---|---|
  | `WM_ACTIVATE`, second parameter | the other window | the frame itself |
  | `WM_CONTEXTMENU`, second parameter | `TRUE` for the mouse, in the low word | `TRUE` for the keyboard, in the high word |
  | `WM_ACTIVATE` when the focus changes | posted, after `WM_SETFOCUS` | sent, between the two `WM_SETFOCUS` |
  | `WM_CHAR` of a printable key | two messages, the key and the character | one with both |
  | A button's release or double click left to the default | nothing | sent to the owner |
  | `WM_SEM1` to `WM_SEM4` | each waits by itself, in the order posted | one of a kind, at its rank |
  | `MB_SYSTEMMODAL` | the program's other frames are disabled | they get no input |
  | `WinStopTimer` of no timer | `TRUE` | `FALSE` |
  | `WinSetHook` of a hook that is never called | done | refused |
  | `WinSetCapture` while another window of the program has the pointer | taken over | refused |
  | `WinGetMsg` without a `QMSG` | ignored | an error |
  | A pointer in a message to another program's control | followed there | refused, unless it is in shared memory |
  | `WinCreateStdWindow` without `FCF_SHELLPOSITION` | a frame of 640 × 480 | a frame of no size; one that is visible and never sized gets the shell's place |
  | `WinCreateStdWindow` without a client class | a client | none |
  | A window of a class nobody registered | made | an error |
  | `WM_SIZE`, `WM_MOVE`, `WM_SHOW`, `WM_ENABLE` | posted | sent, before the call returns |
  | `WM_DRAWCLIPBOARD`, `WM_DESTROYCLIPBOARD` | posted | sent, before the call returns |
  | `WinOpenClipbrd` while another program has it open | done | waits |
  | `WinSetClipbrdData` of a promise (0) | `TRUE` | `FALSE` |
  | A `ULONG` and a `USHORT` window word at the same bytes | two values | the same bytes |
  | `WinDrawPointer` of a system pointer | draws nothing | draws it |
  | `WM_CONTROL` | posted | sent, once the control has handled the message |
  | `WinDismissDlg` | the dialog is hidden when its loop ends | hidden, and its owner enabled, at once |
  | A dialog whose template or class is not there | made without it | an error |
  | A menu given as `hwndSubMenu` | copied | the submenu itself |
  | A read-only entry field, MLE or spin button | refuses the program too | refuses its user only |
  | A text set past an entry field's limit | taken whole | cut |
  | `MLM_INSERT` past the limit | inserts nothing, silently | and sends `MLN_OVERFLOW` |
  | `MLM_SETTEXTLIMIT` below the text | taken | refused, with the characters over it |
  | `MLM_QUERYSELTEXT` | without the NUL | the NUL counted |
  | `MLM_SEARCH` from the text's end, or with the stop not after the start | nothing found | goes on from the beginning: a loop that counts matches stops at the first one before its start |
  | `LM_INSERTITEM` past the end | taken as the end | `LIT_ERROR` |
  | A radio or user button clicked twice | `BN_CLICKED` twice | then `BN_DBLCLICKED` |
  | Containers: `flRecordAttr` and `ptlIcon` written into a record | counted at the next painting | count when the record is inserted or invalidated (`CM_INVALIDATERECORD`) |
  | Containers: the pattern of `CM_ARRANGE` | in the first parameter | in the second |
  | Containers: the split details view | one of `pFieldInfoLast` and `xVertSplitbar` was enough | both must be set |
  | `CM_REMOVERECORD`, `CM_REMOVEDETAILFIELDINFO` without `CMA_INVALIDATE` | redrawn | not redrawn; the answer counts root records |
  | `CM_FILTER`, `CM_SORTRECORD` that change nothing | `TRUE` | `FALSE` |
  | `CM_QUERYVIEWPORTRECT` with `CMA_WORKSPACE` | what the records cover | the work area, in workspace coordinates |
  | A tree view: how many records are selected | as the style says | one |
  | `CA_OWNERDRAW` | the owner draws records | the title and the tree's expanders too; `idItem` is 0 in the details view |
  | Notebook buttons without `BKS_BUTTONAREA` | shown | none |
  | `SLM_QUERYTICKPOS` of a tick that is not there | −1 | 0 |
  | A circular slider's keys | arrows, Page Up, Home and so on | Left and Right; the others reach the dialog |
  | A circular slider without `CSS_CIRCULARVALUE`; with `CSS_360` | a knob; the value in the middle | a line; no value |
  | Home in a value set from right to left | the leftmost item | the rightmost, as its first |
  | A text too long for a tab, a scale or an item | cut | refused |
- **Drawing calls whose answers changed** (ADR-0250):

  | | Before | Now |
  |---|---|---|
  | A null pointer given to a GPI call | taken as memory at address 0 | an error |
  | `GpiOpenSegment` of a segment that is there | emptied it | in `DM_RETAIN` the new calls go before the old ones; else an error. `GpiDeleteSegment` empties |
  | A transform or default changed after a segment was kept | no effect on it | counts when it is drawn |
  | `GpiSetViewingTransformMatrix` | for all drawing | for the segments opened next |
  | `GpiSetAttrs` of a colour or mix | for all primitives | for the one named |
  | Queries of an attribute at its default | the value it has | the `*_DEFAULT` value |
  | A `*_DEFAULT` value, or a negative colour, in a bundle | taken | an error |
  | A call inside an area or path, in a micro space or while a segment is only kept, where its page forbids it | done | refused |
  | `GpiQueryPel` outside the bitmap or clip | `CLR_NOINDEX` | `GPI_ALTERROR`, with the reason |
  | `GpiCreatePS` without units; without a size and a device context | done | an error |
  | A second presentation space on one device context; closing one that is in use | done | an error |
  | `GpiResetPS` with `GRES_SEGMENTS` or `GRES_ALL` | kept the clip region and the defaults | destroys the one, resets the others |
  | `GpiDeleteSetId` of an identifier in use | done | an error |
  | `GpiSetBitmapId`, `GpiSetBitmap` of a bitmap that a device context has | done | an error |
  | `GpiCreateLogFont` without attributes | the default font | an error |
  | `GpiCreateBitmap`, `GpiLoadBitmap` without a presentation space | done | an error |
  | Viewing limits the wrong way round | an error | nothing is drawn |
  | Colour tables and palettes: options, flags and starts PM does not define | ignored | an error |
  | Arcs with a multiplier over 255 or a negative angle | drawn | an error |
  | `GpiPlayMetaFile` in an open segment; of bits that are not whole | drawn; the old picture | an error |
  | `WinDrawBitmap` of a bitmap that is not there | `FALSE` | and the reason |
  | A WE program's GPI call with a pointer it may not use | 0 | the call's own failure value |
  | `PSTR8` in the SDK's headers | `char *` | a pointer to `STR8`: a plain string needs a cast |

- **Five calls that no public source describes** are provisional: `DosQueryFileMode16`, `DosRawReadNPipe`, `DosRawWriteNPipe`, `DosFlatToSel` and `DosSelToFlat`.
- **The SDK's `MUST_HAVE_*`** have the values of the public headers. Programs built with the old ones find nothing when they search for folders only: build them again.
- **Profiles, programs, printing, drags and help whose answers changed** (ADR-0249):

  | | Before | Now |
  |---|---|---|
  | `WinQueryTaskSizePos` that works; that fails | 1; 0 | 0; the error, as its siblings |
  | `WinStartApp`: no such file; no such window; details that make no sense; a kind of program Warpine does not run | other errors | `PMERR_DOS_ERROR`; `PMERR_INVALID_WINDOW`; `PMERR_INVALID_PARAMETERS`; `PMERR_INVALID_APPL` |
  | A switch-list entry for a window that is no frame, or a session there is not | taken | an error |
  | `PrfQueryProfileString` of a value longer than the buffer | cut silently | cut, with `PMERR_BUFFER_TOO_SMALL` |
  | `SplQmOpen` without open data | opened the queue | `PMERR_INVALID_PARM` |
  | The spooler's queries that fail | the error only in `WinGetLastError` | the error is the answer |
  | The strings of a drop | deleted by source and target | the target's to delete; the source's when nothing was dropped. In Rust, `drag::Info::accept` takes a drop |
  | `DrgSetDragPointer`, `DrgSetDragImage` | until the drag's end | while the pointer is over that target |
  | `DrgDragFiles` | `TRUE` when the files were dropped | `TRUE` once the drag began; the call is provisional |
  | `DM_DRAGLEAVE` | also to a window not told of the drag | only to one that was |
  | `DrgDrag` while another window has the mouse | done | `PMERR_ALREADY_DRAGGING` |
  | A help window's caption | the panel's title | the program's title, a dash and the panel's |
  | `HM_DISMISS_WINDOW` with no help shown | 0 | `HMERR_PANEL_NOT_FOUND` |
- **Console and socket calls whose answers changed** (ADR-0251):

  | | Before | Now |
  |---|---|---|
  | A VIO or KBD call with a handle there is not, or no memory where it reads or writes | done, or a part of it | an error |
  | A VIO, KBD or MOU call in a detached program | text in its starter's output; a wait for ever | `ERROR_VIO_DETACHED`, `ERROR_KBD_DETACHED`, `ERROR_MOU_DETACHED` |
  | Reading with a handle of `KbdOpen` | done | `ERROR_KBD_FOCUS_REQUIRED` without `KbdGetFocus` |
  | A second `VioPopUp` that is to wait | an error | waits |
  | Most VIO calls during a pop-up | done | `ERROR_VIO_ILLEGAL_DURING_POPUP` |
  | `VioSetMode` | emptied the screen | keeps the text, with the cursor at the top left |
  | `VioSetCurType` with a width above 1 | taken | `ERROR_VIO_WIDTH` |
  | `VioGetConfig`'s display | 3, a monochrome one | a colour one |
  | `VioShowBuf` before `VioGetBuf` | an error | ignored |
  | `VioModeUndo` with a reserved word that is not 0 | `ERROR_VIO_INVALID_PARMS` | `ERROR_VIO_BAD_RESERVE` |
  | `MouOpen` with another driver's name | done | `ERROR_MOUSE_INV_MODULE` |
  | `sock_errno`, `h_errno` after a call that succeeded | 0 | what they were: they mean something after a failure only |
  | A number that is no socket, in a 32-bit program | `SOCEBADF` | `SOCENOTSOCK` |
  | `getsockopt` of `SO_ERROR` | the host's number (111) | the TCP/IP error (10061) |
  | `socket` of a family there is not | `SOCEAFNOSUPPORT` | `SOCEPFNOSUPPORT` |
  | `sendto` with an address on a connected socket; `connect` of a listening one | the host's answer | `SOCEISCONN`; `SOCEOPNOTSUPP` |
  | `accept` on a datagram socket | waited for ever | `SOCEOPNOTSUPP` |
  | `readv`, `writev` | left their list of buffers as it was | move its addresses and lengths past what was done: set it again before the next call |
  | `gethostbyname`, `gethostbyaddr`: the host's name server does not answer | `HOST_NOT_FOUND` | `TRY_AGAIN` |
  | `send_file` on a socket for datagrams | one datagram a part | `SOCEOPNOTSUPP` |
  | An accepted socket | waited, without a time limit | has the listening one's mode and limits |
- **`KbdSetCustXt`** is provisional: no public source describes its table, so Warpine keeps it and does not use it.
- **WE programs and DLLs are built for each other** (ADR-0248): a WE program built with this SDK takes only DLLs built with it, and an older program only older ones; another is refused with `ERROR_BAD_DYNALINK`. Build both again.
  Assembler code that reads the chain of exception handlers at `%fs:0` has to go through `%fs:8`.
- **The Rust crate `warpine-os2`:** `pm::send`, `send_item`, `default` and `default_dialog` are `unsafe`, as a message's parameters can be addresses. `pm::click` is new; the types of the controls are as they were.
- **A child cannot use a range its parent locked** in a file both have (`DosSetFileLocks`), nor unlock it.
- **The C library** (ADR-0248). When a program is compiled again:
  `fpos_t` has 8 bytes in a 32-bit program too, and `LONG_MAX`, `LONG_MIN` and `ULONG_MAX` are those of a 64-bit `long` in a WE program.
  `fseek` and `ftell` fail with `EOVERFLOW` where a `long` cannot hold the position; `strtol` and its kin with `EINVAL` for a base that is none; `gmtime` and its kin give NULL for a year past an `int`.

### Fixed
- **What you allowed a package, the words an input method learned, and a folder's look and settings** will not be lost to an older Warpine that is run for a while:
  it took what a newer one had written for nothing and wrote over it (ADR-0252). Warpine 0.8.0 and older still do.
- **A setting Warpine does not know no longer costs all the others** when a program starts; what the file denies to packages holds.
- **A stream or `malloc` used in a critical section no longer stops the program for ever** when a thread that the section stopped has its lock.
  A thread that ends in a critical section leaves it before its routines and destructors run.
- **What a second look at these versions' calls found:**
  - **Files:** `DosCopy` onto an existing file keeps that file's permissions on the host. A name that differs in case is found again after another program deleted the file.
    A package's file cannot be put outside its drive while a folder is exchanged. Out of host descriptors, a sharing mode is refused, not forgotten.
  - **Pipes:** a client that dies in the middle of a message no longer leaves the server waiting, and empty messages have a limit too.
  - **Asynchronous I/O:** two requests at once no longer wait for each other.
  - **Text consoles:** `KbdOpen` and `KbdClose` interrupted in their wait do nothing; a thread gets back only what it waited to undo.
  - **Messages:** a system control whose answer comes from the program's own procedure gives it when a message hook is there too, and a broadcast to frames reaches their clients through them.
    A thread that holds `WinLockVisRegions` while it waits for another's answer no longer stops both.
  - **The clipboard:** a thread that ends while it renders closes it, and pasting what another thread of the program promised works.
  - **Dragging:** Esc ends a drag over a program that does not answer.
  - **Containers:** a filter, a sort or an edit no longer touches a record that the program freed meanwhile; taking out many columns or records is quick.
  - **Notebooks:** a page whose dialog cannot be loaded stays as it was.
  - **Menus** of more than 1,023 items are drawn and chosen from rightly.
  - **MLEs** search and replace long texts without a wait.
  - **The file dialog** asks about each of very many chosen files.
  - **Texts** that do not fit are cut after a whole character.
  - **Drawing:** very large windows, bitmaps and lines take no memory for what is not seen; `WinFillRect`, `WinDrawText` and their kind respect a space that another thread draws in (`PMERR_PS_BUSY`).
- **Atoms and other handles outlive a crash of the desktop** on a slow disk too.
- **The C library** (ADR-0248):
  - threads that share a stream no longer lose, repeat or mix each other's bytes: a call has the stream for itself;
  - `malloc` of 4 GB and more in a WE program gave a block too small, `fwrite` of as much wrote a part, and `fread` and `fwrite` took a size that overflows;
  - `fgets` gave a part of a line an error had ended, `printf` failed for ever after one error, and the end of a file was forgotten;
  - `pow` of a negative infinity to a broken power gave NaN, and `ungetc` to a stream only written made the next byte overwrite the last;
  - `ERANGE`, `EDOM` and `EOVERFLOW` were missing in many functions of mathematics, rounding, printing and time, and told for infinite arguments;
  - a WE program's `malloc` found no memory from some 200 MB on; now it takes what there is above 4 GB;
  - the 129th static C++ object with a destructor was never destroyed.
- **The order of a program's own frames** is right at once after a call that raised one:
  `WinBeginEnumWindows` and `WinQueryWindow` could briefly give the order of the picture before.
- **Windows and messages** (round 7):
  - a program that destroys a window, dialog or menu while Warpine works on it goes on;
  - messages of WE programs keep parameters past 32 bits, and none is lost;
  - a window class of the wrong kind, a dialog template or an icon with wrong numbers is refused;
  - a capture ends with its window, queue or thread, and that of a program that hangs with Ctrl+Alt+Esc;
  - a dialog that ends makes its owner's frame active again;
  - a stopped timer sends nothing more;
  - the opening block of a DDE conversation no longer leaks for each window that takes no part.
- **Windows and painting** (round 7b):
  - an accelerator table, an icon and an enumeration that PM made for a window go with it;
  - `WM_PAINT` is not lost when the queue is full;
  - a window that owns itself through others is refused; walking along the owners would never end;
  - the corner between a frame's scroll bars has the frame's colour.
- **Dialogs, menus and controls** (round 7c):
  - a dialog whose program reads its messages itself (`WinGetDlgMsg`) disables its owner, and enables it at the end;
  - a key that a dialog or message box does not use reaches its owner;
  - long lines in a field are drawn and clicked in without a wait.
- **Programs that leave a window procedure or exception handler by `longjmp`** go on working. A dialog left that way stayed on the screen, and after 512 times no window procedure was called any more.
- **Windows of WE programs** are in the Window List as soon as they are shown. They were missing until the user touched them.
- **`CMD.EXE` ends when another program asks it to,** also while it waits for a command.
- **A program that another one ends:**
  - its parent hears that it was killed (`TC_KILLPROCESS`), not of a normal end;
  - one in a package runs its exit list, and gets the signals, flags and priorities sent to it;
  - one ended right after its start does not just vanish;
  - with its tree, the program it waits for ends too, also CMD.EXE's.
- **One program can no longer end the desktop** by asking for a pop-up menu far outside it.
- **A program out of memory still gets its exception handlers called,** so that a C++ program can catch `bad_alloc`.
- **A program out of file handles** no longer takes the other programs for ended, and no longer removes the shared memory they use.
- **Wrong lengths:** `DosRead` and `DosWrite` with a length far beyond the buffer fail. They overwrote the program's other memory, or took gigabytes.
- **Several threads:**
  - a window is not made under one that another thread has just destroyed;
  - `WinProcessDlg` refuses a dialog of another thread, whose messages it took;
  - closing a socket, or the last handle of a named pipe, ends the calls that wait on it, reads and writes too.
- A write to a named pipe that must not wait no longer sends a part of a message and then waits for room.
- `DosDisConnectNPipe` no longer waits for a client that does not read while another thread writes to it.
- `vkAllocateMemory` of more than the device has is `VK_ERROR_OUT_OF_DEVICE_MEMORY`; with some drivers the program lost its device.
- A program that asks a running package for something (`DosSetPriority`, a signal exception, a process flag) is heard; most times it waited ten seconds and was refused.
- A program whose timer is just due ends; it hung now and then.
- `VioGetMode` and `VioGetConfig` with a record shorter than Warpine's no longer overwrite what is behind it.
- `recv` on a socket with `SO_RCVLOWAT` no longer waits for more than it was asked for.
- `soclose` of a socket with `SO_LINGER` ends its wait when the program gets a signal or ends.
- A name server that is not running no longer holds up a look-up: the next one is asked at once.
- `WinFillRect` and `WinInvertRect` take any numbers.
- `DosCopy` keeps the holes of a sparse file, and stops when its program does.
- `DosExecPgm` refuses folders and devices; `DosProtectOpen` checks where its lock goes before it opens the file; a failed `DosOpenQueue` leaves the program's own queue open.
- `DosBeep` with a very long duration plays for as long as asked, without taking memory for all of it.
- What a killed program left in the session's folder is cleared by the last program to end.
- A crash report of a WE program shows that program's calls and code.
- `DosQueryProcAddr` no longer finds text console calls that Warpine does not have, nor calls that a WE program cannot make. For `KbdFlushBuffer` by name it gave the address of another call.

## [0.8.0] - 2026-12-28

Warpine can be used with fingers and without a keyboard: touch, and a keyboard on the screen. It types Japanese.
Programs find a real PDF printer, whose pages are text and not pictures. And from now on it is written down which calls stay as they are in later versions.

### Added
- **The PDF printer is a real printer to programs** (round seventy-four, ADR-0238).
  Programs that ask which printers there are now find it, with its queue, port and driver (`SplEnumQueue`, `SplEnumPrinter`, `SplQueryQueue` and the others), and it is the default printer.
  - **Paper and orientation:** a program can ask for them in a dialog (`DevPostDeviceModes`): A3, A4, A5, B5, Letter, Legal or Tabloid, upright or lying. The Text Editor has it as File > Job properties.
  - Without a choice, a job is on the paper of your region. `--paper` (setting `locale.paper`, `WARPINE_PAPER`) names another.
  - Programs that make their own printer data (`SplQmWrite`, `DEVESC_RAWDATA`) can print: the data become a file in `C:\SPOOL` as they are.
  - `samples/pm_printer_test` shows the calls, as a 32-bit and as a WE program.
- **Printed pages are text and lines, not pictures** (round seventy-five, ADR-0239).
  The text of a printed file can be searched, copied and read aloud, and it is sharp at any size. Files of text are much smaller.
  What PDF has no equal for (XOR drawing, patterns, bitmaps) is a picture in its place.
- **Touch screens** (round seventy-six, ADR-0240). Every program can be used with fingers, as if they were a mouse:
  - a tap chooses, two taps are a double click;
  - holding still for half a second opens the context menu, and moving on from there drags an object;
  - one finger scrolls lists, texts and windows with a scroll bar; two fingers scroll anything that scrolls, sideways too;
  - a tap a little beside a dialog's button still presses it, and a window's border can be pulled from just inside it.
  - It is tested by script (`samples/pm_touch_test`), not on a touch screen yet.
- **A keyboard on the screen** (round seventy-seven, ADR-0215 stage 7). Tap a text field with a finger, and it opens along the lower edge.
  - It has the keys of your keyboard layout, with Ctrl, Alt, the arrows and the function keys, or digits alone where only digits are taken.
  - The desktop moves up when the field would be covered. No program notices.
  - Input methods work with it. Bopomofo, Cangjie and Array show their signs on the keys.
  - `--screen-keyboard` (setting `input.screen-keyboard`, `WARPINE_SCREEN_KEYBOARD`): `touch`, `on` for a mouse too, or `off`.
  - For programs: `WRP_INPUT_ADDRESS`, a field for addresses. For input method engines: labels for the keys, in C and Rust; engines built before keep working. One built with this SDK needs Warpine 0.8.0.
- **Japanese input** (rounds seventy-eight and seventy-nine, ADR-0241):
  `apps/japanese`, an engine of Warpine's own with the dictionary of Mozc, the open part of Google Japanese Input.
  Type the sounds in Latin letters and press Space: whole sentences are converted, phrase by phrase.
  - Space goes on through what a phrase can be, the arrows go to another phrase, and with Shift they make it longer or shorter.
  - F6 to F10 change to Hiragana, Katakana, narrow Katakana and Latin letters. What you choose comes first the next time.
  - `./vendor/setup_mozc.sh`, then `make -C apps/japanese install-package`.
- **More of Presentation Manager from Rust** (round eighty):
  `warpine-os2` has safe calls for containers with columns, trees and icons, for pictures and a program's own formats on the clipboard, for fonts and bitmaps, and for files that a drag's source makes for its target.
  `samples/rust_pm_data` shows them, as a 32-bit and as a WE program.
- **WE programs can use more than 48 GB of memory** (round eighty-three, ADR-0242), as much as the machine has.
  Raise `--high-memory-frames` (to 512G at most) and the session's limit, `WARPINE_SESSION_MEMORY_MAX`; past 64 GB `--high-memory-area` too. The defaults stay:
  3 GB for a program, 8 GB for a session.
- **System Setup's Input page lists the methods not in use by name,** and says that Cangjie and Array 40 type Traditional Chinese only: their tables have no simplified characters.
- **Cangjie, fifth generation** (倉頡五代, ADR-0228 addendum), as the package `org.warpine.cangjie5`, by the table of its inventor's own studio:
  `make -C apps/tableinput install-package`, then System Setup's Input page.
  No licence is stated with that table (`apps/tableinput/tables/README.md`); who passes Warpine on may leave the file out.
- **C++ exceptions may leave more of Warpine's calls** (round eighty-one, ADR-0207):
  one thrown in a window's drag messages, or in a message that arrives while the program waits for its own send, reaches the `catch` around `DrgDrag` or `WinSendMsg`.
  It ended the program before. The drag ends as a cancelled one, the send is given up.
  - The SDK's headers name whose loop a message filter is called from (`MSGF_DIALOGBOX`, `MSGF_MESSAGEBOX`, `MSGF_TRACK`).
- **What a program may count on in later versions** (ADR-0243). Every call and header is now marked stable, provisional or private:
  the reference manual's *What Stays the Same* lists them, `warpine --compat` shows them, and `os2/warpine.h` names the calls that are only for Warpine's own Shell and System Setup.
  From 1.0.0 on, a program that keeps to the stable ones runs unchanged on every 1.x.
  - What is promised is written down in `targets/api_record.txt`, and a change that breaks it fails the tests. Programs built with v0.7.0's SDK are kept and run with every change.

### Changed
- **The system's mouse pointers are sharp on HiDPI displays**, and every pointer is as large as everything else there: under X11, or with a scale of your own (`WARPINE_SCALE`), it was half as large at scale 2.
- **The mouse wheel scrolls list boxes.**
- **`DEVOPENSTRUC.pdriv` is a `PDRIVDATA`** in the SDK, as in the Toolkit; it was a plain pointer.
  C++ and Rust programs that put another pointer there need a cast, and a program that declared `DRIVDATA`, `HCINFO` or `PRQINFO3` for itself takes the SDK's now.
  Programs already built run as before.
- **Packages of Warpine's own applications hold the GPL's text** (`GPL3.TXT`): the Text Editor, and the engines for tables and internal codes had none.

### Fixed
- **`struct icmp` in WE programs:** `n_time`, `n_long` and the address mask had 64 bits, so an ICMP timestamp or mask message was not as it is on the wire. They have 32 now; build such a program again.
- **`h_errno` in `netdb.h`** is defined for 32-bit programs only. A WE program that used it did not compile.
- **`warpine --compat` no longer calls the program list a stub.** The six calls (`PrfAddProgram`, `PrfQueryDefinition` and their like) have worked for weeks.
  Several counts of the reference manual were wrong too; a test compares its summary with the program now.
- **A picture stretched from beyond its bitmap's edge** is as sharp as any other at a display scale.
- **A window is told when a drag over it ends with its program.** When the dragging program was ended or crashed, the window under the pointer never got `DM_DRAGLEAVE` and stayed emphasized.
- **A drag to another program is not lost at its first step.** A target that let go of the drag's data after each message, as the documentation asks for, was never asked again and took no drop. The same went for files dropped from the host.
- **Files dropped from the host on a window that closes just then** no longer leave their `DRAGINFO` in memory.
- **Pictures on the clipboard are freed** when it is emptied or takes another one: a program that copied many ran out of bitmaps.
  When another program copies something, the formats that only this one knows go too, as they stood for what is no longer there.
- **Raw print data after large pages** is not refused any more for the room of the pages it replaces.
- **Underlined and struck-out fonts have their lines.** `GpiCreateLogFont` took no notice of `FATTR_SEL_UNDERSCORE` and `FATTR_SEL_STRIKEOUT`. Now `GpiCharString` and `WinDrawText` draw them and `GpiQueryFontMetrics` reports them.
- **A command window closes at once.** The built-in `CMD.EXE` did not hear that its window or the desktop was closed, and was ended five seconds later. Now it asks the program it runs to end, starts no further command, and ends.
- **Private sessions leave nothing behind:** the `…-services` folder of a session started with `WARPINE_SESSION=private` stayed in the runtime folder until the host restarted. The next program removes it now, with the rest of that session.
- **`warpine --try-engine` leaves its session** when it ends; its record stayed until another program started.
- **A program run by `CMD.EXE` no longer opens as its shell was started.** When a program had started `CMD.EXE` with `WinStartApp`, maximized or with a place and size, each program run from that shell opened that way too.
- **A private session stays one session.** With `WARPINE_SESSION=private`, each program run from `CMD.EXE` made a session and a desktop of its own. Now they share the shell's.
- **A Workplace Shell started for a program** no longer takes over what that program was given for its keyboard, and a program begun with `START` echoes what is typed for the programs it runs, whatever its shell's output was.
- **`CMD.EXE` gives a thread back** when it could not make a pipe for a program it was to run. Each such failure had taken one from the session's `THREADS=` until the shell ended.
- **`DosExecPgm` names the program that could not be started** when it is not waited for too (`EXEC_ASYNC`, `EXEC_ASYNCRESULT`, `EXEC_BACKGROUND`), as it did for `EXEC_SYNC`.
- **`START` begins a session of its own from a detached shell too.**
  Its program was marked as detached with the shell, so the programs of its session could never take the signal focus (`DosSetSignalExceptionFocus`).
  Ctrl+C at the host's terminal no longer ends what `START` began there.

## [0.7.0] - 2026-12-27

Warpine speaks the user's languages. A language and a region are two choices, languages are a list in order, programs can bring translations, and Warpine itself is in English, Taiwanese Mandarin and Japanese.

### Added
- **A language and a region are two choices** (round seventy-two, ADR-0233). Somebody from Taiwan who works in Japan can read Taiwanese Mandarin and have Japanese dates and yen: `warpine --language zh_TW --country JP`.
  - Each aspect can be set alone, as POSIX has it: dates and times, money, numbers, sorting (`--locale-time`, `--locale-money`, `--locale-numbers`, `--locale-sorting`).
  - `CONFIG.SYS`'s `SET LANG=` and `SET LC_…=` and the host's `LC_…` variables count, each for its own aspect.
  - System Setup's *Country* page is a *Language* page: lists of languages and regions, a line that shows how a date, a time, a number and an amount will look, and the single aspects.
  - Programs find `LANG` and `LC_…` in their environment. `WrpQueryLocale`, `WrpQueryLocaleInfo` and `WrpSetSessionLocale` are for 32-bit and WE programs; `samples/locale_test` shows them.
- **LIBUNI.DLL** (rounds seventy-two b and seventy-three, ADR-0234, 0235): 69 calls for locales, characters and Unicode strings, for 32-bit and WE programs.
  - A program asks how the user's language calls the days, months, languages and countries, and how the user's region writes numbers and money. There are 34 languages and 52 territories, in any mix.
  - It writes dates and money as the user's region does, and reads dates and numbers written that way: `UniStrftime`, `UniStrptime`, `UniStrfmon`, `UniStrtod`.
  - It sorts texts as the user's language does (`UniStrcoll`, `UniStrxfrm`): Chinese by strokes in Taiwan, by sounds in mainland China.
  - It learns what a character of any script is, and changes its case; Turkish has its own rules.
  - The texts are the Unicode CLDR's and the characters ICU4X's, both built in, so every host gives the same answers.
  - The SDK has `<unidef.h>`; `samples/uni_test` shows the calls.
- **`<locale.h>` in the SDK's C library** (round seventy-three, ADR-0235), and `<clocale>` in C++.
  After `setlocale(LC_ALL, "")` a program's `strftime`, decimal sign, `strcoll` and `localeconv` are the user's, each category on its own.
  A program that does not call it is as before. `samples/c_locale_test` shows it.
- **Programs in the user's languages** (round seventy-three b, ADR-0236). The user names languages in order: `--language zh_TW:ja_JP:en_US`, three of them in System Setup, or the host's `LANGUAGE`.
  - A program or DLL, 32-bit or WE, can have translations in files beside it (`LANG\ja\APP.RES`, `LANG\ja\APP.MSG`; for a DLL `APP.DLL.RES`) or in its package. They need no change of the program, so an old one can be translated too.
  - Each string, message, menu and dialog falls back alone: to the user's next language, and to the program's own text last. A text that the program's code page cannot write counts as missing.
  - One program can be in another language than the rest: a program object has a *Language* field, and `SET LANG=` works in a command window.
  - `WrpQueryLanguages` (WARPINE.60) tells a program its user's languages, or which of those it offers suit them. `samples/c_lang_test` is a program in three languages.
- **Warpine itself in Taiwanese Mandarin and Japanese** (round seventy-three c, ADR-0237):
  the Workplace Shell with its folders and Settings, System Setup, the Text Editor, the process manager, `CMD.EXE`'s messages, and the system menus, message boxes and standard dialogs of every program.
  - The language is the user's choice, never the region's, and each text falls back alone to the user's next language.
  - Folders keep their names on the disk: `C:\Desktop\System` is shown as システム or 系統.
  - The translations are PO files in `texts/`. They wait for readers; corrections and other languages are welcome.
  - `os2rc --po FILE.po` makes a translation of any program's resources from its own script, so ids and layout cannot drift apart.

### Changed
- **The host's `LANGUAGE` counts** for the language of programs, before its `LANG` and `LC_MESSAGES`, as in other programs of the host.
- **The country no longer decides the code page.** `--country 81` alone changes dates, money and numbers; the code page follows the language. Say `--language ja_JP`, or `--codepage 932`.
- **Each of the host's locale variables decides its own aspect,** so a host whose variables differ from each other gives programs other formats, or another code page, than before.
- **Formats come from the Unicode CLDR:** separators, dates, clocks and the currency's place.
  They are the same on every host, and some differ from before (`26/12/2026` in Britain and France).
  The currency is written in the program's code page, or as `JPY` where that has no sign for it.
- **A region or language in Warpine's settings wins over the session's:** `WrpSetSessionCountry` then changes only the other aspects.
- **Programs that `WinStartApp` starts,** as the Workplace Shell does, get the language and formats as they are at that moment. A child of `DosExecPgm` still inherits its parent's.
- **The regional shapes of Han characters** in UTF-8 programs follow the language; they were always Japanese.

### Fixed
- **`WinCompareStrings` tells double-byte characters apart** whose second bytes differ as a small and a capital letter do. Two different names in Chinese or Japanese could count as the same.
- **`MM_QUERYITEMTEXT` gives the text of a menu item its owner draws,** when it has one.
- **The Settings pages of the Workplace Shell:** the flags of a file no longer lie over the notebook's bottom line, and three labels are no longer cut.
- **System Setup is called so in the Workplace Shell,** not `CONFIG`.
- **System Setup always marks a package's dangerous grants:** a package with a long list of permissions could push the marks off its page unseen.
- **The C library's `strftime`** has every conversion of C99: eighteen of them, such as `%F`, `%T` and `%x`, came out as they were written. `%c` has a space before a day of one digit, not a zero.
- **A notebook without a status line has its bottom line again,** as in System Setup: the page window lay over it.
- **A closed dialog or message box gives the keyboard focus back** to the control that had it. The keys went to no control before.

## [0.6.0] - 2026-12-26

A program that hangs can be closed from Warpine itself: Ctrl+Shift+Esc opens a process manager on the desktop. Packages can be updated in place, with their data kept.

### Added
- **What no public document describes, designed by Warpine itself** (round seventy, ADR-0218), for 32-bit and WE programs. `samples/pm_extras_test` checks each:
  - Regions of a shape: `GpiCreateEllipticRegion`, `GpiCreateRoundRectRegion` and `GpiCreatePolygonRegion` hold exactly what the shape paints.
  - `WinDrawBorder` draws raised and sunken borders (`DB_RAISED`, `DB_DEPRESSED`).
  - The Open dialog has a check box "Open as read-only" for programs that ask for it (`WRP_FDS_READONLYBOX`).
  - `DosSysCtl` answers LIBCn's question whether a debugger runs the process: no.

- **A newer version replaces an installed package** (round seventy-one, ADR-0232): open the newer `.WAP`, and Warpine asks whether it takes the installed one's place, with its data kept.
  - A signed package is replaced only by one that the same key signed, and a running package is not replaced.
  - `warpine --update-package FILE.WAP` does it without a question, for input method engines too.

- **A process manager** (round seventy-one b, ADR-0231): press **Ctrl+Shift+Esc**, or choose *Process manager* in a window's system menu.
  It lists every program of the session, those without a window too, with its state, memory and processor time.
  - *Close* asks a program to end; *Force close* ends it at once, after a question, also with what it started. A package ends whole.
  - It is part of Warpine's desktop, so it works while a program or the Workplace Shell hangs, and no program can read it or press its buttons.
  - Programs no longer get Ctrl+Shift+Esc.

### Changed
- **An older version of an installed package does not start**, and a newer one starts only once it has replaced it. Of two files of one package in `C:\WARPINE\APPS`, the newer version counts.
- **The font dialog's sample takes a colour of the Color Palette** as the dialog's choice: the program is told (`FNTM_COLORCHANGED`, `clrFore`, `clrBack`), and it is no longer kept as the program's own colour.

### Fixed
- A rounded box whose corners lie more than 2³¹ apart (`GpiBox`) ended the program.

## [0.5.0] - 2026-12-26

Programs draw with the host's graphics card:
Vulkan 1.3 and OpenGL ES 3.2 for WE programs, OpenGL 1.1 with GLU and PGL for 32-bit ones too, all in Presentation Manager windows.
No program loads a graphics driver: it runs in a confined process of its own for each program.

### Added
- **Vulkan for WE programs, its first part** (round sixty-five, ADR-0217 stage 1):
  a program finds the host's graphics card, makes a device on it, and shows what it renders in a PM window, through the standard swapchain and Warpine's own `VK_WRP_pm_surface` (`<wrpvk.h>`).
  - No program loads a graphics driver. It runs in a confined process of its own for each program; when it crashes, that program is told that its device is lost, no other notices, and a new instance starts it again.
  - A package gets Vulkan only when its manifest (now up to format `"6"`) names the device `gpu`; you can allow or deny it as you do `sound`. `WARPINE_GPU=off`, or `graphics.vulkan` in the settings, turns it off for all.
  - `warpine --gpu-check` lists the devices programs would find.
- **Vulkan's memory, buffers, images and synchronisation for WE programs** (round sixty-six, first half, ADR-0217 stage 2):
  a program allocates and maps the device's memory, moves pictures between buffers and images, and uses events, queries, timeline semaphores and Vulkan 1.3's barriers, copies and submission.
- **Drawing and computing with Vulkan** (round sixty-six, second half, ADR-0217 stage 2):
  shaders, descriptors, compute and graphics pipelines, render passes of Vulkan 1.0 and 1.2, Vulkan 1.3's rendering without them, dynamic state, and direct, indirect and counted draws.
  `samples/we_vulkan_triangle` turns a triangle in a PM window.
  54 chosen cases of Khronos' conformance tests pass (`samples/we_vulkan_cts`), which is not a claim of conformance.
- **OpenGL 1.1 for 32-bit and WE programs** (round sixty-seven, ADR-0217 stage 3): `OPENGL.DLL` with all its `gl` calls, drawn by the host's graphics card, or by Mesa's software where there is none.
  - PGL ties it to PM windows: configurations, contexts that share lists and textures, one or two buffers, and swaps in the display's rhythm.
  - GLU has its matrices, projections, scaled pictures, mipmaps and quadrics.
  - The SDK has `<GL/gl.h>`, `<GL/glu.h>` and `<GL/pgl.h>`. `samples/gl_test` checks what is drawn pel by pel, at both widths.
  - The setting and the packages' `gpu` grant are Vulkan's, and so is the process of its own that the driver runs in.
- **OpenGL ES 2.0 to 3.2 with EGL 1.5 for WE programs** (round sixty-seven b, ADR-0217): the API most portable software draws with.
  An `HWND` is EGL's native window; the version is the host's.
  The SDK has `<EGL/egl.h>`, `<GLES2/gl2.h>` and `<GLES3/gl3.h>` to `<GLES3/gl32.h>`, and `samples/we_gles_test` checks what is drawn.
- **The rest of GLU and PGL** (round sixty-eight, ADR-0217 stage 4), for both widths:
  - GLU cuts polygons with holes and crossings into triangles and tells them to the program's callbacks, and draws NURBS curves and surfaces, trimmed too. `samples/gl_glu_test` shows both.
  - GPI and OpenGL draw by turns into one window (`pglWaitGL`, `pglWaitPM`, `pglGrabFrontBitmap`), GPI's fonts become display lists (`pglUseFont`), state goes from one context to another (`pglCopyContext`), and there are accumulation buffers.
    `samples/gl_pgl_test` shows them.
- **Vulkan's mapped memory is the device's own** (round sixty-nine, ADR-0217 stage 5), where the driver allows it (`VK_EXT_external_memory_host`):
  a program sees what the device writes without a call. Elsewhere it is a copy that Warpine keeps alike with the device's wherever Vulkan has the two meet.
  A swapchain's pictures are written straight into memory shared with the program's process.
- **The Utah teapot** (`samples/we_teapot`, round sixty-seven c): one scene in a PM window, drawn by OpenGL, OpenGL ES or Vulkan, whichever its menu says.

### Fixed
- A WE program's blocking call (`DosRead` from a pipe, `WinGetMsg` and others) that a signal interrupted ended early with a result of no meaning when the handler continued. It is made again, as a 32-bit program's is.

## [0.4.2] - 2026-12-25

### Fixed
- `WinPostMsg` to another program's window said that it failed, though the message had arrived, when the message made that program end at once.
- The Workplace Shell's LaunchPad drew itself again every two seconds, changed or not, so an idle desktop never came to rest. It draws only when a button's icon, or whether its program runs, has changed.
- `WrpBusOpen` right after the message bus had ended could give back the ended one, and every call on it then failed with `ERROR_BROKEN_PIPE`. It opens a new one.
- The input bar of a text window could stand at the left of the line, not by the text cursor, when the program wrote its prompt just before it read.

## [0.4.1] - 2026-12-25

Tagged, not released: its CI run found the fault that 0.4.2 fixes.

### Added
- **Packages are signed with OpenPGP** (round sixty-two, ADR-0226 stage 1):
  `wap sign` has your `gpg` sign, with the key you have, on a smartcard too; `wap verify` and Warpine check it without `gpg` and by strict rules of their own.
  An expired key, or one that never expires, draws a warning; a revoked one, or a signature that does not hold, refuses the package.
- **You decide whose packages to trust** (round sixty-three, ADR-0226 stage 2):
  a package ID is held to the OpenPGP key of its first package, as it was to an old key.
  Started at a terminal, a package whose key you have not trusted for it shows the whole fingerprint and asks: trust it, run it this time, or do not run it.
  `warpine --trust-package`, `--untrust-package`, `--list-package-keys` and `--forget-package-key` do the rest, and `--import-package-key` learns an extension or a revocation published elsewhere.
  No key server is asked.
- **Packages are asked about on the desktop too** (round sixty-four, ADR-0226 stage 3):
  one started without a terminal, from the Workplace Shell, the host's menu or a program, shows its signer's fingerprint in a box of the Shell's, and you trust the key, run it once or do not run it.
  Where no Workplace Shell is installed nobody can be asked, and it runs. An expired key draws a notification while the Shell runs.
  The Package page of a package's Settings shows its OpenPGP key.
- **A package can start another package** (ADR-0200 addendum), once you allowed it or the other's key is known: it runs in a sandbox of its own, and gets the network and sound only as far as its starter has them.
- An ID held to an old key moves to an OpenPGP key when the old one signs that package too, and what you granted the package moves with it.

### Changed
- While a system-modal box is open the desktop behind it is dark, the Task Bar too, and nothing covers the box. No package's window reaches the Task Bar, so a question over a dark one is Warpine's.
- The question about a package's dangerous grants has *Allow* and *Do not allow*, and no letter answers it: one typed for another window could, and the answer was kept.
- `WRP_FINGERPRINT_SIZE` is 50: `WrpQueryPackageSigner` gives the whole fingerprint of an OpenPGP key. A program built with the old size, 20, gets `ERROR_BUFFER_OVERFLOW` for one, and is to be built again.
- **There is no way back for a package's record:** 0.4.0 and earlier refuse a package whose ID is held to an OpenPGP key.
- A program in a package that ends and leaves another running (`CMD /C START`) is waited for up to two seconds longer.
- A package signed with an old key alone draws the warning of a key that never expires.
- `wap sign --key` names a key of `gpg`'s. A key file of `wap keygen` is given with `--old-key`, which adds the old signature to the new one.

### Fixed
- A package started by a program, such as CMD.EXE or the Workplace Shell, was killed after ten seconds.
- The Workplace Shell's Shut down passed over a package whose dangerous grants the user had been asked about: it had no process number of its own in the session.
- A program in a package that was started by one ending at once (`CMD /C START`) had no message bus.
- **A program that takes up the message bus, or starts on the desktop, just as its server was killed** no longer fails:
  the dying server still took the connection, and closed it. The program now waits until it is gone and starts the next (ADR-0223).
- **The message bus ends when its session directory was removed and made again**: it waited for ever for a lock there that its confinement refuses it.

### Security
- A package could start one it had made itself under another package's ID, and so reach that package's data, by trying twice:
  the refused start recorded the new key.
  A package refused for its dangerous grants no longer claims its ID either, nor empties what another of that ID was granted.
- A package's processes take at most 256 of the message bus's clients, and all packages' half of them, and a bus out of file descriptors goes on when some are free again.
- A package's file exchanged while its start was being asked about is not started.

### Removed
- `wap keygen`.

## [0.4.0] - 2026-12-25

Warpine types Chinese by itself: input methods of its own, for its programs and its desktop, with no help from the host's.
Pinyin, Bopomofo, Cangjie 3, Array (30 and 40 keys) and the lookup of any Unicode character are packages; each engine runs in a sandbox of its own, is granted nothing and sees no password.
Windows and menus move and fade as they open and close, settings have a file and command line options, and text programs run in windows on the desktop only.

### Added
- **Pinyin input** (round sixty-one c, ADR-0230): `apps/pinyin`, an engine of Warpine's own with the 65,105 words of Android's PinyinIME.
  It converts whole sentences, takes first letters for common words, and remembers what you picked.
  `make -C apps/pinyin install-package`, then System Setup's *Input* page.
- **The input bar** (round sixty-one b, ADR-0215 addendum):
  the input method in use and its mode, on a small bar that floats beside the text being typed, stays where it is dragged, and goes into the Task Bar and out again by its button.
  System Setup's *Input* page has it there, in the Task Bar or hidden.
- **System Setup chooses the input methods** (round sixty-one, ADR-0215 stage 5; desktop protocol 43):
  several engines in the user's order, the host's input method among them, used at once in the programs that run.
  Ctrl+Shift, Ctrl+Shift+Space or the right mouse button on the mode shown goes to the next. The page also deletes what an engine learned.
- **Cangjie and Array input methods** (round sixty a, ADR-0228):
  `apps/tableinput`, one engine that types by a table of codes, as the packages Cangjie 3 and Array 30, their tables from OpenVanilla; any other `.cin` table, such as OpenVanilla's Cangjie 5, becomes a package by `make own-package`.
  An engine names the keys that take its candidates, up to ten to a page (`pszKeys` in `<wrpime.h>`, `keys` in Rust).
- **Array with 40 keys** (ADR-0228 addendum), the older layout: `org.warpine.array40`, by OpenVanilla's table, under the inventor's Array Input Method Public License. Signs choose, as the digits are keys.
- **Bopomofo input** (round sixty, ADR-0229): `apps/bopomofo`, with libchewing and its dictionary.
  It converts whole sentences, offers the alternatives with Space or Down, and remembers what you picked.
  `./vendor/setup_chewing.sh` once, `make -C apps/bopomofo install-package`, then `warpine --settings set input.engine org.warpine.bopomofo`.
- **An input method engine keeps what it learned** (round fifty-nine, ADR-0227) in a folder of its own that no program and no other package can read, and finds it again after a restart.
  `warpine --clear-engine-data ID` deletes it. No drive can be mapped to it. Engines are never told about password fields, so nothing of those is learned.
- **The input method calls of programs** (round fifty-eight, ADR-0215 stage 4), at both widths:
  the 32-bit calls of OS/2's DBCS editions, OS2IM, after IBM's published specification (`<os2im.h>`).
  A program can say where and in which font text is composed, show the text and the candidates itself, take the result, and switch the input method for its own windows.
  Nothing changes for a program that makes none of them. Desktop protocol 41.
- **`WrpSetWindowInputType`** (WARPINE.53, round fifty-eight): a program says what a window takes: text, a password, digits, single keys or nothing.
- **An input method that types a character by its code** (round fifty-seven, ADR-0215 stage 3):
  `apps/codeinput`, for any script, by Unicode code point or UTF-8 bytes in hexadecimal.
  Install its package, then `warpine --settings set input.engine org.warpine.codeinput`.
- **Input method engines as packages** (round fifty-seven): manifest format `"5"` has `[input-engine]`.
  An engine reads what is typed, so its package is granted nothing and is in a session of its own:
  no files on any drive, no network, bus, windows or programs, and no pipe, queue or shared memory another program could read.
  Its crash report only names what happened.
- **The engine interface in the SDK** (round fifty-seven): `warpine_os2::ime` in Rust and `<wrpime.h>` in C.
  An engine is a WE DLL that exports `WrpImeEngine`, loaded into a process of its own and by no program (ADR-0215 addendum 2026-12-24); `warpine --try-engine` takes the DLL, a package or an installed package's ID.
- **Input methods list their candidates and show their mode** (round fifty-six, ADR-0215 stage 2; desktop protocol 40, engine protocol 2):
  the candidates are beside the text cursor, to take by key or by click, those the program's code page lacks greyed; the mode is beside the Task Bar's clock, or in the desktop's corner without one.
- **Input methods in text windows** (round fifty-six): on where the program reads a line, as at CMD.EXE's prompt and in programs started from it, off for a line without echo and for single keys.
- **Ctrl+Space switches the input method** (round fifty-six) off and on, as a click on its mode does. A list box and a password field keep the key.
- **Keys in PM windows go through the input service** (round fifty-five, ADR-0215, which ends its stage 1; desktop protocol 38):
  with `WARPINE_INPUT_ENGINE` naming an engine, what it composes shows at the caret of an entry field, an MLE or a window with a text cursor, and the program gets what it commits.
  A password's keys never reach it, and whatever hangs or ends, the keys arrive as typed. Without the variable typing works as before.
- **An input service** (round fifty-four, ADR-0215): the first part of Warpine's own input methods.
  It asks an engine, in a process of its own, what each key means, and goes on without one that hangs or crashes.
  `warpine --try-engine ENGINE.DLL` tries an engine from a script.
- **Menus fade in** (round fifty-three e, ADR-0216): pull-downs, cascades and pop-up menus, in 90 ms. A menu takes input at once, and moving from one open menu to the next does not fade.
- **The host's reduced-motion preference is followed** (round fifty-three e, ADR-0216):
  where Warpine's own setting says nothing, no window or menu moves on a desktop set to reduced motion (KDE Plasma: animation speed at instant).
  `--animations on` overrides it.
- **Windows move as they are minimized, restored and maximized** (round fifty-three d, ADR-0216):
  a window shrinks into its Task Bar button and grows out of it again, and a maximized one goes from its old place to its new.
  `WrpSetTaskbarButtonRect` (WARPINE.52) is how the Workplace Shell's Task Bar says where the buttons are.
- **Windows zoom and fade as they open and close** (rounds fifty-three b and c, ADR-0216), on the shared desktop and on a program's own, drawn by the graphics card or by Warpine.
  The program notices nothing, and a killed program's windows fade out too. Desktop protocol 37.
  Off with `--animations off`, `WARPINE_ANIMATIONS=off` or `animations = false` under `[desktop]`. A GUI script's `effects MS` steps the effects' clock.
- **Settings in the file and on the command line** (round fifty-three a, ADR-0225).
  `settings.toml` keeps the scale, the compositor, fonts, country and code page, notifications, limits, logging and more, each until now an environment variable alone.
  Every one is an option too, before the program's name: `warpine --scale 1.5 --country=81 prog.exe`. An option wins over its variable, and that over the file.
  `warpine --help` lists the options; `warpine --settings` shows each setting with where it comes from, and changes it with `set KEY VALUE` and `unset KEY`.
  Protections (`--sandbox off` and its like) can be switched off for one run only, never in the file.
- **`WrpQueryHostLocale`** (WARPINE.51): whether the host's settings give the country and code page; System Setup's Country page says so.
- **Three more hooks are called** (round fifty-one, ADR-0026 addendum), at both widths: `HK_CHECKMSGFILTER`, `HK_MSGINPUT` and `HK_WINDOWDC`.
- **Budgets for idle use, start and memory** (round forty-nine, ADR-0222), held by tests:
  a waiting text program, a VIO window, a PM window and the Shell's desktop, and the start of `hello.exe` and a PM program.
  `ci/measure_processes.py` prints the figures.

### Changed
- **An unknown word starting with `--` before the program's name** (round fifty-three a) ends Warpine with a message; it was taken for the program. `--` ends the options. `WARPINE_NO_SOUND=0` is sound on.
- **Rust 1.100.1** builds Warpine (`rust-toolchain.toml`), in CI's image too; it was 1.100.0.
- **CMD.EXE waiting for the program it runs, `DosWaitChild` and a keyboard read of a pipe** (round forty-nine) wake ten times a second when they wait long, not up to a hundred.
- **A session's first program starts about 45 ms sooner** (round forty-nine): it looks for the starting package helper every 10 ms, not after 50.
- **Text programs run in PM windows only** (round forty-eight b, ADR-0221).
  A window opens by default, also without a terminal, so the host menu's "OS/2 Command Prompt" entry works.
  `START /FS`, `PROG_FULLSCREEN` and programs marked incompatible with PM windowing open it too.
  A program runs on plain standard input and output when standard output is a pipe or a file, when its parent gave it streams, or with `WARPINE_HEADLESS`; there `DosWrite` and `VioWrtTTY` write what the program wrote, and the host edits a line typed at a terminal, where Ctrl+C drops CMD's line or ends its script.
- **Debug builds hold programs with several threads to the checks across kernel tables** (round forty-eight, ADR-0193 addendum): before, only a program with one thread.

### Removed
- **The full-screen text window**, `WARPINE_VIO=fullscreen` and Alt+Home, and **the Linux terminal as a screen**: its raw mode, and the decoding of its function and cursor keys (round forty-eight b, ADR-0221).

### Fixed
- **A package with a WE program opens its window as the session's first program** (review before the release), and it outlives a crash of the desktop server when it is alone; only packages of 32-bit programs did.
- **The service manager's record is written past a link** put in its place: the manager is not confined.
- **After a crash of the desktop server** (ADR-0224) a program no longer answers the dead one's question about the text field to the next one, and a second crash soon after keeps the input method in use.
- **An input method's candidates are listed where its text begins** (round sixty-one c), and stay there as it grows; they were at the left end of the line, far from the text in a long one.
- **A static text or button shows a text set on it** (`WinSetWindowText`) at once: a dialog's status line kept its first text until something uncovered it.
- **CMD.EXE at a terminal:** a Ctrl+C typed the moment the prompt appeared was forgotten; it drops the line, as at any other time.
- **Text in code page 1208** (round fifty-eight) is drawn by GPI's character calls as it reads: each byte past ASCII was drawn as a character that could not be decoded. `WinNextChar` goes over a whole UTF-8 character.
- **A program has the session's colours, clipboard and country from its first call** (after round fifty-six): one that asked for them right after it started could get the defaults.
- **The service manager's record** (ADR-0223) refuses names with control characters: one ending in a carriage return did not read back as itself (found by CI's fuzzer).
- **A program started by another keeps the host's settings** (round fifty-three a): its drives D:
  to Z:, the desktop size and sound off came from a file the sandbox keeps from it, so it had drive C alone and the defaults.
  The session's services, started by the message bus, lost them the same way, and a package run without namespaces its denied grants.
- **PM programs outlive a crash of the desktop server** (round fifty-three, ADR-0224): every PM program of the login ended with it, unsaved work included.
  Now a new server starts by itself and the open windows are back on it, as they were stacked, with the switch list, the system atoms, the session's colours and the clipboard's text.
  Keys not read yet, a drag in progress and a metafile on the clipboard are lost.
  Closing the desktop still ends the programs, and so does a third crash within a minute.
- **A dragged Workplace object is known by a record of its own** (round fifty-two, ADR-0191 addendum):
  an object made at a freed one's address during a drag could be taken for it, and `OBJECT_FROM_PREC` on an item's `ulItemID`, as IBM's guide has a drop handler use it, did not give the object.
- **Two threads opening details views of a program's own classes** (round fifty-two) no longer mix up the columns of classes with a common parent.
- **`somBuildClass` refuses more than 16 MB of instance data** (round fifty-two), as `somInitClass` does; it made the class with 16 MB, or in a WE program with a larger size's low half.
- **A file made or renamed by a title keeps its accented and CJK letters** (review of round fifty-two): the Workplace Shell's classes wrote each such byte as `_`, so "Café" became `Caf_`.
- **A printed text file's long line ends between two characters** (round fifty-two), never inside a double-byte or UTF-8 one, and a line exactly as wide as the page is followed by no empty one.
- **Changes in a modal dialog reach a control's subclass** (round fifty-one):
  a click that clears a subclassed radio button was lost in a dialog of `WinDlgBox`, leaving two buttons of the group checked, and a spin button's or combination box's field was set past its subclass.
- **A dialog's items get `WM_CREATE` one by one** (round fifty-one), each before the next is made; they were all made first. A notebook page's items get it too; they got none.
- **A login session does not end right after it starts** (round fifty, ADR-0223): the service manager started the Workplace Shell a second time, and now and then the login's own was the one to give way.
- **A click in a text program's window no longer holds up the next program** (round fifty): the desktop waited up to 5 s for CMD.EXE and other text programs to read clicks and moves that they never read.
- **A session goes on when one of its services dies** (round fifty, ADR-0223): the message bus, its launcher, the service manager or the Workplace Shell.
  A program waiting for one gets an error at once, and it starts again when it is next needed.
  The service manager and the Shell go back on a new bus by themselves; a new service manager takes on what the last one ran; an answer meant for a dead bus's call reaches nobody on the new one.
- **A package's file portal holds up no other thread** (round forty-eight):
  a file the drives refuse a package is asked of the portal, which may take 5 s to answer; the process's other threads use their files meanwhile.
  A drive changed or handles used up by then fail the open.
- **`DosQueryFSAttach`'s levels** (round forty-eight):
  `FSAIL_DEVNUMBER` answers for the `ulOrdinal`-th character device and `FSAIL_DRVNUMBER` for the `ulOrdinal`-th drive of the system's list, both counted from 1 and ended by `ERROR_NO_MORE_ITEMS`; before, every level read the drive's name.
  A device is found by its name too (`\DEV\NUL`), and an unknown level is refused. `fs_ops_test` (21 checks).
- **`DosDupHandle` of a file onto a pipe's handle** (review of round forty-eight) takes the number in one step: a pipe made by another thread at that moment could get the same one.
- **A child's accented and CJK text** (round forty-eight b) reaches its parent's screen, a redirected file and a pipe whole. It was written there as UTF-8 and read as the program's codepage.
- **The VIO window draws its cells at its border** (round forty-eight b), not two pels inside: no white strip at the left, no last column cut, the pointer on the cell it shows.
- **An input method's composition in a window that draws its own text** (round fifty-five) shows at its text cursor (`WinCreateCursor`), the host's too; it was not shown.
- **A click on another program while an input method composes** (round fifty-five) reaches it; it was lost, as beside an open menu.
- **The built-in CMD.EXE waits for its input** (round forty-eight b): with an open pipe that held nothing yet it ended at once.
- **A running program follows the host's time zone** (round forty-nine, ADR-0222): it kept the one it was started in. Waits and timers count the time the machine is awake and never jump, as before; tests now hold both.

### Security
- **A package, or a program with a permissions file, cannot reach drive C through the crash reports' folder** (round fifty-nine):
  with `XDG_STATE_HOME` and `XDG_DATA_HOME` set to one directory that folder holds the drive, and both may write in it.
  Their reports then go to their error output alone. No drive can be mapped into that folder either.

## Older releases

- [0.1.0 to 0.3.0](doc/changelog/0.1-to-0.3.md)
- [0.0.1 to 0.0.38](doc/changelog/0.0.md)
